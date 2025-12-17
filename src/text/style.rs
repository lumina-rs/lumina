//! Text styling options for stylized UI rendering.

use super::TextTransform;

/// Text styling options for stylized UI rendering.
///
/// Combines fill color, outline, shadow, and transform settings into
/// a single configuration that can be applied when preparing text for rendering.
///
/// # Example
///
/// ```ignore
/// let style = TextStyle::new()
///     .fill([1.0, 1.0, 1.0, 1.0])               // White fill
///     .outline([0.1, 0.1, 0.2, 1.0], 2.0)       // Dark blue outline
///     .shadow([0.0, 0.0, 0.0, 0.5], [3.0, 3.0]) // Drop shadow
///     .transform(TextTransform::italic(-0.2));
///
/// let instances = text_renderer.prepare_buffer_styled(
///     &buffer, atlas, queue, [100.0, 200.0], style,
/// );
/// ```
#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    /// Fill color [r, g, b, a]
    pub fill: [f32; 4],
    /// Outline color [r, g, b, a]
    pub outline_color: [f32; 4],
    /// Outline width in pixels (0 = no outline)
    pub outline_width: f32,
    /// Shadow color [r, g, b, a]
    pub shadow_color: [f32; 4],
    /// Shadow offset [x, y] in pixels
    pub shadow_offset: [f32; 2],
    /// Shadow blur radius (0 = hard shadow)
    pub shadow_blur: f32,
    /// Transform (skew, rotation, scale)
    pub transform: TextTransform,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self::new()
    }
}

impl TextStyle {
    /// Creates a new text style with white fill and no effects.
    pub const fn new() -> Self {
        Self {
            fill: [1.0, 1.0, 1.0, 1.0],
            outline_color: [0.0, 0.0, 0.0, 0.0],
            outline_width: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            shadow_blur: 0.0,
            transform: TextTransform::new(),
        }
    }

    /// Sets the fill color.
    #[inline]
    pub const fn fill(mut self, color: [f32; 4]) -> Self {
        self.fill = color;
        self
    }

    /// Sets the outline/stroke color and width.
    ///
    /// # Arguments
    /// * `color` - Outline color [r, g, b, a]
    /// * `width` - Outline thickness in pixels
    #[inline]
    pub const fn outline(mut self, color: [f32; 4], width: f32) -> Self {
        self.outline_color = color;
        self.outline_width = width;
        self
    }

    /// Sets the drop shadow with hard edge.
    ///
    /// # Arguments
    /// * `color` - Shadow color [r, g, b, a]
    /// * `offset` - Shadow displacement [x, y] in pixels
    #[inline]
    pub const fn shadow(mut self, color: [f32; 4], offset: [f32; 2]) -> Self {
        self.shadow_color = color;
        self.shadow_offset = offset;
        self.shadow_blur = 0.0;
        self
    }

    /// Sets the drop shadow with blur.
    ///
    /// # Arguments
    /// * `color` - Shadow color [r, g, b, a]
    /// * `offset` - Shadow displacement [x, y] in pixels
    /// * `blur` - Shadow softness radius in pixels
    #[inline]
    pub const fn shadow_blur(mut self, color: [f32; 4], offset: [f32; 2], blur: f32) -> Self {
        self.shadow_color = color;
        self.shadow_offset = offset;
        self.shadow_blur = blur;
        self
    }

    /// Sets the transform (skew, rotation, scale).
    #[inline]
    pub const fn transform(mut self, transform: TextTransform) -> Self {
        self.transform = transform;
        self
    }

    /// Sets italic skew transform.
    ///
    /// Shorthand for `.transform(TextTransform::italic(skew))`.
    #[inline]
    pub const fn italic(mut self, skew: f32) -> Self {
        self.transform.skew = skew;
        self
    }

    /// Returns true if this style has any effects (outline, shadow, or transform).
    pub fn has_effects(&self) -> bool {
        self.outline_width > 0.0
            || self.shadow_color[3] > 0.0
            || self.transform.skew != 0.0
            || self.transform.rotation != 0.0
            || self.transform.scale != (1.0, 1.0)
    }
}
