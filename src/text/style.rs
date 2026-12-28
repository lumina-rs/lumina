//! Text styling options for stylized UI rendering.

use super::TextTransform;
use crate::backend::buffers::GlyphLayer;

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
#[non_exhaustive]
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
    /// Letter spacing (tracking) in logical pixels.
    pub letter_spacing: f32,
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
            letter_spacing: 0.0,
        }
    }

    /// Builds a text style by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this text style by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }

    /// Sets the fill color.
    #[inline]
    pub const fn fill(mut self, color: [f32; 4]) -> Self {
        self.fill = color;
        self
    }

    /// Sets the outline/stroke color and width.
    ///
    /// The outline is a ring that grows **outward only** and renders
    /// **under the fill** — the fill's edge never moves, and no stroke lies
    /// under the glyph, so a translucent fill shows what is behind it and a
    /// transparent fill draws hollow text. CSS `-webkit-text-stroke` centers
    /// its stroke on the glyph edge instead (half of it eats into the fill),
    /// so to match a CSS stroke use half its width: `width ≈ css_width / 2`.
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

    /// Sets the letter spacing (tracking) in logical pixels.
    #[inline]
    pub const fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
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

    /// The layers a glyph in this style paints, in the order a run paints
    /// them ([`GlyphLayer::PAINT_ORDER`]); a layer with no paint is left out.
    pub fn layers(&self) -> impl Iterator<Item = GlyphLayer> {
        let shadow = self.shadow_color[3] > 0.0;
        let outline = self.outline_width > 0.0 && self.outline_color[3] > 0.0;
        GlyphLayer::PAINT_ORDER
            .into_iter()
            .filter(move |layer| match layer {
                GlyphLayer::Shadow => shadow,
                GlyphLayer::Outline => outline,
                GlyphLayer::Fill => true,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_style_new_defaults() {
        let style = TextStyle::new();
        assert_eq!(style.fill, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(style.outline_color, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(style.outline_width, 0.0);
        assert_eq!(style.shadow_color, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(style.shadow_offset, [0.0, 0.0]);
        assert_eq!(style.shadow_blur, 0.0);
    }

    #[test]
    fn a_style_paints_the_layers_it_has_paint_for_shadow_first() {
        let layers = |style: TextStyle| style.layers().collect::<Vec<_>>();
        assert_eq!(layers(TextStyle::new()), [GlyphLayer::Fill]);
        let both = TextStyle::new()
            .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0])
            .outline([0.0, 0.0, 0.0, 1.0], 1.0);
        assert_eq!(
            layers(both),
            [GlyphLayer::Shadow, GlyphLayer::Outline, GlyphLayer::Fill]
        );
        let clear_outline = TextStyle::new().outline([0.0, 0.0, 0.0, 0.0], 3.0);
        assert_eq!(layers(clear_outline), [GlyphLayer::Fill]);
    }

    #[test]
    fn text_style_default_trait() {
        let style = TextStyle::default();
        assert_eq!(style.fill, [1.0, 1.0, 1.0, 1.0]);
    }

    #[test]
    fn text_style_fill_builder() {
        let style = TextStyle::new().fill([1.0, 0.0, 0.0, 1.0]);
        assert_eq!(style.fill, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn text_style_outline_builder() {
        let style = TextStyle::new().outline([0.0, 0.0, 0.0, 1.0], 2.5);
        assert_eq!(style.outline_color, [0.0, 0.0, 0.0, 1.0]);
        assert!((style.outline_width - 2.5).abs() < 0.001);
    }

    #[test]
    fn text_style_shadow_builder() {
        let style = TextStyle::new().shadow([0.0, 0.0, 0.0, 0.5], [3.0, 4.0]);
        assert_eq!(style.shadow_color, [0.0, 0.0, 0.0, 0.5]);
        assert_eq!(style.shadow_offset, [3.0, 4.0]);
        assert_eq!(style.shadow_blur, 0.0); // shadow() sets blur to 0
    }

    #[test]
    fn text_style_shadow_blur_builder() {
        let style = TextStyle::new().shadow_blur([0.0, 0.0, 0.0, 0.5], [2.0, 2.0], 5.0);
        assert_eq!(style.shadow_color, [0.0, 0.0, 0.0, 0.5]);
        assert_eq!(style.shadow_offset, [2.0, 2.0]);
        assert!((style.shadow_blur - 5.0).abs() < 0.001);
    }

    #[test]
    fn text_style_transform_builder() {
        let transform = TextTransform::italic(-0.3);
        let style = TextStyle::new().transform(transform);
        assert!((style.transform.skew + 0.3).abs() < 0.001);
    }

    #[test]
    fn text_style_italic_builder() {
        let style = TextStyle::new().italic(-0.25);
        assert!((style.transform.skew + 0.25).abs() < 0.001);
    }

    #[test]
    fn text_style_has_effects_no_effects() {
        let style = TextStyle::new();
        assert!(!style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_outline() {
        let style = TextStyle::new().outline([0.0, 0.0, 0.0, 1.0], 1.0);
        assert!(style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_shadow() {
        let style = TextStyle::new().shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0]);
        assert!(style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_transparent_shadow() {
        // Shadow with 0 alpha should not count as an effect
        let style = TextStyle::new().shadow([0.0, 0.0, 0.0, 0.0], [2.0, 2.0]);
        assert!(!style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_skew() {
        let style = TextStyle::new().italic(-0.2);
        assert!(style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_rotation() {
        let style = TextStyle::new().transform(TextTransform::rotated(0.5));
        assert!(style.has_effects());
    }

    #[test]
    fn text_style_has_effects_with_scale() {
        let style = TextStyle::new().transform(TextTransform::scaled(1.5, 1.0));
        assert!(style.has_effects());
    }

    #[test]
    fn text_style_has_effects_identity_scale_no_effect() {
        let style = TextStyle::new().transform(TextTransform::scaled(1.0, 1.0));
        assert!(!style.has_effects());
    }

    #[test]
    fn text_style_builder_chain() {
        let style = TextStyle::new()
            .fill([1.0, 0.5, 0.0, 1.0])
            .outline([0.0, 0.0, 0.0, 1.0], 1.5)
            .shadow_blur([0.0, 0.0, 0.0, 0.4], [2.0, 3.0], 4.0)
            .italic(-0.2);

        assert_eq!(style.fill, [1.0, 0.5, 0.0, 1.0]);
        assert!((style.outline_width - 1.5).abs() < 0.001);
        assert_eq!(style.shadow_offset, [2.0, 3.0]);
        assert!((style.shadow_blur - 4.0).abs() < 0.001);
        assert!(style.transform.skew < 0.0);
        assert!(style.has_effects());
    }
}
