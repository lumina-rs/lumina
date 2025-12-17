//! Text content for Views.
//!
//! This module provides types for associating text content with Views,
//! enabling automatic text measurement during layout and text rendering
//! as part of the View tree.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{View, Color, TextAlign};
//!
//! let button = View::new()
//!     .text("Click me")
//!     .font_size(14.0)
//!     .text_color(Color::WHITE)
//!     .text_centered();
//! ```

use crate::api::Color;

/// Default font size in logical pixels.
pub const DEFAULT_FONT_SIZE: f32 = 14.0;

/// Default line height ratio (multiplied by font size).
pub const DEFAULT_LINE_HEIGHT_RATIO: f32 = 1.2;

/// Horizontal text alignment within the View's content area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    /// Align text to the start (left in LTR, right in RTL).
    #[default]
    Start,
    /// Center text horizontally.
    Center,
    /// Align text to the end (right in LTR, left in RTL).
    End,
}

/// Vertical text alignment within the View's content area.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextValign {
    /// Align text to the top.
    Top,
    /// Center text vertically.
    #[default]
    Center,
    /// Align text to the bottom.
    Bottom,
}

/// How text overflow is handled when content exceeds View bounds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum TextOverflow {
    /// Text is clipped at View bounds with no visual indicator.
    #[default]
    Clip,
    /// Text is truncated with "..." when it overflows.
    Ellipsis,
    /// Text wraps to multiple lines.
    Wrap {
        /// Maximum number of lines. `None` means unlimited.
        max_lines: Option<u32>,
    },
}

/// Text content associated with a View.
///
/// Views with text content will have their intrinsic size computed
/// based on text dimensions during layout. This enables proper sizing
/// for buttons, labels, and other text-containing widgets.
///
/// # Example
///
/// ```ignore
/// use lumina::{TextContent, Color, TextAlign, TextOverflow};
///
/// let content = TextContent::new("Hello, World!")
///     .font_size(16.0)
///     .color(Color::BLACK)
///     .align(TextAlign::Center);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TextContent {
    /// The text string to display.
    pub text: String,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// Text color.
    pub color: Color,
    /// Horizontal alignment within the View.
    pub align: TextAlign,
    /// Vertical alignment within the View.
    pub valign: TextValign,
    /// Overflow behavior when text exceeds bounds.
    pub overflow: TextOverflow,
}

impl Default for TextContent {
    fn default() -> Self {
        Self {
            text: String::new(),
            font_size: DEFAULT_FONT_SIZE,
            line_height: DEFAULT_FONT_SIZE * DEFAULT_LINE_HEIGHT_RATIO,
            color: Color::BLACK,
            align: TextAlign::default(),
            valign: TextValign::default(),
            overflow: TextOverflow::default(),
        }
    }
}

impl TextContent {
    /// Creates new text content with the given string.
    ///
    /// Uses default values for font size (14.0), line height (16.8),
    /// color (black), alignment (start/center), and overflow (clip).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Hello");
    /// assert_eq!(content.text, "Hello");
    /// assert_eq!(content.font_size, 14.0);
    /// ```
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Default::default()
        }
    }

    /// Sets the font size in logical pixels.
    ///
    /// Also updates line height proportionally using [`DEFAULT_LINE_HEIGHT_RATIO`].
    #[inline]
    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = size;
        self.line_height = size * DEFAULT_LINE_HEIGHT_RATIO;
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Use this to override the automatic line height calculation.
    #[inline]
    pub fn line_height(mut self, height: f32) -> Self {
        self.line_height = height;
        self
    }

    /// Sets the text color.
    #[inline]
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Sets the horizontal text alignment.
    #[inline]
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Sets the vertical text alignment.
    #[inline]
    pub fn valign(mut self, valign: TextValign) -> Self {
        self.valign = valign;
        self
    }

    /// Centers text both horizontally and vertically.
    ///
    /// Shorthand for `.align(TextAlign::Center).valign(TextValign::Center)`.
    #[inline]
    pub fn centered(mut self) -> Self {
        self.align = TextAlign::Center;
        self.valign = TextValign::Center;
        self
    }

    /// Sets the overflow behavior.
    #[inline]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Enables text wrapping with optional line limit.
    ///
    /// Shorthand for `.overflow(TextOverflow::Wrap { max_lines })`.
    #[inline]
    pub fn wrap(self, max_lines: Option<u32>) -> Self {
        self.overflow(TextOverflow::Wrap { max_lines })
    }

    /// Returns true if the text content is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Returns true if overflow mode allows multiple lines.
    #[inline]
    pub fn is_multiline(&self) -> bool {
        matches!(self.overflow, TextOverflow::Wrap { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_values() {
        let content = TextContent::default();
        assert!(content.text.is_empty());
        assert_eq!(content.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(content.line_height, DEFAULT_FONT_SIZE * DEFAULT_LINE_HEIGHT_RATIO);
        assert_eq!(content.color, Color::BLACK);
        assert_eq!(content.align, TextAlign::Start);
        assert_eq!(content.valign, TextValign::Center);
        assert_eq!(content.overflow, TextOverflow::Clip);
    }

    #[test]
    fn new_with_text() {
        let content = TextContent::new("Hello");
        assert_eq!(content.text, "Hello");
        assert_eq!(content.font_size, DEFAULT_FONT_SIZE);
    }

    #[test]
    fn font_size_updates_line_height() {
        let content = TextContent::new("Test").font_size(20.0);
        assert_eq!(content.font_size, 20.0);
        assert_eq!(content.line_height, 20.0 * DEFAULT_LINE_HEIGHT_RATIO);
    }

    #[test]
    fn line_height_override() {
        let content = TextContent::new("Test")
            .font_size(20.0)
            .line_height(30.0);
        assert_eq!(content.font_size, 20.0);
        assert_eq!(content.line_height, 30.0);
    }

    #[test]
    fn builder_chain() {
        let content = TextContent::new("Hello")
            .font_size(16.0)
            .color(Color::WHITE)
            .align(TextAlign::Center)
            .valign(TextValign::Top)
            .overflow(TextOverflow::Ellipsis);

        assert_eq!(content.text, "Hello");
        assert_eq!(content.font_size, 16.0);
        assert_eq!(content.color, Color::WHITE);
        assert_eq!(content.align, TextAlign::Center);
        assert_eq!(content.valign, TextValign::Top);
        assert_eq!(content.overflow, TextOverflow::Ellipsis);
    }

    #[test]
    fn centered_shorthand() {
        let content = TextContent::new("Test").centered();
        assert_eq!(content.align, TextAlign::Center);
        assert_eq!(content.valign, TextValign::Center);
    }

    #[test]
    fn wrap_shorthand() {
        let content = TextContent::new("Test").wrap(Some(3));
        assert_eq!(content.overflow, TextOverflow::Wrap { max_lines: Some(3) });
    }

    #[test]
    fn wrap_unlimited() {
        let content = TextContent::new("Test").wrap(None);
        assert_eq!(content.overflow, TextOverflow::Wrap { max_lines: None });
    }

    #[test]
    fn is_empty() {
        assert!(TextContent::default().is_empty());
        assert!(TextContent::new("").is_empty());
        assert!(!TextContent::new("Hello").is_empty());
    }

    #[test]
    fn is_multiline() {
        assert!(!TextContent::new("Test").is_multiline());
        assert!(!TextContent::new("Test").overflow(TextOverflow::Clip).is_multiline());
        assert!(!TextContent::new("Test").overflow(TextOverflow::Ellipsis).is_multiline());
        assert!(TextContent::new("Test").wrap(None).is_multiline());
        assert!(TextContent::new("Test").wrap(Some(3)).is_multiline());
    }

    #[test]
    fn text_align_default() {
        assert_eq!(TextAlign::default(), TextAlign::Start);
    }

    #[test]
    fn text_valign_default() {
        assert_eq!(TextValign::default(), TextValign::Center);
    }

    #[test]
    fn text_overflow_default() {
        assert_eq!(TextOverflow::default(), TextOverflow::Clip);
    }
}
