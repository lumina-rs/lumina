//! Raster buffer preparation (plain, styled, rich) and measurement.

use super::*;

/// Options controlling plain raster text preparation in
/// [`TextRenderer::prepare_buffer_with_options`].
///
/// Combines letter spacing and affine transforms (skew, rotation, scale,
/// pivot) so they compose cleanly in a single call.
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

    /// Builds text preparation options by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of these options by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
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
        return TextInstance::new(quad.position, quad.size, quad.uv, color).with_page(quad.page);
    }

    let (scale_x, scale_y) = transform.scale;
    let glyph_x = origin[0] + (quad.position[0] - origin[0]) * scale_x;
    let glyph_y = origin[1] + (quad.position[1] - origin[1]) * scale_y;
    let glyph_w = quad.size[0] * scale_x;
    let glyph_h = quad.size[1] * scale_y;

    let pivot = match transform.origin {
        None => [0.0, quad.baseline * scale_y],
        Some((x, y)) => [x * scale_x, y * scale_y],
    };

    TextInstance::with_transform(
        [glyph_x, glyph_y],
        [glyph_w, glyph_h],
        quad.uv,
        color,
        [transform.skew, transform.rotation, 1.0, 1.0],
        pivot,
    )
    .with_page(quad.page)
}

impl TextRenderer {
    /// Prepares text for rendering by rasterizing glyphs and uploading to the atlas.
    ///
    /// Returns a list of `TextInstance` quads ready for GPU rendering. All
    /// coordinates in the returned instances are in **logical pixels**.
    pub fn prepare_buffer(
        &mut self,
        buffer: &TextBuffer,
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
    #[allow(clippy::too_many_arguments)]
    pub(super) fn resolve_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        font_data: &[u8],
        face_index: u32,
        normalized_coords: &[i16],
        key: GlyphKey,
    ) -> Option<ResolvedGlyph> {
        if let Some(glyph) = atlas.get(&key) {
            return Some(ResolvedGlyph::Mask(glyph));
        }
        if let Some(ca) = color_atlas.as_deref_mut()
            && let Some(glyph) = ca.get(&key)
        {
            return Some(ResolvedGlyph::Color(glyph));
        }
        if atlas.refuses(&key)
            || color_atlas
                .as_deref_mut()
                .is_some_and(|ca| ca.refuses(&key))
        {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self
            .rasterizer
            .rasterize(font_data, face_index, normalized_coords, key)?;
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        if matches!(
            image.content,
            RasterContent::ColorPremulSrgb | RasterContent::ColorStraightSrgb
        ) && let Some(ca) = color_atlas
        {
            self.glyphs_rasterized += 1;
            let pixels = match image.content {
                RasterContent::ColorPremulSrgb => srgb_premul_to_linear_premul_srgb(&image.data),
                _ => straight_srgb_to_linear_premul_srgb(&image.data),
            };
            return match ca.insert(queue, key, placement, &pixels) {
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
    pub fn prepare_buffer_with_options(
        &mut self,
        buffer: &TextBuffer,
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
    /// per-glyph span colors from `resolved` via each run's brush slot, and
    /// routing RGBA color glyphs into `color_atlas` when provided.
    pub(crate) fn prepare_buffer_rich(
        &mut self,
        buffer: &TextBuffer,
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
        if buffer.logical_font_size == 0.0 {
            return PreparedPlainText {
                mask,
                color: color_instances,
            };
        }

        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();
        let mut coords_scratch: Vec<i16> = Vec::new();

        for line in buffer.layout.lines() {
            let mut visible_index = 0usize;
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font = run.font();
                let font_id = FontId::new(font.data.id(), font.index);
                let font_bytes = font.data.data();
                let face_index = font.index;
                let font_size_px = run.font_size();
                let synth_flags = synthesis_flags(run.synthesis());
                let norm_coords = run.normalized_coords();
                coords_scratch.clear();
                coords_scratch.extend(norm_coords.iter().map(|c| c.to_bits()));
                let var_hash = hash_normalized_coords(coords_scratch.iter().copied());

                let metadata = glyph_run.style().brush;
                let glyph_color = if has_spans {
                    resolved.color_for(metadata, color)
                } else {
                    color
                };

                for glyph in glyph_run.positioned_glyphs() {
                    let spacing_offset = visible_index as f32 * options.letter_spacing;
                    visible_index += 1;
                    let Ok(glyph_id) = u16::try_from(glyph.id) else {
                        continue;
                    };
                    let placement = place_on_grid(
                        font_id,
                        glyph_id,
                        font_size_px,
                        glyph.x,
                        glyph.y,
                        origin,
                        spacing_offset,
                        scale,
                        synth_flags,
                        var_hash,
                        self.glyph_hinting,
                    );
                    let Some(routed) = self.raster_quad_routed(
                        atlas,
                        color_atlas.as_deref_mut(),
                        queue,
                        font_bytes,
                        face_index,
                        &coords_scratch,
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
        }

        PreparedPlainText {
            mask,
            color: color_instances,
        }
    }

    /// Prepares styled text with outline and shadow effects.
    pub fn prepare_buffer_styled(
        &mut self,
        buffer: &TextBuffer,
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
    /// palette slot (`0` = base, `k >= 1` = `palette[k - 1]`).
    pub(crate) fn prepare_buffer_rich_styled(
        &mut self,
        buffer: &TextBuffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        resolved: &crate::text::spans::ResolvedSpans,
    ) -> PreparedStyledText {
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        if buffer.logical_font_size == 0.0 {
            return PreparedStyledText {
                styled: Vec::new(),
                color: Vec::new(),
            };
        }

        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;
        let transform = style.transform;
        let (scale_x, scale_y) = transform.scale;
        let letter_spacing = style.letter_spacing;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();
        let mut coords_scratch: Vec<i16> = Vec::new();

        for line in buffer.layout.lines() {
            let mut visible_index = 0usize;
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                    continue;
                };
                let run = glyph_run.run();
                let font = run.font();
                let font_id = FontId::new(font.data.id(), font.index);
                let font_bytes = font.data.data();
                let face_index = font.index;
                let font_size_px = run.font_size();
                let synth_flags = synthesis_flags(run.synthesis());
                let norm_coords = run.normalized_coords();
                coords_scratch.clear();
                coords_scratch.extend(norm_coords.iter().map(|c| c.to_bits()));
                let var_hash = hash_normalized_coords(coords_scratch.iter().copied());

                let metadata = glyph_run.style().brush;
                let glyph_color = if has_spans {
                    resolved.color_for(metadata, style.fill)
                } else {
                    style.fill
                };

                for glyph in glyph_run.positioned_glyphs() {
                    let spacing_offset = visible_index as f32 * letter_spacing;
                    visible_index += 1;
                    let Ok(glyph_id) = u16::try_from(glyph.id) else {
                        continue;
                    };
                    let placement = place_on_grid(
                        font_id,
                        glyph_id,
                        font_size_px,
                        glyph.x,
                        glyph.y,
                        origin,
                        spacing_offset,
                        scale,
                        synth_flags,
                        var_hash,
                        self.glyph_hinting,
                    );
                    let Some(routed) = self.raster_quad_routed(
                        atlas,
                        color_atlas.as_deref_mut(),
                        queue,
                        font_bytes,
                        face_index,
                        &coords_scratch,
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

                            let outline_pad = style.outline_width;
                            let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur;
                            let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur;
                            let pad_x = outline_pad.max(shadow_pad_x);
                            let pad_y = outline_pad.max(shadow_pad_y);

                            let expanded_x = glyph_x - pad_x;
                            let expanded_y = glyph_y - pad_y;
                            let expanded_w = glyph_w + pad_x * 2.0;
                            let expanded_h = glyph_h + pad_y * 2.0;

                            let [u0, v0, u1, v1] = uv;
                            let uv_per_px_x = (u1 - u0) / glyph_w;
                            let uv_per_px_y = (v1 - v0) / glyph_h;

                            let expanded_u0 = u0 - pad_x * uv_per_px_x;
                            let expanded_v0 = v0 - pad_y * uv_per_px_y;
                            let expanded_u1 = u1 + pad_x * uv_per_px_x;
                            let expanded_v1 = v1 + pad_y * uv_per_px_y;

                            let pivot = match transform.origin {
                                None => [pad_x, quad.baseline * scale_y + pad_y],
                                Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                            };

                            let instance = StyledTextInstance::with_transform(
                                [expanded_x, expanded_y],
                                [expanded_w, expanded_h],
                                [expanded_u0, expanded_v0, expanded_u1, expanded_v1],
                                [transform.skew, transform.rotation, 1.0, 1.0],
                                pivot,
                            )
                            .with_glyph_uv_bounds(uv)
                            .with_style(if has_spans { metadata as u32 } else { 0 })
                            .with_page(quad.page);
                            instances.push(instance);
                        }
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
    /// Returns `(width, height)` in **logical pixels**.
    pub fn measure(&self, buffer: &TextBuffer) -> (f32, f32) {
        measure_buffer(buffer)
    }

    /// Measures the width of a text buffer in logical pixels.
    pub fn measure_buffer_width(&self, buffer: &TextBuffer) -> f32 {
        self.measure(buffer).0
    }

    /// Measures the height of a text buffer in logical pixels.
    pub fn measure_buffer_height(&self, buffer: &TextBuffer) -> f32 {
        self.measure(buffer).1
    }
}
