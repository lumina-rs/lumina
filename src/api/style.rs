//! Declarative styling for views.

use crate::api::Color;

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
    /// use lumina::style::Dimension;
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
    /// Rotation angle in radians around the transform origin.
    pub rotation: f32,
    /// Transform origin as normalized coordinates [x, y] where (0,0) is top-left
    /// and (1,1) is bottom-right. Default is [0.5, 0.5] (center).
    /// Transforms (rotation, skew) are applied around this point.
    pub transform_origin: [f32; 2],

    // === Gradient Properties ===

    /// Gradient start color. When gradient is enabled, this replaces the solid background.
    pub gradient_start: Color,
    /// Gradient end color.
    pub gradient_end: Color,
    /// Gradient angle in radians. 0 = left-to-right, PI/2 = top-to-bottom.
    pub gradient_angle: f32,
    /// Whether gradient is enabled. When false, uses solid background color.
    pub gradient_enabled: bool,

    // === Material Properties ===

    /// Texture to blend with the background color.
    pub texture: TextureId,
    /// Blend factor between vector color and texture (0.0 = pure color, 1.0 = pure texture).
    pub texture_mix: f32,
    /// Texture tiling scale [x, y]. Default is [1.0, 1.0].
    pub texture_scale: [f32; 2],

    // === Distortion Properties ===

    /// SDF distortion strength for wobbly/hand-painted edges.
    /// 0.0 = crisp edges, higher values = more organic wobble.
    pub distortion: f32,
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
            // Gradient defaults
            gradient_start: Color::TRANSPARENT,
            gradient_end: Color::TRANSPARENT,
            gradient_angle: 0.0,
            gradient_enabled: false,
            // Material defaults
            texture: TextureId::NONE,
            texture_mix: 0.0,
            texture_scale: [1.0, 1.0],
            // Distortion default
            distortion: 0.0,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    // === TextureId Tests ===

    #[test]
    fn texture_id_none_is_zero() {
        assert_eq!(TextureId::NONE, TextureId(0));
    }

    #[test]
    fn texture_id_construction() {
        let tex = TextureId(42);
        assert_eq!(tex.0, 42);
    }

    #[test]
    fn texture_id_default_is_zero() {
        assert_eq!(TextureId::default(), TextureId(0));
    }

    #[test]
    fn texture_id_equality() {
        assert_eq!(TextureId(1), TextureId(1));
        assert_ne!(TextureId(1), TextureId(2));
    }

    #[test]
    fn texture_id_debug() {
        let tex = TextureId(123);
        let debug = format!("{:?}", tex);
        assert!(debug.contains("123"));
    }

    // === BlendMode Tests ===

    #[test]
    fn blend_mode_default_is_normal() {
        assert_eq!(BlendMode::default(), BlendMode::Normal);
    }

    #[test]
    fn blend_mode_variants() {
        let _normal = BlendMode::Normal;
        let _additive = BlendMode::Additive;
        let _multiply = BlendMode::Multiply;
        let _screen = BlendMode::Screen;
    }

    #[test]
    fn blend_mode_to_wgpu_normal() {
        let state = BlendMode::Normal.to_wgpu_blend_state();
        assert_eq!(state, wgpu::BlendState::ALPHA_BLENDING);
    }

    #[test]
    fn blend_mode_to_wgpu_additive() {
        let state = BlendMode::Additive.to_wgpu_blend_state();
        assert_eq!(state.color.dst_factor, wgpu::BlendFactor::One);
    }

    #[test]
    fn blend_mode_to_wgpu_multiply() {
        let state = BlendMode::Multiply.to_wgpu_blend_state();
        assert_eq!(state.color.src_factor, wgpu::BlendFactor::Dst);
    }

    #[test]
    fn blend_mode_to_wgpu_screen() {
        let state = BlendMode::Screen.to_wgpu_blend_state();
        assert_eq!(state.color.dst_factor, wgpu::BlendFactor::OneMinusSrc);
    }

    // === Overflow Tests ===

    #[test]
    fn overflow_default_is_visible() {
        assert_eq!(Overflow::default(), Overflow::Visible);
    }

    #[test]
    fn overflow_variants() {
        assert_ne!(Overflow::Visible, Overflow::Hidden);
    }

    // === FlexDirection Tests ===

    #[test]
    fn flex_direction_default_is_row() {
        assert_eq!(FlexDirection::default(), FlexDirection::Row);
    }

    #[test]
    fn flex_direction_variants() {
        let dirs = [
            FlexDirection::Row,
            FlexDirection::Column,
            FlexDirection::RowReverse,
            FlexDirection::ColumnReverse,
        ];
        // All should be different
        for (i, d1) in dirs.iter().enumerate() {
            for (j, d2) in dirs.iter().enumerate() {
                if i != j {
                    assert_ne!(d1, d2);
                }
            }
        }
    }

    // === JustifyContent Tests ===

    #[test]
    fn justify_content_default_is_start() {
        assert_eq!(JustifyContent::default(), JustifyContent::Start);
    }

    #[test]
    fn justify_content_variants() {
        let variants = [
            JustifyContent::Start,
            JustifyContent::End,
            JustifyContent::Center,
            JustifyContent::SpaceBetween,
            JustifyContent::SpaceAround,
            JustifyContent::SpaceEvenly,
        ];
        assert_eq!(variants.len(), 6);
    }

    // === AlignItems Tests ===

    #[test]
    fn align_items_default_is_stretch() {
        assert_eq!(AlignItems::default(), AlignItems::Stretch);
    }

    #[test]
    fn align_items_variants() {
        let variants = [
            AlignItems::Stretch,
            AlignItems::Start,
            AlignItems::End,
            AlignItems::Center,
        ];
        assert_eq!(variants.len(), 4);
    }

    // === Dimension Tests ===

    #[test]
    fn dimension_default_is_auto() {
        assert_eq!(Dimension::default(), Dimension::Auto);
    }

    #[test]
    fn dimension_px() {
        let dim = Dimension::Px(100.0);
        assert_eq!(dim, Dimension::Px(100.0));
    }

    #[test]
    fn dimension_percent() {
        let dim = Dimension::Percent(50.0);
        assert_eq!(dim, Dimension::Percent(50.0));
    }

    #[test]
    fn dimension_from_f32() {
        let dim: Dimension = 16.0.into();
        assert_eq!(dim, Dimension::Px(16.0));
    }

    // === Position Tests ===

    #[test]
    fn position_default_is_relative() {
        assert_eq!(Position::default(), Position::Relative);
    }

    #[test]
    fn position_variants() {
        assert_ne!(Position::Relative, Position::Absolute);
    }

    // === Style Construction Tests ===

    #[test]
    fn style_new_defaults() {
        let style = Style::new();

        assert_eq!(style.width, Dimension::Auto);
        assert_eq!(style.height, Dimension::Auto);
        assert_eq!(style.background, Color::TRANSPARENT);
        assert_eq!(style.corner_radii, [0.0; 4]);
        assert_eq!(style.flex_direction, FlexDirection::Row);
        assert_eq!(style.justify_content, JustifyContent::Start);
        assert_eq!(style.align_items, AlignItems::Stretch);
        assert_eq!(style.flex_grow, 0.0);
        assert_eq!(style.flex_shrink, 1.0);
        assert_eq!(style.position, Position::Relative);
        assert!(style.inset_top.is_none());
        assert!(!style.gradient_enabled);
        assert!(!style.backdrop);
    }

    #[test]
    fn style_default_and_new_layout_match() {
        let s1 = Style::new();
        let s2 = Style::default();
        // Layout properties should match (dimensions use Auto default)
        assert_eq!(s1.width, s2.width);
        assert_eq!(s1.height, s2.height);
        assert_eq!(s1.flex_direction, s2.flex_direction);
        // Note: Visual properties differ - new() uses TRANSPARENT, default() uses Color::default()
        // This is by design: new() provides explicit compositor-friendly defaults
        assert_eq!(s1.background, Color::TRANSPARENT);
    }

    // === Layout Builder Tests ===

    #[test]
    fn style_width() {
        let style = Style::new().width(100.0);
        assert_eq!(style.width, Dimension::Px(100.0));
    }

    #[test]
    fn style_height() {
        let style = Style::new().height(200.0);
        assert_eq!(style.height, Dimension::Px(200.0));
    }

    #[test]
    fn style_size() {
        let style = Style::new().size(100.0, 200.0);
        assert_eq!(style.width, Dimension::Px(100.0));
        assert_eq!(style.height, Dimension::Px(200.0));
    }

    #[test]
    fn style_width_percent() {
        let style = Style::new().width_percent(50.0);
        assert_eq!(style.width, Dimension::Percent(50.0));
    }

    #[test]
    fn style_height_percent() {
        let style = Style::new().height_percent(75.0);
        assert_eq!(style.height, Dimension::Percent(75.0));
    }

    #[test]
    fn style_width_fill() {
        let style = Style::new().width_fill();
        assert_eq!(style.flex_grow, 1.0);
    }

    #[test]
    fn style_min_width() {
        let style = Style::new().min_width(50.0);
        assert_eq!(style.min_width, Dimension::Px(50.0));
    }

    #[test]
    fn style_min_height() {
        let style = Style::new().min_height(30.0);
        assert_eq!(style.min_height, Dimension::Px(30.0));
    }

    #[test]
    fn style_flex_direction() {
        let style = Style::new().flex_direction(FlexDirection::Column);
        assert_eq!(style.flex_direction, FlexDirection::Column);
    }

    #[test]
    fn style_row() {
        let style = Style::new().column().row(); // Override column with row
        assert_eq!(style.flex_direction, FlexDirection::Row);
    }

    #[test]
    fn style_column() {
        let style = Style::new().column();
        assert_eq!(style.flex_direction, FlexDirection::Column);
    }

    #[test]
    fn style_justify() {
        let style = Style::new().justify(JustifyContent::Center);
        assert_eq!(style.justify_content, JustifyContent::Center);
    }

    #[test]
    fn style_align() {
        let style = Style::new().align(AlignItems::Center);
        assert_eq!(style.align_items, AlignItems::Center);
    }

    #[test]
    fn style_center() {
        let style = Style::new().center();
        assert_eq!(style.justify_content, JustifyContent::Center);
        assert_eq!(style.align_items, AlignItems::Center);
    }

    #[test]
    fn style_flex_grow() {
        let style = Style::new().flex_grow(2.0);
        assert_eq!(style.flex_grow, 2.0);
    }

    #[test]
    fn style_flex_shrink() {
        let style = Style::new().flex_shrink(0.5);
        assert_eq!(style.flex_shrink, 0.5);
    }

    #[test]
    fn style_gap() {
        let style = Style::new().gap(8.0);
        assert_eq!(style.gap, 8.0);
    }

    #[test]
    fn style_margin_uniform() {
        let style = Style::new().margin(16.0);
        assert_eq!(style.margin, [16.0; 4]);
    }

    #[test]
    fn style_margin_edges() {
        let style = Style::new().margin_edges(1.0, 2.0, 3.0, 4.0);
        assert_eq!(style.margin, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn style_margin_vh() {
        let style = Style::new().margin_vh(8.0, 16.0);
        assert_eq!(style.margin, [8.0, 16.0, 8.0, 16.0]);
    }

    // === Position Builder Tests ===

    #[test]
    fn style_position() {
        let style = Style::new().position(Position::Absolute);
        assert_eq!(style.position, Position::Absolute);
    }

    #[test]
    fn style_absolute() {
        let style = Style::new().absolute();
        assert_eq!(style.position, Position::Absolute);
    }

    #[test]
    fn style_top() {
        let style = Style::new().top(10.0);
        assert_eq!(style.inset_top, Some(10.0));
    }

    #[test]
    fn style_right() {
        let style = Style::new().right(20.0);
        assert_eq!(style.inset_right, Some(20.0));
    }

    #[test]
    fn style_bottom() {
        let style = Style::new().bottom(30.0);
        assert_eq!(style.inset_bottom, Some(30.0));
    }

    #[test]
    fn style_left() {
        let style = Style::new().left(40.0);
        assert_eq!(style.inset_left, Some(40.0));
    }

    #[test]
    fn style_inset() {
        let style = Style::new().inset(1.0, 2.0, 3.0, 4.0);
        assert_eq!(style.inset_top, Some(1.0));
        assert_eq!(style.inset_right, Some(2.0));
        assert_eq!(style.inset_bottom, Some(3.0));
        assert_eq!(style.inset_left, Some(4.0));
    }

    // === Visual Builder Tests ===

    #[test]
    fn style_background() {
        let style = Style::new().background(Color::WHITE);
        assert_eq!(style.background, Color::WHITE);
    }

    #[test]
    fn style_corner_radius_uniform() {
        let style = Style::new().corner_radius(8.0);
        assert_eq!(style.corner_radii, [8.0; 4]);
    }

    #[test]
    fn style_corner_radii_individual() {
        let style = Style::new().corner_radii([1.0, 2.0, 3.0, 4.0]);
        assert_eq!(style.corner_radii, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn style_border() {
        let style = Style::new().border(2.0, Color::BLACK);
        assert_eq!(style.border_width, 2.0);
        assert_eq!(style.border_color, Color::BLACK);
    }

    #[test]
    fn style_shadow() {
        let color = Color::from_rgba(0.0, 0.0, 0.0, 0.5);
        let style = Style::new().shadow(10.0, color, [4.0, 4.0]);
        assert_eq!(style.shadow_softness, 10.0);
        assert_eq!(style.shadow_color, color);
        assert_eq!(style.shadow_offset, [4.0, 4.0]);
    }

    #[test]
    fn style_padding_uniform() {
        let style = Style::new().padding(12.0);
        assert_eq!(style.padding, [12.0; 4]);
    }

    #[test]
    fn style_padding_edges() {
        let style = Style::new().padding_edges(1.0, 2.0, 3.0, 4.0);
        assert_eq!(style.padding, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn style_padding_vh() {
        let style = Style::new().padding_vh(8.0, 16.0);
        assert_eq!(style.padding, [8.0, 16.0, 8.0, 16.0]);
    }

    #[test]
    fn style_overflow() {
        let style = Style::new().overflow(Overflow::Hidden);
        assert_eq!(style.overflow, Overflow::Hidden);
    }

    #[test]
    fn style_backdrop() {
        let style = Style::new().backdrop(20.0);
        assert!(style.backdrop);
        assert_eq!(style.backdrop_blur, 20.0);
    }

    // === Transform Builder Tests ===

    #[test]
    fn style_z_index() {
        let style = Style::new().z_index(10.0);
        assert_eq!(style.z_index, 10.0);
    }

    #[test]
    fn style_skew() {
        let style = Style::new().skew(0.3);
        assert!((style.skew_x - 0.3).abs() < 0.001);
    }

    #[test]
    fn style_rotate() {
        let style = Style::new().rotate(1.57);
        assert!((style.rotation - 1.57).abs() < 0.001);
    }

    #[test]
    fn style_rotate_degrees() {
        let style = Style::new().rotate_degrees(90.0);
        assert!((style.rotation - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    }

    #[test]
    fn style_transform() {
        let style = Style::new().transform(0.2, 0.5);
        assert!((style.skew_x - 0.2).abs() < 0.001);
        assert!((style.rotation - 0.5).abs() < 0.001);
    }

    #[test]
    fn style_transform_origin() {
        let style = Style::new().transform_origin(0.0, 1.0);
        assert_eq!(style.transform_origin, [0.0, 1.0]);
    }

    // === Gradient Builder Tests ===

    #[test]
    fn style_gradient() {
        let start = Color::from_rgb(1.0, 0.0, 0.0);
        let end = Color::from_rgb(0.0, 0.0, 1.0);
        let style = Style::new().gradient(start, end);

        assert!(style.gradient_enabled);
        assert_eq!(style.gradient_start, start);
        assert_eq!(style.gradient_end, end);
    }

    #[test]
    fn style_gradient_angle() {
        let style = Style::new().gradient_angle(std::f32::consts::FRAC_PI_2);
        assert!((style.gradient_angle - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    }

    #[test]
    fn style_gradient_angle_degrees() {
        let style = Style::new().gradient_angle_degrees(90.0);
        assert!((style.gradient_angle - std::f32::consts::FRAC_PI_2).abs() < 0.001);
    }

    #[test]
    fn style_no_gradient() {
        let style = Style::new()
            .gradient(Color::WHITE, Color::BLACK)
            .no_gradient();
        assert!(!style.gradient_enabled);
    }

    // === Material Builder Tests ===

    #[test]
    fn style_texture() {
        let style = Style::new().texture(TextureId(5), 0.7);
        assert_eq!(style.texture, TextureId(5));
        assert!((style.texture_mix - 0.7).abs() < 0.001);
    }

    #[test]
    fn style_grunge_texture() {
        let style = Style::new().grunge_texture(TextureId(3), 0.4);
        assert_eq!(style.texture, TextureId(3));
        assert!((style.texture_mix - 0.4).abs() < 0.001);
    }

    #[test]
    fn style_texture_scale() {
        let style = Style::new().texture_scale(2.0, 3.0);
        assert_eq!(style.texture_scale, [2.0, 3.0]);
    }

    #[test]
    fn style_texture_tile() {
        let style = Style::new().texture_tile(4.0);
        assert_eq!(style.texture_scale, [4.0, 4.0]);
    }

    // === Distortion Builder Tests ===

    #[test]
    fn style_distortion() {
        let style = Style::new().distortion(1.5);
        assert!((style.distortion - 1.5).abs() < 0.001);
    }

    #[test]
    fn style_wobbly_edges() {
        let style = Style::new().wobbly_edges(2.0);
        assert!((style.distortion - 2.0).abs() < 0.001);
    }

    // === Builder Chain Tests ===

    #[test]
    fn style_full_builder_chain() {
        let style = Style::new()
            .width(200.0)
            .height(100.0)
            .background(Color::WHITE)
            .corner_radius(8.0)
            .padding(16.0)
            .column()
            .center()
            .gap(8.0)
            .shadow(10.0, Color::BLACK, [2.0, 2.0])
            .skew(0.1)
            .backdrop(15.0);

        assert_eq!(style.width, Dimension::Px(200.0));
        assert_eq!(style.height, Dimension::Px(100.0));
        assert_eq!(style.background, Color::WHITE);
        assert_eq!(style.corner_radii, [8.0; 4]);
        assert_eq!(style.padding, [16.0; 4]);
        assert_eq!(style.flex_direction, FlexDirection::Column);
        assert_eq!(style.justify_content, JustifyContent::Center);
        assert_eq!(style.align_items, AlignItems::Center);
        assert_eq!(style.gap, 8.0);
        assert!(style.backdrop);
    }

    #[test]
    fn style_absolute_positioning_chain() {
        let style = Style::new()
            .absolute()
            .top(10.0)
            .right(20.0)
            .size(50.0, 50.0);

        assert_eq!(style.position, Position::Absolute);
        assert_eq!(style.inset_top, Some(10.0));
        assert_eq!(style.inset_right, Some(20.0));
        assert_eq!(style.width, Dimension::Px(50.0));
    }
}
