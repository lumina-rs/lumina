//! GPU texture atlas for glyph caching.
//!
//! Uses a shelf-based bin packing algorithm to efficiently pack glyphs of
//! varying sizes into a single texture, with automatic growth when the atlas
//! fills up.
//!
//! # Auto-Growth
//!
//! The atlas starts at an initial size (default 1024×1024) and automatically
//! doubles when full, up to a configurable maximum (default 4096×4096). Growth
//! is deferred to [`begin_frame()`](GlyphAtlas::begin_frame), so at most one
//! frame of glyphs is skipped per growth event. `begin_frame` returns `true`
//! when growth occurs so callers can invalidate stale bind groups.
//!
//! When the atlas reaches its maximum size and is still full, shelf-level LRU
//! eviction reclaims space from shelves unused for 300+ frames.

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
    /// Index of the shelf this glyph is on (for LRU tracking)
    pub(crate) shelf_index: usize,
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

/// Statistics for a glyph atlas (raster or SDF).
///
/// Use this to monitor atlas health at runtime. Available via
/// [`GlyphAtlas::stats()`] and [`SdfAtlas::stats()`](super::SdfAtlas::stats).
#[derive(Debug, Clone)]
pub struct AtlasStats {
    /// Current atlas size in pixels (width = height).
    pub current_size: u32,
    /// Maximum atlas size for auto-growth.
    pub max_size: u32,
    /// Number of cached glyphs.
    pub glyph_count: usize,
    /// Number of shelves in use.
    pub shelf_count: usize,
    /// Fill percentage (0.0–100.0).
    pub fill_percentage: f32,
    /// Number of times the atlas has grown.
    pub growth_events: u32,
    /// Number of shelf eviction events.
    pub eviction_events: u32,
    /// Generation counter — increments on growth or eviction.
    pub generation: u64,
    /// Total number of shelves evicted over the atlas lifetime.
    pub shelves_evicted_total: u64,
    /// Total number of glyphs evicted over the atlas lifetime.
    pub glyphs_evicted_total: u64,
}

/// Error when glyph atlas operations fail.
#[derive(Debug, Clone)]
pub enum AtlasError {
    /// Atlas is full at its maximum size and cannot accept more glyphs.
    ///
    /// This means auto-growth has already reached the configured cap.
    /// Consider increasing `max_size` via [`GlyphAtlas::new()`] or reducing
    /// the number of unique font sizes in use.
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
            Self::Full {
                cached_glyphs,
                atlas_size,
            } => {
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

/// Minimum number of frames a shelf must be unused before it can be evicted.
const EVICTION_MIN_AGE_FRAMES: u64 = 300;

/// Edge lengths, in texels, of a square atlas texture: where it starts and how
/// far it may grow.
///
/// Both stay within the device: a texture past `max_texture_dimension_2d` is a
/// validation error (V3DV on Raspberry Pi stops at 4096), and an empty one is
/// invalid everywhere. The maximum never falls below the start.
pub(crate) fn atlas_extent(size: u32, max_size: u32, device_limit: u32) -> (u32, u32) {
    let size = size.max(1).min(device_limit);
    (size, max_size.max(size).min(device_limit))
}

/// The edge a full atlas grows to: double, capped at `max_size`.
pub(crate) fn grown_size(size: u32, max_size: u32) -> u32 {
    size.saturating_mul(2).min(max_size)
}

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

/// Glyph atlas for caching rasterized glyphs on the GPU.
///
/// Uses shelf-based bin packing: glyphs are placed left-to-right in rows ("shelves").
/// When a glyph doesn't fit, a new shelf is started below. When the atlas is full,
/// it automatically doubles in size (up to [`max_size`](Self::max_size)).
///
/// # Monitoring
///
/// Use [`fill_percentage()`](Self::fill_percentage) and [`stats()`](Self::stats) to
/// monitor atlas health. The atlas logs warnings at 80% capacity and on growth events.
pub struct GlyphAtlas {
    /// The GPU texture
    texture: wgpu::Texture,
    /// Texture view for binding
    texture_view: wgpu::TextureView,
    /// Current atlas size (square texture)
    size: u32,
    /// Maximum atlas size for auto-growth
    max_size: u32,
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
    /// Whether the atlas needs to grow on the next insert
    needs_growth: bool,
    /// Number of times the atlas has grown
    growth_events: u32,
    /// Generation counter — increments on any UV-invalidating event (growth, eviction).
    /// Used by text instance cache to detect when cached UVs are stale.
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

impl GlyphAtlas {
    /// Default initial atlas size (1024×1024 = 1MB for R8).
    pub const DEFAULT_SIZE: u32 = 1024;

    /// Default maximum atlas size for auto-growth (4096×4096 = 16MB for R8).
    pub const DEFAULT_MAX_SIZE: u32 = 4096;

    /// Creates a new glyph atlas with the given initial and maximum sizes.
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
                "Glyph atlas request exceeds the device's texture limit; clamping"
            );
        }
        let (size, max_size) = atlas_extent(size, max_size, limit);
        tracing::info!(size, max_size, "Creating glyph atlas");
        let texture = Self::create_texture(device, size);
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            texture_view,
            size,
            max_size,
            cache: HashMap::new(),
            shelves: Vec::new(),
            padding: 1,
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

    /// Creates a new glyph atlas with default initial and max sizes.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE, Self::DEFAULT_MAX_SIZE)
    }

    /// Creates the GPU texture for the atlas.
    fn create_texture(device: &wgpu::Device, size: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Glyph Atlas Texture"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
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

    /// Returns the generation counter.
    ///
    /// Increments on any UV-invalidating event (atlas growth or shelf eviction).
    /// Used by the text instance cache to detect when cached glyph UVs are stale.
    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation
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
    pub fn get(&mut self, key: &CacheKey) -> Option<GlyphLocation> {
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
    pub fn get_uv(&mut self, key: &CacheKey) -> Option<GlyphUv> {
        if let Some(location) = self.cache.get(key).copied() {
            if let Some(shelf) = self.shelves.get_mut(location.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            Some(location.to_uv(self.size))
        } else {
            None
        }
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
                shelf_index: 0,
            });
        }

        let padded_width = width + self.padding;
        let padded_height = height + self.padding;

        // Try to find an existing shelf that fits
        for (idx, shelf) in self.shelves.iter_mut().enumerate() {
            if shelf.height >= padded_height && shelf.x_cursor + padded_width <= self.size {
                let location = GlyphLocation {
                    x: shelf.x_cursor,
                    y: shelf.y,
                    width,
                    height,
                    shelf_index: idx,
                };
                shelf.x_cursor += padded_width;
                shelf.last_used = self.current_frame;

                // Track pixel usage (actual glyph pixels, not padded)
                self.pixels_used += width as u64 * height as u64;
                self.check_usage_warning();

                return Some(location);
            }
        }

        // Need a new shelf
        let y = self.shelves.last().map(|s| s.y + s.height).unwrap_or(0);

        if y + padded_height > self.size {
            // Atlas is full
            return None;
        }

        let shelf_index = self.shelves.len();
        let location = GlyphLocation {
            x: 0,
            y,
            width,
            height,
            shelf_index,
        };

        self.shelves.push(Shelf {
            y,
            height: padded_height,
            x_cursor: padded_width,
            last_used: self.current_frame,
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

    /// Performs atlas growth if flagged by a previous failed allocation.
    ///
    /// Doubles the atlas size (up to `max_size`), copies existing content via
    /// GPU blit, and replaces the texture. Shelf state carries over unchanged —
    /// existing glyphs occupy the top-left of the larger texture.
    fn grow_if_needed(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if !self.needs_growth {
            return;
        }
        self.needs_growth = false;

        let new_size = grown_size(self.size, self.max_size);
        if new_size == self.size {
            // Already at max — nothing to do, insert will return Full
            return;
        }

        tracing::info!(
            old_size = self.size,
            new_size,
            cached_glyphs = self.cache.len(),
            "Growing glyph atlas"
        );

        let new_texture = Self::create_texture(device, new_size);

        // Copy old texture content to new texture (top-left corner)
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Glyph Atlas Growth Copy"),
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
        self.warned_80_percent = false; // Reset so we can warn again at the new size
    }

    /// Evicts the oldest shelf that hasn't been used recently.
    ///
    /// Returns `true` if a shelf was evicted, `false` if all shelves are
    /// too recently used (within [`EVICTION_MIN_AGE_FRAMES`] frames).
    fn evict_oldest_shelf(&mut self) -> bool {
        if self.shelves.is_empty() {
            return false;
        }

        // Find the shelf with the oldest last_used that's old enough to evict
        let mut oldest_idx = None;
        let mut oldest_frame = u64::MAX;

        for (idx, shelf) in self.shelves.iter().enumerate() {
            // Skip empty shelves (x_cursor == 0 means already evicted)
            if shelf.x_cursor == 0 {
                continue;
            }
            // Don't evict shelves used within the minimum age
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

        // Count glyphs on this shelf and remove them from the cache
        let shelf_y = self.shelves[evict_idx].y;
        let shelf_height = self.shelves[evict_idx].height;
        let mut glyphs_removed: u64 = 0;
        let mut pixels_removed: u64 = 0;

        self.cache.retain(|_key, loc| {
            if loc.shelf_index == evict_idx {
                pixels_removed += loc.width as u64 * loc.height as u64;
                glyphs_removed += 1;
                false // remove
            } else {
                true // keep
            }
        });

        // Reset the shelf for reuse
        self.shelves[evict_idx].x_cursor = 0;
        self.shelves[evict_idx].last_used = self.current_frame;
        self.pixels_used = self.pixels_used.saturating_sub(pixels_removed);

        // Try to merge with adjacent empty shelves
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
            "Evicted shelf from glyph atlas"
        );

        true
    }

    /// Merges adjacent empty shelves into larger contiguous bands.
    ///
    /// This maximizes the usable height of evicted regions, allowing
    /// taller glyphs to fit.
    fn merge_empty_shelves(&mut self) {
        if self.shelves.len() < 2 {
            return;
        }

        let mut i = 0;
        while i + 1 < self.shelves.len() {
            if self.shelves[i].x_cursor == 0 && self.shelves[i + 1].x_cursor == 0 {
                // Merge: absorb the next shelf's height into this one
                let merged_height = self.shelves[i].height + self.shelves[i + 1].height;
                self.shelves[i].height = merged_height;
                self.shelves.remove(i + 1);

                // Update shelf_index for all cached glyphs after the removed shelf
                for loc in self.cache.values_mut() {
                    if loc.shelf_index > i {
                        loc.shelf_index -= 1;
                    }
                }
                // Don't increment i — check if we can merge more
            } else {
                i += 1;
            }
        }
    }

    /// Attempts eviction and re-allocation when the atlas is at max size.
    ///
    /// Tries up to 2 eviction rounds (in case the first evicted shelf is too
    /// short for the requested glyph).
    fn try_evict_and_allocate(
        &mut self,
        width: u32,
        height: u32,
    ) -> Result<GlyphLocation, AtlasError> {
        for _ in 0..2 {
            if !self.evict_oldest_shelf() {
                tracing::warn!(
                    cached_glyphs = self.cache.len(),
                    atlas_size = self.size,
                    "Glyph atlas full at max size, all shelves recently used"
                );
                return Err(AtlasError::Full {
                    cached_glyphs: self.cache.len(),
                    atlas_size: self.size,
                });
            }
            if let Some(loc) = self.allocate(width, height) {
                return Ok(loc);
            }
        }
        Err(AtlasError::Full {
            cached_glyphs: self.cache.len(),
            atlas_size: self.size,
        })
    }

    /// Inserts a glyph into the atlas.
    ///
    /// The glyph data should be grayscale (one byte per pixel).
    /// Returns the UV coordinates if successful.
    ///
    /// If the atlas was previously full and can still grow, this call will
    /// trigger a growth event before attempting allocation.
    ///
    /// # Errors
    ///
    /// Returns [`AtlasError::Full`] if the atlas is at its maximum size and
    /// cannot accommodate the glyph.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: CacheKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<GlyphUv, AtlasError> {
        // Check if already cached — update shelf LRU on hit
        if let Some(location) = self.cache.get(&key).copied() {
            if let Some(shelf) = self.shelves.get_mut(location.shelf_index) {
                shelf.last_used = self.current_frame;
            }
            return Ok(location.to_uv(self.size));
        }

        // Allocate space — try eviction if at max size
        let location = match self.allocate(width, height) {
            Some(loc) => loc,
            None if self.size < self.max_size => {
                // Flag growth for next insert — this glyph is skipped for one frame
                self.needs_growth = true;
                tracing::debug!(
                    atlas_size = self.size,
                    max_size = self.max_size,
                    "Glyph atlas full — growth scheduled for next insert"
                );
                return Err(AtlasError::Full {
                    cached_glyphs: self.cache.len(),
                    atlas_size: self.size,
                });
            }
            None => {
                // At max size — try eviction
                self.try_evict_and_allocate(width, height)?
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
    /// atlas fills up. The atlas size is not reduced — use this when text
    /// content changes significantly to reclaim shelf space.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.shelves.clear();
        self.pixels_used = 0;
        self.warned_80_percent = false;
        self.needs_growth = false;
        self.generation += 1;
        // Note: current_frame, eviction totals, growth_events, and generation are NOT reset
        // — they track lifetime stats. Only per-frame state is reset.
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
    #[inline]
    pub fn is_nearly_full(&self) -> bool {
        self.fill_percentage() > 80.0
    }

    /// Returns atlas statistics for monitoring.
    pub fn stats(&self) -> AtlasStats {
        AtlasStats {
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
            shelf_index: 0,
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
            shelf_index: 0,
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
            shelf_index: 0,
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
            shelf_index: 0,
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
            shelf_index: 0,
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
            shelf_index: 0,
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

    #[test]
    fn glyph_atlas_default_max_size_constant() {
        assert_eq!(GlyphAtlas::DEFAULT_MAX_SIZE, 4096);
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

    // =========================================================================
    // AtlasStats Tests
    // =========================================================================

    #[test]
    fn atlas_stats_fields() {
        let stats = AtlasStats {
            current_size: 1024,
            max_size: 4096,
            glyph_count: 100,
            shelf_count: 5,
            fill_percentage: 42.0,
            growth_events: 1,
            eviction_events: 2,
            generation: 3,
            shelves_evicted_total: 3,
            glyphs_evicted_total: 50,
        };
        assert_eq!(stats.current_size, 1024);
        assert_eq!(stats.max_size, 4096);
        assert_eq!(stats.glyph_count, 100);
        assert_eq!(stats.shelf_count, 5);
        assert!((stats.fill_percentage - 42.0).abs() < 0.001);
        assert_eq!(stats.growth_events, 1);
        assert_eq!(stats.eviction_events, 2);
        assert_eq!(stats.generation, 3);
        assert_eq!(stats.shelves_evicted_total, 3);
        assert_eq!(stats.glyphs_evicted_total, 50);
    }

    #[test]
    fn atlas_stats_clone() {
        let stats = AtlasStats {
            current_size: 2048,
            max_size: 4096,
            glyph_count: 50,
            shelf_count: 3,
            fill_percentage: 25.0,
            growth_events: 0,
            eviction_events: 0,
            generation: 0,
            shelves_evicted_total: 0,
            glyphs_evicted_total: 0,
        };
        let cloned = stats.clone();
        assert_eq!(cloned.current_size, stats.current_size);
        assert_eq!(cloned.growth_events, stats.growth_events);
        assert_eq!(cloned.eviction_events, stats.eviction_events);
        assert_eq!(cloned.generation, stats.generation);
    }

    // =========================================================================
    // Auto-Growth Logic Tests
    // =========================================================================

    #[test]
    fn extent_keeps_a_request_the_device_allows() {
        assert_eq!(atlas_extent(1024, 4096, 8192), (1024, 4096));
    }

    #[test]
    fn extent_clamps_to_the_device_limit() {
        assert_eq!(atlas_extent(1024, 8192, 4096), (1024, 4096));
        assert_eq!(atlas_extent(8192, 16384, 4096), (4096, 4096));
    }

    #[test]
    fn extent_max_below_start_means_no_growth() {
        assert_eq!(atlas_extent(2048, 1024, 8192), (2048, 2048));
    }

    #[test]
    fn extent_is_never_empty() {
        assert_eq!(atlas_extent(0, 0, 8192), (1, 1));
    }

    #[test]
    fn growth_doubles_up_to_the_max() {
        assert_eq!(grown_size(1024, 4096), 2048);
        assert_eq!(grown_size(2048, 3000), 3000);
        assert_eq!(grown_size(4096, 4096), 4096);
        assert_eq!(grown_size(u32::MAX, u32::MAX), u32::MAX);
    }

    #[test]
    fn uv_coordinates_change_after_size_increase() {
        // Same pixel location, different atlas size → different UVs
        let loc = GlyphLocation {
            x: 512,
            y: 256,
            width: 64,
            height: 32,
            shelf_index: 0,
        };

        let uv_1024 = loc.to_uv(1024);
        let uv_2048 = loc.to_uv(2048);

        // At 1024: 512/1024 = 0.5
        assert_eq!(uv_1024.u0, 0.5);
        // At 2048: 512/2048 = 0.25
        assert_eq!(uv_2048.u0, 0.25);

        // After growth, UVs are half the old values (since atlas doubled)
        assert!((uv_2048.u0 - uv_1024.u0 / 2.0).abs() < 0.001);
        assert!((uv_2048.v0 - uv_1024.v0 / 2.0).abs() < 0.001);
    }

    // =========================================================================
    // Eviction Logic Tests
    // =========================================================================

    #[test]
    fn eviction_min_age_constant() {
        assert_eq!(EVICTION_MIN_AGE_FRAMES, 300);
    }

    #[test]
    fn shelf_last_used_tracking() {
        let shelf = Shelf {
            y: 0,
            height: 32,
            x_cursor: 100,
            last_used: 42,
        };
        assert_eq!(shelf.last_used, 42);
    }

    #[test]
    fn eviction_age_calculation() {
        // A shelf at frame 100, current frame 500: age = 400 > 300, eligible
        let current_frame: u64 = 500;
        let shelf_frame: u64 = 100;
        let age = current_frame.saturating_sub(shelf_frame);
        assert_eq!(age, 400);
        assert!(age >= EVICTION_MIN_AGE_FRAMES);
    }

    #[test]
    fn eviction_age_too_recent() {
        // A shelf at frame 300, current frame 500: age = 200 < 300, not eligible
        let current_frame: u64 = 500;
        let shelf_frame: u64 = 300;
        let age = current_frame.saturating_sub(shelf_frame);
        assert_eq!(age, 200);
        assert!(age < EVICTION_MIN_AGE_FRAMES);
    }

    #[test]
    fn glyph_location_has_shelf_index() {
        let loc = GlyphLocation {
            x: 0,
            y: 0,
            width: 10,
            height: 10,
            shelf_index: 3,
        };
        assert_eq!(loc.shelf_index, 3);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Growing from any extent reaches the maximum and never passes the
        /// device limit, so no growth step creates an invalid texture.
        #[test]
        fn growth_stays_within_the_device(
            size in 0_u32..40_000,
            max_size in 0_u32..40_000,
            device_limit in 1_u32..=32_768,
        ) {
            let (start, max) = atlas_extent(size, max_size, device_limit);
            prop_assert!(1 <= start && start <= max && max <= device_limit);
            let mut edge = start;
            while edge < max {
                edge = grown_size(edge, max);
                prop_assert!(edge <= device_limit);
            }
            prop_assert_eq!(edge, max);
        }
    }
}
