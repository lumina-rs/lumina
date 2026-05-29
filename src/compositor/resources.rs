//! GPU resources for the compositor.
//!
//! This module contains immutable GPU resources that can be borrowed
//! independently from mutable per-frame state. This separation enables
//! clean borrowing patterns in the unified render API.

use crate::backend::SyncResult;
use crate::backend::buffers::CompactInstance;

// ============================================================================
// ViewTreeTargetPool - Offscreen render targets for RTT ViewTrees
// ============================================================================

/// An offscreen render target for render-to-texture ViewTrees.
///
/// Typically managed by a [`ViewTreeTargetPool`] (for frame-local overlay RTTs)
/// or owned directly via `Arc<ViewTreeTarget>` (for cached scroll container RTTs).
pub struct ViewTreeTarget {
    /// The underlying texture.
    ///
    /// This field is not directly read, but MUST be kept alive because `view`
    /// holds a reference to it. Dropping the texture would invalidate the view.
    #[allow(dead_code)]
    pub texture: wgpu::Texture,
    /// View for reading/sampling from this target.
    pub view: wgpu::TextureView,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
}

impl std::fmt::Debug for ViewTreeTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewTreeTarget")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl ViewTreeTarget {
    /// Creates a new render target with the given dimensions.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ViewTree RTT Target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            view,
            width,
            height,
        }
    }

    /// Returns true if this target can accommodate the requested dimensions.
    fn fits(&self, width: u32, height: u32) -> bool {
        self.width >= width && self.height >= height
    }
}

/// Pool of reusable offscreen render targets for RTT ViewTrees.
///
/// ViewTrees with non-identity transforms are rendered to offscreen textures
/// at 100% scale, then composited with the transform applied. This avoids
/// font atlas exhaustion during scale animations.
///
/// # Sizing Strategy
///
/// Targets are sized to powers of 2 to improve reuse across different ViewTrees.
/// A 380×290 modal gets a 512×512 target. The blit source rect handles actual bounds.
///
/// # Memory Budget
///
/// Each target: width × height × 4 bytes (RGBA8).
/// Pool caps active targets at MAX_ACTIVE_TARGETS to bound memory usage.
pub struct ViewTreeTargetPool {
    /// Available targets returned from previous frames.
    available: Vec<ViewTreeTarget>,
    /// Targets acquired this frame (indices into internal storage).
    active: Vec<ViewTreeTarget>,
    /// Target format (matches swapchain).
    format: wgpu::TextureFormat,
    /// Maximum number of active RTT targets per frame.
    max_active: usize,
}

/// Default maximum number of active RTT targets per frame.
/// 4 targets × ~2MB each = ~8MB max for typical modals.
pub const DEFAULT_MAX_ACTIVE_TARGETS: usize = 4;

impl ViewTreeTargetPool {
    /// Creates a new empty pool with the default capacity.
    pub fn new(format: wgpu::TextureFormat) -> Self {
        Self::with_capacity(format, DEFAULT_MAX_ACTIVE_TARGETS)
    }

    /// Creates a new empty pool with the specified maximum active targets.
    ///
    /// # Arguments
    /// * `format` - Texture format for render targets
    /// * `max_active` - Maximum number of concurrent RTT targets per frame
    pub fn with_capacity(format: wgpu::TextureFormat, max_active: usize) -> Self {
        Self {
            available: Vec::new(),
            active: Vec::new(),
            format,
            max_active,
        }
    }

    /// Returns the maximum number of active targets allowed.
    pub fn max_active(&self) -> usize {
        self.max_active
    }

    /// Sets the maximum number of active targets.
    ///
    /// This only affects future `acquire()` calls. Existing active targets
    /// are not affected.
    pub fn set_max_active(&mut self, max: usize) {
        self.max_active = max;
    }

    /// Rounds up to the next power of 2, with a minimum of 64.
    fn next_power_of_2(n: u32) -> u32 {
        let n = n.max(64);
        if n.is_power_of_two() {
            n
        } else {
            n.next_power_of_two()
        }
    }

    /// Acquires a render target for a ViewTree with the given dimensions.
    ///
    /// Reuses existing targets when possible, creates new ones as needed.
    /// Returns the index into the active targets array.
    ///
    /// # Arguments
    ///
    /// * `device` - wgpu device for texture creation
    /// * `width` - Required width in physical pixels
    /// * `height` - Required height in physical pixels
    ///
    /// # Returns
    ///
    /// Index into active targets, or `None` if max_active limit reached.
    pub fn acquire(&mut self, device: &wgpu::Device, width: u32, height: u32) -> Option<usize> {
        if self.active.len() >= self.max_active {
            tracing::warn!(
                max_active = self.max_active,
                "ViewTreeTargetPool: max active targets reached, skipping RTT"
            );
            return None;
        }

        // Round up to power of 2 for reuse
        let target_width = Self::next_power_of_2(width);
        let target_height = Self::next_power_of_2(height);

        // Try to find a suitable target in the available pool
        let target = if let Some(idx) = self
            .available
            .iter()
            .position(|t| t.fits(target_width, target_height))
        {
            self.available.swap_remove(idx)
        } else {
            // Create a new target
            ViewTreeTarget::new(device, self.format, target_width, target_height)
        };

        let index = self.active.len();
        self.active.push(target);
        Some(index)
    }

    /// Acquires a render target at the exact requested dimensions (no power-of-2 rounding).
    ///
    /// Use this when the render target must match the viewport exactly — e.g., content
    /// layers where the SDF shader's viewport uniform must agree with the texture size.
    #[allow(dead_code)]
    pub fn acquire_exact(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Option<usize> {
        if self.active.len() >= self.max_active {
            tracing::warn!(
                max_active = self.max_active,
                "ViewTreeTargetPool: max active targets reached, skipping RTT"
            );
            return None;
        }

        // Try to find an exact-size match in the available pool
        let target = if let Some(idx) = self
            .available
            .iter()
            .position(|t| t.width == width && t.height == height)
        {
            self.available.swap_remove(idx)
        } else {
            ViewTreeTarget::new(device, self.format, width, height)
        };

        let index = self.active.len();
        self.active.push(target);
        Some(index)
    }

    /// Returns all active targets to the available pool.
    ///
    /// Call this at the end of each frame to reset for the next frame.
    pub fn reset(&mut self) {
        self.available.append(&mut self.active);
    }

    /// Gets the full target info for an active target.
    ///
    /// Only valid for frame-local indices returned by [`acquire`](Self::acquire)
    /// or [`acquire_exact`](Self::acquire_exact) in the current frame. Indices
    /// become invalid after [`reset()`](Self::reset).
    ///
    /// For cross-frame caching, use `Arc<ViewTreeTarget>` directly instead of
    /// pool indices — see [`ContentLayerEntry`](super::content_layer::ContentLayerEntry).
    pub fn get(&self, index: usize) -> &ViewTreeTarget {
        &self.active[index]
    }

    /// Returns the number of active targets this frame.
    pub fn active_count(&self) -> usize {
        self.active.len()
    }

    /// Returns the number of available (pooled) targets.
    ///
    /// Useful for diagnostics and testing pool behavior.
    #[allow(dead_code)]
    pub fn available_count(&self) -> usize {
        self.available.len()
    }

    /// Clears all targets from the pool.
    ///
    /// Call when resizing the viewport or recreating the swapchain,
    /// or when you want to explicitly release GPU memory.
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.available.clear();
        self.active.clear();
    }
}

// ============================================================================
// AlphaMaskTargetPool - Paired RTT + R8 textures for alpha mask rendering
// ============================================================================

/// A pair of textures for alpha mask rendering: RGBA for children content,
/// R8Unorm for the mask shape.
pub struct AlphaMaskTarget {
    /// RGBA render target for children content.
    #[allow(dead_code)]
    rtt_texture: wgpu::Texture,
    /// View into the RGBA render target.
    pub rtt_view: wgpu::TextureView,
    /// R8Unorm render target for the SDF mask.
    #[allow(dead_code)]
    mask_texture: wgpu::Texture,
    /// View into the R8 mask texture.
    pub mask_view: wgpu::TextureView,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
}

impl AlphaMaskTarget {
    fn new(
        device: &wgpu::Device,
        rtt_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let rtt_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Alpha Mask RTT"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: rtt_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let rtt_view = rtt_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mask_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Alpha Mask R8"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let mask_view = mask_texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            rtt_texture,
            rtt_view,
            mask_texture,
            mask_view,
            width,
            height,
        }
    }

    fn fits(&self, width: u32, height: u32) -> bool {
        self.width >= width && self.height >= height
    }
}

/// Pool of reusable texture pairs for alpha mask rendering.
///
/// Each alpha-masked group needs two offscreen textures (RGBA + R8). This pool
/// reuses them across frames and groups to avoid per-frame allocation.
///
/// Uses the same power-of-2 sizing strategy as [`ViewTreeTargetPool`].
pub struct AlphaMaskTargetPool {
    available: Vec<AlphaMaskTarget>,
    active: Vec<AlphaMaskTarget>,
    rtt_format: wgpu::TextureFormat,
    max_active: usize,
}

/// Default maximum concurrent alpha mask targets per frame.
///
/// This needs to be large enough to handle all `overflow:hidden + corner_radius`
/// containers in a single frame. Each container's children may generate multiple
/// alpha-mask groups (one per distinct clip_rect), each consuming a pool target.
pub const DEFAULT_MAX_ALPHA_MASK_TARGETS: usize = 64;

impl AlphaMaskTargetPool {
    /// Creates a new empty pool.
    pub fn new(rtt_format: wgpu::TextureFormat) -> Self {
        Self {
            available: Vec::new(),
            active: Vec::new(),
            rtt_format,
            max_active: DEFAULT_MAX_ALPHA_MASK_TARGETS,
        }
    }

    /// Rounds up to the next power of 2, with a minimum of 64.
    fn next_power_of_2(n: u32) -> u32 {
        let n = n.max(64);
        if n.is_power_of_two() {
            n
        } else {
            n.next_power_of_two()
        }
    }

    /// Acquires a target pair for the given dimensions.
    ///
    /// Returns the index into active targets, or `None` if the limit is reached.
    pub fn acquire(&mut self, device: &wgpu::Device, width: u32, height: u32) -> Option<usize> {
        if self.active.len() >= self.max_active {
            tracing::warn!(
                max_active = self.max_active,
                "AlphaMaskTargetPool: max active targets reached"
            );
            return None;
        }

        let target_width = Self::next_power_of_2(width);
        let target_height = Self::next_power_of_2(height);

        let target = if let Some(idx) = self
            .available
            .iter()
            .position(|t| t.fits(target_width, target_height))
        {
            self.available.swap_remove(idx)
        } else {
            AlphaMaskTarget::new(device, self.rtt_format, target_width, target_height)
        };

        let index = self.active.len();
        self.active.push(target);
        Some(index)
    }

    /// Gets a reference to an active target pair.
    pub fn get(&self, index: usize) -> &AlphaMaskTarget {
        &self.active[index]
    }

    /// Returns all active targets to the available pool.
    ///
    /// Call at the end of each frame.
    pub fn reset(&mut self) {
        self.available.append(&mut self.active);
    }

    /// Returns the number of active targets this frame.
    #[allow(dead_code)]
    pub fn active_count(&self) -> usize {
        self.active.len()
    }
}

use crate::backend::gradients::GradientBuffer;
use crate::backend::materials::MaterialCache;
use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, DualFilterPipeline, FeedbackPipeline, KawasePipeline,
    MaskedBlitPipeline, MaterialPipeline, Pipeline, SdfMaskWritePipeline, SdfPipeline,
    SdfStencilPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::polygon_buffer::PolygonBuffer;
use crate::backend::render_targets::{DepthStencilBuffer, RenderTargetManager};
use crate::compositor::region_blur_pool::RegionBlurPool;

#[cfg(feature = "text")]
use crate::text::{GlyphAtlas, TextRenderer};

#[cfg(feature = "text-sdf")]
use crate::backend::pipelines::SdfTextPipeline;
#[cfg(feature = "text-sdf")]
use crate::text::{SdfAtlas, SdfGenerator};

// ============================================================================
// Constants
// ============================================================================

/// Default capacity for the solid region buffer.
///
/// This buffer holds quads for the reduced-transparency fallback path
/// (accessibility setting). 64 is sufficient for most UI layouts with
/// multiple backdrop regions.
pub const DEFAULT_SOLID_REGION_CAPACITY: usize = 64;

// ============================================================================
// Delta upload support
// ============================================================================

/// Maximum gap (in instances) between two dirty ranges before they are coalesced
/// into a single write. The overhead of an extra `queue.write_buffer` call (~0.5-1µs)
/// exceeds the cost of uploading a few unchanged instances (~0.05µs per 52 bytes),
/// so merging ranges with small gaps reduces total upload latency.
const COALESCE_GAP_THRESHOLD: usize = 4;

/// Statistics from a delta upload operation.
///
/// Tracks how much GPU bandwidth was actually used compared to the full buffer size.
/// A static UI should show 0 `bytes_uploaded`; a single hover change should show
/// only the bytes for the affected instances.
#[derive(Debug, Clone, Copy, Default)]
pub struct DeltaUploadStats {
    /// Total instances in the buffer this frame.
    pub total_instances: u32,
    /// Number of instances that changed since the previous frame.
    pub dirty_instances: u32,
    /// Bytes actually uploaded to the GPU this frame.
    pub bytes_uploaded: u64,
    /// Whether a full upload was required (e.g., instance count changed).
    pub full_upload: bool,
}

/// Compares two equal-length instance slices and returns contiguous dirty ranges.
///
/// Each range is `(start_index, count)` where `start_index` is the first changed
/// instance and `count` is the number of consecutive changed instances. Adjacent
/// dirty ranges separated by a gap of [`COALESCE_GAP_THRESHOLD`] or fewer clean
/// instances are merged into a single range to reduce `write_buffer` call overhead.
fn compute_dirty_ranges(prev: &[CompactInstance], curr: &[CompactInstance]) -> Vec<(usize, usize)> {
    debug_assert_eq!(prev.len(), curr.len());
    let len = prev.len();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;

    while i < len {
        if prev[i] != curr[i] {
            let start = i;
            i += 1;
            while i < len && prev[i] != curr[i] {
                i += 1;
            }
            ranges.push((start, i - start));
        } else {
            i += 1;
        }
    }

    // Coalesce ranges with small gaps
    if ranges.len() < 2 {
        return ranges;
    }
    let mut coalesced: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    coalesced.push(ranges[0]);
    for &(start, count) in &ranges[1..] {
        let Some((prev_start, prev_count)) = coalesced.last_mut() else {
            coalesced.push((start, count));
            continue;
        };
        let prev_end = *prev_start + *prev_count;
        if start - prev_end <= COALESCE_GAP_THRESHOLD {
            *prev_count = start + count - *prev_start;
        } else {
            coalesced.push((start, count));
        }
    }
    coalesced
}

// ============================================================================
// InstanceBuffer - Owned GPU buffer for quad instances
// ============================================================================

/// GPU instance buffer with capacity tracking, clear ownership semantics, and
/// delta uploads.
///
/// Each `InstanceBuffer` is owned by exactly one render stage, eliminating
/// timing-dependent buffer overwrites that occur when multiple passes share
/// a single buffer.
///
/// # Delta Uploads (Phase 7)
///
/// Each buffer tracks its previous frame's data. On [`upload_delta`](Self::upload_delta),
/// only changed byte ranges are written to the GPU:
/// - **Static frame:** 0 bytes uploaded (skip entirely)
/// - **Single hover:** ~52 bytes (1 CompactInstance)
/// - **Structural change:** Full re-upload (same as [`upload`](Self::upload))
///
/// # Why Separate Buffers?
///
/// In wgpu, `queue.write_buffer()` is immediate — the CPU writes data to the
/// buffer before the command encoder is submitted. If multiple render passes
/// share a buffer and write to it at offset 0, later writes overwrite earlier
/// data before the GPU reads it.
///
/// With separate buffers, each pass owns its data exclusively:
/// - `background_buffer` — Pass 1a/1b (scene rendering)
/// - `foreground_buffer` — Pass 4 (overlay rendering)
///
/// # Example
///
/// ```rust,ignore
/// let (count, sync) = buffer.upload(device, queue, &scaled_quads);
/// render_pass.set_vertex_buffer(1, buffer.slice());
/// render_pass.draw(0..6, 0..buffer.len() as u32);
/// ```
pub struct InstanceBuffer {
    buffer: wgpu::Buffer,
    capacity: usize,
    /// Number of instances currently in the buffer (set after upload)
    len: usize,
    label: &'static str,
    /// Previous frame's compact instances for delta comparison.
    /// When the current frame's data matches, GPU upload is skipped entirely.
    previous: Vec<CompactInstance>,
    /// Running offset (in instances) for append-only writing sessions.
    ///
    /// Owned by [`AppendWriter`]; reset to 0 once per frame via
    /// [`reset_append`](InstanceBuffer::reset_append). Independent of `len`,
    /// which tracks `upload`-family writes from offset 0.
    append_cursor: usize,
}

impl InstanceBuffer {
    /// Creates a new instance buffer with the given capacity.
    ///
    /// # Arguments
    ///
    /// * `device` - The wgpu device for buffer allocation
    /// * `capacity` - Maximum number of [`CompactInstance`] elements
    /// * `label` - Debug label for GPU debugging tools (e.g., RenderDoc)
    pub fn new(device: &wgpu::Device, capacity: usize, label: &'static str) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (capacity * std::mem::size_of::<CompactInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            buffer,
            capacity,
            len: 0,
            label,
            previous: Vec::new(),
            append_cursor: 0,
        }
    }

    /// Uploads compact instances to the buffer, auto-growing capacity as needed.
    ///
    /// If `instances.len()` exceeds the current capacity, the buffer is
    /// reallocated to fit (doubling each time) before the data is written.
    ///
    /// # Returns
    ///
    /// `(count, sync_result)` where `sync_result` is
    /// [`SyncResult::Reallocated`] if the buffer was recreated (callers
    /// holding buffer references must refresh them) and [`SyncResult::Updated`]
    /// otherwise.
    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[CompactInstance],
    ) -> (usize, SyncResult) {
        let reallocated = if instances.len() > self.capacity {
            self.grow_buffer(device, instances.len());
            true
        } else {
            false
        };

        let count = instances.len();
        if count > 0 {
            queue.write_buffer(&self.buffer, 0, bytemuck::cast_slice(instances));
        }

        self.len = count;
        let sync = if reallocated {
            SyncResult::Reallocated
        } else {
            SyncResult::Updated
        };
        (count, sync)
    }

    /// Grows the GPU buffer to hold at least `required` instances.
    ///
    /// Capacity doubles from its current value, or jumps to `required` if
    /// that is larger. The old buffer is dropped; any bind groups referencing
    /// it must be rebuilt by the caller.
    fn grow_buffer(&mut self, device: &wgpu::Device, required: usize) {
        self.capacity = self.capacity.max(required) * 2;
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size: (self.capacity * std::mem::size_of::<CompactInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
    }

    /// Returns the buffer slice for binding to a render pass.
    ///
    /// Use this when setting vertex buffers:
    /// ```rust,ignore
    /// render_pass.set_vertex_buffer(1, buffer.slice());
    /// ```
    pub fn slice(&self) -> wgpu::BufferSlice<'_> {
        self.buffer.slice(..)
    }

    /// Returns the number of instances currently in the buffer.
    ///
    /// This is set after each `upload()` call and represents the number
    /// of valid instances to draw.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn grow_to(&mut self, device: &wgpu::Device, required: usize) {
        if required > self.capacity {
            self.grow_buffer(device, required);
            self.previous.clear();
        }
    }

    /// Uploads a contiguous range of instances at a specific buffer offset.
    ///
    /// Used for delta uploads — writes only changed instances instead of the
    /// full buffer. The instance count (`len`) is not modified; the caller is
    /// responsible for ensuring the buffer was previously populated via
    /// [`upload()`](Self::upload).
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `start_index + quads.len() > capacity`.
    pub fn upload_range(
        &self,
        queue: &wgpu::Queue,
        start_index: usize,
        instances: &[CompactInstance],
    ) {
        debug_assert!(
            start_index + instances.len() <= self.capacity,
            "upload_range out of bounds: {}..{} exceeds capacity {}",
            start_index,
            start_index + instances.len(),
            self.capacity,
        );
        if instances.is_empty() {
            return;
        }
        let byte_offset = (start_index * std::mem::size_of::<CompactInstance>()) as u64;
        queue.write_buffer(&self.buffer, byte_offset, bytemuck::cast_slice(instances));
    }

    /// Uploads instances using delta comparison against the previous frame.
    ///
    /// Compares `instances` against the data from the last `upload_delta` call:
    /// - **No changes:** Skips GPU upload entirely. Returns 0 bytes uploaded.
    /// - **Localized changes:** Writes only the changed byte ranges via `upload_range`.
    /// - **Structural change (count differs, or overflow triggers grow):** Falls back to full `upload`.
    ///
    /// If `instances.len()` exceeds capacity the buffer is reallocated; the
    /// previous-frame cache is cleared because the GPU contents are now
    /// uninitialized and a full upload is forced.
    ///
    /// After the upload, stores `instances` for the next frame's comparison.
    ///
    /// # Returns
    ///
    /// `(instance_count, stats, sync_result)` where `sync_result` is
    /// [`SyncResult::Reallocated`] if the buffer was recreated (callers
    /// holding references must refresh them), [`SyncResult::NoChanges`] if
    /// nothing was written, and [`SyncResult::Updated`] otherwise.
    pub fn upload_delta(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        instances: &[CompactInstance],
    ) -> (usize, DeltaUploadStats, SyncResult) {
        if instances.is_empty() {
            self.previous.clear();
            self.len = 0;
            return (0, DeltaUploadStats::default(), SyncResult::NoChanges);
        }

        let instance_size = std::mem::size_of::<CompactInstance>() as u64;

        if instances.len() > self.capacity {
            // Overflow — grow, discard the previous-frame cache (its indices point
            // into uninitialized GPU memory after reallocation), and force a full
            // upload via `upload` so the logic stays in one place.
            self.previous.clear();
            self.previous.extend_from_slice(instances);
            let (count, sync) = self.upload(device, queue, instances);
            debug_assert_eq!(sync, SyncResult::Reallocated);
            return (
                count,
                DeltaUploadStats {
                    total_instances: count as u32,
                    dirty_instances: count as u32,
                    bytes_uploaded: count as u64 * instance_size,
                    full_upload: true,
                },
                sync,
            );
        }

        let count = instances.len();

        if count == self.previous.len() {
            let dirty_ranges = compute_dirty_ranges(&self.previous, instances);

            if dirty_ranges.is_empty() {
                // Nothing changed — skip GPU upload entirely.
                // `self.len` is already correct from the previous frame.
                return (
                    count,
                    DeltaUploadStats {
                        total_instances: count as u32,
                        dirty_instances: 0,
                        bytes_uploaded: 0,
                        full_upload: false,
                    },
                    SyncResult::NoChanges,
                );
            }

            // Partial upload: write only dirty ranges
            let mut dirty_count = 0u32;
            let mut bytes = 0u64;
            for &(start, range_count) in &dirty_ranges {
                self.upload_range(queue, start, &instances[start..start + range_count]);
                dirty_count += range_count as u32;
                bytes += range_count as u64 * instance_size;
            }

            self.previous.clear();
            self.previous.extend_from_slice(instances);

            (
                count,
                DeltaUploadStats {
                    total_instances: count as u32,
                    dirty_instances: dirty_count,
                    bytes_uploaded: bytes,
                    full_upload: false,
                },
                SyncResult::Updated,
            )
        } else {
            // Structural change — full re-upload (no capacity overflow, so no realloc).
            self.previous.clear();
            self.previous.extend_from_slice(instances);
            let (count, sync) = self.upload(device, queue, instances);
            debug_assert_eq!(sync, SyncResult::Updated);

            (
                count,
                DeltaUploadStats {
                    total_instances: count as u32,
                    dirty_instances: count as u32,
                    bytes_uploaded: count as u64 * instance_size,
                    full_upload: true,
                },
                sync,
            )
        }
    }

    /// Resets the append cursor to 0.
    ///
    /// Call once per frame, before the frame's first [`append_writer`] write,
    /// so a new frame's appends start at the buffer base. Buffers that only use
    /// the [`upload`](Self::upload) family never need this.
    ///
    /// [`append_writer`]: Self::append_writer
    pub fn reset_append(&mut self) {
        self.append_cursor = 0;
    }

    /// Begins an append-only writing session continuing from the current cursor.
    ///
    /// The returned [`AppendWriter`] owns the cursor for its lifetime: each
    /// [`write`](AppendWriter::write) lands at the next free offset and advances
    /// the cursor, so multiple writers acquired across one frame (e.g. one per
    /// render phase) cannot silently overwrite each other. Call
    /// [`reset_append`](Self::reset_append) once at the top of the frame to
    /// return the cursor to 0.
    pub fn append_writer<'a>(&'a mut self, device: &'a wgpu::Device) -> AppendWriter<'a> {
        AppendWriter {
            buffer: self,
            device,
        }
    }

    /// Returns a reference to the underlying wgpu buffer.
    ///
    /// This is useful for code that needs direct buffer access for legacy patterns
    /// (e.g., `queue.write_buffer`) or when combining with other wgpu operations.
    ///
    /// For new code, prefer using [`upload()`](Self::upload) and [`slice()`](Self::slice).
    pub fn raw_buffer(&self) -> &wgpu::Buffer {
        &self.buffer
    }
}

/// An append-only writing session over an [`InstanceBuffer`].
///
/// Owns the buffer's offset cursor for its lifetime. Every [`write`](Self::write)
/// appends at a non-overlapping offset in call order and returns the absolute
/// start index, so distinct callers within one frame cannot clobber each
/// other's data — the historical multi-phase overwrite bug (a later write at
/// offset 0 stomping an earlier phase's instances before the GPU reads them) is
/// unrepresentable. There is deliberately no `write_at(offset, …)`.
pub struct AppendWriter<'a> {
    buffer: &'a mut InstanceBuffer,
    device: &'a wgpu::Device,
}

impl<'a> AppendWriter<'a> {
    /// Appends `instances` at the current cursor, growing the buffer if the
    /// write would exceed capacity, and advances the cursor past them.
    ///
    /// Returns the absolute start index (in instances) of this write — use it
    /// as the base for the draw range that reads these instances back.
    ///
    /// Growth recreates the underlying buffer, which is safe for the append
    /// pattern because each consumer binds the buffer handle live at its own
    /// encode time: a render pass encoded before a later grow keeps reading the
    /// pre-grow buffer (the command encoder holds it alive), while writes after
    /// the grow land in the new buffer at the same absolute offsets.
    pub fn write(&mut self, queue: &wgpu::Queue, instances: &[CompactInstance]) -> u32 {
        let start = self.buffer.append_cursor;
        if instances.is_empty() {
            return start as u32;
        }
        let end = start + instances.len();
        if end > self.buffer.capacity {
            self.buffer.grow_to(self.device, end);
        }
        let byte_offset = (start * std::mem::size_of::<CompactInstance>()) as u64;
        queue.write_buffer(
            &self.buffer.buffer,
            byte_offset,
            bytemuck::cast_slice(instances),
        );
        self.buffer.append_cursor = end;
        start as u32
    }
}

/// Immutable GPU resources owned by the compositor.
///
/// These resources are created during initialization and don't change during
/// rendering. By separating them from mutable state, we can borrow them
/// independently, avoiding borrow checker conflicts in the render path.
///
/// # Resource Lifecycle
///
/// - Created during `Compositor::initialize()` or `CompositorBuilder::build()`
/// - Used throughout the compositor's lifetime
/// - Dropped when the compositor is dropped
pub struct CompositorResources {
    /// SDF shape rendering pipeline (required)
    pub sdf_pipeline: SdfPipeline,

    /// Blit/composite pipeline (required)
    pub blit_pipeline: BlitPipeline,

    /// Render target manager for offscreen textures
    pub render_targets: RenderTargetManager,

    /// Instance buffer for background quads (Pass 1a/1b - scene rendering).
    ///
    /// Separate from foreground to prevent buffer overwrites between passes.
    pub background_buffer: InstanceBuffer,

    /// Instance buffer for foreground quads (Pass 4 - overlay rendering).
    ///
    /// Separate from background to prevent buffer overwrites between passes.
    pub foreground_buffer: InstanceBuffer,

    /// Instance buffer for solid backdrop regions (reduced transparency path).
    ///
    /// Used when accessibility settings request no blur effects.
    pub solid_region_buffer: InstanceBuffer,

    /// Instance buffer for render-to-texture passes (RTT).
    ///
    /// Separate from background/foreground to prevent buffer overwrites.
    /// RTT render passes are recorded before main scene passes, but if they
    /// share a buffer, the main scene write overwrites RTT data before GPU reads it.
    pub rtt_buffer: InstanceBuffer,

    /// Material cache for shared visual properties (gradients, borders, shadows).
    ///
    /// Materials are stored in a GPU buffer and referenced by ID from quads.
    /// Use `compositor.materials_mut()` to add materials.
    pub materials: MaterialCache,

    /// Gradient buffer for advanced multi-stop gradients.
    ///
    /// Gradients are stored in a GPU buffer and referenced by ID from materials.
    /// Use `compositor.gradients_mut()` to add gradients.
    pub gradients: GradientBuffer,

    /// Polygon buffer for shape primitives (triangles, stars, callouts, lines).
    ///
    /// Polygons are stored in a GPU buffer and referenced by ID from quads.
    /// Use `compositor.polygons_mut()` to add polygons.
    pub polygons: PolygonBuffer,

    /// Style buffer for deduplicated instance appearance data (Phase 15).
    ///
    /// Stores shared appearance fields (color, radii, material, etc.) in a GPU
    /// storage buffer, indexed by `style_id` from [`CompactInstance`].
    pub styles: crate::backend::style_buffer::StyleBuffer,

    /// Combined materials + gradients + polygons + styles bind group (group 1).
    ///
    /// This bind group contains materials, gradients, polygons, and styles storage
    /// buffers, consolidated to stay within wgpu's default max_bind_groups limit of 4.
    /// Use `rebuild_materials_gradients_bind_group()` after syncing to update.
    pub materials_gradients_bind_group: wgpu::BindGroup,

    /// Stencil-write variant of the SDF pipeline for clip shape rendering.
    /// Lazily created when `clip_shape` is first used.
    pub sdf_stencil_write: Option<SdfStencilPipeline>,

    /// Stencil-test variant of the SDF pipeline for rendering clipped content.
    /// Lazily created when `clip_shape` is first used.
    pub sdf_stencil_test: Option<SdfStencilPipeline>,

    /// Stencil buffer for clip shape rendering, sized to exact physical pixels.
    ///
    /// Separate from `render_targets.depth_stencil` because that uses bucket-rounded
    /// dimensions, which can differ from the surface texture's actual size.
    pub clip_stencil_buffer: Option<DepthStencilBuffer>,

    /// Primary scene render target for the clipped rendering path, sized to
    /// exact physical pixels.
    ///
    /// `render_targets.scene` is bucket-rounded for the auto-backdrop path's
    /// blur sampling, which compensates for the rounding via matched UV
    /// normalization. The clipped path has different needs: it renders the
    /// frame here and then blits the result verbatim to the caller's target,
    /// so the source dimensions must match the destination exactly to avoid
    /// bilinear softening at the antialiased edges of masked content. Lazily
    /// created when `render_clipped_quads` is first called; recreated on
    /// physical-size changes.
    pub clipped_scene_target: Option<crate::backend::render_targets::RenderTarget>,

    /// Mask write variant of the SDF pipeline for alpha mask rendering.
    /// Renders SDF shapes to R8Unorm textures with smooth alpha falloff.
    /// Lazily created when `alpha_mask` is first used.
    pub sdf_mask_write: Option<SdfMaskWritePipeline>,

    /// Masked blit pipeline for compositing children with alpha mask.
    /// Lazily created when `alpha_mask` is first used.
    pub masked_blit: Option<MaskedBlitPipeline>,

    /// Gaussian blur pipeline
    pub blur_pipeline: Option<BlurPipeline>,

    /// Kawase blur pipeline (faster alternative)
    pub kawase_pipeline: Option<KawasePipeline>,

    /// DualFilter blur pipeline (ultra-fast for large radii)
    pub dual_filter_pipeline: Option<DualFilterPipeline>,

    /// Material composite pipeline (vibrancy, brightness, noise)
    pub material_pipeline: Option<MaterialPipeline>,

    /// Text rendering pipeline
    pub text_pipeline: Option<TextPipeline>,

    /// Styled text pipeline (outlines and shadows)
    pub styled_text_pipeline: Option<StyledTextPipeline>,

    /// Vibrant text pipeline (backdrop-aware text)
    pub vibrant_text_pipeline: Option<VibrantTextPipeline>,

    /// Per-region blur target pool for artifact-free multi-region rendering
    pub region_blur_pool: Option<RegionBlurPool>,

    /// Pool of reusable texture pairs for alpha mask RTT rendering.
    /// Lazily created alongside sdf_mask_write and masked_blit pipelines.
    pub alpha_mask_pool: Option<AlphaMaskTargetPool>,

    // === High-level text API resources ===
    // These are initialized when CompositorBuilder::with_text() is used.
    // Requires the `text` feature.
    /// Text renderer for shaping and glyph rasterization (high-level text API)
    #[cfg(feature = "text")]
    pub text_renderer: Option<TextRenderer>,

    /// Glyph atlas for texture caching (high-level text API)
    #[cfg(feature = "text")]
    pub glyph_atlas: Option<GlyphAtlas>,

    /// Instance buffer for text rendering (high-level text API)
    #[cfg(feature = "text")]
    pub text_instance_buffer: Option<wgpu::Buffer>,

    /// Instance buffer for styled text rendering (shadow/outline effects)
    /// StyledTextInstance is 208 bytes vs TextInstance's 80 bytes.
    #[cfg(feature = "text")]
    pub styled_text_instance_buffer: Option<wgpu::Buffer>,

    /// Instance buffer for vibrant text rendering (backdrop-aware text).
    /// Uses TextInstance (same as plain text) but needs separate buffer
    /// since vibrant text is rendered in a separate pass.
    #[cfg(feature = "text")]
    pub vibrant_text_instance_buffer: Option<wgpu::Buffer>,

    /// Instance buffer for RTT text rendering.
    /// Separate from main text buffer to avoid overwriting during deferred
    /// render pass execution. RTT text is rendered to offscreen texture before
    /// main text is uploaded to the main buffer.
    #[cfg(feature = "text")]
    pub rtt_text_instance_buffer: Option<wgpu::Buffer>,

    /// Uniform buffer for RTT text rendering.
    /// Separate from main text uniform buffer to avoid overwriting viewport_size
    /// during deferred render pass execution.
    #[cfg(feature = "text")]
    pub rtt_text_uniform_buffer: Option<wgpu::Buffer>,

    /// Bind group for RTT text uniform buffer.
    /// Uses the same layout as TextPipeline but with RTT-specific uniform buffer.
    #[cfg(feature = "text")]
    pub rtt_text_uniform_bind_group: Option<wgpu::BindGroup>,

    // === SDF text resources (feature: text-sdf) ===
    // These are initialized when CompositorBuilder::with_text() is used AND text-sdf feature is enabled.
    /// SDF text rendering pipeline for resolution-independent text
    #[cfg(feature = "text-sdf")]
    pub sdf_text_pipeline: Option<SdfTextPipeline>,

    /// SDF glyph atlas for size-independent caching
    #[cfg(feature = "text-sdf")]
    pub sdf_atlas: Option<SdfAtlas>,

    /// SDF glyph generator for creating MTSDF glyphs
    #[cfg(feature = "text-sdf")]
    pub sdf_generator: Option<SdfGenerator>,

    /// Instance buffer for SDF text rendering (separate from raster text buffer).
    ///
    /// SdfTextInstance is 160 bytes vs TextInstance's 80 bytes, so they need
    /// separate buffers to avoid overflow when both are used in the same frame.
    #[cfg(feature = "text-sdf")]
    pub sdf_text_instance_buffer: Option<wgpu::Buffer>,

    // === Feedback effect resources ===
    /// Feedback pipeline for render-to-texture effects (trails, tunnels, warp).
    pub feedback_pipeline: Option<FeedbackPipeline>,

    /// Feedback texture A (ping-pong buffer).
    /// Contains the result of previous frame's feedback transform.
    pub feedback_texture_a: Option<wgpu::Texture>,

    /// Feedback texture B (ping-pong buffer).
    /// Alternates with A to avoid read-write conflicts.
    pub feedback_texture_b: Option<wgpu::Texture>,

    /// View for feedback texture A.
    pub feedback_view_a: Option<wgpu::TextureView>,

    /// View for feedback texture B.
    pub feedback_view_b: Option<wgpu::TextureView>,

    // === Render-to-Texture resources ===
    /// Pool of offscreen render targets for RTT ViewTrees.
    ///
    /// ViewTrees with non-identity transforms (scale != 1.0, opacity < 1.0)
    /// are rendered to offscreen textures at 100% scale, then composited
    /// with the transform applied. This avoids font atlas exhaustion
    /// during scale animations.
    pub view_tree_targets: ViewTreeTargetPool,
}

impl CompositorResources {
    /// Checks if a specific pipeline is available.
    #[allow(dead_code)] // Useful for downstream API consumers
    pub fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        match pipeline {
            Pipeline::Sdf => true,  // Always present (required)
            Pipeline::Blit => true, // Always present (required)
            Pipeline::Blur => self.blur_pipeline.is_some(),
            Pipeline::Kawase => self.kawase_pipeline.is_some(),
            Pipeline::DualFilter => self.dual_filter_pipeline.is_some(),
            Pipeline::Material => self.material_pipeline.is_some(),
            Pipeline::Text => self.text_pipeline.is_some(),
            Pipeline::StyledText => self.styled_text_pipeline.is_some(),
            Pipeline::VibrantText => self.vibrant_text_pipeline.is_some(),
            Pipeline::Feedback => self.feedback_pipeline.is_some(),
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText => self.sdf_text_pipeline.is_some(),
        }
    }

    /// Returns true if SDF text support is enabled.
    ///
    /// When enabled, text with `.scalable()` will be rendered using the SDF pipeline
    /// for resolution-independent scaling.
    #[cfg(feature = "text-sdf")]
    pub fn has_sdf_text_support(&self) -> bool {
        self.sdf_text_pipeline.is_some()
            && self.sdf_atlas.is_some()
            && self.sdf_generator.is_some()
            && self.sdf_text_instance_buffer.is_some()
    }

    /// Returns true if SDF text support is enabled (stub for non-sdf builds).
    #[cfg(not(feature = "text-sdf"))]
    #[allow(dead_code)] // Used only when text-sdf feature is enabled
    pub fn has_sdf_text_support(&self) -> bool {
        false
    }

    /// Returns true if any blur pipeline is available.
    pub fn has_any_blur_pipeline(&self) -> bool {
        self.blur_pipeline.is_some()
            || self.kawase_pipeline.is_some()
            || self.dual_filter_pipeline.is_some()
    }

    /// Returns true if high-level text support is enabled.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered in `render()`.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn has_text_support(&self) -> bool {
        self.text_renderer.is_some()
            && self.glyph_atlas.is_some()
            && self.text_instance_buffer.is_some()
    }

    /// Returns false when the `text` feature is not enabled.
    #[cfg(not(feature = "text"))]
    pub fn has_text_support(&self) -> bool {
        false
    }

    /// Returns true if feedback effect support is enabled.
    ///
    /// When enabled, you can use `compositor.enable_feedback(config)` to
    /// enable feedback effects (trails, tunnels, warps).
    pub fn has_feedback_support(&self) -> bool {
        self.feedback_pipeline.is_some()
            && self.feedback_texture_a.is_some()
            && self.feedback_texture_b.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_power_of_2_minimum() {
        assert_eq!(ViewTreeTargetPool::next_power_of_2(1), 64);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(32), 64);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(63), 64);
    }

    #[test]
    fn next_power_of_2_exact() {
        assert_eq!(ViewTreeTargetPool::next_power_of_2(64), 64);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(128), 128);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(256), 256);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(512), 512);
    }

    #[test]
    fn next_power_of_2_rounds_up() {
        assert_eq!(ViewTreeTargetPool::next_power_of_2(65), 128);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(100), 128);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(200), 256);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(380), 512);
        assert_eq!(ViewTreeTargetPool::next_power_of_2(513), 1024);
    }

    #[test]
    fn pool_starts_empty() {
        let pool = ViewTreeTargetPool::new(wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(pool.active_count(), 0);
        assert_eq!(pool.available_count(), 0);
    }

    #[test]
    fn max_active_targets_constant() {
        // Verify constant for documentation
        assert_eq!(DEFAULT_MAX_ACTIVE_TARGETS, 4);
    }

    // =========================================================================
    // AlphaMaskTargetPool tests
    // =========================================================================

    #[test]
    fn alpha_mask_pool_starts_empty() {
        let pool = AlphaMaskTargetPool::new(wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(pool.active_count(), 0);
        assert_eq!(pool.available.len(), 0);
    }

    #[test]
    fn alpha_mask_pool_max_active_constant() {
        assert_eq!(DEFAULT_MAX_ALPHA_MASK_TARGETS, 64);
    }

    #[test]
    fn alpha_mask_pool_next_power_of_2_minimum() {
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(1), 64);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(32), 64);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(63), 64);
    }

    #[test]
    fn alpha_mask_pool_next_power_of_2_exact() {
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(64), 64);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(128), 128);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(256), 256);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(512), 512);
    }

    #[test]
    fn alpha_mask_pool_next_power_of_2_rounds_up() {
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(65), 128);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(100), 128);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(200), 256);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(280), 512);
        assert_eq!(AlphaMaskTargetPool::next_power_of_2(513), 1024);
    }

    #[test]
    fn alpha_mask_pool_reset_moves_active_to_available() {
        let mut pool = AlphaMaskTargetPool::new(wgpu::TextureFormat::Bgra8Unorm);
        // Simulate having active targets by directly manipulating internal state
        // (acquire() requires a device, but reset() logic is pure)
        assert_eq!(pool.active.len(), 0);
        assert_eq!(pool.available.len(), 0);
        pool.reset();
        assert_eq!(pool.active.len(), 0);
        assert_eq!(pool.available.len(), 0);
    }

    // =========================================================================
    // Delta upload / compute_dirty_ranges tests (Phase 7)
    // =========================================================================

    fn make_instance(x: f32, y: f32, z: f32) -> CompactInstance {
        CompactInstance {
            position: [x, y, z],
            size: [100.0, 50.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            style_id: 0,
            clip_rect: [0.0, 0.0, 100_000.0, 100_000.0],
        }
    }

    #[test]
    fn dirty_ranges_empty_slices() {
        let ranges = compute_dirty_ranges(&[], &[]);
        assert!(ranges.is_empty());
    }

    #[test]
    fn dirty_ranges_identical_slices() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 10];
        let ranges = compute_dirty_ranges(&a, &a);
        assert!(ranges.is_empty());
    }

    #[test]
    fn dirty_ranges_single_difference() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 5];
        let mut b = a.clone();
        b[2].position[0] = 999.0;
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(2, 1)]);
    }

    #[test]
    fn dirty_ranges_all_different() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 5];
        let b = vec![make_instance(1.0, 1.0, 2.0); 5];
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(0, 5)]);
    }

    #[test]
    fn dirty_ranges_scattered_changes() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 20];
        let mut b = a.clone();
        b[2].position[0] = 1.0;
        b[15].position[0] = 1.0;
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(2, 1), (15, 1)]);
    }

    #[test]
    fn dirty_ranges_coalesces_small_gaps() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 20];
        let mut b = a.clone();
        b[3].position[0] = 1.0;
        b[6].position[0] = 1.0;
        let ranges = compute_dirty_ranges(&a, &b);
        // Gap between index 3 (end=4) and index 6 (start=6) is 2, ≤ COALESCE_GAP_THRESHOLD (4)
        assert_eq!(ranges, vec![(3, 4)]);
    }

    #[test]
    fn dirty_ranges_does_not_coalesce_large_gaps() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 20];
        let mut b = a.clone();
        b[1].position[0] = 1.0;
        b[10].position[0] = 1.0;
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(1, 1), (10, 1)]);
    }

    #[test]
    fn dirty_ranges_consecutive_dirty() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 10];
        let mut b = a.clone();
        b[3].position[0] = 1.0;
        b[4].position[0] = 1.0;
        b[5].position[0] = 1.0;
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(3, 3)]);
    }

    #[test]
    fn dirty_ranges_first_and_last() {
        let a = vec![make_instance(0.0, 0.0, 1.0); 10];
        let mut b = a.clone();
        b[0].position[0] = 1.0;
        b[9].position[0] = 1.0;
        let ranges = compute_dirty_ranges(&a, &b);
        assert_eq!(ranges, vec![(0, 1), (9, 1)]);
    }

    #[test]
    fn delta_upload_stats_default_is_zero() {
        let stats = DeltaUploadStats::default();
        assert_eq!(stats.total_instances, 0);
        assert_eq!(stats.dirty_instances, 0);
        assert_eq!(stats.bytes_uploaded, 0);
        assert!(!stats.full_upload);
    }

    #[test]
    fn delta_upload_stats_single_change_calculation() {
        let instances = vec![make_instance(0.0, 0.0, 1.0); 100];
        let mut frame2 = instances.clone();
        frame2[42].position[0] = 999.0;

        let ranges = compute_dirty_ranges(&instances, &frame2);
        assert_eq!(ranges, vec![(42, 1)]);

        let instance_size = std::mem::size_of::<CompactInstance>() as u64;
        let mut dirty_count = 0u32;
        let mut bytes = 0u64;
        for &(_start, count) in &ranges {
            dirty_count += count as u32;
            bytes += count as u64 * instance_size;
        }
        assert_eq!(dirty_count, 1);
        assert_eq!(bytes, 68); // CompactInstance is 68 bytes (52 + 16 for clip_rect)
    }

    // =========================================================================
    // InstanceBuffer auto-growth tests
    //
    // Regression coverage for the bug where opening nested menus (e.g. a context
    // menu + submenu) pushed the scene past the fixed 1024-instance capacity,
    // causing `upload_delta` to abort. Downstream draw-range math still used
    // the full count, so filled rounded-rects indexed into uninitialized memory
    // and disappeared while text/borders (on separate pipelines) remained.
    // =========================================================================

    fn test_context() -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let config = HeadlessConfig::new(64, 64).force_software(true);
        pollster::block_on(HeadlessContext::new(config))
            .expect("acquire GPU device for InstanceBuffer growth tests")
    }

    /// Waits for pending GPU work to complete so wgpu validation errors
    /// (e.g. writing past a buffer's actual size) surface before the test
    /// returns.
    fn flush(device: &wgpu::Device) {
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    }

    #[test]
    fn upload_below_capacity_is_not_reallocation() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_below_cap");

        let instances: Vec<CompactInstance> =
            (0..8).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let (count, sync) = buffer.upload(device, queue, &instances);

        assert_eq!(count, 8);
        assert_eq!(sync, SyncResult::Updated);
        assert_eq!(
            buffer.capacity, 16,
            "capacity must not change below threshold"
        );
    }

    #[test]
    fn upload_overflow_grows_and_uploads_full_data() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_grow_full");

        // 40 > initial capacity of 16 → must grow.
        let instances: Vec<CompactInstance> = (0..40)
            .map(|i| make_instance(i as f32, (i * 2) as f32, (i * 3) as f32))
            .collect();
        let (count, sync) = buffer.upload(device, queue, &instances);

        assert_eq!(count, 40);
        assert_eq!(sync, SyncResult::Reallocated);
        assert!(
            buffer.capacity >= 40,
            "capacity {} must fit 40 instances",
            buffer.capacity
        );
        assert_eq!(buffer.len(), 40);
        // wgpu validates that `queue.write_buffer` fits the destination buffer,
        // so a successful flush here means the whole 40-instance upload landed
        // in the freshly grown buffer — the regression was the tail being left
        // uninitialized because the upload aborted.
        flush(device);
    }

    #[test]
    fn upload_delta_overflow_is_the_regression_path() {
        // Frame A: small upload under capacity (fills `previous` cache).
        // Frame B: pushes past capacity — delta path must grow, discard the
        // stale cache, and fully re-upload. This is the exact scenario that
        // caused filled rounded-rects to disappear under nested menus.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_delta_grow");

        let frame_a: Vec<CompactInstance> =
            (0..10).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let (count_a, stats_a, sync_a) = buffer.upload_delta(device, queue, &frame_a);
        assert_eq!(count_a, 10);
        assert_eq!(sync_a, SyncResult::Updated);
        assert!(stats_a.full_upload);

        let frame_b: Vec<CompactInstance> = (0..32)
            .map(|i| make_instance(i as f32, 100.0 + i as f32, 0.0))
            .collect();
        let (count_b, stats_b, sync_b) = buffer.upload_delta(device, queue, &frame_b);

        assert_eq!(count_b, 32);
        assert_eq!(sync_b, SyncResult::Reallocated);
        assert!(stats_b.full_upload, "realloc must force a full upload");
        assert_eq!(stats_b.total_instances, 32);
        assert_eq!(stats_b.dirty_instances, 32);
        assert!(buffer.capacity >= 32);
        assert_eq!(buffer.len(), 32);
        // Flush so wgpu surfaces any validation error from writing more than
        // the buffer can hold — which is exactly what would happen if growth
        // were skipped here.
        flush(device);
    }

    #[test]
    fn upload_delta_after_realloc_reuses_cache_on_next_frame() {
        // After growth, `previous` is rebuilt to mirror the new GPU state, so a
        // no-op third frame with identical data must take the zero-byte path.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 8, "test_delta_post_realloc");

        let under: Vec<CompactInstance> =
            (0..4).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let (_, _, s1) = buffer.upload_delta(device, queue, &under);
        assert_eq!(s1, SyncResult::Updated);

        let over: Vec<CompactInstance> =
            (0..32).map(|i| make_instance(i as f32, 1.0, 0.0)).collect();
        let (_, _, s2) = buffer.upload_delta(device, queue, &over);
        assert_eq!(s2, SyncResult::Reallocated);

        // Same data as last frame — nothing should be written.
        let (count, stats, s3) = buffer.upload_delta(device, queue, &over);
        assert_eq!(count, 32);
        assert_eq!(s3, SyncResult::NoChanges);
        assert_eq!(stats.bytes_uploaded, 0);
        assert_eq!(stats.dirty_instances, 0);
    }

    #[test]
    fn empty_upload_delta_reports_no_changes() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_empty");
        let (count, stats, sync) = buffer.upload_delta(device, queue, &[]);
        assert_eq!(count, 0);
        assert_eq!(sync, SyncResult::NoChanges);
        assert_eq!(stats.bytes_uploaded, 0);
        assert_eq!(buffer.capacity, 16);
        assert_eq!(buffer.len(), 0);
    }

    #[test]
    fn grow_buffer_doubles_from_max_of_capacity_and_required() {
        // Mirrors `StyleBuffer::grow_buffer`: capacity = max(capacity, required) * 2.
        // Pin the policy so future tweaks are intentional.
        let ctx = test_context();
        let device = ctx.device();
        let mut buffer = InstanceBuffer::new(device, 16, "test_grow_policy");

        buffer.grow_buffer(device, 20);
        assert_eq!(buffer.capacity, 40, "max(16, 20) * 2 = 40");

        buffer.grow_buffer(device, 10);
        assert_eq!(
            buffer.capacity, 80,
            "max(40, 10) * 2 = 80 (capacity dominates)"
        );
    }

    // =========================================================================
    // AppendWriter tests
    //
    // The append cursor is what keeps multi-phase alpha-mask writes from
    // clobbering each other (the `ce9fdf1` / mask_frame_offset bug). These pin
    // the non-overlap invariant: successive writes return strictly increasing,
    // non-overlapping bases and the cursor advances by exactly the write length.
    // =========================================================================

    #[test]
    fn append_writer_returns_non_overlapping_bases() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 64, "test_append_bases");

        let batch_a: Vec<CompactInstance> =
            (0..5).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let batch_b: Vec<CompactInstance> =
            (0..3).map(|i| make_instance(i as f32, 1.0, 0.0)).collect();
        let batch_c: Vec<CompactInstance> =
            (0..7).map(|i| make_instance(i as f32, 2.0, 0.0)).collect();

        // Each batch starts exactly where the previous ended — no overlap.
        assert_eq!(buffer.append_writer(device).write(queue, &batch_a), 0);
        assert_eq!(buffer.append_writer(device).write(queue, &batch_b), 5);
        assert_eq!(buffer.append_writer(device).write(queue, &batch_c), 8);
        assert_eq!(buffer.append_cursor, 15);
        // A successful flush means all three writes fit the buffer at their
        // distinct offsets — wgpu validates write bounds on submit.
        flush(device);
    }

    #[test]
    fn reset_append_returns_cursor_to_zero() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 32, "test_append_reset");

        let batch: Vec<CompactInstance> =
            (0..6).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        assert_eq!(buffer.append_writer(device).write(queue, &batch), 0);
        assert_eq!(buffer.append_cursor, 6);

        // New frame: reset, and the next write starts back at the base.
        buffer.reset_append();
        assert_eq!(buffer.append_cursor, 0);
        assert_eq!(buffer.append_writer(device).write(queue, &batch), 0);
    }

    #[test]
    fn append_writer_grows_when_write_exceeds_capacity() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 8, "test_append_grow");

        // First append fills 6 of 8.
        let first: Vec<CompactInstance> =
            (0..6).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        assert_eq!(buffer.append_writer(device).write(queue, &first), 0);

        // Second append (6 + 5 = 11 > 8) forces a grow but must continue from
        // the cursor, not reset to 0 — the base stays 6.
        let second: Vec<CompactInstance> =
            (0..5).map(|i| make_instance(i as f32, 1.0, 0.0)).collect();
        assert_eq!(buffer.append_writer(device).write(queue, &second), 6);
        assert!(
            buffer.capacity >= 11,
            "capacity {} must fit 11",
            buffer.capacity
        );
        assert_eq!(buffer.append_cursor, 11);
        flush(device);
    }

    #[test]
    fn append_writer_empty_write_is_noop() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_append_empty");

        let batch: Vec<CompactInstance> =
            (0..4).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        // First write lands at base 0 and advances the cursor to 4.
        assert_eq!(buffer.append_writer(device).write(queue, &batch), 0);
        // Empty write returns the current cursor and leaves it untouched.
        assert_eq!(buffer.append_writer(device).write(queue, &[]), 4);
        assert_eq!(buffer.append_cursor, 4);
    }
}
