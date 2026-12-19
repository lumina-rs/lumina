//! Distance-field (SDF) text preparation (`text-sdf` feature).

use cosmic_text::Buffer;

use super::prepare::in_paint_order;
use super::*;
use crate::backend::buffers::SdfTextInstance;
use crate::text::size::drawable_size;
use crate::text::{SdfAtlas, SdfCacheKey, SdfGenerator, SdfGlyphLocation, SdfGlyphMetrics};

/// Result of preparing a scalable (SDF) text run: MSDF mask glyphs and
/// rasterized RGBA color glyphs.
pub(crate) struct PreparedSdfText {
    pub sdf: Vec<SdfTextInstance>,
    pub color: Vec<TextInstance>,
}

/// A color glyph resolved at a target device size for the scalable lane.
struct SizedColorGlyph {
    glyph: AtlasGlyph,
    stretch: f32,
}

/// Plain vs. styled configuration for shared SDF buffer preparation.
enum SdfPrepareMode {
    Plain { letter_spacing: f32, alpha: f32 },
    Styled(TextStyle),
}

impl SdfPrepareMode {
    fn letter_spacing(&self) -> f32 {
        match *self {
            Self::Plain { letter_spacing, .. } => letter_spacing,
            Self::Styled(style) => style.letter_spacing,
        }
    }
}

impl TextRenderer {
    /// Prepares text for SDF rendering.
    ///
    /// Unlike raster rendering, SDF text is resolution-independent. The `target_size`
    /// determines the display size, while the actual SDF is generated at a fixed
    /// atlas size for quality.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer (from `create_buffer`)
    /// * `sdf_atlas` - The SDF glyph atlas
    /// * `sdf_generator` - The SDF generator
    /// * `queue` - GPU command queue
    /// * `position` - Base position [x, y] in logical pixels
    /// * `target_size` - Desired display font size in logical pixels
    /// * `letter_spacing` - Tracking after every glyph, spaces included, in
    ///   logical pixels at `target_size`
    ///
    /// # Returns
    /// Vector of SDF text instances ready for rendering, or empty if generation fails
    /// or `target_size` is no size above zero.
    ///
    /// # Example
    /// ```ignore
    /// // Create buffer at layout size (e.g., 24px for metric calculation)
    /// let buffer = text_renderer.create_buffer("Hello", 24.0, 28.8);
    ///
    /// // Render at dynamic size (e.g., animated 48px)
    /// let instances = text_renderer.prepare_buffer_sdf(
    ///     &buffer, &mut sdf_atlas, &sdf_generator, &queue,
    ///     [100.0, 200.0], 48.0, 0.0,
    /// );
    /// ```
    /// Prepares scalable (SDF) text for rendering.
    ///
    /// Color glyphs (emoji, COLR, CBDT/sbix bitmaps) are bitmaps rather than
    /// monochrome outlines and bypass SDF generation when prepared through the
    /// compositor, rendering via the color text lane instead.
    #[allow(clippy::too_many_arguments)] // All args are distinct and required for SDF text rendering
    pub fn prepare_buffer_sdf(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        letter_spacing: f32,
    ) -> Vec<SdfTextInstance> {
        self.prepare_buffer_sdf_with_color(
            buffer,
            sdf_atlas,
            None,
            sdf_generator,
            queue,
            position,
            target_size,
            letter_spacing,
            1.0,
        )
        .sdf
    }

    /// Prepares scalable (SDF) text, routing color glyphs to `color_atlas` so
    /// emoji render in full color alongside resolution-independent MSDF text.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_buffer_sdf_with_color(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        letter_spacing: f32,
        alpha: f32,
    ) -> PreparedSdfText {
        self.prepare_buffer_sdf_inner(
            buffer,
            sdf_atlas,
            color_atlas,
            sdf_generator,
            queue,
            position,
            target_size,
            SdfPrepareMode::Plain {
                letter_spacing,
                alpha,
            },
        )
    }

    /// Prepares styled SDF text with outline and shadow effects, a layer at a
    /// time in the order the run paints them, as
    /// [`prepare_buffer_styled`](Self::prepare_buffer_styled) does.
    ///
    /// Color glyphs bypass SDF and outline/shadow effects when prepared through
    /// the compositor, rendering through the color text lane with the run's
    /// transform and fill alpha.
    #[allow(clippy::too_many_arguments)] // All args are distinct and required for SDF text rendering
    pub fn prepare_buffer_sdf_styled(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        target_size: f32,
    ) -> Vec<SdfTextInstance> {
        self.prepare_buffer_sdf_styled_with_color(
            buffer,
            sdf_atlas,
            None,
            sdf_generator,
            queue,
            position,
            style,
            target_size,
        )
        .sdf
    }

    /// Prepares styled SDF text while routing color glyphs to `color_atlas`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_buffer_sdf_styled_with_color(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        target_size: f32,
    ) -> PreparedSdfText {
        self.prepare_buffer_sdf_inner(
            buffer,
            sdf_atlas,
            color_atlas,
            sdf_generator,
            queue,
            position,
            target_size,
            SdfPrepareMode::Styled(style),
        )
    }

    /// Shared glyph-layout and atlas-resolution loop for plain and styled SDF
    /// preparation.
    #[allow(clippy::too_many_arguments)]
    fn prepare_buffer_sdf_inner(
        &mut self,
        buffer: &Buffer,
        sdf_atlas: &mut SdfAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        mode: SdfPrepareMode,
    ) -> PreparedSdfText {
        let target_size = drawable_size(target_size);
        if target_size == 0.0 {
            return PreparedSdfText {
                sdf: Vec::new(),
                color: Vec::new(),
            };
        }
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let layout_size = buffer.metrics().font_size * inv_scale;
        let size_scale = target_size / layout_size;
        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();
        let letter_spacing = mode.letter_spacing();

        for run in buffer.layout_runs() {
            let line = buffer.lines.get(run.line_i);
            let mut visible_index = 0usize;
            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| crate::text::bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let glyph_size = glyph.font_size * inv_scale * size_scale;
                let [pen_x, baseline_y] = sdf_pen(glyph, &run, inv_scale * size_scale);
                let pen_x = pen_x + visible_index as f32 * letter_spacing;
                visible_index += 1;

                if let Some(ca) = color_atlas.as_deref_mut()
                    && let Some(quad) =
                        self.try_color_glyph_at_size(ca, queue, glyph, glyph_size * scale)
                {
                    let logical_scale = quad.stretch * inv_scale;
                    let base_x = pen_x + quad.glyph.left as f32 * logical_scale;
                    let base_y = baseline_y - quad.glyph.top as f32 * logical_scale;
                    let base_w = quad.glyph.location.width as f32 * logical_scale;
                    let base_h = quad.glyph.location.height as f32 * logical_scale;
                    let uv = quad.glyph.location.uv();
                    let instance = match mode {
                        SdfPrepareMode::Plain { alpha, .. } => TextInstance::new(
                            [position[0] + base_x, position[1] + base_y],
                            [base_w, base_h],
                            uv,
                            [1.0, 1.0, 1.0, alpha],
                        ),
                        SdfPrepareMode::Styled(style) => {
                            let transform = style.transform;
                            let (scale_x, scale_y) = transform.scale;
                            let pivot = match transform.origin {
                                None => [0.0, quad.glyph.top as f32 * logical_scale * scale_y],
                                Some((x, y)) => [x * scale_x, y * scale_y],
                            };
                            TextInstance::with_transform(
                                [
                                    position[0] + base_x * scale_x,
                                    position[1] + base_y * scale_y,
                                ],
                                [base_w * scale_x, base_h * scale_y],
                                uv,
                                [1.0, 1.0, 1.0, style.fill[3]],
                                [transform.skew, transform.rotation, 1.0, 1.0],
                                pivot,
                            )
                        }
                    };
                    color_instances.push(instance);
                    continue;
                }

                let Some(location) = self.sdf_atlas_glyph(sdf_atlas, sdf_generator, queue, glyph)
                else {
                    continue;
                };
                let (uv, metrics) = (location.uv(), location.metrics);
                let pb = &metrics.plane_bounds;
                let base_x = pen_x + pb.left * glyph_size;
                let base_y = baseline_y - pb.top * glyph_size;
                let base_w = pb.width() * glyph_size;
                let base_h = pb.height() * glyph_size;

                let mut instance = match mode {
                    SdfPrepareMode::Plain { .. } => {
                        let screen_px_range = (glyph_size / sdf_size) * sdf_range * 2.0;
                        SdfTextInstance::new(
                            [position[0] + base_x, position[1] + base_y],
                            [base_w, base_h],
                            uv,
                            screen_px_range,
                        )
                    }
                    SdfPrepareMode::Styled(style) => {
                        let transform = style.transform;
                        let (scale_x, scale_y) = transform.scale;
                        let scale_mean = (scale_x * scale_y).abs().sqrt();
                        let screen_px_range =
                            (glyph_size * scale_mean / sdf_size) * sdf_range * 2.0;

                        let glyph_x = position[0] + base_x * scale_x;
                        let glyph_y = position[1] + base_y * scale_y;
                        let glyph_w = base_w * scale_x;
                        let glyph_h = base_h * scale_y;

                        // Reach past the glyph as far as its shadow or outline draws,
                        // plus two pixels for anti-aliasing.
                        let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur + 2.0;
                        let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur + 2.0;
                        let pad_x = shadow_pad_x.max(style.outline_width + 2.0);
                        let pad_y = shadow_pad_y.max(style.outline_width + 2.0);

                        let [u0, v0, u1, v1] = uv;
                        let uv_per_px_x = (u1 - u0) / glyph_w;
                        let uv_per_px_y = (v1 - v0) / glyph_h;

                        let pivot = match transform.origin {
                            None => [pad_x, pb.top * glyph_size * scale_y + pad_y],
                            Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                        };

                        let mut inst = SdfTextInstance::with_transform(
                            [glyph_x - pad_x, glyph_y - pad_y],
                            [glyph_w + pad_x * 2.0, glyph_h + pad_y * 2.0],
                            [
                                u0 - pad_x * uv_per_px_x,
                                v0 - pad_y * uv_per_px_y,
                                u1 + pad_x * uv_per_px_x,
                                v1 + pad_y * uv_per_px_y,
                            ],
                            screen_px_range,
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            pivot,
                        );
                        inst.glyph_uv_bounds = uv;
                        inst
                    }
                };
                instance.style = glyph.metadata as u32;
                instances.push(instance);
            }
        }

        let sdf = match mode {
            SdfPrepareMode::Plain { .. } => instances,
            SdfPrepareMode::Styled(style) => {
                in_paint_order(&instances, &style, SdfTextInstance::on_layer)
            }
        };

        PreparedSdfText {
            sdf,
            color: color_instances,
        }
    }

    /// Rasterizes `glyph` into `color_atlas` at `drawn_px_per_em` (capped at
    /// `MAX_RASTER_PX_PER_EM`) if and only if it is a color glyph.
    fn try_color_glyph_at_size(
        &mut self,
        color_atlas: &mut ColorGlyphAtlas,
        queue: &wgpu::Queue,
        glyph: &cosmic_text::LayoutGlyph,
        drawn_px_per_em: f32,
    ) -> Option<SizedColorGlyph> {
        let raster_px = drawn_px_per_em.min(crate::text::MAX_RASTER_PX_PER_EM);
        let stretch = if drawn_px_per_em > crate::text::MAX_RASTER_PX_PER_EM {
            drawn_px_per_em / crate::text::MAX_RASTER_PX_PER_EM
        } else {
            1.0
        };
        let (cache_key, _, _) = cosmic_text::CacheKey::new(
            glyph.font_id,
            glyph.glyph_id,
            raster_px,
            (0.0, 0.0),
            glyph.font_weight,
            glyph.cache_key_flags | cosmic_text::CacheKeyFlags::DISABLE_HINTING,
        );
        if let Some(atlas_glyph) = color_atlas.get(&cache_key) {
            self.degraded_glyphs += usize::from(stretch > 1.0);
            return Some(SizedColorGlyph {
                glyph: atlas_glyph,
                stretch,
            });
        }
        if !self.rasterizer.is_color_glyph(
            &mut self.font_system,
            glyph.font_id,
            glyph.font_weight,
            glyph.glyph_id,
        ) {
            return None;
        }
        if color_atlas.refuses(&cache_key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self
            .rasterizer
            .image(&mut self.font_system, GlyphKey::from(cache_key))?;
        let placement = image.placement;
        if image.content != cosmic_text::SwashContent::Color
            || placement.width == 0
            || placement.height == 0
        {
            return None;
        }
        self.glyphs_rasterized += 1;
        let pixels = match image.source {
            swash::scale::Source::ColorOutline(_) => srgb_premul_to_linear_premul_srgb(&image.data),
            _ => straight_srgb_to_linear_premul_srgb(&image.data),
        };
        match color_atlas.insert(queue, cache_key, placement, &pixels) {
            Ok(atlas_glyph) => {
                self.degraded_glyphs += usize::from(stretch > 1.0);
                Some(SizedColorGlyph {
                    glyph: atlas_glyph,
                    stretch,
                })
            }
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// The glyph `glyph` in `sdf_atlas`, its distance field generated and
    /// inserted when the atlas does not hold it.
    ///
    /// `None` for a glyph with no outline, such as a space, and for one the
    /// atlas has no room for, which counts toward the skipped glyphs. A glyph
    /// the atlas refused is not generated again while it has no room.
    fn sdf_atlas_glyph(
        &mut self,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        glyph: &cosmic_text::LayoutGlyph,
    ) -> Option<SdfGlyphLocation> {
        let key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
        if let Some(location) = sdf_atlas.get(&key) {
            return Some(location);
        }
        if sdf_atlas.refuses(&key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let font_data = self.get_font_data(glyph.font_id)?;
        let generated = sdf_generator.generate_glyph(&font_data, 0, glyph.glyph_id)?;
        self.glyphs_rasterized += 1;
        let metrics = SdfGlyphMetrics {
            width: generated.width,
            height: generated.height,
            sdf_size: sdf_generator.glyph_size() as f32,
            range: sdf_generator.range(),
            plane_bounds: generated.plane_bounds,
        };
        match sdf_atlas.insert(
            queue,
            key,
            generated.width,
            generated.height,
            &generated.data,
            metrics,
        ) {
            Ok(location) => Some(location),
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// Gets font data bytes for a font ID.
    ///
    /// This extracts the raw font file bytes from fontdb, which is needed
    /// for SDF generation via swash.
    fn get_font_data(&self, font_id: fontdb::ID) -> Option<Vec<u8>> {
        let db = self.font_system.db();

        // Get the face info to find the source
        let face = db.face(font_id)?;

        // Get the font source
        match &face.source {
            fontdb::Source::Binary(data) => Some(data.as_ref().as_ref().to_vec()),
            fontdb::Source::File(path) => std::fs::read(path).ok(),
            fontdb::Source::SharedFile(_path, data) => Some(data.as_ref().as_ref().to_vec()),
        }
    }
}

/// Where `glyph`'s pen sits on its baseline, from the buffer's corner,
/// multiplied by `scale`: its shaped place unrounded, since an SDF glyph is
/// drawn at any size and `LayoutGlyph::physical` rounds to whole pixels of
/// the layout's size, which the scale to the drawn size would magnify.
fn sdf_pen(
    glyph: &cosmic_text::LayoutGlyph,
    run: &cosmic_text::LayoutRun<'_>,
    scale: f32,
) -> [f32; 2] {
    [
        (glyph.x + glyph.font_size * glyph.x_offset) * scale,
        (run.line_y + glyph.y - glyph.font_size * glyph.y_offset) * scale,
    ]
}
