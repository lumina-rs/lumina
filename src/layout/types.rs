//! Core types for the layout system.
//!
//! This module contains the fundamental types used throughout the layout engine:
//! - [`Rect`]: A rectangle for hit testing and bounds queries
//! - [`ClippedQuadGroup`]: Groups of quads sharing a clip rect
//! - [`PositionedText`]: Text data with computed position for rendering
//! - [`SceneOutput`]: Combined quads + text from a single tree walk
//! - [`LayoutError`]: Errors from layout operations
//! - [`TraversalPosition`]: Accumulated position state for tree recursion
//! - [`TraversalContext`]: Full inherited state for clipped/animated tree walks

use taffy::NodeId;

use crate::api::text_content::VibrantTextConfig;
use crate::api::text_content::{TextOutline, TextOverflow, TextShadow};
use crate::api::{Color, FilterChain, Quad, Shape, ViewId};

/// A positioned clip shape for stencil-based clipping.
///
/// Contains all the information needed to render a clip mask to the stencil buffer:
/// the shape primitive, its position/size in logical pixels, and corner radii.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ClipRegion {
    /// The shape to clip to.
    pub shape: Shape,
    /// Position and size in logical pixels [x, y, width, height].
    pub bounds: [f32; 4],
    /// Corner radii for RoundedRect clips [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: [f32; 4],
    /// Stencil nesting depth (1-based). Used for nested clip regions.
    pub depth: u8,
    /// Clockwise 2D planar rotation in radians about the center of `bounds`.
    pub rotation: f32,
}

impl ClipRegion {
    /// Creates a new stencil [`ClipRegion`].
    pub const fn new(shape: Shape, bounds: [f32; 4], corner_radii: [f32; 4], depth: u8) -> Self {
        Self {
            shape,
            bounds,
            corner_radii,
            depth,
            rotation: 0.0,
        }
    }

    /// Sets the clockwise 2D rotation (in radians) of this clip region about its center.
    pub const fn with_rotation(mut self, rotation: f32) -> Self {
        self.rotation = rotation;
        self
    }

    /// Mutates this clip region in place and returns it.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Configuration for an alpha mask region.
///
/// Contains the information needed to render an SDF shape to an R8 mask texture
/// and composite children through it. Unlike [`ClipRegion`] (binary stencil),
/// alpha masks produce smooth falloff at the mask boundary.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct AlphaMaskRegion {
    /// The shape to mask to.
    pub shape: Shape,
    /// Position and size in logical pixels [x, y, width, height].
    pub bounds: [f32; 4],
    /// Corner radii for RoundedRect masks [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: [f32; 4],
    /// Feather width in logical pixels (edge softness).
    pub feather: f32,
}

impl AlphaMaskRegion {
    /// Creates a new [`AlphaMaskRegion`].
    pub const fn new(shape: Shape, bounds: [f32; 4], corner_radii: [f32; 4], feather: f32) -> Self {
        Self {
            shape,
            bounds,
            corner_radii,
            feather,
        }
    }

    /// Mutates this alpha mask region in place and returns it.
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

/// Inherited clip state from ancestors *outside* a [`FilterRegion`]
/// ("filter first, ancestor clip second").
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum FilterAncestorClip {
    /// Inherit the composite-time clip from the filtered group's own
    /// `clip_rect` and `alpha_mask` (default for direct [`FilterRegion::new`]
    /// and [`FilterRegion::fade`] callers).
    #[default]
    FromGroup,
    /// Explicit ancestor clip captured when entering the filtered view in
    /// `ViewTree`. Any tighter `clip_rect`, `alpha_mask`, or `clip_shapes` on
    /// member groups is an *inner* clip applied inside the filter RTT before
    /// the chain runs.
    Explicit {
        /// Inherited axis-aligned clip rect in logical pixels `[x, y, w, h]`.
        clip_rect: Option<[f32; 4]>,
        /// Inherited rounded or custom alpha mask region.
        alpha_mask: Option<AlphaMaskRegion>,
    },
}

/// Rendered scene of a [`View::mask`](crate::View::mask) view, laid out in the
/// masked element's local coordinate box (`0..width × 0..height`).
#[derive(Debug, Clone)]
pub struct ViewMaskData {
    /// Mask rendering configuration (mode, invert, blur_radius, offset).
    pub config: crate::api::ViewMaskConfig,
    /// Mask view's generated clipped quad groups in local `[0..w, 0..h]` coords.
    pub quad_groups: Vec<ClippedQuadGroup>,
    /// Mask view's positioned text in local `[0..w, 0..h]` coords.
    pub text: Vec<PositionedText>,
    /// Deterministic content fingerprint covering `config`, `quad_groups`, and
    /// `text` for O(1) `FilterRegion` identity, `LayerFilterCache` keying, and
    /// `DamageTracker` invalidation.
    pub content_hash: u64,
}

impl PartialEq for ViewMaskData {
    fn eq(&self, other: &Self) -> bool {
        self.content_hash == other.content_hash
            && self.config == other.config
            && self.quad_groups.len() == other.quad_groups.len()
            && self.text.len() == other.text.len()
    }
}

impl ViewMaskData {
    /// Builds a [`ViewMaskData`] and computes its deterministic content hash.
    pub fn new(
        config: crate::api::ViewMaskConfig,
        quad_groups: Vec<ClippedQuadGroup>,
        text: Vec<PositionedText>,
    ) -> Self {
        let content_hash = Self::hash_contents(&config, &quad_groups, &text);
        Self {
            config,
            quad_groups,
            text,
            content_hash,
        }
    }

    /// Recomputes `content_hash` after mutating `config`, `quad_groups`, or `text`.
    pub(crate) fn rehash(&mut self) {
        self.content_hash = Self::hash_contents(&self.config, &self.quad_groups, &self.text);
    }

    fn hash_contents(
        config: &crate::api::ViewMaskConfig,
        quad_groups: &[ClippedQuadGroup],
        text: &[PositionedText],
    ) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = crate::hash::FastHasher::default();
        config.hash_params(&mut h);
        quad_groups.len().hash(&mut h);
        for g in quad_groups {
            if let Some(c) = g.clip_rect {
                1u8.hash(&mut h);
                for v in c {
                    v.to_bits().hash(&mut h);
                }
            } else {
                0u8.hash(&mut h);
            }
            g.clip_shapes.len().hash(&mut h);
            for cs in &g.clip_shapes {
                for v in cs.bounds {
                    v.to_bits().hash(&mut h);
                }
                for r in cs.corner_radii {
                    r.to_bits().hash(&mut h);
                }
                cs.rotation.to_bits().hash(&mut h);
                cs.depth.hash(&mut h);
                std::mem::discriminant(&cs.shape).hash(&mut h);
            }
            if let Some(ref m) = g.alpha_mask {
                1u8.hash(&mut h);
                for v in m.bounds {
                    v.to_bits().hash(&mut h);
                }
                for r in m.corner_radii {
                    r.to_bits().hash(&mut h);
                }
                m.feather.to_bits().hash(&mut h);
                std::mem::discriminant(&m.shape).hash(&mut h);
            } else {
                0u8.hash(&mut h);
            }
            g.quads.len().hash(&mut h);
            for q in &g.quads {
                for v in q.position {
                    v.to_bits().hash(&mut h);
                }
                for v in q.size {
                    v.to_bits().hash(&mut h);
                }
                q.style.paint_hash().hash(&mut h);
            }
        }
        text.len().hash(&mut h);
        for t in text {
            t.text.hash(&mut h);
            crate::api::text_content::hash_styled_spans(&t.spans, &mut h);
            t.x.to_bits().hash(&mut h);
            t.y.to_bits().hash(&mut h);
            t.z_index.to_bits().hash(&mut h);
            t.width.to_bits().hash(&mut h);
            t.height.to_bits().hash(&mut h);
            t.font_size.to_bits().hash(&mut h);
            t.line_height.to_bits().hash(&mut h);
            for c in t.color {
                c.to_bits().hash(&mut h);
            }
            t.text_scale.to_bits().hash(&mut h);
            t.rotation.to_bits().hash(&mut h);
            t.font_family.hash(&mut h);
            t.font_weight.hash(&mut h);
            t.clip_shapes.len().hash(&mut h);
            for cs in &t.clip_shapes {
                for v in cs.bounds {
                    v.to_bits().hash(&mut h);
                }
                cs.rotation.to_bits().hash(&mut h);
                cs.depth.hash(&mut h);
            }
        }
        h.finish()
    }
}

/// A CSS `filter` chain (or texture/view mask) applied to an element's own rendered subtree.
///
/// Unlike [`AlphaMaskRegion`] (which clips an element's *children*), a filter is
/// a **stacking-context isolation**: the element *and* its entire subtree render
/// into one offscreen layer, the chain runs over that layer, and the result is
/// composited back. So every quad in a filtered subtree — the element's own and
/// all descendants' — carries the same `FilterRegion`, which is what groups them
/// into one non-mergeable layer (see `filters_match` / `add_quad_to_group`).
///
/// `bounds` covers everything the filtered element paints — its box, and any
/// shadow, outline or child reaching past it — in the same logical-pixel space
/// as [`AlphaMaskRegion::bounds`]; the compositor scales it to physical pixels
/// and expands by the chain's spatial padding to size the layer RTT.
///
/// All quads in a subtree share a byte-identical clone of this region, so exact
/// equality (the derived `PartialEq`) is the correct grouping test — no float
/// tolerance is needed.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterRegion {
    /// The filter chain (colour ops + spatial `blur`/`drop-shadow`).
    pub chain: FilterChain,
    /// The layer's box `[x, y, width, height]` in logical pixels: for a filter,
    /// the filtered element's box grown to all it paints; for a
    /// [fade region](Self::fade), the extents of the fading content.
    pub bounds: [f32; 4],
    /// The filtered element's own box, in the same space as `bounds`: what a
    /// parameter authored against the element — a progressive blur's ramp —
    /// is measured in. A fade region's is its `bounds`.
    pub element: [f32; 4],
    /// Opacity the finished layer composites with, after the chain — CSS
    /// applies `opacity` after `filter`. `1.0` for a plain filter.
    pub opacity: f32,
    /// Ancestor clip applied at composite time, outside the filter chain.
    pub ancestor_clip: FilterAncestorClip,
    /// Optional texture-based alpha/luminance mask applied to this layer's
    /// rendered content.
    pub(crate) texture_mask: Option<crate::api::TextureMaskConfig>,
    /// Optional view-based alpha/luminance mask rendered from a mask [`View`](crate::View)
    /// subtree into an offscreen mask RTT and applied to this layer's content.
    pub(crate) view_mask: Option<std::sync::Arc<ViewMaskData>>,
    /// Routing identity, fixed at construction; see [`identity`](Self::identity).
    id: u64,
}

impl FilterRegion {
    /// A filter layer: `chain` over the element box `element`, composited
    /// opaque. The layer starts as the box; the scene walk grows it to
    /// everything the element paints (the grown box).
    pub fn new(chain: FilterChain, element: [f32; 4]) -> Self {
        Self::build(
            chain,
            element,
            element,
            1.0,
            FilterAncestorClip::FromGroup,
            None,
            None,
        )
    }

    /// A fade region: a layer with no chain, composited at `opacity`, so the
    /// subtree fades as one surface (group opacity) rather than primitive by
    /// primitive.
    pub fn fade(bounds: [f32; 4], opacity: f32) -> Self {
        Self::build(
            FilterChain::default(),
            bounds,
            bounds,
            opacity,
            FilterAncestorClip::FromGroup,
            None,
            None,
        )
    }

    /// Records the explicit ancestor clip inherited from outside this filter
    /// layer, separating composite-time ancestor clips from inner clips inside
    /// the filtered subtree.
    pub fn with_ancestor_clip(
        self,
        clip_rect: Option<[f32; 4]>,
        alpha_mask: Option<AlphaMaskRegion>,
    ) -> Self {
        Self::build(
            self.chain,
            self.bounds,
            self.element,
            self.opacity,
            FilterAncestorClip::Explicit {
                clip_rect,
                alpha_mask,
            },
            self.texture_mask,
            self.view_mask,
        )
    }

    /// Attaches a texture-based alpha/luminance mask to this layer.
    pub fn with_texture_mask(self, config: crate::api::TextureMaskConfig) -> Self {
        Self::build(
            self.chain,
            self.bounds,
            self.element,
            self.opacity,
            self.ancestor_clip,
            Some(config),
            self.view_mask,
        )
    }

    /// Attaches a rendered view mask ([`View::mask`](crate::View::mask)) to this layer.
    pub fn with_view_mask(self, data: std::sync::Arc<ViewMaskData>) -> Self {
        Self::build(
            self.chain,
            self.bounds,
            self.element,
            self.opacity,
            self.ancestor_clip,
            self.texture_mask,
            Some(data),
        )
    }

    /// Returns the layer's texture mask configuration, if any.
    #[inline]
    pub fn texture_mask(&self) -> Option<&crate::api::TextureMaskConfig> {
        self.texture_mask.as_ref()
    }

    /// Returns the layer's rendered view mask data, if any.
    #[inline]
    pub fn view_mask(&self) -> Option<&ViewMaskData> {
        self.view_mask.as_deref()
    }

    /// This layer, holding `bounds` — the same element and chain, under a
    /// new identity.
    pub(crate) fn grown_to(&self, bounds: [f32; 4]) -> Self {
        Self::build(
            self.chain.clone(),
            bounds,
            self.element,
            self.opacity,
            self.ancestor_clip.clone(),
            self.texture_mask,
            self.view_mask.clone(),
        )
    }

    fn build(
        chain: FilterChain,
        bounds: [f32; 4],
        element: [f32; 4],
        opacity: f32,
        ancestor_clip: FilterAncestorClip,
        texture_mask: Option<crate::api::TextureMaskConfig>,
        view_mask: Option<std::sync::Arc<ViewMaskData>>,
    ) -> Self {
        use std::hash::{Hash, Hasher};
        let mut hasher = crate::hash::FastHasher::default();
        chain.hash_params(&mut hasher);
        for v in bounds {
            v.to_bits().hash(&mut hasher);
        }
        opacity.to_bits().hash(&mut hasher);
        match &ancestor_clip {
            FilterAncestorClip::FromGroup => 0u8.hash(&mut hasher),
            FilterAncestorClip::Explicit {
                clip_rect,
                alpha_mask,
            } => {
                1u8.hash(&mut hasher);
                if let Some(c) = clip_rect {
                    1u8.hash(&mut hasher);
                    for v in c {
                        v.to_bits().hash(&mut hasher);
                    }
                } else {
                    0u8.hash(&mut hasher);
                }
                if let Some(m) = alpha_mask {
                    1u8.hash(&mut hasher);
                    for v in m.bounds {
                        v.to_bits().hash(&mut hasher);
                    }
                    for v in m.corner_radii {
                        v.to_bits().hash(&mut hasher);
                    }
                    m.feather.to_bits().hash(&mut hasher);
                    std::mem::discriminant(&m.shape).hash(&mut hasher);
                } else {
                    0u8.hash(&mut hasher);
                }
            }
        }
        if let Some(ref tm) = texture_mask {
            1u8.hash(&mut hasher);
            tm.hash_params(&mut hasher);
        } else {
            0u8.hash(&mut hasher);
        }
        if let Some(ref vm) = view_mask {
            1u8.hash(&mut hasher);
            vm.content_hash.hash(&mut hasher);
        } else {
            0u8.hash(&mut hasher);
        }
        Self {
            chain,
            bounds,
            element,
            opacity,
            ancestor_clip,
            texture_mask,
            view_mask,
            id: hasher.finish(),
        }
    }

    /// True for a [fade region](Self::fade): the layer only composites, so it
    /// needs one target and no filter pass.
    pub fn is_fade(&self) -> bool {
        self.chain.is_empty() && self.texture_mask.is_none() && self.view_mask.is_none()
    }

    /// The identity that routes a glyph to its layer: the same `u64` for every
    /// quad and every glyph of one filtered subtree, and distinct for a
    /// different subtree.
    ///
    /// The compositor renders a filtered subtree's quads as one isolation group
    /// but its text travels separately (see [`PositionedText`]); this identity
    /// is the handle that routes a glyph back to *its* layer — the same role
    /// [`PositionedText::scroll_container_key`] plays for scroll RTTs. It is
    /// derived once, at construction, from the chain's params, the bounds and
    /// the opacity — two distinct layers differ in `bounds` or, for a ghost
    /// fading out where a live view fades in, in `opacity` — and a
    /// [`LayerTransform`](super::LayerTransform) that later moves the bounds
    /// leaves it alone, because the glyphs it routes are moved without being
    /// re-tagged.
    ///
    /// This is identity for routing, not a content fingerprint: the layer-filter
    /// *cache* keys on rendered content (see `layer_filter_cache_key`), which is
    /// a different question.
    pub fn identity(&self) -> u64 {
        self.id
    }
}

/// A group of quads that share the same clip region.
///
/// Used by [`ViewTree::generate_clipped_quads`](super::ViewTree::generate_clipped_quads)
/// to enable clipping for views with `Overflow::Hidden` or `clip_shape`.
///
/// Clipping modes:
/// - `clip_rect` only: axis-aligned scissor rect (fast, GPU hardware)
/// - `clip_shapes` non-empty: stencil-based shape clipping (supports arbitrary shapes)
/// - `alpha_mask` present: RTT + mask texture compositing (feathered/gradient edges)
/// - Both: stencil clipping within the scissor rect bounds
///
/// Combined output from a single tree walk producing both quads and text.
///
/// Generating both in one walk halves the tree traversals, layout lookups, and
/// effective-style computations versus producing clipped quads and positioned
/// text in two separate passes.
pub struct SceneOutput {
    /// Clipped quad groups, z-sorted and grouped by clip state.
    pub quad_groups: Vec<ClippedQuadGroup>,
    /// Positioned text items with computed positions and clip bounds.
    pub text: Vec<PositionedText>,
    /// Scroll containers detected during generation.
    /// Maps container key → viewport bounds in logical pixels [x, y, w, h].
    /// The compositor uses this to manage content layer caches.
    pub scroll_containers: Vec<ScrollContainerInfo>,
    /// ViewTree rebuild counter at the time of generation.
    /// The compositor compares this against cached values to determine
    /// whether content layer caches are still valid.
    pub rebuild_counter: u64,
    /// Per-container content epochs matching [`ViewTree::content_epoch_for_key`].
    pub(crate) scroll_container_epochs: std::collections::HashMap<String, u64>,
    /// What the walk could not express. A subtree replayed from the scene
    /// cache is not walked, so it is counted only on the frame that cached it.
    pub(crate) drops: SceneDrops,
}

/// Filters a scene walk met but could not apply, for the frame's fidelity
/// report.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SceneDrops {
    /// Filtered elements inside a filtered ancestor: each renders as its own
    /// layer, which the ancestor's filter never reaches.
    pub(crate) nested_filters: usize,
    /// Stencil `clip_shape`s nested deeper than [`MAX_STENCIL_MASK_DEPTH`](crate::MAX_STENCIL_MASK_DEPTH).
    pub(crate) stencil_mask_depth: usize,
}

/// Opacity at or above which a fading subtree is not worth a layer: the fade
/// is visually complete, so it renders inline like any opaque content. The
/// same threshold the whole-tree RTT path uses (`needs_rtt`).
pub(crate) const FADE_OPACITY_MAX: f32 = 0.999;

/// Opacity at or below which a layer paints nothing: its content is left out
/// of the scene, and the compositor skips a layer faded to it.
pub(crate) const FADE_OPACITY_MIN: f32 = 0.001;

/// The rectangle `[x, y, width, height]` in logical pixels that `quads` and
/// `text` paint into — each quad grown by its outer shadow's reach, so a layer
/// covering it holds the shadow too. `None` when they paint nothing.
pub(crate) fn content_extents<'a>(
    quads: impl IntoIterator<Item = &'a Quad>,
    text: impl IntoIterator<Item = &'a PositionedText>,
) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for quad in quads {
        let reach = outer_shadow_reach(&quad.style);
        min_x = min_x.min(quad.position[0] - reach);
        min_y = min_y.min(quad.position[1] - reach);
        max_x = max_x.max(quad.position[0] + quad.size[0] + reach);
        max_y = max_y.max(quad.position[1] + quad.size[1] + reach);
    }
    for item in text {
        min_x = min_x.min(item.x);
        min_y = min_y.min(item.y);
        max_x = max_x.max(item.x + item.width);
        max_y = max_y.max(item.y + item.height);
    }
    (min_x < max_x && min_y < max_y).then_some([min_x, min_y, max_x - min_x, max_y - min_y])
}

/// The farthest an outer shadow of this style reaches beyond its quad on any
/// side: `|offset| + 3σ + spread` with σ = `blur` / 2 — the same expansion
/// the SDF shader applies to the instance footprint. Checks both shadow
/// homes (style list and inline material). Inset shadows never leave the box.
fn outer_shadow_reach(style: &crate::api::Style) -> f32 {
    fn reach_of(shadows: &[crate::Shadow]) -> f32 {
        shadows
            .iter()
            .filter(|s| !s.inset)
            .map(|s| s.offset[0].hypot(s.offset[1]) + 1.5 * s.blur + s.spread.max(0.0))
            .fold(0.0, f32::max)
    }
    let mut reach = reach_of(style.box_shadows());
    if let Some(material) = &style.inline_material {
        reach = reach.max(reach_of(material.shadows()));
    }
    reach
}

/// Information about a scroll container detected during scene generation.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ScrollContainerInfo {
    /// Stable key of the scroll container view.
    pub key: String,
    /// Viewport bounds in logical pixels [x, y, width, height].
    pub bounds: [f32; 4],
    /// The container's *visible window*: `bounds` intersected with the
    /// ancestor clip chain, in logical pixels. This is the compositor's blit
    /// destination — ancestor clipping is enforced here, never baked into the
    /// RTT content (content at an overscanned position moves to a different
    /// window position when blit-scrolled, so window-space ancestor clips
    /// must not touch it).
    pub clip: [f32; 4],
    /// The container's interpolated scroll offset (x, y) in logical pixels at
    /// scene-generation time — the offset its content was positioned with this
    /// frame. The compositor records it on the content-layer entry so cache
    /// validity can compare against the offset a future frame wants to show.
    pub offset: (f32, f32),
    /// Overscan margins in logical pixels [left, top, right, bottom]: how far
    /// beyond `bounds` content was rendered on each side. Zero on axes the
    /// content can't scroll, and clamped to the content's actual extent from
    /// the current offset. The RTT texture covers `bounds` grown by these,
    /// and the content-layer entry records them as its coverage.
    pub overscan: [f32; 4],
    /// The container view's effective z (ancestors' `z_index` accumulated
    /// with its own) at scene-generation time. The compositor blits the
    /// container's texture in the z-band this value falls in, so main-tree
    /// content lifted above the container paints over the blit and content
    /// at or below its z stays beneath it.
    pub z: f32,
    /// Optional unfeathered rounded-rectangle mask `(bounds, corner_radii)` in
    /// logical pixels inherited from the container or a rounded ancestor
    /// wrapper. Applied at blit time via SDF corner masking rather than baked
    /// into the overscanned RTT (where a fixed window-space mask would erase
    /// overscan and scroll with the content).
    pub clip_rounded_rect: Option<([f32; 4], [f32; 4])>,
    /// Nested filters encountered while walking this container's children, so
    /// the compositor can preserve `Dropped::NestedFilter` on cached blit hits.
    pub(crate) nested_filters: usize,
    /// Monotone frame submission order of the tree that produced this container
    /// (`0` for single-tree frames), used to break equal-`z` ties across
    /// layered trees and quads on the clipped path.
    pub(crate) call_order: u32,
}

/// A group of quads sharing a clip region.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct ClippedQuadGroup {
    /// Optional clip rect in logical pixels [x, y, width, height].
    /// `None` means no clipping (full viewport).
    pub clip_rect: Option<[f32; 4]>,
    /// Stack of clip shapes for stencil-based clipping.
    /// Empty means no shape clipping (rect-only or no clipping).
    /// Multiple entries represent nested clips (inner clips are later in the vec).
    pub clip_shapes: Vec<ClipRegion>,
    /// Optional alpha mask for feathered/gradient clipping.
    /// When present, quads in this group are rendered to an offscreen texture,
    /// the mask shape is rendered to an R8 texture, and the two are composited.
    pub alpha_mask: Option<AlphaMaskRegion>,
    /// CSS `filter` isolation for this group. When present, the group's quads are
    /// the rendered content of one filtered subtree: the compositor renders them
    /// to an offscreen layer, runs the chain (blur / colour) over it, and
    /// composites the result back. A filter makes the group non-mergeable with
    /// any other (each filtered subtree is its own isolated layer).
    pub filter: Option<FilterRegion>,
    /// Quads that should be rendered with this clip rect.
    pub quads: Vec<Quad>,
    /// Overlay index for phased rendering. `None` = main tree content,
    /// `Some(i)` = overlay layer `i`. Overlays are rendered in separate phases
    /// so that overlay backgrounds occlude main-tree text.
    pub overlay_index: Option<usize>,
    /// Screen-transition layer for phased rendering. `None` = not part of a
    /// screen transition; `Some(0)` = the beneath screen, `Some(1)` = the
    /// on-top screen. Like [`overlay_index`](Self::overlay_index), this places
    /// the group in a dedicated compositor phase — screen-transition phases
    /// render after the main phase and before overlays — so each screen's quads
    /// occlude the text of the screen beneath it (the clipped path has no depth
    /// buffer, so cross-tree occlusion is achieved by phase order, not z).
    pub screen_layer: Option<u8>,
    /// Marks a shared-element morph group for phased rendering. Like
    /// [`screen_layer`](Self::screen_layer), this routes the group into a
    /// dedicated compositor phase — the shared-element phase renders after
    /// the screen-transition phases and before the overlays, so a flying
    /// hero occludes both screens' content (text included) and stays beneath
    /// any overlay opened mid-morph.
    pub shared_element: bool,
    /// Isolation: render this group's primitives into their own offscreen
    /// layer, flattened, and add the result into a shared sum before it
    /// composites into the scene. See [`IsolatedLayer`].
    pub isolated_layer: Option<IsolatedLayer>,
    /// Key of the scroll container this group belongs to, if any.
    /// When set, the compositor can route this group through content layer
    /// caching (render to offscreen texture, blit with scroll offset).
    pub scroll_container_key: Option<std::sync::Arc<str>>,
    /// Optional pre-lowered GPU instances aligned 1:1 with [`quads`](Self::quads)
    /// for pure quads replayed from `SceneCache` (empty when not populated or
    /// invalidated by post-walk quad mutation).
    #[doc(hidden)]
    pub prelowered: Vec<Option<crate::backend::buffers::QuadInstance>>,
    /// Monotone frame submission order (`0` for single-tree frames), used to
    /// break equal-`z` ties across layered trees and quads on the clipped path.
    pub(crate) call_order: u32,
}

impl ClippedQuadGroup {
    /// A clipped frame's flat quads — those added beside its tree rather than
    /// generated from it — as one unclipped group tagged with its frame
    /// submission `call_order`, z-sorted (stable, so equal z keeps call order).
    /// No quads, no group.
    pub(crate) fn unclipped_with_order(mut quads: Vec<Quad>, call_order: u32) -> Option<Self> {
        if quads.is_empty() {
            return None;
        }
        quads.sort_by(|a, b| a.position[2].total_cmp(&b.position[2]));
        Some(Self {
            quads,
            call_order,
            ..Default::default()
        })
    }
}

/// A group that renders into its own offscreen layer, flattened, before
/// joining the scene — the compositor's isolation primitive.
///
/// Groups sharing a [`sum`](Self::sum) blend by **weighted addition**: each
/// one renders source-over into its own layer, that layer is scaled by
/// [`weight`](Self::weight) and added into a shared accumulation buffer, and
/// the group's last layer composites the accumulated sum into the scene
/// source-over through the rounded [`bounds`](Self::bounds).
///
/// This is the web's `mix-blend-mode: plus-lighter` inside an
/// `isolation: isolate` group, and the isolation is what makes the addition
/// correct: two layers whose weights sum to `1` reproduce identical content
/// *exactly*, and nothing beneath the group is double-counted, because the
/// sum accumulates over transparent black rather than over the scene. The
/// accumulation is half floats, not the render format: an 8-bit sum would
/// round after each layer it adds, returning identical content a level off
/// and a result that depends on the order the layers add in.
/// Flattening per layer is equally load-bearing — the weight applies to each
/// layer's finished image, not to its individual primitives, so content
/// inside one layer never blends with itself.
///
/// Its consumer is the shared-element morph phase, where the two endpoint
/// fragments of a cross-fade are one sum and the interpolated container
/// paints beneath them.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct IsolatedLayer {
    /// Identity of the accumulation this layer adds into. Layers sharing it
    /// are summed; the compositor keeps one accumulation buffer open at a
    /// time, so a sum's layers must be consecutive in paint order and share
    /// their [`bounds`](Self::bounds).
    pub sum: u64,
    /// Routing identity for this layer's own text, mirroring
    /// [`FilterRegion::identity`]'s role: glyphs tagged with it render into
    /// this layer's offscreen target instead of the normal text phases.
    pub id: u64,
    /// The layer's extent in logical pixels `[x, y, width, height]` — what
    /// the offscreen target covers, and where the sum composites to. Every
    /// layer of a sum has the same bounds.
    pub bounds: [f32; 4],
    /// Corner radii of the rounded clip applied when the sum composites into
    /// the scene. Content is *not* clipped inside the layer: isolation first,
    /// clip second, exactly as the filter arm composites.
    pub corner_radii: [f32; 4],
    /// Scalar weight on this layer's flattened image.
    pub weight: f32,
    /// True on the last layer of its [`sum`](Self::sum): after adding this
    /// one, composite the accumulation into the scene and release it.
    pub last: bool,
}

/// A rectangle defined by position and size.
///
/// Used for hit testing and bounds queries in the layout system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// X position (left edge)
    pub x: f32,
    /// Y position (top edge)
    pub y: f32,
    /// Width
    pub width: f32,
    /// Height
    pub height: f32,
}

impl Rect {
    /// Creates a new rectangle.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Returns true if the point (px, py) is inside this rectangle.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    /// Returns the right edge (x + width).
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// Returns the bottom edge (y + height).
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// Returns the intersection of two rectangles, or `None` if they don't overlap.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let a = Rect::new(0.0, 0.0, 100.0, 100.0);
    /// let b = Rect::new(50.0, 50.0, 100.0, 100.0);
    /// let intersection = a.intersection(&b).unwrap();
    /// assert_eq!(intersection, Rect::new(50.0, 50.0, 50.0, 50.0));
    /// ```
    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let x1 = self.x.max(other.x);
        let y1 = self.y.max(other.y);
        let x2 = self.right().min(other.right());
        let y2 = self.bottom().min(other.bottom());

        if x2 > x1 && y2 > y1 {
            Some(Self {
                x: x1,
                y: y1,
                width: x2 - x1,
                height: y2 - y1,
            })
        } else {
            None
        }
    }

    /// Returns the area of this rectangle.
    #[inline]
    pub fn area(&self) -> f32 {
        self.width * self.height
    }

    /// Converts logical coordinates to physical coordinates.
    ///
    /// Returns `(x, y, width, height)` as integers suitable for platform
    /// APIs like `window.set_ime_cursor_area()` that require physical pixels.
    ///
    /// # Arguments
    ///
    /// * `scale` - The HiDPI scale factor (e.g., 2.0 for Retina displays)
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::layout::Rect;
    ///
    /// let rect = Rect::new(100.0, 50.0, 200.0, 30.0);
    ///
    /// // At 1x scale (96 DPI)
    /// let (x, y, w, h) = rect.to_physical(1.0);
    /// assert_eq!((x, y, w, h), (100, 50, 200, 30));
    ///
    /// // At 2x scale (Retina/HiDPI)
    /// let (x, y, w, h) = rect.to_physical(2.0);
    /// assert_eq!((x, y, w, h), (200, 100, 400, 60));
    /// ```
    pub fn to_physical(&self, scale: f64) -> (i32, i32, i32, i32) {
        (
            (self.x as f64 * scale).round() as i32,
            (self.y as f64 * scale).round() as i32,
            (self.width as f64 * scale).round() as i32,
            (self.height as f64 * scale).round() as i32,
        )
    }
}

impl Default for Rect {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0, 0.0)
    }
}

/// Transform applied during render data generation.
///
/// Used to offset, scale, and fade ViewTree render output without modifying
/// the underlying layout. This is useful for:
/// - Modal overlays that animate in with scale/fade
/// - Tooltip positioning
/// - Sub-tree rendering at specific offsets
///
/// The transform is applied in this order:
/// 1. Scale around pivot point (default: center of tree bounds)
/// 2. Apply offset
/// 3. Apply opacity multiplier
///
/// # Example
///
/// ```ignore
/// // Modal open animation
/// modal_tree.set_transform(RenderTransform {
///     offset: (screen_center_x, screen_center_y),
///     scale: 0.95 + 0.05 * progress,  // 0.95 → 1.0
///     opacity: progress,               // 0.0 → 1.0
///     pivot: None,                     // Center (default)
/// });
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct RenderTransform {
    /// Position offset applied after scaling (in logical pixels).
    pub offset: (f32, f32),
    /// Uniform scale factor (1.0 = no scale).
    pub scale: f32,
    /// Opacity multiplier (1.0 = fully opaque, 0.0 = invisible).
    pub opacity: f32,
    /// Scale pivot point in logical pixels. `None` = center of tree bounds.
    pub pivot: Option<(f32, f32)>,
    /// When true, forces render-to-texture for the entire animation duration.
    ///
    /// This is set automatically when an animation starts with scale != 1.0 or
    /// opacity < 1.0, and prevents mid-animation switching between RTT and
    /// direct rendering (which causes visual glitches).
    ///
    /// Matches standard compositor/browser behavior: commit to a rendering strategy at
    /// animation start, don't re-evaluate every frame.
    pub force_rtt: bool,
}

impl Default for RenderTransform {
    fn default() -> Self {
        Self {
            offset: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
            pivot: None,
            force_rtt: false,
        }
    }
}

impl RenderTransform {
    /// Creates a new transform with default values (no transformation).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a transform with only an offset.
    pub fn with_offset(x: f32, y: f32) -> Self {
        Self {
            offset: (x, y),
            ..Default::default()
        }
    }

    /// Creates a transform with offset, scale, and opacity.
    pub fn with_all(offset: (f32, f32), scale: f32, opacity: f32) -> Self {
        Self {
            offset,
            scale,
            opacity,
            pivot: None,
            force_rtt: false,
        }
    }

    /// Sets the offset.
    pub fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = (x, y);
        self
    }

    /// Sets the scale factor.
    pub fn scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }

    /// Sets the opacity multiplier.
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Sets the pivot point for scaling.
    pub fn pivot(mut self, x: f32, y: f32) -> Self {
        self.pivot = Some((x, y));
        self
    }

    /// Forces render-to-texture compositing for this transform.
    pub fn force_rtt(mut self, force_rtt: bool) -> Self {
        self.force_rtt = force_rtt;
        self
    }

    /// Returns true if this transform has no effect (identity transform).
    pub fn is_identity(&self) -> bool {
        self.offset == (0.0, 0.0)
            && (self.scale - 1.0).abs() < f32::EPSILON
            && (self.opacity - 1.0).abs() < f32::EPSILON
    }

    /// Returns true if this transform only translates: unit scale, full
    /// opacity, and no RTT lock from an in-flight scale/opacity animation.
    ///
    /// A pure translation is *positioning* — an overlay centered by a
    /// resolver, a statically offset tree — as opposed to animation, which
    /// always passes through non-unit scale or partial opacity (or holds
    /// `force_rtt` for its duration). Rendering uses this distinction to
    /// snap resting offsets to the device-pixel grid while leaving animated
    /// transforms sub-pixel.
    pub fn is_pure_translation(&self) -> bool {
        (self.scale - 1.0).abs() < 1e-4 && self.opacity >= 0.999 && !self.force_rtt
    }

    /// Applies the scale transformation to a point, using the given bounds
    /// to determine the default pivot (center).
    pub fn apply_scale(&self, x: f32, y: f32, bounds: &Rect) -> (f32, f32) {
        if (self.scale - 1.0).abs() < f32::EPSILON && self.offset == (0.0, 0.0) {
            return (x, y);
        }

        let pivot = self.pivot.unwrap_or((
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        ));

        // Scale around pivot, then apply offset
        let scaled_x = pivot.0 + (x - pivot.0) * self.scale + self.offset.0;
        let scaled_y = pivot.1 + (y - pivot.1) * self.scale + self.offset.1;
        (scaled_x, scaled_y)
    }

    /// Applies the inverse transformation to a point (for hit testing).
    ///
    /// Returns `None` if scale is zero (element not hittable).
    pub fn inverse_transform(&self, x: f32, y: f32, bounds: &Rect) -> Option<(f32, f32)> {
        if self.scale.abs() < f32::EPSILON {
            return None; // Zero scale = not hittable
        }

        if self.is_identity() {
            return Some((x, y));
        }

        let pivot = self.pivot.unwrap_or((
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        ));

        // Reverse: remove offset, then inverse-scale around pivot
        let x_no_offset = x - self.offset.0;
        let y_no_offset = y - self.offset.1;
        let inv_scale = 1.0 / self.scale;

        let test_x = pivot.0 + (x_no_offset - pivot.0) * inv_scale;
        let test_y = pivot.1 + (y_no_offset - pivot.1) * inv_scale;
        Some((test_x, test_y))
    }

    /// Applies the transform to a bounding Rect, returning the transformed bounds.
    ///
    /// This is used by RTT compositing to compute the destination rectangle
    /// where the offscreen texture will be drawn.
    pub fn apply_to_bounds(&self, bounds: Rect) -> Rect {
        // Get the top-left corner after transformation
        let (x, y) = self.apply_scale(bounds.x, bounds.y, &bounds);
        let width = bounds.width * self.scale;
        let height = bounds.height * self.scale;
        Rect::new(x, y, width, height)
    }
}

/// Per-node render transform applied without rebuilding the view tree.
///
/// Unlike [`RenderTransform`] (which transforms the *entire* tree uniformly),
/// `NodeTransform` targets a single keyed node and cascades to its descendants:
/// the offset shifts the node, the scale compounds into the subtree's
/// `accumulated_scale`, and the opacity multiplies into the subtree's inherited
/// `accumulated_opacity`. Layout (Taffy) is unaffected — this is purely a render
/// transform, so updating it requires no rebuild.
///
/// It participates in rendering, hit testing (offset + scale only — opacity does
/// not gate hits, matching CSS `opacity:0` ≠ `pointer-events:none`), and is the
/// substrate the per-view presence/layout animation primitive writes each frame.
///
/// There is no interpolation: whatever is set is what renders. Callers that want
/// smoothing (the presence controller, a drag gesture) spring the value
/// themselves before writing it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NodeTransform {
    /// Offset in the parent's coordinate space (logical pixels, scaled by the
    /// incoming `accumulated_scale` at render time).
    pub offset: (f32, f32),
    /// Scale factor for this node and all descendants (default `1.0`).
    /// Composes multiplicatively with the node's `subtree_scale`.
    pub scale: f32,
    /// Opacity multiplier in `[0, 1]` (default `1.0`). Accumulates down the
    /// subtree via the existing `opacity_mult` cascade — per-quad premultiply.
    /// Group-opacity (flatten-then-fade) compositing is layered on top by the
    /// presence fade path; this field is its accumulation channel.
    pub opacity: f32,
}

impl Default for NodeTransform {
    fn default() -> Self {
        Self {
            offset: (0.0, 0.0),
            scale: 1.0,
            opacity: 1.0,
        }
    }
}

impl NodeTransform {
    /// Returns true if this transform has no visible effect (identity).
    pub fn is_identity(&self) -> bool {
        self.offset == (0.0, 0.0)
            && (self.scale - 1.0).abs() < f32::EPSILON
            && (self.opacity - 1.0).abs() < f32::EPSILON
    }
}

/// Positioned text data for rendering.
///
/// Contains all information needed to render text at its computed position
/// within the layout. Generated by [`ViewTree::generate_positioned_text`](super::ViewTree::generate_positioned_text).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PositionedText {
    /// The ViewId this text belongs to
    pub view_id: ViewId,
    /// The text string to render
    pub text: String,
    /// Per-range style overrides over UTF-8 byte ranges of [`text`](Self::text).
    ///
    /// Empty for uniform plain text.
    pub spans: Vec<crate::api::StyledSpan>,
    /// X position in logical pixels
    pub x: f32,
    /// Y position in logical pixels
    pub y: f32,
    /// Z-index for depth ordering (cumulative from view hierarchy).
    ///
    /// Text respects the same z-ordering as quads, enabling proper layering
    /// for modals, tooltips, and other overlay UI that contains text.
    pub z_index: f32,
    /// Available width for rendering (may be less than text width if clipped)
    pub width: f32,
    /// Available height for rendering
    pub height: f32,
    /// Font size in logical pixels
    pub font_size: f32,
    /// Line height in logical pixels
    pub line_height: f32,
    /// Text color as [r, g, b, a]
    pub color: [f32; 4],
    /// The solid colour behind the text, linear RGB, where it is known: on a
    /// tree's walk, what its ancestors' fills leave there. `None` where the
    /// text sits on no one colour (a gradient, an image, glass, or nothing
    /// the tree painted), and a paper is then assumed from the ink. Read
    /// only where the target blends in linear light, to give the text the
    /// weight a blend of encoded values gives it.
    pub paper: Option<[f32; 3]>,
    /// Overflow mode for this text
    pub overflow: TextOverflow,
    /// Clip bounds [x, y, width, height] for rendering, if applicable
    pub clip_bounds: Option<[f32; 4]>,
    /// Stack of stencil clip shapes (`Style::clip_shape`) inherited from
    /// ancestors (or this view itself), intersected via the stencil buffer.
    pub clip_shapes: Vec<ClipRegion>,
    /// Optional drop shadow effect
    pub shadow: Option<TextShadow>,
    /// Optional outline/stroke effect
    pub outline: Option<TextOutline>,
    /// Optional vibrant text configuration for backdrop-adaptive rendering.
    pub vibrant: Option<VibrantTextConfig>,
    /// Font family name for this text (None = system default).
    pub font_family: Option<String>,
    /// Letter spacing (tracking) in logical pixels.
    pub letter_spacing: f32,
    /// Font weight as numeric value (100-900). None = default (400/Normal).
    pub font_weight: Option<u16>,
    /// Font style (Normal, Italic, Oblique). None = default (Normal).
    pub font_style: Option<crate::api::FontStyle>,
    /// OpenType font features. None = font defaults.
    pub font_features: Option<crate::api::FontFeatures>,
    /// Variable font axis overrides (`wght`, `opsz`, `wdth`, etc.).
    pub font_variations: Option<crate::api::FontVariations>,
    /// Render layer for compositing order.
    pub render_layer: crate::backend::buffers::RenderLayer,
    /// Subtree scale factor for GPU-level text scaling.
    ///
    /// When `> 1.0` or `< 1.0`, glyphs are shaped at the base `font_size` but
    /// their quad positions and sizes are scaled by this factor relative to
    /// the text origin. This keeps the glyph atlas stable during zoom
    /// (no re-shaping), with slightly soft text at non-1x zoom levels.
    ///
    /// Default is `1.0` (no scaling).
    pub text_scale: f32,
    /// Planar 2D clockwise rotation in radians about `[x, y]`, accumulated from
    /// this view and any rotated ancestors. Default is `0.0`.
    pub rotation: f32,
    /// Key of the scroll container this text belongs to, if any.
    /// When set, the compositor can route this text through content layer
    /// caching (render to offscreen texture, blit with scroll offset).
    pub scroll_container_key: Option<std::sync::Arc<str>>,
    /// Identity of the `filter` layer this text belongs to, if any
    /// ([`FilterRegion::identity`]). When set, this glyph is part of a filtered
    /// subtree: the compositor renders it into that layer's offscreen RTT (in
    /// RTT-local coords, before the chain) so it blurs *with* the layer's quads,
    /// instead of drawing it unfiltered on top. The handle mirrors
    /// [`scroll_container_key`](Self::scroll_container_key)'s RTT-routing role.
    pub filter_layer: Option<u64>,
    /// Identity of the [`IsolatedLayer`] this text belongs to, if any
    /// ([`IsolatedLayer::id`]). Set on a shared-element morph fragment's
    /// glyphs: the compositor renders them into that layer's offscreen target
    /// (in layer-local coords) so they flatten *with* the layer's quads and
    /// take the layer's weight in the sum, instead of drawing source-over on
    /// top of the composited result. The sibling of
    /// [`filter_layer`](Self::filter_layer).
    pub isolated_layer: Option<u64>,
    /// Which screen of an in-flight transition this text belongs to (back = 0,
    /// front = 1), matching [`ClippedQuadGroup::screen_layer`]. The compositor
    /// renders it into that screen's own target rather than into the scene.
    ///
    /// Routing identity, carried rather than inferred: a screen's text is in
    /// the screen's own coordinates, so its `z_index` says where it sits
    /// *within* that screen and cannot also say which screen it is.
    pub screen_layer: Option<u8>,
    /// The view's own key, if set. Used as the cache key for text hit-testing
    /// so widgets can look up click-to-position results by their view key.
    pub view_key: Option<std::sync::Arc<str>>,
    /// Text editing decorations (caret, selection).
    /// Propagated from [`TextContent::edit_info`](crate::api::text_content::TextContent::edit_info) unchanged — geometry is
    /// computed by the compositor using the shaped text buffer.
    pub edit_info: Option<crate::api::text_content::TextEditInfo>,
    /// Resolution-independent SDF rendering. Propagated from
    /// [`TextContent::scalable`](crate::api::text_content::TextContent::scalable);
    /// the compositor routes flagged text through the MTSDF pipeline
    /// (raster fallback when the `text-sdf` feature or its resources are
    /// unavailable, and when the text is vibrant — vibrancy wins).
    pub scalable: bool,
    /// Resolved inline direction of the view that owns this text.
    pub direction: crate::api::ResolvedDirection,
    /// Resolved logical horizontal text alignment (`Start`, `Center`, `End`).
    pub align: crate::api::TextAlign,
    /// Optional explicit paragraph base direction passed to text shaping
    /// (`None` allows per-paragraph auto-detection under multi-line `Direction::Auto`).
    pub(crate) paragraph_direction: Option<crate::api::ResolvedDirection>,
    /// When `true`, horizontal alignment is applied per line inside the shaped
    /// buffer (`Wrap`, or overflowing `Ellipsis`/`MiddleEllipsis`) and `x` is
    /// the content box's left edge. When `false`, `x` already positions the
    /// single-line run and the buffer anchors glyphs at `x = 0`.
    pub(crate) align_in_buffer: bool,
    /// Optional 3D planar transform + perspective camera for text rendered on
    /// a 3D-rotated or `preserve-3d` surface (logical px; `None` = 2D flat).
    pub(crate) plane_3d: Option<crate::math::transform3d::PlaneTransform3D>,
}

impl Default for PositionedText {
    fn default() -> Self {
        Self {
            view_id: ViewId(0),
            text: String::new(),
            spans: Vec::new(),
            x: 0.0,
            y: 0.0,
            z_index: 0.0,
            width: 0.0,
            height: 0.0,
            font_size: 16.0,
            line_height: 19.2,
            color: [1.0, 1.0, 1.0, 1.0],
            paper: None,
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            clip_shapes: Vec::new(),
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            render_layer: crate::backend::buffers::RenderLayer::default(),
            text_scale: 1.0,
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            plane_3d: None,
        }
    }
}

impl PositionedText {
    /// Returns a new PositionedText with an offset applied to its position.
    ///
    /// This is useful when rendering a sub-tree at a specific location,
    /// where the sub-tree's positions are relative to its own origin.
    ///
    /// # Arguments
    /// * `offset_x` - X offset to add to the position
    /// * `offset_y` - Y offset to add to the position
    ///
    /// # Example
    /// ```ignore
    /// let sub_tree_text = sub_tree.generate_positioned_text();
    /// let offset_text: Vec<_> = sub_tree_text
    ///     .iter()
    ///     .map(|t| t.with_offset(100.0, 200.0))
    ///     .collect();
    /// compositor.queue_positioned_text(&offset_text);
    /// ```
    pub fn with_offset(&self, offset_x: f32, offset_y: f32) -> Self {
        self.clone().offset(offset_x, offset_y)
    }

    /// Consuming variant of [`with_offset`](Self::with_offset): moves `self`
    /// and shifts its position (and clip bounds) in place, avoiding a clone.
    /// Prefer this when the caller already owns the text and won't reuse it.
    pub fn offset(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.x += offset_x;
        self.y += offset_y;
        // Also offset clip bounds if present
        if let Some(ref mut clip) = self.clip_bounds {
            clip[0] += offset_x;
            clip[1] += offset_y;
        }
        for shape in &mut self.clip_shapes {
            shape.bounds[0] += offset_x;
            shape.bounds[1] += offset_y;
        }
        if let Some(ref mut plane) = self.plane_3d {
            *plane = plane.shifted_text_origin(offset_x, offset_y);
        }
        self
    }
}

/// Direction for spatial focus navigation within focus groups.
///
/// Used with spatial focus navigation in `ViewTree`
/// to move focus based on visual position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusDirection {
    /// Navigate to the element to the left
    Left,
    /// Navigate to the element to the right
    Right,
    /// Navigate to the element above
    Up,
    /// Navigate to the element below
    Down,
}

/// Opaque identifier for a node in a [`ViewTree`](super::ViewTree)'s internal
/// layout tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LayoutNodeId(u64);

impl LayoutNodeId {
    pub(crate) fn from_taffy(node: NodeId) -> Self {
        Self(u64::from(node))
    }
}

/// Errors that can occur during layout operations.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LayoutError {
    /// Failed to create a layout node.
    #[error("Failed to create layout node: {0}")]
    NodeCreation(String),

    /// The specified node was not found in the layout tree.
    #[error("Node not found in layout tree: {0:?}")]
    NodeNotFound(LayoutNodeId),

    /// Layout computation failed.
    #[error("Layout computation failed: {0}")]
    ComputationFailed(String),

    /// Text measurer not available.
    ///
    /// This occurs when calling layout methods that require text measurement
    /// but the compositor was not initialized with text support.
    #[error("Text measurer not available - ensure compositor has text support enabled")]
    TextMeasurerNotAvailable,

    /// The specified key was not found in the view tree.
    #[error("Key not found in view tree: {0}")]
    KeyNotFound(String),
}

impl LayoutError {
    pub(crate) fn from_taffy(err: taffy::TaffyError) -> Self {
        Self::NodeCreation(err.to_string())
    }
}

/// Accumulated position state threaded through recursive tree traversal.
///
/// Every layout traversal function accumulates parent position and scale as it
/// descends the view tree. This struct replaces the `parent_x, parent_y, parent_z,
/// accumulated_scale` parameter quartet that appeared in every recursive function.
///
/// `Copy` by design — recursive calls create modified copies cheaply:
/// ```ignore
/// let child_pos = TraversalPosition {
///     parent_x: child_x,
///     parent_y: child_y,
///     parent_z: effective_z,
///     accumulated_scale: child_scale,
/// };
/// ```
#[derive(Clone, Copy, Debug)]
pub struct TraversalPosition {
    /// Accumulated X position from root to current node (logical pixels, scaled).
    pub parent_x: f32,
    /// Accumulated Y position from root to current node (logical pixels, scaled).
    pub parent_y: f32,
    /// Accumulated Z-index (stacking context depth).
    pub parent_z: f32,
    /// Accumulated scale factor from `subtree_scale` cascade.
    pub accumulated_scale: f32,
    /// Accumulated planar 2D rotation in radians (clockwise in y-down screen
    /// space) cascaded from rotated ancestors.
    pub accumulated_rotation: f32,
    /// Perspective camera inherited from the nearest ancestor with
    /// [`Style::perspective`](crate::Style::perspective), resolved against
    /// that ancestor's painted rect.
    ///
    /// Maintained by the quad-generating walks and consumed at quad
    /// emission (the declaring view's own quads take the *inherited*
    /// camera — CSS applies a container's perspective to descendants, not
    /// itself). The text and foreign-texture walks don't project and leave
    /// this `None`.
    pub camera: Option<crate::api::PerspectiveCamera>,
    /// Accumulated 3D world-space transform matrix mapping this node's parent
    /// local painted-pixel frame to 3D world space. `None` in pure 2D subtrees.
    pub world_3d: Option<glam::Mat4>,
    /// True when the immediate parent has [`TransformStyle::Preserve3d`](crate::TransformStyle::Preserve3d),
    /// meaning children compose in 3D space rather than flattening onto the
    /// parent's `z = 0` plane.
    pub preserve_3d: bool,
    /// True when traversing inside an active 3D rendering context established
    /// by an ancestor `Preserve3d` container whose descendants will be depth-sorted.
    pub in_3d_context: bool,
}

impl TraversalPosition {
    /// Camera this view's children inherit: the view's own
    /// `Style::perspective` declaration resolved against its painted rect
    /// (nearest ancestor wins), or the inherited camera unchanged.
    ///
    /// `x`/`y`/`width`/`height` are the view's painted rect and `scale`
    /// the combined paint scale, so the camera distance stays proportional
    /// to the scaled geometry it projects.
    pub(super) fn child_camera(
        &self,
        style: &crate::api::Style,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        scale: f32,
    ) -> Option<crate::api::PerspectiveCamera> {
        match style.perspective_val() {
            Some(d) => Some(crate::api::PerspectiveCamera::for_rect(
                d * scale,
                style.perspective_origin_val(),
                x,
                y,
                width,
                height,
            )),
            None => self.camera,
        }
    }
}

/// Full traversal context for clipped and animated scene generation.
///
/// Extends [`TraversalPosition`] with inherited visual state that propagates
/// down the tree: clipping regions, alpha masks, text color, scroll tracking,
/// and animation interpolation. Used by the complex traversal functions
/// (`generate_clipped_scene_recursive`, `generate_clipped_text_recursive`)
/// that need the full inherited state.
///
/// Output collectors (`&mut Vec<Quad>`, `&mut Vec<PositionedText>`) are intentionally
/// kept as separate parameters — they are destinations, not traversal state.
pub struct TraversalContext<'a> {
    /// Core position and scale state.
    pub pos: TraversalPosition,
    /// Active clip rect from `Overflow::Hidden` / `Overflow::Scroll` ancestors `[x, y, width, height]`.
    /// For children of a walked cached scroll container, this is expanded to the container's overscan
    /// coverage window so off-viewport content renders into its RTT.
    pub clip: Option<[f32; 4]>,
    /// True visible viewport clip rect from all clipping ancestors `[x, y, width, height]`,
    /// never expanded by a cached scroll container's overscan margins. Nested cached scroll
    /// containers intersect their padding box with this rect to compute [`ScrollContainerInfo::clip`].
    pub viewport_clip: Option<[f32; 4]>,
    /// Stack of explicit clip shapes for stencil-based clipping.
    pub clip_shapes: &'a [ClipRegion],
    /// Alpha mask for antialiased rounded clipping.
    pub alpha_mask: Option<&'a AlphaMaskRegion>,
    /// Inherited CSS `filter` from the nearest filtered ancestor. Tags the whole
    /// subtree so it groups into one isolation layer (see [`FilterRegion`]).
    pub filter: Option<&'a FilterRegion>,
    /// Inherited text color cascading through ancestors.
    pub inherited_text_color: Option<Color>,
    /// Inherited font family cascading through ancestors.
    pub inherited_font_family: Option<&'a str>,
    /// Inherited typography metrics (`font_size`, `line_height`, `font_weight`,
    /// `letter_spacing`) cascading through ancestors to `TextTier::Body` leaves.
    pub inherited_typography: crate::api::TextMetricOverrides,
    /// Inherited OpenType font features cascading through ancestors.
    pub inherited_font_features: Option<&'a crate::api::FontFeatures>,
    /// The solid colour the ancestors' fills leave behind this view, linear
    /// RGB, where they leave one (see [`PositionedText::paper`]).
    pub paper: Option<[f32; 3]>,
    /// Key of the nearest `Overflow::Scroll` ancestor.
    pub scroll_key: Option<&'a std::sync::Arc<str>>,
    /// Whether to apply render transforms (scale, opacity, translation).
    pub apply_transform: bool,
    /// Scroll offset interpolation factor (0.0–1.0 for frame-to-frame smoothing).
    pub alpha: f32,
    /// Accumulated per-node opacity multiplier cascading from `NodeTransform`s.
    ///
    /// Starts at `1.0` at the root and is multiplied by each node's
    /// `NodeTransform::opacity` on entry, so a faded ancestor dims its whole
    /// subtree. Folds into the emit-site `opacity_mult` alongside the whole-tree
    /// [`RenderTransform`](super::types::RenderTransform) opacity.
    pub accumulated_opacity: f32,
    /// Where this node stands relative to a group-opacity capture — governs
    /// whether a fading node lifts its opacity into a fade region
    /// ([`FilterRegion::fade`]), premultiplies, or is the capture's own root.
    pub fade_capture: FadeCapture,
    /// Whether this subtree carries any animation or transform that moves its
    /// geometry off the settled layout grid — a `NodeTransform`, an active
    /// whole-tree render transform, a `translation`, a scroll offset, or a
    /// non-unit accumulated scale. Set once and inherited by all descendants.
    ///
    /// Device-pixel snapping (for crisp 1× borders/edges) applies only where
    /// this is `false`: there the emitted rect *is* the settled layout rect, so
    /// snapping it can't quantise in-flight motion into judder. Animated and
    /// scrolled subtrees stay sub-pixel-smooth.
    pub dynamic: bool,
    /// Whether the walk is for a frame drawn as one z-sorted list, which has
    /// no clips, masks, filters or layers: none are applied, and a fade
    /// folds into the opacity of what it fades.
    pub flat: bool,
    /// How the content of a scroll container that caches it draws.
    pub scroll_content: ScrollContent,
}

/// How a walk draws the content of a scroll container that caches it
/// (`cache_scroll_content`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScrollContent {
    /// Into the container's content layer, which the compositor blits into
    /// the viewport through the container's clip: the walk clips the content
    /// to the layer's coverage window and tags it with the container's key.
    Layered,
    /// In place, with everything else: the walk clips the content to the
    /// container's viewport, as any scroll container's. The walk of a tree
    /// no content layer serves: an overlay, a transition screen, a headless
    /// frame.
    Inline,
}

/// Traversal state for group-opacity capture (see [`FilterRegion::fade`]).
///
/// Exactly one subtree level flattens: the outermost fading node becomes the
/// layer, and everything beneath it — including further fading descendants —
/// renders into that layer's content, premultiplying as needed. Without the
/// [`Inside`](FadeCapture::Inside) suppression, a fading descendant would
/// become a *sibling* layer and escape its ancestor's group fade.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FadeCapture {
    /// Not inside a capture: a fading node here starts one.
    #[default]
    None,
    /// This node is the capture's root: apply its `NodeTransform` offset and
    /// scale but treat its own opacity as `1.0` — the group fade is applied
    /// when the flattened content is composited. Children become
    /// [`Inside`](FadeCapture::Inside).
    LiftRoot,
    /// Somewhere beneath a capture root: fading nodes premultiply into the
    /// flattened content instead of starting a nested capture.
    Inside,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_quads_join_a_clipped_frame_as_one_unclipped_z_sorted_group() {
        let flat = vec![
            Quad::new().z(2.0).at(1.0, 0.0),
            Quad::new().z(1.0),
            Quad::new().z(2.0).at(2.0, 0.0),
        ];

        let joined = ClippedQuadGroup::unclipped_with_order(flat, 0).expect("quads make a group");

        assert_eq!(joined.clip_rect, None);
        assert_eq!(joined.overlay_index, None);
        let order: Vec<[f32; 3]> = joined.quads.iter().map(|q| q.position).collect();
        assert_eq!(
            order,
            vec![[0.0, 0.0, 1.0], [1.0, 0.0, 2.0], [2.0, 0.0, 2.0]],
            "z ascending, equal z in call order"
        );
    }

    #[test]
    fn no_flat_quads_make_no_group() {
        assert!(ClippedQuadGroup::unclipped_with_order(Vec::new(), 0).is_none());
    }

    #[test]
    fn content_extents_include_shadow_reach() {
        use crate::api::{Color, Quad, Style};
        // reach = |offset| + 1.5·blur + spread = 4 + 15 + 0 = 19
        let quad = Quad::new().at(100.0, 100.0).size(50.0, 50.0).with_style(
            Style::new()
                .background(Color::linear(1.0, 1.0, 1.0, 1.0))
                .shadow(10.0, Color::linear(0.0, 0.0, 0.0, 0.5), [0.0, 4.0]),
        );
        assert_eq!(content_extents([&quad], []), Some([81.0, 81.0, 88.0, 88.0]));
    }

    #[test]
    fn rect_new_and_fields() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(rect.x, 10.0);
        assert_eq!(rect.y, 20.0);
        assert_eq!(rect.width, 100.0);
        assert_eq!(rect.height, 50.0);
    }

    #[test]
    fn rect_default() {
        let rect = Rect::default();
        assert_eq!(rect.x, 0.0);
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.width, 0.0);
        assert_eq!(rect.height, 0.0);
    }

    #[test]
    fn rect_contains_point_inside() {
        let rect = Rect::new(10.0, 10.0, 100.0, 100.0);
        assert!(rect.contains(50.0, 50.0));
        assert!(rect.contains(10.0, 10.0)); // top-left corner (inclusive)
    }

    #[test]
    fn rect_contains_point_outside() {
        let rect = Rect::new(10.0, 10.0, 100.0, 100.0);
        assert!(!rect.contains(5.0, 50.0)); // left of rect
        assert!(!rect.contains(50.0, 5.0)); // above rect
        assert!(!rect.contains(110.0, 50.0)); // right edge (exclusive)
        assert!(!rect.contains(50.0, 110.0)); // bottom edge (exclusive)
    }

    #[test]
    fn rect_right_and_bottom() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(rect.right(), 110.0);
        assert_eq!(rect.bottom(), 70.0);
    }

    #[test]
    fn clipped_quad_group_default() {
        let group = ClippedQuadGroup::default();
        assert!(group.clip_rect.is_none());
        assert!(group.clip_shapes.is_empty());
        assert!(group.quads.is_empty());
    }

    #[test]
    fn clip_region_stores_shape_and_bounds() {
        use crate::api::Shape;
        let region = ClipRegion::new(Shape::Ellipse, [10.0, 20.0, 100.0, 100.0], [0.0; 4], 1);
        assert_eq!(region.shape, Shape::Ellipse);
        assert_eq!(region.bounds, [10.0, 20.0, 100.0, 100.0]);
        assert_eq!(region.depth, 1);
    }

    #[test]
    fn clip_region_nested_depth() {
        use crate::api::Shape;
        let outer = ClipRegion::new(Shape::Ellipse, [0.0, 0.0, 200.0, 200.0], [0.0; 4], 1);
        let inner = ClipRegion::new(Shape::RoundedRect, [50.0, 50.0, 100.0, 100.0], [8.0; 4], 2);
        assert!(inner.depth > outer.depth);
        assert_eq!(inner.corner_radii, [8.0; 4]);
    }

    #[test]
    fn rect_area() {
        let rect = Rect::new(0.0, 0.0, 100.0, 50.0);
        assert_eq!(rect.area(), 5000.0);

        let zero_rect = Rect::default();
        assert_eq!(zero_rect.area(), 0.0);
    }

    #[test]
    fn rect_intersection_overlapping() {
        let a = Rect::new(0.0, 0.0, 100.0, 100.0);
        let b = Rect::new(50.0, 50.0, 100.0, 100.0);
        let intersection = a.intersection(&b).unwrap();
        assert_eq!(intersection.x, 50.0);
        assert_eq!(intersection.y, 50.0);
        assert_eq!(intersection.width, 50.0);
        assert_eq!(intersection.height, 50.0);
    }

    #[test]
    fn rect_intersection_contained() {
        let outer = Rect::new(0.0, 0.0, 100.0, 100.0);
        let inner = Rect::new(25.0, 25.0, 50.0, 50.0);
        let intersection = outer.intersection(&inner).unwrap();
        assert_eq!(intersection, inner);
    }

    #[test]
    fn rect_intersection_no_overlap() {
        let a = Rect::new(0.0, 0.0, 100.0, 100.0);
        let b = Rect::new(200.0, 200.0, 100.0, 100.0);
        assert!(a.intersection(&b).is_none());
    }

    #[test]
    fn rect_intersection_touching_edges() {
        // Rects that touch but don't overlap have no intersection
        let a = Rect::new(0.0, 0.0, 100.0, 100.0);
        let b = Rect::new(100.0, 0.0, 100.0, 100.0);
        assert!(a.intersection(&b).is_none());
    }

    #[test]
    fn rect_intersection_same_rect() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        let intersection = rect.intersection(&rect).unwrap();
        assert_eq!(intersection, rect);
    }

    #[test]
    fn rect_to_physical_scale_1() {
        let rect = Rect::new(100.0, 50.0, 200.0, 30.0);
        let (x, y, w, h) = rect.to_physical(1.0);
        assert_eq!((x, y, w, h), (100, 50, 200, 30));
    }

    #[test]
    fn rect_to_physical_scale_2() {
        let rect = Rect::new(100.0, 50.0, 200.0, 30.0);
        let (x, y, w, h) = rect.to_physical(2.0);
        assert_eq!((x, y, w, h), (200, 100, 400, 60));
    }

    #[test]
    fn rect_to_physical_scale_1_5() {
        let rect = Rect::new(10.0, 10.0, 100.0, 100.0);
        let (x, y, w, h) = rect.to_physical(1.5);
        assert_eq!((x, y, w, h), (15, 15, 150, 150));
    }

    #[test]
    fn rect_to_physical_fractional_coordinates() {
        // Fractional coordinates should round to nearest integer
        let rect = Rect::new(10.4, 10.6, 50.5, 50.4);
        let (x, y, w, h) = rect.to_physical(1.0);
        // 10.4 -> 10, 10.6 -> 11, 50.5 -> 51 (banker's rounding), 50.4 -> 50
        assert_eq!((x, y, w, h), (10, 11, 51, 50));
    }

    #[test]
    fn rect_to_physical_zero_size() {
        let rect = Rect::new(100.0, 100.0, 0.0, 0.0);
        let (x, y, w, h) = rect.to_physical(2.0);
        assert_eq!((x, y, w, h), (200, 200, 0, 0));
    }

    #[test]
    fn rect_to_physical_at_origin() {
        let rect = Rect::new(0.0, 0.0, 50.0, 25.0);
        let (x, y, w, h) = rect.to_physical(2.0);
        assert_eq!((x, y, w, h), (0, 0, 100, 50));
    }

    #[test]
    fn layout_error_text_measurer_not_available_display() {
        let error = LayoutError::TextMeasurerNotAvailable;
        let message = error.to_string();
        assert!(message.contains("Text measurer not available"));
        assert!(message.contains("text support"));
    }

    #[test]
    fn layout_error_text_measurer_not_available_debug() {
        let error = LayoutError::TextMeasurerNotAvailable;
        let debug = format!("{:?}", error);
        assert!(debug.contains("TextMeasurerNotAvailable"));
    }

    // ==========================================================================
    // RenderTransform Tests
    // ==========================================================================

    #[test]
    fn render_transform_default_is_identity() {
        let t = RenderTransform::default();
        assert_eq!(t.offset, (0.0, 0.0));
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.opacity, 1.0);
        assert!(t.pivot.is_none());
        assert!(t.is_identity());
    }

    #[test]
    fn render_transform_with_offset() {
        let t = RenderTransform::with_offset(100.0, 200.0);
        assert_eq!(t.offset, (100.0, 200.0));
        assert_eq!(t.scale, 1.0);
        assert_eq!(t.opacity, 1.0);
        assert!(!t.is_identity());
    }

    #[test]
    fn render_transform_with_all() {
        let t = RenderTransform::with_all((50.0, 50.0), 0.5, 0.8);
        assert_eq!(t.offset, (50.0, 50.0));
        assert_eq!(t.scale, 0.5);
        assert_eq!(t.opacity, 0.8);
    }

    #[test]
    fn render_transform_builder_methods() {
        let t = RenderTransform::new()
            .offset(10.0, 20.0)
            .scale(2.0)
            .opacity(0.5)
            .pivot(100.0, 100.0);

        assert_eq!(t.offset, (10.0, 20.0));
        assert_eq!(t.scale, 2.0);
        assert_eq!(t.opacity, 0.5);
        assert_eq!(t.pivot, Some((100.0, 100.0)));
    }

    #[test]
    fn render_transform_apply_scale_identity() {
        let t = RenderTransform::default();
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let (x, y) = t.apply_scale(50.0, 50.0, &bounds);
        assert_eq!((x, y), (50.0, 50.0));
    }

    #[test]
    fn render_transform_apply_scale_with_offset() {
        let t = RenderTransform::with_offset(100.0, 200.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let (x, y) = t.apply_scale(50.0, 50.0, &bounds);
        assert_eq!((x, y), (150.0, 250.0));
    }

    #[test]
    fn render_transform_apply_scale_half_scale() {
        // Scale 0.5 around center (50, 50)
        let t = RenderTransform::new().scale(0.5);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);

        // Point at (0, 0) should move toward center
        let (x, y) = t.apply_scale(0.0, 0.0, &bounds);
        assert_eq!((x, y), (25.0, 25.0)); // halfway from (0,0) to (50,50)

        // Point at center should stay at center
        let (x, y) = t.apply_scale(50.0, 50.0, &bounds);
        assert_eq!((x, y), (50.0, 50.0));
    }

    #[test]
    fn render_transform_apply_scale_with_pivot() {
        // Scale 0.5 around pivot at (0, 0)
        let t = RenderTransform::new().scale(0.5).pivot(0.0, 0.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);

        // Point at (100, 100) should scale toward (0, 0)
        let (x, y) = t.apply_scale(100.0, 100.0, &bounds);
        assert_eq!((x, y), (50.0, 50.0));

        // Pivot point should stay fixed
        let (x, y) = t.apply_scale(0.0, 0.0, &bounds);
        assert_eq!((x, y), (0.0, 0.0));
    }

    #[test]
    fn render_transform_inverse_identity() {
        let t = RenderTransform::default();
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let result = t.inverse_transform(50.0, 50.0, &bounds);
        assert_eq!(result, Some((50.0, 50.0)));
    }

    #[test]
    fn render_transform_inverse_with_offset() {
        let t = RenderTransform::with_offset(100.0, 200.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Point at (150, 250) in transformed space should be (50, 50) in layout space
        let result = t.inverse_transform(150.0, 250.0, &bounds);
        assert_eq!(result, Some((50.0, 50.0)));
    }

    #[test]
    fn render_transform_inverse_with_scale() {
        let t = RenderTransform::new().scale(2.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        // Center stays at center with scale
        let result = t.inverse_transform(50.0, 50.0, &bounds);
        assert_eq!(result, Some((50.0, 50.0)));
    }

    #[test]
    fn render_transform_inverse_zero_scale_returns_none() {
        let t = RenderTransform::new().scale(0.0);
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let result = t.inverse_transform(50.0, 50.0, &bounds);
        assert_eq!(result, None);
    }

    #[test]
    fn render_transform_is_identity_checks_all_fields() {
        assert!(RenderTransform::default().is_identity());
        assert!(!RenderTransform::with_offset(1.0, 0.0).is_identity());
        assert!(!RenderTransform::new().scale(0.99).is_identity());
        assert!(!RenderTransform::new().opacity(0.99).is_identity());
    }

    // ==========================================================================
    // PositionedText Font Family Tests
    // ==========================================================================

    #[test]
    fn positioned_text_with_offset_preserves_font_family() {
        let text = PositionedText {
            view_id: ViewId(1),
            text: "Hello".to_string(),
            spans: Vec::new(),
            x: 10.0,
            y: 20.0,
            z_index: 0.0,
            width: 100.0,
            height: 30.0,
            font_size: 14.0,
            line_height: 16.8,
            color: [1.0, 1.0, 1.0, 1.0],
            paper: None,
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            clip_shapes: Vec::new(),
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: Some("Inter".to_string()),
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            render_layer: Default::default(),
            text_scale: 1.0,
            rotation: 0.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            paragraph_direction: Some(crate::api::ResolvedDirection::Ltr),
            align_in_buffer: false,
            plane_3d: None,
        };

        let offset = text.with_offset(50.0, 100.0);

        assert_eq!(offset.x, 60.0);
        assert_eq!(offset.y, 120.0);
        assert_eq!(offset.font_family, Some("Inter".to_string()));
    }
}
