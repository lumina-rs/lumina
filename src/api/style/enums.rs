//! Style-related enums and small types.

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
