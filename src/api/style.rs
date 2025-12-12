//! Declarative styling for views.

use crate::api::Color;

/// Texture identifier for material system.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TextureId(pub u32);

impl TextureId {
    /// No texture (pure vector rendering).
    pub const NONE: Self = Self(0);
}

/// Style properties for a view.
///
/// Uses a builder pattern for ergonomic styling:
/// ```ignore
/// Style::new()
///     .background(Color::WHITE)
///     .corner_radius(8.0)
///     .padding(16.0)
///     .skew(0.2)
///     .grunge_texture(TextureId(1), 0.3)
/// ```
#[derive(Debug, Clone, Default)]
pub struct Style {
    /// Background color
    pub background: Color,
    /// Corner radii [top-left, top-right, bottom-right, bottom-left]
    pub corner_radii: [f32; 4],
    /// Border width in pixels
    pub border_width: f32,
    /// Border color
    pub border_color: Color,
    /// Shadow softness (blur radius)
    pub shadow_softness: f32,
    /// Shadow color
    pub shadow_color: Color,
    /// Shadow offset [x, y]
    pub shadow_offset: [f32; 2],
    /// Padding [top, right, bottom, left]
    pub padding: [f32; 4],
    /// Whether to apply glass effect (background blur)
    pub glass: bool,
    /// Glass blur amount
    pub glass_blur: f32,

    // === Transform Properties ===

    /// Horizontal skew/shear factor for slanted geometry.
    /// Positive values slant right, negative slant left.
    pub skew_x: f32,
    /// Rotation angle in radians around the center.
    pub rotation: f32,

    // === Material Properties ===

    /// Texture to blend with the background color.
    pub texture: TextureId,
    /// Blend factor between vector color and texture (0.0 = pure color, 1.0 = pure texture).
    pub texture_mix: f32,
    /// Texture tiling scale [x, y]. Default is [1.0, 1.0].
    pub texture_scale: [f32; 2],

    // === Distortion Properties ===

    /// SDF distortion strength for wobbly/hand-painted edges.
    /// 0.0 = crisp edges, higher values = more organic wobble.
    pub distortion: f32,
}

impl Style {
    /// Creates a new empty style.
    #[inline]
    pub const fn new() -> Self {
        Self {
            background: Color::TRANSPARENT,
            corner_radii: [0.0; 4],
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
            shadow_softness: 0.0,
            shadow_color: Color::TRANSPARENT,
            shadow_offset: [0.0, 0.0],
            padding: [0.0; 4],
            glass: false,
            glass_blur: 0.0,
            // Transform defaults
            skew_x: 0.0,
            rotation: 0.0,
            // Material defaults
            texture: TextureId::NONE,
            texture_mix: 0.0,
            texture_scale: [1.0, 1.0],
            // Distortion default
            distortion: 0.0,
        }
    }

    /// Sets the background color.
    #[inline]
    pub const fn background(mut self, color: Color) -> Self {
        self.background = color;
        self
    }

    /// Sets uniform corner radius for all corners.
    #[inline]
    pub const fn corner_radius(mut self, radius: f32) -> Self {
        self.corner_radii = [radius; 4];
        self
    }

    /// Sets individual corner radii.
    #[inline]
    pub const fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.corner_radii = radii;
        self
    }

    /// Sets the border.
    #[inline]
    pub const fn border(mut self, width: f32, color: Color) -> Self {
        self.border_width = width;
        self.border_color = color;
        self
    }

    /// Sets the drop shadow.
    #[inline]
    pub const fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadow_softness = softness;
        self.shadow_color = color;
        self.shadow_offset = offset;
        self
    }

    /// Sets uniform padding on all sides.
    #[inline]
    pub const fn padding(mut self, p: f32) -> Self {
        self.padding = [p; 4];
        self
    }

    /// Sets individual padding values [top, right, bottom, left].
    #[inline]
    pub const fn padding_trbl(mut self, padding: [f32; 4]) -> Self {
        self.padding = padding;
        self
    }

    /// Enables glass effect with the specified blur amount.
    #[inline]
    pub const fn glass(mut self, blur: f32) -> Self {
        self.glass = true;
        self.glass_blur = blur;
        self
    }

    // === Transform Builders ===

    /// Sets horizontal skew/shear for slanted geometry.
    ///
    /// Positive values slant the shape to the right, negative to the left.
    /// A value of 0.3 creates a noticeable slant effect.
    #[inline]
    pub const fn skew(mut self, skew_x: f32) -> Self {
        self.skew_x = skew_x;
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub const fn rotate(mut self, radians: f32) -> Self {
        self.rotation = radians;
        self
    }

    /// Sets rotation angle in degrees.
    #[inline]
    pub fn rotate_degrees(mut self, degrees: f32) -> Self {
        self.rotation = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets both skew and rotation for complex transforms.
    #[inline]
    pub const fn transform(mut self, skew_x: f32, rotation: f32) -> Self {
        self.skew_x = skew_x;
        self.rotation = rotation;
        self
    }

    // === Material Builders ===

    /// Applies a texture overlay with the specified blend factor.
    ///
    /// - `texture`: The texture to apply
    /// - `mix`: Blend factor (0.0 = pure color, 1.0 = pure texture)
    #[inline]
    pub const fn texture(mut self, texture: TextureId, mix: f32) -> Self {
        self.texture = texture;
        self.texture_mix = mix;
        self
    }

    /// Applies a grunge/overlay texture with partial opacity.
    ///
    /// This is optimized for textures with alpha channels that act as masks.
    /// The texture's alpha modulates the final opacity for worn/damaged effects.
    #[inline]
    pub const fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        self.texture = texture;
        self.texture_mix = intensity;
        self
    }

    /// Sets texture tiling scale.
    ///
    /// Values > 1.0 tile the texture, values < 1.0 stretch it.
    #[inline]
    pub const fn texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.texture_scale = [scale_x, scale_y];
        self
    }

    /// Sets uniform texture tiling scale.
    #[inline]
    pub const fn texture_tile(mut self, scale: f32) -> Self {
        self.texture_scale = [scale, scale];
        self
    }

    // === Distortion Builders ===

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// - 0.0: Crisp, mathematically perfect edges
    /// - 0.5-2.0: Subtle organic wobble
    /// - 3.0+: Pronounced hand-drawn effect
    #[inline]
    pub const fn distortion(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }

    /// Alias for distortion - creates hand-painted edge effect.
    #[inline]
    pub const fn wobbly_edges(mut self, strength: f32) -> Self {
        self.distortion = strength;
        self
    }
}
