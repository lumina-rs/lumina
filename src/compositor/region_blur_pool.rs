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
//! # Sizes
//!
//! Array sides round up to 64-pixel buckets, never past the device's longest
//! texture side, and the layer count to 4, 8 or 16, so a resize within a
//! bucket keeps the arrays. One that crosses a bucket allocates new arrays and
//! frees the old: only the live arrays are held.

use crate::backend::allocate::{self, OverDeviceLimit};
use crate::backend::render_targets::round_to_bucket;

// ============================================================================
// Constants
// ============================================================================

/// Default maximum number of backdrop regions blurred per frame (or per stratum
/// on the clipped path).
///
/// Sized by the half-resolution `Rgba16Float` blur pool VRAM budget: each region
/// layer holds array A (with mip chain, `4/3×`) plus array B (`1×`), totaling
/// `~38.7 MiB` at 4K (`~9.7 MiB` at 1080p); `8` layers cap default pool memory
/// at `~310 MiB` at 4K (`~77 MiB` at 1080p).
pub const DEFAULT_MAX_REGIONS: usize = 8;

/// Maximum backdrop regions any caller may configure via [`clamp_max_regions`].
///
/// Caps opt-in half-resolution 4K `Rgba16Float` blur pool memory at `~620 MiB`
/// (`16 × ~38.7 MiB`) and keeps the material dynamic uniform table at
/// `16 × 256 B = 4 KiB` (well within WebGPU's `16 KiB` minimum uniform binding
/// floor).
pub const MAX_REGIONS_LIMIT: usize = 16;

/// Clamps a requested region capacity into the supported `1..=`[`MAX_REGIONS_LIMIT`] range.
///
/// Every entry point that accepts a capacity from a caller funnels through here,
/// so an out-of-range request degrades to the nearest supported capacity instead
/// of allocating a texture array the pool cannot address.
pub fn clamp_max_regions(max_regions: usize) -> usize {
    max_regions.clamp(1, MAX_REGIONS_LIMIT)
}

/// Rounds capacity up to the nearest bucket (`4`, [`DEFAULT_MAX_REGIONS`], or
/// [`MAX_REGIONS_LIMIT`]).
#[inline]
fn round_capacity_to_bucket(capacity: usize) -> usize {
    if capacity <= 4 {
        4
    } else if capacity <= DEFAULT_MAX_REGIONS {
        DEFAULT_MAX_REGIONS
    } else {
        MAX_REGIONS_LIMIT
    }
}

/// One blur texture array (or per-layer 2D texture set on `Backend::Gl`) and
/// the views the passes need of it.
struct ArrayTextures {
    /// Kept alive alongside its views, which reference it.
    /// Contains a single `layers`-deep 2D array texture on backends with
    /// `DownlevelFlags::ARBITRARY_BINDING_VIEW_DIMENSIONS`, or `layers`
    /// single-layer 2D textures on OpenGL/GLES (`wgpu::Backend::Gl`).
    #[allow(dead_code)]
    textures: Vec<wgpu::Texture>,
    /// Per-layer base-level views — the attachments and sources of every
    /// single-level pass, and the only views a one-level array has.
    base_views: Vec<wgpu::TextureView>,
    /// Per-layer, per-level views (`level_views[layer][level]`); one entry
    /// per layer on a single-level array.
    level_views: Vec<Vec<wgpu::TextureView>>,
    /// Per-layer views over every level, for a pyramid resolve to sample.
    full_views: Vec<wgpu::TextureView>,
    /// Non-sRGB alias views over the same storage when `format.has_srgb_suffix()`,
    /// letting gamma-space blurs average encoded bytes directly in hardware.
    raw_base_views: Vec<wgpu::TextureView>,
    raw_level_views: Vec<Vec<wgpu::TextureView>>,
    raw_full_views: Vec<wgpu::TextureView>,
}

/// Creates a texture array (or per-layer 2D textures on `Backend::Gl`) with
/// per-layer `D2` views, `mip_levels` deep.
fn create_texture_array(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    layers: usize,
    mip_levels: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> Result<ArrayTextures, OverDeviceLimit> {
    let use_array_texture = allocate::supports_arbitrary_binding_view_dimensions(device);
    create_texture_array_with_mode(
        device,
        width,
        height,
        layers,
        mip_levels,
        format,
        label,
        use_array_texture,
    )
}

#[allow(clippy::too_many_arguments)]
fn create_texture_array_with_mode(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    layers: usize,
    mip_levels: u32,
    format: wgpu::TextureFormat,
    label: &str,
    use_array_texture: bool,
) -> Result<ArrayTextures, OverDeviceLimit> {
    let raw_format = allocate::non_srgb_view_format(device, format);
    let view_formats_storage = raw_format.map(|f| [f]);
    let view_formats: &[wgpu::TextureFormat] = view_formats_storage
        .as_ref()
        .map_or(&[], |formats| formats.as_slice());

    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | wgpu::TextureUsages::TEXTURE_BINDING
        | wgpu::TextureUsages::COPY_SRC
        | wgpu::TextureUsages::COPY_DST;

    let textures: Vec<wgpu::Texture> = if use_array_texture {
        vec![allocate::texture(
            device,
            &wgpu::TextureDescriptor {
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
                usage,
                view_formats,
                texture_binding_view_dimension: None,
            },
        )?]
    } else {
        // OpenGL/GLES lacks `ARBITRARY_BINDING_VIEW_DIMENSIONS`: a texture with
        // `depth_or_array_layers > 1` resolves to `D2Array` and cannot be bound
        // via a `D2` view. Allocate one 1-layer 2D texture per slot instead.
        (0..layers)
            .map(|layer| {
                let layer_label = format!("{label} Layer {layer}");
                allocate::texture(
                    device,
                    &wgpu::TextureDescriptor {
                        label: Some(&layer_label),
                        size: wgpu::Extent3d {
                            width: width.max(1),
                            height: height.max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: mip_levels.max(1),
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage,
                        view_formats,
                        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2),
                    },
                )
            })
            .collect::<Result<Vec<_>, _>>()?
    };

    // Every view is a plain 2D view of one layer, so the existing single-texture
    // pipelines bind them unchanged.
    let layer_view = |fmt: wgpu::TextureFormat,
                      layer: usize,
                      base_mip_level: u32,
                      mip_level_count: Option<u32>| {
        let (tex, base_array_layer) = if use_array_texture {
            (&textures[0], layer as u32)
        } else {
            (&textures[layer], 0)
        };
        tex.create_view(&wgpu::TextureViewDescriptor {
            label: Some(&format!("{label} Layer {layer} Mip {base_mip_level}")),
            format: Some(fmt),
            dimension: Some(wgpu::TextureViewDimension::D2),
            usage: None,
            aspect: wgpu::TextureAspect::All,
            base_mip_level,
            mip_level_count,
            base_array_layer,
            array_layer_count: Some(1),
            swizzle: wgpu::TextureComponentSwizzle::default(),
        })
    };
    let level_views: Vec<Vec<wgpu::TextureView>> = (0..layers)
        .map(|layer| {
            (0..mip_levels.max(1))
                .map(|level| layer_view(format, layer, level, Some(1)))
                .collect()
        })
        .collect();
    let base_views = level_views.iter().map(|levels| levels[0].clone()).collect();
    let full_views = (0..layers)
        .map(|layer| layer_view(format, layer, 0, None))
        .collect();

    let (raw_base_views, raw_level_views, raw_full_views) = match raw_format {
        Some(raw_fmt) => {
            let raw_levels: Vec<Vec<wgpu::TextureView>> = (0..layers)
                .map(|layer| {
                    (0..mip_levels.max(1))
                        .map(|level| layer_view(raw_fmt, layer, level, Some(1)))
                        .collect()
                })
                .collect();
            let raw_base = raw_levels.iter().map(|levels| levels[0].clone()).collect();
            let raw_full = (0..layers)
                .map(|layer| layer_view(raw_fmt, layer, 0, None))
                .collect();
            (raw_base, raw_levels, raw_full)
        }
        None => (Vec::new(), Vec::new(), Vec::new()),
    };

    Ok(ArrayTextures {
        textures,
        base_views,
        level_views,
        full_views,
        raw_base_views,
        raw_level_views,
        raw_full_views,
    })
}

/// Blur arrays A and B for `capacity` regions: A `mip_levels` deep so a
/// ramped region can build its pyramid in place, B single-level, since the
/// resolve writes only its base.
fn create_blur_arrays(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    capacity: usize,
    mip_levels: u32,
    format: wgpu::TextureFormat,
) -> Result<(ArrayTextures, ArrayTextures), OverDeviceLimit> {
    Ok((
        create_texture_array(
            device,
            width,
            height,
            capacity,
            mip_levels,
            format,
            "Region Blur A",
        )?,
        create_texture_array(device, width, height, capacity, 1, format, "Region Blur B")?,
    ))
}

// ============================================================================
// RegionBlurPool
// ============================================================================

/// A pool of blur texture pairs for per-region backdrop rendering.
///
/// Uses texture arrays for efficient memory management. Each region gets
/// a dedicated layer in two ping-pong texture arrays (blur_a and blur_b).
///
/// # Sizes
///
/// Sides and the layer count are bucketed; a
/// change of bucket replaces the arrays, and the old ones are freed.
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
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] for a side longer than the device's largest
    /// texture.
    pub fn new(
        device: &wgpu::Device,
        max_regions: usize,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
    ) -> Result<Self, OverDeviceLimit> {
        let requested_capacity = clamp_max_regions(max_regions);
        let max_side = allocate::max_texture_side(device);
        let (bucket_width, bucket_height) = (
            round_to_bucket(width, max_side),
            round_to_bucket(height, max_side),
        );
        let capacity = round_capacity_to_bucket(requested_capacity);
        let (blur_a, blur_b) =
            create_blur_arrays(device, bucket_width, bucket_height, capacity, 1, format)?;

        Ok(Self {
            width: bucket_width,
            height: bucket_height,
            capacity,
            mip_levels: 1,
            blur_a,
            blur_b,
            requested_capacity,
            requested_width: width,
            requested_height: height,
            format,
            // History textures are created on demand.
            history_textures: vec![None; capacity],
            history_views: vec![None; capacity],
            history_valid: vec![false; capacity],
        })
    }

    /// Resizes all blur targets and returns whether the arrays were swapped.
    ///
    /// Called when the window is resized and every frame the regions' largest
    /// capture scale changes. A size in the current 64-pixel bucket is a
    /// no-op.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] for a side longer than the device's largest
    /// texture; the pool is then unchanged.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) -> Result<bool, OverDeviceLimit> {
        if width == self.requested_width && height == self.requested_height {
            return Ok(false);
        }
        let swapped = self.reacquire(device, (width, height), self.mip_levels)?;
        self.requested_width = width;
        self.requested_height = height;
        Ok(swapped)
    }

    /// Gives array A at least `mip_levels` levels so ramped regions can build
    /// their pyramids in place. Returns whether the arrays were swapped; the
    /// pool never shrinks its chain again, so after the first ramped frame
    /// this is a no-op.
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] as [`resize`](Self::resize) has it.
    pub fn ensure_mip_levels(
        &mut self,
        device: &wgpu::Device,
        mip_levels: u32,
    ) -> Result<bool, OverDeviceLimit> {
        if mip_levels <= self.mip_levels {
            return Ok(false);
        }
        self.reacquire(
            device,
            (self.requested_width, self.requested_height),
            mip_levels,
        )
    }

    /// Replaces the arrays with ones for a `requested` size at `mip_levels`,
    /// freeing the old. Only when the bucket or the mip count actually
    /// changes; history textures are dropped with the arrays they were sized
    /// for. A refusal changes nothing.
    fn reacquire(
        &mut self,
        device: &wgpu::Device,
        requested: (u32, u32),
        mip_levels: u32,
    ) -> Result<bool, OverDeviceLimit> {
        let max_side = allocate::max_texture_side(device);
        let width = round_to_bucket(requested.0, max_side);
        let height = round_to_bucket(requested.1, max_side);
        let capacity = round_capacity_to_bucket(self.requested_capacity);
        let mip_levels = mip_levels.clamp(
            1,
            crate::backend::textures::calculate_mip_levels(width, height),
        );
        if (width, height, capacity, mip_levels)
            == (self.width, self.height, self.capacity, self.mip_levels)
        {
            return Ok(false);
        }

        (self.blur_a, self.blur_b) =
            create_blur_arrays(device, width, height, capacity, mip_levels, self.format)?;
        self.width = width;
        self.height = height;
        self.capacity = capacity;
        self.mip_levels = mip_levels;

        self.history_textures = vec![None; self.capacity];
        self.history_views = vec![None; self.capacity];
        self.history_valid = vec![false; self.capacity];
        Ok(true)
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

    /// Array A's non-sRGB mip pyramid for one region when the pool uses an
    /// sRGB format, or `None` otherwise.
    pub(crate) fn blur_a_raw_pyramid(
        &self,
        index: usize,
    ) -> Option<crate::backend::pipelines::PyramidTarget<'_>> {
        if self.mip_levels <= 1 || index >= self.blur_a.raw_full_views.len() {
            return None;
        }
        Some(crate::backend::pipelines::PyramidTarget {
            view: &self.blur_a.raw_full_views[index],
            level_views: &self.blur_a.raw_level_views[index],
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

    /// Returns the non-sRGB alias view of `blur_a` when the pool's format is sRGB.
    #[inline]
    pub(crate) fn blur_a_raw_view(&self, index: usize) -> Option<&wgpu::TextureView> {
        self.blur_a.raw_base_views.get(index)
    }

    /// Returns the non-sRGB alias view of `blur_b` when the pool's format is sRGB.
    #[inline]
    pub(crate) fn blur_b_raw_view(&self, index: usize) -> Option<&wgpu::TextureView> {
        self.blur_b.raw_base_views.get(index)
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
    ///
    /// # Errors
    ///
    /// [`OverDeviceLimit`] if the arrays' size is past the device, which
    /// [`new`](Self::new) and [`resize`](Self::resize) would have refused.
    pub fn ensure_history_texture(
        &mut self,
        device: &wgpu::Device,
        region_index: usize,
    ) -> Result<bool, OverDeviceLimit> {
        if region_index >= self.capacity {
            return Ok(false);
        }

        // Already exists
        if self.history_textures[region_index].is_some() {
            return Ok(true);
        }

        // Create history texture at current blur target dimensions
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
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
                texture_binding_view_dimension: None,
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some(&format!("Region {} History View", region_index)),
            ..Default::default()
        });

        self.history_textures[region_index] = Some(texture);
        self.history_views[region_index] = Some(view);
        // history_valid remains false until store_history is called
        Ok(true)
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

    /// The rect a backdrop region's capture covers: its blur's padding, plus
    /// as far as its displacement can pull the scene in from beyond it. A
    /// sample past the capture would read the blur slot outside it.
    ///
    /// When `config.sample_offset` or `config.sample_scale > 1.0` are set
    /// (magnifier loupes), the sampled box is shifted by `sample_offset` and
    /// shrunk about its center by `1 / sample_scale`, so `composite_uv_rect`
    /// maps the element's `[0, 1]` local UVs directly onto the offset, zoomed
    /// scene sub-region.
    pub fn for_backdrop(
        rect: [f32; 4],
        config: &crate::compositor::BackdropConfig,
        viewport_size: (f32, f32),
    ) -> Self {
        let pull = config.displacement_padding(rect[2], rect[3]).unwrap_or(0.0);
        let scale = config.sample_scale.max(1.0);
        let [ox, oy] = config.sample_offset;
        let sampled_rect = if scale > 1.0 || ox != 0.0 || oy != 0.0 {
            let sw = rect[2] / scale;
            let sh = rect[3] / scale;
            let cx = rect[0] + rect[2] * 0.5 + ox;
            let cy = rect[1] + rect[3] * 0.5 + oy;
            [cx - sw * 0.5, cy - sh * 0.5, sw, sh]
        } else {
            rect
        };
        Self::new_with_extra_padding(sampled_rect, config.blur_radius, pull, viewport_size)
    }

    /// Creates an expanded rect with blur padding plus additional extra padding.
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
        let expanded_x = (rect[0] - padding).clamp(0.0, vw);
        let expanded_y = (rect[1] - padding).clamp(0.0, vh);
        let expanded_right = (rect[0] + rect[2] + padding).clamp(expanded_x, vw);
        let expanded_bottom = (rect[1] + rect[3] + padding).clamp(expanded_y, vh);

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
        [ex, ey, (right - ex).max(0.0), (bottom - ey).max(0.0)]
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

    fn gpu() -> crate::backend::headless::HeadlessContext {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        pollster::block_on(HeadlessContext::new(HeadlessConfig::new(16, 16).software()))
            .expect("software GPU for region blur pool tests")
    }

    const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

    #[test]
    fn a_resize_within_a_bucket_keeps_the_arrays() {
        let ctx = gpu();
        let mut pool = RegionBlurPool::new(ctx.device(), 8, 100, 75, FORMAT).expect("pool");
        let arrays = (pool.blur_a.textures.clone(), pool.blur_b.textures.clone());

        assert!(!pool.resize(ctx.device(), 120, 90).expect("resize"));
        assert!((pool.blur_a.textures.clone(), pool.blur_b.textures.clone()) == arrays);
        assert_eq!(pool.size(), (128, 128));
    }

    #[test]
    fn a_resize_across_a_bucket_replaces_the_arrays_at_the_new_bucket() {
        let ctx = gpu();
        let mut pool = RegionBlurPool::new(ctx.device(), 8, 100, 75, FORMAT).expect("pool");
        let old_a = pool.blur_a.textures.clone();

        assert!(pool.resize(ctx.device(), 130, 75).expect("resize"));
        assert!(pool.blur_a.textures != old_a);
        assert_eq!(pool.size(), (192, 128));
        assert_eq!(pool.capacity(), 8);
        let total_layers: u32 = pool
            .blur_a
            .textures
            .iter()
            .map(|t| t.size().depth_or_array_layers)
            .sum();
        assert_eq!(total_layers, 8);
    }

    #[test]
    fn per_layer_2d_fallback_allocates_single_layer_textures_bindable_as_d2() {
        let ctx = gpu();
        let device = ctx.device();
        let arr = create_texture_array_with_mode(device, 64, 64, 4, 2, FORMAT, "Fallback", false)
            .expect("per-layer fallback");
        assert_eq!(arr.textures.len(), 4);
        for tex in &arr.textures {
            assert_eq!(tex.size().depth_or_array_layers, 1);
            assert_eq!(tex.mip_level_count(), 2);
        }
        assert_eq!(arr.base_views.len(), 4);
        assert_eq!(arr.full_views.len(), 4);
        assert_eq!(arr.level_views.len(), 4);
        assert_eq!(arr.level_views[0].len(), 2);

        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("D2 Sample Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        });
        for view in arr.base_views.iter().chain(arr.full_views.iter()) {
            let _bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Fallback D2 Bind Group"),
                layout: &layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(view),
                }],
            });
        }
    }

    /// A chain longer than the arrays allow is cut to what they allow, once:
    /// asking again swaps nothing, so cached blur results stay valid.
    #[test]
    fn a_mip_chain_past_the_size_is_clamped_once() {
        let ctx = gpu();
        let mut pool = RegionBlurPool::new(ctx.device(), 8, 100, 75, FORMAT).expect("pool");
        let levels = crate::backend::textures::calculate_mip_levels(128, 128);

        assert!(
            pool.ensure_mip_levels(ctx.device(), levels + 4)
                .expect("mips")
        );
        assert_eq!(pool.mip_levels(), levels);
        assert!(
            !pool
                .ensure_mip_levels(ctx.device(), levels + 4)
                .expect("mips")
        );
    }

    /// On a device of 100-texel sides a 90-texel slot's bucket stops at the
    /// side, and a slot past it is refused with the arrays kept.
    #[test]
    fn slots_fit_the_device_side_and_refuse_past_it() {
        use crate::backend::headless::{HeadlessConfig, HeadlessContext};
        let ctx = pollster::block_on(HeadlessContext::new(
            HeadlessConfig::new(16, 16).software().max_texture_side(100),
        ))
        .expect("software GPU capped at 100 texels");
        let device = ctx.device();
        let mut pool = RegionBlurPool::new(device, 8, 90, 40, FORMAT).expect("pool");
        assert_eq!(pool.size(), (100, 64));
        assert!(pool.ensure_history_texture(device, 0).expect("history"));

        let arrays = pool.blur_a.textures.clone();
        assert!(pool.resize(device, 101, 40).is_err());
        assert!(pool.blur_a.textures == arrays);
        assert_eq!(pool.size(), (100, 64));
        assert!(!pool.resize(device, 90, 40).expect("the size it has"));
        assert!(RegionBlurPool::new(device, 8, 40, 101, FORMAT).is_err());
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
    fn expanded_rect_for_magnifier_shifts_and_shrinks_sampled_region() {
        let cfg = crate::compositor::BackdropConfig::magnifier(2.0, [0.0, 60.0]);
        // Loupe at [100, 40, 100, 48], center = (150, 64).
        // Sampled center = (150, 124), sampled size = (50, 24) -> [125, 112, 50, 24].
        let exp = ExpandedRect::for_backdrop([100.0, 40.0, 100.0, 48.0], &cfg, (400.0, 300.0));
        assert_eq!(exp.original, [125.0, 112.0, 50.0, 24.0]);
        // blur_radius == 0 -> padding == 2.0
        assert_eq!(exp.expanded, [123.0, 110.0, 54.0, 28.0]);

        let placed = exp.place(1.0, (256, 256));
        let uv = placed.composite_uv_rect();
        assert!((uv[0] - 2.0 / 256.0).abs() < 1e-6);
        assert!((uv[1] - 2.0 / 256.0).abs() < 1e-6);
        assert!((uv[2] - 50.0 / 256.0).abs() < 1e-6);
        assert!((uv[3] - 24.0 / 256.0).abs() < 1e-6);
    }

    #[test]
    fn expanded_rect_clamps_offscreen_offset_without_negative_dimensions() {
        let cfg = crate::compositor::BackdropConfig::magnifier(1.5, [-500.0, -500.0]);
        let exp = ExpandedRect::for_backdrop([10.0, 10.0, 60.0, 40.0], &cfg, (400.0, 300.0));
        assert!(exp.expanded[2] >= 0.0);
        assert!(exp.expanded[3] >= 0.0);
        let copy = exp.copy_rect();
        assert!(copy[2] >= 0.0);
        assert!(copy[3] >= 0.0);
    }
}
