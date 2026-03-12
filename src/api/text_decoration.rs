//! Text decoration types for underlines, strikethrough, and other effects.
//!
//! This module provides types for configuring text decorations like underlines
//! and strikethrough. These are used primarily for:
//!
//! - **IME preedit text**: Composition preview typically shows underlined text
//! - **Links**: Underlined text to indicate clickable content
//! - **Strikethrough**: Deleted or deprecated text
//!
//! # Rendering Approach
//!
//! Text decorations are rendered as thin [`QuadInstance`](crate::backend::buffers::QuadInstance)
//! rectangles positioned relative to the text baseline. This approach:
//!
//! - Uses the existing quad shader (no shader changes needed)
//! - Supports anti-aliased lines
//! - Works with any text rendering method (not just SDF)
//! - Allows decorations to span full text runs (not per-glyph)
//!
//! # Example
//!
//! ```
//! use lumina::api::text_decoration::TextDecoration;
//! use lumina::Color;
//!
//! // Simple underline using defaults
//! let underline = TextDecoration::underline();
//!
//! // Custom styled underline
//! let styled = TextDecoration::underline()
//!     .with_color(Color::from_linear_rgb(0.0, 0.5, 1.0))
//!     .with_thickness(2.0)
//!     .with_offset(3.0);
//!
//! // Strikethrough
//! let strikethrough = TextDecoration::strikethrough();
//! ```

use super::Color;

/// Text decoration configuration.
///
/// Configures visual decorations applied to text, such as underlines and
/// strikethrough. Decorations are rendered as thin rectangles positioned
/// relative to the text baseline.
///
/// # Example
///
/// ```
/// use lumina::api::text_decoration::TextDecoration;
/// use lumina::Color;
///
/// // Basic underline
/// let decoration = TextDecoration::underline();
/// assert!(decoration.underline);
///
/// // Styled underline with color
/// let blue_underline = TextDecoration::underline()
///     .with_color(Color::from_linear_rgb(0.0, 0.0, 1.0));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TextDecoration {
    /// Whether to draw an underline below the text.
    pub underline: bool,
    /// Color of the underline. If `None`, uses the text color.
    pub underline_color: Option<Color>,
    /// Thickness of the underline in logical pixels.
    ///
    /// Default is 1.0 for a single-pixel line.
    pub underline_thickness: f32,
    /// Vertical offset from the text baseline in logical pixels.
    ///
    /// Positive values move the underline down (below the baseline).
    /// Default is 2.0 to position slightly below the baseline.
    pub underline_offset: f32,

    /// Whether to draw a line through the middle of the text.
    pub strikethrough: bool,
    /// Color of the strikethrough line. If `None`, uses the text color.
    pub strikethrough_color: Option<Color>,
    /// Thickness of the strikethrough line in logical pixels.
    ///
    /// Default is 1.0 for a single-pixel line.
    pub strikethrough_thickness: f32,
}

impl Default for TextDecoration {
    fn default() -> Self {
        Self {
            underline: false,
            underline_color: None,
            underline_thickness: 1.0,
            underline_offset: 2.0,
            strikethrough: false,
            strikethrough_color: None,
            strikethrough_thickness: 1.0,
        }
    }
}

impl TextDecoration {
    /// Creates a new text decoration with no decorations enabled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a text decoration with underline enabled.
    ///
    /// Uses default styling: 1px thickness, 2px below baseline.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    ///
    /// let decoration = TextDecoration::underline();
    /// assert!(decoration.underline);
    /// assert!(!decoration.strikethrough);
    /// ```
    pub fn underline() -> Self {
        Self {
            underline: true,
            ..Default::default()
        }
    }

    /// Creates a text decoration with strikethrough enabled.
    ///
    /// Uses default styling: 1px thickness through the text center.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    ///
    /// let decoration = TextDecoration::strikethrough();
    /// assert!(decoration.strikethrough);
    /// assert!(!decoration.underline);
    /// ```
    pub fn strikethrough() -> Self {
        Self {
            strikethrough: true,
            ..Default::default()
        }
    }

    /// Sets the color for the underline.
    ///
    /// If not set, the underline will use the text color.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    /// use lumina::Color;
    ///
    /// let decoration = TextDecoration::underline()
    ///     .with_color(Color::from_linear_rgb(1.0, 0.0, 0.0));
    /// assert!(decoration.underline_color.is_some());
    /// ```
    pub fn with_color(mut self, color: Color) -> Self {
        self.underline_color = Some(color);
        self
    }

    /// Sets the thickness of the underline in logical pixels.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    ///
    /// let decoration = TextDecoration::underline()
    ///     .with_thickness(2.0);
    /// assert!((decoration.underline_thickness - 2.0).abs() < f32::EPSILON);
    /// ```
    pub fn with_thickness(mut self, thickness: f32) -> Self {
        self.underline_thickness = thickness;
        self
    }

    /// Sets the vertical offset of the underline from the baseline.
    ///
    /// Positive values move the underline down (further from the text).
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    ///
    /// let decoration = TextDecoration::underline()
    ///     .with_offset(4.0);
    /// assert!((decoration.underline_offset - 4.0).abs() < f32::EPSILON);
    /// ```
    pub fn with_offset(mut self, offset: f32) -> Self {
        self.underline_offset = offset;
        self
    }

    /// Sets the color for the strikethrough line.
    ///
    /// If not set, the strikethrough will use the text color.
    pub fn with_strikethrough_color(mut self, color: Color) -> Self {
        self.strikethrough_color = Some(color);
        self
    }

    /// Sets the thickness of the strikethrough line in logical pixels.
    pub fn with_strikethrough_thickness(mut self, thickness: f32) -> Self {
        self.strikethrough_thickness = thickness;
        self
    }

    /// Enables the underline.
    pub fn enable_underline(mut self) -> Self {
        self.underline = true;
        self
    }

    /// Disables the underline.
    pub fn disable_underline(mut self) -> Self {
        self.underline = false;
        self
    }

    /// Enables strikethrough.
    pub fn enable_strikethrough(mut self) -> Self {
        self.strikethrough = true;
        self
    }

    /// Disables strikethrough.
    pub fn disable_strikethrough(mut self) -> Self {
        self.strikethrough = false;
        self
    }

    /// Returns true if any decoration is enabled.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::api::text_decoration::TextDecoration;
    ///
    /// let none = TextDecoration::new();
    /// assert!(!none.has_decoration());
    ///
    /// let underline = TextDecoration::underline();
    /// assert!(underline.has_decoration());
    /// ```
    pub fn has_decoration(&self) -> bool {
        self.underline || self.strikethrough
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === Construction Tests ===

    #[test]
    fn text_decoration_new() {
        let decoration = TextDecoration::new();
        assert!(!decoration.underline);
        assert!(!decoration.strikethrough);
        assert!(decoration.underline_color.is_none());
        assert!(decoration.strikethrough_color.is_none());
    }

    #[test]
    fn text_decoration_default() {
        let decoration = TextDecoration::default();
        assert!(!decoration.underline);
        assert!(!decoration.strikethrough);
        assert!((decoration.underline_thickness - 1.0).abs() < f32::EPSILON);
        assert!((decoration.underline_offset - 2.0).abs() < f32::EPSILON);
        assert!((decoration.strikethrough_thickness - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn text_decoration_underline() {
        let decoration = TextDecoration::underline();
        assert!(decoration.underline);
        assert!(!decoration.strikethrough);
        assert!((decoration.underline_thickness - 1.0).abs() < f32::EPSILON);
        assert!((decoration.underline_offset - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn text_decoration_strikethrough() {
        let decoration = TextDecoration::strikethrough();
        assert!(decoration.strikethrough);
        assert!(!decoration.underline);
        assert!((decoration.strikethrough_thickness - 1.0).abs() < f32::EPSILON);
    }

    // === Builder Method Tests ===

    #[test]
    fn text_decoration_with_color() {
        let red = Color::from_linear_rgb(1.0, 0.0, 0.0);
        let decoration = TextDecoration::underline().with_color(red);
        assert_eq!(decoration.underline_color, Some(red));
    }

    #[test]
    fn text_decoration_with_thickness() {
        let decoration = TextDecoration::underline().with_thickness(2.5);
        assert!((decoration.underline_thickness - 2.5).abs() < f32::EPSILON);
    }

    #[test]
    fn text_decoration_with_offset() {
        let decoration = TextDecoration::underline().with_offset(4.0);
        assert!((decoration.underline_offset - 4.0).abs() < f32::EPSILON);
    }

    #[test]
    fn text_decoration_with_strikethrough_color() {
        let blue = Color::from_linear_rgb(0.0, 0.0, 1.0);
        let decoration = TextDecoration::strikethrough().with_strikethrough_color(blue);
        assert_eq!(decoration.strikethrough_color, Some(blue));
    }

    #[test]
    fn text_decoration_with_strikethrough_thickness() {
        let decoration = TextDecoration::strikethrough().with_strikethrough_thickness(1.5);
        assert!((decoration.strikethrough_thickness - 1.5).abs() < f32::EPSILON);
    }

    #[test]
    fn text_decoration_enable_underline() {
        let decoration = TextDecoration::new().enable_underline();
        assert!(decoration.underline);
    }

    #[test]
    fn text_decoration_disable_underline() {
        let decoration = TextDecoration::underline().disable_underline();
        assert!(!decoration.underline);
    }

    #[test]
    fn text_decoration_enable_strikethrough() {
        let decoration = TextDecoration::new().enable_strikethrough();
        assert!(decoration.strikethrough);
    }

    #[test]
    fn text_decoration_disable_strikethrough() {
        let decoration = TextDecoration::strikethrough().disable_strikethrough();
        assert!(!decoration.strikethrough);
    }

    // === Combined Tests ===

    #[test]
    fn text_decoration_both_enabled() {
        let decoration = TextDecoration::new()
            .enable_underline()
            .enable_strikethrough();
        assert!(decoration.underline);
        assert!(decoration.strikethrough);
    }

    #[test]
    fn text_decoration_builder_chain() {
        let red = Color::from_linear_rgb(1.0, 0.0, 0.0);
        let blue = Color::from_linear_rgb(0.0, 0.0, 1.0);

        let decoration = TextDecoration::new()
            .enable_underline()
            .with_color(red)
            .with_thickness(2.0)
            .with_offset(3.0)
            .enable_strikethrough()
            .with_strikethrough_color(blue)
            .with_strikethrough_thickness(1.5);

        assert!(decoration.underline);
        assert_eq!(decoration.underline_color, Some(red));
        assert!((decoration.underline_thickness - 2.0).abs() < f32::EPSILON);
        assert!((decoration.underline_offset - 3.0).abs() < f32::EPSILON);
        assert!(decoration.strikethrough);
        assert_eq!(decoration.strikethrough_color, Some(blue));
        assert!((decoration.strikethrough_thickness - 1.5).abs() < f32::EPSILON);
    }

    // === has_decoration Tests ===

    #[test]
    fn text_decoration_has_decoration_none() {
        let decoration = TextDecoration::new();
        assert!(!decoration.has_decoration());
    }

    #[test]
    fn text_decoration_has_decoration_underline() {
        let decoration = TextDecoration::underline();
        assert!(decoration.has_decoration());
    }

    #[test]
    fn text_decoration_has_decoration_strikethrough() {
        let decoration = TextDecoration::strikethrough();
        assert!(decoration.has_decoration());
    }

    #[test]
    fn text_decoration_has_decoration_both() {
        let decoration = TextDecoration::new()
            .enable_underline()
            .enable_strikethrough();
        assert!(decoration.has_decoration());
    }

    // === Equality and Clone Tests ===

    #[test]
    fn text_decoration_clone() {
        let decoration = TextDecoration::underline().with_thickness(2.0);
        let cloned = decoration.clone();
        assert_eq!(decoration, cloned);
    }

    #[test]
    fn text_decoration_equality() {
        let d1 = TextDecoration::underline();
        let d2 = TextDecoration::underline();
        let d3 = TextDecoration::strikethrough();

        assert_eq!(d1, d2);
        assert_ne!(d1, d3);
    }

    #[test]
    fn text_decoration_debug() {
        let decoration = TextDecoration::underline();
        let debug = format!("{:?}", decoration);
        assert!(debug.contains("TextDecoration"));
        assert!(debug.contains("underline: true"));
    }
}
