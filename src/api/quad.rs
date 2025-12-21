//! User-facing Quad type for direct GPU rendering.
//!
//! `Quad` is the ergonomic API for rendering styled shapes directly, bypassing
//! the View/Layout system. It wraps a [`Style`] and adds world position and size.
//!
//! # Architecture
//!
//! ```text
//! View + Style (layout-aware)  ──┐
//!                                ├──► QuadInstance (GPU data)
//! Quad (direct rendering)     ───┘
//! ```
//!
//! - **View/Style path**: For apps using Taffy layout. Style uses `Dimension` for sizes.
//! - **Quad path**: For direct GPU rendering (game engines, compositors). Uses pixel coordinates.
//!
//! # Example
//!
//! ```ignore
//! use lumina::{Quad, Color};
//!
//! // Simple card with shadow and border
//! let card = Quad::new()
//!     .at(100.0, 100.0)
//!     .size(200.0, 150.0)
//!     .background(Color::WHITE)
//!     .corner_radius(12.0)
//!     .shadow(16.0, Color::new(0.0, 0.0, 0.0, 0.3), [4.0, 6.0])
//!     .border(2.0, Color::new(0.5, 0.5, 0.5, 0.8));
//!
//! // Using an existing style
//! let panel_style = Style::new()
//!     .background(Color::BLUE)
//!     .corner_radius(8.0)
//!     .shadow(10.0, Color::BLACK.with_alpha(0.5), [0.0, 4.0]);
//!
//! let panel = Quad::new()
//!     .at(50.0, 200.0)
//!     .size(300.0, 100.0)
//!     .with_style(panel_style);
//! ```
//!
//! # Design
//!
//! Quad wraps Style rather than duplicating its fields. This follows the same
//! pattern as Renderer wrapping Compositor - no duplication, single source of truth.

use crate::api::style::Style;
use crate::api::Color;

/// A positioned, sized shape with visual styling for direct GPU rendering.
///
/// `Quad` provides fluent builder methods that delegate to [`Style`] for all
/// visual properties. It adds world-space positioning that Style doesn't have
/// (Style uses layout-relative `Dimension` instead).
///
/// Use `Quad` when you're rendering directly to the GPU without the View/Layout
/// system (game engine overlays, custom compositors, performance-critical rendering).
#[derive(Debug, Clone)]
pub struct Quad {
    /// Position [x, y, z] in logical pixels.
    /// z is used for depth ordering (higher values render on top).
    pub position: [f32; 3],

    /// Size [width, height] in logical pixels.
    pub size: [f32; 2],

    /// Visual styling (background, border, shadow, effects, etc.).
    pub style: Style,
}

impl Default for Quad {
    fn default() -> Self {
        Self::new()
    }
}

impl Quad {
    /// Creates a new Quad with default values.
    ///
    /// Default: 100x100 at origin, transparent (uses Style defaults).
    pub fn new() -> Self {
        Self {
            position: [0.0, 0.0, 0.0],
            size: [100.0, 100.0],
            style: Style::new(),
        }
    }

    // =========================================================================
    // Geometry (Quad's unique responsibility)
    // =========================================================================

    /// Sets the 2D position (top-left corner) in pixels.
    #[inline]
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.position[0] = x;
        self.position[1] = y;
        self
    }

    /// Sets the 3D position in pixels.
    #[inline]
    pub fn at_3d(mut self, x: f32, y: f32, z: f32) -> Self {
        self.position = [x, y, z];
        self
    }

    /// Sets the z-index for depth ordering.
    #[inline]
    pub fn z(mut self, z: f32) -> Self {
        self.position[2] = z;
        self
    }

    /// Sets the size in pixels.
    #[inline]
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = [width, height];
        self
    }

    // =========================================================================
    // Style (delegates to self.style)
    // =========================================================================

    /// Sets the entire style at once.
    ///
    /// Use this when you have a pre-configured Style to apply.
    #[inline]
    pub fn with_style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Sets the background color.
    #[inline]
    pub fn background(mut self, color: Color) -> Self {
        self.style = self.style.background(color);
        self
    }

    /// Alias for `background()` for convenience.
    #[inline]
    pub fn color(mut self, color: Color) -> Self {
        self.style = self.style.background(color);
        self
    }

    /// Sets uniform corner radius for all corners.
    #[inline]
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.style = self.style.corner_radius(radius);
        self
    }

    /// Sets individual corner radii [top-left, top-right, bottom-right, bottom-left].
    #[inline]
    pub fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.style = self.style.corner_radii(radii);
        self
    }

    /// Adds a drop shadow.
    ///
    /// # Arguments
    /// * `softness` - Shadow blur radius in pixels
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow offset [x, y] in pixels
    #[inline]
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.style = self.style.shadow(softness, color, offset);
        self
    }

    /// Adds a border/stroke.
    ///
    /// # Arguments
    /// * `width` - Border thickness in pixels
    /// * `color` - Border color
    #[inline]
    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border(width, color);
        self
    }

    /// Sets horizontal skew/shear for slanted geometry.
    ///
    /// Positive values slant right, negative values slant left.
    #[inline]
    pub fn skew(mut self, skew_x: f32) -> Self {
        self.style = self.style.skew(skew_x);
        self
    }

    /// Sets SDF distortion for wobbly/organic edges.
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.style = self.style.distortion(strength);
        self
    }

    /// Sets rotation angle in radians.
    #[inline]
    pub fn rotate(mut self, radians: f32) -> Self {
        self.style = self.style.rotate(radians);
        self
    }

    /// Sets rotation angle in degrees.
    #[inline]
    pub fn rotate_degrees(mut self, degrees: f32) -> Self {
        self.style = self.style.rotate_degrees(degrees);
        self
    }

    /// Sets a linear gradient background.
    #[inline]
    pub fn gradient(mut self, start: Color, end: Color) -> Self {
        self.style = self.style.gradient(start, end);
        self
    }

    /// Sets the gradient angle in degrees.
    #[inline]
    pub fn gradient_angle_degrees(mut self, degrees: f32) -> Self {
        self.style = self.style.gradient_angle_degrees(degrees);
        self
    }

    /// Enables backdrop blur effect.
    #[inline]
    pub fn backdrop(mut self, blur: f32) -> Self {
        self.style = self.style.backdrop(blur);
        self
    }

    /// Sets the z-index via style (alias for `z()`).
    #[inline]
    pub fn z_index(mut self, z: f32) -> Self {
        self.style = self.style.z_index(z);
        // Also update position.z for consistency
        self.position[2] = z;
        self
    }

    /// Sets the transform origin as normalized coordinates.
    #[inline]
    pub fn transform_origin(mut self, x: f32, y: f32) -> Self {
        self.style = self.style.transform_origin(x, y);
        self
    }

    /// Sets an explicit material ID (bypasses automatic material registration).
    #[inline]
    pub fn material(mut self, id: u32) -> Self {
        self.style.material_id = id;
        self
    }

    /// Sets 3D rotation from a Rotation3D value.
    #[inline]
    pub fn rotation_3d(mut self, rotation: crate::api::Rotation3D) -> Self {
        self.style.rotation_3d = rotation;
        self
    }

    /// Sets 2D rotation angle in radians.
    /// Alias for `rotate()` for compatibility with QuadInstance API.
    #[inline]
    pub fn rotation(mut self, radians: f32) -> Self {
        self.style.rotation = radians;
        self
    }

    /// Applies a texture overlay with the specified blend factor.
    ///
    /// - `texture_id`: The texture ID (from compositor/texture manager registration)
    /// - `mix`: Blend factor (0.0 = pure color, 1.0 = pure texture)
    #[inline]
    pub fn with_texture(mut self, texture_id: crate::api::style::TextureId, mix: f32) -> Self {
        self.style = self.style.texture(texture_id, mix);
        self
    }

    /// Sets texture tiling scale.
    ///
    /// Values > 1.0 tile the texture, values < 1.0 stretch it.
    #[inline]
    pub fn with_texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.style = self.style.texture_scale(scale_x, scale_y);
        self
    }

    // =========================================================================
    // Queries
    // =========================================================================

    /// Returns true if this quad has any effects that require a material.
    #[inline]
    pub fn has_effects(&self) -> bool {
        self.style.shadow_softness > 0.0
            || self.style.border_width > 0.0
            || self.style.skew_x != 0.0
            || self.style.distortion != 0.0
            || self.style.gradient_enabled
    }

    /// Returns true if this quad needs backdrop blur processing.
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        self.style.backdrop
    }

    /// Returns the bounding rectangle [x, y, width, height].
    #[inline]
    pub fn bounds(&self) -> [f32; 4] {
        [self.position[0], self.position[1], self.size[0], self.size[1]]
    }

    /// Converts this Quad to a QuadInstance for GPU rendering.
    ///
    /// This maps all Style properties to the appropriate QuadInstance fields.
    /// Effects (shadow, border, gradient) require a material_id to be set on
    /// the Style - the Compositor handles material caching.
    pub fn to_instance(&self) -> crate::backend::buffers::QuadInstance {
        use crate::api::Rotation3D;
        use crate::backend::buffers::QuadInstance;

        // Convert rotation: prefer 3D rotation, fall back to 2D
        let rotation = match self.style.rotation_3d {
            Rotation3D::None => {
                // 2D rotation around Z axis
                let half = self.style.rotation * 0.5;
                [0.0, 0.0, half.sin(), half.cos()]
            }
            ref r => r.to_quaternion(),
        };

        // Build flags
        let mut flags = 0u32;
        if self.style.backdrop {
            flags |= QuadInstance::FLAG_NEEDS_BACKDROP;
        }

        QuadInstance {
            position: self.position,
            size: self.size,
            rotation,
            scale: self.style.scale_3d,
            transform_origin: [
                self.style.transform_origin[0],
                self.style.transform_origin[1],
                self.style.transform_origin_z,
            ],
            color: self.style.background,
            radii: self.style.corner_radii,
            material_id: self.style.material_id,
            flags,
            _reserved: [0; 2],
        }
    }
}

impl From<Quad> for crate::backend::buffers::QuadInstance {
    fn from(quad: Quad) -> Self {
        quad.to_instance()
    }
}

impl From<&Quad> for crate::backend::buffers::QuadInstance {
    fn from(quad: &Quad) -> Self {
        quad.to_instance()
    }
}

// =========================================================================
// Compositor Integration
// =========================================================================

impl Quad {
    /// Converts Style effect fields to a Material.
    ///
    /// This creates a Material that mirrors the effect settings from Style
    /// (shadow, border, skew, distortion, gradient). Returns the default
    /// material (id 0) if no effects are enabled.
    pub fn to_material(&self) -> crate::backend::materials::QuadMaterial {
        use crate::Material;

        // Start with default material
        let mut mat = Material::new();

        // Add shadow if enabled
        if self.style.shadow_softness > 0.0 {
            mat = mat.shadow(
                self.style.shadow_softness,
                self.style.shadow_color,
                self.style.shadow_offset,
            );
        }

        // Add border if enabled
        if self.style.border_width > 0.0 {
            mat = mat.border(self.style.border_width, self.style.border_color);
        }

        // Add skew if non-zero
        if self.style.skew_x != 0.0 {
            mat = mat.skew(self.style.skew_x, 0.0);
        }

        // Add distortion if non-zero
        if self.style.distortion != 0.0 {
            mat = mat.distortion(self.style.distortion);
        }

        // Add gradient if enabled
        if self.style.gradient_enabled {
            mat = mat.gradient(
                self.style.gradient_start,
                self.style.gradient_end,
                self.style.gradient_angle.to_degrees(),
            );
        }

        mat.build()
    }

    /// Converts this Quad to a QuadInstance, automatically registering
    /// any effects as a material with the compositor.
    ///
    /// This is the recommended method for converting Quads when using effects
    /// like shadows, borders, gradients, skew, or distortion. It handles
    /// material deduplication automatically.
    ///
    /// # Arguments
    /// * `compositor` - The compositor to register materials with
    ///
    /// # Example
    /// ```ignore
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .shadow(10.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
    ///     .border(2.0, Color::WHITE);
    ///
    /// // Material is automatically registered
    /// let instance = quad.to_instance_with(&mut compositor);
    /// ```
    pub fn to_instance_with(
        &self,
        compositor: &mut crate::compositor::Compositor,
    ) -> crate::backend::buffers::QuadInstance {
        use crate::api::Rotation3D;
        use crate::backend::buffers::QuadInstance;

        // Determine material_id: use existing if set, otherwise register from effects
        let material_id = if self.style.material_id != 0 {
            // User explicitly set a material_id
            self.style.material_id
        } else if self.has_effects() {
            // Auto-register material from effects
            if let Some(cache) = compositor.materials_mut() {
                cache.get_or_insert(self.to_material())
            } else {
                0 // Compositor doesn't support materials
            }
        } else {
            0 // No effects, use default material
        };

        // Convert rotation
        let rotation = match self.style.rotation_3d {
            Rotation3D::None => {
                let half = self.style.rotation * 0.5;
                [0.0, 0.0, half.sin(), half.cos()]
            }
            ref r => r.to_quaternion(),
        };

        // Build flags
        let mut flags = 0u32;
        if self.style.backdrop {
            flags |= QuadInstance::FLAG_NEEDS_BACKDROP;
        }

        QuadInstance {
            position: self.position,
            size: self.size,
            rotation,
            scale: self.style.scale_3d,
            transform_origin: [
                self.style.transform_origin[0],
                self.style.transform_origin[1],
                self.style.transform_origin_z,
            ],
            color: self.style.background,
            radii: self.style.corner_radii,
            material_id,
            flags,
            _reserved: [0; 2],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quad_builder() {
        let quad = Quad::new()
            .at(100.0, 200.0)
            .size(300.0, 150.0)
            .color(Color::new(1.0, 0.0, 0.0, 1.0))
            .corner_radius(12.0)
            .shadow(10.0, Color::new(0.0, 0.0, 0.0, 0.5), [4.0, 4.0])
            .border(2.0, Color::WHITE);

        assert_eq!(quad.position, [100.0, 200.0, 0.0]);
        assert_eq!(quad.size, [300.0, 150.0]);
        assert_eq!(quad.style.corner_radii, [12.0; 4]);
        assert!(quad.style.shadow_softness > 0.0);
        assert!(quad.style.border_width > 0.0);
        assert!(quad.has_effects());
    }

    #[test]
    fn test_quad_no_effects() {
        let quad = Quad::new()
            .at(0.0, 0.0)
            .size(100.0, 100.0)
            .color(Color::WHITE);

        assert!(!quad.has_effects());
    }

    #[test]
    fn test_quad_with_style() {
        let style = Style::new()
            .background(Color::BLUE)
            .corner_radius(8.0)
            .shadow(20.0, Color::BLACK, [0.0, 4.0]);

        let quad = Quad::new()
            .at(50.0, 50.0)
            .size(200.0, 100.0)
            .with_style(style);

        assert_eq!(quad.style.background, Color::BLUE);
        assert_eq!(quad.style.corner_radii, [8.0; 4]);
        assert!(quad.has_effects());
    }
}
