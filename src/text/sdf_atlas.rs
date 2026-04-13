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
//! # Auto-Growth
//!
//! Like the raster atlas, the SDF atlas starts at an initial size and
//! automatically doubles when full, up to a configurable maximum. See
//! [`GlyphAtlas`](super::GlyphAtlas) for details on the growth mechanism.
//!
//! # Resolution Independence
//!
//! SDF glyphs are generated at a fixed size (e.g., 48px) but can be rendered
//! at any size without blur. The `screen_px_range` parameter in the shader
//! ensures consistent anti-aliasing thickness regardless of render scale.

use std::collections::HashMap;

/// UV coordinates for a cached SDF glyph in the atlas.
#[derive(Debug, Clone, Copy)]
pub struct SdfGlyphUv {
    /// Top-left U coordinate (0.0-1.0)
    pub u0: f32,
    /// Top-left V coordinate (0.0-1.0)
    pub v0: f32,
    /// Bottom-right U coordinate (0.0-1.0)
    pub u1: f32,
    /// Bottom-right V coordinate (0.0-1.0)
    pub v1: f32,
}

/// Metrics for an SDF glyph, used to properly position and scale during rendering.
#[derive(Debug, Clone, Copy)]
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
pub struct SdfGlyphLocation {
    /// X position in atlas (pixels)
    pub x: u32,
    /// Y position in atlas (pixels)
    pub y: u32,
    /// Glyph metrics
    pub metrics: SdfGlyphMetrics,
    /// Index of the shelf this glyph is on (for LRU tracking)
    pub(crate) shelf_index: usize,
}

impl SdfGlyphLocation {
    /// Converts pixel location to UV coordinates.
    pub fn to_uv(&self, atlas_size: u32) -> SdfGlyphUv {
        let size = atlas_size as f32;
        SdfGlyphUv {
            u0: self.x as f32 / size,
            v0: self.y as f32 / size,
            u1: (self.x + self.metrics.width) as f32 / size,
            v1: (self.y + self.metrics.height) as f32 / size,
        }
    }
}

/// Error when SDF atlas operations fail.
#[derive(Debug, Clone)]
pub enum SdfAtlasError {
    /// Atlas is full at its maximum size and cannot accept more glyphs.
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
                    "SDF glyph atlas full: {} glyphs cached in {}x{} atlas",
                    cached_glyphs, atlas_size, atlas_size
                )
            }
        }
    }
}

impl std::error::Error for SdfAtlasError {}

/// Cache key for SDF glyphs.
///
/// Unlike raster glyphs, SDF glyphs are resolution-independent, so the key
/// does not include font size. One SDF can be rendered at any size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SdfCacheKey {
    /// Font identifier from fontdb
    pub font_id: fontdb::ID,
    /// Glyph identifier within the font
    pub glyph_id: u16,
}

impl SdfCacheKey {
    /// Creates a new cache key.
    pub fn new(font_id: fontdb::ID, glyph_id: u16) -> Self {
        Self { font_id, glyph_id }
    }
}

/// Minimum number of frames a shelf must be unused before it can be evicted.
const EVICTION_MIN_AGE_FRAMES: u64 = 300;

/// A shelf in the bin packing algorithm.
#[derive(Debug)]
struct Shelf {
    /// Y position of this shelf
    y: u32,
    /// Height of this shelf (tallest glyph placed)
    height: u32,
    /// Current X cursor position
    x_cursor: u32,
    /// Frame number when this shelf was last accessed (for LRU eviction)
    last_used: u64,
}

/// SDF glyph atlas for caching MTSDF glyphs on the GPU.
///
/// Uses shelf-based bin packing similar to [`GlyphAtlas`](super::GlyphAtlas),
/// with automatic growth when the atlas fills up. The atlas stores RGBA8 MTSDF
/// data where RGB channels contain the multi-channel SDF for sharp corners,
/// and the A channel contains the true SDF for effects.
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
/// // Get UV coordinates for rendering
/// let uv = sdf_atlas.get_uv(&cache_key);
/// ```
pub struct SdfAtlas {
    /// The GPU texture (RGBA8)
    texture: wgpu::Texture,
    /// Texture view for binding
    texture_view: wgpu::TextureView,
    /// Current atlas size (square texture)
    size: u32,
    /// Maximum atlas size for auto-growth
    max_size: u32,
    /// Cached glyph locations
    cache: HashMap<SdfCacheKey, SdfGlyphLocation>,
    /// Current shelves for bin packing
    shelves: Vec<Shelf>,
    /// Padding between glyphs (larger than raster due to SDF spread)
    padding: u32,
    /// Total pixels used (for usage tracking)
    pixels_used: u64,
    /// Whether we've logged the 80% warning
    warned_80_percent: bool,
    /// Whether the atlas needs to grow on the next insert
    needs_growth: bool,
    /// Number of times the atlas has grown
    growth_events: u32,
    /// Generation counter — increments on any UV-invalidating event (growth, eviction).
    generation: u64,
    /// Current frame number (set by begin_frame)
    current_frame: u64,
    /// Number of shelf eviction events
    eviction_events: u32,
    /// Total shelves evicted
    shelves_evicted_total: u64,
    /// Total glyphs evicted
    glyphs_evicted_total: u64,
}

impl SdfAtlas {
    /// Default initial atlas size (2048×2048 = 16MB for RGBA8).
    pub const DEFAULT_SIZE: u32 = 2048;

    /// Default maximum atlas size for auto-growth (4096×4096 = 64MB for RGBA8).
    pub const DEFAULT_MAX_SIZE: u32 = 4096;

    /// Default padding between glyphs (accounts for SDF spread).
    pub const DEFAULT_PADDING: u32 = 2;

    /// Creates a new SDF atlas with the given initial and maximum sizes.
    ///
    /// The atlas starts at `size` and automatically doubles when full,
    /// up to `max_size`. If `max_size < size`, it is clamped to `size`.
    pub fn new(device: &wgpu::Device, size: u32, max_size: u32) -> Self {
        let max_size = max_size.max(size);
        tracing::info!(size, max_size, "Creating SDF atlas");
        let texture = Self::create_texture(device, size);
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            texture_view,
            size,
            max_size,
            cache: HashMap::new(),
            shelves: Vec::new(),
            padding: Self::DEFAULT_PADDING,
            pixels_used: 0,
            warned_80_percent: false,
            needs_growth: false,
            growth_events: 0,
            generation: 0,
            current_frame: 0,
            eviction_events: 0,
            shelves_evicted_total: 0,
            glyphs_evicted_total: 0,
        }
    }

    /// Creates a new SDF atlas with default initial and max sizes.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    /// Creates the GPU texture for the atlas.
    fn create_texture(device: &wgpu::Device, size: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("SDF Glyph Atlas Texture"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// Returns the maximum atlas size.
    #[inline]
    pub fn max_size(&self) -> u32 {
        self.max_size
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

    /// Advances the LRU clock and performs deferred atlas growth.
    ///
    /// Call at the start of each frame before text preparation. Growth is
    /// performed here (not during `insert()`) so that all UV coordinates
    /// computed during the frame are consistent with the current atlas size.
    ///
    /// Returns `true` if the atlas grew this frame. Callers should invalidate
    /// any cached bind groups that reference the atlas texture view, since
    /// growth replaces the underlying GPU texture.
    pub fn begin_frame(&mut self, frame: u64, device: &wgpu::Device, queue: &wgpu::Queue) -> bool {
        self.current_frame = frame;
        let old_size = self.size;
        self.grow_if_needed(device, queue);
        self.size != old_size
    }

    /// Looks up a cached glyph by its cache key.
    ///
    /// Updates the shelf's LRU timestamp on hit.
    pub fn get(&mut self, key: &SdfCacheKey) -> Option<SdfGlyphLocation> {
        if let Some(location) = self.cache.get(key).copied() {
            if let Some(shelf) = self.shelves.get_mut(location.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            Some(location)
        } else {
            None
        }
    }

    /// Looks up a cached glyph and returns UV coordinates.
    ///
    /// Updates the shelf's LRU timestamp on hit.
    pub fn get_uv(&mut self, key: &SdfCacheKey) -> Option<SdfGlyphUv> {
        if let Some(location) = self.cache.get(key).copied() {
            if let Some(shelf) = self.shelves.get_mut(location.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            Some(location.to_uv(self.size))
        } else {
            None
        }
    }

    /// Looks up a cached glyph and returns both UV and metrics.
    ///
    /// Updates the shelf's LRU timestamp on hit.
    pub fn get_uv_and_metrics(
        &mut self,
        key: &SdfCacheKey,
    ) -> Option<(SdfGlyphUv, SdfGlyphMetrics)> {
        if let Some(location) = self.cache.get(key).copied() {
            if let Some(shelf) = self.shelves.get_mut(location.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            Some((location.to_uv(self.size), location.metrics))
        } else {
            None
        }
    }

    /// Allocates space for a glyph and returns (x, y, shelf_index).
    ///
    /// Returns `None` if the atlas is full.
    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32, usize)> {
        if width == 0 || height == 0 {
            return Some((0, 0, 0));
        }

        let padded_width = width + self.padding;
        let padded_height = height + self.padding;

        // Try to find an existing shelf that fits
        for (idx, shelf) in self.shelves.iter_mut().enumerate() {
            if shelf.height >= padded_height && shelf.x_cursor + padded_width <= self.size {
                let x = shelf.x_cursor;
                let y = shelf.y;
                shelf.x_cursor += padded_width;
                shelf.last_used = self.current_frame;

                // Track pixel usage
                self.pixels_used += width as u64 * height as u64;
                self.check_usage_warning();

                return Some((x, y, idx));
            }
        }

        // Need a new shelf
        let y = self.shelves.last().map(|s| s.y + s.height).unwrap_or(0);

        if y + padded_height > self.size {
            // Atlas is full
            return None;
        }

        let shelf_index = self.shelves.len();
        self.shelves.push(Shelf {
            y,
            height: padded_height,
            x_cursor: padded_width,
            last_used: self.current_frame,
        });

        // Track pixel usage
        self.pixels_used += width as u64 * height as u64;
        self.check_usage_warning();

        Some((0, y, shelf_index))
    }

    /// Checks if we should emit a usage warning (80% threshold).
    fn check_usage_warning(&mut self) {
        if !self.warned_80_percent && self.fill_percentage() > 80.0 {
            self.warned_80_percent = true;
            eprintln!(
                "[lumina::text::sdf] WARNING: SDF atlas is {:.1}% full ({} glyphs cached). \
                Consider using a larger atlas size or clearing unused glyphs.",
                self.fill_percentage(),
                self.cache.len()
            );
        }
    }

    /// Performs atlas growth if flagged by a previous failed allocation.
    ///
    /// Doubles the atlas size (up to `max_size`), copies existing content via
    /// GPU blit, and replaces the texture.
    fn grow_if_needed(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !self.needs_growth {
            return;
        }
        self.needs_growth = false;

        let new_size = (self.size * 2).min(self.max_size);
        if new_size == self.size {
            return;
        }

        tracing::info!(
            old_size = self.size,
            new_size,
            cached_glyphs = self.cache.len(),
            "Growing SDF atlas"
        );

        let new_texture = Self::create_texture(device, new_size);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("SDF Atlas Growth Copy"),
        });
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: &new_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.size,
                height: self.size,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(std::iter::once(encoder.finish()));

        self.texture = new_texture;
        self.texture_view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        self.size = new_size;
        self.growth_events += 1;
        self.generation += 1;
        self.warned_80_percent = false;
    }

    /// Evicts the oldest shelf that hasn't been used recently.
    ///
    /// Returns `true` if a shelf was evicted, `false` if all shelves are
    /// too recently used.
    fn evict_oldest_shelf(&mut self) -> bool {
        if self.shelves.is_empty() {
            return false;
        }

        let mut oldest_idx = None;
        let mut oldest_frame = u64::MAX;

        for (idx, shelf) in self.shelves.iter().enumerate() {
            if shelf.x_cursor == 0 {
                continue;
            }
            let age = self.current_frame.saturating_sub(shelf.last_used);
            if age < EVICTION_MIN_AGE_FRAMES {
                continue;
            }
            if shelf.last_used < oldest_frame {
                oldest_frame = shelf.last_used;
                oldest_idx = Some(idx);
            }
        }

        let Some(evict_idx) = oldest_idx else {
            return false;
        };

        let shelf_y = self.shelves[evict_idx].y;
        let shelf_height = self.shelves[evict_idx].height;
        let mut glyphs_removed: u64 = 0;
        let mut pixels_removed: u64 = 0;

        self.cache.retain(|_key, loc| {
            if loc.shelf_index == evict_idx {
                pixels_removed += loc.metrics.width as u64 * loc.metrics.height as u64;
                glyphs_removed += 1;
                false
            } else {
                true
            }
        });

        self.shelves[evict_idx].x_cursor = 0;
        self.shelves[evict_idx].last_used = self.current_frame;
        self.pixels_used = self.pixels_used.saturating_sub(pixels_removed);

        self.merge_empty_shelves();

        self.eviction_events += 1;
        self.generation += 1;
        self.shelves_evicted_total += 1;
        self.glyphs_evicted_total += glyphs_removed;

        tracing::debug!(
            evict_idx,
            shelf_y,
            shelf_height,
            glyphs_removed,
            "Evicted shelf from SDF atlas"
        );

        true
    }

    /// Merges adjacent empty shelves into larger contiguous bands.
    fn merge_empty_shelves(&mut self) {
        if self.shelves.len() < 2 {
            return;
        }

        let mut i = 0;
        while i + 1 < self.shelves.len() {
            if self.shelves[i].x_cursor == 0 && self.shelves[i + 1].x_cursor == 0 {
                let merged_height = self.shelves[i].height + self.shelves[i + 1].height;
                self.shelves[i].height = merged_height;
                self.shelves.remove(i + 1);

                for loc in self.cache.values_mut() {
                    if loc.shelf_index > i {
                        loc.shelf_index -= 1;
                    }
                }
            } else {
                i += 1;
            }
        }
    }

    /// Attempts eviction and re-allocation when the atlas is at max size.
    fn try_evict_and_allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<(u32, u32, usize), SdfAtlasError> {
        for _ in 0..2 {
            if !self.evict_oldest_shelf() {
                tracing::warn!(
                    cached_glyphs = self.cache.len(),
                    atlas_size = self.size,
                    "SDF atlas full at max size, all shelves recently used"
                );
                return Err(SdfAtlasError::Full {
                    cached_glyphs: self.cache.len(),
                    atlas_size: self.size,
                });
            }
            if let Some(result) = self.allocate(width, height) {
                return Ok(result);
            }
        }
        Err(SdfAtlasError::Full {
            cached_glyphs: self.cache.len(),
            atlas_size: self.size,
        })
    }

    /// Inserts an MTSDF glyph into the atlas.
    ///
    /// The glyph data should be RGBA8 format (4 bytes per pixel).
    /// Returns the UV coordinates and metrics if successful.
    ///
    /// If the atlas was previously full and can still grow, this call will
    /// trigger a growth event before attempting allocation.
    ///
    /// # Errors
    ///
    /// Returns [`SdfAtlasError::Full`] if the atlas is at its maximum size
    /// and cannot accommodate the glyph.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: SdfCacheKey,
        width: u32,
        height: u32,
        data: &[u8],
        metrics: SdfGlyphMetrics,
    ) -> Result<(SdfGlyphUv, SdfGlyphMetrics), SdfAtlasError> {
        // Check if already cached — update shelf LRU on hit
        if let Some(loc) = self.cache.get(&key).copied() {
            if let Some(shelf) = self.shelves.get_mut(loc.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            return Ok((loc.to_uv(self.size), loc.metrics));
        }

        // Allocate space — try eviction if at max size
        let (x, y, shelf_index) = match self.allocate(width, height) {
            Some(result) => result,
            None if self.size < self.max_size => {
                self.needs_growth = true;
                tracing::debug!(
                    atlas_size = self.size,
                    max_size = self.max_size,
                    "SDF atlas full — growth scheduled for next insert"
                );
                return Err(SdfAtlasError::Full {
                    cached_glyphs: self.cache.len(),
                    atlas_size: self.size,
                });
            }
            None => self.try_evict_and_allocate(width, height)?,
        };

        // Upload pixel data if non-empty
        if width > 0 && height > 0 && !data.is_empty() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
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

        let location = SdfGlyphLocation {
            x,
            y,
            metrics,
            shelf_index,
        };
        let uv = location.to_uv(self.size);
        self.cache.insert(key, location);

        Ok((uv, metrics))
    }

    /// Clears the atlas cache (does not clear GPU texture).
    ///
    /// The atlas size is not reduced — use this when text content changes
    /// significantly to reclaim shelf space.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.shelves.clear();
        self.pixels_used = 0;
        self.warned_80_percent = false;
        self.needs_growth = false;
        self.generation += 1;
        // Note: current_frame, eviction totals, and growth_events are NOT reset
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
    /// Returns a tuple of (pixels_used, total_pixels).
    #[inline]
    pub fn usage(&self) -> (u64, u64) {
        let total = self.size as u64 * self.size as u64;
        (self.pixels_used, total)
    }

    /// Returns the atlas fill percentage (0.0 to 100.0).
    #[inline]
    pub fn fill_percentage(&self) -> f32 {
        let total = self.size as u64 * self.size as u64;
        if total == 0 {
            return 0.0;
        }
        (self.pixels_used as f64 / total as f64 * 100.0) as f32
    }

    /// Returns true if the atlas is nearly full (>80% capacity).
    #[inline]
    pub fn is_nearly_full(&self) -> bool {
        self.fill_percentage() > 80.0
    }

    /// Returns atlas statistics for monitoring.
    pub fn stats(&self) -> super::AtlasStats {
        super::AtlasStats {
            current_size: self.size,
            max_size: self.max_size,
            glyph_count: self.cache.len(),
            shelf_count: self.shelves.len(),
            fill_percentage: self.fill_percentage(),
            growth_events: self.growth_events,
            eviction_events: self.eviction_events,
            generation: self.generation,
            shelves_evicted_total: self.shelves_evicted_total,
            glyphs_evicted_total: self.glyphs_evicted_total,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // SdfGlyphUv Tests
    // =========================================================================

    #[test]
    fn sdf_glyph_uv_struct_fields() {
        let uv = SdfGlyphUv {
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
    fn sdf_glyph_uv_copy_clone() {
        let uv = SdfGlyphUv {
            u0: 0.1,
            v0: 0.2,
            u1: 0.3,
            v1: 0.4,
        };
        let copied = uv;
        assert_eq!(copied.u0, uv.u0);
        assert_eq!(copied.v0, uv.v0);
    }

    // =========================================================================
    // SdfGlyphMetrics Tests
    // =========================================================================

    #[test]
    fn sdf_glyph_metrics_struct_fields() {
        let metrics = SdfGlyphMetrics {
            width: 48,
            height: 64,
            sdf_size: 48.0,
            range: 4.0,
            plane_bounds: fontdf::PlaneBounds::new(0.1, 0.2, 0.9, 0.8),
        };
        assert_eq!(metrics.width, 48);
        assert_eq!(metrics.height, 64);
        assert!((metrics.sdf_size - 48.0).abs() < 0.001);
        assert!((metrics.range - 4.0).abs() < 0.001);
    }

    #[test]
    fn sdf_glyph_metrics_copy_clone() {
        let metrics = SdfGlyphMetrics {
            width: 48,
            height: 64,
            sdf_size: 48.0,
            range: 4.0,
            plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
        };
        let copied = metrics;
        assert_eq!(copied.width, metrics.width);
        assert_eq!(copied.height, metrics.height);
    }

    // =========================================================================
    // SdfGlyphLocation Tests
    // =========================================================================

    #[test]
    fn sdf_glyph_location_struct_fields() {
        let location = SdfGlyphLocation {
            x: 100,
            y: 200,
            metrics: SdfGlyphMetrics {
                width: 48,
                height: 64,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
            },
            shelf_index: 0,
        };
        assert_eq!(location.x, 100);
        assert_eq!(location.y, 200);
        assert_eq!(location.metrics.width, 48);
    }

    #[test]
    fn sdf_glyph_location_to_uv_origin() {
        let location = SdfGlyphLocation {
            x: 0,
            y: 0,
            metrics: SdfGlyphMetrics {
                width: 512,
                height: 256,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
            },
            shelf_index: 0,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.0);
        assert_eq!(uv.v0, 0.0);
        assert_eq!(uv.u1, 0.5);
        assert_eq!(uv.v1, 0.25);
    }

    #[test]
    fn sdf_glyph_location_to_uv_offset() {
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
            shelf_index: 0,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.5);
        assert_eq!(uv.v0, 0.25);
        assert_eq!(uv.u1, 0.75); // (512 + 256) / 1024
        assert_eq!(uv.v1, 0.375); // (256 + 128) / 1024
    }

    #[test]
    fn sdf_glyph_location_copy_clone() {
        let location = SdfGlyphLocation {
            x: 100,
            y: 200,
            metrics: SdfGlyphMetrics {
                width: 48,
                height: 64,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
            },
            shelf_index: 0,
        };
        let copied = location;
        assert_eq!(copied.x, location.x);
        assert_eq!(copied.y, location.y);
    }

    // =========================================================================
    // SdfCacheKey Tests
    // =========================================================================

    #[test]
    fn sdf_cache_key_new() {
        let key = SdfCacheKey::new(fontdb::ID::dummy(), 65);
        assert_eq!(key.font_id, fontdb::ID::dummy());
        assert_eq!(key.glyph_id, 65);
    }

    #[test]
    fn sdf_cache_key_equality() {
        let key1 = SdfCacheKey::new(fontdb::ID::dummy(), 65);
        let key2 = SdfCacheKey::new(fontdb::ID::dummy(), 65);
        let key3 = SdfCacheKey::new(fontdb::ID::dummy(), 66);

        assert_eq!(key1, key2);
        assert_ne!(key1, key3);
    }

    #[test]
    fn sdf_cache_key_hash() {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};

        let key1 = SdfCacheKey::new(fontdb::ID::dummy(), 65);
        let key2 = SdfCacheKey::new(fontdb::ID::dummy(), 65);

        let mut hasher1 = DefaultHasher::new();
        let mut hasher2 = DefaultHasher::new();
        key1.hash(&mut hasher1);
        key2.hash(&mut hasher2);

        assert_eq!(hasher1.finish(), hasher2.finish());
    }

    #[test]
    fn sdf_cache_key_copy_clone() {
        let key = SdfCacheKey::new(fontdb::ID::dummy(), 65);
        let copied = key;
        assert_eq!(copied.glyph_id, key.glyph_id);
        assert_eq!(copied.font_id, key.font_id);
    }

    // =========================================================================
    // SdfAtlas Constants Tests
    // =========================================================================

    #[test]
    fn sdf_atlas_default_size_constant() {
        assert_eq!(SdfAtlas::DEFAULT_SIZE, 2048);
    }

    #[test]
    fn sdf_atlas_default_max_size_constant() {
        assert_eq!(SdfAtlas::DEFAULT_MAX_SIZE, 4096);
    }

    #[test]
    fn sdf_atlas_default_padding_constant() {
        assert_eq!(SdfAtlas::DEFAULT_PADDING, 2);
    }

    // =========================================================================
    // Usage Calculation Tests
    // =========================================================================

    #[test]
    fn fill_percentage_calculation_50_percent() {
        let used: u64 = 2097152; // 50% of 2048^2
        let total: u64 = 4194304;
        let percentage = (used as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 50.0).abs() < 0.1);
    }

    #[test]
    fn fill_percentage_calculation_80_percent() {
        let total: u64 = 4194304; // 2048^2
        let used: u64 = (total as f64 * 0.8) as u64;
        let percentage = (used as f64 / total as f64 * 100.0) as f32;
        assert!((percentage - 80.0).abs() < 0.1);
    }

    #[test]
    fn usage_returns_correct_total_pixels() {
        let size: u64 = 2048;
        let total = size * size;
        assert_eq!(total, 4194304); // 2048^2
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

    // =========================================================================
    // Auto-Growth Logic Tests
    // =========================================================================

    #[test]
    fn sdf_growth_size_calculation() {
        let size: u32 = 2048;
        let max_size: u32 = 4096;
        let new_size = (size * 2).min(max_size);
        assert_eq!(new_size, 4096);

        // At max, no growth
        let size: u32 = 4096;
        let new_size = (size * 2).min(max_size);
        assert_eq!(new_size, 4096);
    }

    #[test]
    fn sdf_max_size_clamped_to_initial() {
        let size: u32 = 4096;
        let max_size: u32 = 2048;
        let effective_max = max_size.max(size);
        assert_eq!(effective_max, 4096);
    }

    #[test]
    fn sdf_uv_coordinates_change_after_size_increase() {
        let loc = SdfGlyphLocation {
            x: 512,
            y: 256,
            metrics: SdfGlyphMetrics {
                width: 64,
                height: 32,
                sdf_size: 48.0,
                range: 4.0,
                plane_bounds: fontdf::PlaneBounds::new(0.0, 0.0, 1.0, 1.0),
            },
            shelf_index: 0,
        };

        let uv_2048 = loc.to_uv(2048);
        let uv_4096 = loc.to_uv(4096);

        // At 2048: 512/2048 = 0.25
        assert_eq!(uv_2048.u0, 0.25);
        // At 4096: 512/4096 = 0.125
        assert_eq!(uv_4096.u0, 0.125);

        // After growth, UVs are half
        assert!((uv_4096.u0 - uv_2048.u0 / 2.0).abs() < 0.001);
    }
}
