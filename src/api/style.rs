//! Declarative styling for views.

use crate::api::cursor::CursorStyle;
use crate::api::rotation3d::Rotation3D;
use crate::api::shape::{Shape, StrokePattern};
use crate::api::Color;
use crate::backend::materials::Material;

/// Texture identifier for material system.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextureId(pub u32);

impl TextureId {
    /// No texture (pure vector rendering).
    pub const NONE: Self = Self(0);
}

/// Blend mode for compositing layers.
///
/// Blend modes control how a shape's color combines with the background.
/// These map to wgpu blend states for hardware-accelerated blending.
///
/// # Usage
///
/// Blend modes are applied via [`QuadInstance::blend_mode()`](crate::QuadInstance::blend_mode).
/// Quads with different blend modes must be rendered in separate batches.
///
/// # Example
/// ```ignore
/// // Additive glow effect
/// let glow = QuadInstance::new()
///     .color(1.0, 0.5, 0.0, 0.8)
///     .blend_mode(BlendMode::Additive);
///
/// // Darkening shadow overlay
/// let shadow = QuadInstance::new()
///     .color(0.0, 0.0, 0.0, 0.5)
///     .blend_mode(BlendMode::Multiply);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BlendMode {
    /// Standard alpha blending (src over dst).
    /// Output = src * src_alpha + dst * (1 - src_alpha)
    #[default]
    Normal,

    /// Additive blending for light/glow effects.
    /// Output = src * src_alpha + dst
    /// Colors add together, brightening the result.
    Additive,

    /// Multiplicative blending for shadows/tinting.
    /// Output = src * dst
    /// Colors multiply, darkening the result.
    Multiply,

    /// Screen blending for soft highlights.
    /// Output = 1 - (1 - src) * (1 - dst)
    /// Inverted multiply - lightens without blowing out.
    Screen,
}

impl BlendMode {
    /// Converts to wgpu blend state.
    pub fn to_wgpu_blend_state(&self) -> wgpu::BlendState {
        match self {
            BlendMode::Normal => wgpu::BlendState::ALPHA_BLENDING,
            BlendMode::Additive => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            BlendMode::Multiply => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::DstAlpha,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
            },
            BlendMode::Screen => wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrc,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            },
        }
    }
}

/// Controls how content that overflows a View's bounds is handled.
///
/// This affects how children are rendered when they extend beyond the
/// parent View's boundaries. Used primarily for scroll containers and
/// clipped regions.
///
/// # Example
/// ```ignore
/// // Create a scrollable container that clips overflow
/// View::new()
///     .width(200.0)
///     .height(100.0)
///     .overflow(Overflow::Hidden)
///     .children(vec![
///         // This large child will be clipped to parent bounds
///         View::new().width(400.0).height(200.0)
///     ]);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overflow {
    /// Content that overflows the View bounds is visible (default).
    /// No clipping is applied.
    #[default]
    Visible,
    /// Content that overflows the View bounds is clipped/hidden.
    /// Uses scissor rect for rectangular clipping.
    Hidden,
}

/// Flex direction for layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlexDirection {
    /// Items are placed in a row (left to right).
    #[default]
    Row,
    /// Items are placed in a column (top to bottom).
    Column,
    /// Items are placed in a row, reversed (right to left).
    RowReverse,
    /// Items are placed in a column, reversed (bottom to top).
    ColumnReverse,
}

/// Alignment along the main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JustifyContent {
    /// Items are packed at the start.
    #[default]
    Start,
    /// Items are packed at the end.
    End,
    /// Items are centered.
    Center,
    /// Items are evenly distributed with space between them.
    SpaceBetween,
    /// Items are evenly distributed with space around them.
    SpaceAround,
    /// Items are evenly distributed with equal space.
    SpaceEvenly,
}

/// Alignment along the cross axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlignItems {
    /// Items are stretched to fill the container.
    #[default]
    Stretch,
    /// Items are packed at the start.
    Start,
    /// Items are packed at the end.
    End,
    /// Items are centered.
    Center,
}

/// Dimension value (fixed, percentage, or auto).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Dimension {
    /// Automatic sizing based on content.
    #[default]
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of parent size.
    Percent(f32),
}

impl From<f32> for Dimension {
    /// Converts a float to a pixel dimension.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::Dimension;
    ///
    /// let dim: Dimension = 16.0.into();
    /// assert_eq!(dim, Dimension::Px(16.0));
    /// ```
    fn from(px: f32) -> Self {
        Self::Px(px)
    }
}

/// Position mode for layout.
///
/// Controls how an element is positioned within its parent container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Position {
    /// Element participates in normal flexbox/grid flow (default).
    ///
    /// The element is positioned according to the layout algorithm,
    /// and inset values (`top`, `left`, etc.) are ignored.
    #[default]
    Relative,

    /// Element is removed from normal flow and positioned relative to its
    /// nearest positioned ancestor (or the containing block if none).
    ///
    /// Use `top`, `right`, `bottom`, `left` to specify the position.
    /// The element does not affect the layout of siblings.
    Absolute,
}

/// Partial style that only overrides specific properties.
///
/// Used for hover/focus/selected/pressed/disabled states where you only want
/// to change specific properties, not replace the entire style. Properties
/// set to `None` are not changed; properties set to `Some(value)` override
/// the base style.
///
/// # Examples
///
/// ```ignore
/// use lumina::{StyleOverride, Color};
///
/// // Hover effect: lighten background and add outline
/// let hover = StyleOverride::new()
///     .background(Color::from_hex(0x60A5FA))
///     .outline(2.0, Color::from_hex(0x93C5FD));
///
/// // Pressed effect: darken and scale down slightly
/// let pressed = StyleOverride::new()
///     .background(Color::from_hex(0x2563EB))
///     .scale(0.98);
///
/// // Disabled effect: reduce opacity
/// let disabled = StyleOverride::new()
///     .opacity(0.5);
/// ```
#[derive(Debug, Clone, Default)]
pub struct StyleOverride {
    // === Visual Properties ===

    /// Background color override.
    pub background: Option<Color>,
    /// Border width override in pixels.
    pub border_width: Option<f32>,
    /// Border color override.
    pub border_color: Option<Color>,
    /// Shadow blur radius override.
    pub shadow_softness: Option<f32>,
    /// Shadow color override.
    pub shadow_color: Option<Color>,
    /// Shadow offset override [x, y].
    pub shadow_offset: Option<[f32; 2]>,
    /// Corner radii override [top-left, top-right, bottom-right, bottom-left].
    pub corner_radii: Option<[f32; 4]>,

    // === Transform Properties ===

    /// 3D scale override [x, y, z].
    pub scale_3d: Option<[f32; 3]>,
    /// 2D rotation override in radians.
    pub rotation: Option<f32>,
    /// Horizontal skew override.
    pub skew_x: Option<f32>,
    /// Translation offset override [x, y] in pixels.
    /// Useful for hover "lift" or press "push" effects.
    pub translation: Option<[f32; 2]>,

    // === Text Properties ===

    /// Text color override for this view's text content.
    pub text_color: Option<Color>,

    // === Color Adjustment Properties ===

    /// Brightness adjustment (-1.0 to 1.0).
    /// Positive values lighten, negative values darken.
    /// Applied to background color. 0.0 = no change.
    pub brightness: Option<f32>,
    /// Saturation adjustment (0.0 to 1.0+).
    /// 0.0 = grayscale, 1.0 = normal, >1.0 = oversaturated.
    /// Applied to background color.
    pub saturation: Option<f32>,

    // === Opacity ===

    /// Opacity multiplier (0.0 = transparent, 1.0 = opaque).
    /// Applied to the background color's alpha.
    pub opacity: Option<f32>,

    // === Outline (Focus Ring) Properties ===

    /// Outline width in pixels (for focus rings).
    pub outline_width: Option<f32>,
    /// Outline color.
    pub outline_color: Option<Color>,
    /// Gap between element border and outline.
    pub outline_offset: Option<f32>,
}

impl StyleOverride {
    /// Creates a new empty style override.
    #[inline]
    pub const fn new() -> Self {
        Self {
            background: None,
            border_width: None,
            border_color: None,
            shadow_softness: None,
            shadow_color: None,
            shadow_offset: None,
            corner_radii: None,
            scale_3d: None,
            rotation: None,
            skew_x: None,
            translation: None,
            text_color: None,
            brightness: None,
            saturation: None,
            opacity: None,
            outline_width: None,
            outline_color: None,
            outline_offset: None,
        }
    }

    /// Sets the background color override.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = Some(color);
        self
    }

    /// Sets the border override.
    #[inline]
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        self.border_width = Some(width);
        self.border_color = Some(color);
        self
    }

    /// Sets the border width override.
    #[inline]
    pub const fn border_width(mut self, width: f32) -> Self {
        self.border_width = Some(width);
        self
    }

    /// Sets the border color override.
    #[inline]
    pub const fn border_color(mut self, color: Color) -> Self {
        self.border_color = Some(color);
        self
    }

    /// Sets the shadow override.
    #[inline]
    pub const fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadow_softness = Some(softness);
        self.shadow_color = Some(color);
        self.shadow_offset = Some(offset);
        self
    }

    /// Sets the shadow softness override.
    #[inline]
    pub const fn shadow_softness(mut self, softness: f32) -> Self {
        self.shadow_softness = Some(softness);
        self
    }

    /// Sets the shadow color override.
    #[inline]
    pub const fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Sets the shadow offset override.
    #[inline]
    pub const fn shadow_offset(mut self, offset: [f32; 2]) -> Self {
        self.shadow_offset = Some(offset);
        self
    }

    /// Sets the corner radii override.
    #[inline]
    pub const fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = Some(radii);
        self
    }

    /// Sets uniform corner radius override.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = Some([radius; 4]);
        self
    }

    /// Sets uniform 3D scale override.
    #[inline]
    pub const fn scale(mut self, scale: f32) -> Self {
        self.scale_3d = Some([scale, scale, scale]);
        self
    }

    /// Sets 3D scale override.
    #[inline]
    pub const fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.scale_3d = Some([x, y, z]);
        self
    }

    /// Sets rotation override in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.rotation = Some(radians);
        self
    }

    /// Sets rotation override in degrees.
    #[inline]
    pub fn rotation_degrees(mut self, degrees: f32) -> Self {
        self.rotation = Some(degrees * std::f32::consts::PI / 180.0);
        self
    }

    /// Sets horizontal skew override.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = Some(skew_x);
        self
    }

    /// Sets translation offset override.
    ///
    /// Translation shifts the rendered element without affecting layout.
    /// Useful for hover "lift" or press "push" effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lift element up on hover
    /// StyleOverride::new().translation(0.0, -4.0)
    /// ```
    #[inline]
    pub const fn translation(mut self, x: f32, y: f32) -> Self {
        self.translation = Some([x, y]);
        self
    }

    /// Sets text color override.
    ///
    /// Changes the text color for this view's text content during
    /// interactive states.
    #[inline]
    pub const fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Sets brightness adjustment.
    ///
    /// Adjusts the brightness of the background color.
    /// - Positive values (0.0 to 1.0) lighten the color
    /// - Negative values (-1.0 to 0.0) darken the color
    /// - 0.0 = no change
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lighten on hover
    /// StyleOverride::new().brightness(0.1)
    ///
    /// // Darken on press
    /// StyleOverride::new().brightness(-0.1)
    /// ```
    #[inline]
    pub const fn brightness(mut self, brightness: f32) -> Self {
        self.brightness = Some(brightness);
        self
    }

    /// Sets saturation adjustment.
    ///
    /// Adjusts the saturation of the background color.
    /// - 0.0 = grayscale
    /// - 1.0 = normal saturation
    /// - >1.0 = oversaturated
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Desaturate on disabled
    /// StyleOverride::new().saturation(0.3)
    /// ```
    #[inline]
    pub const fn saturation(mut self, saturation: f32) -> Self {
        self.saturation = Some(saturation);
        self
    }

    /// Sets opacity override.
    ///
    /// This multiplies with the background color's alpha. A value of 0.5
    /// makes the element 50% transparent.
    #[inline]
    pub const fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = Some(opacity);
        self
    }

    /// Sets the outline (focus ring) properties.
    ///
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    #[inline]
    pub const fn outline(mut self, width: f32, color: Color) -> Self {
        self.outline_width = Some(width);
        self.outline_color = Some(color);
        self
    }

    /// Sets the outline width override.
    #[inline]
    pub const fn outline_width(mut self, width: f32) -> Self {
        self.outline_width = Some(width);
        self
    }

    /// Sets the outline color override.
    #[inline]
    pub const fn outline_color(mut self, color: Color) -> Self {
        self.outline_color = Some(color);
        self
    }

    /// Sets the gap between element border and outline.
    #[inline]
    pub const fn outline_offset(mut self, offset: f32) -> Self {
        self.outline_offset = Some(offset);
        self
    }

    /// Returns whether any property is set.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.background.is_none()
            && self.border_width.is_none()
            && self.border_color.is_none()
            && self.shadow_softness.is_none()
            && self.shadow_color.is_none()
            && self.shadow_offset.is_none()
            && self.corner_radii.is_none()
            && self.scale_3d.is_none()
            && self.rotation.is_none()
            && self.skew_x.is_none()
            && self.translation.is_none()
            && self.text_color.is_none()
            && self.brightness.is_none()
            && self.saturation.is_none()
            && self.opacity.is_none()
            && self.outline_width.is_none()
            && self.outline_color.is_none()
            && self.outline_offset.is_none()
    }
}

/// Style properties for a view.
///
/// Uses a builder pattern for ergonomic styling:
/// ```ignore
/// Style::new()
///     .background(Color::WHITE)
///     .corner_radius(8.0)
///     .padding(16.0)
///     .skew(0.2)
///     .grunge_texture(TextureId(1), 0.3)
/// ```
#[derive(Debug, Clone, Default)]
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
    /// Flex direction for children.
    pub flex_direction: FlexDirection,
    /// Main axis alignment.
    pub justify_content: JustifyContent,
    /// Cross axis alignment.
    pub align_items: AlignItems,
    /// Flex grow factor.
    pub flex_grow: f32,
    /// Flex shrink factor.
    pub flex_shrink: f32,
    /// Gap between children in pixels.
    pub gap: f32,

    /// Margin around the element.
    ///
    /// # Layout Behavior
    ///
    /// Margin values are passed to Taffy for flexbox/grid layout. In flexbox,
    /// margin creates space between this element and its siblings or parent edges.
    ///
    /// # Inspector Visualization
    ///
    /// The visual inspector displays margin as a colored box around the element.
    /// This visualization assumes margin represents actual spacing, not positioning.
    ///
    /// # Recommended Patterns
    ///
    /// - **Centering**: Use `justify_content` and `align_items` on parent
    /// - **Sibling spacing**: Use `gap` on parent
    /// - **Internal spacing**: Use `padding`
    /// - **Specific coordinates**: Use `position: Position::Absolute` with `top`/`left`/etc.
    ///
    /// # Format
    ///
    /// `[top, right, bottom, left]` in pixels.
    pub margin: [f32; 4],

    // === Position Properties ===

    /// Position mode for this element.
    ///
    /// - `Relative` (default): Element participates in normal layout flow.
    /// - `Absolute`: Element is removed from flow and positioned via inset properties.
    ///
    /// See [`Position`] for details.
    pub position: Position,

    /// Distance from the top edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    pub inset_top: Option<f32>,

    /// Distance from the right edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    pub inset_right: Option<f32>,

    /// Distance from the bottom edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    pub inset_bottom: Option<f32>,

    /// Distance from the left edge of the positioned ancestor.
    ///
    /// Only applies when `position` is `Absolute`. Ignored for `Relative`.
    pub inset_left: Option<f32>,

    // === Visual Properties ===

    /// Shape primitive for this element.
    ///
    /// By default, elements are rounded rectangles (`Shape::RoundedRect`).
    /// Use `Shape::Ellipse` for circles/ovals, `Shape::Line` for separators,
    /// or `Shape::Polygon` (via constructors like `Shape::triangle()`) for
    /// custom shapes.
    pub shape: Shape,

    /// Stroke pattern for dashed/dotted lines and borders.
    ///
    /// Applies to `Shape::Line` fill and to borders on any shape.
    pub stroke_pattern: StrokePattern,

    /// Background color
    pub background: Color,
    /// Corner radii [top-left, top-right, bottom-right, bottom-left]
    pub corner_radii: [f32; 4],
    /// Border width in pixels
    pub border_width: f32,
    /// Border color
    pub border_color: Color,
    /// Shadow softness (blur radius)
    pub shadow_softness: f32,
    /// Shadow color
    pub shadow_color: Color,
    /// Shadow offset [x, y]
    pub shadow_offset: [f32; 2],

    /// Padding inside the element.
    ///
    /// # Layout Behavior
    ///
    /// Padding creates space between the element's border and its content/children.
    /// In flexbox, this affects where children are positioned within the element.
    ///
    /// # Inspector Visualization
    ///
    /// The visual inspector displays padding as a colored box inside the element's
    /// border, representing the space between the border and content.
    ///
    /// # Format
    ///
    /// `[top, right, bottom, left]` in pixels.
    pub padding: [f32; 4],

    /// Controls how content that overflows this View's bounds is handled.
    ///
    /// - `Visible` (default): Children extending beyond bounds are fully rendered
    /// - `Hidden`: Children are clipped to this View's bounds (enables scroll containers)
    pub overflow: Overflow,

    /// Whether to apply backdrop blur effect
    pub backdrop: bool,
    /// Backdrop blur amount
    pub backdrop_blur: f32,

    // === Transform Properties ===

    /// Z-index for depth ordering. Higher values render on top.
    /// Used by painter's algorithm to sort quads before rendering.
    /// Default is 0.0. Siblings with equal z_index maintain tree order.
    pub z_index: f32,

    /// Horizontal skew/shear factor for slanted geometry.
    /// Positive values slant right, negative slant left.
    pub skew_x: f32,
    /// Rotation angle in radians around the transform origin (2D rotation).
    pub rotation: f32,
    /// Transform origin as normalized coordinates [x, y] where (0,0) is top-left
    /// and (1,1) is bottom-right. Default is [0.5, 0.5] (center).
    /// Transforms (rotation, skew) are applied around this point.
    pub transform_origin: [f32; 2],
    /// Translation offset [x, y] in pixels.
    /// Applied after layout, useful for hover "lift" or press "push" effects.
    pub translation: [f32; 2],

    // === Text Properties ===

    /// Default text color for this view's text content.
    /// When set, overrides TextContent.color during rendering.
    /// Useful for hover/pressed states that change text color.
    pub text_color: Option<Color>,

    // === 3D Transform Properties ===

    /// 3D rotation using axis-angle, euler, or quaternion representation.
    /// When set, overrides the 2D `rotation` field.
    pub rotation_3d: Rotation3D,
    /// 3D scale factors [x, y, z]. Default is [1.0, 1.0, 1.0].
    pub scale_3d: [f32; 3],
    /// Z component of transform origin. Combined with transform_origin [x, y]
    /// to form a 3D origin point. Default is 0.5 (center).
    pub transform_origin_z: f32,

    // === Material Reference ===

    /// Material ID for shared effects (border, shadow, gradient, texture, backdrop).
    /// 0 = no material (effects come from Style properties instead).
    /// Non-zero values reference materials in a MaterialBuffer.
    pub material_id: u32,

    /// Inline material for advanced effects (displacement, specular, inset, etc.).
    ///
    /// When set, this material is auto-registered during quad conversion. This enables
    /// the high-level View/Style API to use optical materials without manual pre-registration.
    ///
    /// Takes precedence over `material_id` and Style effect properties.
    pub inline_material: Option<Material>,

    // === Gradient Properties ===

    /// Gradient start color. When gradient is enabled, this replaces the solid background.
    pub gradient_start: Color,
    /// Gradient end color.
    pub gradient_end: Color,
    /// Gradient angle in radians. 0 = left-to-right, PI/2 = top-to-bottom.
    pub gradient_angle: f32,
    /// Whether gradient is enabled. When false, uses solid background color.
    pub gradient_enabled: bool,
    /// Advanced gradient ID into GradientBuffer.
    ///
    /// When non-zero, overrides the simple 2-color gradient with a multi-stop
    /// gradient from the GradientBuffer. Supports:
    /// - Up to 8 color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    pub advanced_gradient_id: u32,

    // === Material Properties ===

    /// Texture to blend with the background color.
    pub texture: TextureId,
    /// Blend factor between vector color and texture (0.0 = pure color, 1.0 = pure texture).
    pub texture_mix: f32,
    /// Texture tiling scale [x, y]. Default is [1.0, 1.0].
    pub texture_scale: [f32; 2],
    /// Texture array layer index for use with [`TextureArray`].
    ///
    /// When using a texture array (multiple same-sized textures packed into layers),
    /// this specifies which layer to sample. Default is 0.
    ///
    /// This field is ignored when using regular textures (non-array).
    pub texture_layer: u32,

    // === Distortion Properties ===

    /// SDF distortion strength for wobbly/hand-painted edges.
    /// 0.0 = crisp edges, higher values = more organic wobble.
    pub distortion: f32,

    // === Interaction Properties ===

    /// Cursor style when hovering over this view.
    /// The application event loop should call `window.set_cursor()` based on
    /// the hovered view's cursor style.
    pub cursor: CursorStyle,

    // === Outline Properties (Focus Rings) ===

    /// Outline width in pixels (for focus rings).
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    pub outline_width: f32,
    /// Outline color.
    pub outline_color: Color,
    /// Gap between element border and outline.
    pub outline_offset: f32,
}

impl Style {
    /// Creates a new empty style.
    #[inline]
    pub const fn new() -> Self {
        Self {
            // Layout defaults
            width: Dimension::Auto,
            height: Dimension::Auto,
            min_width: Dimension::Auto,
            min_height: Dimension::Auto,
            max_width: Dimension::Auto,
            max_height: Dimension::Auto,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            gap: 0.0,
            margin: [0.0; 4],
            // Position defaults
            position: Position::Relative,
            inset_top: None,
            inset_right: None,
            inset_bottom: None,
            inset_left: None,
            // Visual defaults
            shape: Shape::RoundedRect,
            stroke_pattern: StrokePattern::SOLID,
            background: Color::TRANSPARENT,
            corner_radii: [0.0; 4],
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
            shadow_softness: 0.0,
            shadow_color: Color::TRANSPARENT,
            shadow_offset: [0.0, 0.0],
            padding: [0.0; 4],
            overflow: Overflow::Visible,
            backdrop: false,
            backdrop_blur: 0.0,
            // Transform defaults
            z_index: 0.0,
            skew_x: 0.0,
            rotation: 0.0,
            transform_origin: [0.5, 0.5], // Center by default
            translation: [0.0, 0.0],
            // Text defaults
            text_color: None,
            // 3D transform defaults
            rotation_3d: Rotation3D::None,
            scale_3d: [1.0, 1.0, 1.0],
            transform_origin_z: 0.5,
            // Material defaults
            material_id: 0,
            inline_material: None,
            // Gradient defaults
            gradient_start: Color::TRANSPARENT,
            gradient_end: Color::TRANSPARENT,
            gradient_angle: 0.0,
            gradient_enabled: false,
            advanced_gradient_id: 0,
            // Material defaults
            texture: TextureId::NONE,
            texture_mix: 0.0,
            texture_scale: [1.0, 1.0],
            texture_layer: 0,
            // Distortion default
            distortion: 0.0,
            // Interaction defaults
            cursor: CursorStyle::Default,
            // Outline defaults
            outline_width: 0.0,
            outline_color: Color::TRANSPARENT,
            outline_offset: 2.0, // 2px gap by default
        }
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
    #[inline]
    pub const fn width_percent(mut self, percent: f32) -> Self {
        self.width = Dimension::Percent(percent);
        self
    }

    /// Sets height as percentage of parent.
    #[inline]
    pub const fn height_percent(mut self, percent: f32) -> Self {
        self.height = Dimension::Percent(percent);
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

    /// Centers children on both axes.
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

    /// Sets gap between children in pixels.
    #[inline]
    pub const fn gap(mut self, px: f32) -> Self {
        self.gap = px;
        self
    }

    /// Sets uniform margin on all sides.
    #[inline]
    pub const fn margin(mut self, m: f32) -> Self {
        self.margin = [m; 4];
        self
    }

    /// Sets individual margin values [top, right, bottom, left].
    #[inline]
    pub const fn margin_edges(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.margin = [top, right, bottom, left];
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

    /// Sets the distance from the top edge (for absolute positioning).
    #[inline]
    pub const fn top(mut self, px: f32) -> Self {
        self.inset_top = Some(px);
        self
    }

    /// Sets the distance from the right edge (for absolute positioning).
    #[inline]
    pub const fn right(mut self, px: f32) -> Self {
        self.inset_right = Some(px);
        self
    }

    /// Sets the distance from the bottom edge (for absolute positioning).
    #[inline]
    pub const fn bottom(mut self, px: f32) -> Self {
        self.inset_bottom = Some(px);
        self
    }

    /// Sets the distance from the left edge (for absolute positioning).
    #[inline]
    pub const fn left(mut self, px: f32) -> Self {
        self.inset_left = Some(px);
        self
    }

    /// Sets all inset values at once (for absolute positioning).
    ///
    /// # Arguments
    ///
    /// * `top` - Distance from top edge
    /// * `right` - Distance from right edge
    /// * `bottom` - Distance from bottom edge
    /// * `left` - Distance from left edge
    #[inline]
    pub const fn inset(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.inset_top = Some(top);
        self.inset_right = Some(right);
        self.inset_bottom = Some(bottom);
        self.inset_left = Some(left);
        self
    }

    // === Visual Builders ===

    /// Sets the shape primitive for this element.
    ///
    /// By default, elements are rounded rectangles. Use this to render
    /// triangles, ellipses, polygons, callouts, or stars instead.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, TriangleDirection};
    ///
    /// // Dropdown indicator triangle
    /// Style::new()
    ///     .shape(Shape::triangle(TriangleDirection::Down))
    ///     .size(12.0, 8.0)
    ///     .background(Color::GRAY);
    ///
    /// // Circular avatar
    /// Style::new()
    ///     .shape(Shape::Ellipse)
    ///     .size(48.0, 48.0)
    ///     .background(Color::BLUE);
    ///
    /// // Hexagonal button
    /// Style::new()
    ///     .shape(Shape::hexagon())
    ///     .size(80.0, 80.0);
    /// ```
    #[inline]
    pub const fn shape(mut self, shape: Shape) -> Self {
        self.shape = shape;
        self
    }

    /// Sets shape to an ellipse/circle.
    ///
    /// Convenience method equivalent to `.shape(Shape::Ellipse)`.
    /// A square element produces a perfect circle.
    #[inline]
    pub const fn ellipse(mut self) -> Self {
        self.shape = Shape::Ellipse;
        self
    }

    /// Sets the stroke pattern for dashed/dotted lines and borders.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Shape, StrokePattern, Color};
    ///
    /// // Dashed separator line
    /// Style::new()
    ///     .shape(Shape::line_horizontal())
    ///     .size(200.0, 1.0)
    ///     .stroke_pattern(StrokePattern::dashed(8.0, 4.0))
    ///     .background(Color::GRAY);
    ///
    /// // Dotted focus indicator
    /// Style::new()
    ///     .border(1.0, Color::BLUE)
    ///     .stroke_pattern(StrokePattern::dotted(2.0));
    ///
    /// // Animated "marching ants" selection
    /// Style::new()
    ///     .border(1.0, Color::BLACK)
    ///     .stroke_pattern(StrokePattern::dashed(4.0, 4.0).with_offset(time * 30.0));
    /// ```
    #[inline]
    pub const fn stroke_pattern(mut self, pattern: StrokePattern) -> Self {
        self.stroke_pattern = pattern;
        self
    }

    /// Sets the background color.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    /// Sets uniform corner radius for all corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = [radius; 4];
        self
    }

    /// Sets individual corner radii.
    #[inline]
    pub const fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = radii;
        self
    }

    /// Sets the border.
    #[inline]
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        self.border_width = width;
        self.border_color = color;
        self
    }

    /// Sets the drop shadow.
    #[inline]
    pub const fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadow_softness = softness;
        self.shadow_color = color;
        self.shadow_offset = offset;
        self
    }

    /// Sets uniform padding on all sides.
    #[inline]
    pub const fn padding(mut self, p: f32) -> Self {
        self.padding = [p; 4];
        self
    }

    /// Sets individual padding values [top, right, bottom, left].
    #[inline]
    pub const fn padding_edges(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        self.padding = [top, right, bottom, left];
        self
    }

    /// Sets padding using vertical and horizontal values.
    ///
    /// This is a shorthand similar to CSS's two-value padding syntax:
    /// `padding_vh(8.0, 16.0)` is equivalent to `padding_edges(8.0, 16.0, 8.0, 16.0)`.
    ///
    /// # Arguments
    ///
    /// * `vertical` - Top and bottom padding in pixels
    /// * `horizontal` - Left and right padding in pixels
    #[inline]
    pub const fn padding_vh(mut self, vertical: f32, horizontal: f32) -> Self {
        self.padding = [vertical, horizontal, vertical, horizontal];
        self
    }

    /// Sets overflow handling for child content.
    ///
    /// Controls whether children that extend beyond this View's bounds are visible
    /// or clipped. Essential for scroll containers and fixed-size panels.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Create a clipped container (for scrollable content)
    /// Style::new()
    ///     .width(300.0)
    ///     .height(200.0)
    ///     .overflow(Overflow::Hidden);
    ///
    /// // Allow content to overflow (default behavior)
    /// Style::new()
    ///     .overflow(Overflow::Visible);
    /// ```
    #[inline]
    pub const fn overflow(mut self, overflow: Overflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enables backdrop blur effect with the specified blur amount.
    ///
    /// This applies a blur to content behind this element, similar to
    /// CSS `backdrop-filter: blur()`.
    #[inline]
    pub const fn backdrop(mut self, blur: f32) -> Self {
        self.backdrop = true;
        self.backdrop_blur = blur;
        self
    }

    // === Transform Builders ===

    /// Sets the z-index for depth ordering.
    ///
    /// Higher z-index values render on top of lower values. Elements with
    /// equal z-index maintain their tree order (later siblings on top).
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Popup overlay that renders above other content
    /// Style::new()
    ///     .z_index(100.0)
    ///     .background(Color::WHITE);
    ///
    /// // Background element
    /// Style::new()
    ///     .z_index(-1.0)
    ///     .background(Color::GRAY);
    /// ```
    #[inline]
    pub const fn z_index(mut self, z: f32) -> Self {
        self.z_index = z;
        self
    }

    /// Sets horizontal skew/shear for slanted geometry.
    ///
    /// Positive values slant the shape to the right, negative to the left.
    /// A value of 0.3 creates a noticeable slant effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = skew_x;
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub const fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets rotation angle in degrees.
    #[inline]
    pub fn rotate_degrees(mut self, degrees: f32) -> Self {
        self.rotation = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets both skew and rotation for complex transforms.
    #[inline]
    pub const fn transform(mut self, skew_x: f32, rotation: f32) -> Self {
        self.skew_x = skew_x;
        self.rotation = rotation;
        self
    }

    /// Sets the transform origin as normalized coordinates.
    ///
    /// The origin determines the pivot point for rotation and skew transforms.
    /// Coordinates are normalized where (0,0) is top-left and (1,1) is bottom-right.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal position (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 0.5 = center, 1.0 = bottom)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Rotate around top-left corner (expanding menu effect)
    /// Style::new()
    ///     .transform_origin(0.0, 0.0)
    ///     .rotate_degrees(15.0);
    ///
    /// // Rotate around bottom-center (pendulum effect)
    /// Style::new()
    ///     .transform_origin(0.5, 1.0)
    ///     .rotate_degrees(10.0);
    /// ```
    #[inline]
    pub const fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.transform_origin = [x, y];
        self
    }

    /// Sets translation offset in pixels.
    ///
    /// Translation is applied after layout, shifting the rendered element
    /// without affecting layout. Useful for hover "lift" or press "push" effects.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Lift element up on hover
    /// StyleOverride::new().translation(0.0, -4.0)
    ///
    /// // Push element down on press
    /// StyleOverride::new().translation(0.0, 2.0)
    /// ```
    #[inline]
    pub const fn translation(mut self, x: f32, y: f32) -> Self {
        self.translation = [x, y];
        self
    }

    /// Sets the default text color for this view's text content.
    ///
    /// When set, this overrides the TextContent.color during rendering.
    /// Useful for interactive states that need to change text color on
    /// hover, press, or disabled states.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Change text to white on hover
    /// StyleOverride::new()
    ///     .background(Color::from_hex(0x3B82F6))
    ///     .text_color(Color::WHITE)
    /// ```
    #[inline]
    pub const fn text_color(mut self, color: Color) -> Self {
        self.text_color = Some(color);
        self
    }

    // === 3D Transform Builders ===

    /// Sets 3D rotation using the Rotation3D type.
    ///
    /// When set, this takes precedence over the 2D `rotation` field.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use lumina::{Style, Rotation3D};
    ///
    /// // Card flip animation around Y axis
    /// Style::new()
    ///     .rotation_3d(Rotation3D::rotate_y(45.0));
    ///
    /// // Tilted panel
    /// Style::new()
    ///     .rotation_3d(Rotation3D::euler(15.0, 30.0, 0.0));
    /// ```
    #[inline]
    pub const fn rotation_3d(mut self, rotation: Rotation3D) -> Self {
        self.rotation_3d = rotation;
        self
    }

    /// Sets 3D rotation around the Y axis (yaw).
    ///
    /// Convenience method for the common card flip pattern.
    #[inline]
    pub fn rotate_y(mut self, degrees: f32) -> Self {
        self.rotation_3d = Rotation3D::rotate_y(degrees);
        self
    }

    /// Sets 3D rotation around the X axis (pitch).
    ///
    /// Tilts the element forward or backward.
    #[inline]
    pub fn rotate_x(mut self, degrees: f32) -> Self {
        self.rotation_3d = Rotation3D::rotate_x(degrees);
        self
    }

    /// Sets 3D scale factors.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal scale (1.0 = normal)
    /// * `y` - Vertical scale (1.0 = normal)
    /// * `z` - Depth scale (1.0 = normal, affects 3D rotations)
    #[inline]
    pub const fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.scale_3d = [x, y, z];
        self
    }

    /// Sets uniform 3D scale.
    #[inline]
    pub const fn scale_uniform(mut self, scale: f32) -> Self {
        self.scale_3d = [scale, scale, scale];
        self
    }

    /// Sets the 3D transform origin.
    ///
    /// Combines X, Y, and Z components for the pivot point of 3D transforms.
    #[inline]
    pub const fn transform_origin_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.transform_origin = [x, y];
        self.transform_origin_z = z;
        self
    }

    /// Sets the material ID for shared effects.
    ///
    /// Materials allow multiple elements to share the same visual effects
    /// (border, shadow, gradient, texture, backdrop blur) without duplicating
    /// the data for each quad.
    ///
    /// # Arguments
    ///
    /// * `id` - Material ID from a MaterialBuffer. 0 = no material.
    #[inline]
    pub const fn material(mut self, id: u32) -> Self {
        self.material_id = id;
        self
    }

    /// Sets an inline material for advanced optical effects.
    ///
    /// This method allows using [`Material`] features (displacement, specular,
    /// inset shadows, dynamic lighting) directly in the View/Style API without
    /// manual pre-registration.
    ///
    /// The material is automatically registered with the compositor during
    /// quad conversion.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, Material, SurfaceEffect, Color};
    ///
    /// // Glass panel with shimmer effect
    /// Style::new()
    ///     .background(Color::WHITE.with_alpha(0.2))
    ///     .corner_radius(12.0)
    ///     .with_material(
    ///         Material::new()
    ///             .surface_effect(SurfaceEffect::Shimmer, 0.1)
    ///             .specular(0.4, 16.0)
    ///     );
    ///
    /// // Force field button
    /// Style::new()
    ///     .with_material(Material::energy_field());
    /// ```
    #[inline]
    pub fn with_material(mut self, material: Material) -> Self {
        self.inline_material = Some(material);
        self
    }

    // === Gradient Builders ===

    /// Sets a linear gradient background.
    ///
    /// When enabled, the gradient replaces the solid background color. The gradient
    /// interpolates linearly between the start and end colors.
    ///
    /// # Arguments
    ///
    /// * `start` - Starting color of the gradient
    /// * `end` - Ending color of the gradient
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Red to blue horizontal gradient
    /// Style::new()
    ///     .gradient(Color::RED, Color::BLUE);
    ///
    /// // Sunset gradient at 45 degrees
    /// Style::new()
    ///     .gradient(Color::from_rgb(1.0, 0.6, 0.2), Color::from_rgb(0.8, 0.2, 0.4))
    ///     .gradient_angle_degrees(45.0);
    /// ```
    #[inline]
    pub const fn gradient(mut self, start: Color, end: Color) -> Self {
        self.gradient_start = start;
        self.gradient_end = end;
        self.gradient_enabled = true;
        self
    }

    /// Sets the gradient angle in radians.
    ///
    /// - 0.0: Left to right
    /// - PI/2: Top to bottom
    /// - PI: Right to left
    /// - 3*PI/2: Bottom to top
    #[inline]
    pub const fn gradient_angle(mut self, radians: f32) -> Self {
        self.gradient_angle = radians;
        self
    }

    /// Sets the gradient angle in degrees.
    ///
    /// - 0: Left to right
    /// - 90: Top to bottom
    /// - 180: Right to left
    /// - 270: Bottom to top
    #[inline]
    pub fn gradient_angle_degrees(mut self, degrees: f32) -> Self {
        self.gradient_angle = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Disables the gradient, reverting to solid background color.
    #[inline]
    pub const fn no_gradient(mut self) -> Self {
        self.gradient_enabled = false;
        self
    }

    /// Sets an advanced multi-stop gradient from a GradientBuffer.
    ///
    /// Advanced gradients support:
    /// - Up to 8 color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    /// - Per-stop easing
    ///
    /// # Arguments
    ///
    /// * `gradient_id` - ID returned by [`GradientBuffer::add()`](crate::GradientBuffer::add)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Style, Color};
    ///
    /// // Create a sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::from_hex("#FF6B6B"), 0.0)
    ///     .stop(Color::from_hex("#FFE66D"), 0.5)
    ///     .stop(Color::from_hex("#845EC2"), 1.0)
    ///     .oklab()
    ///     .build();
    ///
    /// // Add to gradient buffer and use in style
    /// let gradient_id = compositor.gradients_mut()
    ///     .expect("compositor initialized")
    ///     .add(sunset);
    ///
    /// Style::new()
    ///     .advanced_gradient(gradient_id)
    ///     .corner_radius(12.0)
    /// ```
    #[inline]
    pub const fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        self.advanced_gradient_id = gradient_id;
        self.gradient_enabled = true; // Enable gradient path
        self
    }

    // === Material Builders ===

    /// Applies a texture overlay with the specified blend factor.
    ///
    /// - `texture`: The texture to apply
    /// - `mix`: Blend factor (0.0 = pure color, 1.0 = pure texture)
    #[inline]
    pub const fn texture(mut self, texture: TextureId, mix: f32) -> Self {
        self.texture = texture;
        self.texture_mix = mix;
        self
    }

    /// Applies a grunge/overlay texture with partial opacity.
    ///
    /// This is optimized for textures with alpha channels that act as masks.
    /// The texture's alpha modulates the final opacity for worn/damaged effects.
    #[inline]
    pub const fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.texture = texture;
        self.texture_mix = intensity;
        self
    }

    /// Sets texture tiling scale.
    ///
    /// Values > 1.0 tile the texture, values < 1.0 stretch it.
    #[inline]
    pub const fn texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.texture_scale = [scale_x, scale_y];
        self
    }

    /// Sets uniform texture tiling scale.
    #[inline]
    pub const fn texture_tile(mut self, scale: f32) -> Self {
        self.texture_scale = [scale, scale];
        self
    }

    /// Sets the texture array layer index.
    ///
    /// When using [`TextureArray`] for batched rendering of many same-sized textures,
    /// this specifies which layer (texture) to sample.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create array for icons
    /// let icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
    /// let sword_layer = icons.add(&queue, &sword_pixels)?;
    /// let shield_layer = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Use layers in quads
    /// let sword_quad = Quad::new()
    ///     .with_texture_layer(sword_layer, 1.0);
    /// ```
    #[inline]
    pub const fn texture_layer(mut self, layer: u32) -> Self {
        self.texture_layer = layer;
        self
    }

    // === Distortion Builders ===

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// - 0.0: Crisp, mathematically perfect edges
    /// - 0.5-2.0: Subtle organic wobble
    /// - 3.0+: Pronounced hand-drawn effect
    #[inline]
    pub const fn distortion(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }

    /// Alias for distortion - creates hand-painted edge effect.
    #[inline]
    pub const fn wobbly_edges(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }

    // === Interaction Builders ===

    /// Sets the cursor style when hovering over this view.
    ///
    /// The cursor changes when the pointer hovers over a view, providing
    /// visual feedback about interactive elements.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Clickable button
    /// Style::new()
    ///     .cursor(CursorStyle::Pointer)
    ///     .background(Color::BLUE);
    ///
    /// // Text input field
    /// Style::new()
    ///     .cursor(CursorStyle::Text);
    ///
    /// // Resize handle
    /// Style::new()
    ///     .cursor(CursorStyle::EwResize);
    /// ```
    #[inline]
    pub const fn cursor(mut self, cursor: CursorStyle) -> Self {
        self.cursor = cursor;
        self
    }

    // === Outline Builders ===

    /// Sets the outline (focus ring) properties.
    ///
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    /// Unlike borders, outlines don't affect layout and are commonly used
    /// for focus indicators.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Focus ring for accessibility
    /// Style::new()
    ///     .outline(2.0, Color::from_hex(0x3B82F6));
    ///
    /// // Thick outline with custom offset
    /// Style::new()
    ///     .outline(3.0, Color::WHITE)
    ///     .outline_offset(4.0);
    /// ```
    #[inline]
    pub const fn outline(mut self, width: f32, color: Color) -> Self {
        self.outline_width = width;
        self.outline_color = color;
        self
    }

    /// Sets the outline width.
    #[inline]
    pub const fn outline_width(mut self, width: f32) -> Self {
        self.outline_width = width;
        self
    }

    /// Sets the outline color.
    #[inline]
    pub const fn outline_color(mut self, color: Color) -> Self {
        self.outline_color = color;
        self
    }

    /// Sets the gap between element border and outline.
    ///
    /// A positive value creates space between the element and its outline.
    /// Default is 2.0 pixels.
    #[inline]
    pub const fn outline_offset(mut self, offset: f32) -> Self {
        self.outline_offset = offset;
        self
    }

    // === Style Override Application ===

    /// Applies a [`StyleOverride`] with interpolation.
    ///
    /// This is the core method for animated state transitions. It blends
    /// between the base style and the override based on the interpolation
    /// factor `t`.
    ///
    /// # Arguments
    ///
    /// * `override_style` - The style override to apply
    /// * `t` - Interpolation factor (0.0 = base style, 1.0 = fully applied override)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// let base = Style::new().background(Color::BLUE);
    /// let hover = StyleOverride::new().background(Color::from_hex(0x60A5FA));
    ///
    /// // At t=0.0, returns base style unchanged
    /// let style_0 = base.apply_override(&hover, 0.0);
    ///
    /// // At t=0.5, returns 50% blend
    /// let style_half = base.apply_override(&hover, 0.5);
    ///
    /// // At t=1.0, returns fully overridden style
    /// let style_1 = base.apply_override(&hover, 1.0);
    /// ```
    pub fn apply_override(&self, override_style: &StyleOverride, t: f32) -> Style {
        let mut result = self.clone();

        // Visual properties
        if let Some(bg) = override_style.background {
            result.background = result.background.lerp(bg, t);
        }
        if let Some(bw) = override_style.border_width {
            result.border_width = lerp_f32(result.border_width, bw, t);
        }
        if let Some(bc) = override_style.border_color {
            result.border_color = result.border_color.lerp(bc, t);
        }
        if let Some(ss) = override_style.shadow_softness {
            result.shadow_softness = lerp_f32(result.shadow_softness, ss, t);
        }
        if let Some(sc) = override_style.shadow_color {
            result.shadow_color = result.shadow_color.lerp(sc, t);
        }
        if let Some(so) = override_style.shadow_offset {
            result.shadow_offset = lerp_array(result.shadow_offset, so, t);
        }
        if let Some(cr) = override_style.corner_radii {
            result.corner_radii = lerp_array(result.corner_radii, cr, t);
        }

        // Transform properties
        if let Some(s3d) = override_style.scale_3d {
            result.scale_3d = lerp_array(result.scale_3d, s3d, t);
        }
        if let Some(rot) = override_style.rotation {
            result.rotation = lerp_f32(result.rotation, rot, t);
        }
        if let Some(skew) = override_style.skew_x {
            result.skew_x = lerp_f32(result.skew_x, skew, t);
        }
        if let Some(trans) = override_style.translation {
            result.translation = lerp_array(result.translation, trans, t);
        }

        // Text color
        if let Some(tc) = override_style.text_color {
            result.text_color = Some(match result.text_color {
                Some(base) => base.lerp(tc, t),
                None => tc, // No base color, use override directly at t > 0
            });
        }

        // Color adjustments (brightness/saturation applied to background)
        if let Some(brightness) = override_style.brightness {
            // Interpolate brightness adjustment (0.0 = no change)
            let adj = brightness * t;
            if adj > 0.0 {
                // Lighten: lerp toward white
                result.background.r = lerp_f32(result.background.r, 1.0, adj);
                result.background.g = lerp_f32(result.background.g, 1.0, adj);
                result.background.b = lerp_f32(result.background.b, 1.0, adj);
            } else if adj < 0.0 {
                // Darken: lerp toward black
                result.background.r = lerp_f32(result.background.r, 0.0, -adj);
                result.background.g = lerp_f32(result.background.g, 0.0, -adj);
                result.background.b = lerp_f32(result.background.b, 0.0, -adj);
            }
        }
        if let Some(saturation) = override_style.saturation {
            // Interpolate toward target saturation
            let sat = lerp_f32(1.0, saturation, t);
            let gray = result.background.r * 0.299
                + result.background.g * 0.587
                + result.background.b * 0.114;
            result.background.r = lerp_f32(gray, result.background.r, sat);
            result.background.g = lerp_f32(gray, result.background.g, sat);
            result.background.b = lerp_f32(gray, result.background.b, sat);
        }

        // Opacity (applied to background alpha)
        if let Some(opacity) = override_style.opacity {
            let target_alpha = result.background.a * opacity;
            result.background.a = lerp_f32(result.background.a, target_alpha, t);
        }

        // Outline properties
        if let Some(ow) = override_style.outline_width {
            result.outline_width = lerp_f32(result.outline_width, ow, t);
        }
        if let Some(oc) = override_style.outline_color {
            result.outline_color = result.outline_color.lerp(oc, t);
        }
        if let Some(oo) = override_style.outline_offset {
            result.outline_offset = lerp_f32(result.outline_offset, oo, t);
        }

        result
    }
}

// === Interpolation Helpers ===

/// Linear interpolation between two f32 values.
#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Linear interpolation between two fixed-size arrays.
#[inline]
fn lerp_array<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    let mut result = a;
    for i in 0..N {
        result[i] = lerp_f32(a[i], b[i], t);
    }
    result
}

#[cfg(test)]
#[path = "style_tests.rs"]
mod style_tests;
