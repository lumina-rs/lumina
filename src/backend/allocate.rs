//! Every GPU texture and buffer the crate creates, held against the device's
//! limits.
//!
//! wgpu reports a texture or buffer past a device limit as a validation error.
//! With no error handler installed, a native build panics on it, and the web
//! loses the resource and every draw that reads it, silently. Lumina installs
//! no handler (a host's device may carry its own), so a size the device cannot
//! hold must never reach wgpu, and every texture and buffer is created here.
//!
//! A size fixed when the crate compiles goes through [`fixed_texture`],
//! [`buffer_for`] or [`buffer_from`], which hold it against the smallest
//! device wgpu runs on when the crate builds, so they cannot fail. The check
//! is a `const` assertion in a generic function: `cargo build` and `cargo
//! test` evaluate it, `cargo check` does not.
//!
//! `tests/limits_register.rs` lists the creation calls still made anywhere
//! else, and fails on a new one.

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
