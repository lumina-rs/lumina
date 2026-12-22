//! Content layer caching for scroll containers.
//!
//! A `cache_scroll_content` container renders once at a **canonical offset**
//! into a texture sized to its clip rect plus **overscan margins** (up to half
//! a viewport per scrolled axis, clamped to the content that exists beyond the
//! current offset). Scrolling is then served by **moving the blit source
//! window** across that texture — zero re-rendering while the offset stays
//! within the recorded coverage. The blit delta snaps to whole physical
//! pixels in motion; a scroll resting at a fractional delta re-renders once,
//! exactly at the rest offset, so resting content is pixel-perfect.
//!
//! # Architecture
//!
//! Each opted-in `Overflow::Scroll` container gets an independent
//! [`ContentLayerEntry`]. Entries own their render target via
//! `Arc<ViewTreeTarget>`, so the GPU texture stays alive as long as the
//! entry exists — no pool index bookkeeping or per-frame re-acquisition.
//!
//! **Validity is level-based and per container**
//! ([`ContentLayerCache::valid_keys_for_frame`]): an entry serves a frame iff
//!
//! 1. its content epoch matches (the ViewTree rebuild counter — all content
//!    changes flow through Signal-driven rebuilds),
//! 2. it was rendered on a **quiescent** frame (no springs, state flips,
//!    ripples/reveals, continuous or presence animations — so the texture
//!    holds settled values; in-motion renders serve their own frame's blit
//!    but never validate),
//! 3. the current interpolated offset lies within the recorded coverage,
//!    and the offset isn't resting at a fractional pixel delta,
//! 4. no *descendant* view's scroll offset is stale relative to the texture
//!    (descendant offsets are content), and
//! 5. every descendant cached container is itself valid — an outer skip
//!    would make an inner re-render impossible.
//!
//! When a container is served, scene generation skips its whole subtree and
//! the compositor blits [`ContentLayerEntry::blit_source_window`]; the edited
//! text the render drew is filed again from the entry, moved as the blit moves
//! it ([`ContentLayerEntry::served_shift`]), so click-to-position, the IME
//! anchor and assistive technology see what the frame shows. When it
//! isn't, the subtree regenerates and Phase 0b re-renders the texture in
//! full fidelity — stencil clips, SDF alpha masks, backdrop blur, and plain,
//! styled, and vibrant text all render inside the RTT
//! (`render_scroll_container_content`).

use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// Metadata for a cached content layer associated with a scroll container.
///
/// Tracks cache validity, rendered scroll offset, and owned render target.
/// Keyed by the scroll container's stable string key (survives ViewTree rebuilds).
#[derive(Debug, Clone)]
pub struct ContentLayerEntry {
    /// The cached render target texture. `None` if not yet rendered.
    /// Owned via `Arc` so the GPU texture stays alive as long as the cache
    /// entry exists, independent of any pool lifecycle.
    pub target: Option<Arc<ViewTreeTarget>>,
    /// Scroll offset (x, y) when the content layer was last rendered.
    pub rendered_offset: (f32, f32),
    /// The container's bounds origin (x, y) in logical pixels when the
    /// content layer was last rendered. An outer container's scroll moves it,
    /// and the blit moves the texture with it.
    pub rendered_bounds_origin: (f32, f32),
    /// The container's bounds size (w, h) in logical pixels when the content
    /// layer was last rendered, so a sibling patch that resizes this container
    /// invalidates the cached texture even when its own epoch did not advance.
    pub(crate) rendered_bounds_size: (f32, f32),
    /// ViewTree rebuild counter when the content layer was last rendered.
    /// If the current rebuild counter is higher, the cache is invalid.
    pub rendered_at_rebuild: u64,
    /// True if the last render happened on a quiescent frame — no bypass
    /// condition (springs, state flips, ripples, continuous/presence
    /// animations, scroll motion) was active, so the texture holds settled
    /// values. Non-quiescent renders serve the current frame's blit but are
    /// snapshots of in-motion state: serving them once motion stops would
    /// freeze content short of its rest position, so they never validate
    /// the cache for reuse.
    pub quiescent: bool,
    /// Coverage margins in logical pixels [left, top, right, bottom]: how far
    /// beyond the viewport the texture's content extends on each side, as
    /// rendered at [`rendered_offset`](Self::rendered_offset). Zero on axes
    /// the content can't scroll, and clamped at content edges — the top of a
    /// list has no upward coverage.
    pub coverage: [f32; 4],
    /// The edited texts the last render drew into the texture, as that frame
    /// recorded them. A frame that serves the texture walks none of its text,
    /// and files these again where the blit puts them
    /// ([`served_shift`](Self::served_shift)).
    #[cfg(feature = "text")]
    pub(crate) edit_text: Vec<crate::compositor::state::EditTextRecord>,
    /// Paint-order items drawn into `target` during its most recent render, in
    /// window physical coordinates, enabling sub-container partial damage when a
    /// cached scroll container re-renders in place at an unchanged scroll offset
    /// and origin.
    pub(crate) rtt_items: Vec<crate::compositor::damage::PaintedItem>,
    /// Monotonic generation bumped when `target`'s full contents or scroll origin
    /// invalidate relative to the previous frame's composite item.
    pub(crate) rtt_generation: u64,
    /// Display scale factor active when `target` was rendered.
    pub(crate) rendered_scale: f32,
    /// Unbucketed painted extent `(width, height)` in physical pixels inside
    /// `target` (bounded by `target.width × target.height`), excluding bucket
    /// padding beyond the overscan coverage window.
    pub(crate) rendered_active_size: (u32, u32),
    /// Compositor frame number when this entry was last drawn, used for LRU
    /// eviction of unmounted entries held in the grace cache.
    pub(crate) last_drawn_frame: u64,
    /// Live generation handles for managed textures sampled when `target` was
    /// rendered, deduplicated by raw texture ID. Checked on reuse so in-place
    /// `TextureManager::update` / `update_region` / `resize` / `remove`
    /// mutations invalidate the cached scroll RTT without a view rebuild.
    pub(crate) texture_stamps: Vec<(u32, u64, std::sync::Arc<std::sync::atomic::AtomicU64>)>,
    /// True when `target` sampled a dynamic texture (foreign texture, canvas,
    /// frame target, missing ID, or custom bind group) that cannot be reused
    /// across frames.
    pub(crate) has_dynamic_texture: bool,
    /// Drops and degradations recorded when `target` was rendered, replayed
    /// into the frame's [`FidelityReport`](crate::compositor::FidelityReport)
    /// whenever this cached texture is blitted without re-walking its subtree.
    pub(crate) fidelity: crate::compositor::FidelityReport,
}

/// Default overscan per scrolled axis, as a fraction of the viewport on each
/// side (0.5 = up to half a viewport before and after the visible window,
/// bounding single-axis RTT height to `2×` the viewport).
pub const DEFAULT_OVERSCAN_FACTOR: f32 = 0.5;

/// A cached container's render this frame, fitted to the device by
/// [`fit_to_device`].
#[derive(Debug, Clone)]
pub(crate) struct FittedContainer {
    /// The container as it renders: bounds, visible window and overscan
    /// within the device's longest texture side.
    pub info: crate::layout::ScrollContainerInfo,
    /// Whether the texture may serve later frames. A container cut to what
    /// shows holds nothing a scroll could reveal.
    pub reusable: bool,
}

/// Fits a cached container's texture to the device's longest texture side,
/// `max_side` physical pixels.
///
/// The texture covers the container's bounds grown by its overscan. Past the
/// side, the overscan shrinks first, the room left shared between its two
/// ends: that costs only the scrolling the texture would have served without
/// re-rendering. A container whose bounds alone are longer renders only what
/// shows of it, its visible window within the `window` (logical pixels), and
/// its texture serves no later frame.
pub(crate) fn fit_to_device(
    info: &crate::layout::ScrollContainerInfo,
    scale: f32,
    max_side: u32,
    window: [f32; 2],
) -> FittedContainer {
    // The floored origin and ceiled far edge reach up to two texels past the
    // span itself; keeping it two short holds the texture within the side.
    let room = (max_side.saturating_sub(2) as f32 / scale).max(0.0);
    let [bx, by, bw, bh] = info.bounds;
    let [cx, cy, cw, ch] = info.clip;
    let [ml, mt, mr, mb] = info.overscan;
    let x = fit_axis(Axis::new(bx, bw, ml, mr, cx, cw), room, window[0]);
    let y = fit_axis(Axis::new(by, bh, mt, mb, cy, ch), room, window[1]);
    let mut fitted = info.clone();
    fitted.bounds = [x.start, y.start, x.len, y.len];
    fitted.clip = [x.clip_start, y.clip_start, x.clip_len, y.clip_len];
    fitted.overscan = [x.before, y.before, x.after, y.after];
    FittedContainer {
        info: fitted,
        reusable: !(x.cut || y.cut),
    }
}

/// One axis of a cached container, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Axis {
    start: f32,
    len: f32,
    before: f32,
    after: f32,
    clip_start: f32,
    clip_len: f32,
    cut: bool,
}

impl Axis {
    fn new(start: f32, len: f32, before: f32, after: f32, clip_start: f32, clip_len: f32) -> Self {
        Self {
            start,
            len,
            before,
            after,
            clip_start,
            clip_len,
            cut: false,
        }
    }
}

/// `axis` within `room` logical pixels, cut to `0..window` if its bounds
/// alone do not fit.
fn fit_axis(axis: Axis, room: f32, window: f32) -> Axis {
    if axis.len + axis.before + axis.after <= room {
        return axis;
    }
    if axis.len <= room {
        let spare = room - axis.len;
        let half = spare / 2.0;
        let (before, after) = if axis.before < half {
            (axis.before, spare - axis.before)
        } else if axis.after < half {
            (spare - axis.after, axis.after)
        } else {
            (half, half)
        };
        return Axis {
            before,
            after,
            ..axis
        };
    }
    let start = axis.start.max(axis.clip_start).max(0.0);
    let end = (axis.start + axis.len)
        .min(axis.clip_start + axis.clip_len)
        .min(window);
    let len = (end - start).clamp(0.0, room);
    Axis {
        start,
        len,
        before: 0.0,
        after: 0.0,
        clip_start: start,
        clip_len: len,
        cut: true,
    }
}

impl Default for ContentLayerEntry {
    fn default() -> Self {
        Self::new()
    }
}

impl ContentLayerEntry {
    /// Creates a new content layer entry with no cached texture.
    pub fn new() -> Self {
        Self {
            target: None,
            rendered_offset: (0.0, 0.0),
            rendered_bounds_origin: (0.0, 0.0),
            rendered_bounds_size: (0.0, 0.0),
            rendered_at_rebuild: 0,
            quiescent: false,
            coverage: [0.0; 4],
            #[cfg(feature = "text")]
            edit_text: Vec::new(),
            rtt_items: Vec::new(),
            rtt_generation: 0,
            rendered_scale: 0.0,
            rendered_active_size: (0, 0),
            last_drawn_frame: 0,
            texture_stamps: Vec::new(),
            has_dynamic_texture: false,
            fidelity: crate::compositor::FidelityReport::default(),
        }
    }

    /// Returns true if every texture sampled when `target` was rendered still
    /// matches its recorded generation and none were dynamic.
    #[inline]
    pub(crate) fn textures_unchanged(&self) -> bool {
        !self.has_dynamic_texture
            && self.texture_stamps.iter().all(|(_, snap, counter)| {
                counter.load(std::sync::atomic::Ordering::Relaxed) == *snap
            })
    }

    /// Returns true if the cached texture can serve the given scroll offset
    /// without any re-rendering.
    ///
    /// Valid when:
    /// 1. A texture is allocated
    /// 2. The ViewTree hasn't been rebuilt since last render
    /// 3. It was rendered on a quiescent frame (settled values — an
    ///    in-motion snapshot never validates)
    /// 4. The viewport window at `scroll_offset` lies inside the recorded
    ///    coverage. Coverage is asymmetric: the scroll *position* is the
    ///    negated offset, so moving toward content-start consumes the
    ///    leading margins and moving toward content-end the trailing ones.
    pub fn is_valid(&self, scroll_offset: (f32, f32), current_rebuild: u64) -> bool {
        // Position delta of the requested window relative to the rendered
        // one: position = -offset, so delta = rendered_offset - offset.
        let dx = self.rendered_offset.0 - scroll_offset.0;
        let dy = self.rendered_offset.1 - scroll_offset.1;
        self.target.is_some()
            && self.rendered_at_rebuild == current_rebuild
            && self.quiescent
            && self.textures_unchanged()
            && -self.coverage[0] <= dx
            && dx <= self.coverage[2]
            && -self.coverage[1] <= dy
            && dy <= self.coverage[3]
    }

    /// Computes the texture-space source window (in physical pixels) for
    /// blitting this entry at `current_offset`.
    ///
    /// `dest_window_px` is the blit destination (the container's visible
    /// window × scale) and `bounds_origin` the container's bounds origin in
    /// logical pixels — together with the recorded coverage they reconstruct
    /// the texture's window-space origin exactly as the render allocated it
    /// (floored to whole physical pixels).
    ///
    /// The position delta against the canonical offset snaps to whole
    /// physical pixels: fractional source rects resample the texture and
    /// blur glyphs, and a sub-pixel error is imperceptible at scroll speeds.
    /// The settle re-render restores exactness at rest.
    pub fn blit_source_window(
        &self,
        current_offset: (f32, f32),
        dest_window_px: [f32; 4],
        bounds_origin: (f32, f32),
        scale: f32,
    ) -> [f32; 4] {
        let origin_x = ((bounds_origin.0 - self.coverage[0]) * scale).floor();
        let origin_y = ((bounds_origin.1 - self.coverage[1]) * scale).floor();
        // Position delta of the requested window past the canonical one
        // (position = -offset), snapped to whole physical pixels.
        let dx = ((self.rendered_offset.0 - current_offset.0) * scale).round();
        let dy = ((self.rendered_offset.1 - current_offset.1) * scale).round();
        debug_assert!(
            -self.coverage[0] * scale - 0.5 <= dx
                && dx <= self.coverage[2] * scale + 0.5
                && -self.coverage[1] * scale - 0.5 <= dy
                && dy <= self.coverage[3] * scale + 0.5,
            "blit window outside recorded coverage: delta ({dx}, {dy}) px vs coverage {:?}              (logical) — per-frame validity should have re-rendered this container first",
            self.coverage,
        );
        [
            dest_window_px[0] - origin_x + dx,
            dest_window_px[1] - origin_y + dy,
            dest_window_px[2],
            dest_window_px[3],
        ]
    }

    /// How far content the last render drew has moved on screen when the
    /// texture is blitted at `current_offset` with the container's bounds at
    /// `bounds_origin`, in logical pixels. It is computed with the whole-pixel
    /// snapping [`blit_source_window`](Self::blit_source_window) and the
    /// render's floored texture origin apply, so a record lands on its pixels.
    #[cfg(feature = "text")]
    pub fn served_shift(
        &self,
        current_offset: (f32, f32),
        bounds_origin: (f32, f32),
        scale: f32,
    ) -> (f32, f32) {
        let axis = |rendered_bounds: f32, bounds: f32, margin: f32, rendered: f32, current: f32| {
            let origin = |b: f32| ((b - margin) * scale).floor();
            let delta = ((rendered - current) * scale).round();
            (origin(bounds) - origin(rendered_bounds) - delta) / scale
        };
        (
            axis(
                self.rendered_bounds_origin.0,
                bounds_origin.0,
                self.coverage[0],
                self.rendered_offset.0,
                current_offset.0,
            ),
            axis(
                self.rendered_bounds_origin.1,
                bounds_origin.1,
                self.coverage[1],
                self.rendered_offset.1,
                current_offset.1,
            ),
        )
    }

    /// Records that the content layer was rendered at the given offset, with
    /// the container's bounds at `bounds_origin` and the given coverage
    /// margins, at the given rebuild counter.
    ///
    /// `quiescent` states whether the frame had no bypass condition active
    /// (see [`quiescent`](Self::quiescent)). Only quiescent renders make the
    /// entry eligible for reuse via [`ContentLayerCache::valid_keys`]; an
    /// in-motion render is a one-frame snapshot.
    pub fn mark_rendered(
        &mut self,
        scroll_offset: (f32, f32),
        bounds_origin: (f32, f32),
        coverage: [f32; 4],
        rebuild_counter: u64,
        quiescent: bool,
    ) {
        self.rendered_offset = scroll_offset;
        self.rendered_bounds_origin = bounds_origin;
        self.coverage = coverage;
        self.rendered_at_rebuild = rebuild_counter;
        self.quiescent = quiescent;
    }
}

/// Cache of content layers for all active scroll containers.
///
/// Keyed by the scroll container's stable string key. Entries persist across
/// ViewTree rebuilds — the rebuild counter determines cache validity.
#[derive(Debug, Default)]
pub struct ContentLayerCache {
    entries: std::collections::HashMap<String, ContentLayerEntry>,
    /// Per-container epochs supplied by the current frame's `ViewTree`, falling
    /// back to the global `rebuild_counter` for callers that don't set them.
    frame_epochs: std::collections::HashMap<String, u64>,
    /// Per-container non-quiescent override set for the current frame.
    /// When `Some(dirty)`, a container is quiescent iff `!dirty.contains(key)`.
    /// When `None`, the global `quiescent` parameter governs every container.
    frame_non_quiescent: Option<std::collections::HashSet<String>>,
    /// Containers whose cached RTT cannot use overscan-crossing strip copy this
    /// frame (e.g. an uncached descendant scroll container moved).
    frame_strip_blocked: std::collections::HashSet<String>,
}

/// Physical DMA overlap copy plus disjoint exposed strips for updating a
/// scroll-container RTT across an overscan boundary crossing without clearing
/// or re-shading already-rendered pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScrollStripCopy {
    /// Source texel origin `[x, y]` in the previous RTT texture.
    pub src_origin: [u32; 2],
    /// Destination texel origin `[x, y]` in the new RTT texture.
    pub dst_origin: [u32; 2],
    /// Extent `[width, height]` in physical texels copied from `src` to `dst`.
    pub copy_size: [u32; 2],
    /// Disjoint newly exposed physical rects `[x, y, width, height]` inside
    /// the new RTT that must be cleared and re-rendered (0..=4 rects).
    pub strips: [[u32; 4]; 4],
    /// Number of valid entries in [`strips`](Self::strips).
    pub strip_count: usize,
}

/// Computes the unbucketed painted extent `(width, height)` in physical pixels
/// for a fitted scroll container's overscan coverage window.
pub(crate) fn scroll_rtt_active_dims(
    sc: &crate::layout::ScrollContainerInfo,
    scale: f32,
) -> (u32, u32) {
    let [cx, cy, cw, ch] = sc.bounds;
    let [ml, mt, mr, mb] = sc.overscan;
    let (ex, ey) = (cx - ml, cy - mt);
    let (ew, eh) = (cw + ml + mr, ch + mt + mb);
    let ox = (ex * scale).floor();
    let oy = (ey * scale).floor();
    let aw = (((ex + ew) * scale).ceil() - ox).max(1.0) as u32;
    let ah = (((ey + eh) * scale).ceil() - oy).max(1.0) as u32;
    (aw, ah)
}

/// Computes a bit-exact overlap copy + exposed-strip render plan when a
/// quiescent cached scroll container crosses its overscan boundary.
///
/// Returns `None` when:
/// - the content shift between old and new RTTs is not an exact whole pixel,
/// - placement and coverage did not change (in-place damage handles that with
///   zero sibling texture or copy),
/// - the safe overlapping region covers less than 25% of the new active area.
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_scroll_strip_copy(
    old_bounds: [f32; 4],
    old_coverage: [f32; 4],
    old_offset: (f32, f32),
    old_active: (u32, u32),
    new_bounds: [f32; 4],
    new_coverage: [f32; 4],
    new_offset: (f32, f32),
    new_active: (u32, u32),
    new_tex_dims: (u32, u32),
    scale: f32,
) -> Option<ScrollStripCopy> {
    if scale <= 0.0 || !scale.is_finite() {
        return None;
    }
    let (old_aw, old_ah) = old_active;
    let (new_aw, new_ah) = (
        new_active.0.min(new_tex_dims.0),
        new_active.1.min(new_tex_dims.1),
    );
    if old_aw == 0 || old_ah == 0 || new_aw == 0 || new_ah == 0 {
        return None;
    }

    let old_ox = ((old_bounds[0] - old_coverage[0]) * scale).floor();
    let old_oy = ((old_bounds[1] - old_coverage[1]) * scale).floor();
    let new_ox = ((new_bounds[0] - new_coverage[0]) * scale).floor();
    let new_oy = ((new_bounds[1] - new_coverage[1]) * scale).floor();

    let delta_tx_f = ((new_bounds[0] - old_bounds[0]) + (new_offset.0 - old_offset.0)) * scale
        - (new_ox - old_ox);
    let delta_ty_f = ((new_bounds[1] - old_bounds[1]) + (new_offset.1 - old_offset.1)) * scale
        - (new_oy - old_oy);
    if !delta_tx_f.is_finite() || !delta_ty_f.is_finite() {
        return None;
    }
    let delta_tx_r = delta_tx_f.round();
    let delta_ty_r = delta_ty_f.round();
    if (delta_tx_f - delta_tx_r).abs() >= 1e-3 || (delta_ty_f - delta_ty_r).abs() >= 1e-3 {
        return None;
    }
    let delta_tx = delta_tx_r as i64;
    let delta_ty = delta_ty_r as i64;

    if delta_tx == 0 && delta_ty == 0 && old_coverage == new_coverage && old_offset == new_offset {
        return None;
    }

    let mut dst_x0 = delta_tx.max(0);
    let mut dst_y0 = delta_ty.max(0);
    let mut dst_x1 = (delta_tx + old_aw as i64).min(new_aw as i64);
    let mut dst_y1 = (delta_ty + old_ah as i64).min(new_ah as i64);

    // Inset edges where the new coverage extends strictly past the old coverage
    // in content space so fractional old clip borders and 1px SDF/glyph AA
    // fringes at the old boundary are cleanly re-rendered in the strip.
    let old_content_x0 = -old_coverage[0] - old_offset.0;
    let old_content_x1 = old_bounds[2] + old_coverage[2] - old_offset.0;
    let old_content_y0 = -old_coverage[1] - old_offset.1;
    let old_content_y1 = old_bounds[3] + old_coverage[3] - old_offset.1;
    let new_content_x0 = -new_coverage[0] - new_offset.0;
    let new_content_x1 = new_bounds[2] + new_coverage[2] - new_offset.0;
    let new_content_y0 = -new_coverage[1] - new_offset.1;
    let new_content_y1 = new_bounds[3] + new_coverage[3] - new_offset.1;

    const SEAM_INSET: i64 = 2;
    if new_content_x0 < old_content_x0 - 1e-3 {
        dst_x0 += SEAM_INSET;
    }
    if new_content_x1 > old_content_x1 + 1e-3 {
        dst_x1 -= SEAM_INSET;
    }
    if new_content_y0 < old_content_y0 - 1e-3 {
        dst_y0 += SEAM_INSET;
    }
    if new_content_y1 > old_content_y1 + 1e-3 {
        dst_y1 -= SEAM_INSET;
    }

    if dst_x1 <= dst_x0 || dst_y1 <= dst_y0 {
        return None;
    }
    let copy_w = (dst_x1 - dst_x0) as u32;
    let copy_h = (dst_y1 - dst_y0) as u32;
    let copy_area = copy_w as u64 * copy_h as u64;
    let new_area = new_aw as u64 * new_ah as u64;
    if new_area == 0 || copy_area.saturating_mul(4) < new_area {
        return None;
    }

    let src_x0 = dst_x0 - delta_tx;
    let src_y0 = dst_y0 - delta_ty;
    if src_x0 < 0 || src_y0 < 0 {
        return None;
    }
    let src_x = src_x0 as u32;
    let src_y = src_y0 as u32;
    let dst_x = dst_x0 as u32;
    let dst_y = dst_y0 as u32;
    if src_x.saturating_add(copy_w) > old_aw || src_y.saturating_add(copy_h) > old_ah {
        return None;
    }

    // Extend strip bounds by 1 guard texel into unused bucket padding so a
    // recycled texture never leaks stale texels across bilinear edges.
    let strip_w = new_aw.saturating_add(1).min(new_tex_dims.0);
    let strip_h = new_ah.saturating_add(1).min(new_tex_dims.1);
    let dst_x1_u = dst_x + copy_w;
    let dst_y1_u = dst_y + copy_h;

    let mut strips = [[0u32; 4]; 4];
    let mut strip_count = 0usize;
    if dst_y > 0 {
        strips[strip_count] = [0, 0, strip_w, dst_y];
        strip_count += 1;
    }
    if dst_y1_u < strip_h {
        strips[strip_count] = [0, dst_y1_u, strip_w, strip_h - dst_y1_u];
        strip_count += 1;
    }
    if dst_x > 0 {
        strips[strip_count] = [0, dst_y, dst_x, copy_h];
        strip_count += 1;
    }
    if dst_x1_u < strip_w {
        strips[strip_count] = [dst_x1_u, dst_y, strip_w - dst_x1_u, copy_h];
        strip_count += 1;
    }

    Some(ScrollStripCopy {
        src_origin: [src_x, src_y],
        dst_origin: [dst_x, dst_y],
        copy_size: [copy_w, copy_h],
        strips,
        strip_count,
    })
}

impl ContentLayerCache {
    /// Creates a new empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the per-container content epochs for the upcoming render call.
    pub(crate) fn set_frame_epochs(&mut self, epochs: std::collections::HashMap<String, u64>) {
        self.frame_epochs = epochs;
    }

    /// Sets the per-container non-quiescent override for the upcoming render call.
    pub(crate) fn set_frame_non_quiescent(
        &mut self,
        non_quiescent: Option<std::collections::HashSet<String>>,
    ) {
        self.frame_non_quiescent = non_quiescent;
    }

    /// Sets scroll containers blocked from overscan-crossing strip copy on the
    /// upcoming render call (for example because an uncached descendant scroll
    /// container moved).
    pub(crate) fn set_frame_strip_blocked(&mut self, blocked: std::collections::HashSet<String>) {
        self.frame_strip_blocked = blocked;
    }

    /// Returns whether `key` is blocked from overscan-crossing strip copy on
    /// the current frame.
    #[inline]
    pub(crate) fn is_strip_reuse_blocked(&self, key: &str) -> bool {
        self.frame_strip_blocked.contains(key)
    }

    /// Clears transient per-frame epochs and quiescence overrides after a render call completes.
    pub(crate) fn clear_frame_epochs(&mut self) {
        self.frame_epochs.clear();
        self.frame_non_quiescent = None;
        self.frame_strip_blocked.clear();
    }

    /// Returns whether scroll container `key` is quiescent on the current frame.
    #[inline]
    pub(crate) fn is_frame_quiescent(&self, key: &str, fallback_quiescent: bool) -> bool {
        match &self.frame_non_quiescent {
            Some(dirty) => !dirty.contains(key),
            None => fallback_quiescent,
        }
    }

    /// Returns the content epoch for `key` on the current frame, falling back
    /// to `fallback_rebuild` when no per-container epoch was recorded.
    pub(crate) fn epoch_for(&self, key: &str, fallback_rebuild: u64) -> u64 {
        self.frame_epochs
            .get(key)
            .copied()
            .unwrap_or(fallback_rebuild)
    }

    /// Gets or creates a content layer entry for the given scroll container key.
    pub fn get_or_create(&mut self, key: &str) -> &mut ContentLayerEntry {
        self.entries.entry(key.to_string()).or_default()
    }

    /// Gets an existing content layer entry.
    pub fn get(&self, key: &str) -> Option<&ContentLayerEntry> {
        self.entries.get(key)
    }

    /// Returns the set of keys with valid caches for the given rebuild counter.
    ///
    /// An entry is valid only if its texture exists, its content epoch
    /// matches, and it was rendered on a quiescent frame — an in-motion
    /// snapshot must not be served once motion stops, or content rests
    /// short of its true offset and instant style flips never appear.
    pub fn valid_keys(&self, rebuild_counter: u64) -> std::collections::HashSet<String> {
        self.entries
            .iter()
            .filter(|(_, entry)| {
                entry.target.is_some()
                    && entry.rendered_at_rebuild == rebuild_counter
                    && entry.quiescent
                    && entry.textures_unchanged()
            })
            .map(|(key, _)| key.clone())
            .collect()
    }

    /// Returns the keys whose cached textures can serve *this frame* — the
    /// per-container validity decision (architecture decision 1).
    ///
    /// A key is valid iff its entry passes [`ContentLayerEntry::is_valid`]
    /// at the container's current interpolated offset (epoch + quiescent +
    /// offset-within-coverage), **and** no descendant view's scroll offset is
    /// stale relative to what the texture holds (descendant offsets are
    /// content — decision 5), **and** every descendant cached container is
    /// itself valid (an outer skip would make an inner re-render impossible —
    /// decision 6).
    pub fn valid_keys_for_frame(
        &self,
        tree: &crate::layout::ViewTree,
        alpha: f32,
        rebuild_counter: u64,
        scale: f32,
    ) -> std::collections::HashSet<String> {
        let stale_scrolled = tree.scroll_views_with_unbaked_offsets(alpha);
        // Cached scroll containers render into their own RTTs rather than into
        // an ancestor's RTT, so a valid cached descendant scrolling within its
        // own coverage does not stale an outer container's pixels. If that
        // descendant is invalid this frame, the nesting rule below still
        // invalidates its ancestors.
        let cached_ids: std::collections::HashSet<crate::ViewId> = self
            .entries
            .keys()
            .filter_map(|k| tree.find_view_by_key(k))
            .collect();
        let uncached_stale_scrolled: Vec<crate::ViewId> = stale_scrolled
            .into_iter()
            .filter(|vid| !cached_ids.contains(vid))
            .collect();

        let mut valid: std::collections::HashSet<String> = self
            .entries
            .iter()
            .filter(|(key, entry)| {
                let Some(id) = tree.find_view_by_key(key) else {
                    // The container left the tree; the entry ages out via
                    // eviction and must not be served meanwhile.
                    return false;
                };
                let offset = tree
                    .get_scroll_offset_interpolated(id, alpha)
                    .unwrap_or((0.0, 0.0));
                // Settle re-render (decision 7): blits snap their source
                // window to whole physical pixels, so a *fractional* pixel
                // delta shows content up to half a pixel off — imperceptible
                // in motion, wrong at rest. A container resting at a
                // fractional delta from its canonical offset re-renders
                // once, exactly there, making resting content pixel-perfect
                // (including subpixel-positioned text). Integer deltas are
                // exact 1:1 texel copies and keep serving at rest — a
                // wheel-stepped scroll that pauses between events must not
                // re-render on every pause.
                let dx_px = (entry.rendered_offset.0 - offset.0) * scale;
                let dy_px = (entry.rendered_offset.1 - offset.1) * scale;
                let blit_is_exact =
                    (dx_px - dx_px.round()).abs() < 1e-3 && (dy_px - dy_px.round()).abs() < 1e-3;
                let resting_inexact = tree.scroll_offset_at_rest(id) && !blit_is_exact;
                let container_epoch = if rebuild_counter == tree.rebuild_counter() {
                    tree.content_epoch_for_key(key)
                } else {
                    rebuild_counter
                };
                let (size_matches, resting_origin_inexact) = match tree
                    .rendered_unrotated_bounds(id, alpha)
                {
                    Some(b) => {
                        let size_ok = entry.rendered_bounds_size == (0.0, 0.0)
                            || ((b.width - entry.rendered_bounds_size.0).abs() < 0.5
                                && (b.height - entry.rendered_bounds_size.1).abs() < 0.5);
                        let origin_inexact = if tree.has_active_offset_transform_for(id)
                            || !tree.ancestors_scroll_at_rest(id)
                        {
                            false
                        } else {
                            let fx0 = (entry.rendered_bounds_origin.0 - entry.coverage[0]) * scale;
                            let fx1 = (b.x - entry.coverage[0]) * scale;
                            let fy0 = (entry.rendered_bounds_origin.1 - entry.coverage[1]) * scale;
                            let fy1 = (b.y - entry.coverage[1]) * scale;
                            let dx_shift = (fx1 - fx0) - (fx1.floor() - fx0.floor());
                            let dy_shift = (fy1 - fy0) - (fy1.floor() - fy0.floor());
                            dx_shift.abs() >= 1e-3 || dy_shift.abs() >= 1e-3
                        };
                        (size_ok, origin_inexact)
                    }
                    None => (entry.rendered_bounds_size == (0.0, 0.0), false),
                };
                entry.is_valid(offset, container_epoch)
                    && size_matches
                    && !resting_inexact
                    && !resting_origin_inexact
                    && !uncached_stale_scrolled
                        .iter()
                        .any(|&vid| vid != id && tree.view_bakes_into_scroll_container(vid, key))
            })
            .map(|(key, _)| key.clone())
            .collect();

        // Nesting rule: an invalid container invalidates every cached
        // ancestor — the ancestors' walk must descend so the inner container
        // can re-render. One pass suffices: any ancestor of a removed outer
        // is also an ancestor of the inner key that caused the removal.
        for key in self.entries.keys() {
            if !valid.contains(key) {
                valid.retain(|candidate| !tree.key_has_strict_ancestor(key, candidate));
            }
        }
        valid
    }

    /// Gets a mutable reference to an existing content layer entry.
    pub(crate) fn get_mut(&mut self, key: &str) -> Option<&mut ContentLayerEntry> {
        self.entries.get_mut(key)
    }

    /// Retains every entry drawn on `frame` and keeps recently undrawn
    /// texture-backed entries warm in an LRU grace pool bounded by
    /// `grace_texels` and `max_idle_frames`.
    ///
    /// Entries drawn this frame have their `last_drawn_frame` stamped to
    /// `frame` and are never evicted. Undrawn entries without a GPU texture
    /// (or older than `max_idle_frames`) are dropped immediately; remaining
    /// undrawn entries are kept most-recently-drawn first while their combined
    /// texels fit within `grace_texels`.
    ///
    /// Returns the number of entries dropped — callers must clear any
    /// bind-group cache keyed on dropped texture view addresses when `> 0`.
    pub(crate) fn retain_drawn_with_grace(
        &mut self,
        drawn: &[String],
        frame: u64,
        max_idle_frames: u64,
        grace_texels: u64,
    ) -> usize {
        let before = self.entries.len();
        let mut inactive: Vec<(String, u64, u64)> = Vec::new();
        let mut drop_keys: Vec<String> = Vec::new();

        for (key, entry) in &mut self.entries {
            if drawn.contains(key) {
                entry.last_drawn_frame = frame;
            } else {
                let Some(ref target) = entry.target else {
                    drop_keys.push(key.clone());
                    continue;
                };
                if frame.saturating_sub(entry.last_drawn_frame) >= max_idle_frames {
                    drop_keys.push(key.clone());
                } else {
                    inactive.push((key.clone(), entry.last_drawn_frame, target.texels()));
                }
            }
        }

        for key in drop_keys {
            self.entries.remove(&key);
        }

        let total_inactive_texels: u64 = inactive.iter().map(|(_, _, t)| *t).sum();
        if total_inactive_texels > grace_texels {
            // Keep most-recently-drawn inactive entries first.
            inactive.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let mut kept_texels = 0u64;
            for (key, _, texels) in inactive {
                if kept_texels.saturating_add(texels) <= grace_texels {
                    kept_texels = kept_texels.saturating_add(texels);
                } else {
                    self.entries.remove(&key);
                }
            }
        }

        before - self.entries.len()
    }

    /// Returns the number of cached entries.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Clears all cached entries. Call on viewport resize or swapchain recreation.
    #[cfg(any(feature = "text", test))]
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Drains owned RTT targets from all entries and clears the cache,
    /// allowing the compositor to recycle matching bucketed textures across a
    /// viewport resize without keeping stale cache metadata.
    pub(crate) fn drain_targets_and_clear(&mut self) -> Vec<Arc<ViewTreeTarget>> {
        self.entries
            .drain()
            .filter_map(|(_, entry)| entry.target)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a dummy target for unit tests. This uses a real wgpu device
    /// via the headless backend so the Arc<ViewTreeTarget> is genuine.
    fn dummy_target() -> Arc<ViewTreeTarget> {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).software();
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("dummy GPU for content_layer tests");
        Arc::new(
            ViewTreeTarget::new(ctx.device(), wgpu::TextureFormat::Bgra8Unorm, 64, 64)
                .expect("a 64-texel target"),
        )
    }

    /// Sets a dummy target on the entry so `target.is_some()` checks pass.
    fn with_target(entry: &mut ContentLayerEntry) {
        entry.target = Some(dummy_target());
    }

    #[test]
    fn non_quiescent_render_never_validates() {
        let mut cache = ContentLayerCache::new();
        let entry = cache.get_or_create("scroller");
        with_target(entry);

        // In-motion render: serves this frame's blit, but is a snapshot.
        entry.mark_rendered((0.0, -50.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 3, false);
        assert!(
            !cache.valid_keys(3).contains("scroller"),
            "an in-motion snapshot must not be served on later frames"
        );

        // The settle re-render on the first quiescent frame validates it.
        cache
            .get_mut("scroller")
            .expect("entry exists")
            .mark_rendered((0.0, -100.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 3, true);
        assert!(cache.valid_keys(3).contains("scroller"));
    }

    #[test]
    fn new_entry_has_no_target() {
        let entry = ContentLayerEntry::new();
        assert!(entry.target.is_none());
        assert!(!entry.is_valid((0.0, 0.0), 0));
    }

    #[test]
    fn valid_after_render() {
        let mut entry = ContentLayerEntry::new();
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 5, true);

        // Same rebuild counter, same offset → valid
        assert!(entry.is_valid((0.0, 100.0), 5));

        // Small scroll within the vertical coverage → still valid
        assert!(entry.is_valid((0.0, 200.0), 5)); // 100px delta < 300px margin
        assert!(entry.is_valid((0.0, 0.0), 5)); // 100px the other way, also covered

        // Horizontal coverage is zero (unscrollable axis): any x drift is out.
        assert!(!entry.is_valid((10.0, 100.0), 5));
    }

    #[test]
    fn invalid_after_rebuild() {
        let mut entry = ContentLayerEntry::new();
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 5, true);

        // Rebuild counter advanced → invalid
        assert!(!entry.is_valid((0.0, 100.0), 6));
    }

    #[test]
    fn invalid_when_scroll_past_overscan() {
        let mut entry = ContentLayerEntry::new();
        with_target(&mut entry);
        entry.mark_rendered((0.0, 0.0), (0.0, 0.0), [0.0, 0.0, 0.0, 300.0], 5, true);

        // Scroll down 400px (offset -400) — exceeds the 300px trailing margin
        assert!(!entry.is_valid((0.0, -400.0), 5));

        // Coverage is asymmetric: rendered at the top of the list, there is
        // no leading margin, so any upward drift is out too.
        assert!(!entry.is_valid((0.0, 10.0), 5));
    }

    #[test]
    fn cache_get_or_create() {
        let mut cache = ContentLayerCache::new();
        assert!(cache.is_empty());

        let entry = cache.get_or_create("scroller-1");
        with_target(entry);
        entry.mark_rendered((0.0, 0.0), (0.0, 0.0), [0.0; 4], 1, true);

        assert_eq!(cache.len(), 1);
        assert!(cache.get("scroller-1").is_some());
        assert!(cache.get("nonexistent").is_none());
    }

    #[test]
    fn entries_of_containers_the_frame_did_not_draw_are_dropped() {
        let mut cache = ContentLayerCache::new();
        for key in ["drawn", "gone"] {
            cache
                .get_or_create(key)
                .mark_rendered((0.0, 0.0), (0.0, 0.0), [0.0; 4], 1, true);
        }

        let drawn = ["drawn".to_string()];
        assert_eq!(cache.retain_drawn_with_grace(&drawn, 1, 0, 0), 1);
        assert!(cache.get("drawn").is_some());
        assert!(cache.get("gone").is_none());

        // Nothing further to drop — callers use the count to decide whether
        // address-keyed bind-group caches must be cleared.
        assert_eq!(cache.retain_drawn_with_grace(&drawn, 2, 0, 0), 0);
    }

    #[test]
    fn blit_source_window_tracks_position_within_coverage() {
        let mut entry = ContentLayerEntry::new();
        with_target(&mut entry);
        // Container at window (10, 20), rendered at offset -300 with 300px
        // coverage both ways: texture rows [0, 900) cover content rows
        // [0, 900) (position 300 − coverage 300 = 0).
        entry.mark_rendered((0.0, -300.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 1, true);
        let dest = [10.0, 20.0, 400.0, 300.0];

        // At the canonical offset the window sits after the leading margin.
        let src = entry.blit_source_window((0.0, -300.0), dest, (10.0, 20.0), 1.0);
        assert_eq!(src, [0.0, 300.0, 400.0, 300.0]);

        // Scrolling down 100px (offset -400) moves the window down 100 rows.
        let src = entry.blit_source_window((0.0, -400.0), dest, (10.0, 20.0), 1.0);
        assert_eq!(src, [0.0, 400.0, 400.0, 300.0]);

        // Scrolling up consumes the leading margin.
        let src = entry.blit_source_window((0.0, 0.0), dest, (10.0, 20.0), 1.0);
        assert_eq!(src, [0.0, 0.0, 400.0, 300.0]);
    }

    /// Where a served frame files a record is where the blit puts the texel
    /// the render drew it on: scrolled within coverage, at fractional
    /// offsets and scales, and with the container itself moved by an outer
    /// scroll.
    #[cfg(feature = "text")]
    #[test]
    fn served_shift_lands_a_record_on_its_pixels() {
        let margins = [30.0, 300.0, 30.0, 300.0];
        // (scale, bounds at render, bounds now, offset at render, offset now)
        let cases = [
            (
                1.0,
                (10.0, 20.0),
                (10.0, 20.0),
                (0.0, -100.0),
                (0.0, -140.0),
            ),
            (
                2.0,
                (10.25, 20.5),
                (10.25, 20.5),
                (0.0, -100.0),
                (0.0, -137.5),
            ),
            (
                1.5,
                (10.0, 20.0),
                (10.0, -15.0),
                (0.0, -100.0),
                (0.0, -100.0),
            ),
            (
                2.0,
                (3.3, 7.7),
                (3.3, -30.1),
                (-5.0, -100.0),
                (-25.25, -60.0),
            ),
        ];
        for (scale, rendered_bounds, bounds, rendered_offset, offset) in cases {
            let mut entry = ContentLayerEntry::new();
            entry.mark_rendered(rendered_offset, rendered_bounds, margins, 1, true);
            // A point drawn at `drawn` (window space) at render lands on this
            // texel of the texture, whose origin the render floored.
            let drawn = (40.0, 75.0);
            let origin = |b: f32, m: f32| ((b - m) * scale).floor();
            let texel = (
                drawn.0 * scale - origin(rendered_bounds.0, margins[0]),
                drawn.1 * scale - origin(rendered_bounds.1, margins[1]),
            );
            let dest = [12.0, 34.0, 100.0, 80.0];
            let src = entry.blit_source_window(offset, dest, bounds, scale);
            let shown = (
                (dest[0] + texel.0 - src[0]) / scale,
                (dest[1] + texel.1 - src[1]) / scale,
            );
            let (dx, dy) = entry.served_shift(offset, bounds, scale);
            assert!(
                (drawn.0 + dx - shown.0).abs() < 1e-3 && (drawn.1 + dy - shown.1).abs() < 1e-3,
                "scale {scale}: filed at {:?}, shown at {shown:?}",
                (drawn.0 + dx, drawn.1 + dy)
            );
        }
    }

    #[test]
    fn blit_source_window_snaps_to_whole_physical_pixels() {
        let mut entry = ContentLayerEntry::new();
        with_target(&mut entry);
        entry.mark_rendered((0.0, -300.0), (0.0, 0.0), [0.0, 300.0, 0.0, 300.0], 1, true);
        let dest = [0.0, 0.0, 800.0, 600.0];

        // At scale 2, a fractional logical delta of 50.2px is 100.4 physical
        // pixels — snapped to 100 so the blit copies texels 1:1 instead of
        // resampling (decision 7).
        let src = entry.blit_source_window((0.0, -350.2), dest, (0.0, 0.0), 2.0);
        assert_eq!(src[1], 600.0 + 100.0);

        // 100.6 physical pixels snap the other way.
        let src = entry.blit_source_window((0.0, -350.3), dest, (0.0, 0.0), 2.0);
        assert_eq!(src[1], 600.0 + 101.0);
    }

    // =========================================================================
    // Frame-sequence tests: the renderer/compositor validity protocol
    // =========================================================================
    //
    // These drive (bypass decision, scene generation, quiescent marking)
    // through real ViewTree + InteractionContext + ContentLayerCache state,
    // frame by frame — the data-pipeline check for the settled-frame bug:
    // an in-motion snapshot must never be served once motion stops, and the
    // first quiescent frame must re-render exactly once at the final offset.

    mod frame_sequence {
        use super::*;
        use crate::api::{Color, Overflow, Style, StyleOverride, Transition, View};
        use crate::layout::{InteractionContext, ViewTree};

        /// What one simulated frame did, as the compositor would see it.
        struct FrameOutcome {
            /// Containers re-rendered this frame (fresh quad groups present).
            fresh: Vec<(String, (f32, f32))>,
            /// Whether the frame was quiescent (no bypass condition).
            quiescent: bool,
        }

        /// Runs one frame of the renderer/compositor protocol:
        /// bypass decision → scene generation → RTT re-render + marking.
        fn drive_frame(
            tree: &mut ViewTree,
            state: &mut InteractionContext,
            cache: &mut ContentLayerCache,
            target: &Arc<ViewTreeTarget>,
            alpha: f32,
            rebuild: u64,
        ) -> FrameOutcome {
            let quiescent = !tree.should_bypass_content_caches(state);
            let cached_keys = if quiescent {
                cache.valid_keys_for_frame(tree, alpha, rebuild, 1.0)
            } else {
                std::collections::HashSet::new()
            };
            let scene = tree.generate_clipped_scene_with_cache(state, alpha, &cached_keys);
            state.clear_state_changed();

            let mut fresh = Vec::new();
            for sc in &scene.scroll_containers {
                let has_fresh_quads = scene
                    .quad_groups
                    .iter()
                    .any(|g| g.scroll_container_key.as_deref() == Some(sc.key.as_str()));
                if has_fresh_quads {
                    let entry = cache.get_or_create(&sc.key);
                    entry.target = Some(Arc::clone(target));
                    entry.rendered_bounds_size = (sc.bounds[2], sc.bounds[3]);
                    entry.mark_rendered(
                        sc.offset,
                        (sc.bounds[0], sc.bounds[1]),
                        sc.overscan,
                        rebuild,
                        quiescent,
                    );
                    fresh.push((sc.key.clone(), sc.offset));
                }
            }
            FrameOutcome { fresh, quiescent }
        }

        fn scroller_tree(hover_transition: Option<Transition>) -> ViewTree {
            let mut item = View::new().key("item").style(
                Style::new()
                    .width(200.0)
                    .height(600.0)
                    .background(Color::srgb(0.2, 0.4, 0.6)),
            );
            if let Some(t) = hover_transition {
                item = item
                    .hover_style(StyleOverride::new().background(Color::srgb(0.8, 0.2, 0.2)))
                    .hover_transition(t);
            }
            let scroller = View::new()
                .key("scroller")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(item);
            let root = View::new()
                .style(Style::new().width(400.0).height(400.0))
                .child(scroller);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 400.0).expect("layout");
            tree
        }

        #[test]
        fn scroll_within_coverage_serves_cache_past_coverage_recanonicalizes() {
            let target = dummy_target();
            let mut tree = scroller_tree(None);
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            // Frame 1: initial render — canonical offset (0,0); at the top of
            // the list coverage extends half a viewport downward only.
            let margin = 100.0 * DEFAULT_OVERSCAN_FACTOR;
            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f1.quiescent && f1.fresh == vec![("scroller".to_owned(), (0.0, 0.0))]);
            assert_eq!(
                cache.get("scroller").expect("entry").coverage,
                [0.0, 0.0, 0.0, margin]
            );

            // Scroll within coverage (window rows [30,130) ⊆ covered [0,150)):
            // scroll motion is not a bypass, the container stays valid, and
            // nothing re-renders — the blit serves the frame.
            tree.set_scroll_offset_by_key("scroller", 0.0, -30.0);
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f2.quiescent, "scroll motion alone must not bypass");
            assert!(
                f2.fresh.is_empty(),
                "scroll within coverage must produce zero fresh quad groups"
            );

            // Past coverage (window rows [150,250) ⊄ [0,150)): this container
            // — alone — re-renders at the new canonical offset, with full
            // coverage both ways now that content exists on both sides.
            tree.tick_scroll_offsets();
            tree.set_scroll_offset_by_key("scroller", 0.0, -150.0);
            let f3 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f3.quiescent);
            assert_eq!(
                f3.fresh,
                vec![("scroller".to_owned(), (0.0, -150.0))],
                "past coverage must re-render at the new canonical offset"
            );
            assert_eq!(
                cache.get("scroller").expect("entry").coverage,
                [0.0, margin, 0.0, margin]
            );

            // Steady state — and scrolling back within the new coverage —
            // keep serving the cache.
            tree.tick_scroll_offsets();
            let f4 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f4.quiescent && f4.fresh.is_empty());
            tree.set_scroll_offset_by_key("scroller", 0.0, -120.0);
            let f5 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f5.fresh.is_empty(),
                "back-scroll within coverage serves the cache"
            );
        }

        #[test]
        fn fractional_rest_rerenders_exactly_once_at_rest_offset() {
            // A fling that rests at a fractional offset: in motion the
            // snapped blit serves every frame; the first at-rest frame
            // re-renders once at the exact rest offset (decision 7), then
            // steady state serves the cache again. Integer rests never
            // re-render — the snapped blit is already a 1:1 texel copy.
            let target = dummy_target();
            let mut tree = scroller_tree(None);
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(f1.fresh.len(), 1, "initial render");

            // Fling: offsets advance each tick; frames render mid-flight at
            // alpha 0.5. All within coverage → all served by the blit.
            tree.set_scroll_offset_by_key("scroller", 0.0, -40.0);
            for target_offset in [-60.0, -75.5] {
                let f = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.5, rebuild);
                assert!(
                    f.fresh.is_empty(),
                    "in-motion frames within coverage serve the blit"
                );
                tree.tick_scroll_offsets();
                tree.set_scroll_offset_by_key("scroller", 0.0, target_offset);
            }

            // Motion stops: prev == current == -75.5, a fractional delta
            // from the canonical offset (0). Exactly one exact re-render.
            tree.tick_scroll_offsets();
            let settle = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.7, rebuild);
            assert_eq!(
                settle.fresh,
                vec![("scroller".to_owned(), (0.0, -75.5))],
                "fractional rest must re-render once at the exact rest offset"
            );

            // Steady state serves the re-centred cache.
            let f = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.2, rebuild);
            assert!(f.fresh.is_empty());

            // An integer rest (delta -75.5 → -100.5 is fractional; use a
            // whole-pixel move instead) keeps serving without a re-render.
            tree.set_scroll_offset_by_key("scroller", 0.0, -105.5);
            tree.tick_scroll_offsets();
            let f = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f.fresh.is_empty(),
                "an integer-delta rest is an exact texel copy — no re-render"
            );
        }

        #[test]
        fn descendant_offset_change_rerenders_container() {
            // A plain (non-cached) scroller nested inside the cached
            // container: its offset is *content* (decision 5) — any change
            // must re-render the container, even though the container's own
            // offset never moved.
            let inner = View::new()
                .key("inner")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(80.0)
                        .column()
                        .overflow(Overflow::Scroll),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(200.0)
                            .height(400.0)
                            .background(Color::srgb(0.5, 0.3, 0.2)),
                    ),
                );
            let scroller = View::new()
                .key("scroller")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(inner);
            let root = View::new()
                .style(Style::new().width(400.0).height(400.0))
                .child(scroller);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 400.0).expect("layout");

            let target = dummy_target();
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(f1.fresh.len(), 1, "initial render");
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f2.fresh.is_empty(), "steady state serves the cache");

            tree.set_scroll_offset_by_key("inner", 0.0, -40.0);
            let f3 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(
                f3.fresh.len(),
                1,
                "a descendant offset change must re-render the container"
            );

            let f4 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f4.fresh.is_empty(),
                "steady again once the change is absorbed"
            );
        }

        #[test]
        fn invalid_inner_container_prevents_outer_skip() {
            // Nested *cached* containers: when the inner one can't be served
            // (scrolled past its coverage), the outer must not be skipped —
            // an outer skip would make the inner re-render impossible
            // (decision 6).
            let inner = View::new()
                .key("inner")
                .style(
                    Style::new()
                        .width(150.0)
                        .height(50.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(150.0)
                            .height(400.0)
                            .background(Color::srgb(0.1, 0.5, 0.4)),
                    ),
                );
            let header = View::new().key("header").style(
                Style::new()
                    .width(200.0)
                    .height(30.0)
                    .background(Color::srgb(0.7, 0.7, 0.2)),
            );
            let outer = View::new()
                .key("outer")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(header)
                .child(inner);
            let root = View::new()
                .style(Style::new().width(400.0).height(400.0))
                .child(outer);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 400.0).expect("layout");

            let target = dummy_target();
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(f1.fresh.len(), 2, "both containers render initially");
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f2.fresh.is_empty(),
                "both served from cache at steady state"
            );

            // Scroll the inner container past its coverage (viewport 50,
            // coverage 50 downward → offset -120 is out).
            tree.set_scroll_offset_by_key("inner", 0.0, -120.0);
            let f3 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            let fresh_keys: Vec<&str> = f3.fresh.iter().map(|(k, _)| k.as_str()).collect();
            assert!(
                fresh_keys.contains(&"inner"),
                "the invalid inner container re-renders"
            );
            assert!(
                fresh_keys.contains(&"outer"),
                "the outer container must not be skipped while the inner is invalid"
            );
        }

        #[test]
        fn scrolling_cached_inner_within_coverage_keeps_outer_cache_valid() {
            // Nested *cached* containers: when the inner one scrolls within its
            // own overscan coverage, it renders from its own RTT so neither the
            // inner nor the outer container should re-render.
            let inner = View::new()
                .key("inner")
                .style(
                    Style::new()
                        .width(150.0)
                        .height(50.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(
                    View::new().style(
                        Style::new()
                            .width(150.0)
                            .height(400.0)
                            .background(Color::srgb(0.1, 0.5, 0.4)),
                    ),
                );
            let header = View::new().key("header").style(
                Style::new()
                    .width(200.0)
                    .height(30.0)
                    .background(Color::srgb(0.7, 0.7, 0.2)),
            );
            let outer = View::new()
                .key("outer")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(header)
                .child(inner);
            let root = View::new()
                .style(Style::new().width(400.0).height(400.0))
                .child(outer);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 400.0).expect("layout");

            let target = dummy_target();
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(f1.fresh.len(), 2, "both containers render initially");
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f2.fresh.is_empty(),
                "both served from cache at steady state"
            );

            // Scroll inner within its 50px downward overscan coverage.
            tree.set_scroll_offset_by_key("inner", 0.0, -24.0);
            let f3 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f3.fresh.is_empty(),
                "inner scroll within coverage must serve both inner and outer from cache, got {:?}",
                f3.fresh
            );
        }

        #[test]
        fn spring_settle_rerenders_exactly_once() {
            let target = dummy_target();
            let mut tree = scroller_tree(Some(Transition::SMOOTH));
            let mut state = InteractionContext::new();
            state.init_animations_from_tree(&tree, Transition::SMOOTH);
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.0, rebuild);
            assert!(f1.quiescent && f1.fresh.len() == 1, "initial render");

            // Hover the item: the spring animates over several frames, each
            // bypassing and re-rendering; none of them validates the cache.
            state.set_hovered(Some("item"));
            let mut in_motion_frames = 0usize;
            loop {
                state.update_animations(1.0 / 60.0);
                let f = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.0, rebuild);
                if f.quiescent {
                    // First quiescent frame: the settle re-render, exactly once.
                    assert_eq!(
                        f.fresh.len(),
                        1,
                        "spring settle must re-render exactly once"
                    );
                    break;
                }
                assert_eq!(f.fresh.len(), 1, "in-motion frames re-render fresh");
                assert!(
                    !cache.valid_keys(rebuild).contains("scroller"),
                    "in-motion spring frames must not validate the cache"
                );
                in_motion_frames += 1;
                assert!(in_motion_frames < 600, "spring failed to settle");
            }
            assert!(in_motion_frames > 0, "SMOOTH spring must animate visibly");
            assert!(cache.valid_keys(rebuild).contains("scroller"));

            // Steady state: served from cache.
            let f = drive_frame(&mut tree, &mut state, &mut cache, &target, 0.0, rebuild);
            assert!(
                f.quiescent && f.fresh.is_empty(),
                "steady state serves cache"
            );
        }

        #[test]
        fn scaled_subtree_hits_cache_and_suppresses_overscan_during_zoom_and_resize() {
            let item = View::new().key("item").style(
                Style::new()
                    .width(200.0)
                    .height(600.0)
                    .background(Color::srgb(0.2, 0.4, 0.6)),
            );
            let scroller = View::new()
                .key("scroller")
                .style(
                    Style::new()
                        .width(200.0)
                        .height(100.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(true),
                )
                .child(item);
            let zoom_root = View::new()
                .key("zoom_root")
                .style(Style::new().width(300.0).height(300.0).subtree_scale(0.75))
                .child(scroller);
            let root = View::new()
                .style(Style::new().width(400.0).height(400.0))
                .child(zoom_root);
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(400.0, 400.0).expect("initial layout");
            tree.set_node_transform_by_key(
                "zoom_root",
                crate::layout::NodeTransform {
                    offset: (10.0, 20.0),
                    scale: 0.8,
                    opacity: 1.0,
                },
            );

            let target = dummy_target();
            let mut state = InteractionContext::new();
            let mut cache = ContentLayerCache::new();
            let rebuild = tree.rebuild_counter();

            // Frame 1: active NodeTransform::scale change (1.0 -> 0.8) is non-quiescent,
            // suppresses overscan to [0.0; 4], and records scaled bounds
            // (200*0.75*0.8 = 120, 100*0.75*0.8 = 60).
            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(!f1.quiescent);
            assert_eq!(f1.fresh.len(), 1);
            let entry1 = cache.get("scroller").expect("entry");
            assert!(
                (entry1.rendered_bounds_size.0 - 120.0).abs() < 0.01
                    && (entry1.rendered_bounds_size.1 - 60.0).abs() < 0.01,
                "expected scaled rendered bounds (120, 60), got {:?}",
                entry1.rendered_bounds_size
            );
            assert_eq!(
                entry1.coverage, [0.0; 4],
                "active scale change frame must suppress 3x overscan"
            );

            // Frame 2: first quiescent settle frame at steady scale 0.6 validates the
            // entry and restores full scaled overscan (60px * DEFAULT_OVERSCAN_FACTOR = 30px).
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f2.quiescent);
            assert_eq!(f2.fresh.len(), 1);
            let cov2 = cache.get("scroller").expect("entry").coverage;
            assert!(
                (cov2[3] - 60.0 * DEFAULT_OVERSCAN_FACTOR).abs() < 1.0,
                "settle frame must restore full scaled overscan, got {cov2:?}"
            );

            // Frame 3: steady non-1.0 scale (0.75 * 0.8 = 0.6) MUST hit the cache!
            let f3 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(
                f3.quiescent && f3.fresh.is_empty(),
                "steady non-1.0 scaled subtree must hit ContentLayerCache, got {:?}",
                f3.fresh
            );

            // Pure pan (offset-only NodeTransform) keeps the container quiescent under
            // `content_cache_quiescence` (mirroring FrameRenderer) and serves the cache!
            tree.set_node_transform_by_key(
                "zoom_root",
                crate::layout::NodeTransform {
                    offset: (30.0, 45.0),
                    scale: 0.8,
                    opacity: 1.0,
                },
            );
            let quiescence = tree.content_cache_quiescence(&state);
            assert!(
                tree.is_scroll_container_quiescent("scroller", &quiescence, &state),
                "pure ancestor offset pan must keep descendant scroll container quiescent"
            );
            let pan_cached = cache.valid_keys_for_frame(&tree, 1.0, rebuild, 1.0);
            assert!(
                pan_cached.contains("scroller"),
                "pure ancestor offset pan must hit ContentLayerCache"
            );
            let pan_scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &pan_cached);
            assert!(
                !pan_scene
                    .quad_groups
                    .iter()
                    .any(|g| g.scroll_container_key.as_deref() == Some("scroller")),
                "pure pan must emit zero fresh scroll quad groups"
            );

            // Active viewport resize suppresses overscan to [0.0; 4] on the resize frame.
            cache.clear();
            tree.compute_layout(480.0, 400.0).expect("resized layout");
            let f_resize = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert_eq!(f_resize.fresh.len(), 1);
            assert_eq!(
                cache.get("scroller").expect("entry").coverage,
                [0.0; 4],
                "active viewport resize frame must suppress 3x overscan"
            );
        }
    }

    fn container(
        bounds: [f32; 4],
        clip: [f32; 4],
        overscan: [f32; 4],
    ) -> crate::layout::ScrollContainerInfo {
        crate::layout::ScrollContainerInfo {
            key: "list".to_owned(),
            bounds,
            clip,
            offset: (0.0, 0.0),
            overscan,
            z: 0.0,
            clip_rounded_rect: None,
            nested_filters: 0,
            call_order: 0,
        }
    }

    /// The texture side `fit_to_device`'s caller allocates, as
    /// `scroll_rtt_geometry` computes it.
    fn texture_side(start: f32, len: f32, before: f32, after: f32, scale: f32) -> u32 {
        let origin = ((start - before) * scale).floor();
        (((start + len + after) * scale).ceil() - origin) as u32
    }

    #[test]
    fn a_container_that_fits_the_device_is_left_as_it_is() {
        let list = container(
            [0.0, 0.0, 400.0, 300.0],
            [0.0, 0.0, 400.0, 300.0],
            [0.0, 300.0, 0.0, 300.0],
        );
        let fitted = fit_to_device(&list, 1.0, 4096, [400.0, 300.0]);
        assert!(fitted.reusable);
        assert_eq!(
            (fitted.info.bounds, fitted.info.overscan),
            (list.bounds, list.overscan)
        );
    }

    /// A full-height list at 1440p: three screens of texture past a Pi's
    /// 4096 texels. The overscan shrinks, shared between the two ends.
    #[test]
    fn overscan_shrinks_to_fit_shared_between_its_ends() {
        let list = container(
            [0.0, 0.0, 2560.0, 1440.0],
            [0.0, 0.0, 2560.0, 1440.0],
            [0.0, 1440.0, 0.0, 1440.0],
        );
        let fitted = fit_to_device(&list, 1.0, 4096, [2560.0, 1440.0]);
        let [_, top, _, bottom] = fitted.info.overscan;
        assert!(fitted.reusable, "the bounds still render whole");
        assert!(
            (top - bottom).abs() < 1e-3,
            "shared evenly: {top} / {bottom}"
        );
        assert!(texture_side(0.0, 1440.0, top, bottom, 1.0) <= 4096);
        assert!(
            top + bottom > 2640.0,
            "and no more than needed: {}",
            top + bottom
        );
    }

    #[test]
    fn a_short_end_keeps_its_overscan_and_the_other_takes_the_rest() {
        let list = container(
            [0.0, 0.0, 100.0, 1000.0],
            [0.0, 0.0, 100.0, 1000.0],
            [0.0, 100.0, 0.0, 3000.0],
        );
        let fitted = fit_to_device(&list, 2.0, 4096, [100.0, 1000.0]);
        let [_, top, _, bottom] = fitted.info.overscan;
        assert_eq!(top, 100.0);
        assert!(texture_side(0.0, 1000.0, top, bottom, 2.0) <= 4096);
        assert!(bottom > 900.0, "the rest of the side: {bottom}");
    }

    /// A container taller than the device allows, scrolled partly past the
    /// window's top: only what shows renders, and the texture serves only
    /// this frame.
    #[test]
    fn bounds_longer_than_the_device_allows_are_cut_to_what_shows() {
        let list = container(
            [10.0, -200.0, 300.0, 5000.0],
            [10.0, -200.0, 300.0, 5000.0],
            [0.0, 500.0, 0.0, 500.0],
        );
        let fitted = fit_to_device(&list, 1.0, 4096, [800.0, 600.0]);
        assert!(!fitted.reusable);
        assert_eq!(fitted.info.bounds, [10.0, 0.0, 300.0, 600.0]);
        assert_eq!(fitted.info.clip, [10.0, 0.0, 300.0, 600.0]);
        assert_eq!(fitted.info.overscan, [0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_cut_container_is_held_to_its_ancestors_visible_window() {
        let list = container(
            [0.0, 0.0, 300.0, 5000.0],
            [0.0, 100.0, 300.0, 200.0],
            [0.0, 0.0, 0.0, 0.0],
        );
        let fitted = fit_to_device(&list, 1.0, 4096, [800.0, 600.0]);
        assert_eq!(
            (fitted.info.bounds[1], fitted.info.bounds[3]),
            (100.0, 200.0)
        );
    }

    #[test]
    fn retain_drawn_with_grace_keeps_recent_entries_and_evicts_past_texels_and_age() {
        let mut cache = ContentLayerCache::new();
        for key in ["panel_a", "panel_b", "panel_c"] {
            let entry = cache.get_or_create(key);
            with_target(entry);
            entry.mark_rendered((0.0, 0.0), (0.0, 0.0), [0.0; 4], 1, true);
        }
        // Frame 1: draw panel_a, panel_b, panel_c (each dummy_target is 64x64 = 4096 texels).
        let all = vec![
            "panel_a".to_string(),
            "panel_b".to_string(),
            "panel_c".to_string(),
        ];
        assert_eq!(cache.retain_drawn_with_grace(&all, 1, 10, 8192), 0);

        // Frame 2: only panel_b and panel_c drawn; panel_a is held in grace (4096 <= 8192).
        let bc = vec!["panel_b".to_string(), "panel_c".to_string()];
        assert_eq!(cache.retain_drawn_with_grace(&bc, 2, 10, 8192), 0);
        assert!(cache.get("panel_a").is_some());

        // Frame 3: only panel_c drawn; panel_b (frame 2) and panel_a (frame 1) both fit (8192 <= 8192).
        let c = vec!["panel_c".to_string()];
        assert_eq!(cache.retain_drawn_with_grace(&c, 3, 10, 8192), 0);
        assert!(cache.get("panel_a").is_some());
        assert!(cache.get("panel_b").is_some());

        // Frame 4: tighten grace budget to 4096 texels -> oldest undrawn (panel_a) evicts first.
        assert_eq!(cache.retain_drawn_with_grace(&c, 4, 10, 4096), 1);
        assert!(cache.get("panel_a").is_none());
        assert!(cache.get("panel_b").is_some());

        // Frame 12: max_idle_frames = 10 elapsed since panel_b was drawn at frame 2 -> evicts.
        assert_eq!(cache.retain_drawn_with_grace(&c, 12, 10, 4096), 1);
        assert!(cache.get("panel_b").is_none());
        assert!(cache.get("panel_c").is_some());
    }

    #[test]
    fn compute_scroll_strip_copy_vertical_down_produces_single_bottom_strip() {
        // Container [100, 50, 300, 400] at 2x scale:
        // Old render at offset 0 with [0, 0, 0, 400] overscan -> active 600x1600.
        // New render at offset -450 with [0, 400, 0, 400] overscan -> active 600x2400.
        let plan = compute_scroll_strip_copy(
            [100.0, 50.0, 300.0, 400.0],
            [0.0, 0.0, 0.0, 400.0],
            (0.0, 0.0),
            (600, 1600),
            [100.0, 50.0, 300.0, 400.0],
            [0.0, 400.0, 0.0, 400.0],
            (0.0, -450.0),
            (600, 2400),
            (600, 2400),
            2.0,
        )
        .expect("vertical overscan crossing should produce a strip plan");
        assert_eq!(plan.src_origin, [0, 100]);
        assert_eq!(plan.dst_origin, [0, 0]);
        // 1500 overlap rows minus 2px seam inset at the newly exposed bottom edge.
        assert_eq!(plan.copy_size, [600, 1498]);
        assert_eq!(plan.strip_count, 1);
        assert_eq!(plan.strips[0], [0, 1498, 600, 902]);
    }

    #[test]
    fn compute_scroll_strip_copy_vertical_up_produces_single_top_strip() {
        let plan = compute_scroll_strip_copy(
            [0.0, 0.0, 200.0, 300.0],
            [0.0, 300.0, 0.0, 300.0],
            (0.0, -600.0),
            (200, 900),
            [0.0, 0.0, 200.0, 300.0],
            [0.0, 300.0, 0.0, 300.0],
            (0.0, -350.0),
            (200, 900),
            (200, 900),
            1.0,
        )
        .expect("upward crossing should produce a strip plan");
        assert_eq!(plan.src_origin, [0, 2]);
        assert_eq!(plan.dst_origin, [0, 252]);
        assert_eq!(plan.copy_size, [200, 648]);
        assert_eq!(plan.strip_count, 1);
        assert_eq!(plan.strips[0], [0, 0, 200, 252]);
    }

    #[test]
    fn compute_scroll_strip_copy_diagonal_produces_two_disjoint_strips() {
        let plan = compute_scroll_strip_copy(
            [0.0, 0.0, 200.0, 200.0],
            [200.0, 200.0, 200.0, 200.0],
            (-200.0, -200.0),
            (600, 600),
            [0.0, 0.0, 200.0, 200.0],
            [200.0, 200.0, 200.0, 200.0],
            (-300.0, -300.0),
            (600, 600),
            (600, 600),
            1.0,
        )
        .expect("diagonal crossing should produce 2 strips");
        assert_eq!(plan.src_origin, [100, 100]);
        assert_eq!(plan.dst_origin, [0, 0]);
        assert_eq!(plan.copy_size, [498, 498]);
        assert_eq!(plan.strip_count, 2);
        // Bottom full-width strip + right partial-height strip (disjoint).
        assert_eq!(plan.strips[0], [0, 498, 600, 102]);
        assert_eq!(plan.strips[1], [498, 0, 102, 498]);
    }

    #[test]
    fn compute_scroll_strip_copy_rejects_fractional_shift_and_low_overlap() {
        // Fractional physical shift (0.5 px at scale 1.0) -> None.
        assert!(
            compute_scroll_strip_copy(
                [0.0, 0.0, 200.0, 300.0],
                [0.0, 300.0, 0.0, 300.0],
                (0.0, -300.0),
                (200, 900),
                [0.0, 0.0, 200.0, 300.0],
                [0.0, 300.0, 0.0, 300.0],
                (0.0, -550.5),
                (200, 900),
                (200, 900),
                1.0,
            )
            .is_none()
        );

        // Large jump leaving < 25% overlap -> None.
        assert!(
            compute_scroll_strip_copy(
                [0.0, 0.0, 200.0, 300.0],
                [0.0, 300.0, 0.0, 300.0],
                (0.0, -300.0),
                (200, 900),
                [0.0, 0.0, 200.0, 300.0],
                [0.0, 300.0, 0.0, 300.0],
                (0.0, -1100.0),
                (200, 900),
                (200, 900),
                1.0,
            )
            .is_none()
        );
    }

    #[test]
    fn texture_stamp_watch_invalidates_entry_on_generation_bump_or_dynamic() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};

        let mut entry = ContentLayerEntry::new();
        assert!(entry.textures_unchanged());

        let generation = Arc::new(AtomicU64::new(1));
        entry.texture_stamps.push((7, 1, Arc::clone(&generation)));
        assert!(entry.textures_unchanged());

        generation.fetch_add(1, Ordering::Relaxed);
        assert!(
            !entry.textures_unchanged(),
            "in-place generation bump must invalidate the entry"
        );

        let mut dyn_entry = ContentLayerEntry::new();
        dyn_entry.has_dynamic_texture = true;
        assert!(
            !dyn_entry.textures_unchanged(),
            "dynamic texture must never validate for reuse"
        );
    }
}
