//! Boxed cold storage sub-structs for [`Style`](super::Style).
//!
//! Keeps [`Style`](super::Style) compact (~300 B instead of >1 KB) so every
//! `View`, `Quad`, and `CachedSceneFragment` stays cache-resident while rare
//! subsystems (CSS Grid, per-edge borders, absolute insets/axis gaps, and
//! advanced visual/3D/gradient/texture/clip/outline/HDR properties) allocate
//! lazily only when configured.

use crate::api::Color;
use crate::api::design::{Radius, Space};
use crate::api::filter::{BlurRamp, FilterChain};
use crate::api::rotation3d::Rotation3D;
use crate::api::shape::{DeferredShape, Shape, StrokePattern};
use crate::api::style::enums::{
    BlendMode, ContentFit, Dimension, ImageFit, ResolvedDirection, TextureId,
};
use crate::api::style::grid::{GridAutoFlow, GridPlacement, GridTrack};
use crate::api::style::resolved::Resolved;
use crate::backend::gradients::{ColorSpace, GradientDefinition};
use crate::backend::materials::Shadow;

/// Inline-axis slot origin for [`Style`](super::Style)'s inline `margin` and
/// `padding` arrays (`[top, right/inline_end, bottom, left/inline_start]`).
const EDGE_NEUTRAL: u16 = 0;
const EDGE_PHYSICAL: u16 = 1;
const EDGE_LOGICAL: u16 = 2;

const MARGIN_SHIFT: u32 = 0;
const PADDING_SHIFT: u32 = 5;
const AXIS_MASK: u16 = 0b1_1111;
const CORNER_RADII_LOGICAL_BIT: u16 = 1 << 10;

/// Compact 2-byte bitfield recording whether [`Style`](super::Style)'s inline
/// `margin`, `padding`, and `corner_radii` slots hold logical or physical
/// edges. Fits inside `Style`'s existing alignment padding so logical setters
/// add zero bytes to `Style` and perform zero heap allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LogicalEdgeFlags(u16);

impl LogicalEdgeFlags {
    pub(crate) const EMPTY: Self = Self(0);

    #[inline]
    pub(crate) const fn layout_bits(self) -> u16 {
        self.0 & !CORNER_RADII_LOGICAL_BIT
    }

    #[inline]
    pub(crate) const fn corner_radii_logical(self) -> bool {
        (self.0 & CORNER_RADII_LOGICAL_BIT) != 0
    }

    #[inline]
    pub(crate) const fn set_corner_radii_logical(&mut self, logical: bool) {
        if logical {
            self.0 |= CORNER_RADII_LOGICAL_BIT;
        } else {
            self.0 &= !CORNER_RADII_LOGICAL_BIT;
        }
    }

    #[inline]
    const fn set_axis_bits(&mut self, shift: u32, bits: u16) {
        self.0 = (self.0 & !(AXIS_MASK << shift)) | ((bits & AXIS_MASK) << shift);
    }

    #[inline]
    const fn set_slot3(&mut self, shift: u32, kind: u16, last_logical: bool) {
        let cur = (self.0 >> shift) & AXIS_MASK;
        let next = (cur & 0b0_1100) | (kind & 0b11) | if last_logical { 0b1_0000 } else { 0 };
        self.set_axis_bits(shift, next);
    }

    #[inline]
    const fn set_slot1(&mut self, shift: u32, kind: u16, last_logical: bool) {
        let cur = (self.0 >> shift) & AXIS_MASK;
        let next =
            (cur & 0b0_0011) | ((kind & 0b11) << 2) | if last_logical { 0b1_0000 } else { 0 };
        self.set_axis_bits(shift, next);
    }

    #[inline]
    pub(crate) const fn set_margin_symmetric(&mut self) {
        self.set_axis_bits(MARGIN_SHIFT, 0);
    }

    #[inline]
    pub(crate) const fn set_margin_physical_all(&mut self) {
        self.set_axis_bits(MARGIN_SHIFT, EDGE_PHYSICAL | (EDGE_PHYSICAL << 2));
    }

    #[inline]
    pub(crate) const fn set_margin_left(&mut self) {
        self.set_slot3(MARGIN_SHIFT, EDGE_PHYSICAL, false);
    }

    #[inline]
    pub(crate) const fn set_margin_right(&mut self) {
        self.set_slot1(MARGIN_SHIFT, EDGE_PHYSICAL, false);
    }

    #[inline]
    pub(crate) const fn set_margin_inline_start(&mut self) {
        self.set_slot3(MARGIN_SHIFT, EDGE_LOGICAL, true);
    }

    #[inline]
    pub(crate) const fn set_margin_inline_end(&mut self) {
        self.set_slot1(MARGIN_SHIFT, EDGE_LOGICAL, true);
    }

    #[inline]
    pub(crate) const fn set_padding_symmetric(&mut self) {
        self.set_axis_bits(PADDING_SHIFT, 0);
    }

    #[inline]
    pub(crate) const fn set_padding_physical_all(&mut self) {
        self.set_axis_bits(PADDING_SHIFT, EDGE_PHYSICAL | (EDGE_PHYSICAL << 2));
    }

    #[inline]
    pub(crate) const fn set_padding_left(&mut self) {
        self.set_slot3(PADDING_SHIFT, EDGE_PHYSICAL, false);
    }

    #[inline]
    pub(crate) const fn set_padding_right(&mut self) {
        self.set_slot1(PADDING_SHIFT, EDGE_PHYSICAL, false);
    }

    #[inline]
    pub(crate) const fn set_padding_inline_start(&mut self) {
        self.set_slot3(PADDING_SHIFT, EDGE_LOGICAL, true);
    }

    #[inline]
    pub(crate) const fn set_padding_inline_end(&mut self) {
        self.set_slot1(PADDING_SHIFT, EDGE_LOGICAL, true);
    }

    #[inline]
    const fn resolve_axis<T: Copy>(
        self,
        shift: u32,
        slots: [T; 4],
        zero: T,
        dir: ResolvedDirection,
    ) -> [T; 4] {
        if matches!(dir, ResolvedDirection::Ltr) {
            return slots;
        }
        let bits = (self.0 >> shift) & AXIS_MASK;
        let k3 = bits & 0b11;
        let k1 = (bits >> 2) & 0b11;
        let last_logical = (bits & 0b1_0000) != 0;
        match (k3, k1) {
            (EDGE_LOGICAL, EDGE_LOGICAL)
            | (EDGE_LOGICAL, EDGE_NEUTRAL)
            | (EDGE_NEUTRAL, EDGE_LOGICAL) => [slots[0], slots[3], slots[2], slots[1]],
            // Both `inline_start` (slot 3) and physical `right` (slot 1) land on
            // physical right in RTL; the more recent declaration wins.
            (EDGE_LOGICAL, EDGE_PHYSICAL) => {
                let right = if last_logical { slots[3] } else { slots[1] };
                [slots[0], right, slots[2], zero]
            }
            // Both physical `left` (slot 3) and `inline_end` (slot 1) land on
            // physical left in RTL; the more recent declaration wins.
            (EDGE_PHYSICAL, EDGE_LOGICAL) => {
                let left = if last_logical { slots[1] } else { slots[3] };
                [slots[0], zero, slots[2], left]
            }
            _ => slots,
        }
    }

    #[inline]
    pub(crate) const fn resolve_margin(self, slots: [f32; 4], dir: ResolvedDirection) -> [f32; 4] {
        self.resolve_axis(MARGIN_SHIFT, slots, 0.0, dir)
    }

    #[inline]
    pub(crate) const fn resolve_padding(
        self,
        slots: [Resolved<Space>; 4],
        dir: ResolvedDirection,
    ) -> [Resolved<Space>; 4] {
        self.resolve_axis(
            PADDING_SHIFT,
            slots,
            Resolved::<Space>::neutral(Space::None),
            dir,
        )
    }

    #[inline]
    pub(crate) const fn resolve_corner_radii(
        self,
        slots: [Resolved<Radius>; 4],
        dir: ResolvedDirection,
    ) -> [Resolved<Radius>; 4] {
        if self.corner_radii_logical() && matches!(dir, ResolvedDirection::Rtl) {
            [slots[1], slots[0], slots[3], slots[2]]
        } else {
            slots
        }
    }
}

/// Declaration-order sequence numbers for boxed edge structs that store both
/// physical (`left`, `right`) and logical (`inline_start`, `inline_end`) slots
/// simultaneously, giving exact CSS Logical Properties cascade precedence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub(crate) struct InlineEdgeOrder {
    pub(crate) left: u8,
    pub(crate) right: u8,
    pub(crate) inline_start: u8,
    pub(crate) inline_end: u8,
    next: u8,
}

impl InlineEdgeOrder {
    #[inline]
    fn bump(&mut self) -> u8 {
        if self.next == u8::MAX {
            self.renormalize();
        }
        self.next += 1;
        self.next
    }

    #[cold]
    fn renormalize(&mut self) {
        let mut vals = [self.left, self.right, self.inline_start, self.inline_end];
        vals.sort_unstable();
        let rank = |v: u8| -> u8 {
            if v == 0 {
                return 0;
            }
            let mut r = 0u8;
            let mut prev = 0u8;
            for &x in &vals {
                if x > 0 && x != prev {
                    r += 1;
                    prev = x;
                }
                if x == v {
                    return r;
                }
            }
            r
        };
        self.left = rank(self.left);
        self.right = rank(self.right);
        self.inline_start = rank(self.inline_start);
        self.inline_end = rank(self.inline_end);
        self.next = self
            .left
            .max(self.right)
            .max(self.inline_start)
            .max(self.inline_end);
    }

    #[inline]
    pub(crate) fn mark_left(&mut self) {
        self.left = self.bump();
    }

    #[inline]
    pub(crate) fn mark_right(&mut self) {
        self.right = self.bump();
    }

    #[inline]
    pub(crate) fn mark_inline_start(&mut self) {
        self.inline_start = self.bump();
    }

    #[inline]
    pub(crate) fn mark_inline_end(&mut self) {
        self.inline_end = self.bump();
    }

    /// Resets logical ordering when a uniform physical setter overwrites all
    /// four physical sides.
    #[inline]
    pub(crate) fn reset_physical_all(&mut self) {
        self.left = 1;
        self.right = 1;
        self.inline_start = 0;
        self.inline_end = 0;
        self.next = 1;
    }

    /// Resolves `(right, left)` physical edges for `dir`.
    #[inline]
    pub(crate) fn resolve_right_left<T: Copy>(
        &self,
        right: T,
        left: T,
        inline_start: T,
        inline_end: T,
        dir: ResolvedDirection,
    ) -> (T, T) {
        match dir {
            ResolvedDirection::Ltr => {
                let resolved_right = if self.inline_end > self.right {
                    inline_end
                } else {
                    right
                };
                let resolved_left = if self.inline_start > self.left {
                    inline_start
                } else {
                    left
                };
                (resolved_right, resolved_left)
            }
            ResolvedDirection::Rtl => {
                let resolved_right = if self.inline_start > self.right {
                    inline_start
                } else {
                    right
                };
                let resolved_left = if self.inline_end > self.left {
                    inline_end
                } else {
                    left
                };
                (resolved_right, resolved_left)
            }
        }
    }
}

/// Default empty grid track slice returned when [`Style::grid`] is `None`.
pub(super) static EMPTY_GRID_TRACKS: [GridTrack; 0] = [];
/// Default empty box-shadow slice returned when [`Style::effects`] is `None`.
pub(super) static EMPTY_SHADOWS: [Shadow; 0] = [];
/// Default `Shape::RoundedRect` returned when [`Style::effects`] is `None`.
pub(super) static DEFAULT_SHAPE: Shape = Shape::RoundedRect;
/// Default empty filter chain returned when [`Style::effects`] is `None`.
pub(super) static EMPTY_FILTER_CHAIN: FilterChain = FilterChain::empty();

/// Cold layout fields: absolute position insets, per-axis gap overrides,
/// content-fit settings, and inheritable typography overrides.
#[derive(Debug, Clone)]
pub(crate) struct StyleInsets {
    pub(crate) top: Dimension,
    pub(crate) right: Dimension,
    pub(crate) bottom: Dimension,
    pub(crate) left: Dimension,
    pub(crate) inline_start: Dimension,
    pub(crate) inline_end: Dimension,
    pub(crate) seq: InlineEdgeOrder,
    pub(crate) row_gap: Option<Resolved<Space>>,
    pub(crate) column_gap: Option<Resolved<Space>>,
    pub(crate) content_fit: Option<ContentFit>,
    pub(crate) content_fit_scale_bounds: Option<(f32, f32)>,
    pub(crate) typography: crate::api::TextMetricOverrides,
    pub(crate) font_features: Option<std::sync::Arc<crate::api::FontFeatures>>,
    pub(crate) hit_slop: [f32; 4],
}

impl Default for StyleInsets {
    #[inline]
    fn default() -> Self {
        Self {
            top: Dimension::Auto,
            right: Dimension::Auto,
            bottom: Dimension::Auto,
            left: Dimension::Auto,
            inline_start: Dimension::Auto,
            inline_end: Dimension::Auto,
            seq: InlineEdgeOrder::default(),
            row_gap: None,
            column_gap: None,
            content_fit: None,
            content_fit_scale_bounds: None,
            typography: crate::api::TextMetricOverrides::default(),
            font_features: None,
            hit_slop: [0.0; 4],
        }
    }
}

impl StyleInsets {
    #[inline]
    pub(crate) fn is_default_insets(&self) -> bool {
        self.top == Dimension::Auto
            && self.right == Dimension::Auto
            && self.bottom == Dimension::Auto
            && self.left == Dimension::Auto
            && self.inline_start == Dimension::Auto
            && self.inline_end == Dimension::Auto
    }

    #[inline]
    pub(crate) fn resolve(&self, dir: ResolvedDirection) -> [Dimension; 4] {
        let (right, left) = self.seq.resolve_right_left(
            self.right,
            self.left,
            self.inline_start,
            self.inline_end,
            dir,
        );
        [self.top, right, self.bottom, left]
    }
}

/// CSS Grid container tracks and child placement properties.
#[derive(Debug, Clone)]
pub struct GridStyle {
    /// Explicit column tracks (`grid-template-columns`).
    pub template_columns: Vec<GridTrack>,
    /// Explicit row tracks (`grid-template-rows`).
    pub template_rows: Vec<GridTrack>,
    /// Implicit auto row tracks (`grid-auto-rows`).
    pub auto_rows: Vec<GridTrack>,
    /// Implicit auto column tracks (`grid-auto-columns`).
    pub auto_columns: Vec<GridTrack>,
    /// Auto-placement flow direction (`grid-auto-flow`).
    pub auto_flow: GridAutoFlow,
    /// Column placement inside a grid parent (`grid-column`).
    pub column: GridPlacement,
    /// Row placement inside a grid parent (`grid-row`).
    pub row: GridPlacement,
}

impl Default for GridStyle {
    #[inline]
    fn default() -> Self {
        Self {
            template_columns: Vec::new(),
            template_rows: Vec::new(),
            auto_rows: Vec::new(),
            auto_columns: Vec::new(),
            auto_flow: GridAutoFlow::Row,
            column: GridPlacement::Auto,
            row: GridPlacement::Auto,
        }
    }
}

impl GridStyle {
    #[inline]
    pub(crate) fn is_default(&self) -> bool {
        self.template_columns.is_empty()
            && self.template_rows.is_empty()
            && self.auto_rows.is_empty()
            && self.auto_columns.is_empty()
            && self.auto_flow == GridAutoFlow::Row
            && self.column == GridPlacement::Auto
            && self.row == GridPlacement::Auto
    }
}

/// Per-edge borders and optional border-annulus gradient (`border-image`).
#[derive(Debug, Clone, Default)]
pub struct EdgeBorders {
    /// Top edge `(width, color)`.
    pub top: Option<(f32, Color)>,
    /// Right edge `(width, color)`.
    pub right: Option<(f32, Color)>,
    /// Bottom edge `(width, color)`.
    pub bottom: Option<(f32, Color)>,
    /// Left edge `(width, color)`.
    pub left: Option<(f32, Color)>,
    /// Logical inline-start edge `(width, color)` (left in LTR, right in RTL).
    pub inline_start: Option<(f32, Color)>,
    /// Logical inline-end edge `(width, color)` (right in LTR, left in RTL).
    pub inline_end: Option<(f32, Color)>,
    /// Declaration order between physical and logical inline borders.
    pub(crate) seq: InlineEdgeOrder,
    /// Gradient painted into the border annulus.
    pub gradient: Option<Box<GradientDefinition>>,
}

impl EdgeBorders {
    #[inline]
    pub(crate) fn is_default(&self) -> bool {
        self.top.is_none()
            && self.right.is_none()
            && self.bottom.is_none()
            && self.left.is_none()
            && self.inline_start.is_none()
            && self.inline_end.is_none()
            && self.gradient.is_none()
    }

    #[inline]
    pub(crate) fn resolve(&self, dir: ResolvedDirection) -> [Option<(f32, Color)>; 4] {
        let (right, left) = self.seq.resolve_right_left(
            self.right,
            self.left,
            self.inline_start,
            self.inline_end,
            dir,
        );
        [self.top, right, self.bottom, left]
    }

    #[inline]
    pub(crate) fn resolve_in_place(&mut self, dir: ResolvedDirection) {
        if self.inline_start.is_none() && self.inline_end.is_none() {
            return;
        }
        let [top, right, bottom, left] = self.resolve(dir);
        self.top = top;
        self.right = right;
        self.bottom = bottom;
        self.left = left;
        self.inline_start = None;
        self.inline_end = None;
        self.seq = InlineEdgeOrder::default();
    }
}

/// Cold visual, 3D transform, gradient, texture, clip/mask, outline, and HDR
/// properties boxed lazily on [`Style`](super::Style).
#[derive(Debug, Clone)]
pub struct StyleEffects {
    /// Shape primitive (default `Shape::RoundedRect`).
    pub shape: Shape,
    /// Layout-resolved deferred shape (e.g. callouts).
    pub deferred_shape: Option<DeferredShape>,
    /// Stroke dash/dot pattern for lines and borders.
    pub stroke_pattern: StrokePattern,
    /// Stacked CSS `box-shadow` list.
    pub box_shadows: Vec<Shadow>,
    /// Per-element CSS `filter` post-processing chain.
    pub filter: FilterChain,
    /// Optional progressive backdrop blur ramp.
    pub backdrop_ramp: Option<BlurRamp>,
    /// 3D rotation (overrides 2D `rotation` when non-identity).
    pub rotation_3d: Rotation3D,
    /// 3D scale factors `[x, y, z]`.
    pub scale_3d: [f32; 3],
    /// Z component of 3D transform origin in logical pixels.
    pub transform_origin_z: f32,
    /// Perspective camera distance in logical pixels.
    pub perspective: Option<f32>,
    /// Normalized perspective vanishing point `[x, y]`.
    pub perspective_origin: [f32; 2],
    /// Whether children share this view's 3D rendering space (CSS `transform-style`).
    pub transform_style: crate::api::TransformStyle,
    /// Translation along the Z axis in logical pixels (positive = toward viewer).
    pub translate_z: f32,
    /// Whether the back face is hidden when rotated away from the viewer.
    pub backface_visibility: crate::api::BackfaceVisibility,
    /// Simple 2-stop gradient start color.
    pub gradient_start: Color,
    /// Simple 2-stop gradient end color.
    pub gradient_end: Color,
    /// Simple 2-stop gradient angle in radians.
    pub gradient_angle: f32,
    /// Whether gradient fill is enabled.
    pub gradient_enabled: bool,
    /// Whether simple gradient is conic rather than linear.
    pub gradient_conic: bool,
    /// Interpolation color space for simple 2-stop gradient.
    pub gradient_color_space: ColorSpace,
    /// Pre-registered multi-stop gradient buffer ID.
    pub advanced_gradient_id: u32,
    /// Inline multi-stop gradient definition.
    pub inline_gradient: Option<Box<GradientDefinition>>,
    /// Texture ID to blend with background.
    pub texture: TextureId,
    /// Texture blend factor (0.0 = pure fill, 1.0 = pure texture).
    pub texture_mix: f32,
    /// Texture tiling scale `[x, y]`.
    pub texture_scale: [f32; 2],
    /// Normalized sub-rectangle `[u0, v0, u_span, v_span]` for atlas textures.
    pub(crate) texture_uv_rect: [f32; 4],
    /// Texture array layer index.
    pub texture_layer: u32,
    /// Template alpha-mask texture mode (for icon tinting).
    pub texture_is_template: bool,
    /// Marks a compositor render-target texture (premultiplied alpha).
    pub(crate) texture_is_render_target: bool,
    /// Image fit mode (`Cover`, `Contain`, `Fill`, `ScaleDown`).
    pub image_fit: ImageFit,
    /// SDF edge distortion strength.
    pub distortion: f32,
    /// Material ripple overlay color.
    pub ripple_color: Option<Color>,
    /// Fluent hover reveal highlight color.
    pub reveal_color: Option<Color>,
    /// Focus-ring outline width in logical pixels.
    pub outline_width: f32,
    /// Focus-ring outline color.
    pub outline_color: Color,
    /// Gap between element border and outline.
    pub outline_offset: f32,
    /// Paint only the outline band (on `Quad::outline_clone`).
    pub outline_only: bool,
    /// Stencil clip shape for children.
    pub clip_shape: Option<Shape>,
    /// Soft SDF alpha-mask shape for children.
    pub alpha_mask: Option<Shape>,
    /// Alpha-mask edge feather width in logical pixels.
    pub alpha_mask_feather: f32,
    /// Texture-based alpha/luminance mask for this view and its subtree.
    pub texture_mask: Option<crate::api::TextureMaskConfig>,
    /// Whether this view carries HDR values > 1.0.
    pub hdr_content: bool,
    /// Per-view exposure adjustment in EV stops.
    pub exposure: f32,
    /// CSS `mix-blend-mode` (default [`BlendMode::Normal`]).
    pub blend_mode: BlendMode,
}

impl Default for StyleEffects {
    #[inline]
    fn default() -> Self {
        Self {
            shape: Shape::RoundedRect,
            deferred_shape: None,
            stroke_pattern: StrokePattern::SOLID,
            box_shadows: Vec::new(),
            filter: FilterChain::empty(),
            backdrop_ramp: None,
            rotation_3d: Rotation3D::None,
            scale_3d: [1.0, 1.0, 1.0],
            transform_origin_z: 0.0,
            perspective: None,
            perspective_origin: [0.5, 0.5],
            transform_style: crate::api::TransformStyle::Flat,
            translate_z: 0.0,
            backface_visibility: crate::api::BackfaceVisibility::Visible,
            gradient_start: Color::TRANSPARENT,
            gradient_end: Color::TRANSPARENT,
            gradient_angle: 0.0,
            gradient_enabled: false,
            gradient_conic: false,
            gradient_color_space: ColorSpace::LinearSrgb,
            advanced_gradient_id: 0,
            inline_gradient: None,
            texture: TextureId::NONE,
            texture_mix: 0.0,
            texture_scale: [1.0, 1.0],
            texture_uv_rect: [0.0, 0.0, 1.0, 1.0],
            texture_layer: 0,
            texture_is_template: false,
            texture_is_render_target: false,
            image_fit: ImageFit::Cover,
            distortion: 0.0,
            ripple_color: None,
            reveal_color: None,
            outline_width: 0.0,
            outline_color: Color::TRANSPARENT,
            outline_offset: 0.0,
            outline_only: false,
            clip_shape: None,
            alpha_mask: None,
            alpha_mask_feather: 1.0,
            texture_mask: None,
            hdr_content: false,
            exposure: 0.0,
            blend_mode: BlendMode::Normal,
        }
    }
}

impl StyleEffects {
    /// Returns true if every field matches [`Default::default`], letting
    /// canonical hashes treat `None` and `Some(default)` identically.
    pub(crate) fn is_default(&self) -> bool {
        self.shape == Shape::RoundedRect
            && self.deferred_shape.is_none()
            && self.stroke_pattern == StrokePattern::SOLID
            && self.box_shadows.is_empty()
            && self.filter.is_empty()
            && self.filter.filter_space == crate::backend::BlendSpace::Linear
            && self.backdrop_ramp.is_none()
            && self.rotation_3d.is_identity()
            && self.scale_3d == [1.0, 1.0, 1.0]
            && self.transform_origin_z == 0.0
            && self.perspective.is_none()
            && self.perspective_origin == [0.5, 0.5]
            && self.transform_style == crate::api::TransformStyle::Flat
            && self.translate_z == 0.0
            && self.backface_visibility == crate::api::BackfaceVisibility::Visible
            && self.gradient_start == Color::TRANSPARENT
            && self.gradient_end == Color::TRANSPARENT
            && self.gradient_angle == 0.0
            && !self.gradient_enabled
            && !self.gradient_conic
            && self.gradient_color_space == ColorSpace::LinearSrgb
            && self.advanced_gradient_id == 0
            && self.inline_gradient.is_none()
            && self.texture == TextureId::NONE
            && self.texture_mix == 0.0
            && self.texture_scale == [1.0, 1.0]
            && self.texture_uv_rect == [0.0, 0.0, 1.0, 1.0]
            && self.texture_layer == 0
            && !self.texture_is_template
            && !self.texture_is_render_target
            && self.image_fit == ImageFit::Cover
            && self.distortion == 0.0
            && self.ripple_color.is_none()
            && self.reveal_color.is_none()
            && self.outline_width == 0.0
            && self.outline_color == Color::TRANSPARENT
            && self.outline_offset == 0.0
            && !self.outline_only
            && self.clip_shape.is_none()
            && self.alpha_mask.is_none()
            && self.alpha_mask_feather == 1.0
            && self.texture_mask.is_none()
            && !self.hdr_content
            && self.exposure == 0.0
            && self.blend_mode == BlendMode::Normal
    }
}
