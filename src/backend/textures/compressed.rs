//! Block-compressed texture formats and async staging buffer uploads.

use super::*;

/// GPU-compressed texture format.
///
/// Compressed textures use 4× less memory and bandwidth than RGBA8.
/// Different formats are supported on different platforms:
///
/// | Format | Platforms | Quality |
/// |--------|-----------|---------|
/// | BC1 | Windows, Linux, macOS | Low (no alpha) |
/// | BC3 | Windows, Linux, macOS | Medium |
/// | BC7 | Modern desktop | High |
/// | ASTC 4×4 | iOS, modern Android | High |
/// | ETC2 | Android, WebGL | Medium |
///
/// # Workflow
///
/// 1. Pre-compress textures during build with tools like `texconv`, `astcenc`, or `basisu`
/// 2. Check [`is_supported`](Self::is_supported) at runtime
/// 3. Load with [`TextureManager::load_compressed`]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CompressedFormat {
    /// BC1 (DXT1) - 4:1 compression, 1-bit alpha. Desktop only.
    Bc1,
    /// BC3 (DXT5) - 4:1 compression, full alpha. Desktop only.
    Bc3,
    /// BC7 - 4:1 compression, highest quality. Modern desktop (DX11+).
    Bc7,
    /// ASTC 4×4 block - 4:1 compression. Mobile (iOS, modern Android).
    Astc4x4,
    /// ETC2 RGB - 4:1 compression. Mobile (Android, WebGL).
    Etc2,
}

impl CompressedFormat {
    /// Returns the wgpu texture format for this compression type.
    pub fn wgpu_format(self) -> wgpu::TextureFormat {
        match self {
            Self::Bc1 => wgpu::TextureFormat::Bc1RgbaUnormSrgb,
            Self::Bc3 => wgpu::TextureFormat::Bc3RgbaUnormSrgb,
            Self::Bc7 => wgpu::TextureFormat::Bc7RgbaUnormSrgb,
            Self::Astc4x4 => wgpu::TextureFormat::Astc {
                block: wgpu::AstcBlock::B4x4,
                channel: wgpu::AstcChannel::UnormSrgb,
            },
            Self::Etc2 => wgpu::TextureFormat::Etc2Rgb8UnormSrgb,
        }
    }

    /// Returns the block size (width, height) for this format.
    ///
    /// All current formats use 4×4 blocks.
    pub fn block_size(self) -> (u32, u32) {
        (4, 4)
    }

    /// Returns bytes per block for this format.
    pub fn bytes_per_block(self) -> u32 {
        match self {
            Self::Bc1 | Self::Etc2 => 8,
            Self::Bc3 | Self::Bc7 | Self::Astc4x4 => 16,
        }
    }

    /// Checks if the device supports this compressed format.
    pub fn is_supported(self, device: &wgpu::Device) -> bool {
        let features = device.features();
        match self {
            Self::Bc1 | Self::Bc3 | Self::Bc7 => {
                features.contains(wgpu::Features::TEXTURE_COMPRESSION_BC)
            }
            Self::Astc4x4 => features.contains(wgpu::Features::TEXTURE_COMPRESSION_ASTC),
            Self::Etc2 => features.contains(wgpu::Features::TEXTURE_COMPRESSION_ETC2),
        }
    }

    /// Returns the best available compressed format for the device.
    ///
    /// Prefers BC7 (highest quality) on desktop, then BC3, then mobile formats.
    /// Returns `None` if no compressed format is supported.
    pub fn best_available(device: &wgpu::Device) -> Option<Self> {
        // Prefer quality: BC7 > BC3 > BC1 > ASTC > ETC2
        if Self::Bc7.is_supported(device) {
            Some(Self::Bc7)
        } else if Self::Bc3.is_supported(device) {
            Some(Self::Bc3)
        } else if Self::Bc1.is_supported(device) {
            Some(Self::Bc1)
        } else if Self::Astc4x4.is_supported(device) {
            Some(Self::Astc4x4)
        } else if Self::Etc2.is_supported(device) {
            Some(Self::Etc2)
        } else {
            None
        }
    }

    /// Calculates the expected data size for a compressed texture.
    pub fn data_size(self, width: u32, height: u32) -> usize {
        let (block_w, block_h) = self.block_size();
        let blocks_x = width.div_ceil(block_w);
        let blocks_y = height.div_ceil(block_h);
        (blocks_x * blocks_y * self.bytes_per_block()) as usize
    }
}

impl TextureManager {
    /// Loads a compressed texture from pre-compressed data.
    ///
    /// The data must already be in the specified compressed format.
    /// Use tools like `texconv` (DirectXTex), `astcenc`, or `basisu` to compress
    /// textures during your build process.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue
    /// * `bind_group_layout` - The texture bind group layout
    /// * `format` - The compressed format of the data
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `data` - Pre-compressed texture data
    /// * `label` - Optional debug label
    ///
    /// # Errors
    ///
    /// - [`TextureError::CompressedFormatNotSupported`] if the GPU doesn't support the format
    /// - [`TextureError::SizeMismatch`] if data size doesn't match expected block size
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Check for format support first
    /// if let Some(format) = CompressedFormat::best_available(&device) {
    ///     let bc7_data = include_bytes!("assets/atlas.bc7");
    ///     let atlas = textures.load_compressed(
    ///         &device, &queue, layout,
    ///         format, 2048, 2048, bc7_data,
    ///         Some("UI Atlas"),
    ///     )?;
    /// }
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn load_compressed(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        format: CompressedFormat,
        width: u32,
        height: u32,
        data: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        if !format.is_supported(device) {
            return Err(TextureError::CompressedFormatNotSupported);
        }

        let expected_size = format.data_size(width, height);
        if data.len() != expected_size {
            return Err(TextureError::SizeMismatch {
                expected: expected_size,
                actual: data.len(),
            });
        }

        let (block_w, _) = format.block_size();
        let blocks_x = width.div_ceil(block_w);

        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: format.wgpu_format(),
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(blocks_x * format.bytes_per_block()),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Compressed Texture Bind Group"),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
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
                mip_levels: 1,
                mipmaps: Mipmaps::None,
                format: format.wgpu_format(),
                generation: Arc::new(AtomicU64::new(1)),
            },
        );
        self.bind_groups.insert(id, bind_group);

        Ok(TextureId(id))
    }
}

// =============================================================================
// STAGING BUFFER (Async Upload)
// =============================================================================

/// A staging buffer for non-blocking large texture uploads.
///
/// For very large textures (>2K), `queue.write_texture()` may block the CPU
/// if the GPU is busy. This staging buffer allows uploading data without
/// blocking, with the actual GPU copy happening during command submission.
///
/// # When to Use
///
/// Use staging buffers when:
/// - Uploading large textures (2K+) while maintaining smooth frame rate
/// - Loading textures in the background
/// - Streaming texture data from disk/network
///
/// # Example
///
/// ```ignore
/// let staging = TextureStagingBuffer::new(&device, 2048, 2048, Some("Large Texture"));
///
/// // Write data (immediate, doesn't wait for GPU)
/// staging.write(&queue, &large_pixel_data);
///
/// // Copy to texture during command encoding
/// staging.encode_copy_to_texture(&mut encoder, &texture.texture);
/// ```
pub struct TextureStagingBuffer {
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
}

impl TextureStagingBuffer {
    /// Creates a new staging buffer for textures of the given size.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `label` - Optional debug label
    ///
    /// # Errors
    ///
    /// [`TextureError::TooLarge`] when `width` × `height` RGBA pixels pass
    /// the device's largest buffer.
    pub fn new(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let label_str = label.map(|l| format!("{} Staging", l));
        let buffer = allocate::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: label_str.as_deref(),
                size: u64::from(width) * u64::from(height) * 4,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            },
        )?;

        Ok(Self {
            buffer,
            width,
            height,
        })
    }

    /// Writes pixel data to the staging buffer.
    ///
    /// This is a synchronous write that doesn't block on the GPU.
    /// The data will be copied to the GPU buffer immediately.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::SizeMismatch`] if pixel data size is wrong.
    pub fn write(&self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<(), TextureError> {
        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_buffer(&self.buffer, 0, pixels);
        Ok(())
    }

    /// Encodes a copy from the staging buffer to a texture.
    ///
    /// Call this during command encoding. The actual copy happens
    /// when the command buffer is submitted.
    pub fn encode_copy_to_texture(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
    ) {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &self.buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.width * 4),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Returns (width, height) of the staging buffer.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
