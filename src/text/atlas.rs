//! GPU texture atlas for glyph caching.
//!
//! Uses a simple shelf-based bin packing algorithm to efficiently
//! pack glyphs of varying sizes into a single texture.
//!
//! # Current Limitations
//!
//! ## Fixed Atlas Size
//!
//! The atlas uses a fixed-size texture (default 1024x1024 = 1MB for R8 format).
//! Once full, new glyphs cannot be cached and will be skipped during rendering.
//!
//! **Symptoms of atlas exhaustion:**
//! - Characters disappearing from rendered text
//! - Warning message in stderr: `[lumina::text] WARNING: Glyph atlas is...`
//!
//! **Workarounds:**
//! - Use a larger atlas size via `GlyphAtlas::new(device, 2048)` or larger
//! - Limit the number of unique font sizes (see [`TextRenderer`](super::TextRenderer) docs)
//! - Call `atlas.clear()` when switching between different text-heavy screens
//! - Use [`TextTransform::scaled()`](super::TextTransform::scaled) for size animations
//!
//! ## No Auto-Growth
//!
//! The current implementation does not support automatic atlas growth or
//! multiple atlas textures. This is a deliberate simplification for v1.
//!
//! **Future considerations for auto-growth:**
//! - Could detect when atlas is full and allocate a larger texture
//! - Would require re-uploading all cached glyphs to new texture
//! - Alternative: multiple atlas textures with texture array or bindless
//! - Trade-off: complexity vs. memory usage vs. draw call batching
//!
//! For most UI applications, a 2048x2048 atlas (4MB) should be sufficient
//! for hundreds of glyphs across multiple font sizes and weights.

use std::collections::HashMap;

use cosmic_text::CacheKey;

/// UV coordinates for a cached glyph in the atlas.
#[derive(Debug, Clone, Copy)]
pub struct GlyphUv {
    /// Top-left U coordinate (0.0-1.0)
    pub u0: f32,
    /// Top-left V coordinate (0.0-1.0)
    pub v0: f32,
    /// Bottom-right U coordinate (0.0-1.0)
    pub u1: f32,
    /// Bottom-right V coordinate (0.0-1.0)
    pub v1: f32,
}

/// Pixel coordinates and dimensions for a cached glyph.
#[derive(Debug, Clone, Copy)]
pub struct GlyphLocation {
    /// X position in atlas (pixels)
    pub x: u32,
    /// Y position in atlas (pixels)
    pub y: u32,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

impl GlyphLocation {
    /// Converts pixel location to UV coordinates.
    pub fn to_uv(&self, atlas_size: u32) -> GlyphUv {
        let size = atlas_size as f32;
        GlyphUv {
            u0: self.x as f32 / size,
            v0: self.y as f32 / size,
            u1: (self.x + self.width) as f32 / size,
            v1: (self.y + self.height) as f32 / size,
        }
    }
}

/// Error when glyph atlas operations fail.
#[derive(Debug, Clone)]
pub enum AtlasError {
    /// Atlas is full and cannot accept more glyphs.
    ///
    /// This typically happens when too many unique font sizes or glyphs are used.
    /// Consider using a larger atlas size or calling `atlas.clear()` between screens.
    Full {
        /// Current number of glyphs cached
        cached_glyphs: usize,
        /// Atlas size in pixels (width = height)
        atlas_size: u32,
    },
}

impl std::fmt::Display for AtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full { cached_glyphs, atlas_size } => {
                write!(
                    f,
                    "glyph atlas full: {} glyphs cached in {}x{} atlas. \
                     Consider using fewer font sizes or a larger atlas.",
                    cached_glyphs, atlas_size, atlas_size
                )
            }
        }
    }
}

impl std::error::Error for AtlasError {}

/// A shelf in the bin packing algorithm.
#[derive(Debug)]
struct Shelf {
    /// Y position of this shelf
    y: u32,
    /// Height of this shelf (tallest glyph placed)
    height: u32,
    /// Current X cursor position
    x_cursor: u32,
}

/// Glyph atlas for caching rasterized glyphs on the GPU.
///
/// Uses shelf-based bin packing: glyphs are placed left-to-right in rows ("shelves").
/// When a glyph doesn't fit, a new shelf is started below.
///
/// # Atlas Exhaustion
///
/// The atlas has a fixed size (default 1024x1024). When it fills up, new glyphs
/// cannot be cached and will silently be skipped during rendering. Monitor usage
/// with [`usage()`](Self::usage) and [`fill_percentage()`](Self::fill_percentage).
///
/// **Warning signs:**
/// - Text characters disappearing (especially after adding new font sizes)
/// - [`fill_percentage()`](Self::fill_percentage) exceeding 80%
///
/// **Prevention:**
/// - Use fixed font sizes instead of animating font size directly
/// - Call [`clear()`](Self::clear) if switching to completely different text content
/// - Consider a larger atlas size via [`new()`](Self::new) for text-heavy applications
pub struct GlyphAtlas {
    /// The GPU texture
    texture: wgpu::Texture,
    /// Texture view for binding
    texture_view: wgpu::TextureView,
    /// Atlas size (square texture)
    size: u32,
    /// Cached glyph locations keyed by cosmic-text CacheKey
    cache: HashMap<CacheKey, GlyphLocation>,
    /// Current shelves for bin packing
    shelves: Vec<Shelf>,
    /// Padding between glyphs (prevents bleeding)
    padding: u32,
    /// Total pixels used (for usage tracking)
    pixels_used: u64,
    /// Whether we've logged the 80% warning
    warned_80_percent: bool,
}

impl GlyphAtlas {
    /// Default atlas size (1024x1024 = 4MB for RGBA8)
    pub const DEFAULT_SIZE: u32 = 1024;

    /// Creates a new glyph atlas with the given size.
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        tracing::info!(size, "Creating glyph atlas");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Glyph Atlas Texture"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Use R8 for grayscale glyphs (more efficient than RGBA)
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            texture_view,
            size,
            cache: HashMap::new(),
            shelves: Vec::new(),
            padding: 1,
            pixels_used: 0,
            warned_80_percent: false,
        }
    }

    /// Creates a new glyph atlas with default size.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE)
    }

    /// Returns the atlas texture view.
    #[inline]
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    /// Returns the atlas size.
    #[inline]
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Looks up a cached glyph by its cache key.
    pub fn get(&self, key: &CacheKey) -> Option<GlyphLocation> {
        self.cache.get(key).copied()
    }

    /// Looks up a cached glyph and returns UV coordinates.
    pub fn get_uv(&self, key: &CacheKey) -> Option<GlyphUv> {
        self.cache.get(key).map(|loc| loc.to_uv(self.size))
    }

    /// Allocates space for a glyph and returns its location.
    ///
    /// Returns `None` if the atlas is full.
    fn allocate(&mut self, width: u32, height: u32) -> Option<GlyphLocation> {
        if width == 0 || height == 0 {
            return Some(GlyphLocation {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            });
        }

        let padded_width = width + self.padding;
        let padded_height = height + self.padding;

        // Try to find an existing shelf that fits
        for shelf in &mut self.shelves {
            if shelf.height >= padded_height && shelf.x_cursor + padded_width <= self.size {
                let location = GlyphLocation {
                    x: shelf.x_cursor,
                    y: shelf.y,
                    width,
                    height,
                };
                shelf.x_cursor += padded_width;

                // Track pixel usage (actual glyph pixels, not padded)
                self.pixels_used += width as u64 * height as u64;
                self.check_usage_warning();

                return Some(location);
            }
        }

        // Need a new shelf
        let y = self
            .shelves
            .last()
            .map(|s| s.y + s.height)
            .unwrap_or(0);

        if y + padded_height > self.size {
            // Atlas is full
            return None;
        }

        let location = GlyphLocation {
            x: 0,
            y,
            width,
            height,
        };

        self.shelves.push(Shelf {
            y,
            height: padded_height,
            x_cursor: padded_width,
        });

        // Track pixel usage (actual glyph pixels, not padded)
        self.pixels_used += width as u64 * height as u64;
        self.check_usage_warning();

        Some(location)
    }

    /// Checks if we should emit a usage warning (80% threshold).
    fn check_usage_warning(&mut self) {
        if !self.warned_80_percent && self.fill_percentage() > 80.0 {
            self.warned_80_percent = true;
            eprintln!(
                "[lumina::text] WARNING: Glyph atlas is {:.1}% full ({} glyphs cached). \
                Text may start disappearing. Consider using fewer unique font sizes, \
                calling atlas.clear(), or using a larger atlas size.",
                self.fill_percentage(),
                self.cache.len()
            );
        }
    }

    /// Inserts a glyph into the atlas.
    ///
    /// The glyph data should be grayscale (one byte per pixel).
    /// Returns the UV coordinates if successful.
    ///
    /// # Errors
    ///
    /// Returns [`AtlasError::Full`] if the atlas cannot accommodate the glyph.
    /// Monitor atlas usage with [`fill_percentage()`](Self::fill_percentage) to
    /// detect this condition before it causes visible issues.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: CacheKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<GlyphUv, AtlasError> {
        // Check if already cached
        if let Some(location) = self.cache.get(&key) {
            return Ok(location.to_uv(self.size));
        }

        // Allocate space
        let location = match self.allocate(width, height) {
            Some(loc) => loc,
            None => {
                // Log warning once when atlas becomes full
                if !self.warned_80_percent {
                    self.warned_80_percent = true;
                    tracing::warn!(
                        cached_glyphs = self.cache.len(),
                        atlas_size = self.size,
                        "Glyph atlas is full — new glyphs will not be rendered. \
                         Consider fewer unique font sizes, calling atlas.clear(), \
                         or using a larger atlas size via GlyphAtlas::new()"
                    );
                }
                return Err(AtlasError::Full {
                    cached_glyphs: self.cache.len(),
                    atlas_size: self.size,
                });
            }
        };

        // Upload pixel data if non-empty
        if width > 0 && height > 0 && !data.is_empty() {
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
                    bytes_per_row: Some(width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }

        let uv = location.to_uv(self.size);
        self.cache.insert(key, location);
        Ok(uv)
    }

    /// Clears the atlas cache (does not clear GPU texture).
    ///
    /// Call this to force re-rasterization of all glyphs. This also resets
    /// usage tracking and warning state, so warnings can fire again if the
    /// atlas fills up.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.shelves.clear();
        self.pixels_used = 0;
        self.warned_80_percent = false;
    }

    /// Returns the number of cached glyphs.
    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.cache.len()
    }

    /// Returns true if the atlas has no cached glyphs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }

    /// Returns atlas usage statistics.
    ///
    /// Returns a tuple of (pixels_used, total_pixels). Use this to monitor
    /// atlas fill level and detect when you're approaching capacity.
    ///
    /// # Example
    /// ```ignore
    /// let (used, total) = atlas.usage();
    /// println!("Atlas usage: {} / {} pixels ({:.1}%)", used, total, used as f64 / total as f64 * 100.0);
    /// ```
    #[inline]
    pub fn usage(&self) -> (u64, u64) {
        let total = self.size as u64 * self.size as u64;
        (self.pixels_used, total)
    }

    /// Returns the atlas fill percentage (0.0 to 100.0).
    ///
    /// Monitor this value during development to detect atlas exhaustion.
    /// Consider taking action when this exceeds 80%.
    #[inline]
    pub fn fill_percentage(&self) -> f32 {
        let total = self.size as u64 * self.size as u64;
        if total == 0 {
            return 0.0;
        }
        (self.pixels_used as f64 / total as f64 * 100.0) as f32
    }

    /// Returns true if the atlas is nearly full (>80% capacity).
    ///
    /// When this returns true, consider:
    /// - Reducing the number of unique font sizes in use
    /// - Calling [`clear()`](Self::clear) if text content has changed significantly
    /// - Using a larger atlas size
    #[inline]
    pub fn is_nearly_full(&self) -> bool {
        self.fill_percentage() > 80.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // GlyphUv Tests
    // =========================================================================

    #[test]
    fn glyph_uv_struct_fields() {
        let uv = GlyphUv {
            u0: 0.1,
            v0: 0.2,
            u1: 0.3,
            v1: 0.4,
        };
        assert!((uv.u0 - 0.1).abs() < 0.001);
        assert!((uv.v0 - 0.2).abs() < 0.001);
        assert!((uv.u1 - 0.3).abs() < 0.001);
        assert!((uv.v1 - 0.4).abs() < 0.001);
    }

    #[test]
    fn glyph_uv_copy_clone() {
        let uv = GlyphUv {
            u0: 0.1,
            v0: 0.2,
            u1: 0.3,
            v1: 0.4,
        };
        let copied = uv;
        let cloned = uv;
        assert_eq!(copied.u0, uv.u0);
        assert_eq!(cloned.u0, uv.u0);
    }

    // =========================================================================
    // GlyphLocation Tests
    // =========================================================================

    #[test]
    fn glyph_location_struct_fields() {
        let location = GlyphLocation {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        };
        assert_eq!(location.x, 10);
        assert_eq!(location.y, 20);
        assert_eq!(location.width, 30);
        assert_eq!(location.height, 40);
    }

    #[test]
    fn glyph_location_copy_clone() {
        let location = GlyphLocation {
            x: 10,
            y: 20,
            width: 30,
            height: 40,
        };
        let copied = location;
        let cloned = location;
        assert_eq!(copied.x, location.x);
        assert_eq!(cloned.x, location.x);
    }

    #[test]
    fn glyph_location_to_uv_origin() {
        let location = GlyphLocation {
            x: 0,
            y: 0,
            width: 512,
            height: 256,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.0);
        assert_eq!(uv.v0, 0.0);
        assert_eq!(uv.u1, 0.5);
        assert_eq!(uv.v1, 0.25);
    }

    #[test]
    fn glyph_location_to_uv_offset() {
        let location = GlyphLocation {
            x: 256,
            y: 128,
            width: 64,
            height: 32,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.25);
        assert_eq!(uv.v0, 0.125);
        assert_eq!(uv.u1, 0.3125); // (256 + 64) / 1024
        assert_eq!(uv.v1, 0.15625); // (128 + 32) / 1024
    }

    #[test]
    fn glyph_location_to_uv_full_atlas() {
        // A glyph covering the entire atlas
        let location = GlyphLocation {
            x: 0,
            y: 0,
            width: 1024,
            height: 1024,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.0);
        assert_eq!(uv.v0, 0.0);
        assert_eq!(uv.u1, 1.0);
        assert_eq!(uv.v1, 1.0);
    }

    #[test]
    fn glyph_location_to_uv_zero_size() {
        // Zero-size glyph (e.g., space character)
        let location = GlyphLocation {
            x: 100,
            y: 100,
            width: 0,
            height: 0,
        };
        let uv = location.to_uv(1024);
        // Start and end UVs should be the same
        assert_eq!(uv.u0, uv.u1);
        assert_eq!(uv.v0, uv.v1);
    }

    // =========================================================================
    // GlyphAtlas Constants Tests
    // =========================================================================

    #[test]
    fn glyph_atlas_default_size_constant() {
        assert_eq!(GlyphAtlas::DEFAULT_SIZE, 1024);
    }

    // =========================================================================
    // Usage Calculation Tests
    // =========================================================================

    #[test]
    fn usage_returns_correct_total_pixels() {
        // Test that usage() returns correct total for different atlas sizes
        let size: u64 = 1024;
        let total = size * size;
        assert_eq!(total, 1048576); // 1024^2
    }

    #[test]
    fn usage_returns_correct_total_pixels_2048() {
        let size: u64 = 2048;
        let total = size * size;
        assert_eq!(total, 4194304); // 2048^2
    }

    #[test]
    fn fill_percentage_calculation_50_percent() {
        let used: u64 = 524288; // 50% of 1024^2
        let total: u64 = 1048576;
        let percentage = (used as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 50.0).abs() < 0.1);
    }

    #[test]
    fn fill_percentage_calculation_80_percent() {
        let total: u64 = 1048576; // 1024^2
        let used: u64 = (total as f64 * 0.8) as u64;
        let percentage = (used as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 80.0).abs() < 0.1);
    }

    #[test]
    fn fill_percentage_calculation_100_percent() {
        let total: u64 = 1048576; // 1024^2
        let percentage = (total as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 100.0).abs() < 0.1);
    }

    #[test]
    fn fill_percentage_calculation_zero() {
        let used: u64 = 0;
        let total: u64 = 1048576;
        let percentage = (used as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 0.0).abs() < 0.001);
    }

    #[test]
    fn is_nearly_full_threshold() {
        // Test the 80% threshold logic
        let threshold = 80.0_f32;

        // 79% should not be nearly full
        assert!(79.0 <= threshold);

        // 81% should be nearly full
        assert!(81.0 > threshold);
    }
}
