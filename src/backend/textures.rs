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
//!
//! # Real-Time Updates
//!
//! Textures can be updated every frame for visualizers, video playback, or dynamic content:
//!
//! ```ignore
//! // Load once
//! let tex = textures.load_rgba(&device, &queue, layout, 256, 256, &initial, None);
//!
//! // Update every frame (~30-80μs for 256-512px textures)
//! loop {
//!     generate_visualization(&mut pixels);
//!     textures.update(&queue, tex, &pixels)?;
//!     // render...
//! }
//! ```

use std::collections::HashMap;

use crate::api::TextureId;

/// Texture loading and update errors.
#[derive(Debug, thiserror::Error)]
pub enum TextureError {
    /// Failed to decode image data.
    #[error("Failed to decode image: {0}")]
    Decode(String),

    /// Image format not supported.
    #[error("Unsupported image format")]
    UnsupportedFormat,

    /// The texture ID does not exist.
    #[error("Invalid texture ID: {0:?}")]
    InvalidId(TextureId),

    /// Pixel data size doesn't match texture dimensions.
    #[error("Pixel data size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch {
        /// Expected byte count (width * height * 4).
        expected: usize,
        /// Actual byte count provided.
        actual: usize,
    },

    /// Update region exceeds texture bounds.
    #[error("Region {x},{y} + {width}x{height} exceeds texture bounds {tex_width}x{tex_height}")]
    RegionOutOfBounds {
        /// Region X offset.
        x: u32,
        /// Region Y offset.
        y: u32,
        /// Region width.
        width: u32,
        /// Region height.
        height: u32,
        /// Texture width.
        tex_width: u32,
        /// Texture height.
        tex_height: u32,
    },
}

/// Options for texture creation.
#[derive(Debug, Clone, Default)]
pub struct TextureOptions {
    /// Generate mipmaps for quality at all scales.
    ///
    /// Recommended for textures that will be displayed at varying sizes
    /// (album art with beat pulse, zoomable UIs, etc.).
    ///
    /// Adds ~33% memory overhead and ~2ms generation time per 1024×1024 texture.
    pub mipmaps: bool,
}

/// Manages GPU textures for the SDF pipeline.
///
/// TextureManager handles loading, caching, and binding textures for use
/// with the uber-material system. Each loaded texture gets a unique
/// [`TextureId`] that can be used in [`QuadInstance`](crate::QuadInstance).
///
/// # Real-Time Updates
///
/// All textures support real-time updates via [`update`](Self::update),
/// [`update_region`](Self::update_region), or [`update_procedural`](Self::update_procedural).
/// This is much more efficient than creating a new texture each frame.
///
/// # Lifecycle Management
///
/// Use [`resize`](Self::resize) to change texture dimensions in-place (e.g., window resize)
/// and [`remove`](Self::remove) to explicitly free GPU memory.
pub struct TextureManager {
    /// Loaded textures indexed by ID
    textures: HashMap<u32, ManagedTexture>,
    /// Bind groups for each texture
    bind_groups: HashMap<u32, wgpu::BindGroup>,
    /// Next available texture ID (0 is reserved for NONE)
    next_id: u32,
    /// Shared sampler for all textures (linear filtering)
    sampler: wgpu::Sampler,
    /// Shared sampler with mipmapping enabled
    mipmap_sampler: wgpu::Sampler,
}

/// A loaded GPU texture with metadata.
struct ManagedTexture {
    texture: wgpu::Texture,
    /// Stored for potential custom view descriptors in future.
    #[allow(dead_code)]
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    /// Number of mip levels (1 = no mipmaps)
    mip_levels: u32,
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

        let mipmap_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureManager Mipmap Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            // Use anisotropic filtering for mipmapped textures
            anisotropy_clamp: 16,
            ..Default::default()
        });

        Self {
            textures: HashMap::new(),
            bind_groups: HashMap::new(),
            next_id: 1, // 0 is reserved for NONE
            sampler,
            mipmap_sampler,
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
        self.load_png_with_options(device, queue, bind_group_layout, bytes, label, TextureOptions::default())
    }

    /// Loads a texture from PNG bytes with options.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout
    /// * `bytes` - PNG image data
    /// * `label` - Optional debug label for the texture
    /// * `options` - Texture creation options (mipmapping, etc.)
    ///
    /// # Errors
    ///
    /// Returns [`TextureError::Decode`] if the image data is invalid.
    pub fn load_png_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> Result<TextureId, TextureError> {
        let img = image::load_from_memory(bytes)
            .map_err(|e| TextureError::Decode(e.to_string()))?;
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();

        Ok(self.load_rgba_with_options(
            device,
            queue,
            bind_group_layout,
            width,
            height,
            &rgba,
            label,
            options,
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
        self.load_rgba_with_options(device, queue, bind_group_layout, width, height, pixels, label, TextureOptions::default())
    }

    /// Loads a texture from raw RGBA pixel data with options.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `queue` - The WGPU queue for texture uploads
    /// * `bind_group_layout` - The texture bind group layout
    /// * `width` - Texture width in pixels
    /// * `height` - Texture height in pixels
    /// * `pixels` - RGBA pixel data (4 bytes per pixel, row-major order)
    /// * `label` - Optional debug label for the texture
    /// * `options` - Texture creation options (mipmapping, etc.)
    ///
    /// # Panics
    ///
    /// Panics if `pixels.len() != width * height * 4` (data length mismatch).
    #[allow(clippy::too_many_arguments)]
    pub fn load_rgba_with_options(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
        options: TextureOptions,
    ) -> TextureId {
        assert_eq!(
            pixels.len(),
            (width * height * 4) as usize,
            "Pixel data size mismatch: expected {} bytes, got {}",
            width * height * 4,
            pixels.len()
        );

        let mip_levels = if options.mipmaps {
            calculate_mip_levels(width, height)
        } else {
            1
        };

        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        // Write base mip level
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

        // Generate mipmaps if requested
        if options.mipmaps && mip_levels > 1 {
            generate_mipmaps(queue, &texture, width, height, pixels, mip_levels);
        }

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = if options.mipmaps {
            &self.mipmap_sampler
        } else {
            &self.sampler
        };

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

    /// Updates an existing texture with new pixel data.
    ///
    /// This is the recommended way to update textures every frame for
    /// visualizers, video playback, or dynamic content. Much faster than
    /// creating a new texture each frame.
    ///
    /// # Performance
    ///
    /// | Resolution | Time | Notes |
    /// |------------|------|-------|
    /// | 256×256 | ~30μs | Negligible |
    /// | 512×512 | ~80μs | Fine for 144 FPS |
    /// | 1024×1024 | ~250μs | Fine for 60 FPS |
    /// | 1920×1080 | ~500μs | Budget 3% at 60 FPS |
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    /// - [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Load once
    /// let tex = textures.load_rgba(&device, &queue, layout, 256, 256, &initial, None);
    ///
    /// // Update every frame
    /// loop {
    ///     generate_visualization(&mut pixels);
    ///     textures.update(&queue, tex, &pixels)?;
    ///     // render...
    /// }
    /// ```
    pub fn update(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        let tex = self.textures.get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let expected = (tex.width * tex.height * 4) as usize;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tex.width * 4),
                rows_per_image: Some(tex.height),
            },
            wgpu::Extent3d {
                width: tex.width,
                height: tex.height,
                depth_or_array_layers: 1,
            },
        );

        // Regenerate mipmaps if the texture has them
        if tex.mip_levels > 1 {
            generate_mipmaps(queue, &tex.texture, tex.width, tex.height, pixels, tex.mip_levels);
        }

        Ok(())
    }

    /// Updates a rectangular region of an existing texture.
    ///
    /// More efficient than full update when only part changes. Perfect for:
    /// - Scrolling spectrograms (update one column at a time)
    /// - Partial video decode
    /// - Incremental drawing
    ///
    /// # Performance
    ///
    /// Updating a single column (1×256): ~5μs
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    /// - [`TextureError::RegionOutOfBounds`] if region exceeds texture dimensions
    /// - [`TextureError::SizeMismatch`] if `pixels.len() != width * height * 4`
    ///
    /// # Note
    ///
    /// Partial updates do NOT regenerate mipmaps. If the texture has mipmaps
    /// and you need them updated, call [`update`](Self::update) with the full
    /// pixel data after making your region updates.
    pub fn update_region(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        let tex = self.textures.get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        // Bounds check
        if x + width > tex.width || y + height > tex.height {
            return Err(TextureError::RegionOutOfBounds {
                x, y, width, height,
                tex_width: tex.width,
                tex_height: tex.height,
            });
        }

        let expected = (width * height * 4) as usize;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &tex.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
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

        Ok(())
    }

    /// Updates a texture using a generator function.
    ///
    /// Convenience method that handles pixel buffer allocation internally.
    /// Useful for procedural updates without manual buffer management.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Animated noise
    /// textures.update_procedural(&queue, tex, |x, y| {
    ///     let t = time * 0.001;
    ///     let v = ((x as f32 * 0.1 + t).sin() * (y as f32 * 0.1 + t).cos() * 127.0 + 128.0) as u8;
    ///     [v, v, v, 255]
    /// })?;
    /// ```
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn update_procedural(
        &self,
        queue: &wgpu::Queue,
        id: TextureId,
        generator: impl Fn(u32, u32) -> [u8; 4],
    ) -> Result<(), TextureError> {
        let tex = self.textures.get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let mut pixels = Vec::with_capacity((tex.width * tex.height * 4) as usize);
        for y in 0..tex.height {
            for x in 0..tex.width {
                pixels.extend_from_slice(&generator(x, y));
            }
        }

        // Reuse update() for the actual write
        self.update(queue, id, &pixels)
    }

    /// Resizes a texture, discarding old content.
    ///
    /// Creates a new GPU texture with the new dimensions. The old texture
    /// is dropped. The TextureId remains valid but now points to a
    /// different-sized texture.
    ///
    /// # Use Case
    ///
    /// Window resize for render-to-texture scenarios.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        id: TextureId,
        new_width: u32,
        new_height: u32,
    ) -> Result<(), TextureError> {
        let old_tex = self.textures.get(&id.0)
            .ok_or(TextureError::InvalidId(id))?;

        let mip_levels = old_tex.mip_levels;
        let use_mipmaps = mip_levels > 1;

        // Recalculate mip levels for new size if mipmaps were enabled
        let new_mip_levels = if use_mipmaps {
            calculate_mip_levels(new_width, new_height)
        } else {
            1
        };

        // Create new texture with new dimensions
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Resized Texture"),
            size: wgpu::Extent3d {
                width: new_width,
                height: new_height,
                depth_or_array_layers: 1,
            },
            mip_level_count: new_mip_levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let sampler = if use_mipmaps {
            &self.mipmap_sampler
        } else {
            &self.sampler
        };

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Resized Texture Bind Group"),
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

        // Replace old texture
        self.textures.insert(id.0, ManagedTexture {
            texture,
            view,
            width: new_width,
            height: new_height,
            mip_levels: new_mip_levels,
        });
        self.bind_groups.insert(id.0, bind_group);

        Ok(())
    }

    /// Removes a texture, freeing GPU memory.
    ///
    /// The TextureId becomes invalid after this call.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidId`] if the texture ID doesn't exist
    pub fn remove(&mut self, id: TextureId) -> Result<(), TextureError> {
        if self.textures.remove(&id.0).is_none() {
            return Err(TextureError::InvalidId(id));
        }
        self.bind_groups.remove(&id.0);
        Ok(())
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

/// Calculates the number of mip levels for a texture.
fn calculate_mip_levels(width: u32, height: u32) -> u32 {
    (width.max(height) as f32).log2().floor() as u32 + 1
}

/// Generates mipmaps for a texture using CPU-side image resizing.
fn generate_mipmaps(
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
    width: u32,
    height: u32,
    base_pixels: &[u8],
    mip_levels: u32,
) {
    use image::{RgbaImage, imageops::FilterType};

    let Some(mut current) = RgbaImage::from_raw(width, height, base_pixels.to_vec()) else {
        return; // Invalid pixel data, skip mipmap generation
    };

    for level in 1..mip_levels {
        let new_width = (current.width() / 2).max(1);
        let new_height = (current.height() / 2).max(1);

        current = image::imageops::resize(
            &current,
            new_width,
            new_height,
            FilterType::Lanczos3,
        );

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &current,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(new_width * 4),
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

#[cfg(test)]
mod tests {
    use super::*;

    // ==================== TextureId Tests ====================

    #[test]
    fn texture_id_none_is_zero() {
        assert_eq!(TextureId::NONE, TextureId(0));
    }

    #[test]
    fn texture_id_equality() {
        assert_eq!(TextureId(1), TextureId(1));
        assert_ne!(TextureId(1), TextureId(2));
    }

    #[test]
    fn texture_id_debug_format() {
        let id = TextureId(42);
        assert_eq!(format!("{:?}", id), "TextureId(42)");
    }

    // ==================== TextureError Tests ====================

    #[test]
    fn error_decode_display() {
        let err = TextureError::Decode("bad header".into());
        assert!(err.to_string().contains("bad header"));
    }

    #[test]
    fn error_size_mismatch_display() {
        let err = TextureError::SizeMismatch { expected: 1024, actual: 512 };
        let msg = err.to_string();
        assert!(msg.contains("1024"));
        assert!(msg.contains("512"));
    }

    #[test]
    fn error_region_out_of_bounds_display() {
        let err = TextureError::RegionOutOfBounds {
            x: 100, y: 100, width: 200, height: 200,
            tex_width: 256, tex_height: 256,
        };
        let msg = err.to_string();
        assert!(msg.contains("100"));
        assert!(msg.contains("256"));
    }

    #[test]
    fn error_invalid_id_display() {
        let err = TextureError::InvalidId(TextureId(99));
        assert!(err.to_string().contains("99"));
    }

    #[test]
    fn error_unsupported_format_display() {
        let err = TextureError::UnsupportedFormat;
        assert!(err.to_string().contains("Unsupported"));
    }

    // ==================== TextureInfo Tests ====================

    #[test]
    fn texture_info_equality() {
        let a = TextureInfo { width: 64, height: 64 };
        let b = TextureInfo { width: 64, height: 64 };
        let c = TextureInfo { width: 128, height: 64 };
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    // ==================== TextureOptions Tests ====================

    #[test]
    fn texture_options_default() {
        let opts = TextureOptions::default();
        assert!(!opts.mipmaps);
    }

    // ==================== Mipmap Calculation Tests ====================

    #[test]
    fn mip_levels_power_of_two() {
        assert_eq!(calculate_mip_levels(256, 256), 9);  // 256 → 1
        assert_eq!(calculate_mip_levels(1024, 1024), 11);
        assert_eq!(calculate_mip_levels(1, 1), 1);
    }

    #[test]
    fn mip_levels_non_power_of_two() {
        // max(300,200) = 300, log2(300) ≈ 8.2, floor = 8, +1 = 9
        assert_eq!(calculate_mip_levels(300, 200), 9);
        // max(1920,1080) = 1920, log2(1920) ≈ 10.9, floor = 10, +1 = 11
        assert_eq!(calculate_mip_levels(1920, 1080), 11);
    }

    #[test]
    fn mip_levels_asymmetric() {
        // max(512, 64) = 512, log2(512) = 9, +1 = 10
        assert_eq!(calculate_mip_levels(512, 64), 10);
        assert_eq!(calculate_mip_levels(64, 512), 10);
    }
}
