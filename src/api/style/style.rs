//! Core Style struct for declarative view styling.

use crate::api::Color;
use crate::api::cursor::CursorStyle;
use crate::api::rotation3d::Rotation3D;
use crate::api::shape::{DeferredShape, Shape, StrokePattern};
use crate::backend::materials::{Material, Shadow};

use super::enums::{
    AlignContent, AlignItems, BlendMode, BoxSizing, ContentFit, Dimension, Direction, Display,
    FlexDirection, FlexWrap, ImageFit, JustifyContent, Overflow, Position, ResolvedDirection,
    TextureId,
};
use super::grid::{GridAutoFlow, GridPlacement, GridTrack};
use super::resolved::{Resolved, neutral_radii, neutral_spaces, px_radii, px4, steps4};
use super::style_override::{StyleOverride, lerp_array, lerp_f32};
use crate::api::design::{DesignTokens, Radius, Space};
use crate::api::filter::{BlurRamp, Filter, FilterChain};

mod effects;
mod query;
mod storage;
mod visual;

#[cfg(test)]
pub(crate) use query::lerp_shadows;
pub(crate) use query::{Adjustments, VisualStyleSnapshot};
use storage::{
    DEFAULT_SHAPE, EMPTY_FILTER_CHAIN, EMPTY_GRID_TRACKS, EMPTY_SHADOWS, LogicalEdgeFlags,
    StyleInsets,
};
pub use storage::{EdgeBorders, GridStyle, StyleEffects};

/// Style properties for a view.
///
/// Uses a builder pattern for ergonomic styling:
/// ```ignore
/// Style::new()
///     .background(Color::WHITE)
///     .corner_radius(Radius::Lg)
///     .padding(Space::Lg)
///     .skew(0.2)
///     .grunge_texture(TextureId(1), 0.3)
/// ```
#[derive(Debug, Clone)]
pub struct Style {
    // === Layout Properties ===
    /// Width of the view.
    pub width: Dimension,
    /// Height of the view.
    pub height: Dimension,
    /// Minimum width.
    pub min_width: Dimension,
    /// Minimum height.
    pub min_height: Dimension,
    /// Maximum width.
    pub max_width: Dimension,
    /// Maximum height.
    pub max_height: Dimension,
    /// How `width` and `height` are measured relative to padding and border
    /// (CSS `box-sizing`). Defaults to [`BoxSizing::BorderBox`].
    pub box_sizing: BoxSizing,
    /// Layout algorithm for children: flexbox (default) or CSS Grid.
    ///
    /// Grid container builders ([`grid_columns`](Self::grid_columns) and
    /// friends) set this to [`Display::Grid`] automatically. As in CSS, flex
    /// properties are inert on a grid container.
    pub display: Display,
    /// Declared layout and text direction (`None` inherits from parent).
    pub direction: Option<Direction>,
    /// Tracks whether inline `margin`, `padding`, and `corner_radii` slots
    /// carry logical or physical edges.
    logical_edges: LogicalEdgeFlags,
    /// Flex direction for children.
    pub flex_direction: FlexDirection,
    /// Flex line wrapping behavior for children (CSS `flex-wrap`).
    pub flex_wrap: FlexWrap,
    /// Main axis alignment.
    pub justify_content: JustifyContent,
    /// Cross axis alignment.
    pub align_items: AlignItems,
    /// How free cross-axis space is shared among lines (grid rows, wrapped
    /// flex lines).
    pub align_content: AlignContent,
    /// This view's own cross-axis alignment in its parent, overriding the
    /// parent's `align_items`; `None` follows it (CSS `align-self: auto`).
    pub align_self: Option<AlignItems>,
    /// Flex grow factor.
    pub flex_grow: f32,
    /// Flex shrink factor.
    pub flex_shrink: f32,
    /// Flex basis — the starting main-axis size before free space is
    /// distributed (CSS `flex-basis`). Axis-agnostic: it acts as width in a
    /// row container and height in a column container. `Auto` (default)
    /// falls back to the item's main-axis size.
    pub flex_basis: Dimension,
    /// Gap between children; [`Space::None`] unless set.
    gap: Resolved<Space>,

    /// Margin around the element `[top, right, bottom, left]` in pixels.
    margin: [f32; 4],

    // === Position Properties ===
    /// Position mode for this element (`Relative` or `Absolute`).
    pub position: Position,

    // === Core Visual Properties ===
    /// Background color.
    pub background: Color,
    /// Corner radii `[top-left, top-right, bottom-right, bottom-left]`.
    pub(super) corner_radii: [Resolved<Radius>; 4],
    /// Opacity of everything this view's own box paints (`0.0..=1.0`).
    pub opacity: f32,
    /// Padding inside the element `[top, right, bottom, left]`.
    padding: [Resolved<Space>; 4],
    /// Overflow clipping / scrolling behavior.
    pub overflow: Overflow,
    /// Opt-in offscreen texture caching for `Overflow::Scroll` containers.
    pub cache_scroll_content: bool,
    /// Exclude this view and its subtree from an ancestor cached scroll RTT.
    pub exclude_from_scroll_cache: bool,
    /// Whether to apply backdrop blur effect.
    pub backdrop: bool,
    /// Backdrop blur radius in logical pixels.
    pub backdrop_blur: f32,

    // === Transform Properties ===
    /// Z-index for depth ordering.
    pub z_index: f32,
    /// Horizontal skew/shear factor.
    pub skew_x: f32,
    /// 2D rotation angle in radians around `transform_origin`.
    pub rotation: f32,
    /// Transform origin as normalized coordinates `[x, y]`.
    pub transform_origin: [f32; 2],
    /// Paint-time translation offset `[x, y]` in pixels.
    pub translation: [f32; 2],
    /// Cascading paint-time subtree scale factor.
    pub subtree_scale: f32,
    /// Cascading paint-time subtree opacity factor.
    pub subtree_opacity: f32,

    // === Text Properties ===
    /// Inheritable text color override.
    pub text_color: Option<Color>,
    /// Inheritable font family override.
    pub font_family: Option<std::sync::Arc<str>>,

    // === Material Reference ===
    /// Pre-registered material ID (`0` = none).
    pub material_id: u32,
    /// Inline optical material auto-registered during quad conversion.
    pub inline_material: Option<Box<Material>>,

    // === Interaction Properties ===
    /// Cursor style on hover.
    pub cursor: CursorStyle,
    /// Whether this view participates in pointer hit testing.
    pub pointer_events: bool,
    /// Whether this view and its subtree are non-interactive.
    pub inert: bool,
    /// Whether scroll gestures stop chaining at this view.
    pub contain_scroll: bool,

    // === Boxed Cold Sub-Structs (allocated lazily when configured) ===
    /// Cold layout properties: absolute position insets, per-axis gaps, and
    /// inheritable typography overrides.
    insets: Option<Box<StyleInsets>>,
    /// CSS Grid tracks and item placement properties.
    grid: Option<Box<GridStyle>>,
    /// Per-edge borders and border-annulus gradient.
    borders: Option<Box<EdgeBorders>>,
    /// Cold visual, 3D transform, gradient, texture, clip/mask, outline, and HDR fields.
    effects: Option<Box<StyleEffects>>,
}

impl Default for Style {
    fn default() -> Self {
        Self::new()
    }
}

impl Style {
    /// Creates a new empty style.
    #[inline]
    pub const fn new() -> Self {
        Self {
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_width: Dimension::Auto,
            max_height: Dimension::Auto,
            box_sizing: BoxSizing::BorderBox,
            display: Display::Flex,
            direction: None,
            logical_edges: LogicalEdgeFlags::EMPTY,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::Stretch,
            align_self: None,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Dimension::Auto,
            gap: Resolved::<Space>::neutral(Space::None),
            margin: [0.0; 4],
            position: Position::Relative,
            background: Color::TRANSPARENT,
            corner_radii: neutral_radii([Radius::None; 4]),
            opacity: 1.0,
            padding: neutral_spaces([Space::None; 4]),
            overflow: Overflow::Visible,
            cache_scroll_content: false,
            exclude_from_scroll_cache: false,
            backdrop: false,
            backdrop_blur: 0.0,
            z_index: 0.0,
            skew_x: 0.0,
            rotation: 0.0,
            transform_origin: [0.5, 0.5],
            translation: [0.0, 0.0],
            subtree_scale: 1.0,
            subtree_opacity: 1.0,
            text_color: None,
            font_family: None,
            material_id: 0,
            inline_material: None,
            cursor: CursorStyle::Default,
            pointer_events: true,
            inert: false,
            contain_scroll: false,
            insets: None,
            grid: None,
            borders: None,
            effects: None,
        }
    }

    /// Returns the inheritable typography overrides set directly on this style.
    #[inline]
    pub fn inherited_text_metrics(&self) -> crate::api::TextMetricOverrides {
        self.insets
            .as_deref()
            .map_or_else(crate::api::TextMetricOverrides::default, |i| i.typography)
    }

    /// Returns the inheritable OpenType font features set directly on this style.
    #[inline]
    pub fn inherited_font_features(&self) -> Option<&crate::api::FontFeatures> {
        self.insets
            .as_deref()
            .and_then(|i| i.font_features.as_deref())
    }

    #[inline]
    pub(super) fn typography_mut(&mut self) -> &mut crate::api::TextMetricOverrides {
        &mut self.insets_mut().typography
    }

    #[inline]
    pub(super) fn insets_mut(&mut self) -> &mut StyleInsets {
        self.insets
            .get_or_insert_with(|| Box::new(StyleInsets::default()))
    }

    /// Returns the boxed CSS Grid properties if any were configured.
    #[inline]
    pub fn grid_style(&self) -> Option<&GridStyle> {
        self.grid.as_deref()
    }

    /// Returns mutable access to the boxed CSS Grid properties, allocating on first use.
    #[inline]
    pub fn grid_style_mut(&mut self) -> &mut GridStyle {
        self.grid
            .get_or_insert_with(|| Box::new(GridStyle::default()))
    }

    /// Returns the boxed per-edge border configuration if any was configured.
    #[inline]
    pub fn borders(&self) -> Option<&EdgeBorders> {
        self.borders.as_deref()
    }

    /// Returns mutable access to the boxed per-edge border configuration, allocating on first use.
    #[inline]
    pub fn borders_mut(&mut self) -> &mut EdgeBorders {
        self.borders
            .get_or_insert_with(|| Box::new(EdgeBorders::default()))
    }

    /// Returns the boxed cold visual/effect properties if any were configured.
    #[inline]
    pub fn effects(&self) -> Option<&StyleEffects> {
        self.effects.as_deref()
    }

    /// Returns mutable access to the boxed cold visual/effect properties, allocating on first use.
    #[inline]
    pub fn effects_mut(&mut self) -> &mut StyleEffects {
        self.effects
            .get_or_insert_with(|| Box::new(StyleEffects::default()))
    }

    /// Explicit column tracks for a grid container.
    #[inline]
    pub fn grid_template_columns(&self) -> &[GridTrack] {
        self.grid
            .as_deref()
            .map_or(&EMPTY_GRID_TRACKS, |g| g.template_columns.as_slice())
    }

    /// Explicit row tracks for a grid container.
    #[inline]
    pub fn grid_template_rows(&self) -> &[GridTrack] {
        self.grid
            .as_deref()
            .map_or(&EMPTY_GRID_TRACKS, |g| g.template_rows.as_slice())
    }

    /// Implicit auto row tracks for a grid container.
    #[inline]
    pub fn grid_auto_rows_tracks(&self) -> &[GridTrack] {
        self.grid
            .as_deref()
            .map_or(&EMPTY_GRID_TRACKS, |g| g.auto_rows.as_slice())
    }

    /// Implicit auto column tracks for a grid container.
    #[inline]
    pub fn grid_auto_columns_tracks(&self) -> &[GridTrack] {
        self.grid
            .as_deref()
            .map_or(&EMPTY_GRID_TRACKS, |g| g.auto_columns.as_slice())
    }

    /// Grid auto-placement flow direction.
    #[inline]
    pub fn grid_auto_flow_value(&self) -> GridAutoFlow {
        self.grid
            .as_deref()
            .map_or(GridAutoFlow::Row, |g| g.auto_flow)
    }

    /// Column placement inside a grid parent.
    #[inline]
    pub fn grid_column_placement(&self) -> GridPlacement {
        self.grid
            .as_deref()
            .map_or(GridPlacement::Auto, |g| g.column)
    }

    /// Row placement inside a grid parent.
    #[inline]
    pub fn grid_row_placement(&self) -> GridPlacement {
        self.grid.as_deref().map_or(GridPlacement::Auto, |g| g.row)
    }

    /// Border-annulus gradient definition, if any.
    #[inline]
    pub fn border_gradient_def(&self) -> Option<&crate::backend::gradients::GradientDefinition> {
        self.borders.as_deref().and_then(|b| b.gradient.as_deref())
    }

    /// Shape primitive (defaults to `Shape::RoundedRect`).
    #[inline]
    pub fn shape_ref(&self) -> &Shape {
        self.effects.as_deref().map_or(&DEFAULT_SHAPE, |e| &e.shape)
    }

    /// Deferred layout-resolved shape, if any.
    #[inline]
    pub fn deferred_shape_ref(&self) -> Option<&DeferredShape> {
        self.effects
            .as_deref()
            .and_then(|e| e.deferred_shape.as_ref())
    }

    /// Stroke pattern for lines and borders.
    #[inline]
    pub fn stroke_pattern_val(&self) -> StrokePattern {
        self.effects
            .as_deref()
            .map_or(StrokePattern::SOLID, |e| e.stroke_pattern)
    }

    /// Stacked CSS `box-shadow` list.
    #[inline]
    pub fn box_shadows(&self) -> &[Shadow] {
        self.effects
            .as_deref()
            .map_or(&EMPTY_SHADOWS, |e| e.box_shadows.as_slice())
    }

    /// Clears any CSS `box-shadow` entries without allocating if empty.
    #[inline]
    pub fn clear_box_shadows(&mut self) {
        if let Some(fx) = self.effects.as_deref_mut() {
            fx.box_shadows.clear();
        }
    }

    /// Per-element CSS `filter` chain (empty when unset).
    #[inline]
    pub fn filter_chain(&self) -> &FilterChain {
        self.effects
            .as_deref()
            .map_or(&EMPTY_FILTER_CHAIN, |e| &e.filter)
    }

    /// Optional progressive backdrop blur ramp.
    #[inline]
    pub fn backdrop_ramp_ref(&self) -> Option<&BlurRamp> {
        self.effects
            .as_deref()
            .and_then(|e| e.backdrop_ramp.as_ref())
    }

    /// 3D rotation (defaults to `Rotation3D::None`).
    #[inline]
    pub fn rotation_3d_val(&self) -> Rotation3D {
        self.effects
            .as_deref()
            .map_or(Rotation3D::None, |e| e.rotation_3d)
    }

    /// 3D scale factors `[x, y, z]` (defaults to `[1.0, 1.0, 1.0]`).
    #[inline]
    pub fn scale_3d_val(&self) -> [f32; 3] {
        self.effects
            .as_deref()
            .map_or([1.0, 1.0, 1.0], |e| e.scale_3d)
    }

    /// Z component of the 3D transform origin in logical pixels.
    #[inline]
    pub fn transform_origin_z_val(&self) -> f32 {
        self.effects
            .as_deref()
            .map_or(0.0, |e| e.transform_origin_z)
    }

    /// Perspective camera distance in logical pixels, if declared.
    #[inline]
    pub fn perspective_val(&self) -> Option<f32> {
        self.effects.as_deref().and_then(|e| e.perspective)
    }

    /// Perspective vanishing point `[x, y]` normalized (defaults to `[0.5, 0.5]`).
    #[inline]
    pub fn perspective_origin_val(&self) -> [f32; 2] {
        self.effects
            .as_deref()
            .map_or([0.5, 0.5], |e| e.perspective_origin)
    }

    /// 3D transform-style (`Flat` default, or `Preserve3d`).
    #[inline]
    pub fn transform_style_val(&self) -> crate::api::TransformStyle {
        self.effects
            .as_deref()
            .map_or(crate::api::TransformStyle::Flat, |e| e.transform_style)
    }

    /// Z-axis translation in logical pixels (positive moves toward the viewer).
    #[inline]
    pub fn translate_z_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.translate_z)
    }

    /// Backface visibility (`Visible` default, or `Hidden`).
    #[inline]
    pub fn backface_visibility_val(&self) -> crate::api::BackfaceVisibility {
        self.effects
            .as_deref()
            .map_or(crate::api::BackfaceVisibility::Visible, |e| {
                e.backface_visibility
            })
    }

    /// Whether any gradient fill is enabled.
    #[inline]
    pub fn gradient_enabled_val(&self) -> bool {
        self.effects.as_deref().is_some_and(|e| e.gradient_enabled)
    }

    /// Simple gradient start color.
    #[inline]
    pub fn gradient_start_val(&self) -> Color {
        self.effects
            .as_deref()
            .map_or(Color::TRANSPARENT, |e| e.gradient_start)
    }

    /// Simple gradient end color.
    #[inline]
    pub fn gradient_end_val(&self) -> Color {
        self.effects
            .as_deref()
            .map_or(Color::TRANSPARENT, |e| e.gradient_end)
    }

    /// Simple gradient angle in radians.
    #[inline]
    pub fn gradient_angle_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.gradient_angle)
    }

    /// Whether the simple gradient is conic.
    #[inline]
    pub fn gradient_conic_val(&self) -> bool {
        self.effects.as_deref().is_some_and(|e| e.gradient_conic)
    }

    /// Interpolation color space for the simple gradient.
    #[inline]
    pub fn gradient_color_space_val(&self) -> crate::backend::gradients::ColorSpace {
        self.effects
            .as_deref()
            .map_or(crate::backend::gradients::ColorSpace::LinearSrgb, |e| {
                e.gradient_color_space
            })
    }

    /// Pre-registered multi-stop gradient buffer ID.
    #[inline]
    pub fn advanced_gradient_id_val(&self) -> u32 {
        self.effects
            .as_deref()
            .map_or(0, |e| e.advanced_gradient_id)
    }

    /// Inline multi-stop gradient definition, if any.
    #[inline]
    pub fn inline_gradient_ref(&self) -> Option<&crate::backend::gradients::GradientDefinition> {
        self.effects
            .as_deref()
            .and_then(|e| e.inline_gradient.as_deref())
    }

    /// Texture ID to blend with background.
    #[inline]
    pub fn texture_id(&self) -> TextureId {
        self.effects
            .as_deref()
            .map_or(TextureId::NONE, |e| e.texture)
    }

    /// Texture blend factor (`0.0..=1.0`).
    #[inline]
    pub fn texture_mix_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.texture_mix)
    }

    /// Updates the texture blend factor in place.
    #[inline]
    pub fn set_texture_mix(&mut self, mix: f32) {
        self.effects_mut().texture_mix = mix;
    }

    /// Texture tiling scale `[x, y]`.
    #[inline]
    pub fn texture_scale_val(&self) -> [f32; 2] {
        self.effects
            .as_deref()
            .map_or([1.0, 1.0], |e| e.texture_scale)
    }

    /// Texture array layer index.
    #[inline]
    pub fn texture_layer_val(&self) -> u32 {
        self.effects.as_deref().map_or(0, |e| e.texture_layer)
    }

    /// Whether texture template alpha-mask mode is active.
    #[inline]
    pub fn texture_is_template_val(&self) -> bool {
        self.effects
            .as_deref()
            .is_some_and(|e| e.texture_is_template)
    }

    /// Image fit mode (`Cover`, `Contain`, `Fill`, `ScaleDown`).
    #[inline]
    pub fn image_fit_val(&self) -> ImageFit {
        self.effects
            .as_deref()
            .map_or(ImageFit::Cover, |e| e.image_fit)
    }

    /// Content-fit mode for this container's direct children, if configured.
    #[inline]
    pub fn content_fit_val(&self) -> Option<ContentFit> {
        self.insets.as_deref().and_then(|i| i.content_fit)
    }

    /// Optional `(min, max)` uniform scale bounds applied to [`Self::content_fit`].
    #[inline]
    pub fn content_fit_scale_bounds_val(&self) -> Option<(f32, f32)> {
        self.insets
            .as_deref()
            .and_then(|i| i.content_fit_scale_bounds)
    }

    /// SDF edge distortion strength.
    #[inline]
    pub fn distortion_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.distortion)
    }

    /// Material ripple overlay color, if enabled.
    #[inline]
    pub fn ripple_color_val(&self) -> Option<Color> {
        self.effects.as_deref().and_then(|e| e.ripple_color)
    }

    /// Fluent hover reveal highlight color, if enabled.
    #[inline]
    pub fn reveal_color_val(&self) -> Option<Color> {
        self.effects.as_deref().and_then(|e| e.reveal_color)
    }

    /// Focus-ring outline width in logical pixels.
    #[inline]
    pub fn outline_width_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.outline_width)
    }

    /// Focus-ring outline color.
    #[inline]
    pub fn outline_color_val(&self) -> Color {
        self.effects
            .as_deref()
            .map_or(Color::TRANSPARENT, |e| e.outline_color)
    }

    /// Gap between element border and outline in logical pixels.
    #[inline]
    pub fn outline_offset_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.outline_offset)
    }

    /// True on outline-only clones emitted by [`Quad::outline_clone`](crate::Quad::outline_clone).
    #[inline]
    pub fn is_outline_only(&self) -> bool {
        self.effects.as_deref().is_some_and(|e| e.outline_only)
    }

    /// Stencil clip shape for children, if any.
    #[inline]
    pub fn clip_shape_ref(&self) -> Option<&Shape> {
        self.effects.as_deref().and_then(|e| e.clip_shape.as_ref())
    }

    /// Soft SDF alpha-mask shape for children, if any.
    #[inline]
    pub fn alpha_mask_ref(&self) -> Option<&Shape> {
        self.effects.as_deref().and_then(|e| e.alpha_mask.as_ref())
    }

    /// Alpha-mask edge feather width in logical pixels (defaults to `1.0`).
    #[inline]
    pub fn alpha_mask_feather_val(&self) -> f32 {
        self.effects
            .as_deref()
            .map_or(1.0, |e| e.alpha_mask_feather)
    }

    /// Texture-based alpha/luminance mask configuration, if any.
    #[inline]
    pub fn texture_mask_ref(&self) -> Option<&crate::api::TextureMaskConfig> {
        self.effects
            .as_deref()
            .and_then(|e| e.texture_mask.as_ref())
    }

    /// Whether this view carries HDR content (> 1.0).
    #[inline]
    pub fn is_hdr_content(&self) -> bool {
        self.effects.as_deref().is_some_and(|e| e.hdr_content)
    }

    /// Per-view exposure adjustment in EV stops.
    #[inline]
    pub fn exposure_val(&self) -> f32 {
        self.effects.as_deref().map_or(0.0, |e| e.exposure)
    }

    // === Layout Builders ===

    /// Sets fixed width in pixels.
    #[inline]
    pub const fn width(mut self, px: f32) -> Self {
        self.width = Dimension::Px(px);
        self
    }

    /// Sets fixed height in pixels.
    #[inline]
    pub const fn height(mut self, px: f32) -> Self {
        self.height = Dimension::Px(px);
        self
    }

    /// Sets both width and height in pixels.
    #[inline]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Dimension::Px(width);
        self.height = Dimension::Px(height);
        self
    }

    /// Sets width as percentage of parent.
    ///
    /// # Arguments
    ///
    /// * `percent` - The actual percentage value where 100.0 = 100%, 50.0 = 50%, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent width
    /// Style::new().width_percent(50.0)  // 50%
    ///
    /// // Fill full parent width
    /// Style::new().width_percent(100.0)  // 100%
    /// ```
    ///
    /// # See Also
    ///
    /// - [`width_fraction`](Self::width_fraction) - Uses 0.0-1.0 convention (1.0 = 100%)
    #[inline]
    pub const fn width_percent(mut self, percent: f32) -> Self {
        self.width = Dimension::Percent(percent);
        self
    }

    /// Sets height as percentage of parent.
    ///
    /// # Arguments
    ///
    /// * `percent` - The actual percentage value where 100.0 = 100%, 50.0 = 50%, etc.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent height
    /// Style::new().height_percent(50.0)  // 50%
    ///
    /// // Fill full parent height
    /// Style::new().height_percent(100.0)  // 100%
    /// ```
    ///
    /// # See Also
    ///
    /// - [`height_fraction`](Self::height_fraction) - Uses 0.0-1.0 convention (1.0 = 100%)
    #[inline]
    pub const fn height_percent(mut self, percent: f32) -> Self {
        self.height = Dimension::Percent(percent);
        self
    }

    /// Sets width to CSS `fit-content` ([`Dimension::FitContent`]).
    ///
    /// Shrink-wraps to content width up to the available space without
    /// stretching under a column container's [`AlignItems::Stretch`], while
    /// leaving `align_self` untouched so row containers can vertically center
    /// the view.
    #[inline]
    pub const fn width_fit_content(mut self) -> Self {
        self.width = Dimension::FitContent;
        self
    }

    /// Sets height to CSS `fit-content` ([`Dimension::FitContent`]).
    #[inline]
    pub const fn height_fit_content(mut self) -> Self {
        self.height = Dimension::FitContent;
        self
    }

    /// Sets width to CSS `min-content` ([`Dimension::MinContent`]).
    #[inline]
    pub const fn width_min_content(mut self) -> Self {
        self.width = Dimension::MinContent;
        self
    }

    /// Sets height to CSS `min-content` ([`Dimension::MinContent`]).
    #[inline]
    pub const fn height_min_content(mut self) -> Self {
        self.height = Dimension::MinContent;
        self
    }

    /// Sets width to CSS `max-content` ([`Dimension::MaxContent`]).
    #[inline]
    pub const fn width_max_content(mut self) -> Self {
        self.width = Dimension::MaxContent;
        self
    }

    /// Sets height to CSS `max-content` ([`Dimension::MaxContent`]).
    #[inline]
    pub const fn height_max_content(mut self) -> Self {
        self.height = Dimension::MaxContent;
        self
    }

    /// Sets how `width` and `height` are measured relative to padding and
    /// borders (CSS `box-sizing`). Defaults to [`BoxSizing::BorderBox`].
    #[inline]
    pub const fn box_sizing(mut self, box_sizing: BoxSizing) -> Self {
        self.box_sizing = box_sizing;
        self
    }

    /// Sets width as a fraction of parent (0.0 to 1.0).
    ///
    /// This uses the intuitive 0.0-1.0 convention where 1.0 = 100%.
    ///
    /// # Arguments
    ///
    /// * `fraction` - A value from 0.0 to 1.0 where 1.0 = 100% of parent width
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent width
    /// Style::new().width_fraction(0.5)  // 50%
    ///
    /// // Fill full parent width
    /// Style::new().width_fraction(1.0)  // 100%
    /// ```
    ///
    /// # Panics (debug builds only)
    ///
    /// Panics if `fraction` is negative or greater than 2.0 (allowing some overshoot
    /// for animation purposes, but catching likely mistakes like passing 100.0).
    #[inline]
    pub fn width_fraction(mut self, fraction: f32) -> Self {
        debug_assert!(
            (0.0..=2.0).contains(&fraction),
            "width_fraction expects 0.0-1.0 (where 1.0 = 100%), got {}. \
             Did you mean width_percent({})?",
            fraction,
            fraction
        );
        self.width = Dimension::Percent(fraction * 100.0);
        self
    }

    /// Sets height as a fraction of parent (0.0 to 1.0).
    ///
    /// This uses the intuitive 0.0-1.0 convention where 1.0 = 100%.
    ///
    /// # Arguments
    ///
    /// * `fraction` - A value from 0.0 to 1.0 where 1.0 = 100% of parent height
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill half the parent height
    /// Style::new().height_fraction(0.5)  // 50%
    ///
    /// // Fill full parent height
    /// Style::new().height_fraction(1.0)  // 100%
    /// ```
    ///
    /// # Panics (debug builds only)
    ///
    /// Panics if `fraction` is negative or greater than 2.0 (allowing some overshoot
    /// for animation purposes, but catching likely mistakes like passing 100.0).
    #[inline]
    pub fn height_fraction(mut self, fraction: f32) -> Self {
        debug_assert!(
            (0.0..=2.0).contains(&fraction),
            "height_fraction expects 0.0-1.0 (where 1.0 = 100%), got {}. \
             Did you mean height_percent({})?",
            fraction,
            fraction
        );
        self.height = Dimension::Percent(fraction * 100.0);
        self
    }

    /// Sets both width and height as fractions of parent (0.0 to 1.0).
    ///
    /// Convenience method combining [`width_fraction`](Self::width_fraction) and
    /// [`height_fraction`](Self::height_fraction).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fill entire parent
    /// Style::new().size_fraction(1.0, 1.0)  // 100% x 100%
    ///
    /// // Half width, full height
    /// Style::new().size_fraction(0.5, 1.0)  // 50% x 100%
    /// ```
    #[inline]
    pub fn size_fraction(self, width: f32, height: f32) -> Self {
        self.width_fraction(width).height_fraction(height)
    }

    /// Sets both width and height to 100% of available space.
    ///
    /// This works for both root views (fills the viewport) and child views
    /// (fills the parent container).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Root view that fills the window
    /// let root = View::new().style(Style::new().fill().background(Color::WHITE));
    ///
    /// // Child that fills its parent
    /// let child = View::new().style(Style::new().fill().background(Color::BLUE));
    /// ```
    ///
    /// # Equivalent To
    ///
    /// ```ignore
    /// Style::new().width_percent(100.0).height_percent(100.0)
    /// // or
    /// Style::new().size_fraction(1.0, 1.0)
    /// ```
    #[inline]
    pub const fn fill(mut self) -> Self {
        self.width = Dimension::Percent(100.0);
        self.height = Dimension::Percent(100.0);
        self
    }

    /// Sets width to fill available space (flex_grow = 1).
    #[inline]
    pub const fn width_fill(mut self) -> Self {
        self.flex_grow = 1.0;
        self
    }

    /// Sets minimum width in pixels.
    #[inline]
    pub const fn min_width(mut self, px: f32) -> Self {
        self.min_width = Dimension::Px(px);
        self
    }

    /// Sets minimum height in pixels.
    #[inline]
    pub const fn min_height(mut self, px: f32) -> Self {
        self.min_height = Dimension::Px(px);
        self
    }

    /// Sets maximum width in pixels.
    #[inline]
    pub const fn max_width(mut self, px: f32) -> Self {
        self.max_width = Dimension::Px(px);
        self
    }

    /// Sets maximum height in pixels.
    #[inline]
    pub const fn max_height(mut self, px: f32) -> Self {
        self.max_height = Dimension::Px(px);
        self
    }

    /// Sets flex direction for children layout.
    #[inline]
    pub const fn flex_direction(mut self, direction: FlexDirection) -> Self {
        self.flex_direction = direction;
        self
    }

    /// Sets layout direction to row (horizontal).
    #[inline]
    pub const fn row(mut self) -> Self {
        self.flex_direction = FlexDirection::Row;
        self
    }

    /// Sets layout direction to column (vertical).
    #[inline]
    pub const fn column(mut self) -> Self {
        self.flex_direction = FlexDirection::Column;
        self
    }

    /// Sets flex line wrapping behavior (`flex-wrap`).
    #[inline]
    pub const fn flex_wrap(mut self, wrap: FlexWrap) -> Self {
        self.flex_wrap = wrap;
        self
    }

    /// Enables multi-line flex wrapping ([`FlexWrap::Wrap`]).
    #[inline]
    pub const fn wrap(mut self) -> Self {
        self.flex_wrap = FlexWrap::Wrap;
        self
    }

    /// Sets main axis alignment (justify-content).
    #[inline]
    pub const fn justify(mut self, justify: JustifyContent) -> Self {
        self.justify_content = justify;
        self
    }

    /// Sets cross axis alignment (align-items).
    #[inline]
    pub const fn align(mut self, align: AlignItems) -> Self {
        self.align_items = align;
        self
    }

    /// Sets how free cross-axis space is shared among lines (align-content).
    /// [`AlignContent::Start`] keeps a grid's rows at their own height when
    /// the grid is taller than its content.
    #[inline]
    pub const fn align_content(mut self, align: AlignContent) -> Self {
        self.align_content = align;
        self
    }

    /// Sets this view's own cross-axis alignment in its parent
    /// (align-self), whatever the parent's `align_items`:
    /// [`AlignItems::Stretch`] fills a row's height or a column's width.
    #[inline]
    pub const fn align_self(mut self, align: AlignItems) -> Self {
        self.align_self = Some(align);
        self
    }

    /// Centers children (and direct text on leaf views) on both axes.
    #[inline]
    pub const fn center(mut self) -> Self {
        self.justify_content = JustifyContent::Center;
        self.align_items = AlignItems::Center;
        self
    }

    /// Sets flex grow factor.
    #[inline]
    pub const fn flex_grow(mut self, grow: f32) -> Self {
        self.flex_grow = grow;
        self
    }

    /// Sets flex shrink factor.
    #[inline]
    pub const fn flex_shrink(mut self, shrink: f32) -> Self {
        self.flex_shrink = shrink;
        self
    }

    /// Sets the flex basis in pixels (CSS `flex-basis`).
    ///
    /// The basis is the starting main-axis size before free space is
    /// distributed: width in a row container, height in a column container.
    #[inline]
    pub const fn flex_basis(mut self, px: f32) -> Self {
        self.flex_basis = Dimension::Px(px);
        self
    }

    /// Sets the flex basis as a percentage (0–100) of the parent's main-axis size.
    #[inline]
    pub const fn flex_basis_percent(mut self, percent: f32) -> Self {
        self.flex_basis = Dimension::Percent(percent);
        self
    }

    /// Makes this view flexible with the given grow factor — the CSS `flex: n`
    /// shorthand: grow `factor`, shrink `1`, basis `0`.
    ///
    /// The zero basis is the point: siblings share space in exact proportion
    /// to their factors, ignoring content size. It also lets space freed by a
    /// `max_width`-capped sibling be reabsorbed — with the default auto basis,
    /// that space is simply left dead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Sidebar takes 1 share, content takes 3 — a 25% / 75% split that
    /// // holds at any window width.
    /// let sidebar = View::new().style(Style::new().flex(1.0));
    /// let content = View::new().style(Style::new().flex(3.0));
    /// let split = View::new().style(Style::new().row()).children(vec![sidebar, content]);
    /// ```
    #[inline]
    pub const fn flex(mut self, factor: f32) -> Self {
        self.flex_grow = factor;
        self.flex_shrink = 1.0;
        self.flex_basis = Dimension::Px(0.0);
        self
    }

    /// Sets the gap between children.
    ///
    /// Unset, the gap is [`Space::None`] (0 px, matching CSS flex/grid) so raw
    /// structural containers stay flush; high-level stack layouts supply their
    /// own scale default.
    #[inline]
    pub const fn gap(mut self, gap: Space) -> Self {
        self.gap = Resolved::<Space>::neutral(gap);
        self
    }

    /// Sets the row gap, overriding [`gap`](Self::gap) on that axis.
    ///
    /// Applies between flex lines and grid rows.
    #[inline]
    pub fn row_gap(mut self, gap: Space) -> Self {
        self.insets_mut().row_gap = Some(Resolved::<Space>::neutral(gap));
        self
    }

    /// Sets the column gap, overriding [`gap`](Self::gap) on that axis.
    ///
    /// Applies between flex items and grid columns.
    #[inline]
    pub fn column_gap(mut self, gap: Space) -> Self {
        self.insets_mut().column_gap = Some(Resolved::<Space>::neutral(gap));
        self
    }

    // === Grid Builders ===

    /// Makes this view a grid container (CSS `display: grid`).
    ///
    /// Only needed for grids with purely implicit tracks — the track-list
    /// builders ([`grid_columns`](Self::grid_columns),
    /// [`grid_rows`](Self::grid_rows), [`grid_auto_rows`](Self::grid_auto_rows),
    /// [`grid_auto_columns`](Self::grid_auto_columns),
    /// [`grid_auto_flow`](Self::grid_auto_flow)) switch to grid automatically.
    #[inline]
    pub const fn grid(mut self) -> Self {
        self.display = Display::Grid;
        self
    }

    /// Sets explicit column tracks and makes this view a grid container.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Fixed sidebar + fluid main column:
    /// Style::new().grid_columns([GridTrack::Px(240.0), GridTrack::Fr(1.0)])
    ///
    /// // Responsive card grid — as many ≥280px equal columns as fit:
    /// Style::new().grid_columns([GridTrack::repeat(
    ///     RepeatCount::AutoFill,
    ///     vec![GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0))],
    /// )])
    /// ```
    #[inline]
    pub fn grid_columns(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_style_mut().template_columns = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets explicit row tracks and makes this view a grid container.
    #[inline]
    pub fn grid_rows(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_style_mut().template_rows = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets the sizing of implicit rows created by auto-placement and makes
    /// this view a grid container.
    #[inline]
    pub fn grid_auto_rows(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_style_mut().auto_rows = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets the sizing of implicit columns created by auto-placement and
    /// makes this view a grid container.
    #[inline]
    pub fn grid_auto_columns(mut self, tracks: impl Into<Vec<GridTrack>>) -> Self {
        self.grid_style_mut().auto_columns = tracks.into();
        self.display = Display::Grid;
        self
    }

    /// Sets how auto-placed children flow into tracks and makes this view a
    /// grid container.
    #[inline]
    pub fn grid_auto_flow(mut self, flow: GridAutoFlow) -> Self {
        self.grid_style_mut().auto_flow = flow;
        self.display = Display::Grid;
        self
    }

    /// Sets this view's column placement within its grid **parent**.
    ///
    /// Does not make this view a grid container — the parent decides the
    /// layout algorithm, as in CSS.
    #[inline]
    pub fn grid_column(mut self, placement: GridPlacement) -> Self {
        self.grid_style_mut().column = placement;
        self
    }

    /// Sets this view's row placement within its grid **parent**.
    #[inline]
    pub fn grid_row(mut self, placement: GridPlacement) -> Self {
        self.grid_style_mut().row = placement;
        self
    }

    /// Makes this view span the given number of columns in its grid parent.
    #[inline]
    pub fn grid_column_span(mut self, span: u16) -> Self {
        self.grid_style_mut().column = GridPlacement::Span(span);
        self
    }

    /// Makes this view span the given number of rows in its grid parent.
    #[inline]
    pub fn grid_row_span(mut self, span: u16) -> Self {
        self.grid_style_mut().row = GridPlacement::Span(span);
        self
    }

    /// Sets the layout and text direction for this view subtree.
    ///
    /// Leaving direction unset inherits from the parent (defaulting to
    /// [`ResolvedDirection::Ltr`] at the root).
    #[inline]
    pub const fn direction(mut self, dir: Direction) -> Self {
        self.direction = Some(dir);
        self
    }

    /// Sets uniform margin on all sides.
    #[inline]
    pub const fn margin(mut self, m: f32) -> Self {
        self.margin = [m; 4];
        self.logical_edges.set_margin_symmetric();
        self
    }

    /// Sets individual margin values [top, right, bottom, left].
    #[inline]
    pub const fn margin_edges(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.margin = [top, right, bottom, left];
        self.logical_edges.set_margin_physical_all();
        self
    }

    /// Sets margin using vertical and horizontal values.
    ///
    /// This is a shorthand similar to CSS's two-value margin syntax:
    /// `margin_vh(8.0, 16.0)` is equivalent to `margin_edges(8.0, 16.0, 8.0, 16.0)`.
    ///
    /// # Arguments
    ///
    /// * `vertical` - Top and bottom margin in pixels
    /// * `horizontal` - Left and right margin in pixels
    #[inline]
    pub const fn margin_vh(mut self, vertical: f32, horizontal: f32) -> Self {
        self.margin = [vertical, horizontal, vertical, horizontal];
        self.logical_edges.set_margin_symmetric();
        self
    }

    /// Sets the top margin.
    #[inline]
    pub const fn margin_top(mut self, m: f32) -> Self {
        self.margin[0] = m;
        self
    }

    /// Sets the right margin.
    #[inline]
    pub const fn margin_right(mut self, m: f32) -> Self {
        self.margin[1] = m;
        self.logical_edges.set_margin_right();
        self
    }

    /// Sets the bottom margin.
    #[inline]
    pub const fn margin_bottom(mut self, m: f32) -> Self {
        self.margin[2] = m;
        self
    }

    /// Sets the left margin.
    #[inline]
    pub const fn margin_left(mut self, m: f32) -> Self {
        self.margin[3] = m;
        self.logical_edges.set_margin_left();
        self
    }

    /// Sets the logical inline-start margin (left in LTR, right in RTL).
    #[inline]
    pub const fn margin_inline_start(mut self, m: f32) -> Self {
        self.margin[3] = m;
        self.logical_edges.set_margin_inline_start();
        self
    }

    /// Sets the logical inline-end margin (right in LTR, left in RTL).
    #[inline]
    pub const fn margin_inline_end(mut self, m: f32) -> Self {
        self.margin[1] = m;
        self.logical_edges.set_margin_inline_end();
        self
    }

    /// Sets both logical inline margins (`inline_start` and `inline_end`).
    #[inline]
    pub const fn margin_inline(mut self, m: f32) -> Self {
        self.margin[1] = m;
        self.margin[3] = m;
        self.logical_edges.set_margin_symmetric();
        self
    }

    /// Sets the logical block-start margin (top in horizontal writing modes).
    #[inline]
    pub const fn margin_block_start(mut self, m: f32) -> Self {
        self.margin[0] = m;
        self
    }

    /// Sets the logical block-end margin (bottom in horizontal writing modes).
    #[inline]
    pub const fn margin_block_end(mut self, m: f32) -> Self {
        self.margin[2] = m;
        self
    }

    /// Sets both logical block margins (`block_start` and `block_end`).
    #[inline]
    pub const fn margin_block(mut self, m: f32) -> Self {
        self.margin[0] = m;
        self.margin[2] = m;
        self
    }

    // === Position Builders ===

    /// Sets the position mode.
    #[inline]
    pub const fn position(mut self, position: Position) -> Self {
        self.position = position;
        self
    }

    /// Sets the element to absolute positioning.
    ///
    /// Absolute elements are removed from normal layout flow and positioned
    /// relative to their nearest positioned ancestor. Use `top()`, `right()`,
    /// `bottom()`, `left()` to specify the position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Position a badge in the top-right corner
    /// Style::new()
    ///     .absolute()
    ///     .top(8.0)
    ///     .right(8.0)
    ///     .size(24.0, 24.0)
    /// ```
    #[inline]
    pub const fn absolute(mut self) -> Self {
        self.position = Position::Absolute;
        self
    }

    /// Sets the distance from the top edge in pixels (for absolute positioning).
    #[inline]
    pub fn top(mut self, px: f32) -> Self {
        self.insets_mut().top = Dimension::Px(px);
        self
    }

    /// Sets the distance from the top edge as a percentage of the parent's height.
    #[inline]
    pub fn top_percent(mut self, percent: f32) -> Self {
        self.insets_mut().top = Dimension::Percent(percent);
        self
    }

    /// Sets the distance from the right edge in pixels (for absolute positioning).
    #[inline]
    pub fn right(mut self, px: f32) -> Self {
        let insets = self.insets_mut();
        insets.right = Dimension::Px(px);
        insets.seq.mark_right();
        self
    }

    /// Sets the distance from the right edge as a percentage of the parent's width.
    #[inline]
    pub fn right_percent(mut self, percent: f32) -> Self {
        let insets = self.insets_mut();
        insets.right = Dimension::Percent(percent);
        insets.seq.mark_right();
        self
    }

    /// Sets the distance from the bottom edge in pixels (for absolute positioning).
    #[inline]
    pub fn bottom(mut self, px: f32) -> Self {
        self.insets_mut().bottom = Dimension::Px(px);
        self
    }

    /// Sets the distance from the bottom edge as a percentage of the parent's height.
    #[inline]
    pub fn bottom_percent(mut self, percent: f32) -> Self {
        self.insets_mut().bottom = Dimension::Percent(percent);
        self
    }

    /// Sets the distance from the left edge in pixels (for absolute positioning).
    #[inline]
    pub fn left(mut self, px: f32) -> Self {
        let insets = self.insets_mut();
        insets.left = Dimension::Px(px);
        insets.seq.mark_left();
        self
    }

    /// Sets the distance from the left edge as a percentage of the parent's width.
    #[inline]
    pub fn left_percent(mut self, percent: f32) -> Self {
        let insets = self.insets_mut();
        insets.left = Dimension::Percent(percent);
        insets.seq.mark_left();
        self
    }

    /// Sets the logical inline-start inset in pixels (left in LTR, right in RTL).
    #[inline]
    pub fn inset_inline_start(mut self, px: f32) -> Self {
        let insets = self.insets_mut();
        insets.inline_start = Dimension::Px(px);
        insets.seq.mark_inline_start();
        self
    }

    /// Sets the logical inline-end inset in pixels (right in LTR, left in RTL).
    #[inline]
    pub fn inset_inline_end(mut self, px: f32) -> Self {
        let insets = self.insets_mut();
        insets.inline_end = Dimension::Px(px);
        insets.seq.mark_inline_end();
        self
    }

    /// Sets the logical inline-start inset as a percentage of the parent's width.
    #[inline]
    pub fn inset_inline_start_percent(mut self, percent: f32) -> Self {
        let insets = self.insets_mut();
        insets.inline_start = Dimension::Percent(percent);
        insets.seq.mark_inline_start();
        self
    }

    /// Sets the logical inline-end inset as a percentage of the parent's width.
    #[inline]
    pub fn inset_inline_end_percent(mut self, percent: f32) -> Self {
        let insets = self.insets_mut();
        insets.inline_end = Dimension::Percent(percent);
        insets.seq.mark_inline_end();
        self
    }

    /// Sets the logical block-start inset in pixels (top in horizontal writing modes).
    #[inline]
    pub fn inset_block_start(mut self, px: f32) -> Self {
        self.insets_mut().top = Dimension::Px(px);
        self
    }

    /// Sets the logical block-end inset in pixels (bottom in horizontal writing modes).
    #[inline]
    pub fn inset_block_end(mut self, px: f32) -> Self {
        self.insets_mut().bottom = Dimension::Px(px);
        self
    }

    /// Sets the logical block-start inset as a percentage of the parent's height.
    #[inline]
    pub fn inset_block_start_percent(mut self, percent: f32) -> Self {
        self.insets_mut().top = Dimension::Percent(percent);
        self
    }

    /// Sets the logical block-end inset as a percentage of the parent's height.
    #[inline]
    pub fn inset_block_end_percent(mut self, percent: f32) -> Self {
        self.insets_mut().bottom = Dimension::Percent(percent);
        self
    }

    /// Sets how this container scales and centers each direct child inside its
    /// content box during layout.
    ///
    /// Each child lays out at its own size at the container's origin (without
    /// driving the container's size), and receives a computed scale and
    /// centering offset in the same layout pass. See [`ContentFit`].
    #[inline]
    pub fn content_fit(mut self, fit: ContentFit) -> Self {
        self.insets_mut().content_fit = Some(fit);
        self
    }

    /// Clamps the uniform scale factor produced by [`Self::content_fit`] to
    /// `[min, max]`.
    ///
    /// Useful for zoomable canvases or material previews that should neither
    /// shrink into an unreadable thumbnail nor blow up past a maximum zoom.
    /// Non-finite or negative values sanitize to `0.0` (for `min`) / `f32::MAX`
    /// (for `max`), and inverted ranges clamp cleanly without panicking.
    ///
    /// Under [`ContentFit::ScaleDown`], the effective upper bound is
    /// `max.min(1.0)`.
    #[inline]
    pub fn content_fit_scale_bounds(mut self, min: f32, max: f32) -> Self {
        let min_s = if min.is_finite() { min.max(0.0) } else { 0.0 };
        let max_s = if max.is_finite() {
            max.max(min_s)
        } else {
            f32::MAX
        };
        self.insets_mut().content_fit_scale_bounds = Some((min_s, max_s));
        self
    }

    /// Sets all inset values at once in pixels (for absolute positioning).
    ///
    /// # Arguments
    ///
    /// * `top` - Distance from top edge
    /// * `right` - Distance from right edge
    /// * `bottom` - Distance from bottom edge
    /// * `left` - Distance from left edge
    #[inline]
    pub fn inset(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        let insets = self.insets_mut();
        insets.top = Dimension::Px(top);
        insets.right = Dimension::Px(right);
        insets.bottom = Dimension::Px(bottom);
        insets.left = Dimension::Px(left);
        insets.inline_start = Dimension::Auto;
        insets.inline_end = Dimension::Auto;
        insets.seq.reset_physical_all();
        self
    }
}

#[cfg(test)]
#[path = "../style_tests.rs"]
mod style_tests;
