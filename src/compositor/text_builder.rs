//! Builder for queuing text via the high-level text API.
//!
//! The [`TextBuilder`] provides a fluent API for configuring text before
//! adding it to the compositor's render queue.
//!
//! # Example
//!
//! ```ignore
//! compositor.text("Hello, World!")
//!     .at(10.0, 10.0)
//!     .size(24.0)
//!     .color(Color::WHITE)
//!     .queue();
//!
//! // With styled effects (shadow, outline)
//! compositor.text("Styled Text")
//!     .at(10.0, 50.0)
//!     .size(32.0)
//!     .color(Color::WHITE)
//!     .shadow([0.0, 0.0, 0.0, 0.7], [4.0, 4.0])
//!     .outline([0.0, 0.0, 0.0, 1.0], 1.5)
//!     .queue();
//!
//! compositor.render(...)?;  // Text is rendered automatically
//! ```

use crate::api::Color;
use crate::api::text_content::VibrantTextConfig;
use crate::backend::buffers::RenderLayer;
use crate::compositor::Compositor;
use crate::compositor::state::QueuedText;
use crate::text::TextStyle;

/// Builder for configuring text to be queued for rendering.
///
/// Created by [`Compositor::text()`]. Call `.queue()` to add the text
/// to the render queue.
///
/// # Example
///
/// ```ignore
/// use lumina::api::Color;
///
/// compositor.text("Score: 100")
///     .at(10.0, 10.0)
///     .size(32.0)
///     .color(Color::linear_rgb(1.0, 0.8, 0.0))
///     .queue();
/// ```
pub struct TextBuilder<'c> {
    compositor: &'c mut Compositor,
    content: String,
    spans: Vec<crate::api::StyledSpan>,
    position: [f32; 2],
    z_index: f32,
    font_size: f32,
    line_height: f32,
    color: Color,
    paper: Option<Color>,
    max_width: Option<f32>,
    scalable: bool,
    style: Option<TextStyle>,
    clip_bounds: Option<[f32; 4]>,
    vibrant: Option<VibrantTextConfig>,
    font_family: Option<String>,
    letter_spacing: f32,
    font_weight: Option<u16>,
    font_style: Option<crate::api::FontStyle>,
    font_features: Option<crate::api::FontFeatures>,
    font_variations: Option<crate::api::FontVariations>,
    render_layer: RenderLayer,
    direction: crate::api::ResolvedDirection,
    align: crate::api::TextAlign,
    call_order: u32,
}

impl<'c> TextBuilder<'c> {
    /// Creates a new text builder.
    ///
    /// This is called internally by [`Compositor::text()`].
    pub(crate) fn new(compositor: &'c mut Compositor, content: String) -> Self {
        Self {
            compositor,
            content,
            spans: Vec::new(),
            position: [0.0, 0.0],
            z_index: 0.0,
            font_size: 16.0,
            line_height: 20.0,
            color: Color::WHITE,
            paper: None,
            max_width: None,
            scalable: false,
            style: None,
            clip_bounds: None,
            vibrant: None,
            font_family: None,
            letter_spacing: 0.0,
            font_weight: None,
            font_style: None,
            font_features: None,
            font_variations: None,
            render_layer: RenderLayer::Background,
            direction: crate::api::ResolvedDirection::Ltr,
            align: crate::api::TextAlign::Start,
            call_order: 0,
        }
    }

    /// Sets the position for the text (top-left corner).
    ///
    /// Coordinates are in logical pixels. HiDPI scaling is handled automatically.
    #[inline]
    #[must_use]
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.position = [x, y];
        self
    }

    /// Sets the z-index for depth ordering.
    ///
    /// Text with higher z-index values renders in front of text and quads
    /// with lower z-index values. This enables proper layering for modals,
    /// tooltips, and other overlay UI.
    ///
    /// Default is 0.0.
    #[inline]
    #[must_use]
    pub fn z(mut self, z_index: f32) -> Self {
        self.z_index = z_index;
        self
    }

    /// Sets the font size in logical pixels.
    ///
    /// Default is 16.0. Line height is automatically adjusted to 1.25x font size.
    /// A size below zero, an infinite one, or one that is not a number counts
    /// as zero, and text of no size draws nothing.
    #[inline]
    #[must_use]
    pub fn size(mut self, font_size: f32) -> Self {
        self.font_size = font_size;
        // Update line height to match if not explicitly set
        self.line_height = font_size * 1.25;
        self
    }

    /// Sets the line height in logical pixels.
    ///
    /// Default is 1.25x the font size. Call this after [`size()`](Self::size)
    /// if you want a custom line height. A height below zero, an infinite
    /// one, or one that is not a number counts as zero: the text draws about
    /// its line.
    #[inline]
    #[must_use]
    pub fn line_height(mut self, height: f32) -> Self {
        self.line_height = height;
        self
    }

    /// Sets the text color.
    ///
    /// Default is white.
    #[inline]
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// States the solid colour the text is drawn over.
    ///
    /// Where the target blends in linear light (an sRGB or float format),
    /// text drawn with the same coverage as on other targets comes out too
    /// thin when dark on light and too heavy when light on dark. Knowing the
    /// paper, the renderer gives it exactly the weight a blend of encoded
    /// values gives it. Left unset, a paper is assumed from the text's
    /// colour: right for black and white text, approximate for the rest.
    /// Text placed by a [`ViewTree`](crate::layout::ViewTree) has its paper
    /// stated for it wherever it sits on solid fills.
    #[inline]
    #[must_use]
    pub fn paper(mut self, paper: Color) -> Self {
        self.paper = Some(paper);
        self
    }

    /// Sets maximum width for text wrapping.
    ///
    /// If not set, text will not wrap and will render as a single line.
    #[inline]
    #[must_use]
    pub fn max_width(mut self, width: f32) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Enables resolution-independent SDF rendering for this text.
    ///
    /// When enabled, text is rendered using Multi-channel Signed Distance Fields
    /// (MTSDF), which remains sharp at any size. This is ideal for:
    ///
    /// - **Animated text** with dynamic size changes
    /// - **Zoom features** for accessibility
    /// - **Headlines and titles** that may appear at various sizes
    /// - **Game UI** with floating damage numbers
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Size animation works correctly with .scalable()
    /// let animated_size = 20.0 + (time * 4.0).sin() * 8.0;
    /// compositor.text("Pulsing!")
    ///     .at(100.0, 100.0)
    ///     .size(animated_size)
    ///     .scalable()  // Won't exhaust atlas with unique sizes
    ///     .queue();
    /// ```
    ///
    /// # Trade-offs
    ///
    /// SDF text uses more GPU memory (~16MB for the atlas vs ~1MB for raster)
    /// but only caches each glyph once regardless of size. Use `.scalable()`
    /// for text that changes size, and leave it off for static body text.
    ///
    /// # Interactions
    ///
    /// Vibrant text renders through its raster pipeline and ignores this
    /// flag: vibrancy has no SDF variant. Shadows and outlines draw from the
    /// same distance field as the fill, so styled text stays scalable.
    /// Color glyphs (emoji) are multi-color bitmaps or vector paint graphs
    /// rather than monochrome outlines, so they bypass SDF generation and
    /// always render through the color-glyph lane.
    ///
    /// # Feature Requirement
    ///
    /// Requires the `text-sdf` feature to be enabled. If not enabled, this
    /// method still compiles but the text will fall back to raster rendering.
    #[inline]
    #[must_use]
    pub fn scalable(mut self) -> Self {
        self.scalable = true;
        self
    }

    /// Sets clip bounds for scrollable text containers.
    ///
    /// Text glyphs outside these bounds will be clipped. Essential for
    /// scroll views where text content extends beyond the visible area.
    ///
    /// # Arguments
    /// * `x` - Left edge of clip region in logical pixels
    /// * `y` - Top edge of clip region in logical pixels
    /// * `width` - Width of clip region in logical pixels
    /// * `height` - Height of clip region in logical pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Text in a scrollable container
    /// let scroll_offset = 50.0;
    /// compositor.text(&long_text)
    ///     .at(container_x, container_y - scroll_offset)
    ///     .size(16.0)
    ///     .max_width(container_width)
    ///     .clip_bounds(container_x, container_y, container_width, container_height)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn clip_bounds(mut self, x: f32, y: f32, width: f32, height: f32) -> Self {
        self.clip_bounds = Some([x, y, width, height]);
        self
    }

    // =========================================================================
    // Vibrant Text Methods
    // =========================================================================

    /// Enables vibrant (backdrop-adaptive) text rendering with custom configuration.
    ///
    /// Vibrant text automatically adjusts its color based on the luminance
    /// of the backdrop behind it for legible contrast over translucent surfaces.
    ///
    /// # Arguments
    /// * `config` - The vibrant text configuration
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Status")
    ///     .at(200.0, 50.0)
    ///     .size(12.0)
    ///     .vibrant(VibrantTextConfig {
    ///         primary_color: [0.9, 0.95, 1.0, 1.0],   // Slight blue tint
    ///         secondary_color: [0.05, 0.1, 0.15, 1.0], // Dark blue
    ///         lum_min: 0.4,
    ///         lum_max: 0.6,
    ///         contrast_boost: 0.3,
    ///     })
    ///     .queue();
    /// ```
    ///
    /// The vibrant pipeline is created the first time vibrant text renders;
    /// nothing needs enabling ahead of time.
    #[inline]
    #[must_use]
    pub fn vibrant(mut self, config: VibrantTextConfig) -> Self {
        self.vibrant = Some(config);
        self
    }

    /// Enables vibrant text rendering with standard adaptive defaults.
    ///
    /// This is a convenience method that applies sensible defaults:
    /// - White text on dark backgrounds
    /// - Near-black text on light backgrounds
    /// - Contrast-preserving switch at the WCAG equal-contrast linear luminance
    ///   crossover (~0.19) with 1-pixel gradient anti-aliasing
    /// - Moderate contrast boost (0.2)
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Menu Item")
    ///     .at(100.0, 50.0)
    ///     .size(14.0)
    ///     .vibrant_auto()  // Adaptive vibrancy defaults
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn vibrant_auto(mut self) -> Self {
        self.vibrant = Some(VibrantTextConfig::default());
        self
    }

    // =========================================================================
    // Style Methods (shadow, outline, transform)
    // =========================================================================

    /// Adds a hard drop shadow to the text.
    ///
    /// # Arguments
    /// * `color` - Shadow color as [r, g, b, a]
    /// * `offset` - Shadow displacement [x, y] in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Shadow")
    ///     .at(50.0, 50.0)
    ///     .size(32.0)
    ///     .shadow([0.0, 0.0, 0.0, 0.7], [4.0, 4.0])
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn shadow(mut self, color: [f32; 4], offset: [f32; 2]) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.shadow_color = color;
        style.shadow_offset = offset;
        style.shadow_blur = 0.0;
        self
    }

    /// Adds a blurred drop shadow to the text.
    ///
    /// # Arguments
    /// * `color` - Shadow color as [r, g, b, a]
    /// * `offset` - Shadow displacement [x, y] in pixels
    /// * `blur` - Shadow blur radius in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Soft Shadow")
    ///     .at(50.0, 50.0)
    ///     .size(32.0)
    ///     .shadow_blur([0.0, 0.0, 0.0, 0.5], [3.0, 3.0], 4.0)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn shadow_blur(mut self, color: [f32; 4], offset: [f32; 2], blur: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.shadow_color = color;
        style.shadow_offset = offset;
        style.shadow_blur = blur;
        self
    }

    /// Adds an outline/stroke to the text.
    ///
    /// # Arguments
    /// * `color` - Outline color as [r, g, b, a]
    /// * `width` - Outline thickness in pixels
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Outlined")
    ///     .at(50.0, 50.0)
    ///     .size(32.0)
    ///     .outline([0.0, 0.0, 0.0, 1.0], 2.0)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn outline(mut self, color: [f32; 4], width: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.outline_color = color;
        style.outline_width = width;
        self
    }

    /// Applies italic skew to the text.
    ///
    /// # Arguments
    /// * `skew` - Skew factor (negative values lean right, typical italic is -0.2)
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Italic")
    ///     .at(50.0, 50.0)
    ///     .size(32.0)
    ///     .italic(-0.2)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn italic(mut self, skew: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.transform.skew = skew;
        self
    }

    /// Applies rotation to the text.
    ///
    /// # Arguments
    /// * `radians` - Rotation angle in radians (positive = counter-clockwise)
    ///
    /// # Example
    ///
    /// ```ignore
    /// compositor.text("Rotated")
    ///     .at(50.0, 50.0)
    ///     .size(32.0)
    ///     .rotation(-0.1)  // Slight clockwise tilt
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn rotation(mut self, radians: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.transform.rotation = radians;
        self
    }

    /// Applies scale to the text.
    ///
    /// Use this for animating text size without exhausting the glyph atlas.
    /// Unlike changing font size (which creates new cache entries), scaling
    /// reuses existing cached glyphs and transforms them on the GPU.
    ///
    /// # Arguments
    /// * `x` - Horizontal scale factor (1.0 = normal)
    /// * `y` - Vertical scale factor (1.0 = normal)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Animate text size with a spring
    /// let scale = spring.position().x;  // e.g., 0.8 to 1.2
    /// compositor.text("Pulsing!")
    ///     .at(100.0, 100.0)
    ///     .size(24.0)
    ///     .scale(scale, scale)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn scale(mut self, x: f32, y: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.transform.scale = (x, y);
        self
    }

    /// Sets the pivot for skew and rotation.
    ///
    /// The pivot is relative to each glyph's top-left corner. By default
    /// glyphs pivot on their left edge at the baseline, so italic leans the
    /// run about the line it sits on. Use this to pivot on another point.
    ///
    /// # Arguments
    /// * `x` - Horizontal offset from the glyph's corner
    /// * `y` - Vertical offset from the glyph's corner
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Rotate around the center of the text
    /// compositor.text("Centered Rotation")
    ///     .at(100.0, 100.0)
    ///     .size(24.0)
    ///     .transform_origin(50.0, 12.0)  // Approximate center
    ///     .rotation(0.5)
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn transform_origin(mut self, x: f32, y: f32) -> Self {
        let base = self.make_base_style();
        let style = self.style.get_or_insert(base);
        style.transform.origin = Some((x, y));
        self
    }

    /// Sets the font family name for this text.
    ///
    /// Accepts either a concrete family name or a CSS generic family
    /// (`"monospace"`, `"serif"`, `"sans-serif"`, `"cursive"`, `"fantasy"`,
    /// case-insensitive). Unknown or unavailable names fall back to the
    /// default sans-serif family.
    #[inline]
    pub fn font_family(mut self, family: impl Into<String>) -> Self {
        self.font_family = Some(family.into());
        self
    }

    /// Sets the letter spacing (tracking) in logical pixels.
    ///
    /// Positive values spread characters apart, negative values tighten them.
    #[inline]
    #[must_use]
    pub fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
        self
    }

    /// Sets the font weight as a numeric value (100-900).
    ///
    /// Common values: 100 (Thin), 400 (Normal), 700 (Bold), 900 (Black).
    #[inline]
    #[must_use]
    pub fn font_weight(mut self, weight: u16) -> Self {
        self.font_weight = Some(weight);
        self
    }

    /// Sets the font style (Normal, Italic, Oblique).
    ///
    /// When set to Italic, the font matcher resolves the actual italic typeface
    /// from the font family, providing true italic letterforms.
    #[inline]
    #[must_use]
    pub fn font_style(mut self, style: crate::api::FontStyle) -> Self {
        self.font_style = Some(style);
        self
    }

    /// Sets OpenType font features for this text.
    ///
    /// Features are applied during text shaping. The font must support
    /// the requested features for them to have any visible effect.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::FontFeatures;
    ///
    /// compositor.text("0123456789")
    ///     .at(10.0, 10.0)
    ///     .size(24.0)
    ///     .font_features(FontFeatures::new().tabular_figures().slashed_zero())
    ///     .queue();
    /// ```
    #[inline]
    #[must_use]
    pub fn font_features(mut self, features: crate::api::FontFeatures) -> Self {
        self.font_features = Some(features);
        self
    }

    /// Sets variable font axis overrides (`wght`, `opsz`, `wdth`, `GRAD`, etc.)
    /// for this text.
    #[inline]
    #[must_use]
    pub fn font_variations(mut self, variations: crate::api::FontVariations) -> Self {
        self.font_variations = Some(variations);
        self
    }

    /// Sets per-range styled spans over UTF-8 byte ranges of the text.
    #[inline]
    #[must_use]
    pub fn spans(mut self, spans: impl IntoIterator<Item = crate::api::StyledSpan>) -> Self {
        self.spans = spans.into_iter().collect();
        self
    }

    /// Sets the render layer for this text.
    ///
    /// Controls when this text is rendered relative to other content:
    /// - [`RenderLayer::Background`] — before backdrop blur (default)
    /// - [`RenderLayer::Foreground`] — after backdrop blur
    /// - [`RenderLayer::Overlay`] — always on top (inspector, tooltips)
    #[inline]
    #[must_use]
    pub fn layer(mut self, layer: RenderLayer) -> Self {
        self.render_layer = layer;
        self
    }

    /// Creates a base TextStyle from current color.
    fn make_base_style(&self) -> TextStyle {
        TextStyle::new().fill(self.color.into())
    }

    /// Sets the paragraph inline direction for shaping and logical alignment.
    pub fn direction(mut self, direction: crate::api::ResolvedDirection) -> Self {
        self.direction = direction;
        self
    }

    /// Sets logical horizontal text alignment within `max_width`.
    pub fn align(mut self, align: crate::api::TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Sets the flat-path verb call order so overlay text sorts with its
    /// companion quads at equal `z`.
    #[cfg(feature = "profiler")]
    #[inline]
    #[must_use]
    pub(crate) fn call_order(mut self, order: u32) -> Self {
        self.call_order = order;
        self
    }

    /// Queues this text for rendering.
    ///
    /// The text will be rendered when [`Compositor::render()`] is called.
    /// Queued text is automatically cleared after rendering.
    ///
    /// If high-level text support is not enabled (via [`CompositorBuilder::with_text()`](super::CompositorBuilder::with_text)),
    /// the text is silently ignored during rendering. Use [`Compositor::has_text_support()`]
    /// to check if text support is available.
    pub fn queue(mut self) {
        // If style exists, sync fill color with the color field
        if let Some(ref mut style) = self.style {
            style.fill = self.color.into();
        }
        self.compositor.state.text.queued_text.push(QueuedText {
            content: self.content,
            spans: self.spans,
            position: self.position,
            z_index: self.z_index,
            font_size: self.font_size,
            line_height: self.line_height,
            color: self.color,
            paper: self.paper,
            max_width: self.max_width,
            scalable: self.scalable,
            style: self.style,
            clip_bounds: self.clip_bounds,
            vibrant: self.vibrant,
            render_layer: self.render_layer,
            font_family: self.font_family,
            letter_spacing: self.letter_spacing,
            font_weight: self.font_weight,
            font_style: self.font_style,
            font_features: self.font_features,
            font_variations: self.font_variations,
            text_scale: 1.0,
            rotation: 0.0,
            // `max_width` is the builder's wrap width. Shaping honours a width
            // only for `Wrap`, and with no width there is nothing to wrap
            // against, so the run stays on one line.
            overflow: crate::api::TextOverflow::Wrap { max_lines: None },
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            overlay_index: None,
            view_key: None,
            edit_text_id: None,
            edit_info: None,
            direction: self.direction,
            align: self.align,
            paragraph_direction: Some(self.direction),
            align_in_buffer: true,
            call_order: self.call_order,
            plane_3d: None,
            clip_shapes: Vec::new(),
            prepared_stencil_range: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_builder_default_values() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        let builder = TextBuilder::new(&mut compositor, "Hello".to_string());

        // Check defaults through the queued text
        builder.queue();

        assert_eq!(compositor.queued_text_count(), 1);
        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.content, "Hello");
        assert_eq!(queued.position, [0.0, 0.0]);
        assert_eq!(queued.font_size, 16.0);
        assert_eq!(queued.line_height, 20.0);
        assert_eq!(queued.color, Color::WHITE);
        assert!(queued.max_width.is_none());
        assert!(!queued.scalable);
    }

    #[test]
    fn text_builder_at_sets_position() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Test").at(100.0, 200.0).queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.position, [100.0, 200.0]);
    }

    #[test]
    fn text_builder_size_sets_font_size_and_line_height() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Test").size(24.0).queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_size, 24.0);
        assert_eq!(queued.line_height, 30.0); // 24.0 * 1.25
    }

    #[test]
    fn text_builder_line_height_overrides_auto() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Test").size(24.0).line_height(32.0).queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_size, 24.0);
        assert_eq!(queued.line_height, 32.0);
    }

    #[test]
    fn text_builder_color_sets_color() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Test")
            .color(Color::linear_rgb(1.0, 0.0, 0.0))
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.color, Color::linear_rgb(1.0, 0.0, 0.0));
    }

    #[cfg(feature = "text")]
    #[test]
    fn text_builder_max_width_wraps() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor
            .text("The quick brown fox jumps over the lazy dog, and over it again.")
            .max_width(200.0)
            .queue();

        // Shaped the way a frame shapes queued text.
        let mut renderer = crate::text::TextRenderer::new();
        let buffer = crate::compositor::render::text_helpers::create_text_buffer(
            &mut renderer,
            &compositor.state.text.queued_text[0],
        );
        let line_widths: Vec<f32> = buffer
            .layout
            .lines()
            .map(|line| {
                let m = line.metrics();
                (m.advance - m.hanging_advance) / buffer.scale_factor
            })
            .collect();
        assert!(
            line_widths.len() > 1,
            "text wider than its max_width stayed on one line: {line_widths:?}"
        );
        assert!(
            line_widths.iter().all(|&w| w <= 200.0),
            "a wrapped line overran the 200 px max_width: {line_widths:?}"
        );
    }

    #[cfg(feature = "text")]
    #[test]
    fn text_builder_without_max_width_stays_on_one_line() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor
            .text("The quick brown fox jumps over the lazy dog, and over it again.")
            .queue();

        let mut renderer = crate::text::TextRenderer::new();
        let buffer = crate::compositor::render::text_helpers::create_text_buffer(
            &mut renderer,
            &compositor.state.text.queued_text[0],
        );
        assert_eq!(buffer.line_count(), 1);
    }

    #[test]
    fn text_builder_fluent_chain() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Hello, World!")
            .at(50.0, 100.0)
            .size(32.0)
            .line_height(40.0)
            .color(Color::linear(0.0, 1.0, 0.0, 0.8))
            .max_width(300.0)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.content, "Hello, World!");
        assert_eq!(queued.position, [50.0, 100.0]);
        assert_eq!(queued.font_size, 32.0);
        assert_eq!(queued.line_height, 40.0);
        assert_eq!(queued.color, Color::linear(0.0, 1.0, 0.0, 0.8));
        assert_eq!(queued.max_width, Some(300.0));
    }

    #[test]
    fn text_builder_multiple_queues() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("First").at(0.0, 0.0).queue();
        compositor.text("Second").at(0.0, 50.0).queue();
        compositor.text("Third").at(0.0, 100.0).queue();

        assert_eq!(compositor.queued_text_count(), 3);
        assert_eq!(compositor.state.text.queued_text[0].content, "First");
        assert_eq!(compositor.state.text.queued_text[1].content, "Second");
        assert_eq!(compositor.state.text.queued_text[2].content, "Third");
    }

    #[test]
    fn text_builder_scalable() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Scalable").scalable().queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.scalable);
    }

    #[test]
    fn text_builder_scalable_with_size() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        // This is the pattern for animated text sizes
        compositor
            .text("Animated")
            .at(100.0, 100.0)
            .size(24.0)
            .scalable()
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_size, 24.0);
        assert!(queued.scalable);
    }

    #[test]
    fn text_builder_clip_bounds() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Scrollable")
            .at(50.0, 50.0)
            .clip_bounds(100.0, 100.0, 200.0, 300.0)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.clip_bounds, Some([100.0, 100.0, 200.0, 300.0]));
    }

    #[test]
    fn text_builder_no_clip_bounds_by_default() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("No clip").queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.clip_bounds, None);
    }

    #[test]
    fn text_builder_vibrant_auto() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Vibrant").vibrant_auto().queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.vibrant.is_some());
        let config = queued.vibrant.unwrap();
        let expected = VibrantTextConfig::default();
        assert_eq!(config, expected);
        assert_eq!(config.primary_color, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(config.secondary_color, [0.005, 0.005, 0.005, 1.0]);
        assert!((config.lum_min - config.lum_max).abs() < 1e-6);
        assert!((config.lum_min - 0.1903).abs() < 0.001);
    }

    #[test]
    fn text_builder_vibrant_custom() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Custom Vibrant")
            .vibrant(VibrantTextConfig {
                primary_color: [0.9, 0.95, 1.0, 1.0],
                secondary_color: [0.05, 0.1, 0.15, 1.0],
                lum_min: 0.4,
                lum_max: 0.6,
                contrast_boost: 0.3,
            })
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.vibrant.is_some());
        let config = queued.vibrant.unwrap();
        assert_eq!(config.primary_color, [0.9, 0.95, 1.0, 1.0]);
        assert!((config.lum_min - 0.4).abs() < 0.001);
    }

    #[test]
    fn text_builder_no_vibrant_by_default() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("No vibrant").queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.vibrant.is_none());
    }

    #[test]
    fn text_builder_vibrant_with_other_options() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Combined")
            .at(100.0, 200.0)
            .size(24.0)
            .z(10.0)
            .vibrant_auto()
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.position, [100.0, 200.0]);
        assert_eq!(queued.font_size, 24.0);
        assert!((queued.z_index - 10.0).abs() < 0.001);
        assert!(queued.vibrant.is_some());
    }

    #[test]
    fn text_builder_rotation() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Rotated").rotation(-0.1).queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.style.is_some());
        let style = queued.style.as_ref().unwrap();
        assert!((style.transform.rotation + 0.1).abs() < 0.001);
    }

    #[test]
    fn text_builder_scale() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Scaled").scale(1.5, 2.0).queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.style.is_some());
        let style = queued.style.as_ref().unwrap();
        assert_eq!(style.transform.scale, (1.5, 2.0));
    }

    #[test]
    fn text_builder_transform_origin() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Origin")
            .transform_origin(10.0, 20.0)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.style.is_some());
        let style = queued.style.as_ref().unwrap();
        assert_eq!(style.transform.origin, Some((10.0, 20.0)));
    }

    #[test]
    fn text_builder_combined_transforms() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("All Transforms")
            .italic(-0.2)
            .rotation(0.1)
            .scale(1.2, 1.2)
            .transform_origin(5.0, 10.0)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert!(queued.style.is_some());
        let style = queued.style.as_ref().unwrap();
        assert!((style.transform.skew + 0.2).abs() < 0.001);
        assert!((style.transform.rotation - 0.1).abs() < 0.001);
        assert_eq!(style.transform.scale, (1.2, 1.2));
        assert_eq!(style.transform.origin, Some((5.0, 10.0)));
    }

    #[test]
    fn text_builder_layer_defaults_to_background() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Default layer").queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.render_layer, RenderLayer::Background);
    }

    #[test]
    fn text_builder_layer_sets_render_layer() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Overlay text")
            .layer(RenderLayer::Overlay)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.render_layer, RenderLayer::Overlay);
    }

    #[test]
    fn text_builder_layer_foreground() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Foreground")
            .layer(RenderLayer::Foreground)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.render_layer, RenderLayer::Foreground);
    }

    #[test]
    fn text_builder_font_style_italic() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Italic")
            .font_style(crate::api::FontStyle::Italic)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_style, Some(crate::api::FontStyle::Italic));
    }

    #[test]
    fn text_builder_font_style_none_by_default() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor.text("Normal").queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_style, None);
    }

    #[test]
    fn text_builder_font_style_with_weight() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);

        compositor
            .text("Bold Italic")
            .font_weight(700)
            .font_style(crate::api::FontStyle::Italic)
            .queue();

        let queued = &compositor.state.text.queued_text[0];
        assert_eq!(queued.font_weight, Some(700));
        assert_eq!(queued.font_style, Some(crate::api::FontStyle::Italic));
    }
}
