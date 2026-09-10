//! Per-region blur target pool for artifact-free multi-region backdrop rendering.
//!
//! When rendering multiple backdrop regions with different blur configurations,
//! each region needs its own blur texture pair to prevent bleeding artifacts at
//! region boundaries. This module provides a texture array-based pool that
//! efficiently manages these per-region blur targets.
//!
//! # Architecture
//!
//! Uses 2D texture arrays instead of individual textures for:
//! - Better memory locality and cache behavior
//! - Single allocation for all regions
//! - Efficient GPU memory management
//!
//! Each layer in the array corresponds to one region's blur workspace.
//!
//! # Texture Array Pooling
//!
//! The [`TextureArrayPool`] enables efficient texture array reuse across window
//! resizes. Dimensions are bucketed to 64-pixel boundaries, and capacity is
//! bucketed to common sizes (4, 8, 16). This prevents allocation stutter during
//! window dragging while bounding memory usage with LRU eviction.

use std::collections::VecDeque;

// ============================================================================
// Constants
// ============================================================================

/// Default maximum number of backdrop regions.
/// Matches Apple's typical maximum (menu bar, dock, sidebar, windows, popovers, etc.)
pub const DEFAULT_MAX_REGIONS: usize = 8;

/// Absolute maximum regions supported (for validation).
pub const MAX_REGIONS_LIMIT: usize = 16;

/// Clamps a requested region capacity into the supported `1..=`[`MAX_REGIONS_LIMIT`] range.
///
/// Every entry point that accepts a capacity from a caller funnels through here,
/// so an out-of-range request degrades to the nearest supported capacity instead
/// of allocating a texture array the pool cannot address.
pub fn clamp_max_regions(max_regions: usize) -> usize {
    max_regions.clamp(1, MAX_REGIONS_LIMIT)
}

/// Bucket size for texture dimension rounding (64 pixels).
pub const BUCKET_SIZE: u32 = 64;

// ============================================================================
// Pooled Dimension Info
// ============================================================================

/// Information about pooled texture dimensions after bucketing.
///
/// When textures are acquired from the pool, dimensions may be rounded up
/// to bucket boundaries (64 pixels) for reuse efficiency. This struct
/// exposes both the requested and actual dimensions so callers can
/// adjust UV coordinates if needed.
///
/// # Example
///
/// ```ignore
/// let pool = RegionBlurPool::new(device, 8, 100, 75, format);
/// let dims = pool.dimensions();
///
/// // Requested: 100x75, Actual: 128x128 (rounded to 64-pixel boundaries)
/// assert_eq!(dims.requested_width, 100);
/// assert_eq!(dims.actual_width, 128);
///
/// // Use UV scale to map from requested to actual dimensions
/// let (scale_x, scale_y) = dims.uv_scale();
/// // scale_x = 100/128 = 0.78125, scale_y = 75/128 = 0.5859375
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PooledDimensions {
    /// Requested width (what the caller asked for).
    pub requested_width: u32,
    /// Actual width after bucketing (what was allocated).
    pub actual_width: u32,
    /// Requested height (what the caller asked for).
    pub requested_height: u32,
    /// Actual height after bucketing (what was allocated).
    pub actual_height: u32,
    /// Requested layer capacity (what the caller asked for).
    pub requested_capacity: usize,
    /// Actual layer capacity after bucketing (what was allocated).
    pub actual_capacity: usize,
}

impl PooledDimensions {
    /// Returns UV scale factors for coordinate adjustment.
    ///
    /// When sampling textures, multiply UV coordinates by these factors
    /// to map from requested dimensions to actual texture dimensions.
    ///
    /// # Returns
    ///
    /// A tuple `(scale_x, scale_y)` where:
    /// - `scale_x = requested_width / actual_width`
    /// - `scale_y = requested_height / actual_height`
    ///
    /// If you have UVs in the range [0, 1] that expect the requested dimensions,
    /// multiply them by these scale factors to get correct sampling.
    #[inline]
    pub fn uv_scale(&self) -> (f32, f32) {
        (
            self.requested_width as f32 / self.actual_width.max(1) as f32,
            self.requested_height as f32 / self.actual_height.max(1) as f32,
        )
    }

    /// Returns true if dimensions were rounded up from the request.
    ///
    /// Use this to check if UV coordinate adjustment is needed.
    #[inline]
    pub fn was_bucketed(&self) -> bool {
        self.requested_width != self.actual_width
            || self.requested_height != self.actual_height
            || self.requested_capacity != self.actual_capacity
    }

    /// Returns true if only the dimensions (not capacity) were bucketed.
    #[inline]
    pub fn dimensions_bucketed(&self) -> bool {
        self.requested_width != self.actual_width || self.requested_height != self.actual_height
    }

    /// Returns the wasted pixels due to bucketing.
    ///
    /// This is useful for monitoring memory efficiency.
    #[inline]
    pub fn wasted_pixels(&self) -> u64 {
        let actual_total = self.actual_width as u64 * self.actual_height as u64;
        let requested_total = self.requested_width as u64 * self.requested_height as u64;
        actual_total.saturating_sub(requested_total)
    }

    /// Returns the bucket size used for dimension rounding.
    #[inline]
    pub const fn bucket_size() -> u32 {
        BUCKET_SIZE
    }
}

/// Default number of size buckets to keep in the pool.
const DEFAULT_MAX_BUCKETS: usize = 4;

// ============================================================================
// Texture Array Pooling
// ============================================================================

/// Rounds a dimension up to the nearest 64-pixel bucket boundary.
#[inline]
fn round_to_bucket(size: u32) -> u32 {
    ((size.saturating_sub(1) / BUCKET_SIZE) + 1) * BUCKET_SIZE
}

/// Rounds capacity up to the nearest bucket (4, 8, or 16).
#[inline]
fn round_capacity_to_bucket(capacity: usize) -> usize {
    if capacity <= 4 {
        4
    } else if capacity <= 8 {
        8
    } else {
        16
    }
}

/// A pooled texture array pair: the blur A and B arrays with their views.
///
/// Array A carries `mip_levels` levels so a ramped region can build its
/// pyramid in place; B is always single-level — the resolve writes its base.
pub struct PooledTextureArrayPair {
    blur_a: ArrayTextures,
    blur_b: ArrayTextures,
    width: u32,
    height: u32,
    capacity: usize,
    format: wgpu::TextureFormat,
    mip_levels: u32,
}

impl PooledTextureArrayPair {
    fn key(&self) -> ArrayPoolKey {
        ArrayPoolKey {
            width: self.width,
            height: self.height,
            format: self.format,
            capacity: self.capacity,
            mip_levels: self.mip_levels,
        }
    }
}

/// Key for the texture array pool: bucketed size, format, bucketed capacity,
/// and A's mip count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct ArrayPoolKey {
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    capacity: usize,
    mip_levels: u32,
}

/// A pool of texture array pairs for reuse across window resizes.
///
/// Uses 64-pixel dimension bucketing and capacity bucketing (4/8/16) to increase
/// cache hits. Implements LRU eviction to bound memory usage.
pub struct TextureArrayPool {
    /// Available texture array pairs organized by size/capacity bucket.
    available: Vec<(ArrayPoolKey, Vec<PooledTextureArrayPair>)>,
    /// LRU order of bucket keys (most recently used at front).
    lru_order: VecDeque<ArrayPoolKey>,
    /// Maximum number of different buckets to retain.
    max_buckets: usize,
}

impl TextureArrayPool {
    /// Creates a new texture array pool with the specified maximum bucket count.
    pub fn new(max_buckets: usize) -> Self {
        Self {
            available: Vec::new(),
            lru_order: VecDeque::new(),
            max_buckets: max_buckets.max(1),
        }
    }

    /// Creates a pool with the default bucket limit (4).
    pub fn with_default_capacity() -> Self {
        Self::new(DEFAULT_MAX_BUCKETS)
    }

    /// Acquires a texture array pair from the pool or creates a new one, at
    /// bucket-rounded size and capacity, with `mip_levels` levels on array A.
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        capacity: usize,
        format: wgpu::TextureFormat,
        mip_levels: u32,
    ) -> PooledTextureArrayPair {
        let bucket_w = round_to_bucket(width);
        let bucket_h = round_to_bucket(height);
        let bucket_cap = round_capacity_to_bucket(capacity);
        let mip_levels = mip_levels.clamp(
            1,
            crate::backend::textures::calculate_mip_levels(bucket_w, bucket_h),
        );
        let key = ArrayPoolKey {
            width: bucket_w,
            height: bucket_h,
            format,
            capacity: bucket_cap,
            mip_levels,
        };

        // Update LRU order
        self.touch_bucket(key);

        // Try to get from pool
        if let Some(idx) = self.available.iter().position(|(k, _)| *k == key)
            && let Some(pooled) = self.available[idx].1.pop()
        {
            // Remove bucket entry if now empty
            if self.available[idx].1.is_empty() {
                self.available.remove(idx);
            }
            return pooled;
        }

        PooledTextureArrayPair {
            blur_a: create_texture_array(
                device,
                bucket_w,
                bucket_h,
                bucket_cap,
                mip_levels,
                format,
                "Region Blur A",
            ),
            blur_b: create_texture_array(
                device,
                bucket_w,
                bucket_h,
                bucket_cap,
                1,
                format,
                "Region Blur B",
            ),
            width: bucket_w,
            height: bucket_h,
            capacity: bucket_cap,
            format,
            mip_levels,
        }
    }

    /// Returns a texture array pair to the pool for future reuse.
    pub fn release(&mut self, pooled: PooledTextureArrayPair) {
        let key = pooled.key();
        if let Some(idx) = self.available.iter().position(|(k, _)| *k == key) {
            self.available[idx].1.push(pooled);
        } else {
            self.available.push((key, vec![pooled]));
        }
    }

    /// Marks a bucket as recently used and evicts old buckets if needed.
    fn touch_bucket(&mut self, key: ArrayPoolKey) {
        // Remove from current position if present
        if let Some(pos) = self.lru_order.iter().position(|k| *k == key) {
            self.lru_order.remove(pos);
        }

        // Add to front (most recent)
        self.lru_order.push_front(key);

        // Evict oldest buckets if over capacity
        while self.lru_order.len() > self.max_buckets {
            if let Some(old_key) = self.lru_order.pop_back() {
                self.available.retain(|(k, _)| *k != old_key);
            }
        }
    }

    /// Returns the number of texture array pairs currently in the pool.
    pub fn pair_count(&self) -> usize {
        self.available.iter().map(|(_, v)| v.len()).sum()
    }

    /// Returns the number of size buckets currently in the pool.
    pub fn bucket_count(&self) -> usize {
        self.available.len()
    }

    /// Clears all pooled texture arrays, freeing GPU memory.
    pub fn clear(&mut self) {
        self.available.clear();
        self.lru_order.clear();
    }
}

impl Default for TextureArrayPool {
    fn default() -> Self {
        Self::with_default_capacity()
    }
}

/// One blur texture array and the views the passes need of it.
struct ArrayTextures {
    /// Kept alive alongside its views, which reference it.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    /// Per-layer base-level views — the attachments and sources of every
    /// single-level pass, and the only views a one-level array has.
    base_views: Vec<wgpu::TextureView>,
    /// Per-layer, per-level views (`level_views[layer][level]`); one entry
    /// per layer on a single-level array.
    level_views: Vec<Vec<wgpu::TextureView>>,
    /// Per-layer views over every level, for a pyramid resolve to sample.
    full_views: Vec<wgpu::TextureView>,
}

/// Creates a texture array with per-layer views, `mip_levels` deep.
fn create_texture_array(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    layers: usize,
    mip_levels: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> ArrayTextures {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: layers as u32,
        },
        mip_level_count: mip_levels.max(1),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });

    // Every view is a plain 2D view of one layer, so the existing single-texture
    // pipelines bind them unchanged.
    let layer_view = |layer: usize, base_mip_level: u32, mip_level_count: Option<u32>| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(&format!("{label} Layer {layer} Mip {base_mip_level}")),
            format: Some(format),
            dimension: Some(wgpu::TextureViewDimension::D2),
            usage: None,
            aspect: wgpu::TextureAspect::All,
            base_mip_level,
            mip_level_count,
            base_array_layer: layer as u32,
            array_layer_count: Some(1),
        })
    };
    let level_views: Vec<Vec<wgpu::TextureView>> = (0..layers)
        .map(|layer| {
            (0..mip_levels.max(1))
                .map(|level| layer_view(layer, level, Some(1)))
                .collect()
        })
        .collect();
    let base_views = level_views.iter().map(|levels| levels[0].clone()).collect();
    let full_views = (0..layers)
        .map(|layer| layer_view(layer, 0, None))
        .collect();

    ArrayTextures {
        texture,
        base_views,
        level_views,
        full_views,
    }
}

// ============================================================================
// RegionBlurPool
// ============================================================================

/// A pool of blur texture pairs for per-region backdrop rendering.
///
/// Uses texture arrays for efficient memory management. Each region gets
/// a dedicated layer in two ping-pong texture arrays (blur_a and blur_b).
///
/// # Texture Array Pooling
///
/// Uses an internal [`TextureArrayPool`] to reuse texture arrays across window
/// resizes. This eliminates allocation stutter during window dragging while
/// bounding memory usage with LRU eviction.
///
/// # Temporal History
///
/// For adaptive vibrancy with temporal blending, the pool maintains optional
/// history textures that store the previous frame's composited output per region.
/// History textures are created on-demand only for regions that need temporal blending.
pub struct RegionBlurPool {
    /// Blur pass A for every region, `mip_levels` deep.
    blur_a: ArrayTextures,
    /// Blur pass B for every region, single-level.
    blur_b: ArrayTextures,
    /// Maximum number of regions (array layer count, may be bucket-rounded)
    capacity: usize,
    /// Requested capacity before bucket rounding
    requested_capacity: usize,
    /// Width of each blur target (bucket-rounded)
    width: u32,
    /// Height of each blur target (bucket-rounded)
    height: u32,
    /// Requested width before bucket rounding
    requested_width: u32,
    /// Requested height before bucket rounding
    requested_height: u32,
    /// Texture format
    format: wgpu::TextureFormat,
    /// Mip levels on array A: `1` until a ramped region asks for a pyramid.
    mip_levels: u32,
    /// Texture array pool for reuse across resizes
    pool: TextureArrayPool,

    // === Temporal History ===
    /// History textures for temporal blending (one per region, created on-demand).
    /// `None` entries indicate regions that don't use temporal blending.
    history_textures: Vec<Option<wgpu::Texture>>,
    /// Views for history textures (parallel to history_textures).
    history_views: Vec<Option<wgpu::TextureView>>,
    /// Tracks which regions have valid history (set after first frame renders).
    history_valid: Vec<bool>,
}

impl RegionBlurPool {
    /// Creates a new region blur pool.
    ///
    /// # Arguments
    /// * `device` - The WGPU device
    /// * `max_regions` - Maximum number of simultaneous regions, clamped to
    ///   `1..=`[`MAX_REGIONS_LIMIT`]
    /// * `width` - Width of each blur target in pixels (at downsample resolution)
    /// * `height` - Height of each blur target in pixels (at downsample resolution)
    /// * `format` - Texture format (should match other render targets)
    pub fn new(
        device: &wgpu::Device,
        max_regions: usize,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Self {
        let requested_capacity = clamp_max_regions(max_regions);
        let mut pool = TextureArrayPool::with_default_capacity();
        let pair = pool.acquire(device, width, height, requested_capacity, format, 1);
        let capacity = pair.capacity;

        Self {
            width: pair.width,
            height: pair.height,
            capacity,
            mip_levels: pair.mip_levels,
            blur_a: pair.blur_a,
            blur_b: pair.blur_b,
            requested_capacity,
            requested_width: width,
            requested_height: height,
            format,
            pool,
            // History textures are created on demand.
            history_textures: vec![None; capacity],
            history_views: vec![None; capacity],
            history_valid: vec![false; capacity],
        }
    }

    /// Resizes all blur targets and returns whether the arrays were swapped.
    ///
    /// Called when the window is resized and every frame the regions' largest
    /// capture scale changes. Old texture arrays are returned to an internal
    /// pool for potential reuse; a size in the current 64-pixel bucket is a
    /// no-op.
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) -> bool {
        if width == self.requested_width && height == self.requested_height {
            return false;
        }
        self.requested_width = width;
        self.requested_height = height;
        self.reacquire(device, self.mip_levels)
    }

    /// Gives array A at least `mip_levels` levels so ramped regions can build
    /// their pyramids in place. Returns whether the arrays were swapped; the
    /// pool never shrinks its chain again, so after the first ramped frame
    /// this is a no-op.
    pub fn ensure_mip_levels(&mut self, device: &wgpu::Device, mip_levels: u32) -> bool {
        if mip_levels <= self.mip_levels {
            return false;
        }
        self.reacquire(device, mip_levels)
    }

    /// Swaps in arrays for the requested size at `mip_levels`, returning the
    /// old pair to the pool. A swap only happens when the bucket or the mip
    /// count actually changes; history textures are dropped either way
    /// because they were sized for the old arrays.
    fn reacquire(&mut self, device: &wgpu::Device, mip_levels: u32) -> bool {
        let new_key = (
            round_to_bucket(self.requested_width),
            round_to_bucket(self.requested_height),
            round_capacity_to_bucket(self.requested_capacity),
            mip_levels,
        );
        if new_key == (self.width, self.height, self.capacity, self.mip_levels) {
            return false;
        }

        let mut pair = self.pool.acquire(
            device,
            self.requested_width,
            self.requested_height,
            self.requested_capacity,
            self.format,
            mip_levels,
        );
        std::mem::swap(&mut self.blur_a, &mut pair.blur_a);
        std::mem::swap(&mut self.blur_b, &mut pair.blur_b);
        std::mem::swap(&mut self.width, &mut pair.width);
        std::mem::swap(&mut self.height, &mut pair.height);
        std::mem::swap(&mut self.capacity, &mut pair.capacity);
        std::mem::swap(&mut self.mip_levels, &mut pair.mip_levels);
        // `pair` now holds the old arrays under their own key.
        self.pool.release(pair);

        self.history_textures = vec![None; self.capacity];
        self.history_views = vec![None; self.capacity];
        self.history_valid = vec![false; self.capacity];
        true
    }

    /// Mip levels on array A.
    #[inline]
    pub fn mip_levels(&self) -> u32 {
        self.mip_levels
    }

    /// Array A's mip pyramid for one region, or `None` until
    /// [`ensure_mip_levels`](Self::ensure_mip_levels) has given the pool a
    /// chain.
    pub fn blur_a_pyramid(
        &self,
        index: usize,
    ) -> Option<crate::backend::pipelines::PyramidTarget<'_>> {
        if self.mip_levels <= 1 || index >= self.capacity {
            return None;
        }
        Some(crate::backend::pipelines::PyramidTarget {
            view: &self.blur_a.full_views[index],
            level_views: &self.blur_a.level_views[index],
            width: self.width,
            height: self.height,
        })
    }

    /// Returns the blur_a view for a specific region index.
    ///
    /// # Panics
    /// Panics if `index >= capacity`.
    #[inline]
    pub fn blur_a_view(&self, index: usize) -> &wgpu::TextureView {
        &self.blur_a.base_views[index]
    }

    /// Returns the blur_b view for a specific region index.
    ///
    /// # Panics
    /// Panics if `index >= capacity`.
    #[inline]
    pub fn blur_b_view(&self, index: usize) -> &wgpu::TextureView {
        &self.blur_b.base_views[index]
    }

    /// Returns the maximum number of regions this pool can handle.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the dimensions of each blur target.
    #[inline]
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the texture format.
    #[inline]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Returns the number of texture array pairs currently in the internal pool.
    ///
    /// This is useful for debugging and monitoring pool efficiency.
    #[inline]
    pub fn pooled_pair_count(&self) -> usize {
        self.pool.pair_count()
    }

    /// Returns the number of size buckets currently in the internal pool.
    #[inline]
    pub fn pooled_bucket_count(&self) -> usize {
        self.pool.bucket_count()
    }

    /// Clears the internal texture array pool, freeing GPU memory.
    ///
    /// Call this when memory pressure is high or the pool will remain
    /// at a fixed size for a long time.
    pub fn clear_pool(&mut self) {
        self.pool.clear();
    }

    /// Returns the requested (pre-bucketing) dimensions.
    #[inline]
    pub fn requested_size(&self) -> (u32, u32) {
        (self.requested_width, self.requested_height)
    }

    /// Returns complete dimension information including bucketing details.
    ///
    /// Use this to understand the relationship between requested and actual
    /// dimensions, and to calculate UV scale factors if needed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let dims = pool.dimensions();
    /// if dims.was_bucketed() {
    ///     let (scale_x, scale_y) = dims.uv_scale();
    ///     // Adjust UV coordinates by scale factors
    /// }
    /// ```
    #[inline]
    pub fn dimensions(&self) -> PooledDimensions {
        PooledDimensions {
            requested_width: self.requested_width,
            actual_width: self.width,
            requested_height: self.requested_height,
            actual_height: self.height,
            requested_capacity: self.requested_capacity,
            actual_capacity: self.capacity,
        }
    }

    /// Returns UV scale factors for coordinate adjustment.
    ///
    /// Convenience method equivalent to `self.dimensions().uv_scale()`.
    ///
    /// # Returns
    ///
    /// A tuple `(scale_x, scale_y)` to multiply UV coordinates by.
    #[inline]
    pub fn uv_scale(&self) -> (f32, f32) {
        (
            self.requested_width as f32 / self.width.max(1) as f32,
            self.requested_height as f32 / self.height.max(1) as f32,
        )
    }

    // ========================================================================
    // Temporal History Methods
    // ========================================================================

    /// Ensures a history texture exists for the given region index.
    ///
    /// Creates the texture on-demand if it doesn't exist. Call this before
    /// rendering a region that uses temporal blending.
    ///
    /// Returns `false` if `region_index >= capacity` (no-op in that case).
    /// Returns `true` if the texture exists or was successfully created.
    pub fn ensure_history_texture(&mut self, device: &wgpu::Device, region_index: usize) -> bool {
        if region_index >= self.capacity {
            return false;
        }

        // Already exists
        if self.history_textures[region_index].is_some() {
            return true;
        }

        // Create history texture at current blur target dimensions
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(&format!("Region {} History", region_index)),
            size: wgpu::Extent3d {
                width: self.width.max(1),
                height: self.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(&format!("Region {} History View", region_index)),
            ..Default::default()
        });

        self.history_textures[region_index] = Some(texture);
        self.history_views[region_index] = Some(view);
        // history_valid remains false until store_history is called
        true
    }

    /// Returns the history texture view for a region, if it exists and has valid data.
    ///
    /// Returns `None` if:
    /// - The region doesn't have a history texture (never called ensure_history_texture)
    /// - The history hasn't been written to yet (first frame)
    /// - The history was invalidated by a resize
    #[inline]
    pub fn history_view(&self, region_index: usize) -> Option<&wgpu::TextureView> {
        if region_index >= self.capacity {
            return None;
        }
        if !self.history_valid[region_index] {
            return None;
        }
        self.history_views[region_index].as_ref()
    }

    /// Returns the history texture view even if not yet valid.
    ///
    /// Use this when you need the texture view to bind for the first frame
    /// (where temporal blend will effectively be 0 since there's no valid history).
    #[inline]
    pub fn history_view_unchecked(&self, region_index: usize) -> Option<&wgpu::TextureView> {
        if region_index >= self.capacity {
            return None;
        }
        self.history_views[region_index].as_ref()
    }

    /// Copies the current composited output to the history texture for a region.
    ///
    /// Call this after compositing a region to store its output for the next frame's
    /// temporal blending. This also marks the history as valid.
    ///
    /// Returns `false` if:
    /// - `region_index >= capacity`
    /// - History texture doesn't exist (call `ensure_history_texture` first)
    /// - Copy size is zero
    ///
    /// Returns `true` if the copy was successfully encoded.
    pub fn store_history(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        region_index: usize,
        source: &wgpu::Texture,
        source_origin: (u32, u32),
        copy_size: (u32, u32),
    ) -> bool {
        if region_index >= self.capacity {
            return false;
        }

        let Some(history_texture) = self.history_textures[region_index].as_ref() else {
            return false;
        };

        // Clamp copy size to history texture dimensions
        let copy_width = copy_size.0.min(self.width);
        let copy_height = copy_size.1.min(self.height);

        if copy_width == 0 || copy_height == 0 {
            return false;
        }

        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: source,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: source_origin.0,
                    y: source_origin.1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: history_texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: copy_width,
                height: copy_height,
                depth_or_array_layers: 1,
            },
        );

        self.history_valid[region_index] = true;
        true
    }

    /// Invalidates the history for a specific region.
    ///
    /// Call this when a region's content changes significantly (e.g., region moved,
    /// backdrop content changed dramatically). The next frame will render without
    /// temporal blending for this region.
    #[inline]
    pub fn invalidate_history(&mut self, region_index: usize) {
        if region_index < self.capacity {
            self.history_valid[region_index] = false;
        }
    }

    /// Invalidates history for all regions.
    ///
    /// Call this on scene changes that affect all regions.
    #[inline]
    pub fn invalidate_all_history(&mut self) {
        self.history_valid.fill(false);
    }

    /// Returns whether the history for a region is valid.
    #[inline]
    pub fn is_history_valid(&self, region_index: usize) -> bool {
        region_index < self.capacity && self.history_valid[region_index]
    }

    /// Marks the history for a region as valid.
    ///
    /// Call this after copying content to the history texture via blit.
    /// This is an alternative to `store_history` when using a render pass
    /// (like blit) instead of a texture copy.
    #[inline]
    pub fn mark_history_valid(&mut self, region_index: usize) {
        if region_index < self.capacity {
            self.history_valid[region_index] = true;
        }
    }

    /// Returns whether a history texture has been allocated for a region.
    #[inline]
    pub fn has_history_texture(&self, region_index: usize) -> bool {
        region_index < self.capacity && self.history_textures[region_index].is_some()
    }
}

/// Expanded rectangle with padding for blur sampling.
///
/// When blurring a region, we need to sample pixels beyond the region boundary
/// to avoid edge artifacts. This struct represents the expanded sampling area.
#[derive(Debug, Clone, Copy)]
pub struct ExpandedRect {
    /// Original region rect in logical pixels: (x, y, width, height)
    pub original: [f32; 4],
    /// Expanded rect with padding in logical pixels: (x, y, width, height)
    pub expanded: [f32; 4],
    /// Padding amount in logical pixels
    pub padding: f32,
}

impl ExpandedRect {
    /// Creates an expanded rect with the appropriate padding for blur sampling.
    ///
    /// # Arguments
    /// * `rect` - Original region rect in logical pixels: (x, y, width, height)
    /// * `blur_radius` - Blur radius in logical pixels
    /// * `viewport_size` - Full viewport size for clamping: (width, height)
    pub fn new(rect: [f32; 4], blur_radius: f32, viewport_size: (f32, f32)) -> Self {
        Self::new_with_extra_padding(rect, blur_radius, 0.0, viewport_size)
    }

    /// Creates an expanded rect with blur padding plus additional extra padding.
    ///
    /// This is used for displacement effects where the lens may pull in pixels
    /// from beyond the standard blur padding region.
    ///
    /// # Arguments
    /// * `rect` - Original region rect in logical pixels: (x, y, width, height)
    /// * `blur_radius` - Blur radius in logical pixels
    /// * `extra_padding` - Additional padding in logical pixels (not tripled)
    /// * `viewport_size` - Full viewport size for clamping: (width, height)
    pub fn new_with_extra_padding(
        rect: [f32; 4],
        blur_radius: f32,
        extra_padding: f32,
        viewport_size: (f32, f32),
    ) -> Self {
        // Blur padding needs to be at least 3*sigma for Gaussian (99.7% of kernel)
        let blur_padding = (blur_radius * 3.0).ceil() + 2.0;
        let padding = blur_padding + extra_padding;

        let (vw, vh) = viewport_size;

        // Expand rect, clamping to viewport bounds
        let expanded_x = (rect[0] - padding).max(0.0);
        let expanded_y = (rect[1] - padding).max(0.0);
        let expanded_right = (rect[0] + rect[2] + padding).min(vw);
        let expanded_bottom = (rect[1] + rect[3] + padding).min(vh);

        Self {
            original: rect,
            expanded: [
                expanded_x,
                expanded_y,
                expanded_right - expanded_x,
                expanded_bottom - expanded_y,
            ],
            padding,
        }
    }

    /// The box the blit copies, in logical pixels: the padded box, extended
    /// past a viewport edge that clamped it so the copy still carries its
    /// full padding there. The scene has nothing beyond its edge; the blit's
    /// clamp-to-edge sampler duplicates the edge row or column into that
    /// strip, so a blur near the viewport edge sees the edge extended rather
    /// than transparent black bleeding in and hollowing out its kernel. A
    /// left or top edge needs no strip: the copy starts at the slot's edge,
    /// which the blur's own clamp-to-edge sampling duplicates.
    pub fn copy_rect(&self) -> [f32; 4] {
        let [ex, ey, _, _] = self.expanded;
        let right = self.original[0] + self.original[2] + self.padding;
        let bottom = self.original[1] + self.original[3] + self.padding;
        [ex, ey, right - ex, bottom - ey]
    }

    /// The scene UV rect the blit samples for [`copy_rect`](Self::copy_rect);
    /// it runs past 1.0 where the copy extends beyond the scene.
    pub fn source_uv_rect(&self, scene_size: (f32, f32)) -> [f32; 4] {
        let (sw, sh) = scene_size;
        let [cx, cy, cw, ch] = self.copy_rect();
        [cx / sw, cy / sh, cw / sw, ch / sh]
    }

    /// Places this padded box in a blur slot at `texel_scale` slot texels per
    /// logical pixel, anchored top-left. A box the slot cannot hold at that
    /// scale is placed at the largest scale that fits, and the reduction is
    /// logged, so the capture never overruns its slot.
    pub fn place(&self, texel_scale: f32, slot: (u32, u32)) -> PlacedRegion {
        let (sw, sh) = (slot.0.max(1) as f32, slot.1.max(1) as f32);
        let [_, _, ew, eh] = self.expanded;
        let fit = (sw / ew.max(1e-3)).min(sh / eh.max(1e-3));
        let requested = texel_scale.max(1e-3);
        let texel_scale = requested.min(fit);
        if texel_scale < requested {
            tracing::debug!(
                requested,
                placed = texel_scale,
                expanded = ?self.expanded,
                slot = ?slot,
                "backdrop region capture reduced to fit its blur slot"
            );
        }
        let pad_left = self.original[0] - self.expanded[0];
        let pad_top = self.original[1] - self.expanded[1];
        let [_, _, cw, ch] = self.copy_rect();
        PlacedRegion {
            dest_rect: [0.0, 0.0, cw * texel_scale, ch * texel_scale],
            texel_scale,
            uv_offset: [pad_left * texel_scale / sw, pad_top * texel_scale / sh],
            uv_scale: [
                self.original[2] * texel_scale / sw,
                self.original[3] * texel_scale / sh,
            ],
        }
    }
}

/// Where a region's padded box sits inside its blur slot: a 1:1 capture at
/// `texel_scale` slot texels per logical pixel, anchored top-left, leaving
/// the rest of the slot untouched. Every sigma that reaches a blur pass is
/// `σ_logical × texel_scale`, and the composite reads the element through
/// [`composite_uv_rect`](Self::composite_uv_rect).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedRegion {
    /// The copy's rect in slot pixels, `[0, 0, w, h]`: the padded box plus
    /// any edge-duplicating strip ([`ExpandedRect::copy_rect`]); the part
    /// past the slot is clipped.
    pub dest_rect: [f32; 4],
    /// Slot texels per logical pixel, after any reduction to fit.
    pub texel_scale: f32,
    /// Slot UV of the element's top-left (inside the padding).
    pub uv_offset: [f32; 2],
    /// Slot UV size of the element.
    pub uv_scale: [f32; 2],
}

impl PlacedRegion {
    /// The element's box inside the slot, `[u, v, w, h]` in slot UV: what the
    /// composite samples to cover the region's own rect.
    pub fn composite_uv_rect(&self) -> [f32; 4] {
        [
            self.uv_offset[0],
            self.uv_offset[1],
            self.uv_scale[0],
            self.uv_scale[1],
        ]
    }

    /// Returns an adjusted source_rect for use with scissor rendering.
    ///
    /// When using a scissor rect to clip output to a specific region, the fullscreen
    /// triangle's UV coordinates don't align with the target UV region. This method
    /// calculates an adjusted source_rect that compensates for the scissor position.
    ///
    /// # Arguments
    /// * `scissor_rect` - The scissor rect in pixels: (x, y, width, height)
    /// * `viewport_size` - The full viewport size in pixels: (width, height)
    ///
    /// # Returns
    /// An adjusted source_rect [x, y, w, h] in UV space that, when combined with
    /// the scissor rect, will correctly map the scissor region to the composite UV rect.
    pub fn adjusted_source_rect_for_scissor(
        &self,
        scissor_rect: [f32; 4],
        viewport_size: (f32, f32),
    ) -> [f32; 4] {
        let (vw, vh) = viewport_size;

        // Scissor rect in normalized 0-1 coordinates
        let sx = scissor_rect[0] / vw;
        let sy = scissor_rect[1] / vh;
        let sw = scissor_rect[2] / vw;
        let sh = scissor_rect[3] / vh;

        // Target UV rect (what we want to sample from the blurred texture)
        let tx = self.uv_offset[0];
        let ty = self.uv_offset[1];
        let tw = self.uv_scale[0];
        let th = self.uv_scale[1];

        // The shader does: out.uv = source_rect.xy + base_uv * source_rect.zw
        // At base_uv = (sx, sy) we want (tx, ty); at (sx+sw, sy+sh) we want
        // (tx+tw, ty+th). Solving: rw = tw / sw, rh = th / sh,
        // rx = tx - sx * rw, ry = ty - sy * rh.
        let rw = if sw > 0.0001 { tw / sw } else { tw };
        let rh = if sh > 0.0001 { th / sh } else { th };
        let rx = tx - sx * rw;
        let ry = ty - sy * rh;

        [rx, ry, rw, rh]
    }
}

/// How this frame's regions are placed in the blur pool: the slot size and
/// the display scale a region's own capture scale multiplies.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlotPlacement {
    /// Physical pixels per logical pixel.
    pub scale_factor: f32,
    /// The pool's slot size in texels.
    pub slot: (u32, u32),
}

impl SlotPlacement {
    /// Places `expanded` in the slot at `capture_scale` texels per physical
    /// pixel — the region's [`BackdropConfig::capture_scale`].
    ///
    /// [`BackdropConfig::capture_scale`]: crate::compositor::BackdropConfig::capture_scale
    pub fn place(&self, expanded: &ExpandedRect, capture_scale: f32) -> PlacedRegion {
        expanded.place(self.scale_factor * capture_scale, self.slot)
    }
}

/// The slot size that holds any region of a `physical` scene captured at
/// `capture_scale`: the whole scene at that density, so every padded box fits.
pub fn slot_size_for(physical: (u32, u32), capture_scale: f32) -> (u32, u32) {
    let scale = capture_scale.clamp(0.125, 1.0);
    (
        ((physical.0 as f32 * scale).ceil() as u32).max(1),
        ((physical.1 as f32 * scale).ceil() as u32).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanded_rect_center() {
        // Region in center of viewport - full padding applied
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Padding should be 3*20 + 2 = 62
        assert!((expanded.padding - 62.0).abs() < 0.01);

        // Expanded rect should be larger by padding on all sides
        assert!(expanded.expanded[0] < rect[0]);
        assert!(expanded.expanded[1] < rect[1]);
        assert!(expanded.expanded[2] > rect[2]);
        assert!(expanded.expanded[3] > rect[3]);
    }

    #[test]
    fn expanded_rect_corner() {
        // Region at top-left corner - padding clamped at edges
        let rect = [0.0, 0.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Should be clamped at 0,0
        assert_eq!(expanded.expanded[0], 0.0);
        assert_eq!(expanded.expanded[1], 0.0);

        // UV offset should be 0 since no padding on left/top
        // No padding was applied on the clamped sides, so the element starts
        // at the slot's origin once placed.
        let placed = expanded.place(1.0, (1024, 1024));
        assert_eq!(placed.uv_offset, [0.0, 0.0]);
    }

    #[test]
    fn expanded_rect_edge() {
        // Region at right edge - padding clamped on right
        let rect = [700.0, 100.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Right edge should be clamped to viewport
        assert!((expanded.expanded[0] + expanded.expanded[2] - 800.0).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_source_uv() {
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));
        let source_uv = expanded.source_uv_rect((800.0, 600.0));

        // UV coords should be in 0-1 range
        assert!(source_uv[0] >= 0.0 && source_uv[0] <= 1.0);
        assert!(source_uv[1] >= 0.0 && source_uv[1] <= 1.0);
        assert!(source_uv[2] > 0.0 && source_uv[2] <= 1.0);
        assert!(source_uv[3] > 0.0 && source_uv[3] <= 1.0);
    }

    #[test]
    fn expanded_rect_zero_blur() {
        // Zero blur radius should still have minimal padding
        let rect = [100.0, 100.0, 200.0, 150.0];
        let expanded = ExpandedRect::new(rect, 0.0, (800.0, 600.0));

        // Should have minimal padding (just the +2 safety margin)
        assert!((expanded.padding - 2.0).abs() < 0.01);
    }

    #[test]
    fn capacity_limits() {
        assert_eq!(DEFAULT_MAX_REGIONS, 8);
        assert_eq!(MAX_REGIONS_LIMIT, 16);
    }

    #[test]
    fn placed_region_maps_the_element_into_the_slot() {
        // 100×50 element, σ 4 → padding 14: the padded box is 128×78 logical.
        let expanded = ExpandedRect::new([100.0, 100.0, 100.0, 50.0], 4.0, (1000.0, 1000.0));
        let placed = expanded.place(2.0, (512, 256));
        assert_eq!(placed.texel_scale, 2.0);
        assert_eq!(placed.dest_rect, [0.0, 0.0, 256.0, 156.0]);
        // Element at (14, 14) logical inside the box → (28, 28) slot px.
        assert!((placed.uv_offset[0] - 28.0 / 512.0).abs() < 1e-6);
        assert!((placed.uv_offset[1] - 28.0 / 256.0).abs() < 1e-6);
        assert!((placed.uv_scale[0] - 200.0 / 512.0).abs() < 1e-6);
        assert!((placed.uv_scale[1] - 100.0 / 256.0).abs() < 1e-6);
        let uv = placed.composite_uv_rect();
        assert!(uv[0] + uv[2] <= 1.0 && uv[1] + uv[3] <= 1.0);
    }

    #[test]
    fn placed_region_shrinks_to_fit_its_slot() {
        let expanded = ExpandedRect::new([0.0, 0.0, 400.0, 300.0], 0.0, (400.0, 300.0));
        // 404×304 logical at 1.0 does not fit 200×150; the scale drops to fit.
        let placed = expanded.place(1.0, (200, 150));
        assert!(placed.texel_scale < 1.0);
        let uv = placed.composite_uv_rect();
        assert!(uv[0] + uv[2] <= 1.0 + 1e-6 && uv[1] + uv[3] <= 1.0 + 1e-6);
        // The element still occupies the same fraction of the placed box.
        assert!((placed.uv_scale[0] * 200.0 / placed.texel_scale - 400.0).abs() < 1e-3);
    }

    #[test]
    fn clamped_edges_extend_the_copy_by_the_lost_padding() {
        // Flush with the right and bottom edges, σ 20 → padding 62: the
        // padded box is clamped there and the copy runs past the scene by
        // the padding, so the blit's clamp-to-edge sampler duplicates the
        // edge into the slot instead of leaving transparent black.
        let expanded = ExpandedRect::new([700.0, 500.0, 100.0, 100.0], 20.0, (800.0, 600.0));
        assert_eq!(expanded.expanded, [638.0, 438.0, 162.0, 162.0]);
        assert_eq!(expanded.copy_rect(), [638.0, 438.0, 224.0, 224.0]);
        let uv = expanded.source_uv_rect((800.0, 600.0));
        assert!(uv[0] + uv[2] > 1.0 && uv[1] + uv[3] > 1.0);
        let placed = expanded.place(1.0, (800, 600));
        assert_eq!(placed.dest_rect, [0.0, 0.0, 224.0, 224.0]);
        // A box the viewport did not clamp copies exactly itself.
        let inner = ExpandedRect::new([100.0, 100.0, 200.0, 150.0], 20.0, (800.0, 600.0));
        assert_eq!(inner.copy_rect(), inner.expanded);
    }

    #[test]
    fn expanded_rect_adds_uniform_padding() {
        // The expanded region should add the same padding on all sides
        let rect = [100.0, 100.0, 200.0, 100.0]; // 2:1 aspect ratio
        let expanded = ExpandedRect::new(rect, 10.0, (800.0, 600.0));

        // Calculate actual padding added on each side
        let padding_left = rect[0] - expanded.expanded[0];
        let padding_top = rect[1] - expanded.expanded[1];
        let padding_right = (expanded.expanded[0] + expanded.expanded[2]) - (rect[0] + rect[2]);
        let padding_bottom = (expanded.expanded[1] + expanded.expanded[3]) - (rect[1] + rect[3]);

        // All paddings should be approximately equal
        let expected_padding = expanded.padding;
        assert!((padding_left - expected_padding).abs() < 0.01);
        assert!((padding_top - expected_padding).abs() < 0.01);
        assert!((padding_right - expected_padding).abs() < 0.01);
        assert!((padding_bottom - expected_padding).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_large_blur_radius() {
        // Test with a very large blur radius
        let rect = [400.0, 300.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 100.0, (800.0, 600.0));

        // With 100 blur radius, padding = 3*100 + 2 = 302
        assert!((expanded.padding - 302.0).abs() < 0.01);

        // The expanded rect should still be within viewport
        assert!(expanded.expanded[0] >= 0.0);
        assert!(expanded.expanded[1] >= 0.0);
        assert!(expanded.expanded[0] + expanded.expanded[2] <= 800.0);
        assert!(expanded.expanded[1] + expanded.expanded[3] <= 600.0);
    }

    #[test]
    fn expanded_rect_bottom_right_corner() {
        // Region at bottom-right corner
        let rect = [700.0, 500.0, 100.0, 100.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Should be clamped at viewport edges
        assert!((expanded.expanded[0] + expanded.expanded[2] - 800.0).abs() < 0.01);
        assert!((expanded.expanded[1] + expanded.expanded[3] - 600.0).abs() < 0.01);
    }

    #[test]
    fn expanded_rect_full_viewport() {
        // Region that spans the entire viewport
        let rect = [0.0, 0.0, 800.0, 600.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Expanded should equal viewport (no room for padding)
        assert_eq!(expanded.expanded[0], 0.0);
        assert_eq!(expanded.expanded[1], 0.0);
        assert!((expanded.expanded[2] - 800.0).abs() < 0.01);
        assert!((expanded.expanded[3] - 600.0).abs() < 0.01);

        // UV offset should be 0 and scale should be 1
        // No padding was applied on the clamped sides, so the element starts
        // at the slot's origin once placed.
        let placed = expanded.place(1.0, (1024, 1024));
        assert_eq!(placed.uv_offset, [0.0, 0.0]);
        // The element fills the whole placed box: 800×600 of a 1024² slot.
        assert!((placed.uv_scale[0] * 1024.0 - 800.0).abs() < 0.01);
        assert!((placed.uv_scale[1] * 1024.0 - 600.0).abs() < 0.01);
    }

    #[test]
    fn adjusted_source_rect_correctness() {
        // Test that adjusted_source_rect_for_scissor correctly maps scissor edges to target UVs
        let rect = [100.0, 100.0, 200.0, 200.0];
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0));

        // Scissor rect in physical pixels (assuming 1:1 scale for simplicity)
        let scissor = [100.0, 100.0, 200.0, 200.0];
        let viewport = (800.0, 600.0);

        let placed = expanded.place(1.0, (1024, 1024));
        let adjusted = placed.adjusted_source_rect_for_scissor(scissor, viewport);

        // The shader formula: out.uv = source_rect.xy + base_uv * source_rect.zw
        // Verify at scissor edges:

        // At scissor top-left (100, 100): base_uv = (100/800, 100/600) = (0.125, 0.167)
        let base_uv_tl = (100.0 / 800.0, 100.0 / 600.0);
        let out_uv_tl = (
            adjusted[0] + base_uv_tl.0 * adjusted[2],
            adjusted[1] + base_uv_tl.1 * adjusted[3],
        );

        // At scissor bottom-right (300, 300): base_uv = (300/800, 300/600) = (0.375, 0.5)
        let base_uv_br = (300.0 / 800.0, 300.0 / 600.0);
        let out_uv_br = (
            adjusted[0] + base_uv_br.0 * adjusted[2],
            adjusted[1] + base_uv_br.1 * adjusted[3],
        );

        // Should map to composite UV rect
        let composite = placed.composite_uv_rect();

        // Top-left should map to composite origin
        assert!(
            (out_uv_tl.0 - composite[0]).abs() < 0.001,
            "TL x: {} != {}",
            out_uv_tl.0,
            composite[0]
        );
        assert!(
            (out_uv_tl.1 - composite[1]).abs() < 0.001,
            "TL y: {} != {}",
            out_uv_tl.1,
            composite[1]
        );

        // Bottom-right should map to composite origin + size
        assert!(
            (out_uv_br.0 - (composite[0] + composite[2])).abs() < 0.001,
            "BR x: {} != {}",
            out_uv_br.0,
            composite[0] + composite[2]
        );
        assert!(
            (out_uv_br.1 - (composite[1] + composite[3])).abs() < 0.001,
            "BR y: {} != {}",
            out_uv_br.1,
            composite[1] + composite[3]
        );
    }

    #[test]
    fn adjusted_source_rect_with_hidpi() {
        // Test with 2x scale factor (scissor in physical pixels, viewport in physical pixels)
        let rect = [100.0, 100.0, 200.0, 200.0]; // logical pixels
        let expanded = ExpandedRect::new(rect, 20.0, (800.0, 600.0)); // logical viewport

        // Scissor in physical pixels (2x scale)
        let scissor = [200.0, 200.0, 400.0, 400.0];
        let viewport = (1600.0, 1200.0); // physical viewport

        let placed = expanded.place(2.0, (2048, 2048));
        let adjusted = placed.adjusted_source_rect_for_scissor(scissor, viewport);

        // Verify at scissor edges (in physical coords)
        let base_uv_tl = (200.0 / 1600.0, 200.0 / 1200.0);
        let out_uv_tl = (
            adjusted[0] + base_uv_tl.0 * adjusted[2],
            adjusted[1] + base_uv_tl.1 * adjusted[3],
        );

        let base_uv_br = (600.0 / 1600.0, 600.0 / 1200.0);
        let out_uv_br = (
            adjusted[0] + base_uv_br.0 * adjusted[2],
            adjusted[1] + base_uv_br.1 * adjusted[3],
        );

        let composite = placed.composite_uv_rect();

        assert!(
            (out_uv_tl.0 - composite[0]).abs() < 0.001,
            "HiDPI TL x: {} != {}",
            out_uv_tl.0,
            composite[0]
        );
        assert!(
            (out_uv_tl.1 - composite[1]).abs() < 0.001,
            "HiDPI TL y: {} != {}",
            out_uv_tl.1,
            composite[1]
        );
        assert!(
            (out_uv_br.0 - (composite[0] + composite[2])).abs() < 0.001,
            "HiDPI BR x: {} != {}",
            out_uv_br.0,
            composite[0] + composite[2]
        );
        assert!(
            (out_uv_br.1 - (composite[1] + composite[3])).abs() < 0.001,
            "HiDPI BR y: {} != {}",
            out_uv_br.1,
            composite[1] + composite[3]
        );
    }

    // ========================================================================
    // Texture Array Pool Tests
    // ========================================================================

    #[test]
    fn round_to_bucket_basic() {
        assert_eq!(round_to_bucket(64), 64);
        assert_eq!(round_to_bucket(128), 128);
        assert_eq!(round_to_bucket(1), 64);
        assert_eq!(round_to_bucket(65), 128);
        assert_eq!(round_to_bucket(100), 128);
    }

    #[test]
    fn round_to_bucket_zero() {
        // Zero rounds to minimum bucket (64)
        assert_eq!(round_to_bucket(0), 64);
    }

    #[test]
    fn round_capacity_to_bucket_values() {
        // 1-4 -> 4
        assert_eq!(round_capacity_to_bucket(1), 4);
        assert_eq!(round_capacity_to_bucket(3), 4);
        assert_eq!(round_capacity_to_bucket(4), 4);

        // 5-8 -> 8
        assert_eq!(round_capacity_to_bucket(5), 8);
        assert_eq!(round_capacity_to_bucket(7), 8);
        assert_eq!(round_capacity_to_bucket(8), 8);

        // 9-16 -> 16
        assert_eq!(round_capacity_to_bucket(9), 16);
        assert_eq!(round_capacity_to_bucket(12), 16);
        assert_eq!(round_capacity_to_bucket(16), 16);

        // Beyond 16 still returns 16 (capped at MAX_REGIONS_LIMIT)
        assert_eq!(round_capacity_to_bucket(20), 16);
    }

    #[test]
    fn texture_array_pool_empty_initially() {
        let pool = TextureArrayPool::new(4);
        assert_eq!(pool.pair_count(), 0);
        assert_eq!(pool.bucket_count(), 0);
    }

    #[test]
    fn texture_array_pool_default_capacity() {
        let pool = TextureArrayPool::with_default_capacity();
        assert_eq!(pool.max_buckets, DEFAULT_MAX_BUCKETS);
    }

    #[test]
    fn texture_array_pool_lru_eviction() {
        let mut pool = TextureArrayPool::new(2);

        let key = |size: u32| ArrayPoolKey {
            width: size,
            height: size,
            format: wgpu::TextureFormat::Bgra8Unorm,
            capacity: 4,
            mip_levels: 1,
        };
        let (key1, key2, key3) = (key(64), key(128), key(192));

        pool.touch_bucket(key1);
        pool.touch_bucket(key2);
        assert_eq!(pool.lru_order.len(), 2);

        // Adding third should evict oldest (key1)
        pool.touch_bucket(key3);
        assert_eq!(pool.lru_order.len(), 2);
        assert!(!pool.lru_order.contains(&key1));
        assert!(pool.lru_order.contains(&key2));
        assert!(pool.lru_order.contains(&key3));
    }

    #[test]
    fn texture_array_pool_clear() {
        let mut pool = TextureArrayPool::new(4);

        for (size, capacity) in [(64, 4), (128, 8)] {
            pool.touch_bucket(ArrayPoolKey {
                width: size,
                height: size,
                format: wgpu::TextureFormat::Bgra8Unorm,
                capacity,
                mip_levels: 1,
            });
        }
        assert_eq!(pool.lru_order.len(), 2);

        pool.clear();
        assert_eq!(pool.pair_count(), 0);
        assert_eq!(pool.bucket_count(), 0);
        assert_eq!(pool.lru_order.len(), 0);
    }

    #[test]
    fn constants_match_expected() {
        assert_eq!(BUCKET_SIZE, 64);
        assert_eq!(DEFAULT_MAX_BUCKETS, 4);
        assert_eq!(DEFAULT_MAX_REGIONS, 8);
        assert_eq!(MAX_REGIONS_LIMIT, 16);
    }

    // ========================================================================
    // PooledDimensions Tests
    // ========================================================================

    #[test]
    fn pooled_dimensions_uv_scale_no_bucketing() {
        let dims = PooledDimensions {
            requested_width: 64,
            actual_width: 64,
            requested_height: 128,
            actual_height: 128,
            requested_capacity: 4,
            actual_capacity: 4,
        };

        let (scale_x, scale_y) = dims.uv_scale();
        assert!((scale_x - 1.0).abs() < 0.001);
        assert!((scale_y - 1.0).abs() < 0.001);
        assert!(!dims.was_bucketed());
        assert!(!dims.dimensions_bucketed());
    }

    #[test]
    fn pooled_dimensions_uv_scale_with_bucketing() {
        let dims = PooledDimensions {
            requested_width: 100,
            actual_width: 128,
            requested_height: 75,
            actual_height: 128,
            requested_capacity: 6,
            actual_capacity: 8,
        };

        let (scale_x, scale_y) = dims.uv_scale();
        assert!((scale_x - (100.0 / 128.0)).abs() < 0.001);
        assert!((scale_y - (75.0 / 128.0)).abs() < 0.001);
        assert!(dims.was_bucketed());
        assert!(dims.dimensions_bucketed());
    }

    #[test]
    fn pooled_dimensions_capacity_only_bucketed() {
        let dims = PooledDimensions {
            requested_width: 128,
            actual_width: 128,
            requested_height: 256,
            actual_height: 256,
            requested_capacity: 5,
            actual_capacity: 8,
        };

        assert!(dims.was_bucketed());
        assert!(!dims.dimensions_bucketed());
    }

    #[test]
    fn pooled_dimensions_wasted_pixels() {
        let dims = PooledDimensions {
            requested_width: 100,
            actual_width: 128,
            requested_height: 100,
            actual_height: 128,
            requested_capacity: 4,
            actual_capacity: 4,
        };

        // Actual: 128*128 = 16384, Requested: 100*100 = 10000
        // Wasted: 16384 - 10000 = 6384
        assert_eq!(dims.wasted_pixels(), 6384);
    }

    #[test]
    fn pooled_dimensions_wasted_pixels_no_waste() {
        let dims = PooledDimensions {
            requested_width: 128,
            actual_width: 128,
            requested_height: 128,
            actual_height: 128,
            requested_capacity: 4,
            actual_capacity: 4,
        };

        assert_eq!(dims.wasted_pixels(), 0);
    }

    #[test]
    fn pooled_dimensions_bucket_size() {
        assert_eq!(PooledDimensions::bucket_size(), 64);
    }

    #[test]
    fn pooled_dimensions_zero_actual_handled() {
        // Edge case: zero actual dimensions should not panic
        let dims = PooledDimensions {
            requested_width: 100,
            actual_width: 0,
            requested_height: 100,
            actual_height: 0,
            requested_capacity: 4,
            actual_capacity: 4,
        };

        // Should use max(1) to avoid division by zero
        let (scale_x, scale_y) = dims.uv_scale();
        assert_eq!(scale_x, 100.0);
        assert_eq!(scale_y, 100.0);
    }
}
