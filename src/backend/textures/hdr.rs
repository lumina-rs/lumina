//! High dynamic range (`Rgba16Float`) image loading and float mipmap generation.

use super::*;
use crate::backend::raster_decode::fit_float_to_side;

/// Converts f32 pixel data to f16 (half-precision) bytes for GPU upload.
///
/// Each f32 value is converted to IEEE 754 half-precision via the `half` crate.
/// The resulting bytes are in little-endian order, matching wgpu's expected layout
/// for `Rgba16Float` textures.
pub(super) fn f32_to_f16_bytes(data: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(data.len() * 2);
    for &val in data {
        bytes.extend_from_slice(&half::f16::from_f32(val).to_le_bytes());
    }
    bytes
}

/// Generates mipmaps for a Rgba16Float texture using CPU-side float image resizing.
///
/// Operates entirely in f32 space to avoid banding artifacts in dark gradients,
/// converting to f16 only for the GPU upload of each mip level.
fn generate_mipmaps_f16(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    base_f32: &[f32],
    mip_levels: u32,
) {
    let _span = tracing::debug_span!("generate_mipmaps_f16", width, height, mip_levels).entered();
    // Lanczos3 where the SDR chain box-averages: `imageops::thumbnail` clamps
    // its output to the subpixel's declared range, which for f32 is 0..1, so
    // it would flatten every HDR highlight. `resize` accumulates in f32 and
    // writes back unclamped.
    use image::{ImageBuffer, Rgba, imageops::FilterType};

    let Some(mut current) =
        ImageBuffer::<Rgba<f32>, Vec<f32>>::from_raw(width, height, base_f32.to_vec())
    else {
        return; // Invalid pixel data, skip mipmap generation
    };

    for level in 1..mip_levels {
        let new_width = (current.width() / 2).max(1);
        let new_height = (current.height() / 2).max(1);

        current = image::imageops::resize(&current, new_width, new_height, FilterType::Lanczos3);

        let f16_bytes = f32_to_f16_bytes(current.as_raw());

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &f16_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(new_width * 8), // 4 channels × 2 bytes per f16
                rows_per_image: Some(new_height),
            },
            wgpu::Extent3d {
                width: new_width,
                height: new_height,
                depth_or_array_layers: 1,
            },
        );
    }
}

impl TextureManager {
    /// Loads an HDR image (.hdr Radiance RGBE format) into a Rgba16Float texture.
    ///
    /// The image is decoded to linear f32 RGBA, then converted to f16 for GPU upload.
    /// HDR values > 1.0 are preserved — they flow through the Rgba16Float compositor
    /// intermediate and are tone-mapped at the final output stage.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `bytes` - Radiance HDR (.hdr) image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid HDR format.
    pub fn load_hdr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_hdr_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads an HDR image with options (mipmapping, etc.).
    ///
    /// Enable mipmaps for HDR images that will be displayed at varying sizes.
    /// Mipmap generation operates in f32 space before converting to f16,
    /// avoiding banding artifacts in dark gradients.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid HDR format.
    pub fn load_hdr_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!(
            "TextureManager::load_hdr",
            bytes = bytes.len(),
            label,
            mipmaps = ?options.mipmaps
        )
        .entered();
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Hdr)
            .map_err(|e| TextureError::Decode(format!("HDR decode error: {e}")))?;
        let (rgba32f, shrunk) =
            fit_float_to_side(img.to_rgba32f(), allocate::max_texture_side(device));
        self.shrunk_images += usize::from(shrunk);
        let (width, height) = rgba32f.dimensions();
        self.load_float_image(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            rgba32f.as_raw(),
            label,
            options,
        )
    }

    /// Loads an OpenEXR image into a Rgba16Float texture.
    ///
    /// The image is decoded to linear f32 RGBA, then converted to f16 for GPU upload.
    /// OpenEXR supports arbitrary float ranges, multi-channel data, and deep images —
    /// this method extracts the primary RGBA channels.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`Compositor::texture_bind_group_layout`](crate::Compositor::texture_bind_group_layout)
    /// * `bytes` - OpenEXR (.exr) image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid OpenEXR format.
    pub fn load_exr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        self.load_exr_with_options(
            device,
            queue,
            bind_group_layout,
            bytes,
            label,
            TextureOptions::default(),
        )
    }

    /// Loads an OpenEXR image with options (mipmapping, etc.).
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is not valid OpenEXR format.
    pub fn load_exr_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!(
            "TextureManager::load_exr",
            bytes = bytes.len(),
            label,
            mipmaps = ?options.mipmaps
        )
        .entered();
        let img = image::load_from_memory_with_format(bytes, image::ImageFormat::OpenExr)
            .map_err(|e| TextureError::Decode(format!("OpenEXR decode error: {e}")))?;
        let (rgba32f, shrunk) =
            fit_float_to_side(img.to_rgba32f(), allocate::max_texture_side(device));
        self.shrunk_images += usize::from(shrunk);
        let (width, height) = rgba32f.dimensions();
        self.load_float_image(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            rgba32f.as_raw(),
            label,
            options,
        )
    }

    /// Internal: creates a Rgba16Float texture from f32 pixel data.
    ///
    /// Shared implementation for `load_hdr` and `load_exr`. Converts f32 RGBA
    /// to f16 for GPU upload and optionally generates mipmaps in float space.
    #[allow(clippy::too_many_arguments)]
    fn load_float_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        rgba_f32: &[f32],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let _span = tracing::debug_span!("TextureManager::load_float_image", width, height, label)
            .entered();

        let mip_levels = if options.mipmaps.generates_chain() {
            calculate_mip_levels(width, height)
        } else {
            1
        };

        // Convert f32 to f16 bytes for GPU upload
        let f16_bytes = f32_to_f16_bytes(rgba_f32);

        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mip_levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;

        // Write base mip level
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &f16_bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8), // 4 channels × 2 bytes per f16
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        // Generate mipmaps in float space if requested
        if options.mipmaps.generates_chain() && mip_levels > 1 {
            generate_mipmaps_f16(queue, &texture, width, height, rgba_f32, mip_levels);
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = self.sampler_for(options.mipmaps);

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("HDR Texture Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });

        let id = self.next_id;
        self.next_id += 1;

        self.textures.insert(
            id,
            ManagedTexture {
                texture,
                view,
                width,
                height,
                mip_levels,
                mipmaps: options.mipmaps,
                format: wgpu::TextureFormat::Rgba16Float,
                generation: Arc::new(AtomicU64::new(1)),
            },
        );
        self.bind_groups.insert(id, bind_group);

        Ok(TextureId(id))
    }
}
