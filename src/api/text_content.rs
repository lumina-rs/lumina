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

/// Text shadow configuration.
///
/// Defines a drop shadow effect for text, with color, offset, and optional blur.
///
/// # Example
///
/// ```ignore
/// // Hard shadow
/// let shadow = TextShadow::new(Color::BLACK.with_alpha(0.6), [2.0, 2.0]);
///
/// // Soft shadow with blur
/// let soft = TextShadow::new(Color::BLACK.with_alpha(0.4), [3.0, 3.0]).blur(4.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextShadow {
    /// Shadow color (typically semi-transparent black).
    pub color: Color,
    /// Shadow offset [x, y] in logical pixels.
    pub offset: [f32; 2],
    /// Shadow blur radius in logical pixels (0.0 = hard shadow).
    pub blur: f32,
}

impl TextShadow {
    /// Creates a new text shadow with the given color and offset.
    ///
    /// Blur defaults to 0.0 (hard shadow).
    #[inline]
    pub fn new(color: Color, offset: [f32; 2]) -> Self {
        Self {
            color,
            offset,
            blur: 0.0,
        }
    }

    /// Sets the blur radius for a soft shadow effect.
    #[inline]
    pub fn blur(mut self, blur: f32) -> Self {
        self.blur = blur;
        self
    }
}

/// Text outline/stroke configuration.
///
/// Defines an outline effect around text characters.
///
/// # Example
///
/// ```ignore
/// let outline = TextOutline::new(Color::BLACK, 1.5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextOutline {
    /// Outline color.
    pub color: Color,
    /// Outline width in logical pixels.
    pub width: f32,
}

impl TextOutline {
    /// Creates a new text outline with the given color and width.
    #[inline]
    pub fn new(color: Color, width: f32) -> Self {
        Self { color, width }
    }
}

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
    /// Optional drop shadow effect.
    pub shadow: Option<TextShadow>,
    /// Optional outline/stroke effect.
    pub outline: Option<TextOutline>,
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
            shadow: None,
            outline: None,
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

    /// Adds a hard drop shadow to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow displacement [x, y] in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Shadowed")
    ///     .shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0]);
    /// ```
    #[inline]
    pub fn shadow(mut self, color: Color, offset: [f32; 2]) -> Self {
        self.shadow = Some(TextShadow::new(color, offset));
        self
    }

    /// Adds a blurred drop shadow to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow displacement [x, y] in pixels
    /// * `blur` - Shadow blur radius in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Soft Shadow")
    ///     .shadow_blur(Color::BLACK.with_alpha(0.4), [3.0, 3.0], 4.0);
    /// ```
    #[inline]
    pub fn shadow_blur(mut self, color: Color, offset: [f32; 2], blur: f32) -> Self {
        self.shadow = Some(TextShadow::new(color, offset).blur(blur));
        self
    }

    /// Adds an outline/stroke to the text.
    ///
    /// # Arguments
    ///
    /// * `color` - Outline color
    /// * `width` - Outline thickness in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// let content = TextContent::new("Outlined")
    ///     .outline(Color::BLACK, 1.5);
    /// ```
    #[inline]
    pub fn outline(mut self, color: Color, width: f32) -> Self {
        self.outline = Some(TextOutline::new(color, width));
        self
    }

    /// Returns true if this text content has any styling effects.
    ///
    /// Returns true if shadow or outline are set.
    #[inline]
    pub fn has_effects(&self) -> bool {
        self.shadow.is_some() || self.outline.is_some()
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

    // === TextShadow Tests ===

    #[test]
    fn text_shadow_new() {
        let shadow = TextShadow::new(Color::BLACK, [2.0, 3.0]);
        assert_eq!(shadow.color, Color::BLACK);
        assert_eq!(shadow.offset, [2.0, 3.0]);
        assert_eq!(shadow.blur, 0.0);
    }

    #[test]
    fn text_shadow_with_blur() {
        let shadow = TextShadow::new(Color::BLACK, [2.0, 2.0]).blur(4.0);
        assert_eq!(shadow.offset, [2.0, 2.0]);
        assert!((shadow.blur - 4.0).abs() < 0.001);
    }

    #[test]
    fn text_shadow_custom_color() {
        let color = Color::from_rgba(0.0, 0.0, 0.0, 0.5);
        let shadow = TextShadow::new(color, [1.0, 1.0]);
        assert_eq!(shadow.color.a, 0.5);
    }

    // === TextOutline Tests ===

    #[test]
    fn text_outline_new() {
        let outline = TextOutline::new(Color::BLACK, 1.5);
        assert_eq!(outline.color, Color::BLACK);
        assert!((outline.width - 1.5).abs() < 0.001);
    }

    #[test]
    fn text_outline_custom_color() {
        let outline = TextOutline::new(Color::WHITE, 2.0);
        assert_eq!(outline.color, Color::WHITE);
        assert!((outline.width - 2.0).abs() < 0.001);
    }

    // === TextContent Shadow/Outline Tests ===

    #[test]
    fn text_content_shadow() {
        let content = TextContent::new("Test")
            .shadow(Color::BLACK, [2.0, 2.0]);

        assert!(content.shadow.is_some());
        let shadow = content.shadow.unwrap();
        assert_eq!(shadow.offset, [2.0, 2.0]);
        assert_eq!(shadow.blur, 0.0);
    }

    #[test]
    fn text_content_shadow_blur() {
        let content = TextContent::new("Test")
            .shadow_blur(Color::BLACK, [3.0, 3.0], 4.0);

        assert!(content.shadow.is_some());
        let shadow = content.shadow.unwrap();
        assert_eq!(shadow.offset, [3.0, 3.0]);
        assert!((shadow.blur - 4.0).abs() < 0.001);
    }

    #[test]
    fn text_content_outline() {
        let content = TextContent::new("Test")
            .outline(Color::BLACK, 1.5);

        assert!(content.outline.is_some());
        let outline = content.outline.unwrap();
        assert_eq!(outline.color, Color::BLACK);
        assert!((outline.width - 1.5).abs() < 0.001);
    }

    #[test]
    fn text_content_has_effects() {
        let plain = TextContent::new("Test");
        assert!(!plain.has_effects());

        let with_shadow = TextContent::new("Test")
            .shadow(Color::BLACK, [2.0, 2.0]);
        assert!(with_shadow.has_effects());

        let with_outline = TextContent::new("Test")
            .outline(Color::BLACK, 1.0);
        assert!(with_outline.has_effects());

        let with_both = TextContent::new("Test")
            .shadow(Color::BLACK, [2.0, 2.0])
            .outline(Color::WHITE, 1.0);
        assert!(with_both.has_effects());
    }

    #[test]
    fn text_content_default_no_effects() {
        let content = TextContent::default();
        assert!(content.shadow.is_none());
        assert!(content.outline.is_none());
        assert!(!content.has_effects());
    }

    #[test]
    fn text_content_full_builder_chain() {
        let content = TextContent::new("Styled Text")
            .font_size(24.0)
            .color(Color::WHITE)
            .centered()
            .shadow(Color::BLACK.with_alpha(0.6), [2.0, 2.0])
            .outline(Color::BLACK, 1.0);

        assert_eq!(content.text, "Styled Text");
        assert_eq!(content.font_size, 24.0);
        assert_eq!(content.color, Color::WHITE);
        assert_eq!(content.align, TextAlign::Center);
        assert!(content.shadow.is_some());
        assert!(content.outline.is_some());
    }
}
