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
//!     .shadow(16.0, Color::linear(0.0, 0.0, 0.0, 0.3), [4.0, 6.0])
//!     .border(2.0, Color::linear(0.5, 0.5, 0.5, 0.8));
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

use crate::api::Color;
use crate::api::style::Style;

/// How far an outline clone sits above its element in z: enough to paint over
/// later siblings at the element's z (a focused row's ring crossing into the
/// next row), below the next integer z-index step.
pub const OUTLINE_Z_LIFT: f32 = 0.001;

/// How far a per-edge border quad sits above the box it borders in z: above
/// the box's fill, below its outline.
pub const EDGE_BORDER_Z_LIFT: f32 = 0.0005;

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

    /// Render layer for compositing order.
    ///
    /// Controls when this quad renders relative to backdrop blur passes:
    /// - [`RenderLayer::Background`] — before backdrop blur (default)
    /// - [`RenderLayer::Foreground`] — after backdrop blur
    /// - [`RenderLayer::Overlay`] — always on top (inspector, tooltips, dropdowns)
    pub render_layer: crate::backend::buffers::RenderLayer,

    /// Perspective camera this quad is projected through, if an ancestor
    /// declared one ([`Style::perspective`](crate::Style::perspective)).
    ///
    /// Resolved paint-time data like `position` — not part of `style`,
    /// which holds the view's own declarations. `None` (the default)
    /// projects 3D rotations orthographically, as before.
    pub camera: Option<crate::api::PerspectiveCamera>,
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
            render_layer: crate::backend::buffers::RenderLayer::Background,
            camera: None,
        }
    }

    // =========================================================================
    // Query Methods
    // =========================================================================

    /// Returns true if this quad is fully opaque (blocks content behind it).
    ///
    /// Used by the compositor for automatic occlusion culling - quads behind
    /// opaque quads can be skipped entirely, improving performance.
    ///
    /// A quad is opaque when its style's fill has alpha >= 1.0 and its
    /// opacity is 1.0:
    /// - For solid fills: `background.a >= 1.0`
    /// - For gradients: both ends have `a >= 1.0`
    #[inline]
    pub fn is_opaque(&self) -> bool {
        self.style.is_opaque()
    }

    /// Returns the z-index (depth order) of this quad.
    ///
    /// Higher values render on top of lower values.
    #[inline]
    pub fn get_z_index(&self) -> f32 {
        self.position[2]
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

    /// Sets the render layer for compositing order.
    ///
    /// Controls when this quad renders relative to backdrop blur passes:
    /// - [`RenderLayer::Background`] — before backdrop blur (default)
    /// - [`RenderLayer::Foreground`] — after backdrop blur
    /// - [`RenderLayer::Overlay`] — always on top (inspector, tooltips, dropdowns)
    #[inline]
    pub fn layer(mut self, layer: crate::backend::buffers::RenderLayer) -> Self {
        self.render_layer = layer;
        self
    }

    /// Returns a new Quad with position offset applied.
    ///
    /// Useful for positioning sub-trees or overlays relative to a parent coordinate.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let offset_quad = quad.with_offset(100.0, 50.0);
    /// ```
    #[inline]
    pub fn with_offset(mut self, offset_x: f32, offset_y: f32) -> Self {
        self.position[0] += offset_x;
        self.position[1] += offset_y;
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
        self.style.set_corner_radii_px([radius; 4]);
        self
    }

    /// Sets individual corner radii [top-left, top-right, bottom-right, bottom-left].
    #[inline]
    pub fn corner_radii(mut self, radii: [f32; 4]) -> Self {
        self.style.set_corner_radii_px(radii);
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

    /// Adds a uniform border/stroke on all edges.
    ///
    /// # Arguments
    /// * `width` - Border thickness in pixels
    /// * `color` - Border color
    #[inline]
    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border(width, color);
        self
    }

    /// Adds a border on only the top edge.
    #[inline]
    pub fn border_top(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border_top(width, color);
        self
    }

    /// Adds a border on only the right edge.
    #[inline]
    pub fn border_right(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border_right(width, color);
        self
    }

    /// Adds a border on only the bottom edge.
    #[inline]
    pub fn border_bottom(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border_bottom(width, color);
        self
    }

    /// Adds a border on only the left edge.
    #[inline]
    pub fn border_left(mut self, width: f32, color: Color) -> Self {
        self.style = self.style.border_left(width, color);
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

    /// Sets an advanced gradient by ID.
    ///
    /// Use this with gradients registered via `compositor.gradients_mut().add()`.
    /// Advanced gradients support multi-stop colors, radial/conic types, and
    /// perceptual color interpolation (Oklab).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Register gradient once at startup
    /// let sunset_id = compositor.gradients_mut().unwrap().add(
    ///     Gradient::linear(90.0)
    ///         .stop(Color::hex(0xFF6B6B), 0.0)
    ///         .stop(Color::hex(0xFFE66D), 0.5)
    ///         .stop(Color::hex(0x4ECDC4), 1.0)
    ///         .in_oklab()
    ///         .build()
    /// );
    ///
    /// // Use in quads (gradient_id is stable across frames)
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 100.0)
    ///     .advanced_gradient(sunset_id);
    /// ```
    #[inline]
    pub fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        self.style = self.style.advanced_gradient(gradient_id);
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

    /// Sets an inline material for advanced optical effects.
    ///
    /// Delegates to [`Style::with_material()`]. The material is auto-registered
    /// with the compositor during quad conversion.
    #[inline]
    pub fn with_material(mut self, material: crate::Material) -> Self {
        self.style = self.style.with_material(material);
        self
    }

    /// Sets an explicit material ID (bypasses automatic material registration).
    #[inline]
    pub fn material(mut self, id: u32) -> Self {
        self.style.material_id = id;
        self
    }

    /// Sets the perspective camera this quad is projected through.
    ///
    /// The tree walk sets this automatically for quads under a container
    /// with [`Style::perspective`](crate::Style::perspective); use it
    /// directly when building quads by hand.
    pub fn camera(mut self, camera: crate::api::PerspectiveCamera) -> Self {
        self.camera = Some(camera);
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

    /// Shows a foreign texture — content another renderer draws, registered
    /// with [`TextureManager::register_foreign`](crate::TextureManager::register_foreign)
    /// — stretched to the quad's box.
    #[inline]
    pub fn foreign_texture(mut self, id: crate::api::ForeignTextureId) -> Self {
        self.style = self
            .style
            .texture(id.texture(), 1.0)
            .image_fit(crate::api::ImageFit::Fill);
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

    /// Sets how the texture maps to the quad's box: stretched, covering it,
    /// contained in it, or scaled down to fit. See [`ImageFit`](crate::api::ImageFit).
    ///
    /// The fit is resolved on the GPU from the quad's size and the bound
    /// texture's dimensions, so it holds for any texture without the caller
    /// knowing its size.
    #[inline]
    pub fn image_fit(mut self, fit: crate::api::ImageFit) -> Self {
        self.style = self.style.image_fit(fit);
        self
    }

    /// Sets the texture array layer index for use with [`TextureArray`].
    ///
    /// When using a texture array (multiple same-sized textures packed into layers),
    /// this specifies which layer to sample. All quads using the same TextureArray
    /// can be drawn in a single batch with a single bind group.
    ///
    /// # Arguments
    ///
    /// * `layer` - The layer index returned by [`TextureArray::add()`]
    /// * `mix` - Blend factor (0.0 = pure color, 1.0 = pure texture)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create array once
    /// let mut icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
    /// let sword = icons.add(&queue, &sword_pixels)?;
    /// let shield = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Use layers in quads
    /// let quads = vec![
    ///     Quad::new().at(0.0, 0.0).size(32.0, 32.0).with_texture_layer(sword, 1.0),
    ///     Quad::new().at(40.0, 0.0).size(32.0, 32.0).with_texture_layer(shield, 1.0),
    /// ];
    /// ```
    #[inline]
    pub fn with_texture_layer(mut self, layer: u32, mix: f32) -> Self {
        self.style = self.style.texture_layer(layer);
        self.style.texture_mix = mix;
        self
    }

    // =========================================================================
    // Queries
    // =========================================================================

    /// Returns true if this quad has any effects that require a material.
    #[inline]
    pub fn has_effects(&self) -> bool {
        !self.style.box_shadows.is_empty()
            || self.style.uniform_border().is_some_and(|(w, _)| w > 0.0)
            || self.style.skew_x != 0.0
            || self.style.distortion != 0.0
            || self.style.gradient_enabled
            || self.style.inline_gradient.is_some()
            || self.style.border_gradient.is_some()
            || (self.style.texture_mix > 0.0 && self.style.texture.0 > 0)
            || self.style.backdrop
    }

    /// Returns true if this quad needs backdrop blur processing.
    #[inline]
    pub fn needs_backdrop(&self) -> bool {
        self.style.backdrop
    }

    /// Returns the bounding rectangle [x, y, width, height].
    #[inline]
    pub fn bounds(&self) -> [f32; 4] {
        [
            self.position[0],
            self.position[1],
            self.size[0],
            self.size[1],
        ]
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
    pub fn to_material(&self) -> crate::Material {
        use crate::Material;

        // Start with default material
        let mut mat = Material::new();

        // Add box-shadows if any (interned into the shadow buffer by the cache).
        if !self.style.box_shadows.is_empty() {
            mat = mat.box_shadow(self.style.box_shadows.clone());
        }

        // Add border if uniform (per-edge borders are rendered as separate quads)
        if let Some((width, color)) = self.style.uniform_border()
            && width > 0.0
        {
            mat = mat.border(width, color);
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
            if self.style.advanced_gradient_id > 0 {
                // Advanced gradient from gradient buffer
                mat = mat.advanced_gradient(self.style.advanced_gradient_id);
            } else {
                // Simple 2-color gradient
                mat = mat.gradient(
                    self.style.gradient_start,
                    self.style.gradient_end,
                    self.style.gradient_angle.to_degrees(),
                );
            }
        }

        if self.style.shows_texture() {
            mat = mat
                .texture_scaled(
                    self.style.texture,
                    self.style.texture_mix,
                    self.style.texture_scale,
                )
                .texture_fit(self.style.image_fit);
            if self.style.texture_is_template {
                mat = mat.texture_template(true);
            }
            if self.style.texture_is_render_target {
                mat = mat.texture_render_target();
            }
        }

        // Add backdrop blur if enabled
        if self.style.backdrop {
            use crate::compositor::BackdropConfig;
            let mut config = BackdropConfig::default().blur_radius(self.style.backdrop_blur);
            if let Some(ramp) = self.style.backdrop_ramp {
                config = config.ramp(ramp);
            }
            mat = mat.backdrop_blur(config);
        }

        mat
    }

    /// Converts this Quad to a QuadInstance for GPU rendering.
    ///
    /// This method automatically registers materials (shadows, borders, gradients,
    /// textures, etc.) with the compositor. Material deduplication is handled
    /// automatically - identical materials share the same ID.
    ///
    /// # Arguments
    ///
    /// * `compositor` - The compositor to register materials and polygons with
    ///
    /// # Example
    ///
    /// ```ignore
    /// let quad = Quad::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .shadow(10.0, Color::BLACK.with_alpha(0.3), [4.0, 4.0])
    ///     .border(2.0, Color::WHITE);
    ///
    /// let instance = quad.to_instance(&mut compositor);
    /// ```
    pub fn to_instance(
        &self,
        compositor: &mut crate::compositor::Compositor,
    ) -> crate::backend::buffers::QuadInstance {
        use crate::api::Rotation3D;
        use crate::backend::buffers::QuadInstance;

        // Resolve inline gradient → gradient_id (auto-register with GradientBuffer).
        // A simple gradient with a non-default interpolation space is promoted to
        // an equivalent 2-stop definition here, since only the multi-stop sampler
        // interpolates in Oklab or gamma sRGB.
        let resolved_gradient_id = if let Some(ref gradient_def) = self.style.inline_gradient {
            compositor
                .gradients_mut()
                .map(|g| g.add(**gradient_def))
                .unwrap_or(0)
        } else if let Some(promoted) = self
            .style
            .promoted_simple_gradient(compositor.blend_space())
        {
            compositor
                .gradients_mut()
                .map(|g| g.add(promoted))
                .unwrap_or(0)
        } else {
            0
        };

        // The border annulus carries its own gradient, registered independently
        // of the fill's so a view can have both.
        let resolved_border_gradient_id = match self.style.border_gradient {
            Some(ref gradient_def) => compositor
                .gradients_mut()
                .map(|g| g.add(**gradient_def))
                .unwrap_or(0),
            None => 0,
        };

        // Determine material_id: priority order:
        // 1. inline_material (auto-registered from Style)
        // 2. material_id (pre-registered by user)
        // 3. has_effects() (auto-generated from Style properties)
        // 4. 0 (default material)
        let material_id = if let Some(ref mat) = self.style.inline_material {
            // Inline material from Style - auto-register, injecting resolved gradient
            let mut built = mat.clone();
            if resolved_gradient_id > 0 {
                built = built.advanced_gradient(resolved_gradient_id);
            }
            if resolved_border_gradient_id > 0 {
                built = built.border_gradient(resolved_border_gradient_id);
            }
            if let Some(cache) = compositor.materials_mut() {
                cache.get_or_insert(built)
            } else {
                0
            }
        } else if self.style.material_id != 0 {
            // User explicitly set a material_id
            self.style.material_id
        } else if self.has_effects() {
            // Auto-register material from effects, injecting resolved gradient_id
            let mut mat = self.to_material();
            if resolved_gradient_id > 0 {
                mat = mat.advanced_gradient(resolved_gradient_id);
            }
            if resolved_border_gradient_id > 0 {
                mat = mat.border_gradient(resolved_border_gradient_id);
            }
            if let Some(cache) = compositor.materials_mut() {
                cache.get_or_insert(mat)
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

        // Register polygon data if needed
        let polygon_id = if self.style.shape.needs_polygon_buffer() {
            if let Some(polygons) = compositor.polygons_mut() {
                use crate::backend::polygon_buffer::PolygonData;
                // unwrap_or(0) is unreachable: needs_polygon_buffer() and
                // from_shape()-is-Some cover the same variants (pinned by
                // needs_polygon_buffer_agrees_with_from_shape). Were that to
                // drift, a polygon shape would silently mask to slot 0.
                PolygonData::from_shape_with_stroke(&self.style.shape, &self.style.stroke_pattern)
                    .map(|data| polygons.add(data))
                    .unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };

        // Build flags: shape_type (bits 0-7), backdrop (bit 8), vertex_count (bits 16-23)
        let mut flags = self.style.shape.shape_type_id() as u32;

        // Backdrop flag: set when blur is requested OR when displacement needs
        // the composite pass (displacement runs in material.wgsl). An outline
        // clone shares its element's material but paints opaque band pixels
        // over the scene, so it takes the outline flag instead and never
        // registers a backdrop region of its own.
        let has_displacement = self
            .style
            .inline_material
            .as_ref()
            .is_some_and(|m| m.has_displacement());
        if self.style.outline_only {
            flags |= QuadInstance::FLAG_OUTLINE_ONLY;
        } else if self.style.backdrop || has_displacement {
            flags |= QuadInstance::FLAG_NEEDS_BACKDROP;
        }
        // Set vertex count for polygon shapes
        let vertex_count = self.style.shape.vertex_count();
        if vertex_count > 0 {
            flags |= (vertex_count as u32) << QuadInstance::FLAG_VERTEX_COUNT_SHIFT;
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
            // CSS border-radius overlap rule: this is the lowering chokepoint
            // every Style-derived quad passes through (fill, borders, outline,
            // backdrop, composite), so all of them see the same corner shape.
            radii: crate::math::normalize_corner_radii(
                self.style.corner_radii_px(),
                self.size[0],
                self.size[1],
            ),
            material_id,
            flags,
            texture_layer: self.style.texture_layer,
            polygon_id,
            exposure: self.style.exposure,
            opacity: self.style.opacity,
            clip_rect: [0.0, 0.0, 100_000.0, 100_000.0],
            perspective_distance: self.camera.map_or(0.0, |c| c.distance),
            vanishing_point: self.camera.map_or([0.0, 0.0], |c| c.vanishing_point),
            outline_color: self.style.outline_color,
            outline_width: self.style.outline_width,
            outline_offset: self.style.outline_offset,
        }
        .layer(self.render_layer)
    }

    /// The quad that paints this quad's outline, if it has a visible one.
    ///
    /// An outline is a band `outline_offset` outside the element's own SDF,
    /// so it follows every shape, transform and material the element has.
    /// The clone is this quad with [`Style::outline_only`] set and its z
    /// lifted by a hair, so the band paints above later siblings the way CSS
    /// paints outlines after the content of their stacking context. Emit it
    /// beside the element; whether the element itself paints anything is
    /// irrelevant, an outline on an invisible element is legal.
    pub fn outline_clone(&self) -> Option<Self> {
        if self.style.outline_width <= 0.0 || self.style.outline_color.a <= 0.0 {
            return None;
        }
        let mut clone = self.clone();
        clone.position[2] += OUTLINE_Z_LIFT;
        clone.style.outline_only = true;
        Some(clone)
    }

    /// Takes this quad's per-edge borders out of its style and returns the
    /// quads that draw them.
    ///
    /// Edges that agree are a uniform border, which the SDF shader draws as
    /// the material's annulus; they stay on the quad and nothing is returned.
    /// Edges that differ have no annulus, so each visible one becomes a flat
    /// rectangle `width × width_scale` thick along its side of the box, lifted
    /// [`EDGE_BORDER_Z_LIFT`] above it and carrying the quad's opacity, render
    /// layer and camera, so it fades and projects with the box it borders.
    ///
    /// Taking the edges is what makes this happen once. The scene takes them
    /// from every view's quad at its paint-time scale, and the compositor
    /// takes them again from each quad it converts, for quads built by hand;
    /// a quad the scene has already taken them from has none left to draw a
    /// second time.
    pub fn take_edge_borders(&mut self, width_scale: f32) -> Vec<Quad> {
        if !self.style.has_edge_borders() {
            return Vec::new();
        }
        let edges = [
            self.style.border_top.take(),
            self.style.border_right.take(),
            self.style.border_bottom.take(),
            self.style.border_left.take(),
        ];
        let [x, y, _] = self.position;
        let [w, h] = self.size;
        let z = self.position[2] + EDGE_BORDER_Z_LIFT;

        let mut quads = Vec::new();
        for (i, edge) in edges.into_iter().enumerate() {
            let Some((bw, bc)) = edge else { continue };
            if bw <= 0.0 || bc.a <= 0.0 {
                continue;
            }
            let bw = bw * width_scale;
            let (ex, ey, ew, eh) = match i {
                0 => (x, y, w, bw),
                1 => (x + w - bw, y, bw, h),
                2 => (x, y + h - bw, w, bw),
                _ => (x, y, bw, h),
            };
            quads.push(Quad {
                position: [ex, ey, z],
                size: [ew, eh],
                style: Style::new().background(bc).opacity(self.style.opacity),
                render_layer: self.render_layer,
                camera: self.camera,
            });
        }
        quads
    }
}

// =========================================================================
// Test Helpers
// =========================================================================

impl Quad {
    /// Converts this Quad to a QuadInstance for unit testing only.
    ///
    /// This bypasses material and polygon registration. It's used in unit tests
    /// that verify field mappings without needing a full compositor.
    ///
    /// **Not for production use** - always use `to_instance(&mut compositor)` in
    /// actual code to ensure materials and polygons are properly registered.
    #[cfg(test)]
    pub(crate) fn to_instance_for_test(&self) -> crate::backend::buffers::QuadInstance {
        use crate::api::Rotation3D;
        use crate::backend::buffers::QuadInstance;

        let rotation = match self.style.rotation_3d {
            Rotation3D::None => {
                let half = self.style.rotation * 0.5;
                [0.0, 0.0, half.sin(), half.cos()]
            }
            ref r => r.to_quaternion(),
        };

        let mut flags = self.style.shape.shape_type_id() as u32;
        let has_displacement = self
            .style
            .inline_material
            .as_ref()
            .is_some_and(|m| m.has_displacement());
        if self.style.outline_only {
            flags |= QuadInstance::FLAG_OUTLINE_ONLY;
        } else if self.style.backdrop || has_displacement {
            flags |= QuadInstance::FLAG_NEEDS_BACKDROP;
        }
        let vertex_count = self.style.shape.vertex_count();
        if vertex_count > 0 {
            flags |= (vertex_count as u32) << QuadInstance::FLAG_VERTEX_COUNT_SHIFT;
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
            // Keep in lockstep with to_instance: CSS border-radius overlap rule.
            radii: crate::math::normalize_corner_radii(
                self.style.corner_radii_px(),
                self.size[0],
                self.size[1],
            ),
            material_id: self.style.material_id,
            flags,
            texture_layer: self.style.texture_layer,
            polygon_id: 0,
            exposure: self.style.exposure,
            opacity: self.style.opacity,
            clip_rect: [0.0, 0.0, 100_000.0, 100_000.0],
            perspective_distance: self.camera.map_or(0.0, |c| c.distance),
            vanishing_point: self.camera.map_or([0.0, 0.0], |c| c.vanishing_point),
            outline_color: self.style.outline_color,
            outline_width: self.style.outline_width,
            outline_offset: self.style.outline_offset,
        }
        .layer(self.render_layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::Rotation3D;
    use crate::api::design::Radius;
    use crate::api::style::TextureId;

    // ==========================================================================
    // Basic Builder Tests
    // ==========================================================================

    #[test]
    fn test_quad_builder() {
        let quad = Quad::new()
            .at(100.0, 200.0)
            .size(300.0, 150.0)
            .color(Color::linear(1.0, 0.0, 0.0, 1.0))
            .corner_radius(12.0)
            .shadow(10.0, Color::linear(0.0, 0.0, 0.0, 0.5), [4.0, 4.0])
            .border(2.0, Color::WHITE);

        assert_eq!(quad.position, [100.0, 200.0, 0.0]);
        assert_eq!(quad.size, [300.0, 150.0]);
        assert_eq!(quad.style.corner_radii_px(), [12.0; 4]);
        assert!(!quad.style.box_shadows.is_empty());
        assert!(quad.style.has_visible_border());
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
            .corner_radius(Radius::Px(8.0))
            .shadow(20.0, Color::BLACK, [0.0, 4.0]);

        let quad = Quad::new()
            .at(50.0, 50.0)
            .size(200.0, 100.0)
            .with_style(style);

        assert_eq!(quad.style.background, Color::BLUE);
        assert_eq!(quad.style.corner_radii_px(), [8.0; 4]);
        assert!(quad.has_effects());
    }

    #[test]
    fn test_quad_default() {
        let quad = Quad::default();
        assert_eq!(quad.position, [0.0, 0.0, 0.0]);
        assert_eq!(quad.size, [100.0, 100.0]);
    }

    // ==========================================================================
    // Geometry Tests
    // ==========================================================================

    #[test]
    fn test_quad_at_3d() {
        let quad = Quad::new().at_3d(10.0, 20.0, 5.0);
        assert_eq!(quad.position, [10.0, 20.0, 5.0]);
    }

    #[test]
    fn test_quad_z() {
        let quad = Quad::new().at(10.0, 20.0).z(15.0);
        assert_eq!(quad.position, [10.0, 20.0, 15.0]);
    }

    #[test]
    fn test_quad_bounds() {
        let quad = Quad::new().at(50.0, 100.0).size(200.0, 150.0);
        assert_eq!(quad.bounds(), [50.0, 100.0, 200.0, 150.0]);
    }

    #[test]
    fn test_quad_with_offset() {
        let quad = Quad::new().at(100.0, 200.0).z(10.0);
        let offset = quad.with_offset(50.0, 25.0);
        assert_eq!(offset.position, [150.0, 225.0, 10.0]); // z unchanged
    }

    #[test]
    fn test_quad_with_offset_negative() {
        let quad = Quad::new().at(100.0, 200.0);
        let offset = quad.with_offset(-30.0, -50.0);
        assert_eq!(offset.position, [70.0, 150.0, 0.0]);
    }

    // ==========================================================================
    // Material Tests
    // ==========================================================================

    #[test]
    fn test_quad_material() {
        let quad = Quad::new().material(42);
        assert_eq!(quad.style.material_id, 42);
    }

    #[test]
    fn test_quad_material_in_to_instance() {
        let quad = Quad::new().material(7);
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.material_id, 7);
    }

    // ==========================================================================
    // Rotation Tests
    // ==========================================================================

    #[test]
    fn test_quad_rotation() {
        use std::f32::consts::PI;
        let quad = Quad::new().rotation(PI / 2.0);
        assert!((quad.style.rotation - PI / 2.0).abs() < 0.001);
    }

    #[test]
    fn test_quad_rotate() {
        use std::f32::consts::PI;
        let quad = Quad::new().rotate(PI / 4.0);
        assert!((quad.style.rotation - PI / 4.0).abs() < 0.001);
    }

    #[test]
    fn test_quad_rotate_degrees() {
        let quad = Quad::new().rotate_degrees(90.0);
        let expected = 90.0_f32.to_radians();
        assert!((quad.style.rotation - expected).abs() < 0.001);
    }

    #[test]
    fn test_quad_rotation_3d() {
        let rotation = Rotation3D::euler(0.5, 0.3, 0.1);
        let quad = Quad::new().rotation_3d(rotation);
        assert!(matches!(quad.style.rotation_3d, Rotation3D::Euler { .. }));
    }

    #[test]
    fn test_quad_rotation_3d_in_to_instance() {
        // Euler angles are in degrees
        let rotation = Rotation3D::euler(0.0, 0.0, 90.0);
        let quad = Quad::new().rotation_3d(rotation);
        let instance = quad.to_instance_for_test();
        // Should produce a quaternion representing Z rotation
        // For 90 degrees around Z: [0, 0, sin(45°), cos(45°)]
        let half_angle = std::f32::consts::PI / 4.0;
        assert!((instance.rotation[2] - half_angle.sin()).abs() < 0.01);
        assert!((instance.rotation[3] - half_angle.cos()).abs() < 0.01);
    }

    #[test]
    fn test_quad_camera_packs_into_instance() {
        use crate::api::PerspectiveCamera;

        let quad = Quad::new().camera(PerspectiveCamera {
            distance: 800.0,
            vanishing_point: [32.0, 400.0],
        });
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.perspective_distance, 800.0);
        assert_eq!(instance.vanishing_point, [32.0, 400.0]);
    }

    #[test]
    fn test_quad_without_camera_packs_orthographic() {
        let instance = Quad::new().to_instance_for_test();
        assert_eq!(instance.perspective_distance, 0.0);
        assert_eq!(instance.vanishing_point, [0.0, 0.0]);
    }

    #[test]
    fn test_quad_2d_rotation_fallback_in_to_instance() {
        use std::f32::consts::PI;
        let quad = Quad::new().rotate(PI / 4.0); // 45 degrees
        let instance = quad.to_instance_for_test();
        // 2D rotation should be encoded as Z rotation in quaternion
        let half_angle = PI / 8.0;
        assert!((instance.rotation[2] - half_angle.sin()).abs() < 0.01);
        assert!((instance.rotation[3] - half_angle.cos()).abs() < 0.01);
    }

    // ==========================================================================
    // Texture Tests
    // ==========================================================================

    #[test]
    fn test_quad_with_texture() {
        let tex_id = TextureId(5);
        let quad = Quad::new().with_texture(tex_id, 0.75);
        assert_eq!(quad.style.texture, tex_id);
        assert!((quad.style.texture_mix - 0.75).abs() < 0.001);
    }

    #[test]
    fn test_quad_with_texture_scale() {
        let quad = Quad::new().with_texture_scale(2.0, 3.0);
        assert_eq!(quad.style.texture_scale, [2.0, 3.0]);
    }

    #[test]
    fn a_quads_image_fit_reaches_its_material() {
        use crate::api::ImageFit;

        for fit in [
            ImageFit::Fill,
            ImageFit::Cover,
            ImageFit::Contain,
            ImageFit::ScaleDown,
        ] {
            let quad = Quad::new().with_texture(TextureId(1), 1.0).image_fit(fit);
            let material = quad.to_material().build().expect("material");
            assert_eq!(material.image_fit, fit.material_code(), "{fit:?}");
        }
    }

    #[test]
    fn test_quad_texture_full_chain() {
        let tex_id = TextureId(1);
        let quad = Quad::new()
            .with_texture(tex_id, 1.0)
            .with_texture_scale(4.0, 4.0);
        assert_eq!(quad.style.texture, tex_id);
        assert!((quad.style.texture_mix - 1.0).abs() < 0.001);
        assert_eq!(quad.style.texture_scale, [4.0, 4.0]);
    }

    // ==========================================================================
    // Texture Layer Tests (TextureArray support)
    // ==========================================================================

    #[test]
    fn test_quad_with_texture_layer() {
        let quad = Quad::new().with_texture_layer(5, 0.8);
        assert_eq!(quad.style.texture_layer, 5);
        assert!((quad.style.texture_mix - 0.8).abs() < 0.001);
    }

    #[test]
    fn test_quad_texture_layer_zero() {
        // Layer 0 is valid (first layer in array)
        let quad = Quad::new().with_texture_layer(0, 1.0);
        assert_eq!(quad.style.texture_layer, 0);
    }

    #[test]
    fn test_quad_texture_layer_high_index() {
        // High layer indices should work (up to u32::MAX)
        let quad = Quad::new().with_texture_layer(255, 1.0);
        assert_eq!(quad.style.texture_layer, 255);
    }

    #[test]
    fn test_quad_texture_layer_to_instance() {
        let quad = Quad::new().with_texture_layer(42, 0.9);
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.texture_layer, 42);
    }

    #[test]
    fn test_quad_texture_layer_default_zero() {
        // Without setting texture_layer, it defaults to 0
        let quad = Quad::new();
        assert_eq!(quad.style.texture_layer, 0);
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.texture_layer, 0);
    }

    #[test]
    fn test_quad_texture_layer_with_other_texture_props() {
        // texture_layer should work alongside texture and texture_scale
        let tex_id = TextureId(10);
        let quad = Quad::new()
            .with_texture(tex_id, 0.5)
            .with_texture_layer(3, 0.75)
            .with_texture_scale(2.0, 2.0);

        assert_eq!(quad.style.texture, tex_id);
        assert_eq!(quad.style.texture_layer, 3);
        assert!((quad.style.texture_mix - 0.75).abs() < 0.001); // Last mix wins
        assert_eq!(quad.style.texture_scale, [2.0, 2.0]);
    }

    #[test]
    fn test_quad_texture_layer_mix_override() {
        // with_texture_layer overrides mix from with_texture
        let tex_id = TextureId(1);
        let quad = Quad::new()
            .with_texture(tex_id, 0.5)
            .with_texture_layer(7, 1.0);

        assert!((quad.style.texture_mix - 1.0).abs() < 0.001);
    }

    // ==========================================================================
    // Transform Origin Tests
    // ==========================================================================

    #[test]
    fn test_quad_transform_origin() {
        let quad = Quad::new().transform_origin(0.25, 0.75);
        assert_eq!(quad.style.transform_origin, [0.25, 0.75]);
    }

    #[test]
    fn test_quad_transform_origin_in_to_instance() {
        let quad = Quad::new().transform_origin(0.0, 1.0);
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.transform_origin[0], 0.0);
        assert_eq!(instance.transform_origin[1], 1.0);
    }

    // ==========================================================================
    // Z-Index Tests
    // ==========================================================================

    #[test]
    fn test_quad_z_index() {
        let quad = Quad::new().z_index(10.0);
        // z_index should update both style and position
        assert!((quad.style.z_index - 10.0).abs() < 0.001);
        assert!((quad.position[2] - 10.0).abs() < 0.001);
    }

    // ==========================================================================
    // Effect Tests
    // ==========================================================================

    #[test]
    fn test_quad_skew_is_effect() {
        let quad = Quad::new().skew(0.5);
        assert!(quad.has_effects());
    }

    #[test]
    fn test_quad_distortion_is_effect() {
        let quad = Quad::new().distortion(0.1);
        assert!(quad.has_effects());
    }

    #[test]
    fn test_quad_gradient_is_effect() {
        let quad = Quad::new().gradient(Color::RED, Color::BLUE);
        assert!(quad.has_effects());
        assert!(quad.style.gradient_enabled);
    }

    #[test]
    fn test_quad_gradient_angle() {
        let quad = Quad::new()
            .gradient(Color::WHITE, Color::BLACK)
            .gradient_angle_degrees(45.0);
        let expected = 45.0_f32.to_radians();
        assert!((quad.style.gradient_angle - expected).abs() < 0.001);
    }

    // ==========================================================================
    // Backdrop Tests
    // ==========================================================================

    #[test]
    fn test_quad_backdrop() {
        let quad = Quad::new().backdrop(20.0);
        assert!(quad.style.backdrop);
        assert!(quad.needs_backdrop());
    }

    #[test]
    fn test_quad_backdrop_flag_in_to_instance() {
        use crate::backend::buffers::QuadInstance;
        let quad = Quad::new().backdrop(15.0);
        let instance = quad.to_instance_for_test();
        assert!(instance.flags & QuadInstance::FLAG_NEEDS_BACKDROP != 0);
    }

    // ==========================================================================
    // Outline Clone Tests
    // ==========================================================================

    /// A rotated, off-pivot glass ellipse with an outline: every property the
    /// old separate outline quad used to drop.
    fn outlined_glass_ellipse() -> Quad {
        use crate::api::Shape;
        use crate::compositor::BackdropConfig;
        Quad {
            position: [10.0, 20.0, 3.0],
            size: [120.0, 60.0],
            style: Style::new()
                .shape(Shape::Ellipse)
                .rotate(0.5)
                .transform_origin(0.2, 0.8)
                .with_material(crate::Material::new().backdrop_blur(BackdropConfig::default()))
                .outline(3.0, Color::BLUE)
                .outline_offset(2.0),
            render_layer: Default::default(),
            camera: None,
        }
    }

    /// Opacity is its own instance field, never folded into the colour: a
    /// colour-alpha fade cannot reach a raster image, whose texture sample
    /// replaces the fill.
    #[test]
    fn to_instance_carries_opacity_beside_the_colour() {
        let quad = Quad::new()
            .size(10.0, 10.0)
            .with_style(Style::new().background(Color::RED).opacity(0.25));
        let instance = quad.to_instance_for_test();
        assert_eq!(instance.color, Color::RED);
        assert_eq!(instance.opacity, 0.25);
        assert!(!quad.is_opaque(), "a faded quad occludes nothing");
    }

    #[test]
    fn outline_clone_is_the_element_marked_outline_only() {
        use crate::api::Shape;
        let element = outlined_glass_ellipse();
        let clone = element.outline_clone().expect("visible outline");

        assert_eq!(clone.size, element.size);
        assert_eq!(clone.position[..2], element.position[..2]);
        assert_eq!(clone.position[2], 3.0 + OUTLINE_Z_LIFT);
        assert!(matches!(clone.style.shape, Shape::Ellipse));
        assert_eq!(clone.style.rotation, 0.5);
        assert_eq!(clone.style.transform_origin, [0.2, 0.8]);
        assert!(clone.style.inline_material.is_some());
        assert_eq!(clone.style.outline_width, 3.0);
        assert_eq!(clone.style.outline_offset, 2.0);
        assert!(clone.style.outline_only);
        assert!(!element.style.outline_only, "the element is left untouched");
    }

    #[test]
    fn outline_clone_absent_without_a_visible_outline() {
        assert!(Quad::new().outline_clone().is_none());
        let zero_width = Quad {
            style: Style::new().outline(0.0, Color::BLUE),
            ..Quad::new()
        };
        assert!(zero_width.outline_clone().is_none());
        let transparent = Quad {
            style: Style::new().outline(2.0, Color::TRANSPARENT),
            ..Quad::new()
        };
        assert!(transparent.outline_clone().is_none());
    }

    #[test]
    fn outline_clone_instance_carries_the_band_and_no_backdrop() {
        use crate::backend::buffers::QuadInstance;
        use crate::compositor::{BackdropConfig, regions_from_quads};

        let element = outlined_glass_ellipse();
        let clone = element.outline_clone().expect("visible outline");
        let e = element.to_instance_for_test();
        let c = clone.to_instance_for_test();

        assert!(!e.is_outline_only());
        assert!(c.is_outline_only());
        assert!(
            !c.has_backdrop(),
            "the band paints over the scene, no region"
        );
        assert_eq!(c.outline_width, 3.0);
        assert_eq!(c.outline_offset, 2.0);
        assert_eq!(c.outline_color, Color::BLUE);
        assert_eq!(c.size, e.size);
        assert_eq!(c.rotation, e.rotation);
        assert_eq!(c.transform_origin, e.transform_origin);
        assert_eq!(
            c.flags & QuadInstance::FLAG_SHAPE_MASK,
            e.flags & QuadInstance::FLAG_SHAPE_MASK
        );

        // An inline glass material is classified through the material, a
        // `Style::backdrop` element through the flag; the clone follows neither.
        let glass = crate::Material::new().backdrop_blur(BackdropConfig::default());
        assert!(e.needs_composite_pass(Some(glass.quad())));
        assert!(!c.needs_composite_pass(Some(glass.quad())));

        let mut blurred = Quad::new().backdrop(15.0);
        blurred.style = blurred.style.outline(2.0, Color::BLUE);
        let blurred_clone = blurred.outline_clone().expect("visible outline");
        let pair = [
            blurred.to_instance_for_test(),
            blurred_clone.to_instance_for_test(),
        ];
        assert!(pair[0].has_backdrop());
        assert_eq!(
            regions_from_quads(&pair, BackdropConfig::default()).len(),
            1
        );
    }

    // ==========================================================================
    // Corner Radii Tests
    // ==========================================================================

    #[test]
    fn test_quad_corner_radii_individual() {
        let quad = Quad::new().corner_radii([5.0, 10.0, 15.0, 20.0]);
        assert_eq!(quad.style.corner_radii_px(), [5.0, 10.0, 15.0, 20.0]);
    }

    // ==========================================================================
    // Conversion Tests
    // ==========================================================================

    #[test]
    fn test_quad_to_instance() {
        let quad = Quad::new()
            .at(100.0, 200.0)
            .size(50.0, 75.0)
            .color(Color::RED)
            .corner_radius(8.0);

        let instance = quad.to_instance_for_test();
        assert_eq!(instance.position, [100.0, 200.0, 0.0]);
        assert_eq!(instance.size, [50.0, 75.0]);
        assert_eq!(instance.color, Color::RED);
        assert_eq!(instance.radii, [8.0; 4]);
    }

    /// Lowering applies the CSS border-radius overlap rule: on a 100×40 quad,
    /// [96, 96, 24, 24] oversubscribes the side edges (96 + 24 over 40) and
    /// scales by 1/3 to [32, 32, 8, 8]. Legal radii pass through untouched.
    #[test]
    fn test_quad_to_instance_normalizes_over_half_radii() {
        let quad = Quad::new()
            .size(100.0, 40.0)
            .corner_radii([96.0, 96.0, 24.0, 24.0]);
        let instance = quad.to_instance_for_test();
        for (actual, expected) in instance.radii.iter().zip([32.0, 32.0, 8.0, 8.0]) {
            assert!(
                (actual - expected).abs() < 1e-3,
                "instance radii {:?} should be CSS-normalized to [32, 32, 8, 8]",
                instance.radii
            );
        }

        let legal = Quad::new()
            .size(100.0, 40.0)
            .corner_radii([5.0, 10.0, 15.0, 20.0]);
        assert_eq!(legal.to_instance_for_test().radii, [5.0, 10.0, 15.0, 20.0]);
    }

    // ==========================================================================
    // Material Conversion Tests
    // ==========================================================================

    #[test]
    fn test_quad_to_material_no_effects() {
        let quad = Quad::new().color(Color::WHITE);
        let material = quad.to_material();
        // Default material should have zero shadow, border, etc.
        assert!(material.shadows().is_empty());
        assert!((material.build().unwrap().border_width - 0.0).abs() < 0.001);
    }

    #[test]
    fn test_quad_to_material_with_shadow() {
        let quad = Quad::new().shadow(15.0, Color::BLACK, [2.0, 4.0]);
        let material = quad.to_material();
        assert_eq!(material.shadows().len(), 1);
        assert!((material.shadows()[0].blur - 15.0).abs() < 0.001);
        assert_eq!(material.shadows()[0].offset, [2.0, 4.0]);
    }

    #[test]
    fn test_quad_to_material_with_border() {
        let quad = Quad::new().border(3.0, Color::WHITE);
        let material = quad.to_material();
        assert!((material.build().unwrap().border_width - 3.0).abs() < 0.001);
    }

    #[test]
    fn test_quad_to_material_with_skew() {
        let quad = Quad::new().skew(0.3);
        let material = quad.to_material();
        // skew is a [f32; 2] array - skew_x goes in first element
        assert!((material.build().unwrap().skew[0] - 0.3).abs() < 0.001);
    }

    #[test]
    fn test_quad_to_material_with_distortion() {
        let quad = Quad::new().distortion(0.05);
        let material = quad.to_material();
        assert!((material.build().unwrap().distortion - 0.05).abs() < 0.001);
    }

    // ==========================================================================
    // Per-Edge Borders
    // ==========================================================================

    #[test]
    fn a_uniform_border_stays_on_the_quad() {
        let mut quad = Quad::new().border(2.0, Color::RED);
        assert!(quad.take_edge_borders(1.0).is_empty());
        assert_eq!(quad.style.uniform_border(), Some((2.0, Color::RED)));
    }

    #[test]
    fn a_borderless_quad_has_no_edges_to_take() {
        assert!(Quad::new().take_edge_borders(1.0).is_empty());
    }

    #[test]
    fn mismatched_edges_lie_along_their_sides_of_the_box() {
        let mut quad = Quad::new().at(10.0, 20.0).size(100.0, 80.0);
        quad.style.border_top = Some((2.0, Color::RED));
        quad.style.border_bottom = Some((3.0, Color::BLUE));

        let edges = quad.take_edge_borders(1.0);
        assert_eq!(edges.len(), 2);
        assert_eq!(edges[0].position[..2], [10.0, 20.0]);
        assert_eq!(edges[0].size, [100.0, 2.0]);
        assert_eq!(edges[1].position[..2], [10.0, 97.0]);
        assert_eq!(edges[1].size, [100.0, 3.0]);
        assert_eq!(edges[0].position[2], EDGE_BORDER_Z_LIFT);
    }

    #[test]
    fn edge_width_takes_the_paint_time_scale() {
        let mut quad = Quad::new().at(0.0, 0.0).size(100.0, 50.0);
        quad.style.border_right = Some((2.0, Color::RED));

        let edges = quad.take_edge_borders(1.5);
        assert_eq!(edges[0].size, [3.0, 50.0]);
        assert_eq!(edges[0].position[0], 97.0);
    }

    #[test]
    fn an_edge_fades_projects_and_layers_with_its_box() {
        let camera = crate::api::PerspectiveCamera {
            distance: 800.0,
            vanishing_point: [50.0, 50.0],
        };
        let mut quad = Quad::new().with_style(Style::new().opacity(0.5));
        quad.style.border_left = Some((4.0, Color::RED));
        quad.render_layer = crate::backend::buffers::RenderLayer::Overlay;
        quad.camera = Some(camera);

        let edges = quad.take_edge_borders(1.0);
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].style.background, Color::RED);
        assert_eq!(edges[0].style.opacity, 0.5);
        assert_eq!(
            edges[0].render_layer,
            crate::backend::buffers::RenderLayer::Overlay
        );
        assert_eq!(edges[0].camera, Some(camera));
    }

    /// The property that keeps a converted quad from drawing its edges twice:
    /// once taken, there is nothing left to take.
    #[test]
    fn taking_the_edges_leaves_none_behind() {
        let mut quad = Quad::new();
        quad.style.border_left = Some((1.0, Color::WHITE));

        assert_eq!(quad.take_edge_borders(1.0).len(), 1);
        assert!(!quad.style.has_edge_borders());
        assert!(quad.take_edge_borders(1.0).is_empty());
    }
}
