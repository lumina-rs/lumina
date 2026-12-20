//! Raster buffer preparation (plain, styled, rich) and measurement.

use cosmic_text::Buffer;

use super::*;

/// Options controlling plain raster text preparation in
/// [`TextRenderer::prepare_buffer_with_options`].
///
/// Combines letter spacing and affine transforms (skew, rotation, scale,
/// pivot) so they compose cleanly in a single call.
///
/// # Example
///
/// ```ignore
/// use lumina::text::{TextPrepareOptions, TextTransform};
///
/// let options = TextPrepareOptions::new()
///     .letter_spacing(1.5)
///     .transform(TextTransform::scaled(1.2, 1.2))
///     .italic(-0.25);
/// let instances = text_renderer.prepare_buffer_with_options(
///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], options,
/// );
/// ```
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct TextPrepareOptions {
    /// Additional horizontal advance after each glyph (spaces counted) in
    /// logical pixels, matching layout measurement.
    pub letter_spacing: f32,
    /// Affine transform (skew, rotation, scale, and pivot) applied to glyphs.
    pub transform: TextTransform,
}

impl Default for TextPrepareOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TextPrepareOptions {
    /// Creates default options with zero letter spacing and an identity
    /// transform.
    pub const fn new() -> Self {
        Self {
            letter_spacing: 0.0,
            transform: TextTransform::new(),
        }
    }

    /// Sets the letter spacing (tracking) in logical pixels.
    #[inline]
    pub const fn letter_spacing(mut self, spacing: f32) -> Self {
        self.letter_spacing = spacing;
        self
    }

    /// Sets the affine transform (skew, rotation, scale, and pivot).
    #[inline]
    pub const fn transform(mut self, transform: TextTransform) -> Self {
        self.transform = transform;
        self
    }

    /// Sets italic skew on the transform, preserving other transform fields.
    #[inline]
    pub const fn italic(mut self, skew: f32) -> Self {
        self.transform.skew = skew;
        self
    }
}

/// Result of preparing a plain raster text run: monochrome mask glyphs and
/// RGBA color glyphs separated into their respective lanes.
pub(crate) struct PreparedPlainText {
    pub mask: Vec<TextInstance>,
    pub color: Vec<TextInstance>,
}

/// Result of preparing a styled raster text run: styled mask glyphs (outline /
/// shadow) and unstyled RGBA color glyphs (carrying only transform and alpha).
pub(crate) struct PreparedStyledText {
    pub styled: Vec<StyledTextInstance>,
    pub color: Vec<TextInstance>,
}

/// `glyphs`, one instance each, repeated a layer at a time in the order a run
/// in `style` paints them.
pub(super) fn in_paint_order<T: Copy>(
    glyphs: &[T],
    style: &TextStyle,
    on_layer: impl Fn(T, GlyphLayer) -> T,
) -> Vec<T> {
    let on_layer = &on_layer;
    style
        .layers()
        .flat_map(|layer| glyphs.iter().map(move |&glyph| on_layer(glyph, layer)))
        .collect()
}

/// Builds a [`TextInstance`] from a logical-pixel raster quad and optional
/// affine transform.
pub(super) fn build_plain_instance(
    quad: RasterQuad,
    origin: [f32; 2],
    transform: TextTransform,
    color: [f32; 4],
) -> TextInstance {
    if transform.is_identity() {
        return TextInstance::new(quad.position, quad.size, quad.uv, color);
    }

    let (scale_x, scale_y) = transform.scale;
    // Scale offsets from the snapped run origin rather than the page corner so
    // kerning stays proportional as the run grows or shrinks.
    let glyph_x = origin[0] + (quad.position[0] - origin[0]) * scale_x;
    let glyph_y = origin[1] + (quad.position[1] - origin[1]) * scale_y;
    let glyph_w = quad.size[0] * scale_x;
    let glyph_h = quad.size[1] * scale_y;

    // Default pivot is the glyph's left edge on the baseline (`quad.baseline`
    // below the quad's top-left corner), so skew leans every glyph about the
    // line it sits on, as an oblique face does.
    let pivot = match transform.origin {
        None => [0.0, quad.baseline * scale_y],
        Some((x, y)) => [x * scale_x, y * scale_y],
    };

    // Scale is applied CPU-side above; pass only skew and rotation to the shader.
    TextInstance::with_transform(
        [glyph_x, glyph_y],
        [glyph_w, glyph_h],
        quad.uv,
        color,
        [transform.skew, transform.rotation, 1.0, 1.0],
        pivot,
    )
}

impl TextRenderer {
    /// Prepares text for rendering by rasterizing glyphs and uploading to the atlas.
    ///
    /// Returns a list of TextInstance quads ready for GPU rendering. All coordinates
    /// in the returned instances are in **logical pixels**, matching the position
    /// parameter. The compositor will handle scaling to physical pixels.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Atlas Residency
    ///
    /// The instances hold their glyphs' places in `atlas`, which keeps them
    /// only through the frame they were prepared in: after
    /// [`GlyphAtlas::end_frame`], which the compositor calls at the end of each
    /// render call, a full atlas may give those places to another frame's
    /// glyphs. Prepare instances in each frame that draws them.
    ///
    /// A glyph is left out only when the glyphs one frame draws fill the atlas
    /// at its maximum size, or the glyph alone is larger than it; the
    /// compositor counts it as [`Dropped::Glyph`](crate::Dropped::Glyph), and
    /// it is rasterized once, not every frame it is missing. Animating size
    /// with [`TextTransform::scaled()`] rather than font size keeps that set
    /// small.
    ///
    /// # Large Text
    ///
    /// A glyph drawn larger than
    /// [`MAX_RASTER_PX_PER_EM`](crate::text::MAX_RASTER_PX_PER_EM) device pixels
    /// per em is not rasterized at its size: its instance draws the raster of
    /// that size, stretched, so its `size` is larger than the texels its `uv`
    /// spans. The compositor counts it as
    /// [`Degraded::Glyph`](crate::Degraded::Glyph).
    pub fn prepare_buffer(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        self.prepare_buffer_with_options(
            buffer,
            atlas,
            queue,
            position,
            color,
            TextPrepareOptions::default(),
        )
    }

    /// Resolves `key` into either the mask atlas or (when `color_atlas` is
    /// provided and the glyph produces color pixels) the RGBA color atlas.
    pub(super) fn resolve_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        key: GlyphKey,
    ) -> Option<ResolvedGlyph> {
        if let Some(glyph) = atlas.get(&key) {
            return Some(ResolvedGlyph::Mask(glyph));
        }
        if let Some(ca) = color_atlas.as_deref_mut()
            && let Some(glyph) = ca.get(&key.glyph)
        {
            return Some(ResolvedGlyph::Color(glyph));
        }
        if atlas.refuses(&key)
            || color_atlas
                .as_deref_mut()
                .is_some_and(|ca| ca.refuses(&key.glyph))
        {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self.rasterizer.image(&mut self.font_system, key)?;
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        if image.content == cosmic_text::SwashContent::Color
            && let Some(ca) = color_atlas
        {
            self.glyphs_rasterized += 1;
            let pixels = match image.source {
                swash::scale::Source::ColorOutline(_) => {
                    srgb_premul_to_linear_premul_srgb(&image.data)
                }
                _ => straight_srgb_to_linear_premul_srgb(&image.data),
            };
            return match ca.insert(queue, key.glyph, placement, &pixels) {
                Ok(glyph) => Some(ResolvedGlyph::Color(glyph)),
                Err(_) => {
                    self.skipped_glyphs += 1;
                    None
                }
            };
        }
        self.glyphs_rasterized += 1;
        match atlas.insert(queue, key, placement, &coverage(image)) {
            Ok(glyph) => Some(ResolvedGlyph::Mask(glyph)),
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// Prepares plain raster text for rendering with [`TextPrepareOptions`]
    /// (letter spacing and/or affine transforms).
    ///
    /// Instances are returned in layout glyph order with coordinates in
    /// **logical pixels**. See [`prepare_buffer`](Self::prepare_buffer) for
    /// atlas residency and large-text behavior.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::text::TextPrepareOptions;
    ///
    /// let options = TextPrepareOptions::new()
    ///     .letter_spacing(1.5)
    ///     .italic(-0.3);
    /// let instances = text_renderer.prepare_buffer_with_options(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], options,
    /// );
    /// ```
    pub fn prepare_buffer_with_options(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        options: TextPrepareOptions,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_rich(
            buffer,
            atlas,
            None,
            queue,
            position,
            color,
            options,
            &crate::text::spans::ResolvedSpans::default(),
        )
        .mask
    }

    /// Prepares plain raster glyph instances, applying `options`, resolving
    /// per-glyph span colors from `resolved` via each glyph's `metadata` slot,
    /// and routing RGBA color glyphs into `color_atlas` when provided.
    pub(crate) fn prepare_buffer_rich(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        options: TextPrepareOptions,
        resolved: &crate::text::spans::ResolvedSpans,
    ) -> PreparedPlainText {
        let mut mask = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            let line = buffer.lines.get(run.line_i);
            let mut visible_index = 0usize;
            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| crate::text::bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let spacing_offset = visible_index as f32 * options.letter_spacing;
                visible_index += 1;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, color)
                } else {
                    color
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        mask.push(build_plain_instance(
                            quad,
                            origin,
                            options.transform,
                            glyph_color,
                        ));
                    }
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        color_instances.push(build_plain_instance(
                            quad,
                            origin,
                            options.transform,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                        ));
                    }
                }
            }
        }

        PreparedPlainText {
            mask,
            color: color_instances,
        }
    }

    /// Prepares styled text with outline and shadow effects.
    ///
    /// Returns [`StyledTextInstance`] quads for rendering with the
    /// [`StyledTextPipeline`](crate::StyledTextPipeline). Use this for titles, menu text, and
    /// other stylized text that needs outlines or shadows. They come a layer
    /// at a time in the order the run paints them, every glyph in each
    /// ([`GlyphLayer`]), so drawn in order every shadow lies under every ring
    /// and every ring under every fill.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `style` - Text styling (fill, outline, shadow, transform)
    ///
    /// # Example
    /// ```ignore
    /// let style = TextStyle::new()
    ///     .fill([1.0, 1.0, 1.0, 1.0])
    ///     .outline([0.1, 0.1, 0.3, 1.0], 2.0)
    ///     .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0])
    ///     .italic(-0.2);
    ///
    /// let instances = text_renderer.prepare_buffer_styled(
    ///     &buffer, atlas, queue, [100.0, 200.0], style,
    /// );
    /// ```
    pub fn prepare_buffer_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
    ) -> Vec<StyledTextInstance> {
        self.prepare_buffer_rich_styled(
            buffer,
            atlas,
            None,
            queue,
            position,
            style,
            &crate::text::spans::ResolvedSpans::default(),
        )
        .styled
    }

    /// Prepares styled raster glyph instances, resolving per-glyph dilation ink
    /// from `resolved` and tagging each instance's `style` field with its
    /// `glyph.metadata` palette slot (`0` = base, `k >= 1` = `palette[k - 1]`).
    /// Color glyphs bypass outline/shadow effects and emit into `color` with
    /// the run's transform and fill alpha.
    pub(crate) fn prepare_buffer_rich_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        resolved: &crate::text::spans::ResolvedSpans,
    ) -> PreparedStyledText {
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let transform = style.transform;
        let (scale_x, scale_y) = transform.scale;
        let letter_spacing = style.letter_spacing;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            let line = buffer.lines.get(run.line_i);
            let mut visible_index = 0usize;
            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| crate::text::bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let spacing_offset = visible_index as f32 * letter_spacing;
                visible_index += 1;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, style.fill)
                } else {
                    style.fill
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        color_instances.push(build_plain_instance(
                            quad,
                            origin,
                            transform,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                        ));
                    }
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        let uv = quad.uv;

                        let offset_x = quad.position[0] - origin[0];
                        let offset_y = quad.position[1] - origin[1];
                        let glyph_x = origin[0] + offset_x * scale_x;
                        let glyph_y = origin[1] + offset_y * scale_y;
                        let glyph_w = quad.size[0] * scale_x;
                        let glyph_h = quad.size[1] * scale_y;

                        // Calculate padding needed for outline and shadow
                        // The quad needs to be expanded to have room for effects outside the glyph
                        let outline_pad = style.outline_width;
                        let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur;
                        let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur;
                        let pad_x = outline_pad.max(shadow_pad_x);
                        let pad_y = outline_pad.max(shadow_pad_y);

                        // Expanded quad position and size
                        let expanded_x = glyph_x - pad_x;
                        let expanded_y = glyph_y - pad_y;
                        let expanded_w = glyph_w + pad_x * 2.0;
                        let expanded_h = glyph_h + pad_y * 2.0;

                        // Calculate expanded UV coordinates
                        // UV per pixel for the original glyph
                        let [u0, v0, u1, v1] = uv;
                        let uv_per_px_x = (u1 - u0) / glyph_w;
                        let uv_per_px_y = (v1 - v0) / glyph_h;

                        // Expand UV range (these may go "outside" the glyph, which is fine -
                        // the shader will return 0 when sampling outside glyph_uv_bounds)
                        let expanded_u0 = u0 - pad_x * uv_per_px_x;
                        let expanded_v0 = v0 - pad_y * uv_per_px_y;
                        let expanded_u1 = u1 + pad_x * uv_per_px_x;
                        let expanded_v1 = v1 + pad_y * uv_per_px_y;

                        // The pivot, from the padded quad's corner: by default the
                        // glyph's left edge on the baseline (see
                        // `build_plain_instance`).
                        let origin = match transform.origin {
                            None => [pad_x, quad.baseline * scale_y + pad_y],
                            Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                        };

                        let mut instance = StyledTextInstance::with_transform(
                            [expanded_x, expanded_y],
                            [expanded_w, expanded_h],
                            [expanded_u0, expanded_v0, expanded_u1, expanded_v1],
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            origin,
                        );
                        // Set the original glyph UV bounds for sampling bounds checking
                        instance.glyph_uv_bounds = uv;
                        instance.style = if has_spans { glyph.metadata as u32 } else { 0 };
                        instances.push(instance);
                    }
                }
            }
        }

        PreparedStyledText {
            styled: in_paint_order(&instances, &style, StyledTextInstance::on_layer),
            color: color_instances,
        }
    }

    /// Measures the size of text without rendering.
    ///
    /// Returns (width, height) in **logical pixels**.
    pub fn measure(&self, buffer: &Buffer) -> (f32, f32) {
        measure_buffer(buffer, self.scale_factor)
    }

    /// Measures the width of a text buffer in logical pixels.
    pub fn measure_buffer_width(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).0
    }

    /// Measures the height of a text buffer in logical pixels.
    pub fn measure_buffer_height(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).1
    }
}
