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

use super::atlas::{
    FontId, GlyphLocation, atlas_extent, atlas_max_pages, atlas_texture_view, clear_rect,
    clear_rows, resize_atlas_texture,
};
use super::shelf_packer::{Full, PagedShelfPacker};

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
    pub plane_bounds: super::GlyphPlaneBounds,
}

/// Location and metrics for a cached SDF glyph.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct SdfGlyphLocation {
    /// X position in atlas (pixels)
    pub x: u32,
    /// Y position in atlas (pixels)
    pub y: u32,
    /// Zero-based `texture_2d_array` page (layer) holding this glyph.
    pub page: u32,
    /// Glyph metrics
    pub metrics: SdfGlyphMetrics,
}

impl SdfGlyphLocation {
    fn new(location: GlyphLocation, metrics: SdfGlyphMetrics) -> Self {
        Self {
            x: location.x,
            y: location.y,
            page: location.page,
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
            page: self.page,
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
    /// Kept to replace the texture when the atlas grows, spills, or compacts.
    device: wgpu::Device,
    texture: wgpu::Texture,
    texture_view: wgpu::TextureView,
    packer: PagedShelfPacker<SdfCacheKey, SdfGlyphMetrics>,
}

impl SdfAtlas {
    /// Default initial atlas page size (2048×2048 = 16 MiB for RGBA8).
    pub const DEFAULT_SIZE: u32 = 2048;

    /// Default maximum atlas page size for auto-growth: the portable texture
    /// limit (4096×4096 = 64 MiB per page for RGBA8).
    pub const DEFAULT_MAX_SIZE: u32 = crate::backend::PORTABLE_TEXTURE_LIMIT;

    /// Default maximum number of array pages (2 × 4096×4096 RGBA8 = 128 MiB cap).
    pub const DEFAULT_MAX_PAGES: u32 = 2;

    /// Default padding between glyphs (accounts for SDF spread).
    pub const DEFAULT_PADDING: u32 = 2;

    /// Creates a new SDF atlas with the given initial and maximum page sizes
    /// and [`DEFAULT_MAX_PAGES`](Self::DEFAULT_MAX_PAGES) maximum pages.
    pub fn new(device: &wgpu::Device, size: u32, max_size: u32) -> Self {
        Self::with_max_pages(device, size, max_size, Self::DEFAULT_MAX_PAGES)
    }

    /// Creates a new SDF atlas with an explicit page cap `max_pages` (clamped
    /// to `1..=device.limits().max_texture_array_layers`).
    pub fn with_max_pages(device: &wgpu::Device, size: u32, max_size: u32, max_pages: u32) -> Self {
        let limits = device.limits();
        let limit = limits.max_texture_dimension_2d;
        if size.max(max_size) > limit {
            tracing::warn!(
                size,
                max_size,
                limit,
                "SDF atlas request exceeds the device's texture limit; clamping"
            );
        }
        let max_layers = limits.max_texture_array_layers;
        if max_pages > max_layers {
            tracing::warn!(
                max_pages,
                max_layers,
                "SDF atlas max_pages exceeds device max_texture_array_layers; clamping"
            );
        }
        let (size, max_size) = atlas_extent(size, max_size, limit);
        let max_pages = atlas_max_pages(max_pages, max_layers);
        tracing::info!(size, max_size, max_pages, "Creating SDF atlas");
        let texture = Self::create_texture(device, size, 1);
        let texture_view = atlas_texture_view(&texture);

        Self {
            device: device.clone(),
            texture,
            texture_view,
            packer: PagedShelfPacker::new(size, max_size, Self::DEFAULT_PADDING, max_pages),
        }
    }

    /// Creates a new SDF atlas with default initial size, max size, and max pages.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    /// Creates the GPU `texture_2d_array` for the atlas.
    fn create_texture(device: &wgpu::Device, size: u32, layers: u32) -> wgpu::Texture {
        crate::backend::allocate::atlas_texture(
            device,
            "SDF Glyph Atlas Texture",
            size,
            layers,
            wgpu::TextureFormat::Rgba8Unorm,
        )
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

    /// Returns the number of array layers currently allocated on the GPU texture.
    #[inline]
    pub fn gpu_page_count(&self) -> u32 {
        self.texture.depth_or_array_layers()
    }

    /// Returns the atlas `D2Array` texture view.
    ///
    /// Growth, spilling, and compaction replace the texture, so take the view
    /// when binding it, not before the frame's text is prepared.
    #[inline]
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    /// Returns the current atlas page side length in texels.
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

    /// Ends the frame: glyphs it drew may be evicted from the next one on, and
    /// trailing idle spill pages are released from the packer.
    /// See [`GlyphAtlas::end_frame`](super::GlyphAtlas::end_frame).
    pub fn end_frame(&mut self) {
        self.packer.end_frame();
    }

    /// Compacts the backing GPU `texture_2d_array` when trailing idle spill
    /// pages were released by [`end_frame`](Self::end_frame). Returns `true`
    /// if the GPU texture was replaced.
    pub fn compact(&mut self, queue: &wgpu::Queue) -> bool {
        let target_side = self.packer.side();
        let target_layers = self.packer.page_count();
        if let Some(resized) = resize_atlas_texture(
            &self.device,
            queue,
            &self.texture,
            target_side,
            target_layers,
            Self::create_texture,
        ) {
            tracing::info!(
                side = target_side,
                pages = target_layers,
                cached_glyphs = self.packer.len(),
                "Compacted SDF atlas texture array"
            );
            self.texture_view = atlas_texture_view(&resized);
            self.texture = resized;
            return true;
        }
        false
    }

    /// Generation counter incremented whenever shelf eviction or idle page drop
    /// frees cached glyphs.
    pub fn generation(&self) -> u64 {
        self.packer.generation()
    }

    /// Inserts an MTSDF glyph into the atlas.
    ///
    /// The glyph data should be RGBA8 format (4 bytes per pixel). A glyph
    /// already cached returns its location.
    ///
    /// When nothing fits, page 0 grows up to `max_size`, cold shelves are
    /// reclaimed, spill pages allocate up to `max_pages`, and at the page cap
    /// least-recently-used unpinned shelves are evicted across all pages.
    ///
    /// # Errors
    ///
    /// Returns [`SdfAtlasError::Full`] when the glyphs the current frame uses
    /// fill all pages at `max_size`. The atlas [`refuses`](Self::refuses) the
    /// glyph from then on.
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
        if let Some(resized) = resize_atlas_texture(
            &self.device,
            queue,
            &self.texture,
            self.packer.side(),
            self.packer.page_count(),
            Self::create_texture,
        ) {
            tracing::info!(
                new_size = self.packer.side(),
                pages = self.packer.page_count(),
                cached_glyphs = self.packer.len(),
                "Resized SDF atlas texture array"
            );
            self.texture_view = atlas_texture_view(&resized);
            self.texture = resized;
        }
        for (page, rows) in self.packer.take_freed_rows() {
            clear_rows(queue, &self.texture, page, rows, 4);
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
                        z: location.page,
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
            page: 0,
            metrics: SdfGlyphMetrics {
                width: 256,
                height: 128,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: crate::text::GlyphPlaneBounds::new(0.0, 0.0, 1.0, 1.0),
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

    #[test]
    fn default_max_pages_bounds_sdf_atlas_memory() {
        assert_eq!(SdfAtlas::DEFAULT_MAX_PAGES, 2);
        let max_bytes = u64::from(SdfAtlas::DEFAULT_MAX_SIZE)
            * u64::from(SdfAtlas::DEFAULT_MAX_SIZE)
            * 4
            * u64::from(SdfAtlas::DEFAULT_MAX_PAGES);
        assert_eq!(max_bytes, 128 * 1024 * 1024);
    }
}
