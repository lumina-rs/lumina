//! GPU texture atlas for glyph caching.
//!
//! Uses a simple shelf-based bin packing algorithm to efficiently
//! pack glyphs of varying sizes into a single texture.

use std::collections::HashMap;

use cosmic_text::CacheKey;

/// UV coordinates for a cached glyph in the atlas.
#[derive(Debug, Clone, Copy)]
pub struct GlyphUv {
    /// Top-left U coordinate (0.0-1.0)
    pub u0: f32,
    /// Top-left V coordinate (0.0-1.0)
    pub v0: f32,
    /// Bottom-right U coordinate (0.0-1.0)
    pub u1: f32,
    /// Bottom-right V coordinate (0.0-1.0)
    pub v1: f32,
}

/// Pixel coordinates and dimensions for a cached glyph.
#[derive(Debug, Clone, Copy)]
pub struct GlyphLocation {
    /// X position in atlas (pixels)
    pub x: u32,
    /// Y position in atlas (pixels)
    pub y: u32,
    /// Width in pixels
    pub width: u32,
    /// Height in pixels
    pub height: u32,
}

impl GlyphLocation {
    /// Converts pixel location to UV coordinates.
    pub fn to_uv(&self, atlas_size: u32) -> GlyphUv {
        let size = atlas_size as f32;
        GlyphUv {
            u0: self.x as f32 / size,
            v0: self.y as f32 / size,
            u1: (self.x + self.width) as f32 / size,
            v1: (self.y + self.height) as f32 / size,
        }
    }
}

/// A shelf in the bin packing algorithm.
#[derive(Debug)]
struct Shelf {
    /// Y position of this shelf
    y: u32,
    /// Height of this shelf (tallest glyph placed)
    height: u32,
    /// Current X cursor position
    x_cursor: u32,
}

/// Glyph atlas for caching rasterized glyphs on the GPU.
///
/// Uses shelf-based bin packing: glyphs are placed left-to-right in rows ("shelves").
/// When a glyph doesn't fit, a new shelf is started below.
pub struct GlyphAtlas {
    /// The GPU texture
    texture: wgpu::Texture,
    /// Texture view for binding
    texture_view: wgpu::TextureView,
    /// Atlas size (square texture)
    size: u32,
    /// Cached glyph locations keyed by cosmic-text CacheKey
    cache: HashMap<CacheKey, GlyphLocation>,
    /// Current shelves for bin packing
    shelves: Vec<Shelf>,
    /// Padding between glyphs (prevents bleeding)
    padding: u32,
}

impl GlyphAtlas {
    /// Default atlas size (1024x1024 = 4MB for RGBA8)
    pub const DEFAULT_SIZE: u32 = 1024;

    /// Creates a new glyph atlas with the given size.
    pub fn new(device: &wgpu::Device, size: u32) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Glyph Atlas Texture"),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // Use R8 for grayscale glyphs (more efficient than RGBA)
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        Self {
            texture,
            texture_view,
            size,
            cache: HashMap::new(),
            shelves: Vec::new(),
            padding: 1,
        }
    }

    /// Creates a new glyph atlas with default size.
    pub fn with_default_size(device: &wgpu::Device) -> Self {
        Self::new(device, Self::DEFAULT_SIZE)
    }

    /// Returns the atlas texture view.
    #[inline]
    pub fn texture_view(&self) -> &wgpu::TextureView {
        &self.texture_view
    }

    /// Returns the atlas size.
    #[inline]
    pub fn size(&self) -> u32 {
        self.size
    }

    /// Looks up a cached glyph by its cache key.
    pub fn get(&self, key: &CacheKey) -> Option<GlyphLocation> {
        self.cache.get(key).copied()
    }

    /// Looks up a cached glyph and returns UV coordinates.
    pub fn get_uv(&self, key: &CacheKey) -> Option<GlyphUv> {
        self.cache.get(key).map(|loc| loc.to_uv(self.size))
    }

    /// Allocates space for a glyph and returns its location.
    ///
    /// Returns `None` if the atlas is full.
    fn allocate(&mut self, width: u32, height: u32) -> Option<GlyphLocation> {
        if width == 0 || height == 0 {
            return Some(GlyphLocation {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            });
        }

        let padded_width = width + self.padding;
        let padded_height = height + self.padding;

        // Try to find an existing shelf that fits
        for shelf in &mut self.shelves {
            if shelf.height >= padded_height && shelf.x_cursor + padded_width <= self.size {
                let location = GlyphLocation {
                    x: shelf.x_cursor,
                    y: shelf.y,
                    width,
                    height,
                };
                shelf.x_cursor += padded_width;
                return Some(location);
            }
        }

        // Need a new shelf
        let y = self
            .shelves
            .last()
            .map(|s| s.y + s.height)
            .unwrap_or(0);

        if y + padded_height > self.size {
            // Atlas is full
            return None;
        }

        let location = GlyphLocation {
            x: 0,
            y,
            width,
            height,
        };

        self.shelves.push(Shelf {
            y,
            height: padded_height,
            x_cursor: padded_width,
        });

        Some(location)
    }

    /// Inserts a glyph into the atlas.
    ///
    /// The glyph data should be grayscale (one byte per pixel).
    /// Returns the UV coordinates if successful, or `None` if the atlas is full.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        key: CacheKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Option<GlyphUv> {
        // Check if already cached
        if let Some(location) = self.cache.get(&key) {
            return Some(location.to_uv(self.size));
        }

        // Allocate space
        let location = self.allocate(width, height)?;

        // Upload pixel data if non-empty
        if width > 0 && height > 0 && !data.is_empty() {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: location.x,
                        y: location.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
            );
        }

        let uv = location.to_uv(self.size);
        self.cache.insert(key, location);
        Some(uv)
    }

    /// Clears the atlas cache (does not clear GPU texture).
    ///
    /// Call this to force re-rasterization of all glyphs.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.shelves.clear();
    }

    /// Returns the number of cached glyphs.
    #[inline]
    pub fn glyph_count(&self) -> usize {
        self.cache.len()
    }

    /// Returns true if the atlas has no cached glyphs.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.cache.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_glyph_location_to_uv() {
        let location = GlyphLocation {
            x: 0,
            y: 0,
            width: 512,
            height: 256,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.0);
        assert_eq!(uv.v0, 0.0);
        assert_eq!(uv.u1, 0.5);
        assert_eq!(uv.v1, 0.25);
    }

    #[test]
    fn test_glyph_location_to_uv_offset() {
        let location = GlyphLocation {
            x: 256,
            y: 128,
            width: 64,
            height: 32,
        };
        let uv = location.to_uv(1024);
        assert_eq!(uv.u0, 0.25);
        assert_eq!(uv.v0, 0.125);
        assert_eq!(uv.u1, 0.3125); // (256 + 64) / 1024
        assert_eq!(uv.v1, 0.15625); // (128 + 32) / 1024
    }
}
