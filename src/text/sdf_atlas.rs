//! GPU texture atlas for SDF glyph caching (MTSDF format).
//!
//! Similar to [`GlyphAtlas`](super::GlyphAtlas) but stores Multi-channel Signed
//! Distance Fields instead of rasterized coverage. MTSDF uses 4 channels:
//! - RGB: Multi-channel SDF for sharp corner preservation
//! - A: True SDF for effects (outlines, glows, shadows)
//!
//! # Key Differences from Raster Atlas
//!
//! | Aspect | Raster (GlyphAtlas) | SDF (SdfAtlas) |
//! |--------|---------------------|----------------|
//! | Format | R8 (1 byte/pixel) | RGBA8 (4 bytes/pixel) |
//! | Cache key | font_id + glyph_id + size | font_id + glyph_id (size-independent) |
//! | Scaling | Blurs at non-native size | Sharp at any scale |
//! | Memory | ~1MB for 1024² | ~16MB for 2048² |
//! | Best for | Body text at fixed size | Headlines, animated text, zoom |
//!
//! # Growth and Eviction
//!
//! Both atlases share one [`ShelfPacker`](super::shelf_packer): the SDF atlas
//! grows mid-frame and evicts only what the current frame does not use, as the
//! [raster atlas](super::GlyphAtlas) describes.
//!
//! # Resolution Independence
//!
//! SDF glyphs are generated at a fixed size (e.g., 48px) but can be rendered
//! at any size without blur. The `screen_px_range` parameter in the shader
//! ensures consistent anti-aliasing thickness regardless of render scale.

use super::atlas::{FontId, GlyphLocation, atlas_extent, clear_rect, clear_rows, grow_texture};
use super::shelf_packer::{Full, ShelfPacker};

/// Metrics for an SDF glyph, used to properly position and scale during rendering.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SdfGlyphMetrics {
    /// Width of the glyph in the atlas (pixels)
    pub width: u32,
    /// Height of the glyph in the atlas (pixels)
    pub height: u32,
    /// The em size (pixels per em) at which the SDF was generated
    pub sdf_size: f32,
    /// Distance field range in pixels (spread)
    pub range: f32,
    /// Glyph bounds in em units relative to typographic origin (pen position on baseline).
    ///
    /// To position at render time (Y-down screen coordinates):
    /// ```ignore
    /// let x = pen_x + plane_bounds.left * font_size;
    /// let y = baseline_y - plane_bounds.top * font_size;
    /// let w = plane_bounds.width() * font_size;
    /// let h = plane_bounds.height() * font_size;
    /// ```
    pub plane_bounds: fontdf::PlaneBounds,
}

/// Location and metrics for a cached SDF glyph.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SdfGlyphLocation {
    /// X position in atlas (pixels)
    pub x: u32,
    /// Y position in atlas (pixels)
    pub y: u32,
    /// Glyph metrics
    pub metrics: SdfGlyphMetrics,
}

impl SdfGlyphLocation {
    fn new(location: GlyphLocation, metrics: SdfGlyphMetrics) -> Self {
        Self {
            x: location.x,
            y: location.y,
            metrics,
        }
    }

    /// The glyph's UV rectangle `[u0, v0, u1, v1]`, in atlas texels — see
    /// [`GlyphLocation::uv`].
    pub fn uv(&self) -> [f32; 4] {
        GlyphLocation {
            x: self.x,
            y: self.y,
            width: self.metrics.width,
            height: self.metrics.height,
        }
        .uv()
    }
}

/// Error when SDF atlas operations fail.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum SdfAtlasError {
    /// The glyphs the current frame draws fill the atlas at its maximum size,
    /// or the glyph alone is larger than it.
    Full {
        /// Current number of glyphs cached
        cached_glyphs: usize,
        /// Atlas size in pixels (width = height)
        atlas_size: u32,
    },
}

impl std::fmt::Display for SdfAtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full {
                cached_glyphs,
                atlas_size,
            } => {
                write!(
                    f,
                    "SDF glyph atlas full: the frame's glyphs need more than a \
                     {atlas_size}x{atlas_size} atlas ({cached_glyphs} glyphs cached)"
                )
            }
        }
    }
}

impl std::error::Error for SdfAtlasError {}

/// Cache key for SDF glyphs.
///
/// Unlike raster glyphs, SDF glyphs are resolution-independent, so the key
/// does not include font size. One SDF can be rendered at any size. Variable-
/// font axis coordinates are hashed into the key so distinct weights/axes of
/// a variable font never alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SdfCacheKey {
    /// Opaque font face identifier.
    pub font_id: FontId,
    /// Glyph identifier within the font.
    pub glyph_id: u16,
    variations_hash: u64,
}

impl SdfCacheKey {
    /// Creates a new cache key for a static (or default-variation) glyph.
    pub const fn new(font_id: FontId, glyph_id: u16) -> Self {
        Self {
            font_id,
            glyph_id,
            variations_hash: 0,
        }
    }

    /// Creates a cache key including a hash of normalized variable-font coordinates.
    pub(crate) const fn with_variations(
        font_id: FontId,
        glyph_id: u16,
        variations_hash: u64,
    ) -> Self {
        Self {
            font_id,
            glyph_id,
            variations_hash,
        }
    }
}

/// SDF glyph atlas for caching MTSDF glyphs on the GPU.
///
/// Packs glyphs like [`GlyphAtlas`](super::GlyphAtlas), into an RGBA8 texture
/// whose RGB channels hold the multi-channel SDF for sharp corners and whose A
/// channel holds the true SDF for effects.
///
/// # Usage
///
/// ```ignore
/// // Create atlas (2048x2048 initial, grows up to 4096x4096)
/// let mut sdf_atlas = SdfAtlas::new(&device, 2048, 4096);
///
/// // Insert generated MTSDF glyph
/// let location = sdf_atlas.insert(
///     &queue,
///     SdfCacheKey::new(font_id, glyph_id),
///     width, height,
///     &mtsdf_rgba_data,
///     metrics,
/// )?;
///
/// // The glyph's rectangle in texels, for its instance
/// let uv = location.uv();
/// ```
pub struct SdfAtlas {
    /// Kept to replace the texture when the atlas grows mid-frame.
    device: wgpu::Device,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    packer: ShelfPacker<SdfCacheKey, SdfGlyphMetrics>,
}

impl SdfAtlas {
    /// Default initial atlas size (2048×2048 = 16MB for RGBA8).
    pub const DEFAULT_SIZE: u32 = 2048;

    /// Default maximum atlas size for auto-growth: the portable texture
    /// limit (4096×4096 = 64MB for RGBA8).
    pub const DEFAULT_MAX_SIZE: u32 = crate::backend::PORTABLE_TEXTURE_LIMIT;

    /// Default padding between glyphs (accounts for SDF spread).
    pub const DEFAULT_PADDING: u32 = 2;

    /// Creates a new SDF atlas with the given initial and maximum sizes.
    ///
    /// The atlas starts at `size` and automatically doubles when full,
    /// up to `max_size`. Both are clamped to the device's 2D texture limit,
    /// and a `max_size` below `size` means no growth.
    pub fn new(device: &wgpu::Device, size: u32, max_size: u32) -> Self {
        let limit = device.limits().max_texture_dimension_2d;
        if size.max(max_size) > limit {
            tracing::warn!(
                size,
                max_size,
                limit,
                "SDF atlas request exceeds the device's texture limit; clamping"
            );
        }
        let (size, max_size) = atlas_extent(size, max_size, limit);
        tracing::info!(size, max_size, "Creating SDF atlas");
        let texture = Self::create_texture(device, size);
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            device: device.clone(),
            texture,
            texture_view,
            packer: ShelfPacker::new(size, max_size, Self::DEFAULT_PADDING),
        }
    }

    /// Creates a new SDF atlas with default initial and max sizes.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    /// Creates the GPU texture for the atlas.
    fn create_texture(device: &wgpu::Device, size: u32) -> wgpu::Texture {
        crate::backend::allocate::atlas_texture(
            device,
            "SDF Glyph Atlas Texture",
            size,
            wgpu::TextureFormat::Rgba8Unorm,
        )
    }

    /// Returns the maximum atlas size.
    #[inline]
    pub fn max_size(&self) -> u32 {
        self.packer.max_side()
    }

    /// Returns the atlas texture view.
    ///
    /// Growth replaces the texture, so take the view when binding it, not
    /// before the frame's text is prepared.
    #[inline]
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    /// Returns the atlas size.
    #[inline]
    pub fn size(&self) -> u32 {
        self.texture.width()
    }

    /// Looks up a cached glyph, keeping it resident for the current frame.
    pub fn get(&mut self, key: &SdfCacheKey) -> Option<SdfGlyphLocation> {
        self.packer
            .get(key)
            .map(|(location, &metrics)| SdfGlyphLocation::new(location, metrics))
    }

    /// Whether the atlas refused `key` before and still has no room for it:
    /// `true` means its distance field is not worth generating. See
    /// [`GlyphAtlas::refuses`](super::GlyphAtlas::refuses).
    pub fn refuses(&mut self, key: &SdfCacheKey) -> bool {
        self.packer.refuses(key)
    }

    /// Ends the frame: glyphs it drew may be evicted from the next one on.
    /// See [`GlyphAtlas::end_frame`](super::GlyphAtlas::end_frame).
    pub fn end_frame(&mut self) {
        self.packer.end_frame();
    }

    /// Generation counter incremented whenever shelf eviction frees cached glyphs.
    pub fn generation(&self) -> u64 {
        self.packer.generation()
    }

    /// Inserts an MTSDF glyph into the atlas.
    ///
    /// The glyph data should be RGBA8 format (4 bytes per pixel). A glyph
    /// already cached returns its location.
    ///
    /// When nothing fits, the atlas grows, and at its maximum evicts what the
    /// current frame does not use.
    ///
    /// # Errors
    ///
    /// Returns [`SdfAtlasError::Full`] when the glyphs the current frame uses
    /// fill the atlas at its maximum size. The atlas
    /// [`refuses`](Self::refuses) the glyph from then on.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: SdfCacheKey,
        width: u32,
        height: u32,
        data: &[u8],
        metrics: SdfGlyphMetrics,
    ) -> Result<SdfGlyphLocation, SdfAtlasError> {
        if let Some(location) = self.get(&key) {
            return Ok(location);
        }
        let placed = self.packer.insert(key, width, height, metrics);
        if let Some(grown) = grow_texture(
            &self.device,
            queue,
            &self.texture,
            self.packer.side(),
            Self::create_texture,
        ) {
            tracing::info!(
                new_size = self.packer.side(),
                cached_glyphs = self.packer.len(),
                "Grew SDF atlas"
            );
            self.texture_view = grown.create_view(&wgpu::TextureViewDescriptor::default());
            self.texture = grown;
        }
        for rows in self.packer.take_freed_rows() {
            clear_rows(queue, &self.texture, rows, 4);
        }
        for rect in self.packer.take_freed_rects() {
            clear_rect(queue, &self.texture, rect, 4);
        }
        let location = placed.map_err(|Full| SdfAtlasError::Full {
            cached_glyphs: self.packer.len(),
            atlas_size: self.size(),
        })?;

        if !location.is_empty() && !data.is_empty() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: location.x,
                        y: location.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width * 4), // RGBA8 = 4 bytes per pixel
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }
        Ok(SdfGlyphLocation::new(location, metrics))
    }

    /// Returns the number of cached glyphs.
    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.packer.len()
    }

    /// Returns true if the atlas has no cached glyphs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.packer.len() == 0
    }

    /// Returns `(texels covered by glyphs, texels in the atlas)`.
    #[inline]
    pub fn usage(&self) -> (u64, u64) {
        let side = u64::from(self.size());
        (self.packer.texels_used(), side * side)
    }

    /// Returns the atlas fill percentage (0.0 to 100.0).
    #[inline]
    pub fn fill_percentage(&self) -> f32 {
        self.packer.fill_percentage()
    }

    /// Returns true if the atlas is more than 80% full.
    #[inline]
    pub fn is_nearly_full(&self) -> bool {
        self.fill_percentage() > 80.0
    }

    /// Returns atlas statistics for monitoring.
    pub fn stats(&self) -> super::AtlasStats {
        self.packer.stats()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_location_reads_as_its_texel_rectangle() {
        let location = SdfGlyphLocation {
            x: 512,
            y: 256,
            metrics: SdfGlyphMetrics {
                width: 256,
                height: 128,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
            },
        };
        assert_eq!(location.uv(), [512.0, 256.0, 768.0, 384.0]);
    }

    #[test]
    fn sdf_cache_key_new() {
        let key = SdfCacheKey::new(FontId::dummy(), 65);
        assert_eq!(key.font_id, FontId::dummy());
        assert_eq!(key.glyph_id, 65);
    }

    #[test]
    fn sdf_cache_key_equality() {
        let key1 = SdfCacheKey::new(FontId::dummy(), 65);
        let key2 = SdfCacheKey::new(FontId::dummy(), 65);
        let key3 = SdfCacheKey::new(FontId::dummy(), 66);

        assert_eq!(key1, key2);
        assert_ne!(key1, key3);
    }
}
