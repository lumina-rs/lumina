//! Fixed-size GPU texture array for batching same-dimension textures.

use super::*;

/// A texture array that packs multiple same-sized textures into layers.
///
/// Reduces bind group switches when rendering many different textures.
/// All textures in the array must have the same dimensions.
///
/// # When to Use
///
/// Use `TextureArray` when rendering 100+ different textures per frame:
/// - Tile-based games (terrain tiles, item icons)
/// - Icon grids (file browsers, emoji pickers)
/// - Sprite sheets where each sprite needs independent control
///
/// # Example
///
/// ```ignore
/// // Create array for up to 256 32×32 icons
/// let mut icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
///
/// // Load icons
/// let sword = icons.add(&queue, &sword_pixels)?;
/// let shield = icons.add(&queue, &shield_pixels)?;
///
/// // Render with single bind group bound for all icons
/// for item in inventory {
///     quads.push(QuadInstance::new()
///         .at(item.x, item.y)
///         .size(32.0, 32.0)
///         .with_texture_layer(item.icon_layer, 1.0));
/// }
/// ```
///
/// # Shader Integration
///
/// The shader must use `texture_2d_array` instead of `texture_2d`:
/// ```wgsl
/// @group(2) @binding(0) var texture_array: texture_2d_array<f32>;
/// let color = textureSample(texture_array, sampler, uv, layer);
/// ```
pub struct TextureArray {
    texture: wgpu::Texture,
    #[allow(dead_code)]
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    layer_count: u32,
    max_layers: u32,
}

impl TextureArray {
    /// Creates a new texture array.
    ///
    /// # Arguments
    ///
    /// * `device` - The WGPU device
    /// * `bind_group_layout` - The texture array bind group layout
    /// * `width` - Width of each texture in the array
    /// * `height` - Height of each texture in the array
    /// * `max_layers` - Maximum number of textures the array can hold
    /// * `label` - Optional debug label
    ///
    /// # Note
    ///
    /// Requires a bind group layout with `texture_2d_array` view dimension.
    pub fn new(
        device: &wgpu::Device,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        max_layers: u32,
        label: Option<&str>,
    ) -> Result<Self, TextureError> {
        let texture = allocate::texture(
            device,
            &wgpu::TextureDescriptor {
                label,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: max_layers,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
        )?;

        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("TextureArray Sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let label_str = label.map(|l| format!("{} BindGroup", l));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: label_str.as_deref(),
            layout: bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });

        Ok(Self {
            texture,
            view,
            bind_group,
            width,
            height,
            layer_count: 0,
            max_layers,
        })
    }

    /// Adds a texture to the array, returning its layer index.
    ///
    /// # Errors
    ///
    /// - [`TextureError::ArrayFull`] if the array has reached max_layers
    /// - [`TextureError::SizeMismatch`] if pixel data size is wrong
    pub fn add(&mut self, queue: &wgpu::Queue, pixels: &[u8]) -> Result<u32, TextureError> {
        if self.layer_count >= self.max_layers {
            return Err(TextureError::ArrayFull {
                max_layers: self.max_layers,
            });
        }

        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        let layer = self.layer_count;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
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

        self.layer_count += 1;
        Ok(layer)
    }

    /// Updates an existing layer in the array.
    ///
    /// # Errors
    ///
    /// - [`TextureError::InvalidLayer`] if the layer index is out of range
    /// - [`TextureError::SizeMismatch`] if pixel data size is wrong
    pub fn update_layer(
        &self,
        queue: &wgpu::Queue,
        layer: u32,
        pixels: &[u8],
    ) -> Result<(), TextureError> {
        if layer >= self.layer_count {
            return Err(TextureError::InvalidLayer {
                layer,
                count: self.layer_count,
            });
        }

        let expected = self.width as usize * self.height as usize * 4;
        if pixels.len() != expected {
            return Err(TextureError::SizeMismatch {
                expected,
                actual: pixels.len(),
            });
        }

        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: 0,
                    y: 0,
                    z: layer,
                },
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

        Ok(())
    }

    /// Returns the single bind group for all textures in the array.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    /// Returns the number of textures currently in the array.
    pub fn len(&self) -> u32 {
        self.layer_count
    }

    /// Returns true if no textures have been added.
    pub fn is_empty(&self) -> bool {
        self.layer_count == 0
    }

    /// Returns the maximum number of layers this array can hold.
    pub fn capacity(&self) -> u32 {
        self.max_layers
    }

    /// Returns (width, height) of each texture in the array.
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
