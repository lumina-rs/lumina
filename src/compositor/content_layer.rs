//! Content layer caching for scroll containers.
//!
//! Renders static scroll content to an offscreen texture once, then scrolls
//! by blitting the texture at a new offset. Only re-renders when content
//! changes (ViewTree rebuild) or scroll moves past the overscan margin.
//!
//! # Architecture
//!
//! Each `Overflow::Scroll` container gets an independent content layer.
//! Cache entries own their render target via `Arc<ViewTreeTarget>`, so the
//! GPU texture stays alive as long as the cache entry exists — no pool index
//! bookkeeping or per-frame re-acquisition needed.
//!
//! Cache validity is determined by the ViewTree rebuild counter — all content
//! changes flow through Signal-driven rebuilds that increment this counter.
//! During active interaction (hover/pressed), the rebuild counter increments
//! and the cache falls back to direct rendering via Phase 1+2.

use std::sync::Arc;

use super::resources::ViewTreeTarget;

/// Metadata for a cached content layer associated with a scroll container.
///
/// Tracks cache validity, rendered scroll offset, and owned render target.
/// Keyed by the scroll container's stable string key (survives ViewTree rebuilds).
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ContentLayerEntry {
    /// The cached render target texture. `None` if not yet rendered.
    /// Owned via `Arc` so the GPU texture stays alive as long as the cache
    /// entry exists, independent of any pool lifecycle.
    pub target: Option<Arc<ViewTreeTarget>>,
    /// Scroll offset (x, y) when the content layer was last rendered.
    pub rendered_offset: (f32, f32),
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
    /// Viewport dimensions (width, height) in logical pixels — the
    /// container's visible window, not the texture size.
    pub viewport: (f32, f32),
    /// Coverage margins in logical pixels [left, top, right, bottom]: how far
    /// beyond the viewport the texture's content extends on each side, as
    /// rendered at [`rendered_offset`](Self::rendered_offset). Zero on axes
    /// the content can't scroll, and clamped at content edges — the top of a
    /// list has no upward coverage.
    pub coverage: [f32; 4],
}

/// Default overscan per scrolled axis, as a fraction of the viewport on each
/// side (1.0 = up to one full viewport before and after the visible window).
pub const DEFAULT_OVERSCAN_FACTOR: f32 = 1.0;

#[allow(dead_code)]
impl ContentLayerEntry {
    /// Creates a new content layer entry with no cached texture.
    pub fn new(viewport_width: f32, viewport_height: f32) -> Self {
        Self {
            target: None,
            rendered_offset: (0.0, 0.0),
            rendered_at_rebuild: 0,
            quiescent: false,
            viewport: (viewport_width, viewport_height),
            coverage: [0.0; 4],
        }
    }

    /// Returns the total texture width covered: viewport plus the horizontal
    /// coverage margins.
    pub fn texture_width(&self) -> f32 {
        self.viewport.0 + self.coverage[0] + self.coverage[2]
    }

    /// Returns the total texture height covered: viewport plus the vertical
    /// coverage margins.
    pub fn texture_height(&self) -> f32 {
        self.viewport.1 + self.coverage[1] + self.coverage[3]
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
            && -self.coverage[0] <= dx
            && dx <= self.coverage[2]
            && -self.coverage[1] <= dy
            && dy <= self.coverage[3]
    }

    /// Returns true if the scroll offset is within the overscan margin but
    /// the content needs re-rendering (rebuild counter changed).
    pub fn needs_content_rerender(&self, current_rebuild: u64) -> bool {
        self.rendered_at_rebuild != current_rebuild
    }

    /// Returns true if the scroll moved past the recorded coverage and the
    /// cached texture can't serve the new position (needs a full re-render
    /// at a new canonical offset).
    pub fn needs_offset_rerender(&self, scroll_offset: (f32, f32)) -> bool {
        let dx = self.rendered_offset.0 - scroll_offset.0;
        let dy = self.rendered_offset.1 - scroll_offset.1;
        self.target.is_some()
            && (dx < -self.coverage[0]
                || dx > self.coverage[2]
                || dy < -self.coverage[1]
                || dy > self.coverage[3])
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

    /// Records that the content layer was rendered at the given offset, with
    /// the given coverage margins, at the given rebuild counter.
    ///
    /// `quiescent` states whether the frame had no bypass condition active
    /// (see [`quiescent`](Self::quiescent)). Only quiescent renders make the
    /// entry eligible for reuse via [`ContentLayerCache::valid_keys`]; an
    /// in-motion render is a one-frame snapshot.
    pub fn mark_rendered(
        &mut self,
        scroll_offset: (f32, f32),
        coverage: [f32; 4],
        rebuild_counter: u64,
        quiescent: bool,
    ) {
        self.rendered_offset = scroll_offset;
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
}

#[allow(dead_code)]
impl ContentLayerCache {
    /// Creates a new empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Gets or creates a content layer entry for the given scroll container key.
    pub fn get_or_create(
        &mut self,
        key: &str,
        viewport_width: f32,
        viewport_height: f32,
    ) -> &mut ContentLayerEntry {
        self.entries
            .entry(key.to_string())
            .or_insert_with(|| ContentLayerEntry::new(viewport_width, viewport_height))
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
                entry.is_valid(offset, rebuild_counter)
                    && !resting_inexact
                    && !stale_scrolled
                        .iter()
                        .any(|&vid| vid != id && tree.view_is_strict_descendant_of(vid, key))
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
    pub fn get_mut(&mut self, key: &str) -> Option<&mut ContentLayerEntry> {
        self.entries.get_mut(key)
    }

    /// Removes entries whose last render is more than `max_staleness`
    /// *rebuilds* old (staleness is measured against the rebuild counter, not
    /// frames — a static scene that never rebuilds never ages its entries).
    /// Removing a scroll container from the tree requires a rebuild, so a
    /// removed container's entry falls out once the counter has advanced past
    /// the window. Returns the number of entries dropped — the caller must
    /// clear any bind-group cache keyed on the dropped textures' view
    /// addresses, which can otherwise alias a later allocation.
    pub fn evict_stale(&mut self, current_rebuild: u64, max_staleness: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|_, entry| {
            current_rebuild.saturating_sub(entry.rendered_at_rebuild) <= max_staleness
        });
        before - self.entries.len()
    }

    /// Returns the number of cached entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns true if the cache is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Clears all cached entries. Call on viewport resize or swapchain recreation.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates a dummy target for unit tests. This uses a real wgpu device
    /// via the headless backend so the Arc<ViewTreeTarget> is genuine.
    fn dummy_target() -> Arc<ViewTreeTarget> {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).force_software(true);
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("dummy GPU for content_layer tests");
        Arc::new(ViewTreeTarget::new(
            ctx.device(),
            wgpu::TextureFormat::Bgra8Unorm,
            64,
            64,
        ))
    }

    /// Sets a dummy target on the entry so `target.is_some()` checks pass.
    fn with_target(entry: &mut ContentLayerEntry) {
        entry.target = Some(dummy_target());
    }

    #[test]
    fn non_quiescent_render_never_validates() {
        let mut cache = ContentLayerCache::new();
        let entry = cache.get_or_create("scroller", 400.0, 300.0);
        with_target(entry);

        // In-motion render: serves this frame's blit, but is a snapshot.
        entry.mark_rendered((0.0, -50.0), [0.0, 300.0, 0.0, 300.0], 3, false);
        assert!(
            !cache.valid_keys(3).contains("scroller"),
            "an in-motion snapshot must not be served on later frames"
        );

        // The settle re-render on the first quiescent frame validates it.
        cache
            .get_mut("scroller")
            .expect("entry exists")
            .mark_rendered((0.0, -100.0), [0.0, 300.0, 0.0, 300.0], 3, true);
        assert!(cache.valid_keys(3).contains("scroller"));
    }

    #[test]
    fn new_entry_has_no_target() {
        let entry = ContentLayerEntry::new(400.0, 300.0);
        assert!(entry.target.is_none());
        assert!(!entry.is_valid((0.0, 0.0), 0));
    }

    #[test]
    fn valid_after_render() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), [0.0, 300.0, 0.0, 300.0], 5, true);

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
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 100.0), [0.0, 300.0, 0.0, 300.0], 5, true);

        // Rebuild counter advanced → invalid
        assert!(!entry.is_valid((0.0, 100.0), 6));
        assert!(entry.needs_content_rerender(6));
    }

    #[test]
    fn invalid_when_scroll_past_overscan() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, 0.0), [0.0, 0.0, 0.0, 300.0], 5, true);

        // Scroll down 400px (offset -400) — exceeds the 300px trailing margin
        assert!(!entry.is_valid((0.0, -400.0), 5));
        assert!(entry.needs_offset_rerender((0.0, -400.0)));

        // Coverage is asymmetric: rendered at the top of the list, there is
        // no leading margin, so any upward drift is out too.
        assert!(!entry.is_valid((0.0, 10.0), 5));
    }

    #[test]
    fn texture_dimensions() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        // No coverage recorded yet: the texture is exactly the viewport.
        assert_eq!(entry.texture_width(), 400.0);
        assert_eq!(entry.texture_height(), 300.0);

        // Coverage extends per side: viewport + leading + trailing margins.
        entry.mark_rendered((0.0, -100.0), [0.0, 100.0, 0.0, 300.0], 1, true);
        assert_eq!(entry.texture_width(), 400.0);
        assert_eq!(entry.texture_height(), 700.0);
    }

    #[test]
    fn cache_get_or_create() {
        let mut cache = ContentLayerCache::new();
        assert!(cache.is_empty());

        let entry = cache.get_or_create("scroller-1", 400.0, 300.0);
        with_target(entry);
        entry.mark_rendered((0.0, 0.0), [0.0; 4], 1, true);

        assert_eq!(cache.len(), 1);
        assert!(cache.get("scroller-1").is_some());
        assert!(cache.get("nonexistent").is_none());
    }

    #[test]
    fn cache_evict_stale() {
        let mut cache = ContentLayerCache::new();

        let e1 = cache.get_or_create("fresh", 400.0, 300.0);
        e1.mark_rendered((0.0, 0.0), [0.0; 4], 10, true);

        let e2 = cache.get_or_create("stale", 400.0, 300.0);
        e2.mark_rendered((0.0, 0.0), [0.0; 4], 1, true);

        assert_eq!(cache.len(), 2);

        // Evict entries more than 5 rebuilds old
        let dropped = cache.evict_stale(10, 5);

        assert_eq!(dropped, 1, "one entry aged out");
        assert_eq!(cache.len(), 1);
        assert!(cache.get("fresh").is_some());
        assert!(cache.get("stale").is_none());

        // Nothing further to evict — callers use the count to decide whether
        // address-keyed bind-group caches must be cleared.
        assert_eq!(cache.evict_stale(10, 5), 0);
    }

    #[test]
    fn blit_source_window_tracks_position_within_coverage() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        // Container at window (10, 20), rendered at offset -300 with 300px
        // coverage both ways: texture rows [0, 900) cover content rows
        // [0, 900) (position 300 − coverage 300 = 0).
        entry.mark_rendered((0.0, -300.0), [0.0, 300.0, 0.0, 300.0], 1, true);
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

    #[test]
    fn blit_source_window_snaps_to_whole_physical_pixels() {
        let mut entry = ContentLayerEntry::new(400.0, 300.0);
        with_target(&mut entry);
        entry.mark_rendered((0.0, -300.0), [0.0, 300.0, 0.0, 300.0], 1, true);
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
                    let entry = cache.get_or_create(&sc.key, sc.bounds[2], sc.bounds[3]);
                    entry.target = Some(Arc::clone(target));
                    entry.mark_rendered(sc.offset, sc.overscan, rebuild, quiescent);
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
            // the list coverage extends one viewport downward only.
            let f1 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f1.quiescent && f1.fresh == vec![("scroller".to_owned(), (0.0, 0.0))]);
            assert_eq!(
                cache.get("scroller").expect("entry").coverage,
                [0.0, 0.0, 0.0, 100.0]
            );

            // Scroll within coverage (window rows [60,160) ⊆ covered [0,200)):
            // scroll motion is not a bypass, the container stays valid, and
            // nothing re-renders — the blit serves the frame.
            tree.set_scroll_offset_by_key("scroller", 0.0, -60.0);
            let f2 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f2.quiescent, "scroll motion alone must not bypass");
            assert!(
                f2.fresh.is_empty(),
                "scroll within coverage must produce zero fresh quad groups"
            );

            // Past coverage (window rows [150,250) ⊄ [0,200)): this container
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
                [0.0, 100.0, 0.0, 100.0]
            );

            // Steady state — and scrolling back within the new coverage —
            // keep serving the cache.
            tree.tick_scroll_offsets();
            let f4 = drive_frame(&mut tree, &mut state, &mut cache, &target, 1.0, rebuild);
            assert!(f4.quiescent && f4.fresh.is_empty());
            tree.set_scroll_offset_by_key("scroller", 0.0, -90.0);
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
    }
}
