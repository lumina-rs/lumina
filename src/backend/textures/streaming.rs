//! Double-buffered streaming texture for high-frequency uploads.

use super::*;

/// A double-buffered texture for high-frequency 4K+ updates.
///
/// Uses two GPU textures internally, alternating between them each frame
/// to prevent GPU stalls during upload. When you call [`update`](Self::update),
/// data is written to the back buffer while the GPU reads from the front buffer,
/// then the buffers are swapped.
///
/// # When to Use
///
/// Use `StreamingTexture` instead of [`TextureManager::update`] when:
/// - Updating 4K+ textures at 144+ FPS (single buffer causes ~4ms stalls)
/// - Video playback where consistent frame timing is critical
/// - Real-time camera feeds or screen capture
///
/// # Example
///
/// ```ignore
/// let streaming = StreamingTexture::new(&device, layout, 3840, 2160, Some("4K Video"));
///
/// // Each frame
/// video_decoder.decode_frame(&mut pixels);
/// streaming.update(&queue, &pixels)?;
///
/// // Use streaming.bind_group() when rendering
/// ```
///
/// # Memory
///
/// Uses 2× the memory of a single texture (two full copies on GPU).
pub struct StreamingTexture {
    textures: [wgpu::Texture; 2],
    /// Views stored for potential custom descriptors in future.
    #[allow(dead_code)]
    views: [wgpu::TextureView; 2],
    bind_groups: [wgpu::BindGroup; 2],
    current: usize,
    width: u32,
    height: u32,
}

impl StreamingTexture {
    /// Creates a new double-buffered streaming texture.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`](crate::backend::pipelines::SdfPipeline::texture_bind_group_layout)
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `label` - Optional debug label
    pub fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let create_texture = |suffix: &str| {
            let label_str = label.map(|l| format!("{} {}", l, suffix));
            allocate::texture(
                device,
                &wgpu::TextureDescriptor {
                    label: label_str.as_deref(),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                },
            )
        };

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("StreamingTexture Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let tex_a = create_texture("A")?;
        let tex_b = create_texture("B")?;
        let view_a = tex_a.create_view(&wgpu::TextureViewDescriptor::default());
        let view_b = tex_b.create_view(&wgpu::TextureViewDescriptor::default());

        let create_bind_group = |view: &wgpu::TextureView, suffix: &str| {
            let label_str = label.map(|l| format!("{} BindGroup {}", l, suffix));
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: label_str.as_deref(),
                layout: bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };

        let bind_group_a = create_bind_group(&view_a, "A");
        let bind_group_b = create_bind_group(&view_b, "B");

        Ok(Self {
            textures: [tex_a, tex_b],
            views: [view_a, view_b],
            bind_groups: [bind_group_a, bind_group_b],
            current: 0,
            width,
            height,
        })
    }

    /// Updates the back buffer and swaps it to front.
    ///
    /// The GPU continues reading from the previous front buffer while
    /// we upload to the back buffer, preventing stalls.
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`.
    pub fn update(&mut self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<(), TextureError> {
        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        // Write to back buffer
        let back = 1 - self.current;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.textures[back],
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(self.width * 4),
                rows_per_image: Some(self.height),
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );

        // Swap buffers
        self.current = back;
        Ok(())
    }

    /// Returns the bind group for the current front buffer.
    ///
    /// Use this when rendering to read from the most recently updated texture.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_groups[self.current]
    }

    /// Returns (width, height) of the texture.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Returns the width of the texture in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Returns the height of the texture in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }
}
