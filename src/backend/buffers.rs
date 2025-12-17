//! Vertex and instance buffer management.

use bytemuck::{Pod, Zeroable};

use crate::api::TextureId;

/// Instance data for a single text glyph quad.
///
/// Used for rendering glyphs from the texture atlas with optional affine
/// transforms for stylized text effects (italic/skew, rotation, scale).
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
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    /// - skew_x: Horizontal shear factor (e.g., -0.3 for italic)
    /// - rotation: Rotation in radians
    /// - scale_x: Horizontal scale (1.0 = normal)
    /// - scale_y: Vertical scale (1.0 = normal)
    pub transform: [f32; 4],
    /// Transform origin offset [offset_x, offset_y, _, _]
    /// Allows transforms around text baseline or center.
    /// Padded to vec4 for GPU alignment.
    pub origin: [f32; 4],
}

/// Instance data for a styled text glyph quad with outline and shadow effects.
///
/// This is an extended version of [`TextInstance`] that supports:
/// - Text outlines/strokes with configurable width and color
/// - Drop shadows with offset and blur
/// - All the affine transforms from TextInstance (skew, rotation, scale)
///
/// Use this for stylized menu text, titles, and other effects where plain text
/// isn't sufficient. For regular text rendering, use [`TextInstance`] which
/// has lower memory overhead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct StyledTextInstance {
    /// Position [x, y] in pixels (top-left corner)
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// UV coordinates [u0, v0, u1, v1] for atlas sampling (may be expanded for outline/shadow)
    pub uv: [f32; 4],
    /// Text fill color [r, g, b, a]
    pub color: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    pub transform: [f32; 4],
    /// Transform origin offset [offset_x, offset_y, _, _]
    pub origin: [f32; 4],
    /// Outline/stroke color [r, g, b, a]
    pub outline_color: [f32; 4],
    /// Outline parameters [width, _, _, _]
    /// - width: Outline thickness in pixels (0 = no outline)
    pub outline_params: [f32; 4],
    /// Shadow color [r, g, b, a]
    pub shadow_color: [f32; 4],
    /// Shadow parameters [offset_x, offset_y, blur, _]
    /// - offset_x/y: Shadow displacement in pixels
    /// - blur: Shadow softness (0 = hard edge)
    pub shadow_params: [f32; 4],
    /// Original glyph UV bounds [u0, v0, u1, v1] for sampling bounds
    /// This is the actual glyph region in the atlas (before any expansion for outline/shadow).
    pub glyph_uv_bounds: [f32; 4],
}

impl StyledTextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // uv - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // color - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // transform - location 6
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            // origin - location 7
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 7,
            },
            // outline_color - location 8
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 8,
            },
            // outline_params - location 9
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 9,
            },
            // shadow_color - location 10
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 112,
                shader_location: 10,
            },
            // shadow_params - location 11
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 128,
                shader_location: 11,
            },
            // glyph_uv_bounds - location 12
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 144,
                shader_location: 12,
            },
        ],
    };

    /// Creates a new StyledTextInstance with no effects (equivalent to TextInstance).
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
            transform: [0.0, 0.0, 1.0, 1.0],
            origin: [0.0, 0.0, 0.0, 0.0],
            outline_color: [0.0, 0.0, 0.0, 0.0],
            outline_params: [0.0, 0.0, 0.0, 0.0],
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_params: [0.0, 0.0, 0.0, 0.0],
            glyph_uv_bounds: uv, // Same as uv when no expansion
        }
    }

    /// Creates a StyledTextInstance with full styling parameters.
    #[allow(clippy::too_many_arguments)]
    pub const fn with_style(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        color: [f32; 4],
        transform: [f32; 4],
        origin: [f32; 2],
        outline_color: [f32; 4],
        outline_width: f32,
        shadow_color: [f32; 4],
        shadow_offset: [f32; 2],
        shadow_blur: f32,
    ) -> Self {
        Self {
            position,
            size,
            uv,
            color,
            transform,
            origin: [origin[0], origin[1], 0.0, 0.0],
            outline_color,
            outline_params: [outline_width, 0.0, 0.0, 0.0],
            shadow_color,
            shadow_params: [shadow_offset[0], shadow_offset[1], shadow_blur, 0.0],
            glyph_uv_bounds: uv, // Same as uv initially, prepare_buffer_styled will expand
        }
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the outline/stroke color and width.
    #[inline]
    pub const fn outline(mut self, color: [f32; 4], width: f32) -> Self {
        self.outline_color = color;
        self.outline_params[0] = width;
        self
    }

    /// Sets the drop shadow parameters.
    #[inline]
    pub const fn shadow(mut self, color: [f32; 4], offset: [f32; 2], blur: f32) -> Self {
        self.shadow_color = color;
        self.shadow_params = [offset[0], offset[1], blur, 0.0];
        self
    }

    /// Sets the skew/shear factor for italic effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    #[inline]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new StyledTextInstance with position, size, and origin scaled.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            uv: self.uv,
            color: self.color,
            transform: self.transform,
            origin: [
                self.origin[0] * scale,
                self.origin[1] * scale,
                0.0,
                0.0,
            ],
            outline_color: self.outline_color,
            outline_params: [
                self.outline_params[0] * scale, // outline width scales
                0.0,
                0.0,
                0.0,
            ],
            shadow_color: self.shadow_color,
            shadow_params: [
                self.shadow_params[0] * scale, // shadow offset x
                self.shadow_params[1] * scale, // shadow offset y
                self.shadow_params[2] * scale, // shadow blur
                0.0,
            ],
            glyph_uv_bounds: self.glyph_uv_bounds, // UV bounds don't scale
        }
    }
}

impl TextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // uv - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // color - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // transform - location 6
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            // origin - location 7
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 7,
            },
        ],
    };

    /// Creates a new TextInstance with no transform (identity).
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
            transform: [0.0, 0.0, 1.0, 1.0], // no skew, no rotation, scale 1:1
            origin: [0.0, 0.0, 0.0, 0.0],
        }
    }

    /// Creates a new TextInstance with transform parameters.
    pub const fn with_transform(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        color: [f32; 4],
        transform: [f32; 4],
        origin: [f32; 2],
    ) -> Self {
        Self {
            position,
            size,
            uv,
            color,
            transform,
            origin: [origin[0], origin[1], 0.0, 0.0],
        }
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the skew/shear factor for italic effect.
    /// Negative values skew left (standard italic), positive skew right.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    /// Use (0, line_height) to transform around baseline.
    #[inline]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new TextInstance with position, size, and origin scaled.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales position,
    /// size, and transform origin from logical to physical coordinates.
    /// UV coordinates, color, and transform angles/factors are preserved.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            uv: self.uv,
            color: self.color,
            transform: self.transform, // angles and scale factors don't change
            origin: [
                self.origin[0] * scale,
                self.origin[1] * scale,
                0.0,
                0.0,
            ],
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
    /// Border and shadow sizes packed as [border_width, shadow_softness]
    /// - border_width: Border thickness in pixels
    /// - shadow_softness: Shadow blur radius in pixels
    pub border_shadow_sizes: [f32; 2],
    /// Border color [r, g, b, a]
    pub border_color: [f32; 4],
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
    /// Gradient start color [r, g, b, a]
    pub gradient_start: [f32; 4],
    /// Gradient end color [r, g, b, a]
    pub gradient_end: [f32; 4],
    /// Gradient parameters [angle_radians, enabled, _, _]
    /// - angle: Direction in radians (0 = left-to-right, PI/2 = top-to-bottom)
    /// - enabled: 1.0 = use gradient, 0.0 = use solid color
    pub gradient_params: [f32; 4],
    /// Transform origin as normalized coordinates [x, y] where (0,0) is top-left
    /// and (1,1) is bottom-right. Default is (0.5, 0.5) for center.
    /// Transforms (rotation, skew) are applied around this point.
    pub transform_origin: [f32; 2],
}

impl Default for QuadInstance {
    fn default() -> Self {
        Self::new()
    }
}

impl QuadInstance {
    /// Vertex buffer layout for instanced rendering.
    ///
    /// Uses 14 shader locations (2-15), leaving 0-1 for vertex attributes.
    /// Total: 16 locations (wgpu limit).
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position [x, y]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size [width, height]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // color [r, g, b, a]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // radii [tl, tr, br, bl]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // border_shadow_sizes [border_width, shadow_softness]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 48,
                shader_location: 6,
            },
            // border_color [r, g, b, a]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 56,
                shader_location: 7,
            },
            // shadow_color [r, g, b, a]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 72,
                shader_location: 8,
            },
            // shadow_offset [x, y]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 88,
                shader_location: 9,
            },
            // transform_style [skew_x, rotation, texture_mix, distortion_strength]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 10,
            },
            // texture_params [texture_id, tile_scale_x, tile_scale_y, _reserved]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 112,
                shader_location: 11,
            },
            // gradient_start [r, g, b, a]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 128,
                shader_location: 12,
            },
            // gradient_end [r, g, b, a]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 144,
                shader_location: 13,
            },
            // gradient_params [angle, enabled, _, _]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 160,
                shader_location: 14,
            },
            // transform_origin [x, y] normalized (0-1)
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 176,
                shader_location: 15,
            },
        ],
    };

    /// Default QuadInstance value for use in const contexts (e.g., array initialization).
    ///
    /// This is equivalent to `QuadInstance::new()` but can be used where a const value is required,
    /// such as initializing fixed-size arrays in `StaticQuadBuffer`.
    pub const DEFAULT: Self = Self {
        position: [0.0, 0.0],
        size: [100.0, 100.0],
        color: [1.0, 1.0, 1.0, 1.0],
        radii: [0.0; 4],
        border_shadow_sizes: [0.0, 0.0], // [border_width, shadow_softness]
        border_color: [0.0, 0.0, 0.0, 0.0],
        shadow_color: [0.0, 0.0, 0.0, 0.0],
        shadow_offset: [0.0, 0.0],
        transform_style: [0.0, 0.0, 0.0, 0.0],
        texture_params: [0.0, 1.0, 1.0, 0.0],
        gradient_start: [0.0, 0.0, 0.0, 0.0],
        gradient_end: [0.0, 0.0, 0.0, 0.0],
        gradient_params: [0.0, 0.0, 0.0, 0.0],
        transform_origin: [0.5, 0.5], // Center by default
    };

    /// Creates a new QuadInstance with default values (no transforms, no texture, no gradient).
    pub const fn new() -> Self {
        Self::DEFAULT
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the position (top-left corner) in pixels.
    #[inline]
    pub const fn at(mut self, x: f32, y: f32) -> Self {
        self.position = [x, y];
        self
    }

    /// Sets the size in pixels.
    #[inline]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.size = [width, height];
        self
    }

    /// Sets the background color as RGBA components (0.0-1.0).
    #[inline]
    pub const fn color(mut self, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.color = [r, g, b, a];
        self
    }

    /// Sets the background color from an RGBA array.
    #[inline]
    pub const fn color_rgba(mut self, rgba: [f32; 4]) -> Self {
        self.color = rgba;
        self
    }

    /// Sets uniform corner radius for all corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.radii = [radius, radius, radius, radius];
        self
    }

    /// Sets individual corner radii [top-left, top-right, bottom-right, bottom-left].
    #[inline]
    pub const fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.radii = radii;
        self
    }

    /// Sets the border width and color.
    #[inline]
    pub const fn border(mut self, width: f32, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.border_shadow_sizes[0] = width;
        self.border_color = [r, g, b, a];
        self
    }

    /// Sets the border width and color from an RGBA array.
    #[inline]
    pub const fn border_rgba(mut self, width: f32, rgba: [f32; 4]) -> Self {
        self.border_shadow_sizes[0] = width;
        self.border_color = rgba;
        self
    }

    /// Sets the drop shadow properties.
    #[inline]
    pub const fn shadow(mut self, softness: f32, color: [f32; 4], offset: [f32; 2]) -> Self {
        self.border_shadow_sizes[1] = softness;
        self.shadow_color = color;
        self.shadow_offset = offset;
        self
    }

    /// Sets horizontal skew/shear for slanted geometry.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform_style[0] = skew_x;
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform_style[1] = radians;
        self
    }

    /// Sets texture blend factor (0.0 = pure color, 1.0 = pure texture).
    #[inline]
    pub const fn texture_mix(mut self, mix: f32) -> Self {
        self.transform_style[2] = mix;
        self
    }

    /// Sets SDF distortion strength for wobbly/hand-painted edges.
    #[inline]
    pub const fn distortion(mut self, strength: f32) -> Self {
        self.transform_style[3] = strength;
        self
    }

    /// Sets the texture ID for material rendering.
    #[inline]
    pub const fn texture_id(mut self, id: f32) -> Self {
        self.texture_params[0] = id;
        self
    }

    /// Sets texture tiling scale.
    #[inline]
    pub const fn texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.texture_params[1] = scale_x;
        self.texture_params[2] = scale_y;
        self
    }

    /// Sets the texture for this quad with a blend factor.
    ///
    /// This is a convenience method that sets both the texture ID and blend mix
    /// in one call. The color specified via `.color()` or `.color_rgba()` acts
    /// as a tint color that's blended with the texture.
    ///
    /// # Arguments
    /// * `id` - The texture ID from [`TextureManager`](crate::TextureManager)
    /// * `mix` - Blend factor (0.0 = pure color, 1.0 = pure texture)
    ///
    /// # Example
    /// ```ignore
    /// let quad = QuadInstance::new()
    ///     .color(1.0, 0.5, 0.2, 1.0)  // Orange tint
    ///     .with_texture(splash_texture, 0.8);  // 80% texture blend
    /// ```
    #[inline]
    pub fn with_texture(mut self, id: TextureId, mix: f32) -> Self {
        self.texture_params[0] = id.0 as f32;
        self.transform_style[2] = mix;
        self
    }

    /// Sets the texture as a grunge/alpha mask.
    ///
    /// Similar to [`with_texture`](Self::with_texture), but semantically intended
    /// for grunge textures that add weathering, dirt, or painterly effects to
    /// the quad's edges.
    ///
    /// # Arguments
    /// * `id` - The texture ID from [`TextureManager`](crate::TextureManager)
    /// * `intensity` - Effect intensity (0.0 = no effect, 1.0 = full grunge)
    #[inline]
    pub fn with_grunge(mut self, id: TextureId, intensity: f32) -> Self {
        self.texture_params[0] = id.0 as f32;
        self.transform_style[2] = intensity;
        self
    }

    /// Sets texture tiling scale with a [`TextureId`] check.
    ///
    /// Convenience method for setting tiling scale. Values > 1.0 tile the
    /// texture, values < 1.0 stretch it.
    ///
    /// # Arguments
    /// * `scale_x` - Horizontal tiling scale
    /// * `scale_y` - Vertical tiling scale
    #[inline]
    pub fn with_texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.texture_params[1] = scale_x;
        self.texture_params[2] = scale_y;
        self
    }

    /// Sets a linear gradient fill.
    ///
    /// When enabled, the gradient replaces the solid color. The gradient
    /// direction is controlled by the angle parameter.
    ///
    /// # Arguments
    /// * `start` - Start color [r, g, b, a]
    /// * `end` - End color [r, g, b, a]
    ///
    /// # Example
    /// ```ignore
    /// let quad = QuadInstance::new()
    ///     .gradient([1.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0])  // Red to blue
    ///     .gradient_angle(std::f32::consts::FRAC_PI_4);  // 45 degrees
    /// ```
    #[inline]
    pub const fn gradient(mut self, start: [f32; 4], end: [f32; 4]) -> Self {
        self.gradient_start = start;
        self.gradient_end = end;
        self.gradient_params[1] = 1.0; // enabled
        self
    }

    /// Sets the gradient angle in radians.
    ///
    /// - 0.0: Left to right
    /// - PI/2: Top to bottom
    /// - PI: Right to left
    /// - 3*PI/2: Bottom to top
    #[inline]
    pub const fn gradient_angle(mut self, radians: f32) -> Self {
        self.gradient_params[0] = radians;
        self
    }

    /// Disables the gradient, reverting to solid color.
    #[inline]
    pub const fn no_gradient(mut self) -> Self {
        self.gradient_params[1] = 0.0;
        self
    }

    /// Sets the transform origin as normalized coordinates.
    ///
    /// The origin determines the pivot point for rotation and skew transforms.
    /// Coordinates are normalized where (0,0) is top-left and (1,1) is bottom-right.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal position (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 0.5 = center, 1.0 = bottom)
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Rotate around top-left corner (expanding menu effect)
    /// let quad = QuadInstance::new()
    ///     .transform_origin(0.0, 0.0)
    ///     .rotation(0.1);
    ///
    /// // Scale from center (default behavior)
    /// let quad = QuadInstance::new()
    ///     .transform_origin(0.5, 0.5)
    ///     .rotation(0.5);
    ///
    /// // Rotate around bottom-center (pendulum effect)
    /// let quad = QuadInstance::new()
    ///     .transform_origin(0.5, 1.0)
    ///     .rotation(0.2);
    /// ```
    #[inline]
    pub const fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.transform_origin = [x, y];
        self
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new QuadInstance with all dimensional properties scaled.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales:
    /// - position, size
    /// - corner radii
    /// - border width, shadow softness, and shadow offset
    ///
    /// Preserved (non-dimensional):
    /// - colors (background, border, shadow, gradient)
    /// - transform_style (rotation/skew angles, texture mix, distortion strength)
    /// - texture_params (texture ID and tiling)
    /// - gradient_params (angle and enabled flag)
    /// - transform_origin (normalized coordinates, not pixels)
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
            border_shadow_sizes: [
                self.border_shadow_sizes[0] * scale, // border_width
                self.border_shadow_sizes[1] * scale, // shadow_softness
            ],
            border_color: self.border_color,
            shadow_color: self.shadow_color,
            shadow_offset: [
                self.shadow_offset[0] * scale,
                self.shadow_offset[1] * scale,
            ],
            transform_style: self.transform_style,
            texture_params: self.texture_params,
            gradient_start: self.gradient_start,
            gradient_end: self.gradient_end,
            gradient_params: self.gradient_params,
            transform_origin: self.transform_origin, // Normalized, doesn't scale
        }
    }
}

/// Instance data for SDF text rendering with MTSDF atlas.
///
/// Similar to [`StyledTextInstance`] but designed for resolution-independent
/// SDF text rendering. The key difference is the `screen_px_range` parameter
/// which controls anti-aliasing based on the ratio of screen pixels to SDF
/// atlas pixels.
///
/// # SDF Rendering
///
/// Unlike rasterized text, SDF text is rendered at any scale without blur.
/// The `screen_px_range` ensures consistent anti-aliasing thickness:
/// - Larger values = sharper edges (for small text)
/// - Smaller values = softer edges (for large text)
///
/// Formula: `screen_px_range = target_size / sdf_size * sdf_range`
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SdfTextInstance {
    /// Position [x, y] in pixels (top-left corner)
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// UV coordinates [u0, v0, u1, v1] for MTSDF atlas sampling
    pub uv: [f32; 4],
    /// Text fill color [r, g, b, a]
    pub color: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    pub transform: [f32; 4],
    /// [origin_x, origin_y, screen_px_range, _]
    /// - origin_x/y: Transform origin offset
    /// - screen_px_range: Screen pixels per SDF range (for AA)
    pub origin: [f32; 4],
    /// Outline/stroke color [r, g, b, a]
    pub outline_color: [f32; 4],
    /// Outline parameters [width, _, _, _]
    /// - width: Outline thickness in SDF distance units
    pub outline_params: [f32; 4],
    /// Shadow color [r, g, b, a]
    pub shadow_color: [f32; 4],
    /// Shadow parameters [offset_x, offset_y, _, _]
    /// - offset_x/y: Shadow displacement in pixels
    pub shadow_params: [f32; 4],
    /// Original glyph UV bounds [u0, v0, u1, v1] for sampling bounds
    pub glyph_uv_bounds: [f32; 4],
}

impl SdfTextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 2,
            },
            // size - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 8,
                shader_location: 3,
            },
            // uv - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            // color - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            // transform - location 6
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            // origin (with screen_px_range) - location 7
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 7,
            },
            // outline_color - location 8
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 8,
            },
            // outline_params - location 9
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 9,
            },
            // shadow_color - location 10
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 112,
                shader_location: 10,
            },
            // shadow_params - location 11
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 128,
                shader_location: 11,
            },
            // glyph_uv_bounds - location 12
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 144,
                shader_location: 12,
            },
        ],
    };

    /// Creates a new SdfTextInstance with no effects.
    pub const fn new(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        color: [f32; 4],
        screen_px_range: f32,
    ) -> Self {
        Self {
            position,
            size,
            uv,
            color,
            transform: [0.0, 0.0, 1.0, 1.0],
            origin: [0.0, 0.0, screen_px_range, 0.0],
            outline_color: [0.0, 0.0, 0.0, 0.0],
            outline_params: [0.0, 0.0, 0.0, 0.0],
            shadow_color: [0.0, 0.0, 0.0, 0.0],
            shadow_params: [0.0, 0.0, 0.0, 0.0],
            glyph_uv_bounds: uv,
        }
    }

    /// Creates an SdfTextInstance with full styling parameters.
    #[allow(clippy::too_many_arguments)]
    pub const fn with_style(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        color: [f32; 4],
        screen_px_range: f32,
        transform: [f32; 4],
        origin: [f32; 2],
        outline_color: [f32; 4],
        outline_width: f32,
        shadow_color: [f32; 4],
        shadow_offset: [f32; 2],
    ) -> Self {
        Self {
            position,
            size,
            uv,
            color,
            transform,
            origin: [origin[0], origin[1], screen_px_range, 0.0],
            outline_color,
            outline_params: [outline_width, 0.0, 0.0, 0.0],
            shadow_color,
            shadow_params: [shadow_offset[0], shadow_offset[1], 0.0, 0.0],
            glyph_uv_bounds: uv,
        }
    }

    /// Sets the outline/stroke color and width.
    #[inline]
    pub const fn outline(mut self, color: [f32; 4], width: f32) -> Self {
        self.outline_color = color;
        self.outline_params[0] = width;
        self
    }

    /// Sets the drop shadow parameters.
    #[inline]
    pub const fn shadow(mut self, color: [f32; 4], offset: [f32; 2]) -> Self {
        self.shadow_color = color;
        self.shadow_params = [offset[0], offset[1], 0.0, 0.0];
        self
    }

    /// Sets the skew/shear factor for italic effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    #[inline]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    /// Returns a new SdfTextInstance with position, size, and origin scaled.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            uv: self.uv,
            color: self.color,
            transform: self.transform,
            origin: [
                self.origin[0] * scale,
                self.origin[1] * scale,
                self.origin[2], // screen_px_range doesn't scale (already accounts for size)
                0.0,
            ],
            outline_color: self.outline_color,
            outline_params: self.outline_params, // outline width in SDF units, not pixels
            shadow_color: self.shadow_color,
            shadow_params: [
                self.shadow_params[0] * scale,
                self.shadow_params[1] * scale,
                0.0,
                0.0,
            ],
            glyph_uv_bounds: self.glyph_uv_bounds,
        }
    }
}
