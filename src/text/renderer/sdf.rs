//! Distance-field (SDF) text preparation (`text-sdf` feature).

#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
use std::sync::Arc;

use rustc_hash::FxHashSet;

use super::prepare::in_paint_order;
use super::*;
use crate::backend::buffers::SdfTextInstance;
use crate::text::atlas::{FontId, GlyphKeyFlags, SubpixelBin};
use crate::text::sdf_generator::{SdfGlyphRequest, SharedFontBytes};
use crate::text::size::drawable_size;
use crate::text::{SdfAtlas, SdfCacheKey, SdfGenerator, SdfGlyphLocation, SdfGlyphMetrics};

/// Number of unique missing glyphs generated before folding them into the SDF
/// atlas.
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

/// Extracts shared `Arc<dyn AsRef<[u8]> + Send + Sync>` bytes from a `parley::FontData`.
fn shared_bytes_from_font_data(font: &parley::FontData) -> SharedFontBytes {
    let (arc, _) = font.data.clone().into_raw_parts();
    arc
}

impl TextRenderer {
    /// Prepares scalable (SDF) text for rendering.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_buffer_sdf(
        &mut self,
        buffer: &TextBuffer,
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

    /// Prepares scalable (SDF) text, routing color glyphs to `color_atlas`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare_buffer_sdf_with_color(
        &mut self,
        buffer: &TextBuffer,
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

    /// Prepares styled SDF text with outline and shadow effects.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_buffer_sdf_styled(
        &mut self,
        buffer: &TextBuffer,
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
        buffer: &TextBuffer,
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

    #[allow(clippy::too_many_arguments)]
    fn prepare_buffer_sdf_inner(
        &mut self,
        buffer: &TextBuffer,
        sdf_atlas: &mut SdfAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        position: [f32; 2],
        target_size: f32,
        mode: SdfPrepareMode,
    ) -> PreparedSdfText {
        let target_size = drawable_size(target_size);
        if target_size == 0.0 || buffer.logical_font_size == 0.0 {
            return PreparedSdfText {
                sdf: Vec::new(),
                color: Vec::new(),
            };
        }
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let layout_size = buffer.physical_font_size * inv_scale;
        let size_scale = target_size / layout_size;
        let sdf_size = sdf_generator.glyph_size() as f32;
        let sdf_range = sdf_generator.range();
        let letter_spacing = mode.letter_spacing();

        let no_outline = self.ensure_sdf_buffers_in_atlas(
            &[buffer],
            sdf_atlas,
            color_atlas.is_some(),
            sdf_generator,
            queue,
        );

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
                let norm_coords = run.normalized_coords();
                coords_scratch.clear();
                coords_scratch.extend(norm_coords.iter().map(|c| c.to_bits()));
                let var_hash = hash_normalized_coords(coords_scratch.iter().copied());
                let synth_flags = synthesis_flags(run.synthesis());
                let glyph_size = run.font_size() * inv_scale * size_scale;
                let metadata = glyph_run.style().brush;

                for glyph in glyph_run.positioned_glyphs() {
                    let pen_x =
                        glyph.x * inv_scale * size_scale + visible_index as f32 * letter_spacing;
                    let baseline_y = glyph.y * inv_scale * size_scale;
                    visible_index += 1;

                    let Ok(glyph_id) = u16::try_from(glyph.id) else {
                        continue;
                    };

                    if let Some(ca) = color_atlas.as_deref_mut()
                        && let Some(quad) = self.try_color_glyph_at_size(
                            ca,
                            queue,
                            font_id,
                            font_bytes,
                            face_index,
                            &coords_scratch,
                            var_hash,
                            synth_flags,
                            glyph_id,
                            glyph_size * scale,
                        )
                    {
                        let logical_scale = quad.stretch * inv_scale;
                        let base_x = pen_x + quad.glyph.left as f32 * logical_scale;
                        let base_y = baseline_y - quad.glyph.top as f32 * logical_scale;
                        let base_w = quad.glyph.location.width as f32 * logical_scale;
                        let base_h = quad.glyph.location.height as f32 * logical_scale;
                        let uv = quad.glyph.location.uv();
                        let page = quad.glyph.location.page;
                        let instance = match mode {
                            SdfPrepareMode::Plain { alpha, .. } => TextInstance::new(
                                [position[0] + base_x, position[1] + base_y],
                                [base_w, base_h],
                                uv,
                                [1.0, 1.0, 1.0, alpha],
                            )
                            .with_page(page),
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
                                .with_page(page)
                            }
                        };
                        color_instances.push(instance);
                        continue;
                    }

                    let sdf_key = SdfCacheKey::with_variations(font_id, glyph_id, var_hash);
                    if no_outline.contains(&sdf_key) {
                        continue;
                    }
                    let Some(location) = self.sdf_atlas_glyph(
                        sdf_atlas,
                        sdf_generator,
                        queue,
                        sdf_key,
                        font_bytes,
                        face_index,
                        &coords_scratch,
                    ) else {
                        continue;
                    };
                    let (uv, metrics) = (location.uv(), location.metrics);
                    let page = location.page;
                    let pb = &metrics.plane_bounds;
                    let base_x = pen_x + pb.left * glyph_size;
                    let base_y = baseline_y - pb.top * glyph_size;
                    let base_w = pb.width() * glyph_size;
                    let base_h = pb.height() * glyph_size;

                    let instance = match mode {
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

                            let shadow_pad_x =
                                style.shadow_offset[0].abs() + style.shadow_blur + 2.0;
                            let shadow_pad_y =
                                style.shadow_offset[1].abs() + style.shadow_blur + 2.0;
                            let pad_x = shadow_pad_x.max(style.outline_width + 2.0);
                            let pad_y = shadow_pad_y.max(style.outline_width + 2.0);

                            let [u0, v0, u1, v1] = uv;
                            let uv_per_px_x = (u1 - u0) / glyph_w;
                            let uv_per_px_y = (v1 - v0) / glyph_h;

                            let pivot = match transform.origin {
                                None => [pad_x, pb.top * glyph_size * scale_y + pad_y],
                                Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                            };

                            SdfTextInstance::with_transform(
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
                            )
                            .with_glyph_uv_bounds(uv)
                        }
                    }
                    .with_style(metadata as u32)
                    .with_page(page);
                    instances.push(instance);
                }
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

    /// Rasterizes a glyph into `color_atlas` at `drawn_px_per_em` (capped at
    /// `MAX_RASTER_PX_PER_EM`) if and only if it is a color glyph.
    #[allow(clippy::too_many_arguments)]
    fn try_color_glyph_at_size(
        &mut self,
        color_atlas: &mut ColorGlyphAtlas,
        queue: &wgpu::Queue,
        font_id: FontId,
        font_data: &[u8],
        face_index: u32,
        normalized_coords: &[i16],
        variations_hash: u64,
        synth_flags: GlyphKeyFlags,
        glyph_id: u16,
        drawn_px_per_em: f32,
    ) -> Option<SizedColorGlyph> {
        let raster_px = drawn_px_per_em.min(crate::text::MAX_RASTER_PX_PER_EM);
        let stretch = if drawn_px_per_em > crate::text::MAX_RASTER_PX_PER_EM {
            drawn_px_per_em / crate::text::MAX_RASTER_PX_PER_EM
        } else {
            1.0
        };
        let cache_key = GlyphKey::new_raster(
            font_id,
            glyph_id,
            raster_px,
            SubpixelBin::Zero,
            SubpixelBin::Zero,
            synth_flags.union(GlyphKeyFlags::DISABLE_HINTING),
            variations_hash,
        );
        if let Some(atlas_glyph) = color_atlas.get(&cache_key) {
            self.degraded_glyphs += usize::from(stretch > 1.0);
            return Some(SizedColorGlyph {
                glyph: atlas_glyph,
                stretch,
            });
        }
        if !self
            .rasterizer
            .is_color_glyph(font_data, face_index, glyph_id)
        {
            return None;
        }
        if color_atlas.refuses(&cache_key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let image =
            self.rasterizer
                .rasterize(font_data, face_index, normalized_coords, cache_key)?;
        let placement = image.placement;
        if !matches!(
            image.content,
            RasterContent::ColorPremulSrgb | RasterContent::ColorStraightSrgb
        ) || placement.width == 0
            || placement.height == 0
        {
            return None;
        }
        self.glyphs_rasterized += 1;
        let pixels = match image.content {
            RasterContent::ColorPremulSrgb => srgb_premul_to_linear_premul_srgb(&image.data),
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
    pub(crate) fn ensure_sdf_buffers_in_atlas(
        &mut self,
        buffers: &[&TextBuffer],
        sdf_atlas: &mut SdfAtlas,
        skip_color_glyphs: bool,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
    ) -> FxHashSet<SdfCacheKey> {
        let mut seen = FxHashSet::default();
        let mut requests = Vec::new();
        let mut resolved_keys = Vec::new();

        for &buffer in buffers {
            for line in buffer.layout.lines() {
                for item in line.items() {
                    let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
                        continue;
                    };
                    let run = glyph_run.run();
                    let font = run.font();
                    let font_id = FontId::new(font.data.id(), font.index);
                    let font_bytes = font.data.data();
                    let face_index = font.index;
                    let norm_coords = run.normalized_coords();
                    let var_hash = hash_normalized_coords(norm_coords.iter().map(|c| c.to_bits()));

                    for glyph in glyph_run.glyphs() {
                        let Ok(glyph_id) = u16::try_from(glyph.id) else {
                            continue;
                        };
                        let key = SdfCacheKey::with_variations(font_id, glyph_id, var_hash);
                        if !seen.insert(key) {
                            continue;
                        }
                        if sdf_atlas.get(&key).is_some() || sdf_atlas.refuses(&key) {
                            continue;
                        }
                        if skip_color_glyphs
                            && self
                                .rasterizer
                                .is_color_glyph(font_bytes, face_index, glyph_id)
                        {
                            continue;
                        }
                        let coords: Vec<i16> = norm_coords.iter().map(|c| c.to_bits()).collect();
                        requests.push(SdfGlyphRequest {
                            font_data: shared_bytes_from_font_data(font),
                            font_index: face_index,
                            glyph_id,
                            normalized_coords: coords,
                        });
                        resolved_keys.push(key);
                    }
                }
            }
        }

        let mut no_outline = FxHashSet::default();
        if requests.is_empty() {
            return no_outline;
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
    #[cfg(feature = "default-fonts")]
    pub(crate) fn warm_sdf_ascii(
        &mut self,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
    ) -> usize {
        use skrifa::MetadataProvider;

        let mut query = self
            .font_cx
            .collection
            .query(&mut self.font_cx.source_cache);
        query.set_families([fontique::QueryFamily::Generic(GenericFamily::SansSerif)]);
        query.set_attributes(fontique::Attributes::default());
        let Some(matched) = query.first_available_font() else {
            return 0;
        };
        let font_id = FontId::new(matched.blob.id(), matched.index);
        let face_index = matched.index;
        let (font_data, _) = matched.blob.clone().into_raw_parts();
        let Ok(font_ref) = skrifa::FontRef::from_index(font_data.as_ref().as_ref(), face_index)
        else {
            return 0;
        };

        let charmap = font_ref.charmap();
        let mut seen = FxHashSet::default();
        let mut keys = Vec::new();
        let mut requests = Vec::new();
        for ch in '\u{0021}'..='\u{007E}' {
            let Some(gid) = charmap.map(ch) else {
                continue;
            };
            let Ok(glyph_id) = u16::try_from(gid.to_u32()) else {
                continue;
            };
            if glyph_id == 0 {
                continue;
            }
            let key = SdfCacheKey::new(font_id, glyph_id);
            if !seen.insert(key) || sdf_atlas.get(&key).is_some() || sdf_atlas.refuses(&key) {
                continue;
            }
            keys.push(key);
            requests.push(SdfGlyphRequest {
                font_data: Arc::clone(&font_data),
                font_index: face_index,
                glyph_id,
                normalized_coords: Vec::new(),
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

    #[allow(clippy::too_many_arguments)]
    fn sdf_atlas_glyph(
        &mut self,
        sdf_atlas: &mut SdfAtlas,
        sdf_generator: &SdfGenerator,
        queue: &wgpu::Queue,
        key: SdfCacheKey,
        font_data: &[u8],
        face_index: u32,
        normalized_coords: &[i16],
    ) -> Option<SdfGlyphLocation> {
        if let Some(location) = sdf_atlas.get(&key) {
            return Some(location);
        }
        if sdf_atlas.refuses(&key) {
            self.skipped_glyphs += 1;
            return None;
        }
        let generated = sdf_generator.generate_glyph_with_coords(
            font_data,
            face_index,
            key.glyph_id,
            normalized_coords,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs two standalone OpenType/TrueType `.ttf` byte buffers into a valid
    /// TrueType Collection (`.ttc` v1) container where face 0 is `ttf0` and
    /// face 1 is `ttf1`, adjusting each face's table directory offsets in place.
    fn pack_ttc(ttf0: &[u8], ttf1: &[u8]) -> Vec<u8> {
        let header_len: usize = 12 + 4 * 2;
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
    fn multi_face_ttc_generates_distinct_sdfs_per_face_index() {
        let regular_ttf =
            wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Regular.woff2"))
                .expect("decompress Inter Regular");
        let bold_ttf = wuff::decompress_woff2(include_bytes!("../../../fonts/Inter-Bold.woff2"))
            .expect("decompress Inter Bold");
        let ttc = pack_ttc(&regular_ttf, &bold_ttf);

        let generator = SdfGenerator::new();
        let g0 = generator
            .generate_char(&ttc, 0, 'A')
            .expect("face 0 'A' must generate");
        let g1 = generator
            .generate_char(&ttc, 1, 'A')
            .expect("face 1 'A' must generate");
        assert_ne!(
            g0.data, g1.data,
            "Regular (face 0) and Bold (face 1) in a .ttc must produce distinct MTSDF bitmaps"
        );
    }

    #[test]
    fn shared_bytes_from_font_data_clones_arc_without_copying() {
        let mut renderer = TextRenderer::new_bundled();
        let buffer = renderer.create_buffer("Hello", 16.0, 20.0);
        let run = buffer
            .layout
            .lines()
            .next()
            .and_then(|l| l.runs().next())
            .expect("shaped run");
        let b1 = shared_bytes_from_font_data(run.font());
        let b2 = shared_bytes_from_font_data(run.font());
        assert!(
            Arc::ptr_eq(&b1, &b2),
            "Blob::into_raw_parts must clone the underlying Arc without copying"
        );
    }
}
