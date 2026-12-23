//! Distance-field (SDF) text preparation (`text-sdf` feature).

use std::sync::Arc;

use cosmic_text::Buffer;
use rustc_hash::FxHashSet;

use super::prepare::in_paint_order;
use super::*;
use crate::backend::buffers::SdfTextInstance;
use crate::text::sdf_generator::{SdfGlyphRequest, SharedFontBytes};
use crate::text::size::drawable_size;
use crate::text::{SdfAtlas, SdfCacheKey, SdfGenerator, SdfGlyphLocation, SdfGlyphMetrics};

/// Number of unique missing glyphs generated before folding them into the SDF
/// atlas. Bounds transient MTSDF bitmap memory (~300 KB Latin / ~670 KB CJK)
/// and stops wasted generation early if a full atlas refuses inserts, while
/// keeping all [`MAX_SDF_WORKERS`](crate::text::sdf_generator::MAX_SDF_WORKERS)
/// lanes fed.
const SDF_BATCH_CHUNK_SIZE: usize = 64;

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

        // Collect unique missing glyphs across the buffer, generate them in a
        // deterministic-order batch (parallel when `parallel` is enabled on
        // multi-core non-WASM hosts), and insert them into the atlas before
        // building instances.
        let no_outline = self.ensure_sdf_buffers_in_atlas(
            &[buffer],
            sdf_atlas,
            color_atlas.is_some(),
            sdf_generator,
            queue,
        );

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

                let sdf_key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
                if no_outline.contains(&sdf_key) {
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

    /// Collects every unique missing SDF glyph across `buffers` in layout-run
    /// order, generates them in chunks via [`SdfGenerator::generate_batch`],
    /// and inserts them into `sdf_atlas` in collection order.
    ///
    /// Returns the set of keys whose outlines were empty (e.g. spaces) so the
    /// instance loop does not re-probe them. If the atlas fills mid-batch,
    /// further chunks are skipped and the instance loop handles `refuses` /
    /// skipped-glyph accounting cleanly.
    pub(crate) fn ensure_sdf_buffers_in_atlas(
        &mut self,
        buffers: &[&Buffer],
        sdf_atlas: &mut SdfAtlas,
        skip_color_glyphs: bool,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
    ) -> FxHashSet<SdfCacheKey> {
        let mut seen = FxHashSet::default();
        let mut missing_keys = Vec::new();
        for &buffer in buffers {
            for run in buffer.layout_runs() {
                let line = buffer.lines.get(run.line_i);
                for glyph in run.glyphs.iter() {
                    if line.is_some_and(|l| crate::text::bidi::is_prefix_glyph(l, glyph)) {
                        continue;
                    }
                    let key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
                    if !seen.insert(key) {
                        continue;
                    }
                    if sdf_atlas.get(&key).is_some() || sdf_atlas.refuses(&key) {
                        continue;
                    }
                    if skip_color_glyphs
                        && self.rasterizer.is_color_glyph(
                            &mut self.font_system,
                            glyph.font_id,
                            glyph.font_weight,
                            glyph.glyph_id,
                        )
                    {
                        continue;
                    }
                    missing_keys.push(key);
                }
            }
        }

        let mut no_outline = FxHashSet::default();
        if missing_keys.is_empty() {
            return no_outline;
        }

        let mut requests = Vec::with_capacity(missing_keys.len());
        let mut resolved_keys = Vec::with_capacity(missing_keys.len());
        for key in missing_keys {
            if let Some((font_data, font_index)) = self.resolve_face_data(key.font_id) {
                requests.push(SdfGlyphRequest {
                    font_data,
                    font_index,
                    glyph_id: key.glyph_id,
                });
                resolved_keys.push(key);
            }
        }

        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();

        for (req_chunk, key_chunk) in requests
            .chunks(SDF_BATCH_CHUNK_SIZE)
            .zip(resolved_keys.chunks(SDF_BATCH_CHUNK_SIZE))
        {
            let generated = sdf_generator.generate_batch(req_chunk);
            let mut atlas_full = false;
            for (&key, result) in key_chunk.iter().zip(generated) {
                let Some(glyph) = result else {
                    no_outline.insert(key);
                    continue;
                };
                self.glyphs_rasterized += 1;
                let metrics = SdfGlyphMetrics {
                    width: glyph.width,
                    height: glyph.height,
                    sdf_size,
                    range: sdf_range,
                    plane_bounds: glyph.plane_bounds,
                };
                if sdf_atlas
                    .insert(queue, key, glyph.width, glyph.height, &glyph.data, metrics)
                    .is_err()
                {
                    atlas_full = true;
                    break;
                }
            }
            if atlas_full {
                break;
            }
        }

        no_outline
    }

    /// Pre-warms `sdf_atlas` with the default sans-serif face's printable ASCII
    /// glyphs (`'!'..='~'`) using the batched generator.
    ///
    /// Intended for startup initialization when `default-fonts` is enabled so
    /// the first frame of scalable Latin text incurs zero MTSDF generation.
    /// Does not increment `glyphs_rasterized`, which tracks per-frame rendering
    /// work. Returns the number of glyphs inserted into `sdf_atlas`.
    #[cfg(feature = "default-fonts")]
    pub(crate) fn warm_sdf_ascii(
        &mut self,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
    ) -> usize {
        let query = fontdb::Query {
            families: &[fontdb::Family::SansSerif],
            weight: fontdb::Weight::NORMAL,
            stretch: fontdb::Stretch::Normal,
            style: fontdb::Style::Normal,
        };
        let Some(face_id) = self.font_system.db().query(&query) else {
            return 0;
        };
        let Some((font_data, font_index)) = self.resolve_face_data(face_id) else {
            return 0;
        };
        let Some(font_ref) =
            swash::FontRef::from_index(font_data.as_ref().as_ref(), font_index as usize)
        else {
            return 0;
        };
        let charmap = font_ref.charmap();
        let mut seen = FxHashSet::default();
        let mut keys = Vec::new();
        let mut requests = Vec::new();
        for ch in '\u{0021}'..='\u{007E}' {
            let glyph_id = charmap.map(ch);
            if glyph_id == 0 {
                continue;
            }
            let key = SdfCacheKey::new(face_id, glyph_id);
            if !seen.insert(key) || sdf_atlas.get(&key).is_some() || sdf_atlas.refuses(&key) {
                continue;
            }
            keys.push(key);
            requests.push(SdfGlyphRequest {
                font_data: Arc::clone(&font_data),
                font_index,
                glyph_id,
            });
        }
        if requests.is_empty() {
            return 0;
        }

        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();
        let mut warmed = 0usize;
        for (req_chunk, key_chunk) in requests
            .chunks(SDF_BATCH_CHUNK_SIZE)
            .zip(keys.chunks(SDF_BATCH_CHUNK_SIZE))
        {
            let generated = sdf_generator.generate_batch(req_chunk);
            let mut atlas_full = false;
            for (&key, result) in key_chunk.iter().zip(generated) {
                let Some(glyph) = result else {
                    continue;
                };
                let metrics = SdfGlyphMetrics {
                    width: glyph.width,
                    height: glyph.height,
                    sdf_size,
                    range: sdf_range,
                    plane_bounds: glyph.plane_bounds,
                };
                match sdf_atlas.insert(queue, key, glyph.width, glyph.height, &glyph.data, metrics)
                {
                    Ok(_) => warmed += 1,
                    Err(_) => {
                        atlas_full = true;
                        break;
                    }
                }
            }
            if atlas_full {
                break;
            }
        }
        warmed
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
        let (font_data, font_index) = self.resolve_face_data(glyph.font_id)?;
        let generated = sdf_generator.generate_glyph(
            font_data.as_ref().as_ref(),
            font_index,
            glyph.glyph_id,
        )?;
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

    /// Resolves shared font file bytes and collection face index for `font_id`,
    /// caching per face across calls and invalidating whenever `font_generation`
    /// changes.
    ///
    /// `Source::Binary` and `Source::SharedFile` clone the underlying `Arc`
    /// without copying; `Source::File` reads from disk once and caches the
    /// resulting `Arc<Vec<u8>>`.
    pub(crate) fn resolve_face_data(
        &mut self,
        font_id: fontdb::ID,
    ) -> Option<(SharedFontBytes, u32)> {
        if self.sdf_face_cache_gen != self.font_generation {
            self.sdf_face_cache.clear();
            self.sdf_face_cache_gen = self.font_generation;
        }
        if let Some((data, index)) = self.sdf_face_cache.get(&font_id) {
            return Some((Arc::clone(data), *index));
        }

        let face = self.font_system.db().face(font_id)?;
        let index = face.index;
        let data: SharedFontBytes = match &face.source {
            fontdb::Source::Binary(data) | fontdb::Source::SharedFile(_, data) => Arc::clone(data),
            fontdb::Source::File(path) => {
                let bytes = std::fs::read(path).ok()?;
                Arc::new(bytes)
            }
        };
        self.sdf_face_cache
            .insert(font_id, (Arc::clone(&data), index));
        Some((data, index))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs two standalone OpenType/TrueType `.ttf` byte buffers into a valid
    /// TrueType Collection (`.ttc` v1) container where face 0 is `ttf0` and
    /// face 1 is `ttf1`, adjusting each face's table directory offsets in place.
    fn pack_ttc(ttf0: &[u8], ttf1: &[u8]) -> Vec<u8> {
        let header_len: usize = 12 + 4 * 2; // "ttcf" + version + numFonts + 2 offsets
        let off0 = header_len;
        let pad0 = (4 - (ttf0.len() % 4)) % 4;
        let off1 = off0 + ttf0.len() + pad0;

        let mut out = Vec::with_capacity(off1 + ttf1.len());
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&(off0 as u32).to_be_bytes());
        out.extend_from_slice(&(off1 as u32).to_be_bytes());

        fn push_shifted(out: &mut Vec<u8>, ttf: &[u8], base: usize) {
            let mut copy = ttf.to_vec();
            let num_tables = u16::from_be_bytes([copy[4], copy[5]]) as usize;
            for t in 0..num_tables {
                let rec = 12 + t * 16;
                let old_off = u32::from_be_bytes([
                    copy[rec + 8],
                    copy[rec + 9],
                    copy[rec + 10],
                    copy[rec + 11],
                ]);
                let new_off = old_off + base as u32;
                copy[rec + 8..rec + 12].copy_from_slice(&new_off.to_be_bytes());
            }
            out.extend_from_slice(&copy);
        }

        push_shifted(&mut out, ttf0, off0);
        out.resize(off1, 0);
        push_shifted(&mut out, ttf1, off1);
        out
    }

    #[test]
    fn resolve_face_data_clones_arc_without_copying_for_binary_source() {
        let mut renderer = TextRenderer::new_bundled();
        let regular_ttf =
            wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Regular.woff2"))
                .expect("decompress Inter Regular");
        assert!(renderer.load_font_data(regular_ttf));

        let face_id = renderer
            .font_system
            .db()
            .faces()
            .find(|f| matches!(f.source, fontdb::Source::Binary(_)))
            .map(|f| f.id)
            .expect("at least one Source::Binary face");

        let db_ptr = match &renderer.font_system.db().face(face_id).unwrap().source {
            fontdb::Source::Binary(arc) => Arc::clone(arc),
            _ => unreachable!(),
        };

        let (resolved1, index1) = renderer
            .resolve_face_data(face_id)
            .expect("resolve binary face");
        let (resolved2, index2) = renderer
            .resolve_face_data(face_id)
            .expect("resolve binary face (cached)");

        assert_eq!(index1, index2);
        assert!(
            Arc::ptr_eq(&db_ptr, &resolved1),
            "Source::Binary resolution must clone the Arc without copying bytes"
        );
        assert!(Arc::ptr_eq(&resolved1, &resolved2));

        // Bumping font_generation invalidates sdf_face_cache cleanly.
        let gen_before = renderer.font_generation();
        let bold_ttf = wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Bold.woff2"))
            .expect("decompress Inter Bold");
        assert!(renderer.load_font_data(bold_ttf));
        assert_eq!(renderer.font_generation(), gen_before + 1);
        let (resolved3, _) = renderer
            .resolve_face_data(face_id)
            .expect("resolve after generation bump");
        assert!(Arc::ptr_eq(&db_ptr, &resolved3));
    }

    #[test]
    fn resolve_face_data_caches_file_backed_font_after_first_read() {
        let regular_ttf =
            wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Regular.woff2"))
                .expect("decompress Inter Regular");
        let dir = tempfile::tempdir().expect("tempdir");
        let font_path = dir.path().join("inter-regular-test.ttf");
        std::fs::write(&font_path, &regular_ttf).expect("write temp font");

        let mut renderer = TextRenderer::new_bundled();
        let ids_before: std::collections::HashSet<_> =
            renderer.font_system.db().faces().map(|f| f.id).collect();
        renderer
            .font_system
            .db_mut()
            .load_font_file(&font_path)
            .expect("load_font_file");
        let file_face_id = renderer
            .font_system
            .db()
            .faces()
            .find(|f| !ids_before.contains(&f.id))
            .map(|f| f.id)
            .expect("loaded file face");

        let (first, idx1) = renderer
            .resolve_face_data(file_face_id)
            .expect("first read from disk");
        // Remove the file from disk to prove the second call serves purely from cache.
        std::fs::remove_file(&font_path).expect("remove temp font");
        let (second, idx2) = renderer
            .resolve_face_data(file_face_id)
            .expect("second call must hit sdf_face_cache without re-reading disk");

        assert_eq!(idx1, idx2);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn ttc_collection_resolves_nonzero_face_index_and_generates_distinct_glyphs() {
        let regular_ttf =
            wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Regular.woff2"))
                .expect("decompress Inter Regular");
        let bold_ttf = wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Bold.woff2"))
            .expect("decompress Inter Bold");
        let ttc_bytes = pack_ttc(&regular_ttf, &bold_ttf);

        let mut renderer = TextRenderer::new_bundled();
        let ids_before: std::collections::HashSet<_> =
            renderer.font_system.db().faces().map(|f| f.id).collect();
        assert!(
            renderer.load_font_data(ttc_bytes.clone()),
            "fontdb must load synthetic 2-face .ttc"
        );

        let mut new_faces: Vec<(fontdb::ID, u32)> = renderer
            .font_system
            .db()
            .faces()
            .filter(|f| !ids_before.contains(&f.id))
            .map(|f| (f.id, f.index))
            .collect();
        new_faces.sort_by_key(|&(_, idx)| idx);
        assert_eq!(new_faces.len(), 2, "TTC must register both faces");
        assert_eq!(new_faces[0].1, 0);
        assert_eq!(new_faces[1].1, 1);

        let (face0_id, face1_id) = (new_faces[0].0, new_faces[1].0);
        let (data0, idx0) = renderer.resolve_face_data(face0_id).expect("face 0");
        let (data1, idx1) = renderer.resolve_face_data(face1_id).expect("face 1");
        assert_eq!(idx0, 0);
        assert_eq!(idx1, 1, "face 1 in TTC must resolve with index 1, not 0");

        let font0 = swash::FontRef::from_index(data0.as_ref().as_ref(), idx0 as usize)
            .expect("swash face 0");
        let font1 = swash::FontRef::from_index(data1.as_ref().as_ref(), idx1 as usize)
            .expect("swash face 1");
        let gid0 = font0.charmap().map('M');
        let gid1 = font1.charmap().map('M');
        assert_ne!(gid0, 0);
        assert_ne!(gid1, 0);

        let generator = SdfGenerator::new();
        let g0 = generator
            .generate_glyph(data0.as_ref().as_ref(), idx0, gid0)
            .expect("generate face 0 'M'");
        let g1 = generator
            .generate_glyph(data1.as_ref().as_ref(), idx1, gid1)
            .expect("generate face 1 'M'");
        let g1_wrong_index0 = generator
            .generate_glyph(data1.as_ref().as_ref(), 0, gid1)
            .expect("generate face 1 glyph id at wrong index 0");

        // Regular ('M' at face 0) and Bold ('M' at face 1) have distinct outlines,
        // proving face_index = 1 actually generates face 1 rather than silently reading face 0.
        assert_ne!(
            g1.data, g1_wrong_index0.data,
            "reading TTC face 1 with index 1 must differ from the old index-0 bug"
        );
        assert_ne!(g0.data, g1.data);
    }

    #[test]
    #[ignore = "requires GPU backend"]
    fn repeated_glyphs_deduplicate_and_batched_atlas_uvs_match_serial() {
        let ctx = pollster::block_on(crate::HeadlessContext::new(crate::HeadlessConfig::new(
            128, 128,
        )))
        .expect("headless context");

        let mut renderer = TextRenderer::new_bundled();
        let mut atlas_batched = SdfAtlas::new(ctx.device(), 512, 2048);
        let generator = SdfGenerator::new();

        // Repeated 'e's must generate only one glyph in the atlas.
        let repeat_buf = renderer.create_buffer("eeeeeeeeeeeeeeeeeeee", 24.0, 28.8);
        let before = renderer.glyphs_rasterized();
        let instances = renderer.prepare_buffer_sdf(
            &repeat_buf,
            &mut atlas_batched,
            &generator,
            ctx.queue(),
            [0.0, 0.0],
            24.0,
            0.0,
        );
        assert_eq!(instances.len(), 20);
        assert_eq!(
            renderer.glyphs_rasterized() - before,
            1,
            "20 repeated 'e' glyphs must collect and generate once"
        );

        // Compare full paragraph UVs between batched prepare_buffer_sdf and
        // pure serial single-glyph insertion into a second fresh atlas.
        let para_buf = renderer.create_buffer(
            "Sphinx of black quartz, judge my vow 0123456789!",
            24.0,
            28.8,
        );
        let mut atlas_from_batch = SdfAtlas::new(ctx.device(), 1024, 2048);
        let mut atlas_from_serial = SdfAtlas::new(ctx.device(), 1024, 2048);

        let batch_insts = renderer.prepare_buffer_sdf(
            &para_buf,
            &mut atlas_from_batch,
            &generator,
            ctx.queue(),
            [0.0, 0.0],
            32.0,
            0.0,
        );

        // Manually insert in exact first-appearance layout order via serial generate_glyph.
        let mut seen = FxHashSet::default();
        for run in para_buf.layout_runs() {
            for glyph in run.glyphs.iter() {
                let key = SdfCacheKey::new(glyph.font_id, glyph.glyph_id);
                if !seen.insert(key) {
                    continue;
                }
                let (font_data, font_index) = renderer.resolve_face_data(key.font_id).unwrap();
                if let Some(g) =
                    generator.generate_glyph(font_data.as_ref().as_ref(), font_index, key.glyph_id)
                {
                    let metrics = SdfGlyphMetrics {
                        width: g.width,
                        height: g.height,
                        sdf_size: generator.glyph_size() as f32,
                        range: generator.range(),
                        plane_bounds: g.plane_bounds,
                    };
                    atlas_from_serial
                        .insert(ctx.queue(), key, g.width, g.height, &g.data, metrics)
                        .expect("serial insert");
                }
            }
        }
        let serial_insts = renderer.prepare_buffer_sdf(
            &para_buf,
            &mut atlas_from_serial,
            &generator,
            ctx.queue(),
            [0.0, 0.0],
            32.0,
            0.0,
        );

        assert_eq!(batch_insts.len(), serial_insts.len());
        for (i, (b, s)) in batch_insts.iter().zip(serial_insts.iter()).enumerate() {
            assert_eq!(b.uv, s.uv, "UV mismatch at instance {i}");
            assert_eq!(b.position, s.position, "position mismatch at instance {i}");
            assert_eq!(b.size, s.size, "size mismatch at instance {i}");
        }
    }

    #[cfg(feature = "default-fonts")]
    #[test]
    #[ignore = "requires GPU backend"]
    fn startup_warm_populates_latin_set_and_first_frame_generates_nothing() {
        let mut ctx = pollster::block_on(crate::HeadlessContext::new(
            crate::HeadlessConfig::new(320, 120).with_text(),
        ))
        .expect("headless context");

        // Compositor::new warmed printable ASCII into the SDF atlas without
        // bumping the per-frame rasterization counter.
        let rasterized_after_init = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer")
            .glyphs_rasterized();
        assert_eq!(rasterized_after_init, 0);

        let root = crate::View::new()
            .style(crate::Style::new().width(320.0).height(120.0))
            .text("The quick brown fox jumps over the lazy dog 0123456789!")
            .font_size(18.0)
            .text_color(crate::Color::WHITE)
            .text_scalable();
        let mut tree = crate::ViewTree::new(root).expect("view tree");
        let measurer = ctx.compositor_mut().text_renderer_mut().expect("measurer");
        tree.compute_layout_with_text(320.0, 120.0, measurer)
            .expect("layout");
        let _pixels = ctx
            .render_view_tree(&tree, wgpu::Color::BLACK)
            .expect("first scalable frame");

        let rasterized_after_frame1 = ctx
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer")
            .glyphs_rasterized();
        assert_eq!(
            rasterized_after_frame1, 0,
            "first frame of scalable Latin text must hit the startup-warmed SDF atlas with zero generation"
        );
    }
}
