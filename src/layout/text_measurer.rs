//! Text measurement trait for layout integration.
//!
//! This module provides the [`TextMeasurer`] trait that allows the layout system
//! to measure text dimensions during layout computation.

/// Trait for measuring text dimensions during layout.
///
/// Implement this trait to provide text measurement for [`ViewTree::compute_layout_with_text`](super::ViewTree::compute_layout_with_text).
/// The [`TextRenderer`](crate::text::TextRenderer) type implements this trait when the `text`
/// feature is enabled.
///
/// # Example
///
/// ```ignore
/// use lumina::layout::TextMeasurer;
///
/// struct MockMeasurer;
///
/// impl TextMeasurer for MockMeasurer {
///     fn measure_text(
///         &mut self,
///         text: &str,
///         font_size: f32,
///         line_height: f32,
///         max_width: Option<f32>,
///         font_weight: Option<u16>,
///         font_family: Option<&str>,
///     ) -> (f32, f32) {
///         // Simple mock: width = chars * font_size * 0.6, height = line_height
///         let width = text.len() as f32 * font_size * 0.6;
///         (width, line_height)
///     }
/// }
/// ```
pub trait TextMeasurer {
    /// Measures text dimensions.
    ///
    /// Returns `(width, height)` in logical pixels for the given text
    /// at the specified font size and line height.
    ///
    /// # Arguments
    ///
    /// * `text` - The text string to measure
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - If provided, text wraps to this width
    /// * `font_weight` - Font weight (100–900), or `None` for default (400)
    /// * `font_family` - Font family name, or `None` for system default
    ///
    /// # Returns
    ///
    /// A tuple of `(width, height)` in logical pixels.
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
    ) -> (f32, f32);

    /// Measures text with optional styled spans, font style, and OpenType
    /// features.
    ///
    /// Defaults to [`measure_text`](Self::measure_text) so mock or minimal
    /// measurers continue to work without implementing rich text shaping.
    #[allow(clippy::too_many_arguments)]
    fn measure_rich_text(
        &mut self,
        text: &str,
        _spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        _font_style: Option<crate::api::FontStyle>,
        _font_features: Option<&crate::api::FontFeatures>,
    ) -> (f32, f32) {
        self.measure_text(
            text,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
        )
    }

    /// Measures text with optional styled spans, font style, OpenType features,
    /// and run-level letter spacing (in logical pixels).
    ///
    /// Defaults to [`measure_rich_text`](Self::measure_rich_text) plus a
    /// per-character tracking estimate when `letter_spacing != 0.0`, so mock
    /// measurers continue to work without overriding this method.
    #[allow(clippy::too_many_arguments)]
    fn measure_text_styled(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
        letter_spacing: f32,
    ) -> (f32, f32) {
        let (w, h) = self.measure_rich_text(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
        );
        if letter_spacing != 0.0 {
            let extra = text.chars().count() as f32 * letter_spacing;
            ((w + extra).max(0.0), h)
        } else {
            (w, h)
        }
    }

    /// Identifies the fonts this measurer measures with. It must change
    /// whenever they change (a font is loaded): layout caches every text
    /// run's size, and a different value tells it those sizes were measured
    /// against other fonts. A measurer whose fonts never change keeps the
    /// default.
    fn font_generation(&self) -> u64 {
        0
    }
}

/// Delegating impl allowing measurer references (including `&mut dyn
/// TextMeasurer`) to be used where `M: TextMeasurer` is required.
///
/// This enables `OverlayResolver::resolve()` (which receives `&mut dyn TextMeasurer`)
/// to call `ViewTree::compute_layout_with_text()` (which requires `M: TextMeasurer`).
impl<M: TextMeasurer + ?Sized> TextMeasurer for &mut M {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
    ) -> (f32, f32) {
        (**self).measure_text(
            text,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
        )
    }

    fn measure_rich_text(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> (f32, f32) {
        (**self).measure_rich_text(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
        )
    }

    fn measure_text_styled(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
        letter_spacing: f32,
    ) -> (f32, f32) {
        (**self).measure_text_styled(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
            letter_spacing,
        )
    }

    fn font_generation(&self) -> u64 {
        (**self).font_generation()
    }
}

/// Delegating impl for boxed measurers, so an owned `Box<dyn TextMeasurer>`
/// (e.g. one installed on the `Renderer` in builds without the `text`
/// feature) can drive layout directly.
impl<M: TextMeasurer + ?Sized> TextMeasurer for Box<M> {
    fn measure_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
    ) -> (f32, f32) {
        (**self).measure_text(
            text,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
        )
    }

    fn measure_rich_text(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> (f32, f32) {
        (**self).measure_rich_text(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
        )
    }

    fn measure_text_styled(
        &mut self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        max_width: Option<f32>,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
        letter_spacing: f32,
    ) -> (f32, f32) {
        (**self).measure_text_styled(
            text,
            spans,
            font_size,
            line_height,
            max_width,
            font_weight,
            font_family,
            font_style,
            font_features,
            letter_spacing,
        )
    }

    fn font_generation(&self) -> u64 {
        (**self).font_generation()
    }
}
