//! Every GPU texture and buffer the crate creates, held against the device's
//! limits.
//!
//! wgpu reports a texture or buffer past a device limit as a validation error.
//! With no error handler installed, a native build panics on it, and the web
//! loses the resource and every draw that reads it, silently. Lumina installs
//! no handler (a host's device may carry its own), so a size the device cannot
//! hold must never reach wgpu, and every texture and buffer is created here.
//!
//! A size that comes from the window, the content or a growth rule goes
//! through [`texture`] or [`buffer`], which refuse it with [`OverDeviceLimit`]
//! before wgpu sees it. The caller decides beforehand what draws past the limit (a size
//! that fits, another way to draw, a degraded frame it reports), so a refusal
//! means that decision missed a case.
//!
//! A size fixed when the crate compiles goes through [`fixed_texture`],
//! [`buffer_for`] or [`buffer_from`], which hold it against the smallest
//! device wgpu runs on when the crate builds, so they cannot fail. The check
//! is a `const` assertion in a generic function: `cargo build` and `cargo
//! test` evaluate it, `cargo check` does not.
//!
//! `tests/limits_register.rs` fails on a creation call made anywhere else.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

/// Cumulative GPU resource allocations routed through `backend::allocate`.
///
/// Every `wgpu::Buffer` and `wgpu::Texture` created by lumina passes through
/// this module (`tests/limits_register.rs` enforces the choke point). Capture
/// a snapshot via [`gpu_allocation_stats`] before and after a rendered frame
/// and call [`GpuAllocationStats::delta_since`] to assert steady-state
/// zero-allocation rendering or bound VRAM growth.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuAllocationStats {
    /// Total GPU buffers created since process start.
    pub buffers_created: u64,
    /// Total GPU buffer bytes requested at creation since process start.
    pub buffer_bytes_created: u64,
    /// Total GPU textures created since process start.
    pub textures_created: u64,
    /// Estimated total GPU texture bytes across mip levels, layers, and samples.
    pub texture_bytes_created: u64,
}

impl GpuAllocationStats {
    /// Returns the allocations made since `earlier` using saturating subtraction.
    #[must_use]
    pub const fn delta_since(self, earlier: Self) -> Self {
        Self {
            buffers_created: self.buffers_created.saturating_sub(earlier.buffers_created),
            buffer_bytes_created: self
                .buffer_bytes_created
                .saturating_sub(earlier.buffer_bytes_created),
            textures_created: self
                .textures_created
                .saturating_sub(earlier.textures_created),
            texture_bytes_created: self
                .texture_bytes_created
                .saturating_sub(earlier.texture_bytes_created),
        }
    }
}

static BUFFERS_CREATED: AtomicU64 = AtomicU64::new(0);
static BUFFER_BYTES_CREATED: AtomicU64 = AtomicU64::new(0);
static TEXTURES_CREATED: AtomicU64 = AtomicU64::new(0);
static TEXTURE_BYTES_CREATED: AtomicU64 = AtomicU64::new(0);

/// Returns a snapshot of cumulative GPU buffer and texture allocations made
/// through lumina's allocator since process start.
#[must_use]
pub fn gpu_allocation_stats() -> GpuAllocationStats {
    GpuAllocationStats {
        buffers_created: BUFFERS_CREATED.load(Ordering::Relaxed),
        buffer_bytes_created: BUFFER_BYTES_CREATED.load(Ordering::Relaxed),
        textures_created: TEXTURES_CREATED.load(Ordering::Relaxed),
        texture_bytes_created: TEXTURE_BYTES_CREATED.load(Ordering::Relaxed),
    }
}

fn record_buffer(bytes: u64) {
    BUFFERS_CREATED.fetch_add(1, Ordering::Relaxed);
    BUFFER_BYTES_CREATED.fetch_add(bytes, Ordering::Relaxed);
}

fn record_texture(desc: &wgpu::TextureDescriptor<'_>) {
    TEXTURES_CREATED.fetch_add(1, Ordering::Relaxed);
    TEXTURE_BYTES_CREATED.fetch_add(estimate_texture_bytes(desc), Ordering::Relaxed);
}

/// Estimates the backing byte footprint of a texture from its format, extent,
/// mip chain, and sample count.
fn estimate_texture_bytes(desc: &wgpu::TextureDescriptor<'_>) -> u64 {
    let block_bytes = match desc.format {
        wgpu::TextureFormat::Stencil8 => 1,
        wgpu::TextureFormat::Depth16Unorm => 2,
        wgpu::TextureFormat::Depth24Plus
        | wgpu::TextureFormat::Depth24PlusStencil8
        | wgpu::TextureFormat::Depth32Float => 4,
        wgpu::TextureFormat::Depth32FloatStencil8 => 8,
        other => other.block_copy_size(None).unwrap_or(4),
    };
    let (bw, bh) = desc.format.block_dimensions();
    let bw = bw.max(1);
    let bh = bh.max(1);
    let mips = desc.mip_level_count.max(1);
    let samples = u64::from(desc.sample_count.max(1));
    let mut total: u64 = 0;
    for mip in 0..mips {
        let w = (desc.size.width >> mip).max(1);
        let h = (desc.size.height >> mip).max(1);
        let d = match desc.dimension {
            wgpu::TextureDimension::D3 => (desc.size.depth_or_array_layers >> mip).max(1),
            wgpu::TextureDimension::D1 | wgpu::TextureDimension::D2 => {
                desc.size.depth_or_array_layers.max(1)
            }
        };
        let blocks_x = u64::from(w.div_ceil(bw));
        let blocks_y = u64::from(h.div_ceil(bh));
        let mip_bytes = blocks_x
            .saturating_mul(blocks_y)
            .saturating_mul(u64::from(d))
            .saturating_mul(u64::from(block_bytes))
            .saturating_mul(samples);
        total = total.saturating_add(mip_bytes);
    }
    total
}

/// The limit a refused texture or buffer would pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DeviceLimit {
    /// `max_texture_dimension_1d`, `_2d` or `_3d`: texels along one side.
    TextureSide,
    /// `max_texture_array_layers`: layers of a 2D array texture.
    TextureLayers,
    /// `max_buffer_size`: bytes of any buffer.
    BufferSize,
    /// `max_storage_buffer_binding_size`: bytes of a storage buffer, which
    /// lumina always binds whole.
    StorageBinding,
    /// `max_uniform_buffer_binding_size`: bytes of a uniform buffer bound
    /// whole.
    UniformBinding,
}

impl DeviceLimit {
    /// The unit the limit counts in.
    fn unit(self) -> &'static str {
        match self {
            Self::TextureSide => "texels along a side",
            Self::TextureLayers => "array layers",
            Self::BufferSize | Self::StorageBinding | Self::UniformBinding => "bytes",
        }
    }
}

impl fmt::Display for DeviceLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TextureSide => "max_texture_dimension",
            Self::TextureLayers => "max_texture_array_layers",
            Self::BufferSize => "max_buffer_size",
            Self::StorageBinding => "max_storage_buffer_binding_size",
            Self::UniformBinding => "max_uniform_buffer_binding_size",
        })
    }
}

/// A texture or buffer larger than the device can create.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "`{label}` needs {requested} {}, past the device's {limit} of {allowed}",
    limit.unit()
)]
#[non_exhaustive]
pub struct OverDeviceLimit {
    /// The resource's label, or `unlabelled`.
    pub label: String,
    /// The limit it would pass.
    pub limit: DeviceLimit,
    /// What it asked for, in the limit's unit.
    pub requested: u64,
    /// What the device allows.
    pub allowed: u64,
}

impl OverDeviceLimit {
    fn new(label: Option<&str>, limit: DeviceLimit, requested: u64, allowed: u64) -> Self {
        Self {
            label: label.unwrap_or("unlabelled").to_owned(),
            limit,
            requested,
            allowed,
        }
    }
}

/// The longest side a 2D texture can have on `device`, in texels.
pub(crate) fn max_texture_side(device: &wgpu::Device) -> u32 {
    device.limits().max_texture_dimension_2d
}

/// A frame fitted to the device: the size to render at, and the factor the
/// requested size was scaled by to get there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FrameFit {
    /// The width to render at, in physical pixels.
    pub width: u32,
    /// The height to render at, in physical pixels.
    pub height: u32,
    /// Rendered pixels per requested pixel: 1 when the frame fits.
    pub factor: f32,
}

/// A `width` × `height` frame (a window, a canvas) fitted within
/// `max_side`, the device's longest texture side, its shape kept.
///
/// A frame that fits renders at its own size. A larger one renders at the
/// largest size of the same shape that fits, and its presentation scales it
/// to the window, a lower resolution of the same picture.
pub(crate) fn fit_frame(width: u32, height: u32, max_side: u32) -> FrameFit {
    let longest = width.max(height);
    if longest <= max_side {
        return FrameFit {
            width,
            height,
            factor: 1.0,
        };
    }
    let factor = max_side as f32 / longest as f32;
    let fitted = |side: u32| ((side as f32 * factor).floor() as u32).clamp(1, max_side);
    FrameFit {
        width: fitted(width),
        height: fitted(height),
        factor,
    }
}

/// Whether `device` holds a 2D texture of `width` × `height`: a check for a
/// caller that must refuse before it builds the pixels.
pub(crate) fn check_texture_side(
    device: &wgpu::Device,
    label: Option<&str>,
    width: u32,
    height: u32,
) -> Result<(), OverDeviceLimit> {
    let allowed = max_texture_side(device);
    let side = width.max(height);
    if side > allowed {
        return Err(OverDeviceLimit::new(
            label,
            DeviceLimit::TextureSide,
            u64::from(side),
            u64::from(allowed),
        ));
    }
    Ok(())
}

/// Creates a buffer, or refuses one `device` cannot hold.
pub(crate) fn buffer(
    device: &wgpu::Device,
    desc: &wgpu::BufferDescriptor<'_>,
) -> Result<wgpu::Buffer, OverDeviceLimit> {
    check_buffer(&device.limits(), desc.label, desc.size, desc.usage)?;
    let buf = device.create_buffer(desc);
    record_buffer(desc.size);
    Ok(buf)
}

/// Returns the non-sRGB alias format for an sRGB texture when `device` supports
/// `DownlevelFlags::VIEW_FORMATS`, or `None` otherwise.
///
/// Every WebGPU-compliant backend (Vulkan, Metal, DX12, BrowserWebGpu) supports
/// sRGB↔linear texture view aliasing; OpenGL/GLES (`wgpu::Backend::Gl`) does
/// not and rejects non-empty `view_formats` with a validation error. Callers
/// fall back to the shader transfer-function path when this returns `None`.
pub(crate) fn non_srgb_view_format(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
) -> Option<wgpu::TextureFormat> {
    (format.has_srgb_suffix() && device.adapter_info().backend != wgpu::Backend::Gl)
        .then(|| format.remove_srgb_suffix())
}

/// Returns whether `device` supports binding a single layer of a multi-layer
/// 2D texture array through a [`wgpu::TextureViewDimension::D2`] view
/// (`DownlevelFlags::ARBITRARY_BINDING_VIEW_DIMENSIONS`).
///
/// Vulkan, Metal, DX12, and core WebGPU support arbitrary binding view
/// dimensions; OpenGL/GLES (`wgpu::Backend::Gl`) does not, so `wgpu 31`
/// rejects binding a `D2` view of a texture created with
/// `depth_or_array_layers > 1`. Callers fall back to separate 1-layer 2D
/// textures on `Backend::Gl`.
pub(crate) fn supports_arbitrary_binding_view_dimensions(device: &wgpu::Device) -> bool {
    device.adapter_info().backend != wgpu::Backend::Gl
}

/// Creates a texture, or refuses one `device` cannot hold.
pub(crate) fn texture(
    device: &wgpu::Device,
    desc: &wgpu::TextureDescriptor<'_>,
) -> Result<wgpu::Texture, OverDeviceLimit> {
    check_texture(&device.limits(), desc)?;
    let tex = device.create_texture(desc);
    record_texture(desc);
    Ok(tex)
}

/// The most `T` rows a table on `device` holds: lumina binds every table
/// whole as a storage buffer, so one binding's worth, and no more than one
/// buffer's.
pub(crate) fn table_rows<T>(device: &wgpu::Device) -> usize {
    let limits = device.limits();
    let bytes = limits
        .max_storage_buffer_binding_size
        .min(limits.max_buffer_size);
    let rows = bytes / std::mem::size_of::<T>().max(1) as u64;
    usize::try_from(rows).unwrap_or(usize::MAX).max(1)
}

/// Creates a storage table of `rows` `T` rows, or refuses one longer than
/// [`table_rows`] allows.
pub(crate) fn table_buffer<T>(
    device: &wgpu::Device,
    label: &str,
    rows: usize,
) -> Result<wgpu::Buffer, OverDeviceLimit> {
    buffer(
        device,
        &wgpu::BufferDescriptor {
            label: Some(label),
            size: rows.saturating_mul(std::mem::size_of::<T>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        },
    )
}

/// The most `T` instances one vertex buffer on `device` holds.
pub(crate) fn instances_per_buffer<T>(device: &wgpu::Device) -> usize {
    let per_buffer = device.limits().max_buffer_size / std::mem::size_of::<T>().max(1) as u64;
    usize::try_from(per_buffer).unwrap_or(usize::MAX).max(1)
}

/// Creates a vertex buffer of `wanted` `T` instances, or of as many as one
/// buffer on `device` holds where that is fewer, and returns it with the
/// number it holds. An instance buffer of more spreads them over several
/// (`compositor::InstanceBuffer`).
pub(crate) fn instance_buffer<T>(
    device: &wgpu::Device,
    label: &str,
    wanted: usize,
) -> (wgpu::Buffer, usize) {
    let held = wanted.clamp(1, instances_per_buffer::<T>(device));
    let size = (held * std::mem::size_of::<T>()) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    record_buffer(size);
    (buffer, held)
}

/// Creates a paged glyph atlas texture array: `layers` square pages, each
/// `side` texels wide, clamped to the device's 2D texture and array-layer limits.
///
/// Sets `texture_binding_view_dimension: Some(TextureViewDimension::D2Array)` so
/// OpenGL/GLES allocates a `GL_TEXTURE_2D_ARRAY` even when `layers == 1`, keeping
/// every backend compatible with the `texture_2d_array<f32>` text shaders.
///
/// An atlas is sized within the device when it is made, and grows only within
/// those bounds (`text::atlas::atlas_extent` / `atlas_max_pages`), so the clamp
/// never alters a valid request; it makes the call total, as a refused resize
/// after the packer grew could not be undone.
#[cfg(feature = "text")]
pub(crate) fn atlas_texture(
    device: &wgpu::Device,
    label: &str,
    side: u32,
    layers: u32,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    let limits = device.limits();
    let side = side.clamp(1, limits.max_texture_dimension_2d);
    let layers = layers.clamp(1, limits.max_texture_array_layers);
    let desc = wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::D2Array),
    };
    let tex = device.create_texture(&desc);
    record_texture(&desc);
    tex
}

/// The smallest device wgpu runs on: what a size fixed at compile time is
/// held to.
const SMALLEST_DEVICE: wgpu::Limits = wgpu::Limits::downlevel_defaults();

/// Creates a `W` × `H` 2D texture with one mip level and one sample.
///
/// The extent is checked when the crate builds against the smallest 2D side
/// any wgpu device offers (2048 texels, `Limits::downlevel_defaults`).
pub(crate) fn fixed_texture<const W: u32, const H: u32>(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    const {
        assert!(W >= 1 && W <= SMALLEST_DEVICE.max_texture_dimension_2d);
        assert!(H >= 1 && H <= SMALLEST_DEVICE.max_texture_dimension_2d);
    }
    let desc = wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    let tex = device.create_texture(&desc);
    record_texture(&desc);
    tex
}

/// Creates a buffer the size of one `T`, zeroed.
///
/// The size is checked when the crate builds against the smallest uniform
/// binding any wgpu device offers (16 KiB, `Limits::downlevel_defaults`),
/// which is below every other buffer limit.
pub(crate) fn buffer_for<T: bytemuck::Pod>(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
) -> wgpu::Buffer {
    const {
        assert!(std::mem::size_of::<T>() as u64 <= SMALLEST_DEVICE.max_uniform_buffer_binding_size);
    }
    let size = std::mem::size_of::<T>() as u64;
    let buf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage,
        mapped_at_creation: false,
    });
    record_buffer(size);
    buf
}

/// Creates a buffer holding `contents`, sized and checked as [`buffer_for`].
pub(crate) fn buffer_from<T: bytemuck::Pod>(
    device: &wgpu::Device,
    label: &str,
    usage: wgpu::BufferUsages,
    contents: &T,
) -> wgpu::Buffer {
    use wgpu::util::DeviceExt;
    const {
        assert!(std::mem::size_of::<T>() as u64 <= SMALLEST_DEVICE.max_uniform_buffer_binding_size);
    }
    let bytes = bytemuck::bytes_of(contents);
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytes,
        usage,
    });
    record_buffer(bytes.len() as u64);
    buf
}

/// Whether `limits` admit the texture `desc` describes.
fn check_texture(
    limits: &wgpu::Limits,
    desc: &wgpu::TextureDescriptor<'_>,
) -> Result<(), OverDeviceLimit> {
    let size = desc.size;
    let (side_limit, sides) = match desc.dimension {
        wgpu::TextureDimension::D1 => (limits.max_texture_dimension_1d, [size.width, 1, 1]),
        wgpu::TextureDimension::D2 => (
            limits.max_texture_dimension_2d,
            [size.width, size.height, 1],
        ),
        wgpu::TextureDimension::D3 => (
            limits.max_texture_dimension_3d,
            [size.width, size.height, size.depth_or_array_layers],
        ),
    };
    if let Some(side) = sides.into_iter().find(|&side| side > side_limit) {
        return Err(OverDeviceLimit::new(
            desc.label,
            DeviceLimit::TextureSide,
            u64::from(side),
            u64::from(side_limit),
        ));
    }
    if desc.dimension == wgpu::TextureDimension::D2
        && size.depth_or_array_layers > limits.max_texture_array_layers
    {
        return Err(OverDeviceLimit::new(
            desc.label,
            DeviceLimit::TextureLayers,
            u64::from(size.depth_or_array_layers),
            u64::from(limits.max_texture_array_layers),
        ));
    }
    Ok(())
}

/// Whether `limits` admit a buffer of `size` bytes used as `usage`.
///
/// A storage or uniform buffer is held to its binding limit as well: every
/// binding lumina makes of one covers the whole buffer.
fn check_buffer(
    limits: &wgpu::Limits,
    label: Option<&str>,
    size: u64,
    usage: wgpu::BufferUsages,
) -> Result<(), OverDeviceLimit> {
    let limits = [
        (true, DeviceLimit::BufferSize, limits.max_buffer_size),
        (
            usage.contains(wgpu::BufferUsages::STORAGE),
            DeviceLimit::StorageBinding,
            limits.max_storage_buffer_binding_size,
        ),
        (
            usage.contains(wgpu::BufferUsages::UNIFORM),
            DeviceLimit::UniformBinding,
            limits.max_uniform_buffer_binding_size,
        ),
    ];
    for (applies, limit, allowed) in limits {
        if applies && size > allowed {
            return Err(OverDeviceLimit::new(label, limit, size, allowed));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture_desc(
        dimension: wgpu::TextureDimension,
        width: u32,
        height: u32,
        layers: u32,
    ) -> wgpu::TextureDescriptor<'static> {
        wgpu::TextureDescriptor {
            label: Some("probe"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        }
    }

    /// A Raspberry Pi's V3DV: 4096-texel sides, WebGPU's defaults elsewhere.
    fn pi() -> wgpu::Limits {
        wgpu::Limits {
            max_texture_dimension_2d: 4096,
            ..wgpu::Limits::defaults()
        }
    }

    #[test]
    fn a_texture_at_the_devices_side_is_admitted_and_one_past_it_refused() {
        let d2 = wgpu::TextureDimension::D2;
        assert_eq!(
            check_texture(&pi(), &texture_desc(d2, 4096, 4096, 1)),
            Ok(())
        );
        assert_eq!(
            check_texture(&pi(), &texture_desc(d2, 100, 4097, 1)),
            Err(OverDeviceLimit {
                label: "probe".to_owned(),
                limit: DeviceLimit::TextureSide,
                requested: 4097,
                allowed: 4096,
            })
        );
    }

    #[test]
    fn a_2d_array_is_held_to_the_layer_limit_and_a_3d_texture_to_its_own_side() {
        let limits = wgpu::Limits::defaults();
        let layers = limits.max_texture_array_layers;
        let array = texture_desc(wgpu::TextureDimension::D2, 64, 64, layers + 1);
        assert_eq!(
            check_texture(&limits, &array).map_err(|e| e.limit),
            Err(DeviceLimit::TextureLayers)
        );

        let side = limits.max_texture_dimension_3d;
        let volume = texture_desc(wgpu::TextureDimension::D3, 4, 4, side + 1);
        assert_eq!(
            check_texture(&limits, &volume).map_err(|e| e.limit),
            Err(DeviceLimit::TextureSide)
        );
        let deep = texture_desc(wgpu::TextureDimension::D3, 4, 4, side);
        assert_eq!(check_texture(&limits, &deep), Ok(()));
    }

    #[test]
    fn a_buffer_is_held_to_the_size_limit_and_to_each_binding_its_usage_names() {
        let limits = wgpu::Limits::defaults();
        let copy = wgpu::BufferUsages::COPY_DST;
        let storage = wgpu::BufferUsages::STORAGE | copy;
        let uniform = wgpu::BufferUsages::UNIFORM | copy;
        let refused = |size, usage| {
            check_buffer(&limits, None, size, usage)
                .err()
                .map(|e| e.limit)
        };

        assert_eq!(refused(limits.max_buffer_size, copy), None);
        assert_eq!(
            refused(limits.max_buffer_size + 1, copy),
            Some(DeviceLimit::BufferSize)
        );
        assert_eq!(
            refused(limits.max_storage_buffer_binding_size, storage),
            None
        );
        assert_eq!(
            refused(limits.max_storage_buffer_binding_size + 1, storage),
            Some(DeviceLimit::StorageBinding)
        );
        assert_eq!(
            refused(limits.max_uniform_buffer_binding_size, uniform),
            None
        );
        assert_eq!(
            refused(limits.max_uniform_buffer_binding_size + 1, uniform),
            Some(DeviceLimit::UniformBinding)
        );
        assert_eq!(
            refused(limits.max_uniform_buffer_binding_size + 1, storage),
            None,
            "a storage buffer is not held to the uniform binding"
        );
    }

    #[test]
    fn a_frame_within_the_device_renders_at_its_own_size() {
        assert_eq!(
            fit_frame(3840, 2160, 4096),
            FrameFit {
                width: 3840,
                height: 2160,
                factor: 1.0
            }
        );
    }

    /// Two 4K displays spanned by one window on a Raspberry Pi, whose
    /// textures stop at 4096: the frame renders at half resolution.
    #[test]
    fn a_frame_past_the_device_renders_smaller_keeping_its_shape() {
        let fit = fit_frame(7680, 2160, 4096);
        assert_eq!((fit.width, fit.height), (4096, 1152));
        assert!((fit.factor - 4096.0 / 7680.0).abs() < 1e-6);

        let tall = fit_frame(1000, 9000, 8192);
        assert!(tall.width <= 8192 && tall.height == 8192);
    }

    #[test]
    fn a_refusal_names_the_resource_its_limit_and_both_sizes() {
        let error =
            OverDeviceLimit::new(Some("Scroll Cache"), DeviceLimit::TextureSide, 4320, 4096);
        assert_eq!(
            error.to_string(),
            "`Scroll Cache` needs 4320 texels along a side, past the device's \
             max_texture_dimension of 4096"
        );
    }

    #[test]
    fn texture_byte_estimate_covers_rgba_mips_layers_and_stencil() {
        let flat = texture_desc(wgpu::TextureDimension::D2, 1920, 1080, 1);
        assert_eq!(estimate_texture_bytes(&flat), 1920 * 1080 * 4);

        let mut mipped = texture_desc(wgpu::TextureDimension::D2, 4, 4, 2);
        mipped.mip_level_count = 3;
        // (4*4 + 2*2 + 1*1) * 2 layers * 4 B
        assert_eq!(estimate_texture_bytes(&mipped), (16 + 4 + 1) * 2 * 4);

        let mut stencil = texture_desc(wgpu::TextureDimension::D2, 100, 50, 1);
        stencil.format = wgpu::TextureFormat::Stencil8;
        assert_eq!(estimate_texture_bytes(&stencil), 100 * 50);
    }

    #[test]
    fn gpu_allocation_stats_delta_since_subtracts_saturating() {
        let before = GpuAllocationStats {
            buffers_created: 10,
            buffer_bytes_created: 1024,
            textures_created: 3,
            texture_bytes_created: 4096,
        };
        let after = GpuAllocationStats {
            buffers_created: 12,
            buffer_bytes_created: 1536,
            textures_created: 4,
            texture_bytes_created: 8192,
        };
        assert_eq!(
            after.delta_since(before),
            GpuAllocationStats {
                buffers_created: 2,
                buffer_bytes_created: 512,
                textures_created: 1,
                texture_bytes_created: 4096,
            }
        );
        assert_eq!(before.delta_since(after), GpuAllocationStats::default());
    }
}
