//! Clip-planning types for the phased, z-banded clipped-quad render path.
//!
//! `Compositor::render_clipped_quads` (in `compositor.rs`) renders clipped,
//! backdrop, and filter groups in z-interleaved phases. This module holds the
//! plan it builds first: per-group ranges and strata ([`ClippedGroupRange`],
//! [`Stratum`]), the per-phase z-band cuts ([`PhaseCuts`]), the pre-accumulated
//! text draw plan ([`ClippedTextPlan`]), and the pure helpers that compute
//! them. The rendering itself stays in `compositor.rs`; these types are
//! compositor-internal (`pub(super)`), shared between the planning helpers here
//! and the draw loops there.

use crate::backend::buffers::QuadInstance;
use crate::compositor::config::BackdropConfig;
#[cfg(feature = "text")]
use crate::compositor::layer_overlay::{
    OverlayPhases, is_layer_overlay_text, kept_quads, lifted_quads,
};
use crate::compositor::render::backdrop_subpass::RttCoordinateTransform;

/// Metadata for a clipped quad group during rendering.
///
/// Tracks buffer ranges and clipping state for a single group within
/// [`render_clipped_quads`](Compositor::render_clipped_quads).
pub(super) struct ClippedGroupRange {
    pub(super) clip_rect: Option<[f32; 4]>,
    pub(super) has_stencil: bool,
    pub(super) has_alpha_mask: bool,
    pub(super) alpha_mask: Option<crate::layout::AlphaMaskRegion>,
    /// CSS `filter` isolation for this group (see [`crate::layout::FilterRegion`]).
    /// When present, the group's quads are one filtered subtree's content: the
    /// filter dispatch arm renders them to an offscreen layer, runs the chain
    /// (blur / colour) over it, and composites the result back — applying any
    /// inherited ancestor clip (`clip_rect`/`alpha_mask`) *at* the composite
    /// ("filter first, ancestor clip second"). A filtered group is never
    /// coalesced into the alpha-mask arm or batched into a plain pass.
    pub(super) filter: Option<FilterLayer>,
    pub(super) stencil_start: u32,
    pub(super) stencil_count: u32,
    /// Strata for multi-pass backdrop interleaving. A group with no backdrop
    /// quads has exactly one stratum spanning the group's full content range.
    /// A group with N backdrop quads at distinct z values is split into N+1
    /// strata, in z-order: stratum[i]'s content renders, then a backdrop
    /// sub-pass runs for stratum[i].backdrop_regions, then stratum[i+1]
    /// renders, and so on. The backdrop quad itself belongs to the stratum
    /// *after* the boundary it creates, so it draws on top of its own
    /// composited blur (its border, shadow, and glass_fill_color render via
    /// the regular SDF pipeline after the composite has placed the blurred
    /// backdrop). The final stratum's `backdrop_regions` is always empty.
    pub(super) strata: Vec<Stratum>,
    pub(super) overlay_index: Option<usize>,
    /// Screen-transition layer (`Some(0)` beneath, `Some(1)` on-top), for the
    /// dedicated screen-transition phases between main and overlays.
    pub(super) screen_layer: Option<u8>,
    /// Shared-element morph group, for the dedicated shared-element phase
    /// between the screen-transition phases and the overlays.
    pub(super) shared_element: bool,
    /// Isolation for this group (see [`crate::layout::IsolatedLayer`]): its
    /// quads and text render into an offscreen layer, flattened, and the
    /// layer is *added* into a shared sum at [`weight`] before the sum
    /// composites into the scene through the rounded clip. Like a filtered
    /// group, an isolated one composites atomically and is never band-split.
    ///
    /// [`weight`]: crate::layout::IsolatedLayer::weight
    pub(super) isolated_layer: Option<crate::layout::IsolatedLayer>,
    /// Key of the scroll container this group belongs to, for RTT routing.
    pub(super) scroll_container_key: Option<std::sync::Arc<str>>,
    /// The group's z-band within the main phase (see [`super::z_band`]): the
    /// number of main-text cuts strictly below its content z. Band `k` quads
    /// render before main text band `k`, so a band above 0 paints *over* the
    /// text bands beneath it — how a lifted quad or filter layer covers
    /// lower-z text. Always 0 when the frame has no cuts, and for overlay /
    /// screen-transition / scroll groups (those phases are not banded).
    pub(super) z_band: u32,
    /// Minimum original (un-normalized) `z` across quads in this group, or
    /// `f32::NEG_INFINITY` for quadless groups. Used to place filtered text
    /// into the right paint-order slot within a multi-group filter layer span.
    #[cfg(feature = "text")]
    pub(super) min_z: f32,
    /// Filtered subtree's text, as glyph runs in draw order — the glyphs the
    /// filter dispatch arm renders into this layer's RTT (after the quads,
    /// before the chain) so they blur with the layer. Empty for every
    /// non-filtered group and for a filtered group with no text. Positions are
    /// pre-shifted to RTT-local space at accumulation time (see the
    /// filtered-text phase in `render_clipped_quads`). Vibrant text never
    /// enters a filter layer, so there are no vibrant runs to draw.
    #[cfg(feature = "text")]
    pub(super) filter_text: Vec<GlyphRun>,
    /// An isolated layer's text, in the same shape and layer-local space as
    /// [`filter_text`](Self::filter_text) — the glyphs the isolation arm draws
    /// into the layer's target after its quads, so they flatten with it and
    /// take the layer's weight in the sum. Empty for every group without an
    /// [`isolated_layer`](Self::isolated_layer).
    #[cfg(feature = "text")]
    pub(super) layer_text: Vec<GlyphRun>,
}

/// One stratum within a `ClippedGroupRange`. See `ClippedGroupRange::strata`
/// for the layering rules.
#[derive(Debug, Clone)]
pub(super) struct Stratum {
    /// Start index into `scaled_quad_buffer` for this stratum's content.
    pub(super) start: u32,
    /// Number of instances in this stratum's content range.
    pub(super) count: u32,
    /// Backdrop regions whose composite runs *after* this stratum's content
    /// has rendered and *before* the next stratum begins. Empty for the
    /// final stratum, and for every stratum of a backdrop-free group.
    pub(super) backdrop_regions: Vec<crate::compositor::backdrop::BackdropRegion>,
    /// Pre-allocated region indices from `prepare_region_uniforms`. Parallel
    /// to `backdrop_regions`: `region_indices[i]` is the validated uniform
    /// slot for `backdrop_regions[i]`. Populated once per frame in the
    /// upfront preparation step; empty until then.
    pub(super) region_indices: Vec<crate::backend::pipelines::RegionIndex>,
}

impl ClippedGroupRange {
    /// Returns true when this group has at least one backdrop region across
    /// all strata. Used for cheap dispatch decisions in the rendering loops
    /// (single-stratum groups can use the existing batched fast path).
    pub(super) fn has_backdrop(&self) -> bool {
        self.strata.iter().any(|s| !s.backdrop_regions.is_empty())
    }

    /// Returns the start index of this group's content range. For
    /// single-stratum groups this is the start of the only stratum;
    /// equivalent to the legacy `content_start` field.
    pub(super) fn content_start(&self) -> u32 {
        self.strata.first().map_or(0, |s| s.start)
    }

    /// Returns the total instance count across all strata in this group.
    /// Equivalent to the legacy `content_count` field. Strata are
    /// guaranteed contiguous, so summing counts equals
    /// `last.start + last.count - first.start`.
    pub(super) fn content_count(&self) -> u32 {
        self.strata.iter().map(|s| s.count).sum()
    }

    /// True when this filtered member group renders through an inner
    /// alpha-mask or stencil sub-pass targeting the filter layer's RTT as a
    /// [`ClippedSurface::Layer`](super::clipped::ClippedSurface::Layer).
    pub(super) fn uses_filter_rtt_as_layer(&self, needs_stencil: bool) -> bool {
        self.filter.as_ref().is_some_and(|f| {
            f.has_inner_alpha_mask || (self.has_stencil && needs_stencil && self.stencil_count > 0)
        })
    }
}

/// Collects consecutive filtered groups starting at `start` that share the
/// same filter layer identity and pass `filter`. Returns `(matching_indices,
/// next_index)` so callers can advance `gi = next_index`.
pub(super) fn collect_filter_span(
    group_ranges: &[ClippedGroupRange],
    start: usize,
    filter: &impl Fn(&ClippedGroupRange) -> bool,
) -> (Vec<usize>, usize) {
    let Some(target_id) = group_ranges[start]
        .filter
        .as_ref()
        .map(|f| f.region.identity())
    else {
        return (Vec::new(), start + 1);
    };
    let mut indices = vec![start];
    let mut gi = start + 1;
    while gi < group_ranges.len() {
        let next = &group_ranges[gi];
        if !filter(next) {
            gi += 1;
            continue;
        }
        if next.filter.as_ref().map(|f| f.region.identity()) == Some(target_id) {
            indices.push(gi);
            gi += 1;
        } else {
            break;
        }
    }
    (indices, gi)
}

/// Describes one quad's backdrop classification for stratum splitting.
/// Used by [`compute_stratum_boundaries`] to decide where strata split.
#[derive(Debug, Clone, Copy)]
pub(super) struct QuadBackdropInfo {
    /// Whether this quad is a backdrop quad (material or flag).
    pub(super) is_backdrop: bool,
    /// Original (pre-normalization) z value, used for boundary detection.
    pub(super) original_z: f32,
}

/// One stratum in local (`0..quads.len()`) index space, as computed by
/// [`compute_stratum_boundaries`]. `render_clipped_quads` offsets `start`
/// by the group's position in `scaled_quad_buffer` to build a [`Stratum`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StratumBounds {
    /// First quad of this stratum's content range (local index).
    pub(super) start: u32,
    /// Number of quads in this stratum's content range.
    pub(super) count: u32,
    /// Local indices of the backdrop quads whose regions attach to this
    /// stratum. Indices, not a count: merged same-z backdrops need not be
    /// consecutive — a content quad tied at the same z can sit between
    /// them in the z-sorted input.
    pub(super) region_sources: Vec<u32>,
}

/// Computes stratum boundaries from a sequence of quad backdrop
/// classifications. Returns one [`StratumBounds`] per stratum; the final
/// stratum always has empty `region_sources`.
///
/// **Splitting rule:** every backdrop quad creates a z-boundary. The content
/// before it closes into a stratum, and the backdrop quad starts the next one.
/// Multiple backdrops at the same z merge into one boundary (sibling cards
/// that blur the same source). The backdrop's region is assigned to the
/// stratum *it closed*, so the composite runs after that stratum's content
/// renders. The backdrop quad's own SDF (glass fill, border) then renders in
/// the subsequent stratum, on top of the composite.
pub(super) fn compute_stratum_boundaries(quads: &[QuadBackdropInfo]) -> Vec<StratumBounds> {
    if quads.is_empty() {
        return vec![StratumBounds {
            start: 0,
            count: 0,
            region_sources: Vec::new(),
        }];
    }

    let mut strata: Vec<StratumBounds> = Vec::new();
    let mut current_start: u32 = 0;
    let mut last_backdrop_z: Option<f32> = None;

    for (i, info) in quads.iter().enumerate() {
        if info.is_backdrop {
            let here = i as u32;
            let is_new_boundary = last_backdrop_z.is_none_or(|z| z < info.original_z);

            if is_new_boundary {
                // Close the current stratum (content up to this point).
                strata.push(StratumBounds {
                    start: current_start,
                    count: here - current_start,
                    region_sources: Vec::new(),
                });
                current_start = here;
            }

            // This region belongs to the stratum we just closed. A stratum
            // was pushed above (or one existed from a previous backdrop at
            // the same z), so `last_mut` is always Some here.
            if let Some(stratum) = strata.last_mut() {
                stratum.region_sources.push(here);
            }
            last_backdrop_z = Some(info.original_z);
        }
    }

    // Close the final stratum — always has no regions.
    strata.push(StratumBounds {
        start: current_start,
        count: quads.len() as u32 - current_start,
        region_sources: Vec::new(),
    });

    strata
}

/// Builds the [`BackdropRegion`](crate::compositor::backdrop::BackdropRegion)
/// for a backdrop quad, using the material's [`BackdropConfig`] when the quad
/// has one and `default_config` otherwise.
///
/// The quad must be un-scaled (logical pixels): `build_material_uniforms`
/// multiplies `region.bounds()` by `scale` itself when producing the physical
/// clip/scissor rects — feeding already-scaled values here would double-scale
/// the composite on HiDPI displays and render it offset from the SDF quad it
/// was meant to overlay.
pub(super) fn build_backdrop_region(
    q: &QuadInstance,
    material: Option<&crate::backend::materials::QuadMaterial>,
    default_config: BackdropConfig,
) -> crate::compositor::backdrop::BackdropRegion {
    let config = material
        .map(BackdropConfig::from_material)
        .unwrap_or(default_config);
    crate::compositor::backdrop::BackdropRegion::from_quad(q, config)
}

/// Returns true if two `AlphaMaskRegion` values describe the same mask shape.
///
/// Two masks match when they have the same bounds, corner radii, shape
/// discriminant, and feather (within epsilon). Used by coalescing logic to
/// merge consecutive groups into a single RTT + mask + blit cycle.
pub(super) fn alpha_masks_match(
    a: &crate::layout::AlphaMaskRegion,
    b: &crate::layout::AlphaMaskRegion,
) -> bool {
    a.bounds == b.bounds
        && a.corner_radii == b.corner_radii
        && (a.feather - b.feather).abs() < 0.001
        && std::mem::discriminant(&a.shape) == std::mem::discriminant(&b.shape)
}

/// Prepared GPU buffer ranges for one [`FilterRegion::view_mask`] subtree,
/// uploaded alongside the main frame's `background_buffer` and text buffers.
#[derive(Clone, Debug)]
pub(super) struct PreparedViewMask {
    /// Physical pixel dimensions `(w, h)` of the mask offscreen RTT.
    pub(super) dims: (u32, u32),
    /// Uniform scale factor applied when rasterizing the mask (equals the
    /// frame `scale`, reduced proportionally only if the element exceeds the
    /// device's `max_texture_dimension_2d`).
    pub(super) mask_scale: f32,
    /// Member quad groups in local `[0..ew, 0..eh]` space, referencing
    /// non-overlapping ranges of `background_buffer`.
    pub(super) groups: Vec<PreparedViewMaskGroup>,
    /// True if any mask group or mask text uses `clip_shape` stencils.
    pub(super) needs_stencil: bool,
    /// Per-mask-text `(stencil_start, stencil_count)` ranges in
    /// `background_buffer`, parallel to `ViewMaskData::text`.
    #[cfg(feature = "text")]
    pub(super) text_stencil_ranges: Vec<Option<(u32, u32)>>,
    /// Accumulated glyph runs for the mask view's text, in draw order.
    #[cfg(feature = "text")]
    pub(super) text_runs: Vec<GlyphRun>,
}

/// One quad group inside a [`PreparedViewMask`].
#[derive(Clone, Debug)]
pub(super) struct PreparedViewMaskGroup {
    pub(super) clip_rect: Option<[f32; 4]>,
    pub(super) alpha_mask: Option<crate::layout::AlphaMaskRegion>,
    pub(super) stencil_start: u32,
    pub(super) stencil_count: u32,
    pub(super) content_start: u32,
    pub(super) content_count: u32,
}

/// A filtered group's layer, decided once while planning so the filter arm,
/// the layer's text and backdrops, and the layer cache agree on it.
#[derive(Clone, Debug)]
pub(super) struct FilterLayer {
    /// The filter, or fade, the layer applies.
    pub(super) region: crate::layout::FilterRegion,
    /// Where the layer's target sits on the scene, and its size.
    pub(super) target: RttCoordinateTransform,
    /// The finished layer's key in the
    /// [`LayerFilterCache`](super::layer_filter_cache::LayerFilterCache):
    /// stable while its texels are, so the arm composites the cached render
    /// instead of drawing the subtree again. `None` for a layer that must
    /// render every frame (see [`layer_filter_cache_key`]) or for follower
    /// groups of a multi-group span (only the span head carries the key).
    pub(super) cache_key: Option<u64>,
    /// Inherited clip rect from ancestors *outside* the filter layer, applied
    /// at Pass 3 composite ("filter first, ancestor clip second").
    pub(super) ancestor_clip: Option<[f32; 4]>,
    /// Inherited rounded/custom alpha mask from ancestors *outside* the filter
    /// layer, applied at Pass 3 composite.
    pub(super) ancestor_alpha_mask: Option<crate::layout::AlphaMaskRegion>,
    /// True when this group's own `alpha_mask` differs from
    /// `ancestor_alpha_mask` and must clip inside the filter RTT before the
    /// filter chain runs.
    pub(super) has_inner_alpha_mask: bool,
    /// Prepared buffer ranges for this layer's [`FilterRegion::view_mask`],
    /// populated only on the span head by `prepare_clipped_frame`.
    pub(super) prepared_view_mask: Option<Box<PreparedViewMask>>,
}

/// Resolves a filter layer's composite-time ancestor clip from its
/// `FilterRegion` and first member group.
pub(super) fn resolve_filter_ancestor_clip(
    region: &crate::layout::FilterRegion,
    first_group: &crate::layout::ClippedQuadGroup,
) -> (Option<[f32; 4]>, Option<crate::layout::AlphaMaskRegion>) {
    match &region.ancestor_clip {
        crate::layout::FilterAncestorClip::Explicit {
            clip_rect,
            alpha_mask,
        } => (*clip_rect, alpha_mask.clone()),
        crate::layout::FilterAncestorClip::FromGroup => {
            (first_group.clip_rect, first_group.alpha_mask.clone())
        }
    }
}

fn member_has_inner_alpha_mask(
    group: &crate::layout::ClippedQuadGroup,
    ancestor_alpha_mask: Option<&crate::layout::AlphaMaskRegion>,
) -> bool {
    match (&group.alpha_mask, ancestor_alpha_mask) {
        (Some(mask), Some(anc)) => !alpha_masks_match(mask, anc),
        (Some(_), None) => true,
        (None, _) => false,
    }
}

impl FilterLayer {
    /// Plans a single filtered group (delegating to [`Self::plan_span`]).
    #[cfg(test)]
    pub(super) fn plan(
        group: &crate::layout::ClippedQuadGroup,
        scale: f32,
        target_bounds: [f32; 4],
        max_dim: u32,
        max_texels: u64,
        texture_stamp: impl Fn(crate::api::TextureId) -> crate::backend::textures::TextureStamp,
    ) -> Option<Self> {
        Self::plan_span(
            std::slice::from_ref(group),
            scale,
            target_bounds,
            max_dim,
            max_texels,
            texture_stamp,
        )
        .and_then(|mut layers| layers.pop())
    }

    /// Plans a consecutive span of `ClippedQuadGroup`s belonging to the same
    /// [`FilterRegion`]. All member groups share the same RTT `target` and
    /// composite-time ancestor clip; only the span head carries `cache_key`
    /// (covering every member group's quads and inner clips).
    pub(super) fn plan_span(
        span: &[crate::layout::ClippedQuadGroup],
        scale: f32,
        target_bounds: [f32; 4],
        max_dim: u32,
        max_texels: u64,
        texture_stamp: impl Fn(crate::api::TextureId) -> crate::backend::textures::TextureStamp,
    ) -> Option<Vec<Self>> {
        let first = span.first()?;
        let region = first.filter.clone()?;
        let (ancestor_clip, ancestor_alpha_mask) = resolve_filter_ancestor_clip(&region, first);
        let visible = visible_px(
            ancestor_clip,
            ancestor_alpha_mask.as_ref(),
            scale,
            target_bounds,
        );
        let target =
            RttCoordinateTransform::filter_layer(&region, scale, visible, max_dim, max_texels);
        let cache_key = layer_filter_span_cache_key(
            span,
            &region,
            target,
            ancestor_clip,
            ancestor_alpha_mask.as_ref(),
            scale,
            texture_stamp,
        );
        Some(
            span.iter()
                .enumerate()
                .map(|(idx, g)| Self {
                    region: region.clone(),
                    target,
                    cache_key: if idx == 0 { cache_key } else { None },
                    ancestor_clip,
                    ancestor_alpha_mask: ancestor_alpha_mask.clone(),
                    has_inner_alpha_mask: member_has_inner_alpha_mask(
                        g,
                        ancestor_alpha_mask.as_ref(),
                    ),
                    prepared_view_mask: None,
                })
                .collect(),
        )
    }
}

/// What of a group can show on its target, in physical pixels: `target_bounds`
/// (`[x, y, width, height]`), cut by the group's clip and alpha mask.
fn visible_px(
    clip_rect: Option<[f32; 4]>,
    alpha_mask: Option<&crate::layout::AlphaMaskRegion>,
    scale: f32,
    target_bounds: [f32; 4],
) -> [f32; 4] {
    clip_rect
        .into_iter()
        .chain(alpha_mask.map(|m| m.bounds))
        .fold(target_bounds, |visible, [x, y, w, h]| {
            crate::layout::intersect_clip_rects(
                Some(visible),
                [x * scale, y * scale, w * scale, h * scale],
            )
        })
}

/// The [`LayerFilterCache`](super::layer_filter_cache::LayerFilterCache) validity key
/// for `span`'s layer, which applies `filter` on `target`.
///
/// A filtered span holds every quad and inner clip of its isolated subtree, so
/// this hash is a complete fingerprint of the blurred result: it folds in the
/// filter chain's parameters, the layer's logical size, its target's size and
/// the render scale (which set the physical raster and the blur kernel), each
/// quad's appearance ([`Style::paint_hash`], which leaves out what only places
/// a view) and size, and any inner clips/masks/stencils relative to `target`.
/// Positions are hashed **relative to the target's origin** — the whole
/// physical pixel it starts at — so a static layer moved by whole pixels keeps
/// the same key, and copies of one layer share it wherever they are laid out.
///
/// A group that samples a foreign texture (`is_foreign`) has no key: its producer
/// redraws it without changing any quad, so no fingerprint of the quads follows its
/// texels, and a cached layer would freeze it.
pub(super) fn layer_filter_span_cache_key(
    span: &[crate::layout::ClippedQuadGroup],
    filter: &crate::layout::FilterRegion,
    target: RttCoordinateTransform,
    ancestor_clip: Option<[f32; 4]>,
    ancestor_alpha_mask: Option<&crate::layout::AlphaMaskRegion>,
    scale: f32,
    texture_stamp: impl Fn(crate::api::TextureId) -> crate::backend::textures::TextureStamp,
) -> Option<u64> {
    use crate::backend::textures::TextureStamp;
    use std::hash::{Hash, Hasher};

    let mut hasher = crate::hash::FastHasher::default();

    let [_, _, ow, oh] = filter.bounds;
    // Size + scale set the physical raster and the σ×scale blur kernel.
    ow.to_bits().hash(&mut hasher);
    oh.to_bits().hash(&mut hasher);
    target.target_dims.hash(&mut hasher);
    scale.to_bits().hash(&mut hasher);
    filter.chain.hash_params(&mut hasher);
    let (ox, oy) = (target.origin.0 / scale, target.origin.1 / scale);
    if let Some(mask) = filter.texture_mask() {
        1u8.hash(&mut hasher);
        match texture_stamp(mask.texture) {
            TextureStamp::Dynamic => return None,
            TextureStamp::Versioned { id, generation } => {
                (id, generation).hash(&mut hasher);
            }
            TextureStamp::None => 0u8.hash(&mut hasher),
        }
        mask.hash_params(&mut hasher);
        (filter.element[0] - ox).to_bits().hash(&mut hasher);
        (filter.element[1] - oy).to_bits().hash(&mut hasher);
        filter.element[2].to_bits().hash(&mut hasher);
        filter.element[3].to_bits().hash(&mut hasher);
    } else {
        0u8.hash(&mut hasher);
    }
    if let Some(vm) = filter.view_mask() {
        1u8.hash(&mut hasher);
        vm.content_hash.hash(&mut hasher);
        (filter.element[0] - ox).to_bits().hash(&mut hasher);
        (filter.element[1] - oy).to_bits().hash(&mut hasher);
        filter.element[2].to_bits().hash(&mut hasher);
        filter.element[3].to_bits().hash(&mut hasher);
        for mg in &vm.quad_groups {
            for q in &mg.quads {
                if q.style
                    .inline_material
                    .as_deref()
                    .is_some_and(|m| m.is_cursor_reactive() || m.is_time_animated())
                {
                    return None;
                }
                if q.style.shows_texture() {
                    match texture_stamp(q.style.texture_id()) {
                        TextureStamp::Dynamic => return None,
                        TextureStamp::Versioned { id, generation } => {
                            (id, generation).hash(&mut hasher);
                        }
                        TextureStamp::None => {}
                    }
                }
            }
        }
    } else {
        0u8.hash(&mut hasher);
    }

    // Subtree content: appearance + size of every quad, plus inner clips,
    // all relative to the target's origin so a whole-pixel translation keeps
    // the same key.
    span.len().hash(&mut hasher);
    for group in span {
        if group.clip_rect != ancestor_clip
            && let Some([cx, cy, cw, ch]) = group.clip_rect
        {
            1u8.hash(&mut hasher);
            (cx - ox).to_bits().hash(&mut hasher);
            (cy - oy).to_bits().hash(&mut hasher);
            cw.to_bits().hash(&mut hasher);
            ch.to_bits().hash(&mut hasher);
        } else {
            0u8.hash(&mut hasher);
        }
        if member_has_inner_alpha_mask(group, ancestor_alpha_mask)
            && let Some(mask) = group.alpha_mask.as_ref()
        {
            1u8.hash(&mut hasher);
            (mask.bounds[0] - ox).to_bits().hash(&mut hasher);
            (mask.bounds[1] - oy).to_bits().hash(&mut hasher);
            mask.bounds[2].to_bits().hash(&mut hasher);
            mask.bounds[3].to_bits().hash(&mut hasher);
            for r in mask.corner_radii {
                r.to_bits().hash(&mut hasher);
            }
            mask.feather.to_bits().hash(&mut hasher);
            std::mem::discriminant(&mask.shape).hash(&mut hasher);
        } else {
            0u8.hash(&mut hasher);
        }
        group.clip_shapes.len().hash(&mut hasher);
        for cs in &group.clip_shapes {
            (cs.bounds[0] - ox).to_bits().hash(&mut hasher);
            (cs.bounds[1] - oy).to_bits().hash(&mut hasher);
            cs.bounds[2].to_bits().hash(&mut hasher);
            cs.bounds[3].to_bits().hash(&mut hasher);
            for r in cs.corner_radii {
                r.to_bits().hash(&mut hasher);
            }
            cs.rotation.to_bits().hash(&mut hasher);
            cs.depth.hash(&mut hasher);
            std::mem::discriminant(&cs.shape).hash(&mut hasher);
        }

        group.quads.len().hash(&mut hasher);
        for q in &group.quads {
            if q.style
                .inline_material
                .as_deref()
                .is_some_and(|m| m.is_cursor_reactive() || m.is_time_animated())
            {
                return None;
            }
            if q.style.shows_texture() {
                match texture_stamp(q.style.texture_id()) {
                    TextureStamp::Dynamic => return None,
                    TextureStamp::Versioned { id, generation } => {
                        (id, generation).hash(&mut hasher);
                    }
                    TextureStamp::None => {}
                }
            }
            (q.position[0] - ox).to_bits().hash(&mut hasher);
            (q.position[1] - oy).to_bits().hash(&mut hasher);
            q.position[2].to_bits().hash(&mut hasher);
            q.size[0].to_bits().hash(&mut hasher);
            q.size[1].to_bits().hash(&mut hasher);
            q.style.paint_hash().hash(&mut hasher);
        }
    }

    Some(hasher.finish())
}

/// True when a queued text item is carved out of the normal text phases and
/// drawn into its filter layer's RTT instead (vibrant text stays in normal
/// flow — it samples the live backdrop and is not blurred yet).
#[cfg(feature = "text")]
pub(super) fn is_filter_carved_text(t: &crate::compositor::state::QueuedText) -> bool {
    t.filter_layer.is_some() && t.vibrant.is_none()
}

/// True when a queued text item is carved out of the normal text phases and
/// drawn into its [`IsolatedLayer`](crate::layout::IsolatedLayer)'s target
/// instead, so it flattens with that layer's quads before the sum.
///
/// Vibrant text is excluded on the same grounds as the filter carve: it
/// samples the live backdrop, which does not exist inside an isolated layer.
/// A flying hero's vibrant glyphs therefore stay in normal flow and composite
/// over the finished morph — they cross-fade source-over, outside the sum.
#[cfg(feature = "text")]
pub(super) fn is_isolation_carved_text(t: &crate::compositor::state::QueuedText) -> bool {
    t.isolated_layer.is_some() && t.vibrant.is_none()
}

/// True when a queued text item belongs to a screen of an in-flight
/// transition.
///
/// A tag, not a z range: a screen's text is in the screen's own coordinates,
/// so its `z_index` orders it *within* that screen and says nothing about
/// which screen it is.
#[cfg(feature = "text")]
pub(super) fn is_screen_transition_text(t: &crate::compositor::state::QueuedText) -> bool {
    t.screen_layer.is_some()
}

/// True when `z` falls inside the live shared-element band. Always false when
/// no morph is in flight.
#[cfg(feature = "text")]
pub(super) fn in_shared_element_band(z: f32, has_shared_phase: bool) -> bool {
    let lo = crate::layout::SHARED_ELEMENT_Z;
    let hi = lo + crate::layout::SHARED_ELEMENT_BAND_SPAN;
    has_shared_phase && (lo..hi).contains(&z)
}

/// True when a queued text item belongs to the *main* text phase: not carved
/// into a filter layer's RTT, not scroll-container text, not overlay or
/// layer-overlay text, and not inside a live screen-transition or
/// shared-element band.
///
/// Shared by the z-band cut computation and the phase partition in
/// `render_clipped_quads` so the two can never disagree about which text the
/// main phase owns.
#[cfg(feature = "text")]
pub(super) fn is_main_phase_text(
    t: &crate::compositor::state::QueuedText,
    has_shared_phase: bool,
) -> bool {
    !is_filter_carved_text(t)
        && !is_isolation_carved_text(t)
        && !is_layer_overlay_text(t)
        && t.scroll_container_key.is_none()
        && t.overlay_index.is_none()
        && !is_screen_transition_text(t)
        && !in_shared_element_band(t.z_index, has_shared_phase)
}

/// Per-phase z-band cuts for one frame of clipped rendering (see
/// [`super::z_band`]). Every phase — the main tree, each screen-transition
/// layer, each overlay, each scroll container's RTT — is banded
/// independently: its own text z values against its own quads. In the common
/// case every list is empty and each phase renders as one quads-then-text
/// pair, exactly the unbanded structure.
pub(super) struct PhaseCuts {
    pub(super) main: Vec<super::z_band::ZOrder>,
    /// Indexed by screen-transition layer.
    pub(super) screen: Vec<Vec<super::z_band::ZOrder>>,
    /// The shared-element phase (all morphs render in one phase).
    pub(super) shared: Vec<super::z_band::ZOrder>,
    /// Indexed by overlay; the layer-overlay phase, when the frame has one,
    /// is the last.
    pub(super) overlay: Vec<Vec<super::z_band::ZOrder>>,
    /// Keyed by scroll container.
    pub(super) scroll: std::collections::HashMap<String, Vec<super::z_band::ZOrder>>,
}

impl PhaseCuts {
    /// The cut list banding a group routed by this phase metadata. Scroll
    /// routing wins (scroll groups are never overlay/screen/shared groups),
    /// then screen layer, then shared element, then overlay, then main.
    pub(super) fn for_group(
        &self,
        overlay_index: Option<usize>,
        screen_layer: Option<u8>,
        shared_element: bool,
        scroll_key: Option<&str>,
    ) -> &[super::z_band::ZOrder] {
        if let Some(key) = scroll_key {
            self.scroll.get(key).map(Vec::as_slice).unwrap_or(&[])
        } else if let Some(layer) = screen_layer {
            self.screen
                .get(layer as usize)
                .map(Vec::as_slice)
                .unwrap_or(&[])
        } else if shared_element {
            &self.shared
        } else if let Some(idx) = overlay_index {
            self.overlay.get(idx).map(Vec::as_slice).unwrap_or(&[])
        } else {
            &self.main
        }
    }
}

/// The pipeline a run of glyphs draws through, each with an instance buffer
/// of its own.
#[cfg(feature = "text")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GlyphLane {
    /// Raster glyphs in one colour.
    Plain,
    /// Raster glyphs with shadows or outlines.
    Styled,
    /// RGBA color glyphs (emoji, COLR, CBDT/sbix).
    Color,
    /// Distance-field glyphs.
    #[cfg(feature = "text-sdf")]
    Scalable,
}

/// `count` instances from `start` in one lane's instance buffer, drawn in
/// one pass. Each instance carries its own clip.
#[cfg(feature = "text")]
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct GlyphRun {
    pub(super) lane: GlyphLane,
    pub(super) start: u32,
    pub(super) count: u32,
    /// Physical-px 3D planar transform for perspective-projected text (`None` = 2D).
    pub(super) plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
    /// Optional `(stencil_start, stencil_count)` range in `background_buffer`
    /// for text inside one or more `Style::clip_shape` ancestors.
    pub(super) stencil_range: Option<(u32, u32)>,
}

/// A run of a band's text that draws in one go.
#[cfg(feature = "text")]
#[derive(Debug, Clone, PartialEq)]
pub(super) enum TextRun {
    /// Glyphs any target can draw.
    Glyphs(GlyphRun),
    /// Vibrant lines, each `(first instance, count, config, plane_3d)` in the
    /// vibrant instance buffer. Each line adapts to a copy of what lies beneath
    /// it, so each draws on its own after the copy.
    Vibrant(
        Vec<(
            u32,
            u32,
            crate::api::text_content::VibrantTextConfig,
            Option<crate::math::transform3d::PlaneTransform3D>,
        )>,
    ),
}

/// A band's text as runs in draw order. Its lines arrive sorted by z
/// (stably, so queue order holds at equal z) and a run is cut where the
/// lane changes, so drawing the runs in order keeps every line in z order,
/// whichever pipeline draws it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct BandText {
    #[cfg(feature = "text")]
    runs: Vec<TextRun>,
}

#[cfg(feature = "text")]
impl GlyphLane {
    /// The lane's name, for its render passes and profiler queries.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Plain => "Lumina Plain Text",
            Self::Styled => "Lumina Styled Text",
            Self::Color => "Lumina Color Text",
            #[cfg(feature = "text-sdf")]
            Self::Scalable => "Lumina Scalable Text",
        }
    }
}

#[cfg(feature = "text")]
impl BandText {
    /// The runs, in draw order.
    pub(super) fn runs(&self) -> &[TextRun] {
        &self.runs
    }

    /// The next line's `count` glyphs from `start` in `lane`'s buffer (flat 2D).
    #[cfg(test)]
    pub(super) fn push_glyphs(&mut self, lane: GlyphLane, start: u32, count: u32) {
        self.push_glyphs_stenciled(lane, start, count, None, None);
    }

    /// The next line's `count` glyphs from `start` in `lane`'s buffer, tagged
    /// with an optional physical-px 3D planar transform and optional stencil
    /// clip-shape range `(start, count)` in `background_buffer`. Consecutive
    /// runs coalesce only when they share the exact same `plane_3d` and
    /// `stencil_range`.
    pub(super) fn push_glyphs_stenciled(
        &mut self,
        lane: GlyphLane,
        start: u32,
        count: u32,
        plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
        stencil_range: Option<(u32, u32)>,
    ) {
        if count == 0 {
            return;
        }
        if let Some(TextRun::Glyphs(run)) = self.runs.last_mut()
            && run.lane == lane
            && run.start + run.count == start
            && run.plane_3d == plane_3d
            && run.stencil_range == stencil_range
        {
            run.count += count;
            return;
        }
        self.runs.push(TextRun::Glyphs(GlyphRun {
            lane,
            start,
            count,
            plane_3d,
            stencil_range,
        }));
    }

    /// The next line's `count` vibrant glyphs from `start`, in `config` (flat 2D).
    #[cfg(test)]
    pub(super) fn push_vibrant(
        &mut self,
        start: u32,
        count: u32,
        config: crate::api::text_content::VibrantTextConfig,
    ) {
        self.push_vibrant_3d(start, count, config, None);
    }

    /// The next line's `count` vibrant glyphs from `start`, in `config`, tagged
    /// with an optional physical-px 3D planar transform.
    pub(super) fn push_vibrant_3d(
        &mut self,
        start: u32,
        count: u32,
        config: crate::api::text_content::VibrantTextConfig,
        plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
    ) {
        if count == 0 {
            return;
        }
        if let Some(TextRun::Vibrant(lines)) = self.runs.last_mut() {
            lines.push((start, count, config, plane_3d));
            return;
        }
        self.runs
            .push(TextRun::Vibrant(vec![(start, count, config, plane_3d)]));
    }

    /// The glyph runs, for a target no vibrant text reaches (a filter or
    /// isolated layer, which carve vibrant text out).
    pub(super) fn into_glyph_runs(self) -> Vec<GlyphRun> {
        self.runs
            .into_iter()
            .filter_map(|run| match run {
                TextRun::Glyphs(glyphs) => Some(glyphs),
                TextRun::Vibrant(_) => None,
            })
            .collect()
    }
}

/// The frame's pre-accumulated text draw plan for the clipped path: each
/// phase's z-bands as runs of instance ranges into the shared text buffers,
/// ready for the interleaved quad/text draw loops in
/// `render_clipped_quads`. Built by `accumulate_clipped_text`; without the
/// `text` feature every band is empty and the quad passes run unchanged.
pub(super) struct ClippedTextPlan {
    /// Each phase's bands, indexed `[phase][band]` — phases in render order:
    /// main, screen-transition layers, shared elements, overlays.
    pub(super) bands: Vec<Vec<BandText>>,
    /// Per-scroll-container text, rendered into that container's RTT:
    /// (container key, its bands).
    pub(super) scroll: Vec<(String, Vec<BandText>)>,
}

impl ClippedTextPlan {
    /// The plan for builds without the `text` feature: no instances, every
    /// band empty. The main phase has `main_bands` of them, because a cached
    /// scroll container under a lifted quad cuts it with no text in the
    /// scene, and the draw loops take their band count from here. Nothing
    /// cuts a later phase without text, so each of those keeps its one band.
    #[cfg(not(feature = "text"))]
    pub(super) fn empty(main_bands: usize, later_phases: usize) -> Self {
        let phase = |bands: usize| vec![BandText::default(); bands];
        Self {
            bands: std::iter::once(phase(main_bands))
                .chain(std::iter::repeat_n(phase(1), later_phases))
                .collect(),
            scroll: Vec::new(),
        }
    }
}

/// A group of the main phase: not routed to an overlay, screen layer, shared
/// element, or scroll container.
pub(super) fn is_main_phase_group(g: &crate::layout::ClippedQuadGroup) -> bool {
    g.overlay_index.is_none()
        && g.screen_layer.is_none()
        && !g.shared_element
        && g.scroll_container_key.is_none()
}

/// Computes every phase's z-band cuts from the frame's queued text and quad
/// groups. Text selectors mirror the phase partition in
/// `render_clipped_quads` exactly: layer-overlay text is selected by its
/// render layer, overlay and screen text by z range regardless of scroll key
/// (those partitions run before the scroll one), and scroll text is the
/// below-overlay, out-of-band remainder.
#[cfg(feature = "text")]
pub(super) fn compute_phase_cuts(
    queued_text: &[crate::compositor::state::QueuedText],
    groups: &[crate::layout::ClippedQuadGroup],
    container_orders: &[super::z_band::ZOrder],
    num_screen_layers: usize,
    has_shared_phase: bool,
    overlays: OverlayPhases,
) -> PhaseCuts {
    use super::z_band::ZOrder;
    fn quad_z_where<'a>(
        groups: &'a [crate::layout::ClippedQuadGroup],
        pred: impl Fn(&crate::layout::ClippedQuadGroup) -> bool + 'a,
    ) -> impl Iterator<Item = ZOrder> + 'a {
        groups
            .iter()
            .filter(move |g| pred(g))
            .flat_map(|g| kept_quads(g).map(move |q| ZOrder::new(q.position[2], g.call_order)))
    }
    fn text_z_where<'a>(
        queued_text: &'a [crate::compositor::state::QueuedText],
        pred: impl Fn(&crate::compositor::state::QueuedText) -> bool + 'a,
    ) -> impl Iterator<Item = ZOrder> + 'a {
        queued_text
            .iter()
            .filter(move |t| !is_filter_carved_text(t) && !is_isolation_carved_text(t) && pred(t))
            .map(|t| ZOrder::new(t.z_index, t.call_order))
    }

    // A cached scroll container's blit is banded like text: main content
    // lifted above the container's `(z, call_order)` must paint after it.
    let main = super::z_band::compute_cuts(
        text_z_where(queued_text, |t| is_main_phase_text(t, has_shared_phase))
            .chain(container_orders.iter().copied()),
        quad_z_where(groups, is_main_phase_group),
    );

    let screen = (0..num_screen_layers)
        .map(|layer| {
            super::z_band::compute_cuts(
                text_z_where(queued_text, move |t| t.screen_layer == Some(layer as u8)),
                quad_z_where(groups, move |g| g.screen_layer == Some(layer as u8)),
            )
        })
        .collect();

    let shared = if has_shared_phase {
        super::z_band::compute_cuts(
            text_z_where(queued_text, |t| {
                !is_layer_overlay_text(t) && in_shared_element_band(t.z_index, has_shared_phase)
            }),
            quad_z_where(groups, |g| g.shared_element),
        )
    } else {
        Vec::new()
    };

    let overlay = (0..overlays.count())
        .map(|idx| {
            if overlays.layer_index() == Some(idx) {
                return super::z_band::compute_cuts(
                    text_z_where(queued_text, is_layer_overlay_text),
                    groups.iter().flat_map(|g| {
                        lifted_quads(g).map(move |q| ZOrder::new(q.position[2], g.call_order))
                    }),
                );
            }
            super::z_band::compute_cuts(
                text_z_where(queued_text, move |t| {
                    !is_layer_overlay_text(t) && t.overlay_index == Some(idx)
                }),
                quad_z_where(groups, move |g| g.overlay_index == Some(idx)),
            )
        })
        .collect();

    let mut scroll = std::collections::HashMap::new();
    for group in groups {
        let Some(key) = group.scroll_container_key.as_deref() else {
            continue;
        };
        if scroll.contains_key(key) {
            continue;
        }
        let cuts = super::z_band::compute_cuts(
            text_z_where(queued_text, |t| {
                t.scroll_container_key.as_deref() == Some(key)
                    && t.overlay_index.is_none()
                    && !is_screen_transition_text(t)
                    && !in_shared_element_band(t.z_index, has_shared_phase)
            }),
            quad_z_where(groups, |g| g.scroll_container_key.as_deref() == Some(key)),
        );
        if !cuts.is_empty() {
            scroll.insert(key.to_string(), cuts);
        }
    }

    PhaseCuts {
        main,
        screen,
        shared,
        overlay,
        scroll,
    }
}

/// Folds one filtered glyph-run's rendering-relevant fields into `hasher`, to
/// extend a layer's [`layer_filter_cache_key`] with its text content — without
/// this, editing a filtered label would not invalidate the cached blur.
///
/// Call it with the glyph run already shifted into the layer's RTT-local space
/// (as the filtered-text phase does): hashing the RTT-local position keeps the
/// key translation-invariant, exactly as the quad fingerprint above does, so a
/// pure move of a static filtered layer still reuses its cached blur. Covers
/// everything that changes the rasterized, blurred text — the string, position,
/// metrics, colour, the paper its coverage is blended for, font selection,
/// overflow and clip, the lane it draws in, and the style: shadow, outline and
/// transform.
#[cfg(feature = "text")]
pub(super) fn hash_filtered_text(
    t: &crate::compositor::state::QueuedText,
    hasher: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;
    t.content.hash(hasher);
    t.position[0].to_bits().hash(hasher);
    t.position[1].to_bits().hash(hasher);
    t.font_size.to_bits().hash(hasher);
    t.line_height.to_bits().hash(hasher);
    for c in t.color.to_linear_rgba() {
        c.to_bits().hash(hasher);
    }
    t.paper
        .map(|paper| [paper.linear_r(), paper.linear_g(), paper.linear_b()].map(f32::to_bits))
        .hash(hasher);
    t.font_family.hash(hasher);
    t.font_weight.hash(hasher);
    t.font_style.hash(hasher);
    t.font_features.hash(hasher);
    t.font_variations.hash(hasher);
    t.overflow.hash(hasher);
    t.clip_bounds.map(|c| c.map(f32::to_bits)).hash(hasher);
    t.max_width.map(f32::to_bits).hash(hasher);
    t.letter_spacing.to_bits().hash(hasher);
    t.text_scale.to_bits().hash(hasher);
    t.rotation.to_bits().hash(hasher);
    t.plane_3d.is_some().hash(hasher);
    if let Some(p) = &t.plane_3d {
        p.hash_bits(hasher);
    }
    t.scalable.hash(hasher);
    if let Some(s) = &t.style {
        let transform = &s.transform;
        for v in s
            .fill
            .iter()
            .chain(&s.outline_color)
            .chain(&s.shadow_color)
            .chain(&s.shadow_offset)
            .chain(&[s.outline_width, s.shadow_blur])
            .chain(&[
                transform.skew,
                transform.rotation,
                transform.scale.0,
                transform.scale.1,
            ])
        {
            v.to_bits().hash(hasher);
        }
        transform
            .origin
            .map(|(x, y)| (x.to_bits(), y.to_bits()))
            .hash(hasher);
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "text")]
    mod filtered_text_hash {
        use super::super::hash_filtered_text;
        use crate::compositor::Compositor;
        use crate::compositor::state::QueuedText;
        use std::hash::Hasher;

        fn queued(build: impl FnOnce(&mut Compositor)) -> QueuedText {
            let mut compositor = Compositor::create_empty(200, 100, 1.0);
            build(&mut compositor);
            compositor.state.text.queued_text.remove(0)
        }

        /// A way to queue the label, and what it varies.
        type Variant = (&'static str, fn(&mut Compositor));

        fn hash(text: &QueuedText) -> u64 {
            let mut hasher = crate::hash::FastHasher::default();
            hash_filtered_text(text, &mut hasher);
            hasher.finish()
        }

        /// A label's paper sets the coverage its glyphs blend with on a
        /// target that blends in linear light, so the layer is drawn again
        /// when it changes.
        #[test]
        fn a_filtered_label_s_paper_is_in_its_key() {
            use crate::api::Color;
            let bare = queued(|c| c.text("Blur").size(36.0).queue());
            let on_white = queued(|c| c.text("Blur").size(36.0).paper(Color::WHITE).queue());
            let on_black = queued(|c| c.text("Blur").size(36.0).paper(Color::BLACK).queue());
            assert_ne!(hash(&bare), hash(&on_white));
            assert_ne!(hash(&on_white), hash(&on_black));
        }

        /// A filtered label's lane and its style's transform each change
        /// its glyphs, so each changes the layer's key.
        #[test]
        fn a_filtered_label_s_lane_and_transform_are_in_its_key() {
            let base = queued(|c| c.text("Blur").size(36.0).italic(-0.2).queue());
            let scalable = queued(|c| c.text("Blur").size(36.0).italic(-0.2).scalable().queue());
            assert_ne!(hash(&base), hash(&scalable), "the lane");
            let variants: [Variant; 4] = [
                ("skew", |c| c.text("Blur").size(36.0).italic(-0.3).queue()),
                ("rotation", |c| {
                    c.text("Blur").size(36.0).italic(-0.2).rotation(0.1).queue();
                }),
                ("scale", |c| {
                    c.text("Blur")
                        .size(36.0)
                        .italic(-0.2)
                        .scale(1.0, 1.5)
                        .queue();
                }),
                ("origin", |c| {
                    c.text("Blur")
                        .size(36.0)
                        .italic(-0.2)
                        .transform_origin(2.0, 3.0)
                        .queue();
                }),
            ];
            for (what, build) in variants {
                assert_ne!(hash(&base), hash(&queued(build)), "the transform's {what}");
            }
        }
    }

    #[cfg(feature = "text")]
    mod container_cuts {
        use crate::api::{Color, Quad, Style};
        use crate::compositor::layer_overlay::OverlayPhases;
        use crate::layout::ClippedQuadGroup;

        const NO_OVERLAYS: OverlayPhases = OverlayPhases {
            tree: 0,
            layer: false,
        };

        fn main_group(z: f32) -> ClippedQuadGroup {
            ClippedQuadGroup {
                quads: vec![Quad {
                    position: [0.0, 0.0, z],
                    size: [10.0, 10.0],
                    style: Style::new().background(Color::WHITE),
                    render_layer: Default::default(),
                    camera: None,
                }],
                ..Default::default()
            }
        }

        #[test]
        fn a_container_below_a_lifted_quad_cuts_the_main_phase() {
            let z0 = crate::compositor::z_band::ZOrder::new(0.0, 0);
            let groups = [main_group(0.0), main_group(1.0)];
            let cuts = super::super::compute_phase_cuts(&[], &groups, &[z0], 0, false, NO_OVERLAYS);
            assert_eq!(cuts.main, vec![z0]);
        }

        #[test]
        fn a_container_with_nothing_above_it_adds_no_cut() {
            let z0 = crate::compositor::z_band::ZOrder::new(0.0, 0);
            let groups = [main_group(0.0)];
            let cuts = super::super::compute_phase_cuts(&[], &groups, &[z0], 0, false, NO_OVERLAYS);
            assert!(cuts.main.is_empty());
        }

        /// An overlay-layer quad above the container leaves the main phase,
        /// so it no longer cuts it; the layer-overlay phase bands it instead.
        #[test]
        fn a_lifted_quad_leaves_the_main_phase_cuts() {
            let z0 = crate::compositor::z_band::ZOrder::new(0.0, 0);
            let mut group = main_group(0.0);
            group.quads.push(
                Quad::new()
                    .z(1.0)
                    .size(10.0, 10.0)
                    .color(Color::WHITE)
                    .layer(crate::backend::buffers::RenderLayer::Overlay),
            );
            let overlays = OverlayPhases {
                tree: 0,
                layer: true,
            };
            let cuts = super::super::compute_phase_cuts(&[], &[group], &[z0], 0, false, overlays);
            assert!(cuts.main.is_empty());
            assert_eq!(
                cuts.overlay,
                vec![Vec::<crate::compositor::z_band::ZOrder>::new()]
            );
        }

        /// Main-tree text at z >= 1000 stays in the main phase when untagged,
        /// while text tagged with `overlay_index: Some(0)` routes to overlay 0
        /// even with no overlay quad groups.
        #[test]
        fn overlay_index_routes_high_z_main_text_and_text_only_overlays() {
            let mut comp = crate::compositor::Compositor::create_empty(200, 200, 1.0);
            comp.text("MainHigh").at(0.0, 0.0).z(1500.0).queue();
            let main_high = comp.state.text.queued_text.pop().expect("main text");
            assert!(super::super::is_main_phase_text(&main_high, false));

            comp.text("OverlayOnly").at(0.0, 0.0).z(1001.0).queue();
            let mut overlay_only = comp.state.text.queued_text.pop().expect("overlay text");
            overlay_only.overlay_index = Some(0);
            assert!(!super::super::is_main_phase_text(&overlay_only, false));

            let overlays = OverlayPhases {
                tree: 1,
                layer: false,
            };
            let cuts = super::super::compute_phase_cuts(
                &[main_high, overlay_only],
                &[main_group(2000.0)],
                &[],
                0,
                false,
                overlays,
            );
            // Main-phase quad at z 2000 sits above main-phase text at z 1500,
            // so the main phase cuts at 1500 while overlay 0 has no cuts.
            assert_eq!(
                cuts.main,
                vec![crate::compositor::z_band::ZOrder::new(1500.0, 0)]
            );
            assert_eq!(
                cuts.overlay,
                vec![Vec::<crate::compositor::z_band::ZOrder>::new()]
            );
        }
    }

    /// A container cuts the main phase with no text in the scene, so the
    /// textless plan needs a band for each side of every such cut: the draw
    /// loops run once per band of the plan.
    #[cfg(not(feature = "text"))]
    #[test]
    fn the_textless_plan_has_every_band_of_the_main_phase() {
        let plan = super::ClippedTextPlan::empty(3, 2);
        let bands: Vec<usize> = plan.bands.iter().map(Vec::len).collect();
        assert_eq!(bands, [3, 1, 1]);
    }

    // --- Alpha mask coalescing tests ---

    fn make_mask(
        bounds: [f32; 4],
        radii: [f32; 4],
        feather: f32,
    ) -> crate::layout::AlphaMaskRegion {
        crate::layout::AlphaMaskRegion {
            shape: crate::api::Shape::RoundedRect,
            bounds,
            corner_radii: radii,
            feather,
        }
    }

    #[test]
    fn alpha_masks_match_identical() {
        let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        assert!(super::alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_mismatch_bounds() {
        let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        let b = make_mask([10.0, 20.0, 200.0, 50.0], [5.0; 4], 1.0);
        assert!(!super::alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_mismatch_radii() {
        let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        let b = make_mask([10.0, 20.0, 100.0, 50.0], [8.0, 5.0, 5.0, 5.0], 1.0);
        assert!(!super::alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_mismatch_feather() {
        let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 2.0);
        assert!(!super::alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_match_feather_within_epsilon() {
        let a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0005);
        assert!(super::alpha_masks_match(&a, &b));
    }

    #[test]
    fn alpha_masks_mismatch_shape() {
        let mut a = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        a.shape = crate::api::Shape::Ellipse;
        let b = make_mask([10.0, 20.0, 100.0, 50.0], [5.0; 4], 1.0);
        assert!(!super::alpha_masks_match(&a, &b));
    }

    // ---------------------------------------------------------------------------
    // Stratum boundary accumulator tests
    // ---------------------------------------------------------------------------

    use super::{QuadBackdropInfo, StratumBounds, compute_stratum_boundaries};

    fn q(is_backdrop: bool, z: f32) -> QuadBackdropInfo {
        QuadBackdropInfo {
            is_backdrop,
            original_z: z,
        }
    }

    fn sb(start: u32, count: u32, region_sources: &[u32]) -> StratumBounds {
        StratumBounds {
            start,
            count,
            region_sources: region_sources.to_vec(),
        }
    }

    /// Zero backdrops → single stratum spanning all quads, no regions.
    #[test]
    fn strata_zero_backdrops() {
        let quads = [q(false, 1.0), q(false, 2.0), q(false, 3.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(strata, vec![sb(0, 3, &[])]);
    }

    /// One backdrop in the middle splits into two strata:
    /// stratum 0 = content before backdrop (with the backdrop's region for the
    /// blur composite), stratum 1 = backdrop quad + content after (no regions,
    /// SDF draws on top).
    #[test]
    fn strata_one_backdrop_middle() {
        let quads = [q(false, 1.0), q(false, 2.0), q(true, 3.0), q(false, 4.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(strata, vec![sb(0, 2, &[2]), sb(2, 2, &[])]);
    }

    /// Two backdrops at the same z merge into one boundary.
    #[test]
    fn strata_two_backdrops_same_z() {
        let quads = [q(false, 1.0), q(true, 2.0), q(true, 2.0), q(false, 3.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 1, &[1, 2]), // content before, 2 merged regions
                sb(1, 3, &[]),     // both backdrops + trailing content
            ]
        );
    }

    /// Two backdrops at distinct z → three strata.
    #[test]
    fn strata_two_backdrops_distinct_z() {
        let quads = [
            q(false, 1.0),
            q(true, 2.0),
            q(false, 3.0),
            q(true, 4.0),
            q(false, 5.0),
        ];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 1, &[1]), // content before z=2 backdrop
                sb(1, 2, &[3]), // z=2 quad + middle content, z=4's region
                sb(3, 2, &[]),  // z=4 quad + trailing content
            ]
        );
    }

    /// First quad is a backdrop → stratum 0 has count=0 (empty content, blur runs
    /// first), stratum 1 has the backdrop quad + following content.
    #[test]
    fn strata_backdrop_is_first_quad() {
        let quads = [q(true, 1.0), q(false, 2.0), q(false, 3.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 0, &[0]), // empty, 1 region
                sb(0, 3, &[]),  // backdrop + content
            ]
        );
    }

    /// Last quad is a backdrop → two strata.
    #[test]
    fn strata_backdrop_is_last_quad() {
        let quads = [q(false, 1.0), q(false, 2.0), q(true, 3.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 2, &[2]), // content before, 1 region
                sb(2, 1, &[]),  // backdrop quad only
            ]
        );
    }

    /// Every quad is a backdrop at distinct z → N+1 strata (empty first + one per quad).
    #[test]
    fn strata_every_quad_is_backdrop() {
        let quads = [q(true, 1.0), q(true, 2.0), q(true, 3.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 0, &[0]), // empty, z=1 region
                sb(0, 1, &[1]), // z=1 quad, z=2 region
                sb(1, 1, &[2]), // z=2 quad, z=3 region
                sb(2, 1, &[]),  // z=3 quad, no regions
            ]
        );
    }

    /// Empty group → single stratum with zero count.
    #[test]
    fn strata_empty_group() {
        let strata = compute_stratum_boundaries(&[]);
        assert_eq!(strata, vec![sb(0, 0, &[])]);
    }

    /// All backdrops at the same z → two strata: one with all regions, one with all quads.
    #[test]
    fn strata_all_backdrops_same_z() {
        let quads = [q(true, 1.0), q(true, 1.0), q(true, 1.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 0, &[0, 1, 2]), // empty, 3 merged regions
                sb(0, 3, &[]),        // all 3 backdrop quads
            ]
        );
    }

    /// Merged same-z backdrops need not be consecutive: a content quad tied at
    /// the same z can sit between them in the z-sorted input. The region sources
    /// must be the backdrop quads' indices — the interleaved content quad must
    /// not appear. This is the case a count-based reconstruction ("the first N
    /// quads of the next stratum") gets wrong.
    #[test]
    fn strata_interleaved_same_z_backdrops_attach_correct_sources() {
        let quads = [q(true, 5.0), q(false, 5.0), q(true, 5.0), q(false, 6.0)];
        let strata = compute_stratum_boundaries(&quads);
        assert_eq!(
            strata,
            vec![
                sb(0, 0, &[0, 2]), // both backdrops, NOT the content quad at 1
                sb(0, 4, &[]),     // everything renders in the merged stratum
            ]
        );
    }

    /// Structural invariants over every backdrop placement pattern of length 6
    /// (z ascending with ties): strata tile `0..len` contiguously, every region
    /// source is a backdrop quad, and stratum N's sources all lie inside stratum
    /// N+1's range (the backdrop that closed N opens N+1). Production adds a
    /// constant `group_start` to every `start`, which preserves all of these.
    #[test]
    fn strata_tile_input_and_sources_are_next_stratum_backdrops() {
        const LEN: usize = 6;
        for pattern in 0u32..(1 << LEN) {
            for z_step in [0.0, 1.0] {
                // z_step 0.0 makes every quad the same z (maximal merging);
                // 1.0 gives strictly ascending z (no merging).
                let quads: Vec<QuadBackdropInfo> = (0..LEN)
                    .map(|i| q(pattern & (1 << i) != 0, i as f32 * z_step))
                    .collect();
                let strata = compute_stratum_boundaries(&quads);

                let mut expected_start = 0u32;
                for (i, stratum) in strata.iter().enumerate() {
                    assert_eq!(
                        stratum.start, expected_start,
                        "pattern {pattern:06b} z_step {z_step}: stratum {i} not contiguous"
                    );
                    expected_start += stratum.count;

                    for &src in &stratum.region_sources {
                        assert!(
                            quads[src as usize].is_backdrop,
                            "pattern {pattern:06b} z_step {z_step}: source {src} is not a backdrop"
                        );
                        let next = &strata[i + 1];
                        assert!(
                            (next.start..next.start + next.count).contains(&src),
                            "pattern {pattern:06b} z_step {z_step}: source {src} outside next stratum"
                        );
                    }
                }
                assert_eq!(
                    expected_start,
                    quads.len() as u32,
                    "pattern {pattern:06b} z_step {z_step}: strata do not cover the input"
                );
                assert!(
                    strata.last().is_some_and(|s| s.region_sources.is_empty()),
                    "pattern {pattern:06b} z_step {z_step}: final stratum has regions"
                );
            }
        }
    }

    /// The rotation embedded in a `BackdropRegion` recovers the z-axis rotation
    /// angle from the instance quaternion `(0, 0, sin θ/2, cos θ/2)`.
    #[test]
    fn build_backdrop_region_rotation_extraction() {
        use crate::backend::buffers::QuadInstance;

        for degrees in [0.0f32, 45.0, 90.0, 180.0] {
            let theta = degrees.to_radians();
            let quad = QuadInstance {
                rotation: [0.0, 0.0, (theta / 2.0).sin(), (theta / 2.0).cos()],
                ..QuadInstance::default()
            };
            let region = super::build_backdrop_region(
                &quad,
                None,
                crate::compositor::config::BackdropConfig::default(),
            );
            assert!(
                (region.rotation - theta).abs() < 1e-5,
                "{degrees}°: expected {theta}, got {}",
                region.rotation
            );
        }
    }

    /// The cached layer is reused exactly when its texels would be unchanged:
    /// a whole-pixel move and a change of composite opacity keep the key; a
    /// sub-pixel move shifts the content within the texels and changes it.
    #[test]
    fn layer_cache_key_tracks_the_texels() {
        use crate::layout::{ClippedQuadGroup, FilterRegion};

        let group = |x: f32, opacity: f32| ClippedQuadGroup {
            filter: Some(FilterRegion::fade([x, 10.0, 40.0, 20.0], opacity)),
            quads: vec![crate::api::Quad::new().at(x, 10.0).size(40.0, 20.0)],
            ..Default::default()
        };
        let key = |x: f32, opacity: f32| {
            super::FilterLayer::plan(
                &group(x, opacity),
                2.0,
                [0.0, 0.0, 400.0, 300.0],
                8192,
                u64::MAX,
                |_| crate::backend::textures::TextureStamp::None,
            )
            .and_then(|layer| layer.cache_key)
        };
        assert_eq!(key(10.25, 0.5), key(11.25, 0.5), "a two-pixel move at 2×");
        assert_eq!(key(10.25, 0.5), key(10.75, 0.5), "a one-pixel move at 2×");
        assert_ne!(key(10.25, 0.5), key(10.5, 0.5), "a half-pixel move at 2×");
        assert_eq!(key(10.25, 0.5), key(10.25, 0.9), "composite opacity");
    }

    /// Copies of one layer laid out at different places share its key: the
    /// inset that placed each copy draws nothing.
    #[test]
    fn layer_cache_key_ignores_what_only_places_a_copy() {
        use crate::api::Style;
        use crate::layout::{ClippedQuadGroup, FilterRegion};

        let copy = |x: f32| ClippedQuadGroup {
            filter: Some(FilterRegion::fade([x, 10.0, 40.0, 20.0], 0.5)),
            quads: vec![
                crate::api::Quad::new()
                    .at(x, 10.0)
                    .size(40.0, 20.0)
                    .with_style(
                        Style::new()
                            .left(x)
                            .width(40.0)
                            .background(crate::api::Color::WHITE),
                    ),
            ],
            ..Default::default()
        };
        let key = |x: f32| {
            super::FilterLayer::plan(
                &copy(x),
                1.0,
                [0.0, 0.0, 400.0, 300.0],
                8192,
                u64::MAX,
                |_| crate::backend::textures::TextureStamp::None,
            )
            .and_then(|layer| layer.cache_key)
        };
        assert_eq!(key(10.0), key(110.0));
    }

    /// A multi-group filter span shares one RTT target and composite-time
    /// ancestor clip across all member groups, marks inner alpha masks
    /// separately from ancestor masks, and hashes every inner clip/mask
    /// relative to the RTT origin.
    #[test]
    fn filter_layer_plan_span_shares_target_tracks_inner_masks_and_cache_key() {
        use crate::api::{Filter, FilterChain, Quad, Shape};
        use crate::layout::{AlphaMaskRegion, ClippedQuadGroup, FilterRegion};

        let build_span = |dx: f32, inner_clip_w: f32, inner_mask_r: f32| {
            let ancestor_clip = Some([dx, 0.0, 200.0, 150.0]);
            let region = FilterRegion::new(
                FilterChain::new(Filter::Grayscale(1.0)),
                [dx + 10.0, 10.0, 180.0, 120.0],
            )
            .with_ancestor_clip(ancestor_clip, None);
            let inner_mask = AlphaMaskRegion {
                shape: Shape::RoundedRect,
                bounds: [dx + 20.0, 20.0, 80.0, 40.0],
                corner_radii: [inner_mask_r; 4],
                feather: 0.0,
            };
            vec![
                ClippedQuadGroup {
                    clip_rect: ancestor_clip,
                    filter: Some(region.clone()),
                    quads: vec![Quad::new().at(dx + 10.0, 10.0).size(180.0, 120.0)],
                    ..Default::default()
                },
                ClippedQuadGroup {
                    clip_rect: Some([dx + 20.0, 70.0, inner_clip_w, 40.0]),
                    filter: Some(region.clone()),
                    quads: vec![Quad::new().at(dx + 20.0, 70.0).size(120.0, 40.0)],
                    ..Default::default()
                },
                ClippedQuadGroup {
                    clip_rect: Some([dx + 20.0, 20.0, 80.0, 40.0]),
                    alpha_mask: Some(inner_mask),
                    filter: Some(region),
                    quads: vec![Quad::new().at(dx + 20.0, 20.0).size(80.0, 40.0)],
                    ..Default::default()
                },
            ]
        };

        let plan = |span: &[ClippedQuadGroup]| {
            super::FilterLayer::plan_span(
                span,
                1.0,
                [0.0, 0.0, 400.0, 300.0],
                8192,
                u64::MAX,
                |_| crate::backend::textures::TextureStamp::None,
            )
            .expect("planned span")
        };

        let span_a = build_span(0.0, 80.0, 12.0);
        let planned_a = plan(&span_a);
        assert_eq!(planned_a.len(), 3);
        assert_eq!(planned_a[0].target, planned_a[1].target);
        assert_eq!(planned_a[0].target, planned_a[2].target);
        assert_eq!(planned_a[0].ancestor_clip, Some([0.0, 0.0, 200.0, 150.0]));
        assert!(planned_a[0].cache_key.is_some());
        assert_eq!(planned_a[1].cache_key, None);
        assert_eq!(planned_a[2].cache_key, None);
        assert!(!planned_a[0].has_inner_alpha_mask);
        assert!(!planned_a[1].has_inner_alpha_mask);
        assert!(planned_a[2].has_inner_alpha_mask);

        // Whole-pixel translation preserves the span cache key.
        let span_shifted = build_span(24.0, 80.0, 12.0);
        let planned_shifted = plan(&span_shifted);
        assert_eq!(planned_a[0].cache_key, planned_shifted[0].cache_key);

        // Changing either the inner clip rect or inner alpha mask invalidates the key.
        let span_reclipped = build_span(0.0, 60.0, 12.0);
        let span_remasked = build_span(0.0, 80.0, 4.0);
        assert_ne!(planned_a[0].cache_key, plan(&span_reclipped)[0].cache_key);
        assert_ne!(planned_a[0].cache_key, plan(&span_remasked)[0].cache_key);
    }

    /// A layer holding a foreign texture is never cached: its quads stay the same
    /// while the texels under them change every frame the producer renders.
    #[test]
    fn a_layer_sampling_a_foreign_texture_has_no_cache_key() {
        use crate::api::{ForeignTextureId, Quad, TextureId};
        use crate::layout::{ClippedQuadGroup, FilterRegion};

        let foreign = ForeignTextureId(3);
        let group = |quad: Quad| ClippedQuadGroup {
            filter: Some(FilterRegion::fade([0.0, 0.0, 40.0, 20.0], 0.5)),
            quads: vec![Quad::new().size(40.0, 20.0), quad],
            ..Default::default()
        };
        let stamp = |id: TextureId| {
            if id == foreign.texture() {
                crate::backend::textures::TextureStamp::Dynamic
            } else {
                crate::backend::textures::TextureStamp::Versioned {
                    id: id.0,
                    generation: 1,
                }
            }
        };
        let key = |group: &ClippedQuadGroup| {
            super::FilterLayer::plan(group, 1.0, [0.0, 0.0, 400.0, 300.0], 8192, u64::MAX, stamp)
                .and_then(|layer| layer.cache_key)
        };

        let showing = group(Quad::new().size(40.0, 20.0).foreign_texture(foreign));
        assert_eq!(key(&showing), None);

        let image = group(Quad::new().size(40.0, 20.0).with_texture(TextureId(9), 1.0));
        assert!(key(&image).is_some(), "an owned image keeps its key");
    }

    /// Cursor-reactive and time-animated materials cannot reuse a frozen filter
    /// layer texture across frames; static specular still caches.
    #[test]
    fn layer_filter_cache_skips_cursor_and_time_dynamic_materials() {
        use crate::api::Quad;
        use crate::backend::materials::{LightingMode, Material, SurfaceEffect};
        use crate::layout::{ClippedQuadGroup, FilterRegion};

        let group = |mat: Material| ClippedQuadGroup {
            filter: Some(FilterRegion::fade([0.0, 0.0, 80.0, 40.0], 0.5)),
            quads: vec![
                Quad::new()
                    .size(80.0, 40.0)
                    .with_style(crate::api::Style::new().with_material(mat)),
            ],
            ..Default::default()
        };
        let key = |mat: Material| {
            super::FilterLayer::plan(
                &group(mat),
                1.0,
                [0.0, 0.0, 400.0, 300.0],
                8192,
                u64::MAX,
                |_| crate::backend::textures::TextureStamp::None,
            )
            .and_then(|layer| layer.cache_key)
        };

        assert_eq!(
            key(Material::new()
                .specular(0.6, 16.0)
                .dynamic_lighting(LightingMode::Cursor, 0.5)),
            None
        );
        assert_eq!(
            key(Material::new()
                .specular(0.6, 16.0)
                .dynamic_lighting(LightingMode::Animated, 0.5)),
            None
        );
        assert_eq!(
            key(Material::new().surface_effect(SurfaceEffect::Shimmer, 0.3)),
            None
        );
        assert!(
            key(Material::new().specular(0.6, 16.0)).is_some(),
            "static specular keeps its filter cache key"
        );
    }

    #[test]
    fn filter_layer_plan_cuts_oversized_layer_to_shifted_target_bounds() {
        use crate::api::{Filter, Quad};
        use crate::layout::{ClippedQuadGroup, FilterRegion};

        // A tall filtered layer inside an overscanned scroll target starting
        // above the window (`y = -300.0`, height `500.0`) with a small max_dim
        // that forces cutting to `target_bounds`.
        let group = ClippedQuadGroup {
            filter: Some(FilterRegion::new(
                Filter::Blur(2.0).into(),
                [20.0, -250.0, 80.0, 1000.0],
            )),
            quads: vec![Quad::new().at(20.0, -250.0).size(80.0, 1000.0)],
            ..Default::default()
        };
        let planned = super::FilterLayer::plan(
            &group,
            1.0,
            [10.0, -300.0, 200.0, 500.0],
            600,
            u64::MAX,
            |_| crate::backend::textures::TextureStamp::None,
        )
        .expect("planned filter layer");
        assert!(
            planned.target.origin.1 < 0.0,
            "overscanned layer target above y=0 must keep negative origin, got {:?}",
            planned.target.origin
        );
    }
}

#[cfg(all(test, feature = "text"))]
mod band_text_tests {
    use super::{BandText, GlyphLane, GlyphRun, TextRun};
    use crate::api::text_content::VibrantTextConfig;

    fn glyphs(lane: GlyphLane, start: u32, count: u32) -> TextRun {
        TextRun::Glyphs(GlyphRun {
            lane,
            start,
            count,
            plane_3d: None,
            stencil_range: None,
        })
    }

    #[test]
    fn lines_of_one_lane_in_a_row_draw_as_one_run() {
        let mut band = BandText::default();
        band.push_glyphs(GlyphLane::Plain, 0, 4);
        band.push_glyphs(GlyphLane::Plain, 4, 3);
        assert_eq!(band.runs(), [glyphs(GlyphLane::Plain, 0, 7)]);
    }

    #[test]
    fn a_line_of_another_lane_starts_a_run_and_the_lane_resumes_after_it() {
        let mut band = BandText::default();
        band.push_glyphs(GlyphLane::Plain, 0, 4);
        band.push_glyphs(GlyphLane::Styled, 0, 9);
        band.push_glyphs(GlyphLane::Plain, 4, 2);
        assert_eq!(
            band.runs(),
            [
                glyphs(GlyphLane::Plain, 0, 4),
                glyphs(GlyphLane::Styled, 0, 9),
                glyphs(GlyphLane::Plain, 4, 2),
            ]
        );
    }

    #[test]
    fn a_line_that_does_not_continue_its_lanes_range_starts_a_run() {
        let mut band = BandText::default();
        band.push_glyphs(GlyphLane::Plain, 0, 4);
        band.push_glyphs(GlyphLane::Plain, 10, 2);
        assert_eq!(
            band.runs(),
            [
                glyphs(GlyphLane::Plain, 0, 4),
                glyphs(GlyphLane::Plain, 10, 2)
            ]
        );
    }

    #[test]
    fn vibrant_lines_in_a_row_share_a_run_and_keep_their_own_ranges() {
        let config = VibrantTextConfig::default();
        let mut band = BandText::default();
        band.push_vibrant(0, 3, config);
        band.push_vibrant(3, 5, config);
        band.push_glyphs(GlyphLane::Plain, 0, 1);
        assert_eq!(
            band.runs(),
            [
                TextRun::Vibrant(vec![(0, 3, config, None), (3, 5, config, None)]),
                glyphs(GlyphLane::Plain, 0, 1),
            ]
        );
    }

    #[test]
    fn a_vibrant_line_after_another_lane_starts_a_run() {
        let config = VibrantTextConfig::default();
        let mut band = BandText::default();
        band.push_vibrant(0, 3, config);
        band.push_glyphs(GlyphLane::Plain, 0, 1);
        band.push_vibrant(3, 2, config);
        assert_eq!(
            band.runs(),
            [
                TextRun::Vibrant(vec![(0, 3, config, None)]),
                glyphs(GlyphLane::Plain, 0, 1),
                TextRun::Vibrant(vec![(3, 2, config, None)]),
            ]
        );
    }

    #[test]
    fn a_line_with_no_glyphs_leaves_the_runs_as_they_were() {
        let mut band = BandText::default();
        band.push_glyphs(GlyphLane::Plain, 0, 4);
        band.push_glyphs(GlyphLane::Styled, 0, 0);
        band.push_vibrant(0, 0, VibrantTextConfig::default());
        band.push_glyphs(GlyphLane::Plain, 4, 1);
        assert_eq!(band.runs(), [glyphs(GlyphLane::Plain, 0, 5)]);
    }

    #[test]
    fn a_layer_without_vibrant_text_keeps_every_glyph_run() {
        let mut band = BandText::default();
        band.push_glyphs(GlyphLane::Styled, 0, 2);
        band.push_glyphs(GlyphLane::Plain, 0, 4);
        assert_eq!(
            band.into_glyph_runs(),
            [
                GlyphRun {
                    lane: GlyphLane::Styled,
                    start: 0,
                    count: 2,
                    plane_3d: None,
                    stencil_range: None,
                },
                GlyphRun {
                    lane: GlyphLane::Plain,
                    start: 0,
                    count: 4,
                    plane_3d: None,
                    stencil_range: None,
                },
            ]
        );
    }
}
