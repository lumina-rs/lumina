//! Vertex and instance buffer management.

use bytemuck::{Pod, Zeroable};

use crate::api::Color;
use crate::backend::materials::QuadMaterial;

/// Render layer for compositing order.
///
/// Layers determine the order of rendering relative to backdrop effects:
/// - `Background` quads are rendered first, then blurred for backdrop
/// - `Foreground` quads are rendered after backdrop blur is applied
/// - `Overlay` quads are rendered last, always on top (debug tools, tooltips)
///
/// Within each layer, quads are sorted by z-index (`position[2]`).
///
/// # Example
///
/// ```
/// use lumina::{QuadInstance, RenderLayer};
///
/// // Background content (default)
/// let bg = QuadInstance::new().layer(RenderLayer::Background);
///
/// // Foreground content with backdrop blur
/// let card = QuadInstance::new()
///     .layer(RenderLayer::Foreground)
///     .needs_backdrop();
///
/// // Debug overlay - always on top
/// let debug = QuadInstance::new().layer(RenderLayer::Overlay);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
#[non_exhaustive]
pub enum RenderLayer {
    /// Rendered before backdrop blur. Default for most quads.
    #[default]
    Background = 0,
    /// Rendered after backdrop blur is applied.
    Foreground = 1,
    /// Always rendered last, on top of everything. Used by Inspector, tooltips, dropdowns.
    Overlay = 2,
}

impl RenderLayer {
    /// Base z-offset for this layer.
    ///
    /// Used to separate layers when z-indices overlap. Each layer has a base
    /// offset that ensures content in higher layers renders above lower layers
    /// even if they share the same logical z-index.
    ///
    /// - Background: 0.0
    /// - Foreground: 50.0
    /// - Overlay: 100.0
    #[inline]
    pub const fn base_offset(self) -> f32 {
        match self {
            Self::Background => 0.0,
            Self::Foreground => 50.0,
            Self::Overlay => 100.0,
        }
    }

    /// Z-threshold that separates this layer from the layer below.
    ///
    /// Used by the compositor render plan to filter batches by layer. Content with
    /// z-index below this threshold belongs to the previous layer.
    ///
    /// - Background: 0.0 (nothing is below background)
    /// - Foreground: 25.0 (between background and foreground)
    /// - Overlay: 75.0 (between foreground and overlay)
    #[inline]
    pub const fn z_threshold(self) -> f32 {
        match self {
            Self::Background => 0.0,
            Self::Foreground => 25.0,
            Self::Overlay => 75.0,
        }
    }
}

/// The clip rect that clips nothing.
///
/// An instance's `clip_rect` is `[x, y, width, height]` in physical pixels,
/// and the shaders discard a fragment unless `x <= p < x + width` on each
/// axis, `p` being its position in the space its quads were laid out in: the
/// window's for the main pass, a layer's own for a layer, whose content can
/// sit left of or above that space's origin. This rect reaches from
/// `-f32::MAX / 2` to `f32::MAX / 2` on both axes, as far as it can while the
/// shader's far edge, `x + width`, still computes to a finite number.
pub const NO_CLIP: [f32; 4] = [-f32::MAX / 2.0, -f32::MAX / 2.0, f32::MAX, f32::MAX];

/// The instance clip rect for a layout clip in logical pixels: scaled to
/// physical pixels, or [`NO_CLIP`] when there is none.
pub(crate) fn physical_clip(clip: Option<[f32; 4]>, scale: f32) -> [f32; 4] {
    clip.map_or(NO_CLIP, |[x, y, w, h]| {
        [x * scale, y * scale, w * scale, h * scale]
    })
}

/// Instance data for a single text glyph quad.
///
/// Used for rendering glyphs from the `texture_2d_array<f32>` glyph atlas with
/// optional affine transforms for stylized text effects (italic/skew, rotation,
/// scale). Fields are private so the GPU vertex layout can evolve without
/// breaking callers; use the constructors, builders, and accessors instead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct TextInstance {
    /// Position [x, y] in pixels (top-left corner)
    position: [f32; 2],
    /// Size [width, height] in pixels
    size: [f32; 2],
    /// UV rectangle [u0, v0, u1, v1] in glyph atlas texels; the shader
    /// divides by the atlas's size, so it survives the atlas growing
    uv: [f32; 4],
    /// Text color [r, g, b, a]
    color: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    transform: [f32; 4],
    /// Transform origin offset [offset_x, offset_y, _, _]
    origin: [f32; 4],
    /// Z-index for depth ordering [z_index, _, _, _]
    z_index: [f32; 4],
    /// Clip rectangle [x, y, width, height] in physical pixels (`NO_CLIP` clips nothing)
    clip_rect: [f32; 4],
    /// The paper under the glyph [r, g, b, strength] in linear light
    paper: [f32; 4],
    /// Zero-based `texture_2d_array` page index holding this glyph
    page: u32,
}

/// Which layer of its glyph a styled glyph instance paints.
///
/// A styled run paints as CSS paints text: every glyph's shadow, then every
/// glyph's outline ring, then every glyph's fill, so no glyph's shadow or
/// ring lies over another glyph's fill. Its instances come a layer at a time
/// in that order, every glyph in each ([`GlyphLayer::PAINT_ORDER`]).
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphLayer {
    /// The glyph's fill. Where it shares a pixel with its own outline ring, it
    /// completes the coverage the ring began there, so a stroke narrower than
    /// a pixel fattens the glyph instead of haloing it.
    Fill = 0,
    /// The glyph's drop shadow.
    Shadow = 1,
    /// The glyph's outline ring: the glyph grown by the outline's width, less
    /// the glyph.
    Outline = 2,
}

impl GlyphLayer {
    /// The order a styled run paints its layers in.
    pub const PAINT_ORDER: [Self; 3] = [Self::Shadow, Self::Outline, Self::Fill];
}

/// Instance data for a styled text glyph quad with outline and shadow effects.
///
/// This is an extended version of [`TextInstance`] that supports:
/// - Text outlines/strokes with configurable width and color
/// - Drop shadows with offset and blur
/// - All the affine transforms from TextInstance (skew, rotation, scale)
///
/// Fields are private so the GPU vertex layout can evolve without breaking
/// callers; use the constructors, builders, and accessors instead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct StyledTextInstance {
    /// Position [x, y] in pixels (top-left corner)
    position: [f32; 2],
    /// Size [width, height] in pixels
    size: [f32; 2],
    /// UV rectangle [u0, v0, u1, v1] in glyph atlas texels (may be expanded for outline/shadow)
    uv: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    transform: [f32; 4],
    /// Transform origin offset [offset_x, offset_y, _, _]
    origin: [f32; 4],
    /// Original glyph UV bounds [u0, v0, u1, v1] in atlas texels, for sampling bounds
    glyph_uv_bounds: [f32; 4],
    /// Z-index for depth ordering [z_index, _, _, _]
    z_index: [f32; 4],
    /// Clip rectangle [x, y, width, height] in physical pixels (`NO_CLIP` clips nothing)
    clip_rect: [f32; 4],
    /// The [`GlyphLayer`] this instance paints, as its number.
    layer: u32,
    /// The row of the frame's [`GlyphStyleBuffer`](super::glyph_style_buffer::GlyphStyleBuffer).
    style: u32,
    /// Zero-based `texture_2d_array` page index holding this glyph.
    page: u32,
}

impl StyledTextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // rect, the adjacent `position` and `size` as one attribute
            // [x, y, width, height] - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 2,
            },
            // uv - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 3,
            },
            // transform - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 4,
            },
            // origin - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 5,
            },
            // glyph_uv_bounds - location 6
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 6,
            },
            // z_index - location 7
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 7,
            },
            // clip_rect - location 8
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 8,
            },
            // layer - location 9
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 112,
                shader_location: 9,
            },
            // style - location 10
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 116,
                shader_location: 10,
            },
            // page - location 11
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 120,
                shader_location: 11,
            },
        ],
    };

    /// Creates a new StyledTextInstance with no transform, painting its
    /// glyph's fill in the appearance of row 0 on atlas page 0.
    pub const fn new(position: [f32; 2], size: [f32; 2], uv: [f32; 4]) -> Self {
        Self::with_transform(position, size, uv, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0])
    }

    /// Creates a StyledTextInstance with transform parameters
    /// `[skew_x, rotation, scale_x, scale_y]` about `origin` on atlas page 0.
    pub const fn with_transform(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        transform: [f32; 4],
        origin: [f32; 2],
    ) -> Self {
        Self {
            position,
            size,
            uv,
            transform,
            origin: [origin[0], origin[1], 0.0, 0.0],
            glyph_uv_bounds: uv,
            z_index: [0.0, 0.0, 0.0, 0.0],
            clip_rect: NO_CLIP,
            layer: GlyphLayer::Fill as u32,
            style: 0,
            page: 0,
        }
    }

    // =========================================================================
    // Read Accessors
    // =========================================================================

    /// Top-left quad position `[x, y]` in pixels.
    #[inline]
    pub const fn position(&self) -> [f32; 2] {
        self.position
    }

    /// Quad dimensions `[width, height]` in pixels.
    #[inline]
    pub const fn size(&self) -> [f32; 2] {
        self.size
    }

    /// UV rectangle `[u0, v0, u1, v1]` in atlas texels (may be expanded for outline/shadow).
    #[inline]
    pub const fn uv(&self) -> [f32; 4] {
        self.uv
    }

    /// Unexpanded glyph UV rectangle `[u0, v0, u1, v1]` in atlas texels.
    #[inline]
    pub const fn glyph_uv_bounds(&self) -> [f32; 4] {
        self.glyph_uv_bounds
    }

    /// Zero-based `texture_2d_array` page holding this glyph.
    #[inline]
    pub const fn page(&self) -> u32 {
        self.page
    }

    /// Affine transform `[skew_x, rotation, scale_x, scale_y]`.
    #[inline]
    pub const fn transform(&self) -> [f32; 4] {
        self.transform
    }

    /// Transform pivot `[offset_x, offset_y]` relative to `position`.
    #[inline]
    pub const fn origin(&self) -> [f32; 2] {
        [self.origin[0], self.origin[1]]
    }

    /// Depth ordering z-index.
    #[inline]
    pub const fn z_index(&self) -> f32 {
        self.z_index[0]
    }

    /// Physical-pixel clip rectangle `[x, y, width, height]` (`NO_CLIP` clips nothing).
    #[inline]
    pub const fn clip_rect(&self) -> [f32; 4] {
        self.clip_rect
    }

    /// Numeric [`GlyphLayer`] tag this instance paints.
    #[inline]
    pub const fn layer(&self) -> u32 {
        self.layer
    }

    /// Row index into the frame's glyph style buffer.
    #[inline]
    pub const fn style(&self) -> u32 {
        self.style
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the `texture_2d_array` page holding this glyph.
    #[inline]
    #[must_use]
    pub const fn with_page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    /// Sets the unexpanded glyph UV bounds `[u0, v0, u1, v1]` in atlas texels.
    #[inline]
    #[must_use]
    pub const fn with_glyph_uv_bounds(mut self, bounds: [f32; 4]) -> Self {
        self.glyph_uv_bounds = bounds;
        self
    }

    /// Sets the physical-pixel clip rectangle `[x, y, width, height]`.
    #[inline]
    #[must_use]
    pub const fn with_clip_rect(mut self, clip_rect: [f32; 4]) -> Self {
        self.clip_rect = clip_rect;
        self
    }

    /// Sets the glyph style row index.
    #[inline]
    #[must_use]
    pub const fn with_style(mut self, style: u32) -> Self {
        self.style = style;
        self
    }

    /// Sets the z-index for depth ordering.
    #[inline]
    #[must_use]
    pub const fn z(mut self, z: f32) -> Self {
        self.z_index[0] = z;
        self
    }

    /// This instance painting `layer` of its glyph.
    #[inline]
    #[must_use]
    pub const fn on_layer(mut self, layer: GlyphLayer) -> Self {
        self.layer = layer as u32;
        self
    }

    /// Sets the skew/shear factor for italic effect.
    #[inline]
    #[must_use]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    #[must_use]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    #[must_use]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    #[inline]
    #[must_use]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    // =========================================================================
    // Crate-internal Mutators
    // =========================================================================

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn translate(&mut self, delta: [f32; 2]) {
        self.position[0] += delta[0];
        self.position[1] += delta[1];
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_position(&mut self, position: [f32; 2]) {
        self.position = position;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_size(&mut self, size: [f32; 2]) {
        self.size = size;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_z(&mut self, z: f32) {
        self.z_index[0] = z;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_clip_rect(&mut self, clip_rect: [f32; 4]) {
        self.clip_rect = clip_rect;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_style(&mut self, style: u32) {
        self.style = style;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_origin_xy(&mut self, origin: [f32; 2]) {
        self.origin[0] = origin[0];
        self.origin[1] = origin[1];
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn add_rotation(&mut self, radians: f32) {
        self.transform[1] += radians;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) const fn raw_origin(&self) -> [f32; 4] {
        self.origin
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new StyledTextInstance with position, size, and origin
    /// scaled. Its outline and shadow are its style row's, and scale there.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            origin: [self.origin[0] * scale, self.origin[1] * scale, 0.0, 0.0],
            ..*self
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
            // z_index - location 8
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 8,
            },
            // clip_rect - location 9
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 9,
            },
            // paper - location 10
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 112,
                shader_location: 10,
            },
            // page - location 11
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 128,
                shader_location: 11,
            },
        ],
    };

    /// Creates a new TextInstance with no transform (identity) on atlas page 0.
    pub const fn new(position: [f32; 2], size: [f32; 2], uv: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            position,
            size,
            uv,
            color,
            transform: [0.0, 0.0, 1.0, 1.0],
            origin: [0.0, 0.0, 0.0, 0.0],
            z_index: [0.0, 0.0, 0.0, 0.0],
            clip_rect: NO_CLIP,
            paper: [0.0; 4],
            page: 0,
        }
    }

    /// Creates a new TextInstance with transform parameters on atlas page 0.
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
            z_index: [0.0, 0.0, 0.0, 0.0],
            clip_rect: NO_CLIP,
            paper: [0.0; 4],
            page: 0,
        }
    }

    // =========================================================================
    // Read Accessors
    // =========================================================================

    /// Top-left quad position `[x, y]` in pixels.
    #[inline]
    pub const fn position(&self) -> [f32; 2] {
        self.position
    }

    /// Quad dimensions `[width, height]` in pixels.
    #[inline]
    pub const fn size(&self) -> [f32; 2] {
        self.size
    }

    /// UV rectangle `[u0, v0, u1, v1]` in atlas texels.
    #[inline]
    pub const fn uv(&self) -> [f32; 4] {
        self.uv
    }

    /// Zero-based `texture_2d_array` page holding this glyph.
    #[inline]
    pub const fn page(&self) -> u32 {
        self.page
    }

    /// Text color `[r, g, b, a]`.
    #[inline]
    pub const fn color(&self) -> [f32; 4] {
        self.color
    }

    /// Affine transform `[skew_x, rotation, scale_x, scale_y]`.
    #[inline]
    pub const fn transform(&self) -> [f32; 4] {
        self.transform
    }

    /// Transform pivot `[offset_x, offset_y]` relative to `position`.
    #[inline]
    pub const fn origin(&self) -> [f32; 2] {
        [self.origin[0], self.origin[1]]
    }

    /// Depth ordering z-index.
    #[inline]
    pub const fn z_index(&self) -> f32 {
        self.z_index[0]
    }

    /// Physical-pixel clip rectangle `[x, y, width, height]` (`NO_CLIP` clips nothing).
    #[inline]
    pub const fn clip_rect(&self) -> [f32; 4] {
        self.clip_rect
    }

    /// Paper color and blend-correction strength `[r, g, b, strength]` in linear light.
    #[inline]
    pub const fn paper_color(&self) -> [f32; 4] {
        self.paper
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the `texture_2d_array` page holding this glyph.
    #[inline]
    #[must_use]
    pub const fn with_page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    /// Sets the physical-pixel clip rectangle `[x, y, width, height]`.
    #[inline]
    #[must_use]
    pub const fn with_clip_rect(mut self, clip_rect: [f32; 4]) -> Self {
        self.clip_rect = clip_rect;
        self
    }

    /// Sets the z-index for depth ordering.
    #[inline]
    #[must_use]
    pub const fn z(mut self, z: f32) -> Self {
        self.z_index[0] = z;
        self
    }

    /// Sets the paper under the glyph, `[r, g, b, strength]` in linear light.
    #[inline]
    #[must_use]
    pub const fn paper(mut self, paper: [f32; 4]) -> Self {
        self.paper = paper;
        self
    }

    /// Sets the skew/shear factor for italic effect.
    /// Negative values skew left (standard italic), positive skew right.
    #[inline]
    #[must_use]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    #[must_use]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    #[must_use]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    /// Use (0, line_height) to transform around baseline.
    #[inline]
    #[must_use]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    // =========================================================================
    // Crate-internal Mutators
    // =========================================================================

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn translate(&mut self, delta: [f32; 2]) {
        self.position[0] += delta[0];
        self.position[1] += delta[1];
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_position(&mut self, position: [f32; 2]) {
        self.position = position;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_size(&mut self, size: [f32; 2]) {
        self.size = size;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_z(&mut self, z: f32) {
        self.z_index[0] = z;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_clip_rect(&mut self, clip_rect: [f32; 4]) {
        self.clip_rect = clip_rect;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_paper(&mut self, paper: [f32; 4]) {
        self.paper = paper;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn scale_alpha(&mut self, factor: f32) {
        self.color[3] *= factor;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn set_origin_xy(&mut self, origin: [f32; 2]) {
        self.origin[0] = origin[0];
        self.origin[1] = origin[1];
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) fn add_rotation(&mut self, radians: f32) {
        self.transform[1] += radians;
    }

    #[cfg(feature = "text")]
    #[inline]
    pub(crate) const fn raw_origin(&self) -> [f32; 4] {
        self.origin
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new TextInstance with position, size, and origin scaled.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales position,
    /// size, and transform origin from logical to physical coordinates.
    /// UV coordinates, page, color, transform angles/factors, and z_index are preserved.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            uv: self.uv,
            color: self.color,
            transform: self.transform,
            origin: [self.origin[0] * scale, self.origin[1] * scale, 0.0, 0.0],
            z_index: self.z_index,
            clip_rect: self.clip_rect,
            paper: self.paper,
            page: self.page,
        }
    }
}

/// A vertex for the unit quad.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(crate) struct QuadVertex {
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
        Self {
            position: [0.0, 0.0],
            uv: [0.0, 0.0],
        },
        Self {
            position: [1.0, 0.0],
            uv: [1.0, 0.0],
        },
        Self {
            position: [1.0, 1.0],
            uv: [1.0, 1.0],
        },
        // Triangle 2
        Self {
            position: [0.0, 0.0],
            uv: [0.0, 0.0],
        },
        Self {
            position: [1.0, 1.0],
            uv: [1.0, 1.0],
        },
        Self {
            position: [0.0, 1.0],
            uv: [0.0, 1.0],
        },
    ];
}

/// Instance data for a single quad.
///
/// This is the data passed per-instance to render many quads in a single draw call.
/// 3D-ready with explicit transform fields. Material properties (borders, shadows,
/// gradients, textures) are stored in a separate `MaterialCache` and referenced
/// by `material_id`.
///
/// This is the CPU-side form. The GPU never binds it as a vertex buffer: each
/// quad uploads as a [`CompactInstance`] (geometry, `clip_rect`, `style_id`)
/// whose appearance lives in a deduplicated [`InstanceStyle`] row.
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
#[non_exhaustive]
pub struct QuadInstance {
    // === Geometry (3D-ready) ===
    /// Position [x, y, z] in logical pixels. Z controls depth ordering.
    pub position: [f32; 3],
    /// Size [width, height] in logical pixels.
    pub size: [f32; 2],

    // === 3D Transform ===
    /// Rotation as quaternion [x, y, z, w]. Default [0, 0, 0, 1] = no rotation.
    pub rotation: [f32; 4],
    /// Scale factors [x, y, z]. Default [1, 1, 1].
    pub scale: [f32; 3],
    /// Transform origin: [x, y] normalized (0-1), z in logical pixels.
    /// Default [0.5, 0.5, 0.0] = center of the quad, pivot on its plane.
    /// A non-zero z lifts the rotation pivot off the quad plane (CSS
    /// `transform-origin`'s z component, a length — never a percentage).
    pub transform_origin: [f32; 3],

    // === Appearance ===
    /// Background color [r, g, b, a]. Per-quad since it often varies.
    pub color: Color,
    /// Corner radii [top-left, top-right, bottom-right, bottom-left].
    pub radii: [f32; 4],

    // === Material Reference ===
    /// Index into the MaterialCache. 0 = default material (no effects).
    pub material_id: u32,
    /// Instance flags for future features (shape_type, visibility, etc.).
    /// Bit 0-7: shape_type (0=RoundedRect, 1=Ellipse, 2=Polygon)
    /// Bit 8-15: reserved for future flags
    pub flags: u32,

    // === Texture Array Support ===
    /// Texture array layer index for use with [`TextureArray`](crate::TextureArray).
    ///
    /// When using a texture array, this specifies which layer to sample.
    /// Ignored when using regular single textures.
    pub texture_layer: u32,

    /// Index into PolygonBuffer for polygon/line vertex data.
    ///
    /// - 0 = no polygon data (used for RoundedRect and Ellipse shapes)
    /// - Non-zero = index into PolygonBuffer containing vertex/radii data
    ///
    /// For `Shape::Polygon` and `Shape::Line`, this references the polygon data.
    /// The shape_type in `flags` determines how the data is interpreted.
    pub polygon_id: u32,

    // === HDR ===
    /// Per-instance exposure adjustment in EV stops.
    ///
    /// Applied as `color.rgb *= exp2(exposure)` in the fragment shader.
    /// 0.0 = no change (identity multiply by 1.0).
    pub exposure: f32,

    // === Compositing ===
    /// Opacity of the whole instance, `0.0..=1.0`.
    ///
    /// Applied to the fragment's final alpha, after the texture, gradient,
    /// border and shadow composite, so everything the instance paints fades
    /// together — a raster image included, which no colour alpha reaches
    /// because the texture sample replaces the fill. `1.0` = as painted.
    pub opacity: f32,

    // === Clipping ===
    /// Clip rectangle [x, y, width, height] in physical pixels.
    /// Fragments outside this rect are discarded in the fragment shader,
    /// replacing hardware scissor rects which depend on knowing the actual
    /// render target size (unreliable on macOS during resize).
    /// [`NO_CLIP`] clips nothing.
    pub clip_rect: [f32; 4],

    // === Perspective Camera ===
    /// Camera distance in the same px space as `position`.
    ///
    /// 0.0 disables perspective (the default): 3D rotations project
    /// orthographically by dropping z, exactly as when this field didn't
    /// exist. Positive values foreshorten rotated geometry toward
    /// `vanishing_point`, matching CSS `perspective: <px>` on a container.
    pub perspective_distance: f32,
    /// Vanishing point [x, y] in the same px space as `position`.
    ///
    /// The screen point 3D-rotated geometry recedes toward — typically the
    /// center of the container that declared the camera, so sibling quads
    /// share one coherent vanishing point. Ignored when
    /// `perspective_distance` is 0.
    pub vanishing_point: [f32; 2],

    // === Outline ===
    /// Outline band color [r, g, b, a]. Painted only by an instance carrying
    /// [`FLAG_OUTLINE_ONLY`](Self::FLAG_OUTLINE_ONLY).
    pub outline_color: Color,
    /// Outline band thickness, in the same px space as `size`.
    pub outline_width: f32,
    /// Gap between the shape's edge and the inner edge of the band, in the
    /// same px space as `size`.
    pub outline_offset: f32,

    // === Rounded Clip ===
    /// Analytical rounded-rect clip bounds `[x, y, width, height]` in physical
    /// pixels. Zero width or height disables rounded clipping.
    pub rounded_clip_rect: [f32; 4],
    /// Analytical rounded-rect clip corner radii `[tl, tr, br, bl]` in physical
    /// pixels.
    pub rounded_clip_radii: [f32; 4],
}

impl Default for QuadInstance {
    fn default() -> Self {
        Self::new()
    }
}

// QuadInstance flag bits
impl QuadInstance {
    /// Flag bit: Quad needs backdrop blur processing.
    ///
    /// When set, the compositor will automatically:
    /// 1. Create a backdrop region from this quad's rect and radii
    /// 2. Partition this quad into the foreground pass
    ///
    /// Use with `needs_backdrop()` builder method.
    pub const FLAG_NEEDS_BACKDROP: u32 = 1 << 8;

    /// Flag bits 0-7: Shape type.
    /// - 0 = RoundedRect (default)
    /// - 1 = Ellipse
    /// - 2 = Polygon
    /// - 3 = Line
    pub const FLAG_SHAPE_MASK: u32 = 0xFF;

    /// Bit shift for vertex count in flags (bits 16-23).
    /// Only meaningful when shape_type = 2 (Polygon).
    pub const FLAG_VERTEX_COUNT_SHIFT: u32 = 16;
    /// Bit mask for vertex count in flags (bits 16-23, 0-12 valid range).
    pub const FLAG_VERTEX_COUNT_MASK: u32 = 0xFF << 16;

    /// Bit shift for render layer in flags (bits 9-10).
    /// Layer determines compositing order relative to backdrop effects.
    pub const FLAG_LAYER_SHIFT: u32 = 9;
    /// Bit mask for render layer in flags (bits 9-10, 2 bits = 4 layers max).
    pub const FLAG_LAYER_MASK: u32 = 0b11 << Self::FLAG_LAYER_SHIFT;

    /// Flag bit: paint only the outline band.
    ///
    /// Set on a clone of an element's instance that carries its outline. The
    /// shader draws the band `outline_offset` outside the element's own SDF
    /// and skips fill, border, shadows and every material effect. Such an
    /// instance never needs a backdrop composite, whatever its material says.
    pub const FLAG_OUTLINE_ONLY: u32 = 1 << 11;

    /// Flag bit: cull the quad when its front face turns away from the viewer
    /// (CSS `backface-visibility: hidden`).
    pub const FLAG_BACKFACE_HIDDEN: u32 = 1 << 12;

    /// Flag bit: `transform_origin[2]` holds a world-space Z translation
    /// (`translate_z` / composed `preserve-3d` center Z) rather than a
    /// pre-rotation Z pivot lift, so the vertex shader rotates around `z = 0`
    /// and adds `transform_origin[2]` directly to `z_view`.
    pub const FLAG_WORLD_Z_TRANSLATE: u32 = 1 << 13;

    /// Bit shift for [`BlendMode`](crate::api::BlendMode) code in `flags` (bits 24-31).
    pub const FLAG_BLEND_MODE_SHIFT: u32 = 24;
    /// Bit mask for [`BlendMode`](crate::api::BlendMode) code in `flags` (bits 24-31).
    pub const FLAG_BLEND_MODE_MASK: u32 = 0xFF << Self::FLAG_BLEND_MODE_SHIFT;
}

impl QuadInstance {
    /// Default QuadInstance value, usable where a const is required.
    ///
    /// This is equivalent to `QuadInstance::new()`.
    pub const DEFAULT: Self = Self {
        position: [0.0, 0.0, 0.0],
        size: [100.0, 100.0],
        rotation: [0.0, 0.0, 0.0, 1.0], // Identity quaternion
        scale: [1.0, 1.0, 1.0],
        transform_origin: [0.5, 0.5, 0.0], // Center; pivot on the quad plane
        color: Color::WHITE,
        radii: [0.0; 4],
        material_id: 0,
        flags: 0, // shape_type = 0 (RoundedRect)
        texture_layer: 0,
        polygon_id: 0,
        exposure: 0.0,
        opacity: 1.0,
        clip_rect: NO_CLIP,
        perspective_distance: 0.0, // Orthographic
        vanishing_point: [0.0, 0.0],
        outline_color: Color::TRANSPARENT,
        outline_width: 0.0,
        outline_offset: 0.0,
        rounded_clip_rect: [0.0; 4],
        rounded_clip_radii: [0.0; 4],
    };

    /// Creates a new QuadInstance with default values.
    pub const fn new() -> Self {
        Self::DEFAULT
    }

    /// Creates a new QuadInstance at position with size.
    ///
    /// This is a convenience constructor matching the pattern from the migration guide.
    pub const fn at_size(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            position: [x, y, 0.0],
            size: [width, height],
            ..Self::DEFAULT
        }
    }

    // =========================================================================
    // Builder Methods - Position & Size
    // =========================================================================

    /// Sets the 2D position (top-left corner) in pixels.
    #[inline]
    pub const fn at(mut self, x: f32, y: f32) -> Self {
        self.position[0] = x;
        self.position[1] = y;
        self
    }

    /// Sets the 3D position in pixels.
    #[inline]
    pub const fn at_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.position = [x, y, z];
        self
    }

    /// Sets the z-index for depth ordering.
    #[inline]
    pub const fn z(mut self, z: f32) -> Self {
        self.position[2] = z;
        self
    }

    /// Sets the size in pixels.
    #[inline]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.size = [width, height];
        self
    }

    // =========================================================================
    // Builder Methods - Color & Appearance
    // =========================================================================

    /// Sets the background color.
    #[inline]
    pub const fn color(mut self, color: Color) -> Self {
        self.color = color;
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

    // =========================================================================
    // Builder Methods - 3D Transforms
    // =========================================================================

    /// Sets 3D rotation from a [`Rotation3D`](crate::Rotation3D) value.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::Rotation3D;
    ///
    /// let card = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .rotation_3d(Rotation3D::rotate_y(45.0));
    /// ```
    #[inline]
    pub fn rotation_3d(mut self, rotation: crate::api::Rotation3D) -> Self {
        self.rotation = rotation.to_quaternion();
        self
    }

    /// Sets rotation directly from a quaternion [x, y, z, w].
    ///
    /// For most use cases, prefer [`rotation_3d`](Self::rotation_3d) with
    /// the ergonomic [`Rotation3D`](crate::Rotation3D) API.
    #[inline]
    pub const fn rotation_quat(mut self, quat: [f32; 4]) -> Self {
        self.rotation = quat;
        self
    }

    /// Sets 3D scale factors.
    #[inline]
    pub const fn scale_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.scale = [x, y, z];
        self
    }

    /// Declares a perspective camera for this quad.
    ///
    /// `distance` is the camera distance (CSS `perspective`) and
    /// `vanishing_point` the screen point rotated geometry recedes toward,
    /// both in the same px space as `position`. Quads that should share one
    /// coherent 3D space (e.g. siblings under one container) must be given
    /// the same camera. A distance of 0.0 disables perspective.
    ///
    /// # Example
    /// ```ignore
    /// use lumina::Rotation3D;
    ///
    /// // Icon folding away inside a launcher whose center is (32, 400):
    /// let icon = QuadInstance::new()
    ///     .at(8.0, 700.0)
    ///     .size(48.0, 48.0)
    ///     .rotation_3d(Rotation3D::rotate_x(60.0))
    ///     .perspective(800.0, [32.0, 400.0]);
    /// ```
    #[inline]
    pub const fn perspective(mut self, distance: f32, vanishing_point: [f32; 2]) -> Self {
        self.perspective_distance = distance;
        self.vanishing_point = vanishing_point;
        self
    }

    /// Translates the quad along the Z axis in the same px space as `position`
    /// (positive moves toward the viewer).
    ///
    /// Folds any previously set `transform_origin`, `rotation`, and `scale`
    /// into a centered world-Z representation (`FLAG_WORLD_Z_TRANSLATE`) so
    /// the vertex shader applies exact Z translation alongside rotation and
    /// perspective.
    #[inline]
    pub fn translate_z(mut self, z: f32) -> Self {
        if z == 0.0 && !self.has_world_z_translate() {
            return self;
        }
        if self.has_world_z_translate() {
            self.transform_origin[2] += z;
            return self;
        }
        let (pos_xy, center_z) = crate::math::transform3d::fold_quad_translate_z(
            [self.position[0], self.position[1]],
            self.size,
            self.transform_origin,
            self.rotation,
            self.scale,
            z,
        );
        self.position[0] = pos_xy[0];
        self.position[1] = pos_xy[1];
        self.transform_origin = [0.5, 0.5, center_z];
        self.flags |= Self::FLAG_WORLD_Z_TRANSLATE;
        self
    }

    /// Sets backface visibility (CSS `backface-visibility`).
    #[inline]
    pub const fn backface_visibility(mut self, visibility: crate::api::BackfaceVisibility) -> Self {
        match visibility {
            crate::api::BackfaceVisibility::Visible => {
                self.flags &= !Self::FLAG_BACKFACE_HIDDEN;
            }
            crate::api::BackfaceVisibility::Hidden => {
                self.flags |= Self::FLAG_BACKFACE_HIDDEN;
            }
        }
        self
    }

    /// Hides the quad when rotated away from the viewer.
    #[inline]
    pub const fn backface_hidden(mut self) -> Self {
        self.flags |= Self::FLAG_BACKFACE_HIDDEN;
        self
    }

    /// Whether [`FLAG_BACKFACE_HIDDEN`](Self::FLAG_BACKFACE_HIDDEN) is set.
    #[inline]
    pub const fn is_backface_hidden(&self) -> bool {
        (self.flags & Self::FLAG_BACKFACE_HIDDEN) != 0
    }

    /// Whether [`FLAG_WORLD_Z_TRANSLATE`](Self::FLAG_WORLD_Z_TRANSLATE) is set.
    #[inline]
    pub const fn has_world_z_translate(&self) -> bool {
        (self.flags & Self::FLAG_WORLD_Z_TRANSLATE) != 0
    }

    /// Sets uniform scale for all axes.
    #[inline]
    pub const fn scale_uniform(mut self, s: f32) -> Self {
        self.scale = [s, s, s];
        self
    }

    /// Sets 2D scale (x, y) with z=1.0.
    #[inline]
    pub const fn scale_2d(mut self, x: f32, y: f32) -> Self {
        self.scale = [x, y, 1.0];
        self
    }

    /// Sets the 2D transform origin as normalized coordinates.
    ///
    /// The origin determines the pivot point for rotation and scale transforms.
    /// Coordinates are normalized where (0,0) is top-left and (1,1) is bottom-right.
    ///
    /// # Arguments
    ///
    /// * `x` - Horizontal position (0.0 = left, 0.5 = center, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 0.5 = center, 1.0 = bottom)
    #[inline]
    pub const fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.transform_origin[0] = x;
        self.transform_origin[1] = y;
        self
    }

    /// Sets the 3D transform origin: x/y normalized (0-1), z in logical px.
    ///
    /// A non-zero z lifts the rotation pivot off the quad plane (CSS
    /// `transform-origin`'s z component, a length — never a percentage).
    #[inline]
    pub const fn transform_origin_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.transform_origin = [x, y, z];
        self
    }

    // =========================================================================
    // Builder Methods - Material
    // =========================================================================

    /// Sets the material ID for this quad.
    ///
    /// Material ID 0 is the default (no material effects).
    /// Use [`MaterialCache::get_or_insert`](crate::MaterialCache::get_or_insert)
    /// to create materials and obtain IDs.
    ///
    /// # Example
    /// ```ignore
    /// // Create material once
    /// let card_material_id = materials.get_or_insert(
    ///     Material::new()
    ///         .border(2.0, Color::BLACK)
    ///         .shadow(10.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]),
    /// );
    ///
    /// // Quads reference material by ID
    /// let quad = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .material(card_material_id);
    /// ```
    #[inline]
    pub const fn material(mut self, id: u32) -> Self {
        self.material_id = id;
        self
    }

    /// Sets instance flags.
    ///
    /// Flags are used for future features like shape type selection.
    #[inline]
    pub const fn with_flags(mut self, flags: u32) -> Self {
        self.flags = flags;
        self
    }

    /// Marks this quad as needing backdrop blur processing.
    ///
    /// When set, the compositor's partition helpers will:
    /// 1. Create a backdrop region from this quad's rect and radii
    /// 2. Place this quad in the foreground pass (rendered after blur)
    ///
    /// This method also sets `RenderLayer::Foreground` automatically, since
    /// backdrop blur quads must be rendered after the background is blurred.
    ///
    /// Use this with materials that have `backdrop_blur()` enabled.
    ///
    /// # Example
    /// ```ignore
    /// let glass_panel = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(300.0, 200.0)
    ///     .corner_radius(16.0)
    ///     .material(frosted_glass_material_id)
    ///     .needs_backdrop();  // Enable backdrop blur processing + sets Foreground layer
    /// ```
    #[inline]
    pub const fn needs_backdrop(self) -> Self {
        self.with_flags(self.flags | Self::FLAG_NEEDS_BACKDROP)
            .layer(RenderLayer::Foreground)
    }

    /// Returns true if this quad needs backdrop blur processing.
    #[inline]
    pub const fn has_backdrop(&self) -> bool {
        (self.flags & Self::FLAG_NEEDS_BACKDROP) != 0
    }

    /// Returns true if this quad needs the backdrop composite pass: its flag
    /// or its material asks for one, and it is not an outline-only clone.
    ///
    /// An outline clone shares its element's material, so a glass element's
    /// clone would otherwise register a second blur region; the band is opaque
    /// paint over whatever lies beneath and needs no backdrop of its own.
    #[inline]
    pub fn needs_composite_pass(&self, material: Option<&QuadMaterial>) -> bool {
        !self.is_outline_only()
            && self.opacity > 0.001
            && (self.has_backdrop() || material.is_some_and(|m| m.backdrop_blur_enabled != 0))
    }

    /// Sets the outline band's width and color.
    ///
    /// The band is painted only by an instance marked
    /// [`outline_only`](Self::outline_only); on the element itself these
    /// fields are inert.
    #[inline]
    pub const fn outline(mut self, width: f32, color: Color) -> Self {
        self.outline_width = width;
        self.outline_color = color;
        self
    }

    /// Sets the gap between the shape's edge and the outline band.
    #[inline]
    pub const fn outline_offset(mut self, offset: f32) -> Self {
        self.outline_offset = offset;
        self
    }

    /// Marks this instance as painting only its outline band.
    ///
    /// See [`FLAG_OUTLINE_ONLY`](Self::FLAG_OUTLINE_ONLY).
    #[inline]
    pub const fn outline_only(self) -> Self {
        self.with_flags(self.flags | Self::FLAG_OUTLINE_ONLY)
    }

    /// Returns true if this instance paints only its outline band.
    #[inline]
    pub const fn is_outline_only(&self) -> bool {
        (self.flags & Self::FLAG_OUTLINE_ONLY) != 0
    }

    /// Sets the render layer for backdrop compositing.
    ///
    /// Layers determine when this quad is rendered relative to backdrop effects:
    /// - `Background` (default): Rendered first, becomes part of blurred backdrop
    /// - `Foreground`: Rendered after backdrop blur is applied
    /// - `Overlay`: Rendered last, always on top of everything
    ///
    /// # Example
    /// ```
    /// use lumina::{QuadInstance, RenderLayer};
    ///
    /// let debug_overlay = QuadInstance::new()
    ///     .at(10.0, 10.0)
    ///     .size(100.0, 30.0)
    ///     .layer(RenderLayer::Overlay);
    /// ```
    #[inline]
    pub const fn layer(mut self, layer: RenderLayer) -> Self {
        self.flags =
            (self.flags & !Self::FLAG_LAYER_MASK) | ((layer as u32) << Self::FLAG_LAYER_SHIFT);
        self
    }

    /// Returns the render layer for this quad.
    ///
    /// See [`RenderLayer`] for details on how layers affect compositing order.
    #[inline]
    pub const fn render_layer(&self) -> RenderLayer {
        match (self.flags & Self::FLAG_LAYER_MASK) >> Self::FLAG_LAYER_SHIFT {
            1 => RenderLayer::Foreground,
            2 => RenderLayer::Overlay,
            _ => RenderLayer::Background,
        }
    }

    // =========================================================================
    // Builder Methods - Texture Array
    // =========================================================================

    /// Sets the texture array layer index for use with [`TextureArray`](crate::TextureArray).
    ///
    /// When rendering with a texture array (many same-sized textures packed into layers),
    /// this specifies which layer to sample. All quads using the same TextureArray
    /// can be drawn in a single batch with a single bind group.
    ///
    /// # Example
    /// ```ignore
    /// // Create array once
    /// let mut icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
    /// let sword = icons.add(&queue, &sword_pixels)?;
    /// let shield = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Use layers in quads - all render in single draw call
    /// let quads = vec![
    ///     QuadInstance::new().at(0.0, 0.0).size(32.0, 32.0).texture_layer(sword),
    ///     QuadInstance::new().at(40.0, 0.0).size(32.0, 32.0).texture_layer(shield),
    /// ];
    /// ```
    #[inline]
    pub const fn with_texture_layer(mut self, layer: u32) -> Self {
        self.texture_layer = layer;
        self
    }

    /// Sets the per-instance exposure adjustment in EV stops.
    ///
    /// Applied as `color.rgb *= exp2(exposure)` in the fragment shader.
    /// 0.0 = no change.
    #[inline]
    pub const fn with_exposure(mut self, ev: f32) -> Self {
        self.exposure = ev;
        self
    }

    /// Sets the opacity of everything this instance paints.
    ///
    /// Multiplies the fragment's final alpha, so fill, texture, gradient,
    /// border and shadows fade together. `1.0` = as painted.
    #[inline]
    pub const fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    // =========================================================================
    // Builder Methods - Shape
    // =========================================================================

    /// Sets the shape type for this quad.
    ///
    /// Shape types:
    /// - 0: RoundedRect (default) - uses corner radii from `radii` field
    /// - 1: Ellipse - ignores corner radii
    /// - 2: Polygon - uses polygon_id to reference PolygonBuffer
    /// - 3: Line - uses polygon_id to reference PolygonBuffer
    ///
    /// # Example
    /// ```ignore
    /// // Ellipse/circle
    /// let circle = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(50.0, 50.0)
    ///     .with_shape_type(1);  // Ellipse
    ///
    /// // Polygon (triangle, star, etc.)
    /// let triangle = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(50.0, 50.0)
    ///     .with_shape_type(2)
    ///     .with_polygon(poly_id)
    ///     .with_vertex_count(3);
    /// ```
    #[inline]
    pub const fn with_shape_type(mut self, shape_type: u8) -> Self {
        self.flags = (self.flags & !Self::FLAG_SHAPE_MASK) | (shape_type as u32);
        self
    }

    /// Sets the polygon ID for polygon/line shapes.
    ///
    /// This references an entry in the PolygonBuffer containing vertex positions
    /// and corner radii data.
    #[inline]
    pub const fn with_polygon(mut self, polygon_id: u32) -> Self {
        self.polygon_id = polygon_id;
        self
    }

    /// Sets the vertex count for polygon shapes.
    ///
    /// Only meaningful when shape_type = 2 (Polygon). The shader uses this
    /// to know how many vertices to iterate over.
    #[inline]
    pub const fn with_vertex_count(mut self, count: u8) -> Self {
        self.flags = (self.flags & !Self::FLAG_VERTEX_COUNT_MASK)
            | ((count as u32) << Self::FLAG_VERTEX_COUNT_SHIFT);
        self
    }

    /// Returns the shape type (0=RoundedRect, 1=Ellipse, 2=Polygon, 3=Line).
    #[inline]
    pub const fn shape_type(&self) -> u8 {
        (self.flags & Self::FLAG_SHAPE_MASK) as u8
    }

    /// Returns the vertex count for polygon shapes.
    #[inline]
    pub const fn vertex_count(&self) -> u8 {
        ((self.flags & Self::FLAG_VERTEX_COUNT_MASK) >> Self::FLAG_VERTEX_COUNT_SHIFT) as u8
    }

    /// Sets the compositing blend mode (CSS `mix-blend-mode`).
    ///
    /// Stored in `flags` bits 24..=31 (`0` = [`BlendMode::Normal`](crate::api::BlendMode::Normal)).
    #[inline]
    pub const fn blend_mode(mut self, mode: crate::api::BlendMode) -> Self {
        self.flags = (self.flags & !Self::FLAG_BLEND_MODE_MASK)
            | ((mode.flag_code() as u32) << Self::FLAG_BLEND_MODE_SHIFT);
        self
    }

    /// Returns the compositing blend mode for this quad.
    #[inline]
    pub const fn get_blend_mode(&self) -> crate::api::BlendMode {
        crate::api::BlendMode::from_flag_code(
            ((self.flags & Self::FLAG_BLEND_MODE_MASK) >> Self::FLAG_BLEND_MODE_SHIFT) as u8,
        )
    }

    // =========================================================================
    // Occlusion Culling
    // =========================================================================

    /// Returns true if this quad can be used as an occluder for culling.
    ///
    /// A quad is an occluder when it is guaranteed to be fully opaque at every
    /// pixel within its inscribed rectangle. This requires:
    ///
    /// - **Shape type 0 (RoundedRect)**: other shapes (ellipse, polygon) don't
    ///   fill their bounding box, so their inscribed opaque area is complex.
    /// - **Fully opaque color** (alpha >= 1.0).
    /// - **No special material** (material_id == 0) — materials may apply
    ///   transparency, blend modes, or texture sampling.
    /// - **No backdrop blur** — backdrop quads composite a blur effect; they
    ///   are not necessarily opaque.
    /// - **Identity rotation and no perspective** — transformed geometry no
    ///   longer covers the flat `position`/`size` rect this predicate's
    ///   callers register as occluding, so treating it as an occluder would
    ///   hide content that actually shows past the transformed edges. The
    ///   identity-quaternion check also covers packed 2D rotation.
    ///
    /// - **Normal blend mode** — non-`Normal` blend modes combine with the
    ///   backdrop behind them, so they never occlude earlier content.
    ///
    /// This is intentionally conservative: a false negative (missing an
    /// occluder) only costs a missed optimization, while a false positive
    /// (marking a transparent quad as opaque) would cause visible artifacts.
    #[inline]
    pub fn is_opaque_for_occlusion(&self) -> bool {
        self.shape_type() == 0
            && self.color.alpha() >= 1.0
            && self.opacity >= 1.0
            && self.material_id == 0
            && !self.has_backdrop()
            && self.rotation == [0.0, 0.0, 0.0, 1.0]
            && self.perspective_distance == 0.0
            && !self.has_world_z_translate()
            && matches!(self.get_blend_mode(), crate::api::BlendMode::Normal)
    }

    // =========================================================================
    // Utility Methods
    // =========================================================================

    /// Returns a new QuadInstance with all dimensional properties scaled.
    ///
    /// Used internally by the compositor for HiDPI rendering. Scales:
    /// - position (x, y, z)
    /// - size
    /// - corner radii
    ///
    /// Preserved (non-dimensional):
    /// - color
    /// - rotation (quaternion, already normalized)
    /// - scale factors (ratios, not pixels)
    /// - transform_origin (normalized coordinates, not pixels)
    /// - material_id, flags
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [
                self.position[0] * scale,
                self.position[1] * scale,
                self.position[2], // z doesn't scale (depth ordering)
            ],
            size: [self.size[0] * scale, self.size[1] * scale],
            rotation: self.rotation,
            scale: self.scale, // Scale factors don't scale
            transform_origin: [
                self.transform_origin[0], // x/y normalized, don't scale
                self.transform_origin[1],
                self.transform_origin[2] * scale, // z is a length in px
            ],
            color: self.color,
            radii: [
                self.radii[0] * scale,
                self.radii[1] * scale,
                self.radii[2] * scale,
                self.radii[3] * scale,
            ],
            material_id: self.material_id,
            flags: self.flags,
            texture_layer: self.texture_layer,
            polygon_id: self.polygon_id,
            exposure: self.exposure,
            opacity: self.opacity,
            clip_rect: self.clip_rect, // Already in physical pixels
            perspective_distance: self.perspective_distance * scale, // A length in px
            vanishing_point: [
                self.vanishing_point[0] * scale,
                self.vanishing_point[1] * scale,
            ],
            outline_color: self.outline_color,
            outline_width: self.outline_width * scale,
            outline_offset: self.outline_offset * scale,
            rounded_clip_rect: self.rounded_clip_rect, // Already in physical pixels
            rounded_clip_radii: self.rounded_clip_radii, // Already in physical pixels
        }
    }
}

// =========================================================================
// Style-Indexed Instancing
// =========================================================================

/// Appearance fields extracted from [`QuadInstance`] for style deduplication.
///
/// In typical list/table UIs, many quads share identical visual properties
/// (color, radii, material, exposure, opacity) but differ only in position
/// and size. By storing shared appearance in a GPU storage buffer and
/// referencing it via a `style_id` index, per-instance vertex data drops to
/// 68 bytes.
///
/// # GPU Layout
///
/// Uses only `f32` and `u32` fields (no `vec2`/`vec3`) to ensure identical
/// memory layout between Rust (`#[repr(C)]`) and WGSL storage buffers.
/// Total: 128 bytes with 4-byte alignment.
///
/// # Example
///
/// ```
/// use lumina::backend::buffers::{QuadInstance, InstanceStyle};
///
/// let quad = QuadInstance::new()
///     .color(lumina::Color::RED)
///     .corner_radius(8.0);
///
/// let style = InstanceStyle::from_quad(&quad);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
#[doc(hidden)]
pub struct InstanceStyle {
    // === Appearance (16 bytes) ===
    /// Background color [r, g, b, a].
    pub(crate) color: Color,

    // === Corner Radii (16 bytes) ===
    /// Corner radii [top-left, top-right, bottom-right, bottom-left].
    pub(crate) radii: [f32; 4],

    // === Material References (16 bytes) ===
    /// Index into the MaterialCache. 0 = default material.
    pub(crate) material_id: u32,
    /// Instance flags (shape_type bits 0-7, layer bits 9-10, backdrop bit 8, vertex_count bits 16-23).
    pub(crate) flags: u32,
    /// Texture array layer index.
    pub(crate) texture_layer: u32,
    /// Index into PolygonBuffer for polygon/line vertex data.
    pub(crate) polygon_id: u32,

    // === Transform + HDR (16 bytes) ===
    /// Transform origin: [x, y] normalized (0-1), z in logical pixels.
    /// Default [0.5, 0.5, 0.0] = center of the quad, pivot on its plane.
    pub(crate) transform_origin: [f32; 3],
    /// Per-instance exposure adjustment in EV stops.
    pub(crate) exposure: f32,

    // === Compositing (16 bytes) ===
    /// Opacity of everything the instance paints. See
    /// [`QuadInstance::opacity`].
    pub(crate) opacity: f32,
    /// Keeps the struct at a 16-byte multiple; reserved for extending the
    /// compositing block (unused).
    pub(crate) _pad_compositing: [f32; 3],

    // === Perspective Camera (16 bytes) ===
    /// Camera distance in px. 0.0 = no perspective (orthographic).
    /// See [`QuadInstance::perspective_distance`].
    pub(crate) perspective_distance: f32,
    /// Vanishing point [x, y] in the same px space as quad positions.
    pub(crate) vanishing_point: [f32; 2],
    /// Keeps the struct at a 16-byte multiple; reserved for extending the
    /// perspective block (unused).
    pub(crate) _pad_perspective: f32,

    // === Outline (32 bytes) ===
    /// Outline band color [r, g, b, a]. See [`QuadInstance::outline_color`].
    pub(crate) outline_color: Color,
    /// Outline band thickness, in the instance's px space.
    pub(crate) outline_width: f32,
    /// Gap between the shape's edge and the band, in the instance's px space.
    pub(crate) outline_offset: f32,
    /// Keeps the struct at a 16-byte multiple; reserved for extending the
    /// outline block (unused).
    pub(crate) _pad_outline: [f32; 2],

    // === Rounded Clip (32 bytes) ===
    /// Analytical rounded-rect clip bounds `[x, y, width, height]` in physical
    /// pixels. Zero width or height disables rounded clipping.
    pub(crate) rounded_clip_rect: [f32; 4],
    /// Analytical rounded-rect clip corner radii `[tl, tr, br, bl]` in physical
    /// pixels.
    pub(crate) rounded_clip_radii: [f32; 4],
}

impl InstanceStyle {
    /// Extracts appearance fields from a [`QuadInstance`].
    #[inline]
    pub fn from_quad(quad: &QuadInstance) -> Self {
        Self {
            color: quad.color,
            radii: quad.radii,
            material_id: quad.material_id,
            flags: quad.flags,
            texture_layer: quad.texture_layer,
            polygon_id: quad.polygon_id,
            transform_origin: quad.transform_origin,
            exposure: quad.exposure,
            opacity: quad.opacity,
            _pad_compositing: [0.0; 3],
            perspective_distance: quad.perspective_distance,
            vanishing_point: quad.vanishing_point,
            _pad_perspective: 0.0,
            outline_color: quad.outline_color,
            outline_width: quad.outline_width,
            outline_offset: quad.outline_offset,
            _pad_outline: [0.0; 2],
            rounded_clip_rect: quad.rounded_clip_rect,
            rounded_clip_radii: quad.rounded_clip_radii,
        }
    }

    /// Returns a stable hash for deduplication.
    ///
    /// Uses the raw byte representation for exact equality checking.
    /// Two styles with identical bytes will always produce the same hash.
    #[inline]
    pub fn dedup_hash(&self) -> u64 {
        use std::hash::Hasher;
        let mut hasher = crate::hash::FastHasher::default();
        hasher.write(bytemuck::bytes_of(self));
        hasher.finish()
    }
}

/// Compact per-instance data for style-indexed rendering.
///
/// Contains only geometry fields that vary per-instance. Appearance fields
/// are stored in [`InstanceStyle`] and referenced via `style_id`.
///
/// # Size
///
/// 68 bytes per instance (vs 168 bytes for [`QuadInstance`]); the
/// appearance it points at is a 128-byte [`InstanceStyle`] row shared by
/// every instance that looks the same.
///
/// # Vertex Attributes
///
/// Uses 6 shader locations (2-7):
/// - loc 2: position (Float32x3)
/// - loc 3: size (Float32x2)
/// - loc 4: rotation (Float32x4)
/// - loc 5: scale (Float32x3)
/// - loc 6: style_id (Uint32) with `@interpolate(flat)`
/// - loc 7: clip_rect (Float32x4)
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
#[repr(C)]
#[doc(hidden)]
pub struct CompactInstance {
    /// Position [x, y, z] in logical pixels. Z controls depth ordering.
    pub(crate) position: [f32; 3],
    /// Size [width, height] in logical pixels.
    pub(crate) size: [f32; 2],
    /// Rotation as quaternion [x, y, z, w]. Default [0, 0, 0, 1] = no rotation.
    pub(crate) rotation: [f32; 4],
    /// Scale factors [x, y, z]. Default [1, 1, 1].
    pub(crate) scale: [f32; 3],
    /// Index into the InstanceStyle storage buffer.
    pub(crate) style_id: u32,
    /// Clip rectangle [x, y, width, height] in physical pixels.
    /// Fragments outside this rect are discarded in the fragment shader.
    pub(crate) clip_rect: [f32; 4],
}

impl CompactInstance {
    /// Vertex buffer layout for instanced rendering.
    ///
    /// Uses 6 shader locations (2-7). Appearance data is fetched from the
    /// style storage buffer via `style_id`.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // position [x, y, z]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 2,
            },
            // size [width, height]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 3,
            },
            // rotation [x, y, z, w] quaternion
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 20,
                shader_location: 4,
            },
            // scale [x, y, z]
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 36,
                shader_location: 5,
            },
            // style_id (index into InstanceStyle storage buffer)
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 48,
                shader_location: 6,
            },
            // clip_rect [x, y, width, height] in physical pixels
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 52,
                shader_location: 7,
            },
        ],
    };

    /// Creates a CompactInstance from a QuadInstance and a style_id.
    #[inline]
    pub fn from_quad(quad: &QuadInstance, style_id: u32) -> Self {
        Self {
            position: quad.position,
            size: quad.size,
            rotation: quad.rotation,
            scale: quad.scale,
            style_id,
            clip_rect: quad.clip_rect,
        }
    }
}

/// Instance data for SDF text rendering with MTSDF `texture_2d_array<f32>` atlas.
///
/// Similar to [`StyledTextInstance`] but designed for resolution-independent
/// SDF text rendering. Fields are private so the GPU vertex layout can evolve
/// without breaking callers; use the constructors, builders, and accessors
/// instead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct SdfTextInstance {
    /// Position [x, y] in pixels (top-left corner)
    position: [f32; 2],
    /// Size [width, height] in pixels
    size: [f32; 2],
    /// UV rectangle [u0, v0, u1, v1] in MTSDF atlas texels
    uv: [f32; 4],
    /// Transform parameters [skew_x, rotation, scale_x, scale_y]
    transform: [f32; 4],
    /// [origin_x, origin_y, screen_px_range, _]
    origin: [f32; 4],
    /// Original glyph UV bounds [u0, v0, u1, v1] in atlas texels, for sampling bounds
    glyph_uv_bounds: [f32; 4],
    /// Z-index for depth ordering [z_index, _, _, _]
    z_index: [f32; 4],
    /// Clip rectangle [x, y, width, height] in physical pixels (`NO_CLIP` clips nothing)
    clip_rect: [f32; 4],
    /// The [`GlyphLayer`] this instance paints, as its number.
    layer: u32,
    /// The row of the frame's [`GlyphStyleBuffer`](super::glyph_style_buffer::GlyphStyleBuffer).
    style: u32,
    /// Zero-based `texture_2d_array` page index holding this glyph.
    page: u32,
}

impl SdfTextInstance {
    /// Vertex buffer layout for instanced rendering.
    pub const LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Self>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            // rect, the adjacent `position` and `size` as one attribute
            // [x, y, width, height] - location 2
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 2,
            },
            // uv - location 3
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 3,
            },
            // transform - location 4
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 4,
            },
            // origin - location 5
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 5,
            },
            // glyph_uv_bounds - location 6
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 6,
            },
            // z_index - location 7
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 7,
            },
            // clip_rect - location 8
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 96,
                shader_location: 8,
            },
            // layer - location 9
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 112,
                shader_location: 9,
            },
            // style - location 10
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 116,
                shader_location: 10,
            },
            // page - location 11
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Uint32,
                offset: 120,
                shader_location: 11,
            },
        ],
    };

    /// Creates a new SdfTextInstance with no transform, painting its glyph's
    /// fill in the appearance of row 0 on atlas page 0.
    pub const fn new(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        screen_px_range: f32,
    ) -> Self {
        Self::with_transform(
            position,
            size,
            uv,
            screen_px_range,
            [0.0, 0.0, 1.0, 1.0],
            [0.0, 0.0],
        )
    }

    /// Creates an SdfTextInstance with transform parameters
    /// `[skew_x, rotation, scale_x, scale_y]` about `origin` on atlas page 0.
    pub const fn with_transform(
        position: [f32; 2],
        size: [f32; 2],
        uv: [f32; 4],
        screen_px_range: f32,
        transform: [f32; 4],
        origin: [f32; 2],
    ) -> Self {
        Self {
            position,
            size,
            uv,
            transform,
            origin: [origin[0], origin[1], screen_px_range, 0.0],
            glyph_uv_bounds: uv,
            z_index: [0.0, 0.0, 0.0, 0.0],
            clip_rect: NO_CLIP,
            layer: GlyphLayer::Fill as u32,
            style: 0,
            page: 0,
        }
    }

    // =========================================================================
    // Read Accessors
    // =========================================================================

    /// Top-left quad position `[x, y]` in pixels.
    #[inline]
    pub const fn position(&self) -> [f32; 2] {
        self.position
    }

    /// Quad dimensions `[width, height]` in pixels.
    #[inline]
    pub const fn size(&self) -> [f32; 2] {
        self.size
    }

    /// UV rectangle `[u0, v0, u1, v1]` in MTSDF atlas texels.
    #[inline]
    pub const fn uv(&self) -> [f32; 4] {
        self.uv
    }

    /// Unexpanded glyph UV bounds `[u0, v0, u1, v1]` in MTSDF atlas texels.
    #[inline]
    pub const fn glyph_uv_bounds(&self) -> [f32; 4] {
        self.glyph_uv_bounds
    }

    /// Zero-based `texture_2d_array` page holding this glyph.
    #[inline]
    pub const fn page(&self) -> u32 {
        self.page
    }

    /// Screen pixels covered by the distance field's full spread range.
    #[inline]
    pub const fn screen_px_range(&self) -> f32 {
        self.origin[2]
    }

    /// Affine transform `[skew_x, rotation, scale_x, scale_y]`.
    #[inline]
    pub const fn transform(&self) -> [f32; 4] {
        self.transform
    }

    /// Transform pivot `[offset_x, offset_y]` relative to `position`.
    #[inline]
    pub const fn origin(&self) -> [f32; 2] {
        [self.origin[0], self.origin[1]]
    }

    /// Depth ordering z-index.
    #[inline]
    pub const fn z_index(&self) -> f32 {
        self.z_index[0]
    }

    /// Physical-pixel clip rectangle `[x, y, width, height]` (`NO_CLIP` clips nothing).
    #[inline]
    pub const fn clip_rect(&self) -> [f32; 4] {
        self.clip_rect
    }

    /// Numeric [`GlyphLayer`] tag this instance paints.
    #[inline]
    pub const fn layer(&self) -> u32 {
        self.layer
    }

    /// Row index into the frame's glyph style buffer.
    #[inline]
    pub const fn style(&self) -> u32 {
        self.style
    }

    // =========================================================================
    // Builder Methods
    // =========================================================================

    /// Sets the `texture_2d_array` page holding this glyph.
    #[inline]
    #[must_use]
    pub const fn with_page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    /// Sets the unexpanded glyph UV bounds `[u0, v0, u1, v1]` in atlas texels.
    #[inline]
    #[must_use]
    pub const fn with_glyph_uv_bounds(mut self, bounds: [f32; 4]) -> Self {
        self.glyph_uv_bounds = bounds;
        self
    }

    /// Sets the physical-pixel clip rectangle `[x, y, width, height]`.
    #[inline]
    #[must_use]
    pub const fn with_clip_rect(mut self, clip_rect: [f32; 4]) -> Self {
        self.clip_rect = clip_rect;
        self
    }

    /// Sets the glyph style row index.
    #[inline]
    #[must_use]
    pub const fn with_style(mut self, style: u32) -> Self {
        self.style = style;
        self
    }

    /// Sets the z-index for depth ordering.
    #[inline]
    #[must_use]
    pub const fn z(mut self, z: f32) -> Self {
        self.z_index[0] = z;
        self
    }

    /// This instance painting `layer` of its glyph.
    #[inline]
    #[must_use]
    pub const fn on_layer(mut self, layer: GlyphLayer) -> Self {
        self.layer = layer as u32;
        self
    }

    /// Sets the skew/shear factor for italic effect.
    #[inline]
    #[must_use]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.transform[0] = skew_x;
        self
    }

    /// Sets rotation in radians.
    #[inline]
    #[must_use]
    pub const fn rotation(mut self, radians: f32) -> Self {
        self.transform[1] = radians;
        self
    }

    /// Sets scale factors.
    #[inline]
    #[must_use]
    pub const fn scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.transform[2] = scale_x;
        self.transform[3] = scale_y;
        self
    }

    /// Sets the transform origin offset from position.
    #[inline]
    #[must_use]
    pub const fn transform_origin(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.origin[0] = offset_x;
        self.origin[1] = offset_y;
        self
    }

    // =========================================================================
    // Crate-internal Mutators
    // =========================================================================

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_position(&mut self, position: [f32; 2]) {
        self.position = position;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_size(&mut self, size: [f32; 2]) {
        self.size = size;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_z(&mut self, z: f32) {
        self.z_index[0] = z;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_clip_rect(&mut self, clip_rect: [f32; 4]) {
        self.clip_rect = clip_rect;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_style(&mut self, style: u32) {
        self.style = style;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn set_origin_xy(&mut self, origin: [f32; 2]) {
        self.origin[0] = origin[0];
        self.origin[1] = origin[1];
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn scale_origin_and_range(&mut self, factor: f32) {
        self.origin[0] *= factor;
        self.origin[1] *= factor;
        self.origin[2] *= factor;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) fn add_rotation(&mut self, radians: f32) {
        self.transform[1] += radians;
    }

    #[cfg(feature = "text-sdf")]
    #[inline]
    pub(crate) const fn raw_origin(&self) -> [f32; 4] {
        self.origin
    }

    /// This instance in physical pixels at display `scale`: its quad, its
    /// pivot and the field's span on screen (`screen_px_range`), so edges
    /// stay a physical pixel wide. Its outline and shadow are its style
    /// row's, and scale there.
    #[inline]
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            position: [self.position[0] * scale, self.position[1] * scale],
            size: [self.size[0] * scale, self.size[1] * scale],
            origin: [
                self.origin[0] * scale,
                self.origin[1] * scale,
                self.origin[2] * scale,
                0.0,
            ],
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text shaders pick what an instance paints by comparing its layer
    /// with constants of their own; one out of step would paint a glyph's
    /// shadow as its fill.
    #[test]
    fn glyph_layers_match_the_shader_constants() {
        for (name, shader) in [
            ("styled_text.wgsl", include_str!("shaders/styled_text.wgsl")),
            ("sdf_text.wgsl", include_str!("shaders/sdf_text.wgsl")),
        ] {
            for (constant, layer) in [
                ("LAYER_FILL", GlyphLayer::Fill),
                ("LAYER_SHADOW", GlyphLayer::Shadow),
                ("LAYER_OUTLINE", GlyphLayer::Outline),
            ] {
                let declaration = format!("const {constant}: u32 = {}u;", layer as u32);
                assert!(
                    shader.contains(&declaration),
                    "{name} should declare `{declaration}`"
                );
            }
        }
    }

    /// The shaders' test, `x <= p < x + width`, run in f32: the far edge
    /// stays finite, and content far left of, above or past any target
    /// passes, as a layer's can.
    #[test]
    fn no_clip_admits_every_coordinate_a_layer_can_hold() {
        let [x, y, w, h] = NO_CLIP;
        assert!((x + w).is_finite() && (y + h).is_finite());
        for p in [-1.0e30_f32, -40.0, 0.0, 100_000.0, 1.0e30] {
            assert!(x <= p && p < x + w, "x = {p}");
            assert!(y <= p && p < y + h, "y = {p}");
        }
    }

    #[test]
    fn physical_clip_scales_a_clip_or_clips_nothing() {
        assert_eq!(
            physical_clip(Some([10.0, 20.0, 30.0, 40.0]), 2.0),
            [20.0, 40.0, 60.0, 80.0]
        );
        assert_eq!(physical_clip(None, 2.0), NO_CLIP);
    }

    // ==========================================================================
    // QuadInstance Texture Layer Tests
    // ==========================================================================

    #[test]
    fn quad_instance_new_default_texture_layer() {
        let instance = QuadInstance::new();
        assert_eq!(instance.texture_layer, 0);
    }

    #[test]
    fn quad_instance_with_texture_layer() {
        let instance = QuadInstance::new().with_texture_layer(42);
        assert_eq!(instance.texture_layer, 42);
    }

    #[test]
    fn quad_instance_with_texture_layer_zero() {
        let instance = QuadInstance::new().with_texture_layer(0);
        assert_eq!(instance.texture_layer, 0);
    }

    #[test]
    fn quad_instance_with_texture_layer_high_index() {
        let instance = QuadInstance::new().with_texture_layer(255);
        assert_eq!(instance.texture_layer, 255);
    }

    #[test]
    fn quad_instance_with_texture_layer_max() {
        // Should work with u32::MAX
        let instance = QuadInstance::new().with_texture_layer(u32::MAX);
        assert_eq!(instance.texture_layer, u32::MAX);
    }

    #[test]
    fn quad_instance_texture_layer_chain() {
        // texture_layer should work in builder chains
        let instance = QuadInstance::new()
            .at(100.0, 200.0)
            .size(50.0, 50.0)
            .with_texture_layer(7)
            .color(Color::WHITE);

        assert_eq!(instance.texture_layer, 7);
        assert_eq!(instance.position[0], 100.0);
        assert_eq!(instance.size[0], 50.0);
    }

    #[test]
    fn quad_instance_texture_layer_with_material_flags() {
        // texture_layer is stored in material_flags[2]
        let instance = QuadInstance::new().with_texture_layer(10);

        assert_eq!(instance.texture_layer, 10);
        // texture_layer is the same as material_flags[2] in layout
    }

    // ==========================================================================
    // QuadInstance Size Tests
    // ==========================================================================

    #[test]
    fn quad_instance_size_matches_expected() {
        // 50 4-byte fields: geometry + transform (15), color (4), radii (4),
        // material/flags/texture/polygon (4), exposure (1), opacity (1),
        // clip_rect (4), perspective camera (3), outline (6), rounded clip (8).
        assert_eq!(std::mem::size_of::<QuadInstance>(), 200);
    }

    #[test]
    fn quad_instance_outline_builders_roundtrip() {
        let plain = QuadInstance::new()
            .outline(2.0, Color::RED)
            .outline_offset(1.5);
        assert_eq!(plain.outline_width, 2.0);
        assert_eq!(plain.outline_offset, 1.5);
        assert_eq!(plain.outline_color, Color::RED);
        assert!(!plain.is_outline_only(), "the fields alone paint nothing");

        let band = plain.outline_only();
        assert!(band.is_outline_only());
        assert_eq!(
            band.flags & !QuadInstance::FLAG_OUTLINE_ONLY,
            plain.flags,
            "the marker touches no other flag bit"
        );
    }

    #[test]
    fn quad_instance_scaled_scales_outline_lengths_not_color() {
        let scaled = QuadInstance::new()
            .outline(2.0, Color::RED)
            .outline_offset(1.5)
            .scaled(2.0);
        assert_eq!(scaled.outline_width, 4.0);
        assert_eq!(scaled.outline_offset, 3.0);
        assert_eq!(scaled.outline_color, Color::RED);
    }

    #[test]
    fn needs_composite_pass_from_flag_or_material_never_for_outline_clone() {
        let glass =
            crate::Material::new().backdrop_blur(crate::compositor::BackdropConfig::default());
        let plain = QuadInstance::new();
        assert!(!plain.needs_composite_pass(None));
        assert!(plain.needs_composite_pass(Some(glass.quad())));
        assert!(plain.needs_backdrop().needs_composite_pass(None));

        let clone = plain.outline(2.0, Color::RED).outline_only();
        assert!(!clone.needs_composite_pass(Some(glass.quad())));
        assert!(!clone.needs_backdrop().needs_composite_pass(None));

        let hidden = plain.with_opacity(0.0);
        assert!(!hidden.needs_composite_pass(Some(glass.quad())));
        assert!(!hidden.needs_backdrop().needs_composite_pass(None));

        let fading = plain.with_opacity(0.35);
        assert!(fading.needs_composite_pass(Some(glass.quad())));
        assert!(fading.needs_backdrop().needs_composite_pass(None));
    }

    #[test]
    fn quad_instance_polygon_id_field() {
        // After texture_layer, polygon_id should default to 0
        let instance = QuadInstance::new();
        assert_eq!(instance.polygon_id, 0);
    }

    #[test]
    fn quad_instance_shape_type_accessors() {
        let instance = QuadInstance::new()
            .with_shape_type(2) // Polygon
            .with_vertex_count(6);

        assert_eq!(instance.shape_type(), 2);
        assert_eq!(instance.vertex_count(), 6);
    }

    #[test]
    fn quad_instance_polygon_id_accessor() {
        let instance = QuadInstance::new().with_polygon(42);
        assert_eq!(instance.polygon_id, 42);
    }

    // ==========================================================================
    // Occlusion Culling Tests
    // ==========================================================================

    #[test]
    fn is_opaque_for_occlusion_default_opaque() {
        // Default quad with opaque color is an occluder
        let mut q = QuadInstance::new();
        q.color = Color::RED;
        assert!(q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_transparent_color() {
        let mut q = QuadInstance::new();
        q.color = Color::linear(1.0, 0.0, 0.0, 0.5);
        assert!(!q.is_opaque_for_occlusion());
    }

    /// A faded instance shows what is behind it however opaque its colour.
    #[test]
    fn is_opaque_for_occlusion_faded_instance() {
        let q = QuadInstance::new().color(Color::RED).with_opacity(0.5);
        assert!(!q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_with_material() {
        let mut q = QuadInstance::new();
        q.color = Color::RED;
        q.material_id = 1;
        assert!(!q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_ellipse_shape() {
        let mut q = QuadInstance::new();
        q.color = Color::RED;
        q = q.with_shape_type(1); // Ellipse
        assert!(!q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_backdrop_quad() {
        let mut q = QuadInstance::new();
        q.color = Color::RED;
        q = q.needs_backdrop();
        assert!(!q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_rotated_quad() {
        // Rotated geometry no longer covers the flat position/size rect,
        // so it must not register as occluding it. Also covers packed 2D
        // rotation, which lands in the quaternion's z/w components.
        let mut q = QuadInstance::new().rotation_3d(crate::api::Rotation3D::rotate_x(45.0));
        q.color = Color::RED;
        assert!(!q.is_opaque_for_occlusion());
    }

    #[test]
    fn is_opaque_for_occlusion_perspective_quad() {
        // A perspective camera changes where the quad lands on screen.
        let mut q = QuadInstance::new().perspective(800.0, [100.0, 100.0]);
        q.color = Color::RED;
        assert!(!q.is_opaque_for_occlusion());
    }

    // ==========================================================================
    // Perspective Camera Tests
    // ==========================================================================

    #[test]
    fn perspective_builder_sets_camera_fields() {
        let q = QuadInstance::new().perspective(800.0, [32.0, 400.0]);
        assert_eq!(q.perspective_distance, 800.0);
        assert_eq!(q.vanishing_point, [32.0, 400.0]);
    }

    #[test]
    fn perspective_defaults_to_orthographic() {
        let q = QuadInstance::new();
        assert_eq!(q.perspective_distance, 0.0);
    }

    #[test]
    fn scaled_scales_camera_and_origin_z_as_lengths() {
        let q = QuadInstance::new()
            .perspective(800.0, [30.0, 40.0])
            .transform_origin_3d(0.25, 0.75, 10.0)
            .scaled(2.0);
        assert_eq!(q.perspective_distance, 1600.0);
        assert_eq!(q.vanishing_point, [60.0, 80.0]);
        // Origin x/y are normalized (don't scale); z is a length in px.
        assert_eq!(q.transform_origin, [0.25, 0.75, 20.0]);
    }

    // ==========================================================================
    // QuadInstance Exposure Tests
    // ==========================================================================

    #[test]
    fn quad_instance_exposure_default_zero() {
        let instance = QuadInstance::new();
        assert_eq!(instance.exposure, 0.0);
    }

    #[test]
    fn quad_instance_opacity_default_is_painted() {
        assert_eq!(QuadInstance::new().opacity, 1.0);
        assert_eq!(QuadInstance::new().with_opacity(0.25).opacity, 0.25);
    }

    #[test]
    fn quad_instance_with_exposure() {
        let instance = QuadInstance::new().with_exposure(1.5);
        assert_eq!(instance.exposure, 1.5);
    }

    #[test]
    fn quad_instance_exposure_negative() {
        let instance = QuadInstance::new().with_exposure(-2.0);
        assert_eq!(instance.exposure, -2.0);
    }

    #[test]
    fn quad_instance_scaled_preserves_exposure() {
        let instance = QuadInstance::new().with_exposure(1.5);
        let scaled = instance.scaled(2.0);
        assert_eq!(scaled.exposure, 1.5);
    }

    // ==========================================================================
    // TextInstance Z-Index Tests
    // ==========================================================================

    #[test]
    fn text_instance_size_matches_expected() {
        // position(2) + size(2) + uv, color, transform, origin, z_index,
        // clip_rect and paper (4 each) = 32 f32 (128 B) + page (u32, 4 B) = 132 B.
        assert_eq!(std::mem::size_of::<TextInstance>(), 132);
    }

    #[test]
    fn text_instance_default_z_index() {
        let instance = TextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0; 4], [1.0; 4]);
        assert_eq!(instance.z_index, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(instance.page(), 0);
    }

    #[test]
    fn text_instance_z_builder() {
        let instance = TextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0; 4], [1.0; 4])
            .z(500.0)
            .with_page(3);
        assert_eq!(instance.z_index[0], 500.0);
        assert_eq!(instance.z_index[1], 0.0); // padding unchanged
        assert_eq!(instance.page(), 3);
    }

    #[test]
    fn text_instance_z_builder_chain() {
        let instance =
            TextInstance::new([100.0, 200.0], [50.0, 50.0], [0.0; 4], [1.0, 0.0, 0.0, 1.0])
                .skew(-0.3)
                .z(1000.0)
                .rotation(0.1)
                .with_page(2);

        assert_eq!(instance.z_index(), 1000.0);
        assert_eq!(instance.position(), [100.0, 200.0]);
        assert_eq!(instance.transform()[0], -0.3); // skew
        assert_eq!(instance.transform()[1], 0.1); // rotation
        assert_eq!(instance.page(), 2);
    }

    #[test]
    fn text_instance_scaled_preserves_z_index() {
        let instance = TextInstance::new([100.0, 200.0], [50.0, 50.0], [0.0; 4], [1.0; 4])
            .z(500.0)
            .with_page(2);
        let scaled = instance.scaled(2.0);

        // Position and size should scale
        assert_eq!(scaled.position(), [200.0, 400.0]);
        assert_eq!(scaled.size(), [100.0, 100.0]);
        // z_index and page should NOT scale
        assert_eq!(scaled.z_index(), 500.0);
        assert_eq!(scaled.page(), 2);
    }

    #[test]
    fn text_instance_layout_z_index_offset() {
        // z_index is at offset 80 (after origin at 64 + vec4 = 80), page at 128
        let layout = &TextInstance::LAYOUT;
        let z_attr = layout
            .attributes
            .iter()
            .find(|a| a.shader_location == 8)
            .unwrap();
        assert_eq!(z_attr.offset, 80);
        assert_eq!(z_attr.format, wgpu::VertexFormat::Float32x4);
        let page_attr = layout
            .attributes
            .iter()
            .find(|a| a.shader_location == 11)
            .unwrap();
        assert_eq!(page_attr.offset, 128);
        assert_eq!(page_attr.format, wgpu::VertexFormat::Uint32);
        assert_eq!(std::mem::offset_of!(TextInstance, page), 128);
    }

    // ==========================================================================
    // StyledTextInstance Tests
    // ==========================================================================

    #[test]
    fn styled_text_instance_size_matches_expected() {
        // position(2) + size(2) + uv, transform, origin, glyph_uv_bounds,
        // z_index and clip_rect (4 each) = 28 f32 = 112 bytes, + layer,
        // style, and page (u32 each) = 124 bytes.
        assert_eq!(std::mem::size_of::<StyledTextInstance>(), 124);
    }

    #[test]
    fn a_styled_instance_starts_untransformed_on_the_fill_layer_of_row_zero() {
        let instance = StyledTextInstance::new([0.0, 0.0], [10.0, 10.0], [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(instance.z_index, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(instance.transform, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(instance.glyph_uv_bounds, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(instance.clip_rect, NO_CLIP);
        assert_eq!(
            (instance.layer(), instance.style(), instance.page()),
            (GlyphLayer::Fill as u32, 0, 0)
        );
    }

    #[test]
    fn styled_text_instance_builders_chain() {
        let instance = StyledTextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0; 4])
            .z(1000.0)
            .skew(-0.2)
            .on_layer(GlyphLayer::Outline)
            .with_page(2);
        assert_eq!(instance.z_index(), 1000.0);
        assert_eq!(instance.transform()[0], -0.2);
        assert_eq!(instance.layer(), GlyphLayer::Outline as u32);
        assert_eq!(instance.page(), 2);
    }

    #[test]
    fn styled_text_instance_scaled_scales_its_quad_and_pivot_only() {
        let instance = StyledTextInstance::with_transform(
            [100.0, 200.0],
            [50.0, 50.0],
            [0.0; 4],
            [0.1, 0.2, 1.0, 1.0],
            [4.0, 6.0],
        )
        .z(500.0)
        .with_style(7)
        .with_page(3);
        let scaled = instance.scaled(2.0);

        assert_eq!(scaled.position(), [200.0, 400.0]);
        assert_eq!(scaled.size(), [100.0, 100.0]);
        assert_eq!(scaled.origin(), [8.0, 12.0]);
        assert_eq!(scaled.transform(), [0.1, 0.2, 1.0, 1.0]);
        assert_eq!(scaled.z_index(), 500.0); // NOT scaled
        assert_eq!(scaled.style(), 7);
        assert_eq!(scaled.page(), 3);
    }

    /// Both glyph instance types hand the shaders the same attributes: a
    /// rectangle over `position` and `size`, six more vectors, and the layer,
    /// style row, and atlas page as integers at the end.
    #[test]
    fn styled_and_sdf_layouts_declare_the_same_attributes() {
        for layout in [&StyledTextInstance::LAYOUT, &SdfTextInstance::LAYOUT] {
            let attributes: Vec<(u32, u64, wgpu::VertexFormat)> = layout
                .attributes
                .iter()
                .map(|a| (a.shader_location, a.offset, a.format))
                .collect();
            use wgpu::VertexFormat::{Float32x4, Uint32};
            assert_eq!(
                attributes,
                [
                    (2, 0, Float32x4),
                    (3, 16, Float32x4),
                    (4, 32, Float32x4),
                    (5, 48, Float32x4),
                    (6, 64, Float32x4),
                    (7, 80, Float32x4),
                    (8, 96, Float32x4),
                    (9, 112, Uint32),
                    (10, 116, Uint32),
                    (11, 120, Uint32),
                ]
            );
            assert_eq!(layout.array_stride, 124);
        }
        assert_eq!(std::mem::offset_of!(StyledTextInstance, z_index), 80);
        assert_eq!(std::mem::offset_of!(StyledTextInstance, layer), 112);
        assert_eq!(std::mem::offset_of!(StyledTextInstance, style), 116);
        assert_eq!(std::mem::offset_of!(StyledTextInstance, page), 120);
        assert_eq!(std::mem::offset_of!(SdfTextInstance, z_index), 80);
        assert_eq!(std::mem::offset_of!(SdfTextInstance, layer), 112);
        assert_eq!(std::mem::offset_of!(SdfTextInstance, style), 116);
        assert_eq!(std::mem::offset_of!(SdfTextInstance, page), 120);
    }

    // ==========================================================================
    // SdfTextInstance Tests
    // ==========================================================================

    #[test]
    fn sdf_text_instance_size_matches_expected() {
        // SdfTextInstance: StyledTextInstance's layout, field for field
        assert_eq!(std::mem::size_of::<SdfTextInstance>(), 124);
    }

    #[test]
    fn an_sdf_instance_starts_untransformed_on_the_fill_layer_of_row_zero() {
        let instance = SdfTextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0; 4], 2.0);
        assert_eq!(instance.z_index, [0.0, 0.0, 0.0, 0.0]);
        assert_eq!(instance.origin, [0.0, 0.0, 2.0, 0.0]);
        assert_eq!(
            (instance.layer(), instance.style(), instance.page()),
            (GlyphLayer::Fill as u32, 0, 0)
        );
    }

    #[test]
    fn sdf_text_instance_builders_chain() {
        let instance = SdfTextInstance::new([0.0, 0.0], [10.0, 10.0], [0.0; 4], 2.0)
            .z(1000.0)
            .skew(-0.2)
            .with_page(1);
        assert_eq!(instance.z_index(), 1000.0);
        assert_eq!(instance.transform()[0], -0.2); // skew
        assert_eq!(instance.page(), 1);
    }

    #[test]
    fn sdf_text_instance_scaled_scales_its_quad_pivot_and_field_span() {
        let instance = SdfTextInstance::with_transform(
            [100.0, 200.0],
            [50.0, 50.0],
            [0.0; 4],
            4.0,
            [0.0, 0.0, 1.0, 1.0],
            [3.0, 5.0],
        )
        .z(500.0)
        .with_style(3)
        .with_page(1);
        let scaled = instance.scaled(2.0);

        assert_eq!(scaled.position(), [200.0, 400.0]);
        assert_eq!(scaled.size(), [100.0, 100.0]);
        assert_eq!(scaled.origin(), [6.0, 10.0]);
        assert_eq!(scaled.screen_px_range(), 8.0);
        assert_eq!(scaled.z_index(), 500.0); // NOT scaled
        assert_eq!(scaled.style(), 3);
        assert_eq!(scaled.page(), 1);
    }

    // ==========================================================================
    // RenderLayer Tests
    // ==========================================================================

    #[test]
    fn render_layer_default_is_background() {
        assert_eq!(RenderLayer::default(), RenderLayer::Background);
    }

    #[test]
    fn render_layer_repr_values() {
        assert_eq!(RenderLayer::Background as u8, 0);
        assert_eq!(RenderLayer::Foreground as u8, 1);
        assert_eq!(RenderLayer::Overlay as u8, 2);
    }

    #[test]
    fn quad_instance_default_layer_is_background() {
        let instance = QuadInstance::new();
        assert_eq!(instance.render_layer(), RenderLayer::Background);
    }

    #[test]
    fn quad_instance_layer_builder() {
        let instance = QuadInstance::new().layer(RenderLayer::Foreground);
        assert_eq!(instance.render_layer(), RenderLayer::Foreground);

        let instance = QuadInstance::new().layer(RenderLayer::Overlay);
        assert_eq!(instance.render_layer(), RenderLayer::Overlay);

        let instance = QuadInstance::new().layer(RenderLayer::Background);
        assert_eq!(instance.render_layer(), RenderLayer::Background);
    }

    #[test]
    fn quad_instance_layer_in_builder_chain() {
        let instance = QuadInstance::new()
            .at(100.0, 200.0)
            .size(50.0, 50.0)
            .layer(RenderLayer::Overlay)
            .color(Color::WHITE);

        assert_eq!(instance.render_layer(), RenderLayer::Overlay);
        assert_eq!(instance.position[0], 100.0);
        assert_eq!(instance.size[0], 50.0);
    }

    #[test]
    fn quad_instance_needs_backdrop_sets_foreground_layer() {
        let instance = QuadInstance::new().needs_backdrop();
        assert!(instance.has_backdrop());
        assert_eq!(instance.render_layer(), RenderLayer::Foreground);
    }

    #[test]
    fn quad_instance_layer_does_not_affect_other_flags() {
        // Set shape type first, then layer - shape type should be preserved
        let instance = QuadInstance::new()
            .with_shape_type(2) // Polygon
            .with_vertex_count(6)
            .layer(RenderLayer::Overlay);

        assert_eq!(instance.shape_type(), 2);
        assert_eq!(instance.vertex_count(), 6);
        assert_eq!(instance.render_layer(), RenderLayer::Overlay);
    }

    #[test]
    fn quad_instance_layer_does_not_affect_backdrop_flag() {
        // Set layer first, then backdrop - backdrop flag should be set
        let instance = QuadInstance::new()
            .layer(RenderLayer::Background) // Will be overridden
            .needs_backdrop();

        assert!(instance.has_backdrop());
        // needs_backdrop sets Foreground layer
        assert_eq!(instance.render_layer(), RenderLayer::Foreground);
    }

    #[test]
    fn quad_instance_layer_flags_use_correct_bits() {
        // Verify layer is stored in bits 9-10
        let bg = QuadInstance::new().layer(RenderLayer::Background);
        let fg = QuadInstance::new().layer(RenderLayer::Foreground);
        let overlay = QuadInstance::new().layer(RenderLayer::Overlay);

        // Background = 0b00 << 9 = 0
        assert_eq!(bg.flags & QuadInstance::FLAG_LAYER_MASK, 0);
        // Foreground = 0b01 << 9 = 512
        assert_eq!(fg.flags & QuadInstance::FLAG_LAYER_MASK, 1 << 9);
        // Overlay = 0b10 << 9 = 1024
        assert_eq!(overlay.flags & QuadInstance::FLAG_LAYER_MASK, 2 << 9);
    }

    #[test]
    fn quad_instance_scaled_preserves_layer() {
        let instance = QuadInstance::new()
            .at(100.0, 200.0)
            .size(50.0, 50.0)
            .layer(RenderLayer::Overlay);
        let scaled = instance.scaled(2.0);

        assert_eq!(scaled.render_layer(), RenderLayer::Overlay);
    }

    // ==========================================================================
    // RenderLayer Z-Offset Tests
    // ==========================================================================

    #[test]
    fn render_layer_base_offsets() {
        assert_eq!(RenderLayer::Background.base_offset(), 0.0);
        assert_eq!(RenderLayer::Foreground.base_offset(), 50.0);
        assert_eq!(RenderLayer::Overlay.base_offset(), 100.0);
    }

    #[test]
    fn render_layer_z_thresholds() {
        assert_eq!(RenderLayer::Background.z_threshold(), 0.0);
        assert_eq!(RenderLayer::Foreground.z_threshold(), 25.0);
        assert_eq!(RenderLayer::Overlay.z_threshold(), 75.0);
    }

    #[test]
    fn render_layer_thresholds_between_offsets() {
        // Thresholds should be between adjacent layer offsets
        let bg_offset = RenderLayer::Background.base_offset();
        let fg_offset = RenderLayer::Foreground.base_offset();
        let overlay_offset = RenderLayer::Overlay.base_offset();

        let fg_threshold = RenderLayer::Foreground.z_threshold();
        let overlay_threshold = RenderLayer::Overlay.z_threshold();

        // Foreground threshold between background and foreground offsets
        assert!(fg_threshold > bg_offset);
        assert!(fg_threshold < fg_offset);

        // Overlay threshold between foreground and overlay offsets
        assert!(overlay_threshold > fg_offset);
        assert!(overlay_threshold < overlay_offset);
    }

    #[test]
    fn render_layer_offsets_ascending() {
        // Ensure layers have ascending offsets
        assert!(RenderLayer::Background.base_offset() < RenderLayer::Foreground.base_offset());
        assert!(RenderLayer::Foreground.base_offset() < RenderLayer::Overlay.base_offset());
    }
}
