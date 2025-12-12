//! Vertex and instance buffer management.

use bytemuck::{Pod, Zeroable};

/// Instance data for a single text glyph quad.
///
/// Simpler than QuadInstance - just position, size, UV, and color.
/// Used for rendering glyphs from the texture atlas.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextInstance {
    /// Position [x, y] in pixels (top-left corner)
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// UV coordinates [u0, v0, u1, v1] for atlas sampling
    pub uv: [f32; 4],
    /// Text color [r, g, b, a]
    pub color: [f32; 4],
}

impl TextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // uv
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // color
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
        ],
    };

    /// Creates a new TextInstance.
    pub const fn new(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        color: [f32; 4],
    ) -> Self {
        Self {
            position,
            size,
            uv,
            color,
        }
    }

    /// Returns a new TextInstance with position and size scaled by the given factor.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales position
    /// and size from logical to physical coordinates. UV coordinates and color
    /// are preserved as-is.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            uv: self.uv,
            color: self.color,
        }
    }
}

/// A vertex for the unit quad.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct QuadVertex {
    /// Position in normalized device coordinates
    pub position: [f32; 2],
    /// UV coordinates for texture sampling
    pub uv: [f32; 2],
}

impl QuadVertex {
    /// Vertex buffer layout for the shader.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 1,
            },
        ],
    };

    /// The unit quad vertices (two triangles).
    pub const UNIT_QUAD: [Self; 6] = [
        // Triangle 1
        Self { position: [0.0, 0.0], uv: [0.0, 0.0] },
        Self { position: [1.0, 0.0], uv: [1.0, 0.0] },
        Self { position: [1.0, 1.0], uv: [1.0, 1.0] },
        // Triangle 2
        Self { position: [0.0, 0.0], uv: [0.0, 0.0] },
        Self { position: [1.0, 1.0], uv: [1.0, 1.0] },
        Self { position: [0.0, 1.0], uv: [0.0, 1.0] },
    ];
}

/// Instance data for a single quad.
///
/// This is the data passed per-instance to render many quads in a single draw call.
/// Supports affine transformations (skew, rotation) and material mixing for
/// stylized aesthetics (slanted geometry, grunge textures, wobbly edges).
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct QuadInstance {
    /// Position [x, y] in pixels
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// Background color [r, g, b, a]
    pub color: [f32; 4],
    /// Corner radii [top-left, top-right, bottom-right, bottom-left]
    pub radii: [f32; 4],
    /// Border width in pixels
    pub border_width: f32,
    /// Border color [r, g, b, a]
    pub border_color: [f32; 4],
    /// Shadow softness (blur radius)
    pub shadow_softness: f32,
    /// Shadow color [r, g, b, a]
    pub shadow_color: [f32; 4],
    /// Shadow offset [x, y]
    pub shadow_offset: [f32; 2],
    /// Transform style parameters packed as [skew_x, rotation, texture_mix, distortion_strength]
    /// - skew_x: Horizontal shear factor for slanted geometry
    /// - rotation: Rotation angle in radians
    /// - texture_mix: Blend factor (0.0 = pure vector, 1.0 = pure texture)
    /// - distortion_strength: SDF wobble intensity for hand-painted edges
    pub transform_style: [f32; 4],
    /// Texture layer index and parameters [texture_id, tile_scale_x, tile_scale_y, _reserved]
    /// texture_id: Index into texture array (0 = no texture)
    pub texture_params: [f32; 4],
}

impl QuadInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // color
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // radii
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // border_width
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 48,
                shader_location: 6,
            },
            // border_color
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 52,
                shader_location: 7,
            },
            // shadow_softness
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32,
                offset: 68,
                shader_location: 8,
            },
            // shadow_color
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 72,
                shader_location: 9,
            },
            // shadow_offset
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 88,
                shader_location: 10,
            },
            // transform_style [skew_x, rotation, texture_mix, distortion_strength]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 11,
            },
            // texture_params [texture_id, tile_scale_x, tile_scale_y, _reserved]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 112,
                shader_location: 12,
            },
        ],
    };

    /// Creates a new QuadInstance with default values (no transforms, no texture).
    pub const fn new() -> Self {
        Self {
            position: [0.0, 0.0],
            size: [100.0, 100.0],
            color: [1.0, 1.0, 1.0, 1.0],
            radii: [0.0; 4],
            border_width: 0.0,
            border_color: [0.0, 0.0, 0.0, 0.0],
            shadow_softness: 0.0,
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_offset: [0.0, 0.0],
            transform_style: [0.0, 0.0, 0.0, 0.0], // no skew, no rotation, pure vector, no distortion
            texture_params: [0.0, 1.0, 1.0, 0.0],  // no texture, 1:1 scale
        }
    }

    /// Returns a new QuadInstance with all dimensional properties scaled.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales:
    /// - position, size
    /// - corner radii
    /// - border width
    /// - shadow softness and offset
    ///
    /// Preserved (non-dimensional):
    /// - colors (background, border, shadow)
    /// - transform_style (rotation/skew angles, texture mix, distortion strength)
    /// - texture_params (texture ID and tiling)
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            color: self.color,
            radii: [
                self.radii[0] * scale,
                self.radii[1] * scale,
                self.radii[2] * scale,
                self.radii[3] * scale,
            ],
            border_width: self.border_width * scale,
            border_color: self.border_color,
            shadow_softness: self.shadow_softness * scale,
            shadow_color: self.shadow_color,
            shadow_offset: [
                self.shadow_offset[0] * scale,
                self.shadow_offset[1] * scale,
            ],
            transform_style: self.transform_style,
            texture_params: self.texture_params,
        }
    }
}
