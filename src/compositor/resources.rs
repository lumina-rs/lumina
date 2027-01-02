//! GPU resources for the compositor.
//!
//! This module contains immutable GPU resources that can be borrowed
//! independently from mutable per-frame state. This separation enables
//! clean borrowing patterns in the unified render API.

use crate::backend::SyncResult;
use crate::backend::allocate::{self, OverDeviceLimit};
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
    /// View over every mip level, for sampling. On a single-level target this
    /// is also the render attachment; a mip-chained target must be drawn into
    /// through one of [`level_views`](Self::level_views), because a colour
    /// attachment covers exactly one level.
    pub view: wgpu::TextureView,
    /// Non-sRGB alias view of the base level when `format.has_srgb_suffix()`.
    pub(crate) raw_view: Option<wgpu::TextureView>,
    /// Width in physical pixels.
    pub width: u32,
    /// Height in physical pixels.
    pub height: u32,
    /// Number of mip levels (`1` for an ordinary target).
    pub mip_levels: u32,
    /// One single-level view per mip, `level_views[0]` being the base. The
    /// pyramid downsample attaches level `i` while sampling level `i − 1`.
    pub level_views: Vec<wgpu::TextureView>,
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
    /// Creates a new single-level render target with the given dimensions.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] when a side is longer than `device` allows.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Result<Self, OverDeviceLimit> {
        Self::with_mip_levels(device, format, width, height, 1)
    }

    /// Creates a render target whose texture carries `mip_levels` levels, each
    /// attachable through its own entry in [`level_views`](Self::level_views).
    /// `mip_levels` is clamped to what the dimensions can hold.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] when a side is longer than `device` allows.
    pub fn with_mip_levels(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        mip_levels: u32,
    ) -> Result<Self, OverDeviceLimit> {
        let mip_levels = mip_levels.clamp(
            1,
            crate::backend::textures::calculate_mip_levels(width, height),
        );
        let raw_format = crate::backend::allocate::non_srgb_view_format(device, format);
        let view_formats_storage = raw_format.map(|f| [f]);
        let view_formats: &[wgpu::TextureFormat] = view_formats_storage
            .as_ref()
            .map_or(&[], |formats| formats.as_slice());

        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some("ViewTree RTT Target"),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mip_levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::COPY_DST,
                view_formats,
                texture_binding_view_dimension: None,
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let raw_view = raw_format.map(|fmt| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(fmt),
                base_mip_level: 0,
                mip_level_count: Some(1),
                ..Default::default()
            })
        });
        let level_views = (0..mip_levels)
            .map(|level| {
                texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("ViewTree RTT Target Level"),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();

        Ok(Self {
            texture,
            view,
            raw_view,
            width,
            height,
            mip_levels,
            level_views,
        })
    }

    /// Texels the target holds, every mip level counted: its memory, in
    /// units of its format's texel size.
    pub fn texels(&self) -> u64 {
        crate::backend::textures::mip_chain_texels(self.width, self.height, self.mip_levels)
    }
}

/// Pool of reusable offscreen render targets, each acquired at an exact size:
/// transformed trees' images, filter layers' scratch, morph sums, and alpha
/// masks' content and coverage.
///
/// # Memory Budget
///
/// Each target holds width × height texels of the pool's format (more with
/// a mip chain). At most `max_active` targets are out at once, when the pool
/// has a cap. At the end of a frame the pool keeps every target the frame
/// used, and of the rest what its [`IdleLimit`] allows, each for at most
/// [`MAX_IDLE_FRAMES`] frames — so a size seen once does not hold its
/// texture for the pool's lifetime.
pub struct ViewTreeTargetPool {
    /// Targets waiting for reuse, least recently released first.
    idle: Vec<IdleTarget>,
    /// Targets acquired since the last release, indexed by acquisition.
    active: Vec<ViewTreeTarget>,
    /// Target format (matches swapchain).
    format: wgpu::TextureFormat,
    /// Maximum number of targets out at once; `None` when the caller bounds
    /// what it acquires.
    max_active: Option<usize>,
    /// How much the pool keeps of the targets a frame did not use.
    idle_limit: IdleLimit,
    /// Frames ended since the pool was created: the clock idle targets age by.
    frame: u64,
}

/// How much a [`ViewTreeTargetPool`] keeps, at the end of a frame, of the
/// idle targets that frame did not use.
///
/// The targets the frame used are kept whatever the limit. The next frame
/// most likely asks for them again, a working set larger than the limit
/// would otherwise be reallocated every frame, and keeping them costs no
/// memory the frame did not already hold: wgpu keeps a texture alive until
/// the commands that use it have run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleLimit {
    /// At most this many targets.
    Targets(usize),
    /// At most this many texels, every mip level counted.
    Texels(u64),
}

impl IdleLimit {
    /// True when `targets` holding `texels` between them exceed the limit.
    fn exceeded_by(self, targets: usize, texels: u64) -> bool {
        match self {
            Self::Targets(limit) => targets > limit,
            Self::Texels(limit) => texels > limit,
        }
    }
}

/// Why a pool handed out no target.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum AcquireError {
    /// Every target the pool may lend at once is out.
    #[error("all {0} of the pool's targets are in use")]
    Exhausted(usize),
    /// The size asked for is longer than the device allows.
    #[error(transparent)]
    OverDeviceLimit(#[from] OverDeviceLimit),
}

/// A released target and the frame it was released in.
struct IdleTarget {
    target: ViewTreeTarget,
    released: u64,
}

/// Frames an idle target is kept unused before its texture is dropped.
pub const MAX_IDLE_FRAMES: u64 = 4;

/// The smallest side a pooled target is allocated at.
const MIN_POOLED_TARGET_SIZE: u32 = 64;

/// The side a pool allocates for `n` pixels: the next power of two, at least
/// [`MIN_POOLED_TARGET_SIZE`], so targets of nearby sizes are interchangeable.
fn pooled_target_size(n: u32) -> u32 {
    n.max(MIN_POOLED_TARGET_SIZE).next_power_of_two()
}

impl ViewTreeTargetPool {
    /// Creates a new empty pool with the specified maximum active targets,
    /// keeping as many idle.
    ///
    /// # Arguments
    /// * `format` - Texture format for render targets
    /// * `max_active` - Maximum number of targets out at once
    pub fn with_capacity(format: wgpu::TextureFormat, max_active: usize) -> Self {
        Self {
            idle: Vec::new(),
            active: Vec::new(),
            format,
            max_active: Some(max_active),
            idle_limit: IdleLimit::Targets(max_active),
            frame: 0,
        }
    }

    /// Creates a new empty pool that refuses no acquisition, for a caller
    /// that bounds what it acquires. Until [`set_idle_limit`](Self::set_idle_limit),
    /// it keeps only the targets each release returns.
    pub fn unbounded(format: wgpu::TextureFormat) -> Self {
        Self {
            idle: Vec::new(),
            active: Vec::new(),
            format,
            max_active: None,
            idle_limit: IdleLimit::Targets(0),
            frame: 0,
        }
    }

    /// Sets how much of what the pool releases it keeps for reuse, from the
    /// next release on.
    pub fn set_idle_limit(&mut self, limit: IdleLimit) {
        self.idle_limit = limit;
    }

    /// Acquires a render target of exactly `width` × `height` with
    /// `mip_levels` levels, and returns its index among the active targets.
    ///
    /// The size is exact so a pass's viewport uniform agrees with its target:
    /// a tree's image, a filter layer's subtree and ping-pongs, a morph sum.
    /// A layer whose chain holds a progressive blur asks for a mip chain;
    /// everything else passes `1`.
    ///
    /// # Errors
    ///
    /// [`AcquireError::Exhausted`] when the pool's cap is reached, and
    /// [`AcquireError::OverDeviceLimit`] when a side is longer than `device`
    /// allows; a caller fits its size to the device first.
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        mip_levels: u32,
    ) -> Result<usize, AcquireError> {
        if let Some(max_active) = self.max_active
            && self.active.len() >= max_active
        {
            return Err(AcquireError::Exhausted(max_active));
        }

        let mip_levels = mip_levels.clamp(
            1,
            crate::backend::textures::calculate_mip_levels(width, height),
        );
        let target = match self
            .take_idle(|t| t.width == width && t.height == height && t.mip_levels == mip_levels)
        {
            Some(target) => target,
            None => {
                ViewTreeTarget::with_mip_levels(device, self.format, width, height, mip_levels)?
            }
        };

        let index = self.active.len();
        self.active.push(target);
        Ok(index)
    }

    /// The most recently released idle target that `suits`, taken out of
    /// the idle list.
    fn take_idle(&mut self, suits: impl Fn(&ViewTreeTarget) -> bool) -> Option<ViewTreeTarget> {
        let index = self.idle.iter().rposition(|idle| suits(&idle.target))?;
        Some(self.idle.remove(index).target)
    }

    /// Returns every active target to the idle list, where the next
    /// acquisition of its size finds it. Indices from earlier acquisitions
    /// become invalid.
    ///
    /// Call once nothing recorded later reads the targets: passes execute
    /// in recording order, so a pass recorded after this may draw into a
    /// target an earlier pass sampled.
    pub fn release_active(&mut self) {
        let frame = self.frame;
        self.idle
            .extend(self.active.drain(..).map(|target| IdleTarget {
                target,
                released: frame,
            }));
    }

    /// Ends the frame: releases every active target, drops idle targets
    /// unused for [`MAX_IDLE_FRAMES`] frames, then drops the least recently
    /// released of those this frame did not use until they are within the
    /// [`IdleLimit`].
    ///
    /// Only here, never as a target is released: a target last frame left
    /// idle waits for this frame's acquisitions, however late in the frame
    /// they come.
    pub fn end_frame(&mut self) {
        self.release_active();
        let frame = self.frame;
        self.idle
            .retain(|idle| frame.saturating_sub(idle.released) < MAX_IDLE_FRAMES);
        // Released in order, so the targets this frame did not use lead the
        // list, least recently released first.
        let unused = self.idle.partition_point(|idle| idle.released < frame);
        let mut targets = unused;
        let mut texels: u64 = self.idle[..unused]
            .iter()
            .map(|idle| idle.target.texels())
            .sum();
        let mut dropped = 0;
        while dropped < unused && self.idle_limit.exceeded_by(targets, texels) {
            targets -= 1;
            texels -= self.idle[dropped].target.texels();
            dropped += 1;
        }
        self.idle.drain(..dropped);
        self.frame += 1;
    }

    /// Gets the full target info for an active target.
    ///
    /// Only valid for indices returned by [`acquire`](Self::acquire) or
    /// [`acquire`](Self::acquire) since the last release.
    ///
    /// For cross-frame caching, use `Arc<ViewTreeTarget>` directly instead of
    /// pool indices — see [`ContentLayerEntry`](super::content_layer::ContentLayerEntry).
    pub fn get(&self, index: usize) -> &ViewTreeTarget {
        &self.active[index]
    }

    /// Returns the number of idle targets waiting for reuse.
    ///
    /// Useful for diagnostics and testing pool behavior.
    #[allow(dead_code)]
    pub fn idle_count(&self) -> usize {
        self.idle.len()
    }

    /// Clears all targets from the pool.
    ///
    /// Call when resizing the viewport or recreating the swapchain,
    /// or when you want to explicitly release GPU memory.
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.idle.clear();
        self.active.clear();
    }
}

// ============================================================================
// AlphaMaskTargets - content and coverage textures for alpha-masked sets
// ============================================================================

/// The textures one alpha-masked set renders through, both the same size.
pub(crate) struct AlphaMaskViews {
    /// The set's content, drawn in mask-local pixels from the top-left corner.
    pub content: wgpu::TextureView,
    /// The mask shape's coverage, in R8.
    pub mask: wgpu::TextureView,
    /// Width of both textures, in physical pixels.
    pub width: u32,
    /// Height of both textures, in physical pixels.
    pub height: u32,
}

/// Scratch textures for alpha-masked sets: each set's content, and its mask
/// shape's coverage, from a [`ViewTreeTargetPool`] apiece.
///
/// A set holds its pair from its first content pass to its masked blit,
/// recorded back to back with no other set's passes between them, so the
/// next set's [`acquire`](Self::acquire) releases it: passes run in
/// recording order, and the next set clears the pair before drawing into it.
/// A frame holds one pair at a time however many masks it draws.
pub struct AlphaMaskTargets {
    content: ViewTreeTargetPool,
    masks: ViewTreeTargetPool,
}

impl AlphaMaskTargets {
    /// Creates empty pools whose content textures take `content_format`.
    pub fn new(content_format: wgpu::TextureFormat) -> Self {
        Self {
            content: ViewTreeTargetPool::unbounded(content_format),
            masks: ViewTreeTargetPool::unbounded(wgpu::TextureFormat::R8Unorm),
        }
    }

    /// The texture size [`acquire`](Self::acquire) hands out for a mask of
    /// `width × height` physical pixels on a device whose textures stop at
    /// `max_side`: power-of-two up to 256 px and 256 px buckets above that,
    /// held to the device's side, so masks whose size changes a little reuse
    /// pooled textures without wasting power-of-two VRAM (e.g. 1050×1250
    /// takes 1280×1280 rather than 2048×2048). Callers that address the
    /// texture before acquiring it — the upfront backdrop uniform prep —
    /// round through here so they cannot disagree with the pool.
    pub(crate) fn texture_dims_for(width: u32, height: u32, max_side: u32) -> (u32, u32) {
        const LARGE_BUCKET: u32 = 256;
        let side = |n: u32| {
            let rounded = if n <= LARGE_BUCKET {
                pooled_target_size(n)
            } else {
                ((n.saturating_sub(1) / LARGE_BUCKET) + 1) * LARGE_BUCKET
            };
            rounded.min(max_side).max(n)
        };
        (side(width), side(height))
    }

    /// Releases the previous set's textures and acquires a pair sized
    /// [`texture_dims_for`](Self::texture_dims_for) a mask of
    /// `width × height`. Call once the previous set's masked blit is
    /// recorded.
    ///
    /// Only textures of exactly that size serve: the backdrop uniform prep
    /// placed its composites by that size, so a larger leftover would land
    /// them at the wrong scale.
    ///
    /// # Errors
    ///
    /// [`AcquireError::OverDeviceLimit`] when a side is longer than `device`
    /// allows; a mask fits its texture, which fits the device.
    pub(crate) fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<AlphaMaskViews, AcquireError> {
        self.content.release_active();
        self.masks.release_active();
        let (width, height) =
            Self::texture_dims_for(width, height, allocate::max_texture_side(device));
        let content = self.content.acquire(device, width, height, 1)?;
        let mask = self.masks.acquire(device, width, height, 1)?;
        Ok(AlphaMaskViews {
            content: self.content.get(content).view.clone(),
            mask: self.masks.get(mask).view.clone(),
            width,
            height,
        })
    }

    /// Releases the previous set's textures and acquires only a content RTT
    /// sized [`texture_dims_for`](Self::texture_dims_for) `width × height`,
    /// avoiding `R8Unorm` mask allocation for analytical rounded-rect masks.
    pub(crate) fn acquire_content_only(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(wgpu::TextureView, u32, u32), AcquireError> {
        self.content.release_active();
        self.masks.release_active();
        let (width, height) =
            Self::texture_dims_for(width, height, allocate::max_texture_side(device));
        let content = self.content.acquire(device, width, height, 1)?;
        Ok((self.content.get(content).view.clone(), width, height))
    }

    /// Ends the frame: keeps the textures it used, and of the rest what
    /// `idle` allows, as [`ViewTreeTargetPool::end_frame`] does.
    pub fn end_frame(&mut self, idle: IdleLimit) {
        for pool in [&mut self.content, &mut self.masks] {
            pool.set_idle_limit(idle);
            pool.end_frame();
        }
    }
}

use crate::backend::gradients::GradientBuffer;
use crate::backend::materials::MaterialCache;
use crate::backend::pipelines::{
    BlitPipeline, BlurPipeline, ColorMatrixPipeline, ColorTextPipeline, DropShadowPipeline,
    DualFilterPipeline, FeedbackPipeline, KawasePipeline, MaskedBlitPipeline, MaterialPipeline,
    MipPyramidPipeline, Pipeline, PremultCompositePipeline, SdfMaskWritePipeline, SdfPipeline,
    SdfStencilPipeline, StyledTextPipeline, TextPipeline, VibrantTextPipeline,
};
use crate::backend::polygon_buffer::PolygonBuffer;
use crate::backend::render_targets::{DepthStencilBuffer, RenderTargetManager};
use crate::compositor::region_blur_pool::RegionBlurPool;

#[cfg(feature = "text")]
use crate::text::{ColorGlyphAtlas, GlyphAtlas, TextRenderer};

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
/// exceeds the cost of uploading a few unchanged instances (~0.05µs per 68-byte instance),
/// so merging ranges with small gaps reduces total upload latency.
const COALESCE_GAP_THRESHOLD: usize = 4;

/// Statistics from a delta upload operation.
///
/// Tracks how much GPU bandwidth was actually used compared to the full buffer size.
/// A static UI should show 0 `bytes_uploaded`; a single hover change should show
/// only the bytes for the affected instances.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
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
/// An instance is dirty when its bytes differ, since the bytes are what the GPU
/// holds: float equality would keep a `-0.0` where `0.0` belongs and rewrite
/// every NaN. Each range is `(start_index, count)` where `start_index` is the
/// first changed instance and `count` is the number of consecutive changed
/// instances. Adjacent dirty ranges separated by a gap of
/// [`COALESCE_GAP_THRESHOLD`] or fewer clean instances are merged into a single
/// range to reduce `write_buffer` call overhead.
fn compute_dirty_ranges<T: bytemuck::Pod>(prev: &[T], curr: &[T]) -> Vec<(usize, usize)> {
    debug_assert_eq!(prev.len(), curr.len());
    let len = prev.len();
    let dirty = |i: usize| bytemuck::bytes_of(&prev[i]) != bytemuck::bytes_of(&curr[i]);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;

    while i < len {
        if dirty(i) {
            let start = i;
            i += 1;
            while i < len && dirty(i) {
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
// TrackedBuffer - debug-time overlapping-write trip-wire
// ============================================================================

/// Returns true if two half-open ranges share any byte. Adjacent ranges
/// (`a.end == b.start`) and empty ranges do not overlap.
#[cfg(debug_assertions)]
fn ranges_overlap(a: &std::ops::Range<u64>, b: &std::ops::Range<u64>) -> bool {
    a.start < b.end && b.start < a.end
}

/// A `wgpu::Buffer` that, in debug builds, records every byte range written to
/// it within a frame and trips a `debug_assert!` when two writes overlap.
///
/// # Why
///
/// `queue.write_buffer` looks immediate but is deferred until `queue.submit()`.
/// Two writes to the same `(offset, len)` within one submission collapse to
/// *last-write-wins, visible to every render pass at once* — so a pass encoded
/// between the two writes, believing it reads the first, silently reads the
/// second. This overwrite bug class has recurred repeatedly because nothing
/// makes it observable at the moment it's written.
///
/// `TrackedBuffer` makes it observable. Every [`InstanceBuffer`] write flows
/// through [`write`](Self::write), so the first frame that reintroduces an
/// overlapping write trips a `debug_assert!` naming the offending offsets.
/// [`reset_frame_tracking`](Self::reset_frame_tracking) clears the log once per
/// frame (via [`InstanceBuffer::begin_frame`]); writes within a frame accumulate
/// and are checked against each other.
///
/// # Cost
///
/// In release builds the per-frame log and the label do not exist and [`write`]
/// is a thin forward to `queue.write_buffer` — a zero-overhead newtype. The
/// safety net is debug-only by design: nothing load-bearing may live in the
/// `#[cfg(debug_assertions)]` paths.
///
/// [`write`]: Self::write
pub struct TrackedBuffer {
    inner: wgpu::Buffer,
    /// Debug label, surfaced in the overlap panic message.
    #[cfg(debug_assertions)]
    label: &'static str,
    /// Byte ranges written since the last [`reset_frame_tracking`].
    ///
    /// [`reset_frame_tracking`]: Self::reset_frame_tracking
    #[cfg(debug_assertions)]
    writes_this_frame: Vec<std::ops::Range<u64>>,
}

impl TrackedBuffer {
    /// Wraps an existing `wgpu::Buffer`. `label` is used only in the debug
    /// overlap message.
    pub fn new(inner: wgpu::Buffer, label: &'static str) -> Self {
        // The label feeds only the debug overlap message; release builds carry
        // neither it nor the per-frame log.
        #[cfg(not(debug_assertions))]
        let _ = label;
        Self {
            inner,
            #[cfg(debug_assertions)]
            label,
            #[cfg(debug_assertions)]
            writes_this_frame: Vec::new(),
        }
    }

    /// Writes `data` at `offset`.
    ///
    /// In debug builds, asserts the written range does not overlap any prior
    /// write since the last [`reset_frame_tracking`](Self::reset_frame_tracking).
    /// An overlap means a later write will clobber an earlier one at submit
    /// time — see the type-level docs. In release builds this forwards directly
    /// to `queue.write_buffer`.
    pub fn write(&mut self, queue: &wgpu::Queue, offset: u64, data: &[u8]) {
        self.record_write_range(offset, data.len());
        queue.write_buffer(&self.inner, offset, data);
    }

    /// Writes `data` at `offset` through `uploader` onto `encoder`, preserving
    /// the debug overlapping-write check while avoiding per-call staging buffer
    /// allocations.
    pub(crate) fn write_staged(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        queue: &wgpu::Queue,
        offset: u64,
        data: &[u8],
    ) {
        self.record_write_range(offset, data.len());
        uploader.write(encoder, queue, &self.inner, offset, data);
    }

    #[inline]
    fn record_write_range(&mut self, offset: u64, len: usize) {
        #[cfg(debug_assertions)]
        {
            let new_range = offset..offset + len as u64;
            // Empty writes touch no bytes and can't clobber anything; skip both
            // the check and the log so adjacent zero-length writes never alias.
            if len > 0 {
                let clobbered = self
                    .writes_this_frame
                    .iter()
                    .find(|prior| ranges_overlap(prior, &new_range))
                    .cloned();
                debug_assert!(
                    clobbered.is_none(),
                    "TrackedBuffer({}): overlapping writes in one frame — {:?} then {:?}. \
                     The later write clobbers the earlier one at submit time, so any render \
                     pass encoded between them reads corrupted data. Coordinate the writers \
                     (single upload, AppendWriter, or frame-upfront preparation).",
                    self.label,
                    clobbered,
                    new_range,
                );
                self.writes_this_frame.push(new_range);
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = (offset, len);
    }

    /// Returns a slice of the underlying buffer for binding to a render pass.
    pub fn slice<S: std::ops::RangeBounds<u64>>(&self, bounds: S) -> wgpu::BufferSlice<'_> {
        self.inner.slice(bounds)
    }

    /// Clears the per-frame write log. Call once per frame, before the frame's
    /// first write, so writes from the previous frame don't alias this frame's.
    /// No-op in release builds.
    pub fn reset_frame_tracking(&mut self) {
        #[cfg(debug_assertions)]
        self.writes_this_frame.clear();
    }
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
/// # Delta Uploads
///
/// Each buffer tracks its previous frame's data. On [`upload_delta`](Self::upload_delta),
/// only changed byte ranges are written to the GPU:
/// - **Static frame:** 0 bytes uploaded (skip entirely)
/// - **Single hover:** 68 bytes (1 CompactInstance)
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
/// # Chunks
///
/// One GPU buffer holds as many instances as the device's largest buffer
/// does (3.9 million 68-byte quads in the 256 MiB lumina asks for); past
/// that the instances continue in another buffer, and [`draw`](Self::draw)
/// binds and draws each one a range covers. A scene of any size draws whole.
///
/// # Example
///
/// ```rust,ignore
/// let (count, sync) = buffer.upload(device, queue, &scaled_quads);
/// buffer.draw(&mut render_pass, 0..buffer.len() as u32);
/// ```
pub struct InstanceBuffer<T = CompactInstance> {
    /// The instances, `per_chunk` to a buffer: instance `i` is at
    /// `i % per_chunk` in `chunks[i / per_chunk]`. Every chunk but the last
    /// is full.
    chunks: Vec<TrackedBuffer>,
    /// Instances one chunk holds when full: as many as one device buffer does.
    per_chunk: usize,
    capacity: usize,
    /// Number of instances currently in the buffer (set after upload)
    len: usize,
    label: &'static str,
    /// What the last [`upload_delta`](Self::upload_delta) wrote, for the next
    /// one to compare against, as long as it is what the buffer holds: every
    /// other write empties it, so the next `upload_delta` writes in full.
    previous: Vec<T>,
    /// Running offset (in instances) for append-only writing sessions.
    ///
    /// Owned by [`AppendWriter`]; reset to 0 once per frame via
    /// [`begin_frame`](InstanceBuffer::begin_frame). Independent of `len`,
    /// which tracks `upload`-family writes from offset 0.
    append_cursor: usize,
}

impl<T: bytemuck::Pod> InstanceBuffer<T> {
    /// Creates a new instance buffer with the given capacity.
    ///
    /// # Arguments
    ///
    /// * `device` - The wgpu device for buffer allocation
    /// * `capacity` - Instances it holds before its first growth
    /// * `label` - Debug label for GPU debugging tools (e.g., RenderDoc)
    pub fn new(device: &wgpu::Device, capacity: usize, label: &'static str) -> Self {
        Self::chunked(
            device,
            capacity,
            label,
            allocate::instances_per_buffer::<T>(device),
        )
    }

    /// An instance buffer whose chunks hold at most `per_chunk` instances,
    /// or what one device buffer holds where that is fewer.
    fn chunked(
        device: &wgpu::Device,
        capacity: usize,
        label: &'static str,
        per_chunk: usize,
    ) -> Self {
        let mut buffer = Self {
            chunks: Vec::new(),
            per_chunk: per_chunk.clamp(1, allocate::instances_per_buffer::<T>(device)),
            capacity: 0,
            len: 0,
            label,
            previous: Vec::new(),
            append_cursor: 0,
        };
        buffer.extend_to(device, capacity);
        buffer
    }

    /// Makes room for `capacity` instances in all: a last chunk not yet full
    /// is replaced by a larger one, and full chunks follow it. A replaced
    /// chunk's instances are gone, as a regrown buffer's always were.
    fn extend_to(&mut self, device: &wgpu::Device, capacity: usize) {
        if self.capacity >= capacity.max(1) {
            return;
        }
        let full = self.chunks.len().saturating_sub(1) * self.per_chunk;
        if self.capacity - full < self.per_chunk && self.chunks.pop().is_some() {
            self.capacity = full;
        }
        while self.capacity < capacity.max(1) {
            let wanted = (capacity - self.capacity).clamp(1, self.per_chunk);
            let (buffer, held) = allocate::instance_buffer::<T>(device, self.label, wanted);
            // A fresh buffer is fresh GPU memory, so its per-frame write log
            // starts empty — writes to the old one (kept alive by any encoder
            // that already bound it) can't alias writes to the new one.
            self.chunks.push(TrackedBuffer::new(buffer, self.label));
            self.capacity += held;
        }
    }

    /// Writes `instances` from instance `start` on, across chunk boundaries.
    fn write_at(&mut self, queue: &wgpu::Queue, start: usize, instances: &[T]) {
        let (mut index, mut rest) = (start, instances);
        while !rest.is_empty() {
            let local = index % self.per_chunk;
            let (now, later) = rest.split_at((self.per_chunk - local).min(rest.len()));
            if let Some(chunk) = self.chunks.get_mut(index / self.per_chunk) {
                chunk.write(
                    queue,
                    (local * std::mem::size_of::<T>()) as u64,
                    bytemuck::cast_slice(now),
                );
            }
            index += now.len();
            rest = later;
        }
    }

    /// Writes `instances` from instance `start` on through `uploader`.
    fn write_at_staged(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        queue: &wgpu::Queue,
        start: usize,
        instances: &[T],
    ) {
        let (mut index, mut rest) = (start, instances);
        while !rest.is_empty() {
            let local = index % self.per_chunk;
            let (now, later) = rest.split_at((self.per_chunk - local).min(rest.len()));
            if let Some(chunk) = self.chunks.get_mut(index / self.per_chunk) {
                chunk.write_staged(
                    encoder,
                    uploader,
                    queue,
                    (local * std::mem::size_of::<T>()) as u64,
                    bytemuck::cast_slice(now),
                );
            }
            index += now.len();
            rest = later;
        }
    }

    /// Like [`upload`](Self::upload), staging writes through `uploader` onto
    /// `encoder`.
    pub(crate) fn upload_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        instances: &[T],
    ) -> (usize, SyncResult) {
        let reallocated = if instances.len() > self.capacity {
            self.grow_buffer(device, instances.len());
            true
        } else {
            false
        };

        let count = instances.len();
        self.write_at_staged(encoder, uploader, queue, 0, instances);
        self.previous.clear();

        self.len = count;
        let sync = if reallocated {
            SyncResult::Reallocated
        } else {
            SyncResult::Updated
        };
        (count, sync)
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
        instances: &[T],
    ) -> (usize, SyncResult) {
        let reallocated = if instances.len() > self.capacity {
            self.grow_buffer(device, instances.len());
            true
        } else {
            false
        };

        let count = instances.len();
        self.write_at(queue, 0, instances);
        self.previous.clear();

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
        self.extend_to(device, self.capacity.max(required).saturating_mul(2));
    }

    /// Draws instances `range` as unit quads, the pass's pipeline and
    /// slot-0 quad vertices already set: binds each chunk the range covers at
    /// vertex slot 1 and draws its part of the range there.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>, range: std::ops::Range<u32>) {
        for (chunk, instances) in chunk_ranges(self.per_chunk, range) {
            let Some(buffer) = self.chunks.get(chunk) else {
                return;
            };
            pass.set_vertex_buffer(1, buffer.slice(..));
            pass.draw(
                0..crate::backend::buffers::QuadVertex::UNIT_QUAD.len() as u32,
                instances,
            );
        }
    }

    /// Resets per-frame state for a new frame: returns the [`AppendWriter`]
    /// cursor to 0 and clears the debug overlapping-write log.
    ///
    /// Call once per frame, before the frame's first write, from each render
    /// entry point. Resetting the cursor lets a new frame's appends start at
    /// the buffer base; clearing the write log lets [`TrackedBuffer`] check
    /// this frame's writes against each other without aliasing the previous
    /// frame's (the log clear is a no-op in release).
    pub fn begin_frame(&mut self) {
        self.append_cursor = 0;
        for chunk in &mut self.chunks {
            chunk.reset_frame_tracking();
        }
    }

    /// Returns the CPU-side slice last uploaded via [`upload_delta`](Self::upload_delta).
    #[cfg(feature = "text")]
    pub(crate) fn cached_instances(&self) -> &[T] {
        &self.previous
    }

    /// Returns the number of instances currently in the buffer.
    ///
    /// This is set after each `upload()` call and represents the number
    /// of valid instances to draw.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn grow_to(&mut self, device: &wgpu::Device, required: usize) {
        if required > self.capacity {
            self.grow_buffer(device, required);
            self.previous.clear();
        }
    }
}

/// The parts of instance `range` in each chunk of `per_chunk` instances: the
/// chunk's index and the range within it.
fn chunk_ranges(
    per_chunk: usize,
    range: std::ops::Range<u32>,
) -> impl Iterator<Item = (usize, std::ops::Range<u32>)> {
    let per_chunk = per_chunk.max(1) as u64;
    let (mut start, end) = (u64::from(range.start), u64::from(range.end));
    std::iter::from_fn(move || {
        (start < end).then(|| {
            let chunk = start / per_chunk;
            let base = chunk * per_chunk;
            let stop = end.min(base + per_chunk);
            let part = (start - base) as u32..(stop - base) as u32;
            start = stop;
            (chunk as usize, part)
        })
    })
}

impl<T: bytemuck::Pod> InstanceBuffer<T> {
    /// Uploads instances using delta comparison against the previous frame.
    ///
    /// Compares `instances` against what the last `upload_delta` call wrote,
    /// unless another write ([`upload`](Self::upload), an [`AppendWriter`])
    /// has landed since:
    /// - **No changes:** Skips GPU upload entirely. Returns 0 bytes uploaded.
    /// - **Localized changes:** Writes only the changed instances.
    /// - **Structural change (count differs, overflow triggers grow, or another
    ///   write landed):** Falls back to full `upload`.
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
        instances: &[T],
    ) -> (usize, DeltaUploadStats, SyncResult) {
        if instances.is_empty() {
            self.previous.clear();
            self.len = 0;
            return (0, DeltaUploadStats::default(), SyncResult::NoChanges);
        }

        let instance_size = std::mem::size_of::<T>() as u64;

        if instances.len() > self.capacity {
            // Overflow — grow and force a full upload via `upload` (which
            // discards the previous-frame cache, whose indices would point into
            // uninitialized GPU memory after reallocation), so the logic stays
            // in one place.
            let (count, sync) = self.upload(device, queue, instances);
            self.previous.extend_from_slice(instances);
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
                self.write_at(queue, start, &instances[start..start + range_count]);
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
            let (count, sync) = self.upload(device, queue, instances);
            self.previous.extend_from_slice(instances);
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

    /// Like [`upload_delta`](Self::upload_delta), routing dirty range writes
    /// through `uploader` onto `encoder`.
    pub(crate) fn upload_delta_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        uploader: &mut crate::backend::staging::StagingUploader,
        instances: &[T],
    ) -> (usize, DeltaUploadStats, SyncResult) {
        if instances.is_empty() {
            self.previous.clear();
            self.len = 0;
            return (0, DeltaUploadStats::default(), SyncResult::NoChanges);
        }

        let instance_size = std::mem::size_of::<T>() as u64;

        if instances.len() > self.capacity {
            let (count, sync) = self.upload_staged(device, queue, encoder, uploader, instances);
            self.previous.extend_from_slice(instances);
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

            let mut dirty_count = 0u32;
            let mut bytes = 0u64;
            for &(start, range_count) in &dirty_ranges {
                self.write_at_staged(
                    encoder,
                    uploader,
                    queue,
                    start,
                    &instances[start..start + range_count],
                );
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
            let (count, sync) = self.upload_staged(device, queue, encoder, uploader, instances);
            self.previous.extend_from_slice(instances);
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
}

impl<T: bytemuck::Pod> InstanceBuffer<T> {
    /// Begins an append-only writing session continuing from the current cursor.
    ///
    /// The returned [`AppendWriter`] owns the cursor for its lifetime: each
    /// [`write`](AppendWriter::write) lands at the next free offset and advances
    /// the cursor, so multiple writers acquired across one frame (e.g. one per
    /// render phase) cannot silently overwrite each other. Call
    /// [`begin_frame`](Self::begin_frame) once at the top of the frame to
    /// return the cursor to 0.
    pub fn append_writer<'a>(&'a mut self, device: &'a wgpu::Device) -> AppendWriter<'a, T> {
        AppendWriter {
            buffer: self,
            device,
        }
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
pub struct AppendWriter<'a, T = CompactInstance> {
    buffer: &'a mut InstanceBuffer<T>,
    device: &'a wgpu::Device,
}

impl<T: bytemuck::Pod> AppendWriter<'_, T> {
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
    pub fn write(&mut self, queue: &wgpu::Queue, instances: &[T]) -> u32 {
        let start = self.buffer.append_cursor;
        if instances.is_empty() {
            return start as u32;
        }
        let end = start + instances.len();
        if end > self.buffer.capacity {
            self.buffer.grow_to(self.device, end);
        }
        self.buffer.write_at(queue, start, instances);
        self.buffer.previous.clear();
        self.buffer.append_cursor = end;
        start as u32
    }
}

/// A glyph atlas held either exclusively by one compositor or shared across
/// compositors via [`SharedGpuResources`](super::SharedGpuResources).
#[cfg(feature = "text")]
pub(crate) enum AtlasSlot<T> {
    Owned(T),
    Shared(std::sync::Arc<std::sync::Mutex<T>>),
}

/// Exclusive mutable guard over an [`AtlasSlot`], zero-cost for owned atlases.
#[cfg(feature = "text")]
pub(crate) enum AtlasGuardMut<'a, T> {
    Owned(&'a mut T),
    Shared(std::sync::MutexGuard<'a, T>),
}

#[cfg(feature = "text")]
impl<T> std::ops::Deref for AtlasGuardMut<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(inner) => inner,
            Self::Shared(guard) => guard,
        }
    }
}

#[cfg(feature = "text")]
impl<T> std::ops::DerefMut for AtlasGuardMut<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Owned(inner) => inner,
            Self::Shared(guard) => guard,
        }
    }
}

#[cfg(feature = "text")]
impl<T> AtlasSlot<T> {
    /// Runs `f` on a shared reference to the underlying atlas.
    #[inline]
    pub(crate) fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        match self {
            Self::Owned(atlas) => f(atlas),
            Self::Shared(mutex) => {
                let guard = mutex
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                f(&guard)
            }
        }
    }

    /// Acquires mutable access to the underlying atlas.
    #[inline]
    pub(crate) fn lock_mut(&mut self) -> AtlasGuardMut<'_, T> {
        match self {
            Self::Owned(atlas) => AtlasGuardMut::Owned(atlas),
            Self::Shared(mutex) => AtlasGuardMut::Shared(
                mutex
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            ),
        }
    }

    /// Returns a reference only when this slot owns the atlas exclusively.
    #[inline]
    pub(crate) fn as_owned(&self) -> Option<&T> {
        match self {
            Self::Owned(atlas) => Some(atlas),
            Self::Shared(_) => None,
        }
    }

    /// Returns a mutable reference only when this slot owns the atlas exclusively.
    #[inline]
    pub(crate) fn as_owned_mut(&mut self) -> Option<&mut T> {
        match self {
            Self::Owned(atlas) => Some(atlas),
            Self::Shared(_) => None,
        }
    }
}

#[cfg(feature = "text")]
impl AtlasSlot<GlyphAtlas> {
    /// Clones the current backing [`wgpu::TextureView`] (cheap `Arc` handle bump).
    #[inline]
    pub(crate) fn texture_view_cloned(&self) -> wgpu::TextureView {
        self.with(|a| a.texture_view().clone())
    }
}

#[cfg(feature = "text")]
impl AtlasSlot<ColorGlyphAtlas> {
    /// Clones the current backing [`wgpu::TextureView`] if lazily allocated.
    #[inline]
    pub(crate) fn texture_view_cloned(&self) -> Option<wgpu::TextureView> {
        self.with(|a| a.texture_view().cloned())
    }
}

#[cfg(feature = "text-sdf")]
impl AtlasSlot<SdfAtlas> {
    /// Reads the current atlas side length and clones its backing view under one lock.
    #[inline]
    pub(crate) fn size_and_view(&self) -> (u32, wgpu::TextureView) {
        self.with(|a| (a.size(), a.texture_view().clone()))
    }
}

/// High-level text rendering resources owned by [`CompositorResources`].
///
/// Collapsed to a zero-sized stub when the `text` feature is disabled so
/// compositor construction, per-frame resets, and lifecycle hooks stay
/// unconditional.
#[cfg(feature = "text")]
pub(crate) struct TextResources {
    /// Text renderer for shaping and glyph rasterization (high-level text API)
    pub text_renderer: Option<TextRenderer>,

    /// Shared GPU resources pool when this compositor shares atlases and
    /// baseline fonts with siblings; `None` for standalone compositors.
    pub shared_resources: Option<super::SharedGpuResources>,

    /// Last shared font-load epoch replayed into `text_renderer`.
    pub synced_font_epoch: u64,

    /// Platform glyph contrast curve applied by the monochrome glyph shaders.
    pub glyph_contrast: crate::text::GlyphContrast,

    /// Glyph atlas for texture caching (high-level text API)
    pub glyph_atlas: Option<AtlasSlot<GlyphAtlas>>,

    /// RGBA color glyph atlas (emoji, COLR, CBDT/sbix); allocates its GPU
    /// texture lazily on first color glyph insert.
    pub color_glyph_atlas: Option<AtlasSlot<ColorGlyphAtlas>>,

    /// What vibrant text adapts to: a copy of the target it is about to draw
    /// into, since a texture can't be sampled while it is drawn into. Each
    /// copy lands texel for texel at the top-left, and the texture grows to
    /// the largest target copied and never shrinks, so a frame's targets of
    /// different sizes (the frame, a scroll container's, a screen's) share it
    /// without reallocating. Lazily created by the first vibrant draw.
    pub vibrant_backdrop: Option<crate::backend::render_targets::RenderTarget>,

    /// Instance buffer for text rendering (high-level text API)
    pub text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::TextInstance>>,

    /// Instance buffer for RGBA color glyph rendering.
    pub color_text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::TextInstance>>,

    /// Instance buffer for styled text rendering (shadow/outline effects).
    pub styled_text_instance_buffer:
        Option<InstanceBuffer<crate::backend::buffers::StyledTextInstance>>,

    /// The appearance rows the frame's styled and distance-field glyphs
    /// name. It shares the quad style table's epoch: emptied once a frame
    /// and append-only within it, so a pass recorded earlier in the frame,
    /// a transformed tree's among them, still reads the rows it was
    /// recorded against.
    pub glyph_styles: Option<crate::backend::GlyphStyleBuffer>,

    /// Instance buffer for vibrant text rendering (backdrop-aware text).
    /// Uses TextInstance (same as plain text) but needs separate buffer
    /// since vibrant text is rendered in a separate pass.
    pub vibrant_text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::TextInstance>>,

    /// Instance buffer for text a frame draws after its scene
    /// ([`Compositor::render_extra_text`](crate::Compositor::render_extra_text),
    /// such as IME preedit). It cannot share the main text buffer: that buffer's
    /// instances are still unread when this text is written, and a write lands
    /// before the submit's passes run.
    pub extra_text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::TextInstance>>,

    /// Instance buffer for RTT text rendering, written through its
    /// [`AppendWriter`]. Separate from the main text buffer, which takes one
    /// upload from offset 0 a frame: several RTT text passes run in one frame
    /// (one per transformed tree), and their writes all land before the
    /// submit's passes run, so each appends after the previous pass's.
    pub rtt_text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::TextInstance>>,

    /// Instance buffer for styled text rendered into transformed-tree RTTs,
    /// written through its [`AppendWriter`]: the styled twin of
    /// [`rtt_text_instance_buffer`](Self::rtt_text_instance_buffer).
    pub rtt_styled_text_instance_buffer:
        Option<InstanceBuffer<crate::backend::buffers::StyledTextInstance>>,

    /// CPU mirror of `rtt_styled_text_instance_buffer` for the current frame,
    /// used by the blurred-shadow coverage pass to partition multi-glyph shadow
    /// runs and compute their tight physical bounds.
    pub rtt_styled_instances: Vec<crate::backend::buffers::StyledTextInstance>,

    /// SDF text rendering pipeline for resolution-independent text
    #[cfg(feature = "text-sdf")]
    pub sdf_text_pipeline: Option<SdfTextPipeline>,

    /// SDF glyph atlas for size-independent caching
    #[cfg(feature = "text-sdf")]
    pub sdf_atlas: Option<AtlasSlot<SdfAtlas>>,

    /// SDF glyph generator for creating MTSDF glyphs
    #[cfg(feature = "text-sdf")]
    pub sdf_generator: Option<SdfGenerator>,

    /// Instance buffer for SDF text rendering: its instance type is its own,
    /// so it cannot share the raster text buffer.
    #[cfg(feature = "text-sdf")]
    pub sdf_text_instance_buffer: Option<InstanceBuffer<crate::backend::buffers::SdfTextInstance>>,

    /// Instance buffer for SDF text rendered into transformed-tree RTTs,
    /// written through its [`AppendWriter`] — the SDF twin of
    /// [`rtt_text_instance_buffer`](Self::rtt_text_instance_buffer).
    /// The shared [`sdf_text_instance_buffer`](Self::sdf_text_instance_buffer)
    /// can't serve these passes: it belongs to the clipped path's single
    /// offset-0 upload, which would clobber appended fade glyphs before the
    /// deferred RTT passes execute.
    #[cfg(feature = "text-sdf")]
    pub rtt_sdf_text_instance_buffer:
        Option<InstanceBuffer<crate::backend::buffers::SdfTextInstance>>,
}

/// Zero-sized stub for [`CompositorResources::text`] when the `text` feature
/// is disabled.
#[cfg(not(feature = "text"))]
pub(crate) struct TextResources;

#[cfg(feature = "text")]
impl TextResources {
    /// Creates uninitialized text resources configured with `state`'s contrast
    /// curve.
    pub(crate) fn from_state(state: &super::state::TextState) -> Self {
        Self {
            text_renderer: None,
            shared_resources: None,
            synced_font_epoch: 0,
            glyph_contrast: state.glyph_contrast,
            glyph_atlas: None,
            color_glyph_atlas: None,
            vibrant_backdrop: None,
            text_instance_buffer: None,
            color_text_instance_buffer: None,
            styled_text_instance_buffer: None,
            glyph_styles: None,
            vibrant_text_instance_buffer: None,
            extra_text_instance_buffer: None,
            rtt_text_instance_buffer: None,
            rtt_styled_text_instance_buffer: None,
            rtt_styled_instances: Vec::new(),
            #[cfg(feature = "text-sdf")]
            sdf_text_pipeline: None,
            #[cfg(feature = "text-sdf")]
            sdf_atlas: None,
            #[cfg(feature = "text-sdf")]
            sdf_generator: None,
            #[cfg(feature = "text-sdf")]
            sdf_text_instance_buffer: None,
            #[cfg(feature = "text-sdf")]
            rtt_sdf_text_instance_buffer: None,
        }
    }

    /// Resets every text instance buffer's append cursor and write log for a
    /// new frame.
    pub(crate) fn begin_frame(&mut self) {
        for buffer in [
            self.text_instance_buffer.as_mut(),
            self.color_text_instance_buffer.as_mut(),
            self.vibrant_text_instance_buffer.as_mut(),
            self.extra_text_instance_buffer.as_mut(),
            self.rtt_text_instance_buffer.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            buffer.begin_frame();
        }
        for buffer in [
            self.styled_text_instance_buffer.as_mut(),
            self.rtt_styled_text_instance_buffer.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            buffer.begin_frame();
        }
        self.rtt_styled_instances.clear();
        #[cfg(feature = "text-sdf")]
        for buffer in [
            self.sdf_text_instance_buffer.as_mut(),
            self.rtt_sdf_text_instance_buffer.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            buffer.begin_frame();
        }
    }

    /// Begins the per-frame glyph style table epoch.
    pub(crate) fn begin_glyph_styles(&mut self) {
        if let Some(glyph_styles) = self.glyph_styles.as_mut() {
            glyph_styles.begin_frame();
        }
    }

    /// Syncs `text_renderer` caches when custom fonts were loaded into
    /// `shared_resources` (or sibling compositors) since this compositor's
    /// last sync.
    pub(crate) fn sync_shared_fonts(&mut self) -> bool {
        if let (Some(shared), Some(tr)) = (&self.shared_resources, &mut self.text_renderer) {
            shared.sync_fonts_for(tr, &mut self.synced_font_epoch)
        } else {
            false
        }
    }

    /// Ends a render call for text atlases, shaper cache, and glyph styles.
    /// Returns `true` if any atlas compacted its GPU texture array so callers
    /// can drop cached bind-group references to the old larger texture.
    pub(crate) fn end_render_call(
        &mut self,
        queue: Option<&wgpu::Queue>,
        fidelity: &mut super::FidelityReport,
    ) -> bool {
        if let Some(glyph_styles) = self.glyph_styles.as_mut() {
            fidelity.note_dropped(
                crate::compositor::Dropped::TableFull,
                glyph_styles.take_dropped(),
            );
        }
        let mut compacted = false;
        if let Some(shared) = &self.shared_resources {
            shared.end_compositor_frame();
        } else {
            if let Some(AtlasSlot::Owned(atlas)) = self.glyph_atlas.as_mut() {
                atlas.end_frame();
                if let Some(q) = queue {
                    compacted |= atlas.compact(q);
                }
            }
            if let Some(AtlasSlot::Owned(atlas)) = self.color_glyph_atlas.as_mut() {
                atlas.end_frame();
                if let Some(q) = queue {
                    compacted |= atlas.compact(q);
                }
            }
            #[cfg(feature = "text-sdf")]
            if let Some(AtlasSlot::Owned(atlas)) = self.sdf_atlas.as_mut() {
                atlas.end_frame();
                if let Some(q) = queue {
                    compacted |= atlas.compact(q);
                }
            }
        }
        if let Some(text_renderer) = self.text_renderer.as_mut() {
            text_renderer.end_frame();
        }
        compacted
    }

    /// Drains skipped and degraded glyph counts into `fidelity`.
    pub(crate) fn drain_fidelity(&mut self, fidelity: &mut super::FidelityReport) {
        if let Some(text) = self.text_renderer.as_mut() {
            let skipped = text.take_skipped_glyphs();
            let stretched = text.take_degraded_glyphs();
            fidelity.note_dropped(super::Dropped::Glyph, skipped);
            fidelity.note_degraded(super::Degraded::Glyph, stretched);
        }
    }

    /// Propagates the display scale factor to the internal text renderer.
    pub(crate) fn set_scale_factor(&mut self, scale: f32) {
        if let Some(text_renderer) = self.text_renderer.as_mut() {
            text_renderer.set_scale_factor(scale);
        }
    }

    /// Returns true if high-level text support is initialized.
    pub(crate) fn has_text_support(&self) -> bool {
        self.text_renderer.is_some()
            && self.glyph_atlas.is_some()
            && self.text_instance_buffer.is_some()
    }

    /// Returns true if SDF text support is initialized.
    #[allow(dead_code)] // Used only when text-sdf feature is enabled
    pub(crate) fn has_sdf_text_support(&self) -> bool {
        #[cfg(feature = "text-sdf")]
        {
            self.sdf_text_pipeline.is_some()
                && self.sdf_atlas.is_some()
                && self.sdf_generator.is_some()
                && self.sdf_text_instance_buffer.is_some()
        }
        #[cfg(not(feature = "text-sdf"))]
        {
            false
        }
    }
}

#[cfg(not(feature = "text"))]
impl TextResources {
    #[inline]
    pub(crate) fn from_state(_state: &super::state::TextState) -> Self {
        Self
    }

    #[inline]
    pub(crate) fn begin_frame(&mut self) {}

    #[inline]
    pub(crate) fn begin_glyph_styles(&mut self) {}

    #[inline]
    pub(crate) fn end_render_call(
        &mut self,
        _queue: Option<&wgpu::Queue>,
        _fidelity: &mut super::FidelityReport,
    ) -> bool {
        false
    }

    #[inline]
    pub(crate) fn drain_fidelity(&mut self, _fidelity: &mut super::FidelityReport) {}

    #[inline]
    pub(crate) fn set_scale_factor(&mut self, _scale: f32) {}

    #[inline]
    pub(crate) fn has_text_support(&self) -> bool {
        false
    }

    #[inline]
    #[allow(dead_code)]
    pub(crate) fn has_sdf_text_support(&self) -> bool {
        false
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

    /// Render target manager for flat-path offscreen textures (lazy-created).
    ///
    /// Clipped-path frames render into [`clipped_scene_target`](Self::clipped_scene_target)
    /// and leave this `None`, avoiding a 20–56 MB idle VRAM allocation at
    /// Retina / 4K / 5K while preserving `RenderTargetManager`'s public
    /// `scene: RenderTarget` field.
    pub render_targets: Option<RenderTargetManager>,

    /// Surface/compositor texture format configured at initialization.
    pub(crate) surface_format: wgpu::TextureFormat,

    /// Tracked physical dimensions for lazy flat-path [`render_targets`](Self::render_targets)
    /// allocation and deferred resize.
    pub(crate) render_target_size: (u32, u32),

    /// Instance buffer for background quads (Pass 1a/1b - scene rendering).
    ///
    /// Separate from foreground to prevent buffer overwrites between passes.
    /// Bound via `.slice()` fresh each frame — no bind group holds a long-lived
    /// reference — so the reallocation signal returned by an upload can be dropped.
    pub background_buffer: InstanceBuffer,

    /// Instance buffer for foreground quads (Pass 4 - overlay rendering).
    ///
    /// Separate from background to prevent buffer overwrites between passes.
    pub foreground_buffer: InstanceBuffer,

    /// Instance buffer for solid backdrop regions (reduced transparency path).
    ///
    /// Used when accessibility settings request no blur effects.
    /// Bound via `.slice()` fresh each frame — like `background_buffer`, its
    /// upload reallocation signal can be dropped.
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

    /// Pooled staging belt for per-frame uniform, style, and instance uploads.
    pub(crate) staging_uploader: crate::backend::staging::StagingUploader,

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
    /// Separate from `render_targets.depth_stencil`, which is the auto-backdrop
    /// path's and resizes with its scene target.
    pub clip_stencil_buffer: Option<DepthStencilBuffer>,

    /// Primary scene render target for the clipped rendering path, sized to
    /// exact physical pixels.
    ///
    /// The clipped path renders the frame here and then blits the result
    /// verbatim to the caller's target, whose size and format it takes, where
    /// `render_targets.scene` follows `Compositor::resize`. Lazily created
    /// when `render_clipped_quads` is first called; recreated when the
    /// destination's size or format changes.
    pub clipped_scene_target: Option<crate::backend::render_targets::RenderTarget>,
    /// Non-sRGB alias view over [`clipped_scene_target`](Self::clipped_scene_target)
    /// when its format is sRGB, letting gamma-space backdrop captures average
    /// encoded bytes in hardware.
    pub(crate) clipped_scene_raw_view: Option<wgpu::TextureView>,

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

    /// RGBA color glyph rendering pipeline (lazily created on first color glyph
    /// or when prewarmed via `Pipeline::ColorText`)
    pub color_text_pipeline: Option<ColorTextPipeline>,

    /// Styled text pipeline (outlines and shadows)
    pub styled_text_pipeline: Option<StyledTextPipeline>,

    /// Vibrant text pipeline (backdrop-aware text)
    pub vibrant_text_pipeline: Option<VibrantTextPipeline>,

    /// Per-region blur target pool for artifact-free multi-region rendering
    pub region_blur_pool: Option<RegionBlurPool>,

    /// Scratch textures for alpha-masked sets.
    pub alpha_mask_targets: AlphaMaskTargets,

    /// Reusable backdrop-snapshot texture for shader-composited CSS blend modes.
    pub(crate) blend_backdrop: crate::compositor::blend_draw::BlendBackdropScratch,

    /// Pool of `Rgba16Float`/render-format targets for the layer-filter arm.
    /// Each filtered element needs three exact-size targets (the subtree RTT plus
    /// two blur ping-pongs), so this is a `ViewTreeTargetPool` (which hands out
    /// exact-size targets via `acquire`, matching each RTT viewport to its
    /// texture). Lazily created in the filter dispatch arm at the compositor
    /// render format — the format the SDF/text pipelines already target, so the
    /// subtree pass validates and the premult composite reads it back correctly.
    pub layer_filter_pool: Option<ViewTreeTargetPool>,

    /// Premultiplied-alpha composite for the layer-filter arm: blends a filtered
    /// layer's RTT back into the scene with `PREMULTIPLIED_ALPHA_BLENDING`, scaling
    /// all four channels by the inherited ancestor clip ("filter first, ancestor
    /// clip second"). Lazily built for the composite-target (scene) format.
    pub layer_filter_composite: Option<PremultCompositePipeline>,

    /// Premultiplied colour-matrix pass for a layer-filter chain's `Color` segments
    /// (`grayscale`/`saturate`/`invert`/…). The layer working buffer is premultiplied,
    /// so this is [`ColorMatrixPipeline::new_premultiplied`] — it unpremultiplies,
    /// applies the matrix, and re-premultiplies by the output alpha (§5.8), unlike the
    /// straight whole-frame `color_matrix_pipeline`. Lazily built at the compositor
    /// render format (the layer RTT format), beside `layer_filter_composite`.
    pub layer_filter_color: Option<ColorMatrixPipeline>,

    /// Drop-shadow composite pass for a layer-filter chain's `DropShadow`
    /// segments: samples the Gaussian-blurred working buffer at `uv − offset`
    /// (its premultiplied alpha is the blurred coverage), tints it with the
    /// shadow colour, and composites the untouched content OVER it. Lazily
    /// built at the compositor render format, beside `layer_filter_color`.
    pub layer_filter_shadow: Option<DropShadowPipeline>,

    /// Mip-pyramid passes for a layer-filter chain's `ProgressiveBlur`
    /// segments: a downsample chain over the working buffer's mip levels and
    /// a per-pixel level-of-detail resolve. Lazily built at the compositor
    /// render format, beside `layer_filter_shadow`.
    pub layer_filter_pyramid: Option<MipPyramidPipeline>,

    /// Texture-based alpha/luminance mask evaluation and premultiplied
    /// application pass for layer-masked subtrees. Lazily built at the
    /// compositor render format on first `texture_mask` or `View::mask` use.
    pub layer_filter_texture_mask: Option<crate::backend::pipelines::TextureMaskPipeline>,

    /// Scratch target pool for rendering [`View::mask`](crate::View::mask)
    /// mask subtrees into an element-sized offscreen RTT before applying them
    /// through [`layer_filter_texture_mask`](Self::layer_filter_texture_mask).
    pub view_mask_pool: Option<ViewTreeTargetPool>,

    /// Mip-pyramid passes for a ramped backdrop region, at the region blur
    /// pool's format (which can differ from the layer-filter render format).
    /// Built by the `MipPyramid` pre-warm or on first ramped region.
    pub backdrop_pyramid: Option<MipPyramidPipeline>,

    /// Pool of render-format targets an
    /// [`IsolatedLayer`](crate::layout::IsolatedLayer) sum's layers flatten
    /// into, one at a time. Sized with `acquire` for the same reason the
    /// filter pool is — each target *is* a viewport.
    pub isolation_scratch: Option<ViewTreeTargetPool>,

    /// Pool of the accumulations an isolation sum's weighted layers add up
    /// in, at the compositor's `ISOLATION_SUM_FORMAT`: wider than the 8-bit
    /// render format, which would round the sum after each layer.
    pub isolation_sums: Option<ViewTreeTargetPool>,

    /// Weighted **addition** of a premultiplied layer into the isolation
    /// accumulation — `plus-lighter`. The sibling of
    /// [`layer_filter_composite`](Self::layer_filter_composite), differing only
    /// in blend state; the sum then composites into the scene through that
    /// source-over one. Lazily built at the accumulation's format.
    pub isolation_add: Option<PremultCompositePipeline>,

    /// High-level text rendering resources (zero-sized stub when the `text`
    /// feature is disabled).
    pub(crate) text: TextResources,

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

    /// Non-sRGB alias view for feedback texture A (for gamma-space backdrop capture).
    pub(crate) feedback_raw_view_a: Option<wgpu::TextureView>,

    /// Non-sRGB alias view for feedback texture B (for gamma-space backdrop capture).
    pub(crate) feedback_raw_view_b: Option<wgpu::TextureView>,

    // === Post-processing filter resources ===
    /// Colour-matrix filter pipeline for whole-output / per-element colour
    /// filters (brightness, grayscale, sepia, hue-rotate, …). `None` until a
    /// [`PipelineSet`] containing [`Pipeline::ColorMatrix`] is pre-warmed.
    pub color_matrix_pipeline: Option<ColorMatrixPipeline>,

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
    /// Allocates the core GPU resources shared by every compositor construction
    /// path (`new_with_options`, `prewarm_pipelines`, `from_device`, `initialize`)
    /// and initializes all lazy / optional pipelines, pools, and text buffers to `None`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_core(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        buffer_capacity: usize,
        solid_region_capacity: usize,
        text: TextResources,
    ) -> Result<Self, crate::CompositorError> {
        let sdf_pipeline = SdfPipeline::new(device, queue, surface_format);
        let blit_pipeline = BlitPipeline::new(device, surface_format);
        Self::new_core_with_pipelines(
            device,
            sdf_pipeline,
            blit_pipeline,
            width,
            height,
            surface_format,
            buffer_capacity,
            solid_region_capacity,
            text,
        )
    }

    /// Variant of [`new_core`](Self::new_core) accepting pre-built core
    /// pipelines (used when startup compiles `SdfPipeline` and `BlitPipeline`
    /// concurrently on worker threads).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_core_with_pipelines(
        device: &wgpu::Device,
        sdf_pipeline: SdfPipeline,
        blit_pipeline: BlitPipeline,
        width: u32,
        height: u32,
        surface_format: wgpu::TextureFormat,
        buffer_capacity: usize,
        solid_region_capacity: usize,
        text: TextResources,
    ) -> Result<Self, crate::CompositorError> {
        // Separate instance buffers per render stage prevent overwrites between passes.
        let background_buffer = InstanceBuffer::new(device, buffer_capacity, "lumina_background");
        let foreground_buffer = InstanceBuffer::new(device, buffer_capacity, "lumina_foreground");
        let solid_region_buffer =
            InstanceBuffer::new(device, solid_region_capacity, "lumina_solid_regions");
        let rtt_buffer = InstanceBuffer::new(device, buffer_capacity, "lumina_rtt");

        // Validate initial dimensions up front without eagerly allocating the
        // flat-path scene target texture; clipped-path frames never need it.
        allocate::check_texture_side(device, Some("Scene Target"), width, height)?;

        fn init_err(e: impl std::fmt::Display) -> crate::CompositorError {
            crate::CompositorError::InitializationFailed(e.to_string())
        }
        let materials = MaterialCache::new(device).map_err(init_err)?;
        let gradients = GradientBuffer::new(device).map_err(init_err)?;
        let polygons = PolygonBuffer::new(device).map_err(init_err)?;
        let styles = crate::backend::style_buffer::StyleBuffer::new(device).map_err(init_err)?;

        let materials_gradients_bind_group = sdf_pipeline.create_materials_gradients_bind_group(
            device,
            materials.gpu_buffer(),
            gradients.gpu_buffer(),
            gradients.stops_gpu_buffer(),
            polygons.gpu_buffer(),
            polygons.vertices_gpu_buffer(),
            styles.gpu_buffer(),
            materials.shadow_gpu_buffer(),
        );

        Ok(Self {
            sdf_pipeline,
            blit_pipeline,
            render_targets: None,
            surface_format,
            render_target_size: (width, height),
            background_buffer,
            foreground_buffer,
            solid_region_buffer,
            rtt_buffer,
            materials,
            gradients,
            polygons,
            styles,
            staging_uploader: crate::backend::staging::StagingUploader::new(device),
            materials_gradients_bind_group,
            sdf_stencil_write: None,
            sdf_stencil_test: None,
            clip_stencil_buffer: None,
            clipped_scene_target: None,
            clipped_scene_raw_view: None,
            sdf_mask_write: None,
            masked_blit: None,
            alpha_mask_targets: AlphaMaskTargets::new(surface_format),
            blend_backdrop: crate::compositor::blend_draw::BlendBackdropScratch::new(),
            layer_filter_pool: None,
            isolation_scratch: None,
            isolation_sums: None,
            isolation_add: None,
            layer_filter_composite: None,
            layer_filter_color: None,
            layer_filter_shadow: None,
            layer_filter_pyramid: None,
            layer_filter_texture_mask: None,
            view_mask_pool: None,
            backdrop_pyramid: None,
            blur_pipeline: None,
            kawase_pipeline: None,
            dual_filter_pipeline: None,
            material_pipeline: None,
            text_pipeline: None,
            color_text_pipeline: None,
            styled_text_pipeline: None,
            vibrant_text_pipeline: None,
            region_blur_pool: None,
            text,
            feedback_pipeline: None,
            feedback_texture_a: None,
            feedback_texture_b: None,
            feedback_view_a: None,
            feedback_view_b: None,
            feedback_raw_view_a: None,
            feedback_raw_view_b: None,
            color_matrix_pipeline: None,
            view_tree_targets: ViewTreeTargetPool::unbounded(surface_format),
        })
    }

    /// Updates tracked dimensions and resizes any active flat-path auxiliary
    /// targets without eagerly allocating [`render_targets`](Self::render_targets)
    /// or reallocating its scene target.
    pub(crate) fn resize_render_targets_deferred(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<(), OverDeviceLimit> {
        if width == 0 || height == 0 {
            return Ok(());
        }
        allocate::check_texture_side(device, Some("Scene Target"), width, height)?;
        self.render_target_size = (width, height);
        if let Some(ref mut render_targets) = self.render_targets {
            render_targets.resize_deferred(device, width, height)?;
        }
        Ok(())
    }

    /// Ensures the flat-path [`render_targets`](Self::render_targets) manager
    /// exists and its `scene` target matches the current dimensions.
    pub(crate) fn ensure_render_targets(
        &mut self,
        device: &wgpu::Device,
    ) -> Result<&mut RenderTargetManager, OverDeviceLimit> {
        let (width, height) = self.render_target_size;
        if let Some(ref mut render_targets) = self.render_targets {
            render_targets.ensure_scene_sized(device)?;
            return Ok(render_targets);
        }
        let targets = RenderTargetManager::new(device, width, height, self.surface_format)?;
        Ok(self.render_targets.insert(targets))
    }

    /// Uploads the material, gradient and polygon tables (and the style
    /// table when `styles` is set, which is only after a quad upload has
    /// filled it) and rebinds what reads them: the SDF pipeline's bind
    /// group when a buffer moved, and the material pipeline's polygon
    /// binding whenever the polygon data changed at all. That pipeline
    /// starts on an empty placeholder, and a polygon-shaped backdrop
    /// region composites through it, so every render path syncs here.
    pub(crate) fn sync_tables(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        styles: bool,
    ) -> Result<(), crate::CompositorError> {
        fn fail(e: impl std::fmt::Display) -> crate::CompositorError {
            crate::CompositorError::RenderFailed(e.to_string())
        }
        let mat_sync = self.materials.sync(device, queue).map_err(fail)?;
        let grad_sync = self.gradients.sync(device, queue).map_err(fail)?;
        let poly_sync = self.polygons.sync(device, queue).map_err(fail)?;
        let mut rebuild = mat_sync.needs_bind_group_rebuild()
            || grad_sync.needs_bind_group_rebuild()
            || poly_sync.needs_bind_group_rebuild();
        if styles {
            rebuild |= self
                .styles
                .sync(device, queue)
                .map_err(fail)?
                .needs_bind_group_rebuild();
        }
        if rebuild {
            self.materials_gradients_bind_group =
                self.sdf_pipeline.create_materials_gradients_bind_group(
                    device,
                    self.materials.gpu_buffer(),
                    self.gradients.gpu_buffer(),
                    self.gradients.stops_gpu_buffer(),
                    self.polygons.gpu_buffer(),
                    self.polygons.vertices_gpu_buffer(),
                    self.styles.gpu_buffer(),
                    self.materials.shadow_gpu_buffer(),
                );
        }
        if !matches!(poly_sync, crate::backend::SyncResult::NoChanges)
            && let Some(ref mut material_pipeline) = self.material_pipeline
        {
            material_pipeline.update_polygon_buffer(
                device,
                self.polygons.gpu_buffer(),
                self.polygons.vertices_gpu_buffer(),
            );
        }
        Ok(())
    }

    /// Syncs the style buffer to the GPU and rebuilds the shared
    /// materials/gradients/styles bind group if the buffer reallocated.
    ///
    /// Called after quad upload populates `styles` via `compact()`, when
    /// materials/gradients/polygons were already synced earlier in the frame.
    pub(crate) fn sync_styles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), crate::CompositorError> {
        let style_sync = self
            .styles
            .sync(device, queue)
            .map_err(|e| crate::CompositorError::RenderFailed(e.to_string()))?;
        if style_sync.needs_bind_group_rebuild() {
            self.rebuild_materials_gradients_bind_group(device);
        }
        Ok(())
    }

    /// Like [`sync_styles`](Self::sync_styles), staging changed style rows
    /// through `staging_uploader` onto `encoder`.
    pub(crate) fn sync_styles_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), crate::CompositorError> {
        let style_sync = self
            .styles
            .sync_staged(device, queue, encoder, &mut self.staging_uploader)
            .map_err(|e| crate::CompositorError::RenderFailed(e.to_string()))?;
        if style_sync.needs_bind_group_rebuild() {
            self.rebuild_materials_gradients_bind_group(device);
        }
        Ok(())
    }

    fn rebuild_materials_gradients_bind_group(&mut self, device: &wgpu::Device) {
        self.materials_gradients_bind_group =
            self.sdf_pipeline.create_materials_gradients_bind_group(
                device,
                self.materials.gpu_buffer(),
                self.gradients.gpu_buffer(),
                self.gradients.stops_gpu_buffer(),
                self.polygons.gpu_buffer(),
                self.polygons.vertices_gpu_buffer(),
                self.styles.gpu_buffer(),
                self.materials.shadow_gpu_buffer(),
            );
    }

    /// The color glyph pipeline, created on first color glyph or when
    /// prewarmed via [`Pipeline::ColorText`](crate::backend::pipelines::Pipeline::ColorText).
    #[cfg(feature = "text")]
    pub fn ensure_color_text_pipeline(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &ColorTextPipeline {
        let format = self.sdf_pipeline.surface_format();
        self.color_text_pipeline
            .get_or_insert_with(|| ColorTextPipeline::new(device, queue, format))
    }

    /// The vibrant text pipeline, created on first use.
    ///
    /// Vibrant text is a per-text style, not a renderer mode, so nothing
    /// opts in ahead of time: the first vibrant draw builds the pipeline
    /// (`Compositor::ready_vibrant_draw`, which every vibrant draw calls).
    /// Prewarming via
    /// [`Pipeline::VibrantText`](crate::backend::pipelines::Pipeline::VibrantText)
    /// remains available to avoid a first-use hitch.
    pub fn ensure_vibrant_text_pipeline(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> &VibrantTextPipeline {
        self.vibrant_text_pipeline.get_or_insert_with(|| {
            let pipeline = VibrantTextPipeline::new_with_queue(
                device,
                queue,
                self.sdf_pipeline.surface_format(),
            );
            pipeline.init_vertex_buffer(queue);
            pipeline
        })
    }

    /// The backdrop pyramid pipeline, created on first ramped region at the
    /// region blur pool's format. Prewarming via
    /// [`Pipeline::MipPyramid`](crate::backend::pipelines::Pipeline::MipPyramid)
    /// avoids the first-use hitch.
    pub fn ensure_backdrop_pyramid(&mut self, device: &wgpu::Device) -> &MipPyramidPipeline {
        let format = self
            .region_blur_pool
            .as_ref()
            .map(|pool| pool.format())
            .unwrap_or_else(|| self.sdf_pipeline.surface_format());
        self.backdrop_pyramid
            .get_or_insert_with(|| MipPyramidPipeline::new(device, format))
    }

    /// Backdrop regions this frame can actually blur and composite.
    ///
    /// A region needs both a blur workspace in the pool *and* a uniform slot in
    /// the material pipeline, so the budget is the smaller of the two. They can
    /// disagree: the pool rounds its texture-array capacity up to a bucket (4,
    /// 8, 16), so a compositor configured for 12 regions holds 16 blur layers
    /// but only 12 uniform slots. Taking the pool's word alone would over-admit
    /// regions the composite pass has nowhere to draw.
    ///
    /// Zero when either half is absent — nothing can be composited.
    pub(crate) fn backdrop_region_capacity(&self) -> usize {
        match (&self.region_blur_pool, &self.material_pipeline) {
            (Some(pool), Some(pipeline)) => pool.capacity().min(pipeline.max_regions()),
            _ => 0,
        }
    }

    /// Uploads the glyph style rows added since the last call. Called
    /// wherever outlined or distance-field glyph instances are uploaded: the
    /// passes recorded after it read the rows those instances name.
    #[cfg(feature = "text")]
    pub(crate) fn sync_glyph_styles(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        if let Some(table) = self.text.glyph_styles.as_mut() {
            table.sync(device, queue)?;
        }
        Ok(())
    }

    /// Like [`sync_glyph_styles`](Self::sync_glyph_styles), staging changed
    /// rows through `staging_uploader` onto `encoder`.
    #[cfg(feature = "text")]
    pub(crate) fn sync_glyph_styles_staged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), crate::backend::OverDeviceLimit> {
        if let Some(table) = self.text.glyph_styles.as_mut() {
            table.sync_staged(device, queue, encoder, &mut self.staging_uploader)?;
        }
        Ok(())
    }

    /// Prepares every owned instance buffer for a new frame.
    ///
    /// Resets each [`InstanceBuffer`]'s [`AppendWriter`] cursor to 0 and clears
    /// its debug overlapping-write log. Call this once at the top of every
    /// render entry point, before any GPU writes — it is the per-frame reset
    /// that lets [`TrackedBuffer`] tell apart "two writers clobbering each other
    /// this frame" (a bug) from "the same buffer rewritten next frame" (fine).
    ///
    /// RTT passes write `rtt_buffer` *before* the terminal render call that
    /// invokes this; that ordering is deliberate. Multiple RTT passes in one
    /// frame append at the cursor (one range per pass — several transformed
    /// trees can render in a single frame), so an overlap trips the wire only if a
    /// writer bypasses the append discipline.
    pub fn begin_frame(&mut self) {
        self.background_buffer.begin_frame();
        self.foreground_buffer.begin_frame();
        self.solid_region_buffer.begin_frame();
        self.rtt_buffer.begin_frame();
        self.text.begin_frame();
    }

    /// Rewinds every pipeline's per-frame `UniformSlotPool` at the start of a
    /// new submission epoch (`prepare_frame_styles` / `prepare_frame_resources`).
    pub(crate) fn reset_uniform_pools(&self) {
        self.sdf_pipeline.reset_uniform_pool();
        self.blit_pipeline.reset_uniform_pool();
        if let Some(ref p) = self.masked_blit {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.layer_filter_composite {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.isolation_add {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.layer_filter_color {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.color_matrix_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.layer_filter_shadow {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.layer_filter_pyramid {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.layer_filter_texture_mask {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.backdrop_pyramid {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.blur_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.text_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.styled_text_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.color_text_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.vibrant_text_pipeline {
            p.reset_uniform_pool();
        }
        #[cfg(feature = "text-sdf")]
        if let Some(ref p) = self.text.sdf_text_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.kawase_pipeline {
            p.reset_uniform_pool();
        }
        if let Some(ref p) = self.dual_filter_pipeline {
            p.reset_uniform_pool();
        }
    }

    /// Clears cached source `TextureView` bind groups on the blur pipelines when
    /// `RegionBlurPool` reallocates its backing texture arrays.
    pub(crate) fn clear_blur_bind_group_caches(&self) {
        if let Some(ref p) = self.kawase_pipeline {
            p.clear_bind_group_cache();
        }
        if let Some(ref p) = self.dual_filter_pipeline {
            p.clear_bind_group_cache();
        }
    }

    /// Checks if a specific pipeline is available.
    pub fn has_pipeline(&self, pipeline: Pipeline) -> bool {
        match pipeline {
            Pipeline::Sdf => true,  // Always present (required)
            Pipeline::Blit => true, // Always present (required)
            Pipeline::Blur => self.blur_pipeline.is_some(),
            Pipeline::Kawase => self.kawase_pipeline.is_some(),
            Pipeline::DualFilter => self.dual_filter_pipeline.is_some(),
            Pipeline::Material => self.material_pipeline.is_some(),
            Pipeline::Text => self.text_pipeline.is_some(),
            Pipeline::ColorText => self.color_text_pipeline.is_some(),
            Pipeline::StyledText => self.styled_text_pipeline.is_some(),
            Pipeline::VibrantText => self.vibrant_text_pipeline.is_some(),
            Pipeline::Feedback => self.feedback_pipeline.is_some(),
            Pipeline::ColorMatrix => self.color_matrix_pipeline.is_some(),
            Pipeline::MipPyramid => self.backdrop_pyramid.is_some(),
            #[cfg(feature = "text-sdf")]
            Pipeline::SdfText => self.text.sdf_text_pipeline.is_some(),
        }
    }

    /// Returns true if SDF text support is enabled.
    ///
    /// When enabled, text with `.scalable()` will be rendered using the SDF pipeline
    /// for resolution-independent scaling.
    #[allow(dead_code)] // Used only when text-sdf feature is enabled
    pub fn has_sdf_text_support(&self) -> bool {
        self.text.has_sdf_text_support()
    }

    /// Returns true if high-level text support is enabled.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered in `render()`.
    ///
    /// Returns `false` when the `text` feature is not enabled.
    pub fn has_text_support(&self) -> bool {
        self.text.has_text_support()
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

    /// Replaces the feedback textures with a pair at `width` × `height`.
    pub(crate) fn create_feedback_textures(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<(), OverDeviceLimit> {
        let [(texture_a, view_a, raw_a), (texture_b, view_b, raw_b)] =
            feedback_textures(device, width, height, format)?;
        self.feedback_texture_a = Some(texture_a);
        self.feedback_texture_b = Some(texture_b);
        self.feedback_view_a = Some(view_a);
        self.feedback_view_b = Some(view_b);
        self.feedback_raw_view_a = raw_a;
        self.feedback_raw_view_b = raw_b;
        Ok(())
    }
}

/// The feedback effect's ping-pong textures, A then B, each with its view and
/// optional non-sRGB alias view, at the frame's `width` × `height`.
pub(crate) fn feedback_textures(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> Result<[(wgpu::Texture, wgpu::TextureView, Option<wgpu::TextureView>); 2], OverDeviceLimit> {
    let raw_format = allocate::non_srgb_view_format(device, format);
    let view_formats: &[wgpu::TextureFormat] = match &raw_format {
        Some(fmt) => std::slice::from_ref(fmt),
        None => &[],
    };
    let texture = |label| -> Result<_, OverDeviceLimit> {
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats,
                texture_binding_view_dimension: None,
            },
        )?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let raw_view = raw_format.map(|fmt| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("Lumina Feedback Texture (Raw)"),
                format: Some(fmt),
                ..Default::default()
            })
        });
        Ok((texture, view, raw_view))
    };
    Ok([
        texture("Lumina Feedback Texture A")?,
        texture("Lumina Feedback Texture B")?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pooled_target_size_has_a_minimum() {
        assert_eq!(pooled_target_size(1), 64);
        assert_eq!(pooled_target_size(32), 64);
        assert_eq!(pooled_target_size(63), 64);
    }

    #[test]
    fn pooled_target_size_keeps_powers_of_two() {
        assert_eq!(pooled_target_size(64), 64);
        assert_eq!(pooled_target_size(128), 128);
        assert_eq!(pooled_target_size(256), 256);
        assert_eq!(pooled_target_size(512), 512);
    }

    #[test]
    fn pooled_target_size_rounds_up() {
        assert_eq!(pooled_target_size(65), 128);
        assert_eq!(pooled_target_size(100), 128);
        assert_eq!(pooled_target_size(200), 256);
        assert_eq!(pooled_target_size(380), 512);
        assert_eq!(pooled_target_size(513), 1024);
    }

    #[test]
    fn pool_starts_empty() {
        let pool = ViewTreeTargetPool::unbounded(wgpu::TextureFormat::Bgra8Unorm);
        assert_eq!(pool.idle_count(), 0);
    }

    /// Acquires one exact `size` target and releases it.
    fn cycle(pool: &mut ViewTreeTargetPool, device: &wgpu::Device, size: u32) {
        pool.acquire(device, size, size, 1).expect("a target");
        pool.release_active();
    }

    #[test]
    fn released_targets_serve_the_next_acquisition() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 3);
        pool.set_idle_limit(IdleLimit::Targets(12));
        for _ in 0..3 {
            pool.acquire(device, 100, 50, 1).expect("a target");
        }
        assert_eq!(
            pool.acquire(device, 100, 50, 1),
            Err(AcquireError::Exhausted(3))
        );
        pool.release_active();
        assert_eq!(pool.idle_count(), 3);

        for _ in 0..3 {
            pool.acquire(device, 100, 50, 1).expect("a released target");
        }
        assert_eq!(pool.idle_count(), 0, "the released targets were reused");
        pool.release_active();
        assert_eq!(pool.idle_count(), 3, "and none were created beside them");
    }

    #[test]
    fn a_target_limit_keeps_the_most_recently_released_unused() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 1);
        pool.set_idle_limit(IdleLimit::Targets(1));
        for size in [10, 20, 30] {
            cycle(&mut pool, device, size);
        }
        pool.end_frame();
        assert_eq!(pool.idle_count(), 3, "the frame used all three");

        pool.end_frame();
        assert_eq!(pool.idle_count(), 1);
        pool.acquire(device, 30, 30, 1).expect("a target");
        assert_eq!(pool.idle_count(), 0, "the 30 px target was kept");
    }

    /// The pool's idle texels, every mip level counted.
    fn idle_texels(pool: &ViewTreeTargetPool) -> u64 {
        pool.idle.iter().map(|idle| idle.target.texels()).sum()
    }

    #[test]
    fn a_texel_limit_drops_the_least_recently_released_unused_first() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 1);
        pool.set_idle_limit(IdleLimit::Texels(450));
        for size in [10, 20, 30] {
            cycle(&mut pool, device, size);
        }
        pool.end_frame();
        assert_eq!(idle_texels(&pool), 1_400, "the frame used all three");

        cycle(&mut pool, device, 30);
        pool.end_frame();
        assert_eq!(
            idle_texels(&pool),
            900 + 400,
            "of the unused 10 and 20 px targets, the 20 px one fits"
        );

        pool.end_frame();
        assert_eq!(idle_texels(&pool), 0, "neither unused target fits now");
    }

    #[test]
    fn the_targets_a_frame_used_are_kept_past_any_limit() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 3);
        pool.set_idle_limit(IdleLimit::Texels(0));
        cycle(&mut pool, device, 10);
        for _ in 0..3 {
            pool.acquire(device, 40, 40, 1).expect("a target");
        }
        pool.end_frame();
        assert_eq!(idle_texels(&pool), 100 + 3 * 1_600);
    }

    /// Idle targets are dropped only as a frame ends, so one last frame used
    /// waits for this frame's acquisitions however late they come.
    #[test]
    fn last_frames_targets_wait_for_this_frames_acquisitions() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 1);
        pool.set_idle_limit(IdleLimit::Texels(0));
        for size in [30, 10] {
            cycle(&mut pool, device, size);
        }
        pool.end_frame();

        cycle(&mut pool, device, 30);
        assert_eq!(
            pool.idle_count(),
            2,
            "releasing the 30 px target kept the 10"
        );
        pool.acquire(device, 10, 10, 1).expect("a target");
        assert_eq!(pool.idle_count(), 1, "which served the acquisition");
    }

    #[test]
    fn a_texel_limit_counts_every_mip_level() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 1);
        pool.set_idle_limit(IdleLimit::Texels(16 + 4));
        pool.acquire(device, 4, 4, 3).expect("a target");
        pool.end_frame();
        cycle(&mut pool, device, 1);
        pool.end_frame();
        assert_eq!(
            idle_texels(&pool),
            1,
            "a 4×4 chain of three levels holds 21 texels, past the limit"
        );
    }

    #[test]
    fn idle_targets_expire_after_unused_frames() {
        let ctx = test_context();
        let device = ctx.device();
        let mut pool = ViewTreeTargetPool::with_capacity(wgpu::TextureFormat::Bgra8Unorm, 1);
        pool.acquire(device, 10, 10, 1).expect("a target");
        for _ in 0..MAX_IDLE_FRAMES {
            pool.end_frame();
        }
        assert_eq!(pool.idle_count(), 1);

        // Reuse restarts its age.
        cycle(&mut pool, device, 10);
        for _ in 0..MAX_IDLE_FRAMES {
            pool.end_frame();
        }
        assert_eq!(pool.idle_count(), 1);
        pool.end_frame();
        assert_eq!(pool.idle_count(), 0);
    }

    // =========================================================================
    // AlphaMaskTargets tests
    // =========================================================================

    /// The pool rounds sides up to a power of two through 256 px and 256 px
    /// buckets above that, never past the device's side; a side already past
    /// it is left for the device to refuse.
    #[test]
    fn alpha_mask_rounding_stays_within_the_device() {
        assert_eq!(
            AlphaMaskTargets::texture_dims_for(3000, 100, 4096),
            (3072, 128)
        );
        assert_eq!(
            AlphaMaskTargets::texture_dims_for(3000, 10, 3500),
            (3072, 64)
        );
        assert_eq!(
            AlphaMaskTargets::texture_dims_for(1050, 1250, 4096),
            (1280, 1280)
        );
        assert_eq!(
            AlphaMaskTargets::texture_dims_for(5000, 64, 4096),
            (5000, 64)
        );
    }

    /// Each pool's targets out and waiting, content and masks alike.
    fn pair_counts(targets: &AlphaMaskTargets) -> [(usize, usize); 2] {
        [&targets.content, &targets.masks].map(|pool| (pool.active.len(), pool.idle_count()))
    }

    /// Each acquisition releases the previous set's pair, so masks share it
    /// and a frame of a hundred holds one.
    #[test]
    fn alpha_masks_hold_one_pair_however_many_a_frame_draws() {
        let ctx = test_context();
        let device = ctx.device();
        let mut targets = AlphaMaskTargets::new(wgpu::TextureFormat::Bgra8Unorm);
        for i in 0..100 {
            let pair = targets.acquire(device, 20 + i % 30, 40).expect("a pair");
            assert_eq!((pair.width, pair.height), (64, 64));
        }
        assert_eq!(pair_counts(&targets), [(1, 0); 2]);
    }

    /// A pooled target larger than the request must not be reused: the
    /// backdrop uniform prep sizes its transform by `texture_dims_for` before
    /// acquiring, so a bigger leftover would composite at the wrong scale
    /// (the workshop's dropdown mask, then a small panel mask, tripped the
    /// size assertion in the layer-target path).
    #[test]
    fn alpha_masks_reuse_their_exact_bucket_only() {
        let ctx = test_context();
        let device = ctx.device();
        let mut targets = AlphaMaskTargets::new(wgpu::TextureFormat::Bgra8Unorm);

        let large = targets.acquire(device, 500, 250).expect("large pair");
        assert_eq!((large.width, large.height), (512, 256));

        let small = targets.acquire(device, 128, 64).expect("small pair");
        assert_eq!(
            (small.width, small.height),
            (128, 64),
            "a larger pooled target must not stand in for a smaller bucket"
        );
        assert_eq!(pair_counts(&targets), [(1, 1); 2], "the large pair waits");

        targets.acquire(device, 500, 250).expect("large pair");
        let again = targets.acquire(device, 100, 60).expect("same bucket");
        assert_eq!((again.width, again.height), (128, 64));
        assert_eq!(
            pair_counts(&targets),
            [(1, 1); 2],
            "each bucket is reused, not recreated"
        );
    }

    #[test]
    fn alpha_masks_keep_a_frames_pairs_and_let_go_of_unused_ones() {
        let ctx = test_context();
        let device = ctx.device();
        let mut targets = AlphaMaskTargets::new(wgpu::TextureFormat::Bgra8Unorm);
        targets.acquire(device, 500, 250).expect("large pair");
        targets.acquire(device, 100, 60).expect("small pair");
        targets.end_frame(IdleLimit::Texels(0));
        assert_eq!(pair_counts(&targets), [(0, 2); 2], "the frame used both");

        targets.end_frame(IdleLimit::Texels(0));
        assert_eq!(pair_counts(&targets), [(0, 0); 2], "the next used neither");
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
            clip_rect: crate::backend::buffers::NO_CLIP,
        }
    }

    #[test]
    fn dirty_ranges_empty_slices() {
        let ranges = compute_dirty_ranges::<CompactInstance>(&[], &[]);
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
        let config = HeadlessConfig::new(64, 64).software();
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
    fn upload_delta_after_another_write_writes_in_full() {
        // Once `upload` or an append has written over what `upload_delta`
        // last wrote, the same data again is not what the buffer holds.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 16, "test_delta_after_write");
        let a: Vec<CompactInstance> = (0..4).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let b: Vec<CompactInstance> = (0..4).map(|i| make_instance(i as f32, 9.0, 0.0)).collect();

        buffer.upload_delta(device, queue, &a);
        buffer.begin_frame();
        buffer.upload(device, queue, &b);
        buffer.begin_frame();
        let (_, stats, sync) = buffer.upload_delta(device, queue, &a);
        assert_eq!(sync, SyncResult::Updated);
        assert!(stats.full_upload, "after an upload: {stats:?}");

        buffer.begin_frame();
        buffer.append_writer(device).write(queue, &b);
        buffer.begin_frame();
        let (_, stats, _) = buffer.upload_delta(device, queue, &a);
        assert!(stats.full_upload, "after an append: {stats:?}");
    }

    #[test]
    fn an_instance_is_dirty_when_its_bytes_change() {
        let zero = [make_instance(0.0, 0.0, 0.0)];
        let negative_zero = [make_instance(-0.0, 0.0, 0.0)];
        assert_eq!(compute_dirty_ranges(&zero, &negative_zero), vec![(0, 1)]);
    }

    #[test]
    fn empty_upload_delta_reports_no_changes() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::<CompactInstance>::new(device, 16, "test_empty");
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
        let mut buffer = InstanceBuffer::<CompactInstance>::new(device, 16, "test_grow_policy");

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
    fn begin_frame_returns_cursor_to_zero() {
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 32, "test_append_reset");

        let batch: Vec<CompactInstance> =
            (0..6).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        assert_eq!(buffer.append_writer(device).write(queue, &batch), 0);
        assert_eq!(buffer.append_cursor, 6);

        // New frame: reset the cursor (and the overlap log), so the next write
        // starts back at the base and the re-used offset 0 isn't flagged as a
        // clobber of the previous frame's write.
        buffer.begin_frame();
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

    #[test]
    fn a_draw_range_splits_at_chunk_boundaries() {
        let parts = |range| chunk_ranges(5, range).collect::<Vec<_>>();
        assert_eq!(parts(3..12), [(0, 3..5), (1, 0..5), (2, 0..2)]);
        assert_eq!(parts(5..10), [(1, 0..5)]);
        assert_eq!(parts(0..5), [(0, 0..5)]);
        assert!(parts(7..7).is_empty());
    }

    /// Instances past what one buffer holds continue in another: growth
    /// keeps the full chunks and replaces only the partial last one, and
    /// uploads, delta uploads and appends write across the boundaries.
    #[test]
    fn instances_past_one_buffer_continue_in_the_next() {
        let ctx = test_context();
        let (device, queue) = (ctx.device(), ctx.queue());
        let mut buffer = InstanceBuffer::<CompactInstance>::chunked(device, 4, "test_chunks", 5);
        assert_eq!((buffer.chunks.len(), buffer.capacity), (1, 4));

        let frame: Vec<CompactInstance> =
            (0..12).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        let (_, _, sync) = buffer.upload_delta(device, queue, &frame);
        assert_eq!(sync, SyncResult::Reallocated);
        assert_eq!((buffer.chunks.len(), buffer.capacity), (5, 24));
        let first = buffer.chunks[0].inner.clone();

        let mut moved = frame.clone();
        moved[4] = make_instance(40.0, 0.0, 0.0);
        moved[5] = make_instance(50.0, 0.0, 0.0);
        buffer.begin_frame();
        let (_, stats, _) = buffer.upload_delta(device, queue, &moved);
        assert_eq!(stats.dirty_instances, 2);

        buffer.begin_frame();
        let batch: Vec<CompactInstance> =
            (0..30).map(|i| make_instance(i as f32, 1.0, 0.0)).collect();
        let mut writer = buffer.append_writer(device);
        assert_eq!(writer.write(queue, &batch[..3]), 0);
        assert_eq!(writer.write(queue, &batch), 3);
        assert_eq!(buffer.capacity, 66);
        assert!(buffer.chunks[0].inner == first, "a full chunk is kept");
        flush(device);
    }

    // =========================================================================
    // TrackedBuffer overlapping-write trip-wire (Phase 2)
    //
    // The debug-build defense for the deferred-write overwrite bug class.
    // These pin: (1) two writers clobbering the
    // same offset within one frame trip the wire; (2) the per-frame reset and
    // the AppendWriter cursor both keep legitimate write patterns silent.
    // The trip-wire is `debug_assert!`-gated, so the panic tests only run in
    // debug builds.
    // =========================================================================

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "overlapping writes in one frame")]
    fn tracked_buffer_trips_on_two_offset_zero_uploads_in_one_frame() {
        // The rtt_buffer multi-RTT-pass shape: two full uploads at offset 0
        // with no `begin_frame` between them. The second clobbers the first
        // before the GPU reads it, so the second write must trip the wire.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 64, "test_overlap_upload");

        let batch: Vec<CompactInstance> =
            (0..4).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        buffer.upload(device, queue, &batch);
        buffer.upload(device, queue, &batch);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "overlapping writes in one frame")]
    fn tracked_buffer_trips_on_append_overlapping_a_prior_upload() {
        // An append landing inside a range a previous writer already claimed
        // this frame (the historical foreground_buffer / mask_frame_offset
        // shape, before the cursor coordinated the offsets).
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 64, "test_overlap_append");

        let batch: Vec<CompactInstance> =
            (0..6).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        // Upload writes bytes 0..6*stride from offset 0 but does not move the
        // append cursor, so the appended write at offset 0 overlaps it.
        buffer.upload(device, queue, &batch);
        buffer.append_writer(device).write(queue, &batch);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn tracked_buffer_silent_after_begin_frame() {
        // Re-uploading at offset 0 in a *new* frame is the normal single-
        // producer pattern and must not trip the wire.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 64, "test_overlap_reset");

        let batch: Vec<CompactInstance> =
            (0..4).map(|i| make_instance(i as f32, 0.0, 0.0)).collect();
        for _ in 0..3 {
            buffer.begin_frame();
            buffer.upload(device, queue, &batch);
        }
        flush(device);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn tracked_buffer_silent_on_disjoint_delta_ranges() {
        // upload_delta writes only the changed (non-overlapping) ranges within
        // a frame. Distinct edits must stay silent.
        let ctx = test_context();
        let device = ctx.device();
        let queue = ctx.queue();
        let mut buffer = InstanceBuffer::new(device, 64, "test_overlap_delta");

        let frame_a = vec![make_instance(0.0, 0.0, 0.0); 20];
        buffer.begin_frame();
        buffer.upload_delta(device, queue, &frame_a);

        let mut frame_b = frame_a.clone();
        frame_b[3].position[0] = 1.0;
        frame_b[15].position[0] = 1.0;
        buffer.begin_frame();
        buffer.upload_delta(device, queue, &frame_b);
        flush(device);
    }
}
