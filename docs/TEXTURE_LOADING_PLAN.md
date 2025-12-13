# Texture Loading Implementation Plan

This document outlines the implementation of texture loading for Lumina's SDF pipeline, completing the existing partially-implemented texture system.

## Current State

The texture system is ~80% complete:

| Component | Status |
|-----------|--------|
| `TextureId` type | Implemented |
| `Style` API (`.texture()`, `.grunge_texture()`) | Implemented |
| `QuadInstance` buffer layout (`texture_params`) | Implemented |
| SDF shader uber-material | Implemented |
| Bind group layout in `SdfPipeline` | Implemented |
| Dummy texture fallback | Implemented |
| **Texture loading** | **Missing** |
| **Custom bind group creation** | **Missing** |
| **Compositor texture binding** | **Missing** |

## Implementation

### Step 1: Add `image` to Production Dependencies

**File:** `Cargo.toml`

Move `image` from `dev-dependencies` to `dependencies`:

```toml
[dependencies]
image = { version = "0.25", default-features = false, features = ["png"] }
```

Only PNG is needed initially; add more formats as required.

---

### Step 2: Create TextureManager

**File:** `src/backend/textures.rs` (new file)

```rust
//! GPU texture management for SDF materials.

use std::collections::HashMap;
use crate::api::TextureId;

/// Manages GPU textures for the SDF pipeline.
pub struct TextureManager {
    /// Loaded textures indexed by TextureId
    textures: HashMap<u32, ManagedTexture>,
    /// Bind groups for each texture
    bind_groups: HashMap<u32, wgpu::BindGroup>,
    /// Next available texture ID
    next_id: u32,
    /// Shared sampler for all textures
    sampler: wgpu::Sampler,
}

/// A loaded GPU texture.
struct ManagedTexture {
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl TextureManager {
    /// Creates a new texture manager.
    pub fn new(device: &wgpu::Device) -> Self;

    /// Loads a texture from PNG bytes.
    /// Returns a TextureId that can be used in QuadInstance.
    pub fn load_png(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: Option<&str>,
    ) -> Result<TextureId, TextureError>;

    /// Loads a texture from raw RGBA pixels.
    pub fn load_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        pixels: &[u8],
        label: Option<&str>,
    ) -> TextureId;

    /// Creates a procedural texture (for paint splash effects).
    pub fn create_procedural(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bind_group_layout: &wgpu::BindGroupLayout,
        width: u32,
        height: u32,
        generator: impl Fn(u32, u32) -> [u8; 4],
        label: Option<&str>,
    ) -> TextureId;

    /// Gets the bind group for a texture.
    pub fn bind_group(&self, id: TextureId) -> Option<&wgpu::BindGroup>;

    /// Returns texture dimensions.
    pub fn dimensions(&self, id: TextureId) -> Option<(u32, u32)>;
}

/// Texture loading errors.
#[derive(Debug)]
pub enum TextureError {
    /// Failed to decode image
    Decode(String),
    /// Image format not supported
    UnsupportedFormat,
}
```

**Implementation details:**

```rust
impl TextureManager {
    pub fn new(device: &wgpu::Device) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("Texture Manager Sampler"),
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
            device, queue, bind_group_layout,
            width, height, &rgba,
            label,
        ))
    }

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
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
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
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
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

        self.textures.insert(id, ManagedTexture { texture, view, width, height });
        self.bind_groups.insert(id, bind_group);

        TextureId(id)
    }

    pub fn bind_group(&self, id: TextureId) -> Option<&wgpu::BindGroup> {
        self.bind_groups.get(&id.0)
    }
}
```

---

### Step 3: Add Textured Render Method to Compositor

**File:** `src/compositor/mod.rs`

Add a new render method that accepts a texture bind group:

```rust
impl Compositor {
    /// Renders with a custom texture bound.
    ///
    /// Use this when instances reference textures via `texture_mix > 0`.
    /// The texture_bind_group should come from TextureManager.
    #[allow(clippy::too_many_arguments)]
    pub fn render_textured(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        sdf_pipeline: &SdfPipeline,
        instance_buffer: &wgpu::Buffer,
        instances: &[QuadInstance],
        texture_bind_group: &wgpu::BindGroup,
        clear_color: wgpu::Color,
        time: f32,
    ) {
        // Same as render_simple but binds texture_bind_group instead of dummy
        // ... (implementation mirrors render_simple with one line change)

        // KEY CHANGE: Use provided texture instead of dummy
        render_pass.set_bind_group(1, texture_bind_group, &[]);
    }
}
```

Alternatively, add a parameter to `render_simple`:

```rust
pub fn render_simple(
    &self,
    encoder: &mut wgpu::CommandEncoder,
    queue: &wgpu::Queue,
    output_view: &wgpu::TextureView,
    sdf_pipeline: &SdfPipeline,
    instance_buffer: &wgpu::Buffer,
    instances: &[QuadInstance],
    clear_color: wgpu::Color,
    time: f32,
    texture_bind_group: Option<&wgpu::BindGroup>,  // NEW
) {
    // ...
    let tex_bind_group = texture_bind_group
        .unwrap_or(sdf_pipeline.dummy_texture_bind_group());
    render_pass.set_bind_group(1, tex_bind_group, &[]);
}
```

---

### Step 4: Export from Module

**File:** `src/backend/mod.rs`

```rust
mod textures;
pub use textures::{TextureManager, TextureError};
```

**File:** `src/lib.rs`

```rust
pub use backend::{TextureManager, TextureError};
```

---

### Step 5: QuadInstance Texture Helpers

**File:** `src/backend/buffers.rs`

Add convenience methods to `QuadInstance`:

```rust
impl QuadInstance {
    /// Sets the texture parameters for this quad.
    pub fn with_texture(mut self, id: TextureId, mix: f32) -> Self {
        self.texture_params[0] = id.0 as f32;
        self.transform_style[2] = mix;
        self
    }

    /// Sets texture as a grunge/alpha mask.
    pub fn with_grunge(mut self, id: TextureId, intensity: f32) -> Self {
        self.texture_params[0] = id.0 as f32;
        self.transform_style[2] = intensity;
        self
    }

    /// Sets texture tiling scale.
    pub fn with_texture_scale(mut self, x: f32, y: f32) -> Self {
        self.texture_params[1] = x;
        self.texture_params[2] = y;
        self
    }
}
```

---

## File Changes Summary

| File | Change |
|------|--------|
| `Cargo.toml` | Add `image` to dependencies |
| `src/backend/textures.rs` | **New file** - TextureManager |
| `src/backend/mod.rs` | Export textures module |
| `src/compositor/mod.rs` | Add `render_textured()` or modify `render_simple()` |
| `src/backend/buffers.rs` | Add texture helper methods |
| `src/lib.rs` | Export TextureManager |

---

## Usage Example

```rust
// Setup
let mut texture_manager = TextureManager::new(&device);

// Load texture
let splash_texture = texture_manager.load_png(
    &device,
    &queue,
    sdf_pipeline.texture_bind_group_layout(),
    include_bytes!("assets/paint_splash.png"),
    Some("Paint Splash"),
)?;

// Create quad with texture
let quad = QuadInstance::new()
    .at(100.0, 100.0)
    .size(200.0, 200.0)
    .color([0.8, 0.2, 0.5, 1.0])  // Tint color
    .with_texture(splash_texture, 0.8);  // 80% texture blend

// Render with texture
compositor.render_textured(
    &mut encoder,
    &queue,
    &view,
    &sdf_pipeline,
    &instance_buffer,
    &quads,
    texture_manager.bind_group(splash_texture).unwrap(),
    clear_color,
    time,
);
```

---

## Testing

Add tests in `src/backend/textures.rs`:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_texture_id_assignment() {
        // Test that IDs start at 1 and increment
    }

    #[test]
    fn test_procedural_texture() {
        // Test procedural texture generation (doesn't need GPU)
    }
}
```

Integration tests in `tests/texture_render.rs` using headless context.

---

## Future Enhancements

1. **Texture arrays** - Bind multiple textures to avoid switching bind groups
2. **Mipmapping** - Generate mip levels for better quality at different scales
3. **Texture atlasing** - Pack multiple small textures into one
4. **Async loading** - Load textures on background thread
5. **Hot reloading** - Reload textures when files change (dev mode)
