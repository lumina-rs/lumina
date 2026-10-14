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
//! `tests/limits_register.rs` lists the creation calls still made anywhere
//! else, and fails on a new one.

use std::fmt;

/// The limit a refused texture or buffer would pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    Ok(device.create_buffer(desc))
}

/// Creates a texture, or refuses one `device` cannot hold.
pub(crate) fn texture(
    device: &wgpu::Device,
    desc: &wgpu::TextureDescriptor<'_>,
) -> Result<wgpu::Texture, OverDeviceLimit> {
    check_texture(&device.limits(), desc)?;
    Ok(device.create_texture(desc))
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
    device.create_texture(&wgpu::TextureDescriptor {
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
    })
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
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: std::mem::size_of::<T>() as u64,
        usage,
        mapped_at_creation: false,
    })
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
    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(contents),
        usage,
    })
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
    fn a_refusal_names_the_resource_its_limit_and_both_sizes() {
        let error =
            OverDeviceLimit::new(Some("Scroll Cache"), DeviceLimit::TextureSide, 4320, 4096);
        assert_eq!(
            error.to_string(),
            "`Scroll Cache` needs 4320 texels along a side, past the device's \
             max_texture_dimension of 4096"
        );
    }
}
