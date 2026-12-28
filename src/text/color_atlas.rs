//! GPU texture atlas for RGBA color glyphs (emoji, COLR, CBDT/sbix bitmaps).
//!
//! Sibling of [`GlyphAtlas`](super::GlyphAtlas), backed by a single
//! `Rgba8UnormSrgb` texture packed by [`ShelfPacker`](super::shelf_packer).
//!
//! # Lazy GPU Allocation
//!
//! Unlike the mask atlas, the color atlas allocates no GPU texture until the
//! first color glyph is inserted. Applications that render no color emoji pay
//! zero VRAM and never bind this atlas.
//!
//! # Premultiplied Linear Texels in `Rgba8UnormSrgb`
//!
//! Color glyphs are composited with `PREMULTIPLIED_ALPHA_BLENDING` so bilinear
//! filtering across transparent glyph edges never bleeds dark fringes. Because
//! the atlas texture format is `Rgba8UnormSrgb`, the hardware decodes stored
//! RGB bytes from sRGB to linear on sample. Uploading naive sRGB-premultiplied
//! bytes `(r_s * a)` would therefore decode to `r_lin * a^2.2`, producing a
//! dark halo around anti-aliased light edges over light backgrounds.
//!
//! Instead, both straight-alpha sources (CBDT/sbix PNG bitmaps) and
//! sRGB-premultiplied sources (swash COLRv0, tiny-skia COLRv1) are normalized
//! on upload so the stored sRGB bytes decode to exact **linear premultiplied**
//! values `r_lin * a`. Opaque pixels (`a == 255`) pass through verbatim.

use super::atlas::{
    AtlasError, AtlasGlyph, AtlasStats, Bearing, GlyphKey, GlyphPlacement, atlas_extent,
    atlas_max_pages, atlas_texture_view, clear_rect, clear_rows, resize_atlas_texture,
};
use super::shelf_packer::{AtlasRows, Full, PagedShelfPacker};

/// Bytes per texel in an `Rgba8UnormSrgb` texture.
const BYTES_PER_TEXEL: u32 = 4;

/// Decodes an sRGB byte `0..=255` to linear light `0.0..=1.0` (IEC 61966-2-1).
#[inline]
fn srgb_u8_to_linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Encodes a linear light value `0.0..=1.0` to an sRGB byte `0..=255`
/// (IEC 61966-2-1).
#[inline]
fn linear_to_srgb_u8(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let encoded = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round() as u8
}

/// Converts straight-alpha sRGB RGBA bytes (e.g. decoded CBDT/sbix PNG strikes)
/// into sRGB-encoded linear-premultiplied bytes for upload into an
/// `Rgba8UnormSrgb` atlas.
///
/// Opaque pixels (`a == 255`) copy verbatim; fully transparent pixels zero out.
pub(crate) fn straight_srgb_to_linear_premul_srgb(straight_rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(straight_rgba.len());
    let (pixels, _) = straight_rgba.as_chunks::<4>();
    for &[r, g, b, a] in pixels {
        match a {
            0 => out.extend_from_slice(&[0, 0, 0, 0]),
            255 => out.extend_from_slice(&[r, g, b, 255]),
            _ => {
                let alpha = f32::from(a) / 255.0;
                out.extend_from_slice(&[
                    linear_to_srgb_u8(srgb_u8_to_linear(r) * alpha),
                    linear_to_srgb_u8(srgb_u8_to_linear(g) * alpha),
                    linear_to_srgb_u8(srgb_u8_to_linear(b) * alpha),
                    a,
                ]);
            }
        }
    }
    out
}

/// Converts sRGB-premultiplied RGBA bytes (e.g. swash COLRv0 or tiny-skia
/// COLRv1 pixmaps) into sRGB-encoded linear-premultiplied bytes for upload
/// into an `Rgba8UnormSrgb` atlas.
///
/// Opaque pixels (`a == 255`) copy verbatim; fully transparent pixels zero out.
pub(crate) fn srgb_premul_to_linear_premul_srgb(premul_rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(premul_rgba.len());
    let (pixels, _) = premul_rgba.as_chunks::<4>();
    for &[r, g, b, a] in pixels {
        match a {
            0 => out.extend_from_slice(&[0, 0, 0, 0]),
            255 => out.extend_from_slice(&[r, g, b, 255]),
            _ => {
                let alpha = f32::from(a) / 255.0;
                let unpremul = |c: u8| -> u8 {
                    (f32::from(c) / alpha)
                        .clamp(0.0, f32::from(u8::MAX))
                        .round() as u8
                };
                out.extend_from_slice(&[
                    linear_to_srgb_u8(srgb_u8_to_linear(unpremul(r)) * alpha),
                    linear_to_srgb_u8(srgb_u8_to_linear(unpremul(g)) * alpha),
                    linear_to_srgb_u8(srgb_u8_to_linear(unpremul(b)) * alpha),
                    a,
                ]);
            }
        }
    }
    out
}

/// Multi-page GPU texture atlas for caching RGBA color glyphs.
///
/// Allocates its backing `texture_2d_array<f32>` (`Rgba8UnormSrgb`) lazily on
/// first insert and stores premultiplied linear-encoded RGBA texels.
pub struct ColorGlyphAtlas {
    /// Kept to allocate the texture lazily and resize it on growth/spills/compaction.
    device: wgpu::Device,
    /// Backing GPU texture array and `D2Array` view, created lazily on first insert.
    texture: Option<(wgpu::Texture, wgpu::TextureView)>,
    packer: PagedShelfPacker<GlyphKey, Bearing>,
}

impl ColorGlyphAtlas {
    /// Default initial atlas page size (512×512 = 1 MiB for RGBA8).
    pub const DEFAULT_SIZE: u32 = 512;

    /// Default maximum atlas page size for auto-growth (2048×2048 = 16 MiB per
    /// page for RGBA8, matching the mask atlas's 16 MiB per-page ceiling).
    pub const DEFAULT_MAX_SIZE: u32 = 2048;

    /// Default maximum number of array pages (4 × 2048×2048 RGBA8 = 64 MiB cap).
    pub const DEFAULT_MAX_PAGES: u32 = 4;

    /// Texels between glyphs: bilinear sampling at a glyph's edge reads one
    /// texel beyond it.
    const PADDING: u32 = 1;

    /// Creates a new color glyph atlas with the given initial and maximum page
    /// sizes and [`DEFAULT_MAX_PAGES`](Self::DEFAULT_MAX_PAGES) maximum pages.
    ///
    /// Extents and layer count are clamped to the device's limits. No GPU
    /// texture is allocated until the first color glyph is inserted.
    pub fn new(device: &wgpu::Device, size: u32, max_size: u32) -> Self {
        Self::with_max_pages(device, size, max_size, Self::DEFAULT_MAX_PAGES)
    }

    /// Creates a new color glyph atlas with an explicit page cap `max_pages`
    /// (clamped to `1..=device.limits().max_texture_array_layers`).
    pub fn with_max_pages(device: &wgpu::Device, size: u32, max_size: u32, max_pages: u32) -> Self {
        let limits = device.limits();
        let limit = limits.max_texture_dimension_2d;
        if size.max(max_size) > limit {
            tracing::warn!(
                size,
                max_size,
                limit,
                "Color glyph atlas request exceeds the device's texture limit; clamping"
            );
        }
        let max_layers = limits.max_texture_array_layers;
        if max_pages > max_layers {
            tracing::warn!(
                max_pages,
                max_layers,
                "Color glyph atlas max_pages exceeds device max_texture_array_layers; clamping"
            );
        }
        let (size, max_size) = atlas_extent(size, max_size, limit);
        let max_pages = atlas_max_pages(max_pages, max_layers);
        Self {
            device: device.clone(),
            texture: None,
            packer: PagedShelfPacker::new(size, max_size, Self::PADDING, max_pages),
        }
    }

    /// Creates a new color glyph atlas with default initial size, max size, and max pages.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    fn create_texture(device: &wgpu::Device, size: u32, layers: u32) -> wgpu::Texture {
        crate::backend::allocate::atlas_texture(
            device,
            "Color Glyph Atlas Texture",
            size,
            layers,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        )
    }

    /// Ensures the backing GPU texture array exists at `(packer.side(), packer.page_count())`,
    /// returning a reference to it.
    fn ensure_texture(&mut self) -> &wgpu::Texture {
        let side = self.packer.side();
        let pages = self.packer.page_count();
        let (texture, _) = self.texture.get_or_insert_with(|| {
            tracing::info!(
                size = side,
                max_size = self.packer.max_side(),
                pages,
                max_pages = self.packer.max_pages(),
                "Allocating color glyph atlas texture array"
            );
            let tex = Self::create_texture(&self.device, side, pages);
            let view = atlas_texture_view(&tex);
            (tex, view)
        });
        texture
    }

    /// Returns true once the backing GPU texture has been allocated.
    #[inline]
    pub fn has_texture(&self) -> bool {
        self.texture.is_some()
    }

    /// Returns the maximum atlas page size.
    #[inline]
    pub fn max_size(&self) -> u32 {
        self.packer.max_side()
    }

    /// Returns the current number of active `texture_2d_array` pages (`>= 1`).
    #[inline]
    pub fn page_count(&self) -> u32 {
        self.packer.page_count()
    }

    /// Returns the configured maximum number of `texture_2d_array` pages.
    #[inline]
    pub fn max_pages(&self) -> u32 {
        self.packer.max_pages()
    }

    /// Returns the number of array layers currently allocated on the GPU texture
    /// (`0` while lazily unallocated).
    #[inline]
    pub fn gpu_page_count(&self) -> u32 {
        self.texture
            .as_ref()
            .map_or(0, |(tex, _)| tex.depth_or_array_layers())
    }

    /// Returns the atlas texture view, or `None` if no color glyph has been
    /// inserted yet.
    ///
    /// Growth replaces the texture, so take the view when binding it, not
    /// before the frame's text is prepared.
    #[inline]
    pub fn texture_view(&self) -> Option<&wgpu::TextureView> {
        self.texture.as_ref().map(|(_, view)| view)
    }

    /// Returns the current atlas side length in texels (`0` while lazily
    /// unallocated, or the backing texture's side once allocated).
    #[inline]
    pub fn size(&self) -> u32 {
        self.texture.as_ref().map_or(0, |(tex, _)| tex.width())
    }

    /// Returns the generation counter.
    ///
    /// Increments whenever an eviction frees glyphs.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.packer.generation()
    }

    /// Looks up a cached color glyph, keeping it resident for the current frame.
    pub fn get(&mut self, key: &GlyphKey) -> Option<AtlasGlyph> {
        let key = key.undilated();
        self.packer
            .get(&key)
            .map(|(location, &bearing)| AtlasGlyph::new(location, bearing))
    }

    /// Whether the atlas refused `key` before and still has no room for it.
    pub fn refuses(&mut self, key: &GlyphKey) -> bool {
        let key = key.undilated();
        self.packer.refuses(&key)
    }

    /// Keeps the color glyphs on `rows` resident for the current frame.
    pub(crate) fn keep(&mut self, rows: &AtlasRows) {
        self.packer.keep(rows);
    }

    /// Ends the frame: glyphs it drew may be evicted from the next one on, and
    /// trailing idle spill pages are released from the packer.
    pub fn end_frame(&mut self) {
        self.packer.end_frame();
    }

    /// Compacts the backing GPU `texture_2d_array` if allocated and trailing
    /// idle spill pages were released by [`end_frame`](Self::end_frame).
    pub fn compact(&mut self, queue: &wgpu::Queue) -> bool {
        let target_side = self.packer.side();
        let target_layers = self.packer.page_count();
        if let Some((texture, texture_view)) = self.texture.as_mut()
            && let Some(resized) = resize_atlas_texture(
                &self.device,
                queue,
                texture,
                target_side,
                target_layers,
                Self::create_texture,
            )
        {
            tracing::info!(
                side = target_side,
                pages = target_layers,
                cached_glyphs = self.packer.len(),
                "Compacted color glyph atlas texture array"
            );
            *texture_view = atlas_texture_view(&resized);
            *texture = resized;
            return true;
        }
        false
    }

    /// Inserts a color glyph rasterized at `placement` into the atlas.
    ///
    /// `data` must be RGBA8 bytes (`4 * width * height`), already encoded as
    /// sRGB linear-premultiplied texels (`straight_srgb_to_linear_premul_srgb` and
    /// `srgb_premul_to_linear_premul_srgb`).
    ///
    /// # Errors
    ///
    /// Returns [`AtlasError::Full`] when the current frame's color glyphs fill
    /// all pages at `max_size` or the glyph alone is larger than `max_size`.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: GlyphKey,
        placement: GlyphPlacement,
        data: &[u8],
    ) -> Result<AtlasGlyph, AtlasError> {
        let key = key.undilated();
        if let Some(glyph) = self.get(&key) {
            return Ok(glyph);
        }
        let GlyphPlacement {
            left,
            top,
            width,
            height,
        } = placement;
        let bearing = Bearing { left, top };
        let placed = self.packer.insert(key, width, height, bearing);

        let target_side = self.packer.side();
        let target_layers = self.packer.page_count();
        if let Some((texture, texture_view)) = self.texture.as_mut() {
            if let Some(resized) = resize_atlas_texture(
                &self.device,
                queue,
                texture,
                target_side,
                target_layers,
                Self::create_texture,
            ) {
                tracing::info!(
                    new_size = target_side,
                    pages = target_layers,
                    cached_glyphs = self.packer.len(),
                    "Resized color glyph atlas texture array"
                );
                *texture_view = atlas_texture_view(&resized);
                *texture = resized;
            }
            for (page, rows) in self.packer.take_freed_rows() {
                clear_rows(queue, texture, page, rows, BYTES_PER_TEXEL);
            }
            for rect in self.packer.take_freed_rects() {
                clear_rect(queue, texture, rect, BYTES_PER_TEXEL);
            }
        } else {
            // Drain any freed rows/rects bookkeeping (none possible before first insert).
            let _ = self.packer.take_freed_rows();
            let _ = self.packer.take_freed_rects();
        }

        let location = placed.map_err(|Full| AtlasError::Full {
            cached_glyphs: self.packer.len(),
            atlas_size: self.packer.side(),
        })?;

        if !location.is_empty() && !data.is_empty() {
            let expected_len = (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(BYTES_PER_TEXEL as usize);
            if data.len() >= expected_len {
                let texture = self.ensure_texture();
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: location.x,
                            y: location.y,
                            z: location.page,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &data[..expected_len],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(width * BYTES_PER_TEXEL),
                        rows_per_image: Some(height),
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        Ok(AtlasGlyph::new(location, bearing))
    }

    /// Returns the number of cached color glyphs.
    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.packer.len()
    }

    /// Returns true if the atlas has no cached color glyphs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.packer.len() == 0
    }

    /// Returns `(texels covered by glyphs, total texels across active pages)`.
    #[inline]
    pub fn usage(&self) -> (u64, u64) {
        let side = u64::from(self.size());
        (
            self.packer.texels_used(),
            side * side * u64::from(self.page_count()),
        )
    }

    /// Returns the atlas fill percentage (0.0 to 100.0).
    #[inline]
    pub fn fill_percentage(&self) -> f32 {
        self.packer.fill_percentage()
    }

    /// Returns atlas statistics for monitoring.
    pub fn stats(&self) -> AtlasStats {
        self.packer.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_srgb_premultiply_keeps_opaque_and_zeroes_transparent() {
        let input = [
            255, 128, 64, 255, // opaque
            200, 100, 50, 0, // transparent
        ];
        let out = straight_srgb_to_linear_premul_srgb(&input);
        assert_eq!(out, [255, 128, 64, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn straight_srgb_premultiply_encodes_linear_premul_for_srgb_texture() {
        // Straight white at 50% alpha: linear premul = 0.50196; sRGB encode ≈ 188.
        // Hardware sRGB decode then yields ~0.502 linear, so white-over-white
        // blends to 0.502 + 1.0 * (1 - 0.502) = 1.0 with zero dark halo.
        let out = straight_srgb_to_linear_premul_srgb(&[255, 255, 255, 128]);
        assert_eq!(out[3], 128);
        let decoded_r = srgb_u8_to_linear(out[0]);
        let alpha = 128.0 / 255.0;
        assert!(
            (decoded_r - alpha).abs() < 0.01,
            "decoded linear {decoded_r} should match alpha {alpha}"
        );
        // Naive sRGB-space premul would store 128, decoding to ~0.216 linear.
        assert!(out[0] > 180, "expected ~188, got {}", out[0]);
    }

    #[test]
    fn srgb_premul_conversion_recovers_linear_premul_without_halo() {
        // tiny-skia / swash COLRv0 white at 50% alpha is stored as (128,128,128,128).
        let out = srgb_premul_to_linear_premul_srgb(&[128, 128, 128, 128]);
        assert_eq!(out[3], 128);
        let decoded_r = srgb_u8_to_linear(out[0]);
        let alpha = 128.0 / 255.0;
        assert!(
            (decoded_r - alpha).abs() < 0.01,
            "decoded linear {decoded_r} should match alpha {alpha}"
        );
        // Opaque and transparent fast paths.
        assert_eq!(
            srgb_premul_to_linear_premul_srgb(&[250, 120, 30, 255, 10, 20, 30, 0]),
            [250, 120, 30, 255, 0, 0, 0, 0]
        );
    }

    #[test]
    fn color_atlas_constants_match_budget() {
        assert_eq!(ColorGlyphAtlas::DEFAULT_SIZE, 512);
        assert_eq!(ColorGlyphAtlas::DEFAULT_MAX_SIZE, 2048);
        assert_eq!(ColorGlyphAtlas::DEFAULT_MAX_PAGES, 4);
    }
}
