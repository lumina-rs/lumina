//! Boxed cold storage sub-structs for [`Style`](super::Style).
//!
//! Keeps [`Style`](super::Style) compact (~300 B instead of >1 KB) so every
//! `View`, `Quad`, and `CachedSceneFragment` stays cache-resident while rare
//! subsystems (CSS Grid, per-edge borders, absolute insets/axis gaps, and
//! advanced visual/3D/gradient/texture/clip/outline/HDR properties) allocate
//! lazily only when configured.

use crate::api::Color;
use crate::api::design::Space;
use crate::api::filter::{BlurRamp, FilterChain};
use crate::api::rotation3d::Rotation3D;
use crate::api::shape::{DeferredShape, Shape, StrokePattern};
use crate::api::style::enums::{Dimension, ImageFit, TextureId};
use crate::api::style::grid::{GridAutoFlow, GridPlacement, GridTrack};
use crate::api::style::resolved::Resolved;
use crate::backend::gradients::{ColorSpace, GradientDefinition};
use crate::backend::materials::Shadow;

/// Default empty grid track slice returned when [`Style::grid`] is `None`.
pub(super) static EMPTY_GRID_TRACKS: [GridTrack; 0] = [];
/// Default empty box-shadow slice returned when [`Style::effects`] is `None`.
pub(super) static EMPTY_SHADOWS: [Shadow; 0] = [];
/// Default `Shape::RoundedRect` returned when [`Style::effects`] is `None`.
pub(super) static DEFAULT_SHAPE: Shape = Shape::RoundedRect;
/// Default empty filter chain returned when [`Style::effects`] is `None`.
pub(super) static EMPTY_FILTER_CHAIN: FilterChain = FilterChain::empty();

/// Cold layout fields: absolute position insets and per-axis gap overrides.
#[derive(Debug, Clone)]
pub(crate) struct StyleInsets {
    pub(crate) top: Dimension,
    pub(crate) right: Dimension,
    pub(crate) bottom: Dimension,
    pub(crate) left: Dimension,
    pub(crate) row_gap: Option<Resolved<Space>>,
    pub(crate) column_gap: Option<Resolved<Space>>,
}

impl Default for StyleInsets {
    #[inline]
    fn default() -> Self {
        Self {
            top: Dimension::Auto,
            right: Dimension::Auto,
            bottom: Dimension::Auto,
            left: Dimension::Auto,
            row_gap: None,
            column_gap: None,
        }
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
            && self.gradient.is_none()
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
    /// Whether this view carries HDR values > 1.0.
    pub hdr_content: bool,
    /// Per-view exposure adjustment in EV stops.
    pub exposure: f32,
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
            hdr_content: false,
            exposure: 0.0,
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
            && !self.hdr_content
            && self.exposure == 0.0
    }
}
