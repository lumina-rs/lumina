//! GPU texture management for SDF materials.
//!
//! This module provides [`TextureManager`] for loading and managing textures
//! that can be used with the SDF pipeline's uber-material system.
//!
//! # Example
//!
//! ```ignore
//! // Create texture manager
//! let mut textures = TextureManager::new(&device);
//!
//! // Load a texture from PNG bytes
//! let splash = textures.load_png(
//!     &device,
//!     &queue,
//!     sdf_pipeline.texture_bind_group_layout(),
//!     include_bytes!("assets/splash.png"),
//!     Some("Paint Splash"),
//! )?;
//!
//! // Use in a quad with 80% texture blend
//! let quad = QuadInstance::new()
//!     .with_texture(splash, 0.8);
//!
//! // Render with the texture bound
//! compositor.render(
//!     &mut encoder,
//!     &queue,
//!     &view,
//!     &sdf_pipeline,
//!     &instance_buffer,
//!     &quads,
//!     clear_color,
//!     time,
//!     textures.bind_group(splash),
//! );
//! ```

use std::collections::HashMap;

use crate::api::TextureId;

/// Texture loading errors.
#[derive(Debug, thiserror::Error)]
pub enum TextureError {
    /// Failed to decode image data.
    #[error("Failed to decode image: {0}")]
    Decode(String),
    /// Image format not supported.
    #[error("Unsupported image format")]
    UnsupportedFormat,
}

/// Manages GPU textures for the SDF pipeline.
///
/// TextureManager handles loading, caching, and binding textures for use
/// with the uber-material system. Each loaded texture gets a unique
/// [`TextureId`] that can be used in [`QuadInstance`](crate::QuadInstance).
pub struct TextureManager {
    /// Loaded textures indexed by ID
    textures: HashMap<u32, ManagedTexture>,
    /// Bind groups for each texture
    bind_groups: HashMap<u32, wgpu::BindGroup>,
    /// Next available texture ID (0 is reserved for NONE)
    next_id: u32,
    /// Shared sampler for all textures
    sampler: wgpu::Sampler,
}

/// A loaded GPU texture with metadata.
struct ManagedTexture {
    #[allow(dead_code)]
    texture: wgpu::Texture,
    #[allow(dead_code)]
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl TextureManager {
    /// Creates a new texture manager.
    ///
    /// The manager starts with no textures loaded. Texture ID 0 is reserved
    /// for "no texture" (pure vector rendering).
    pub fn new(device: &wgpu::Device) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureManager Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        Self {
            textures: HashMap::new(),
            bind_groups: HashMap::new(),
            next_id: 1, // 0 is reserved for NONE
            sampler,
        }
    }

    /// Loads a texture from PNG bytes.
    ///
    /// Returns a [`TextureId`] that can be used in [`QuadInstance::with_texture`]
    /// or via the style builder.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `bytes` - PNG image data
    /// * `label` - Optional debug label for the texture
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is invalid.
    pub fn load_png(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError> {
        let img = image::load_from_memory(bytes)
            .map_err(|e| TextureError::Decode(e.to_string()))?;
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();

        Ok(self.load_rgba(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &rgba,
            label,
        ))
    }

    /// Loads a texture from raw RGBA pixel data.
    ///
    /// This is the preferred method for embedded systems where you want to avoid
    /// image decoding overhead. The data is uploaded directly to the GPU without
    /// any processing. Use this with pre-converted `.raw` files or procedurally
    /// generated pixel data.
    ///
    /// Returns a [`TextureId`] that can be used in quads.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `pixels` - RGBA pixel data (4 bytes per pixel, row-major order)
    /// * `label` - Optional debug label for the texture
    ///
    /// # Panics
    ///
    /// Panics if `pixels.len() != width * height * 4` (data length mismatch).
    #[allow(clippy::too_many_arguments)]
    pub fn load_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
    ) -> TextureId {
        assert_eq!(
            pixels.len(),
            (width * height * 4) as usize,
            "Pixel data size mismatch: expected {} bytes, got {}",
            width * height * 4,
            pixels.len()
        );

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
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
        });

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Texture Bind Group"),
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
            },
        );
        self.bind_groups.insert(id, bind_group);

        TextureId(id)
    }

    /// Creates a procedural texture using a generator function.
    ///
    /// This is useful for creating textures at runtime, such as noise patterns,
    /// gradients, or paint splash effects.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout from [`SdfPipeline::texture_bind_group_layout`]
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `generator` - Function that returns RGBA values for each pixel coordinate
    /// * `label` - Optional debug label for the texture
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a simple gradient texture
    /// let gradient = textures.create_procedural(
    ///     &device, &queue, layout, 256, 256,
    ///     |x, y| {
    ///         let r = (x as f32 / 255.0 * 255.0) as u8;
    ///         let g = (y as f32 / 255.0 * 255.0) as u8;
    ///         [r, g, 128, 255]
    ///     },
    ///     Some("Gradient"),
    /// );
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn create_procedural(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        generator: impl Fn(u32, u32) -> [u8; 4],
        label: Option<&str>,
    ) -> TextureId {
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let rgba = generator(x, y);
                pixels.extend_from_slice(&rgba);
            }
        }

        self.load_rgba(device, queue, bind_group_layout, width, height, &pixels, label)
    }

    /// Gets the bind group for a texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    /// Use the returned bind group with [`Compositor::render`] or
    /// [`Compositor::render_with_backdrop`].
    pub fn bind_group(&self, id: TextureId) -> Option<&wgpu::BindGroup> {
        self.bind_groups.get(&id.0)
    }

    /// Returns the dimensions (width, height) of a texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    pub fn dimensions(&self, id: TextureId) -> Option<(u32, u32)> {
        self.textures.get(&id.0).map(|t| (t.width, t.height))
    }

    /// Returns the number of loaded textures.
    pub fn len(&self) -> usize {
        self.textures.len()
    }

    /// Returns `true` if no textures have been loaded.
    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// Returns information about a loaded texture.
    ///
    /// Returns `None` if the texture ID is invalid or is `TextureId::NONE`.
    pub fn get_info(&self, id: TextureId) -> Option<TextureInfo> {
        self.textures.get(&id.0).map(|t| TextureInfo {
            width: t.width,
            height: t.height,
        })
    }
}

/// Information about a loaded texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureInfo {
    /// Texture width in pixels.
    pub width: u32,
    /// Texture height in pixels.
    pub height: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_texture_id_starts_at_one() {
        // TextureId(0) is reserved for NONE
        assert_eq!(TextureId::NONE, TextureId(0));
    }

    #[test]
    fn test_texture_error_display() {
        let err = TextureError::Decode("invalid PNG".to_string());
        assert!(err.to_string().contains("invalid PNG"));

        let err = TextureError::UnsupportedFormat;
        assert!(err.to_string().contains("Unsupported"));
    }
}
