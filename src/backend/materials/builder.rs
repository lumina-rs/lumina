//! Composable [`Material`] builder and glass/acrylic/mica presets.

use super::*;

/// Builder for creating materials with composable effects.
///
/// All methods are composable - call any combination in any order.
/// Effects are independent and don't affect each other.
///
/// # Example
///
/// ```ignore
/// // Frosted glass card with texture overlay and shadow
/// let glass_card = Material::new()
///     .backdrop_blur(BackdropConfig::frosted_glass())
///     .texture(TextureId(1), 0.15)
///     .border(1.0, Color::WHITE.with_alpha(0.3))
///     .shadow(20.0, Color::BLACK.with_alpha(0.4), [0.0, 8.0])
///     .build();
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub(in crate::backend) inner: QuadMaterial,
    /// Box-shadow list, which a [`MaterialCache`] keeps beside the material
    /// and lays out in its shadow table. Empty = no shadows.
    pub(in crate::backend) shadows: Vec<Shadow>,
}

impl Default for Material {
    fn default() -> Self {
        Self::new()
    }
}

impl From<QuadMaterial> for Material {
    /// A pre-built [`QuadMaterial`] is a shadowless `Material`: shadows come
    /// only from a `Material`'s own list. Lets callers intern raw materials
    /// and builder materials through the same path.
    fn from(inner: QuadMaterial) -> Self {
        Self {
            inner,
            shadows: Vec::new(),
        }
    }
}

impl Material {
    /// Creates a new material builder with all effects disabled.
    pub fn new() -> Self {
        Self {
            inner: QuadMaterial::DEFAULT,
            shadows: Vec::new(),
        }
    }

    /// Sets a uniform border width and color on all four edges.
    ///
    /// # Arguments
    /// * `width` - Border thickness in pixels
    /// * `color` - Border color
    pub fn border(mut self, width: f32, color: Color) -> Self {
        let c: [f32; 4] = color.into();
        self.inner.border_widths = [width; 4];
        self.inner.border_color_top = c;
        self.inner.border_color_right = c;
        self.inner.border_color_bottom = c;
        self.inner.border_color_left = c;
        self
    }

    /// Sets the top edge border width and color.
    pub fn border_top(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[0] = width;
        self.inner.border_color_top = color.into();
        self
    }

    /// Sets the right edge border width and color.
    pub fn border_right(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[1] = width;
        self.inner.border_color_right = color.into();
        self
    }

    /// Sets the bottom edge border width and color.
    pub fn border_bottom(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[2] = width;
        self.inner.border_color_bottom = color.into();
        self
    }

    /// Sets the left edge border width and color.
    pub fn border_left(mut self, width: f32, color: Color) -> Self {
        self.inner.border_widths[3] = width;
        self.inner.border_color_left = color.into();
        self
    }

    /// Returns the border widths `[top, right, bottom, left]` in logical
    /// pixels (clamped non-negative).
    #[inline]
    pub fn border_widths(&self) -> [f32; 4] {
        self.inner.border_widths.map(|w| w.max(0.0))
    }

    /// Multiplies every edge's border width by `factor`.
    #[inline]
    pub(crate) fn scale_borders(&mut self, factor: f32) {
        for w in &mut self.inner.border_widths {
            *w *= factor;
        }
    }

    /// Paints the border annulus from a [`GradientBuffer`](crate::GradientBuffer)
    /// entry instead of a flat colour.
    ///
    /// The gradient composites over the border colour, so pair it with a
    /// transparent [`border`](Self::border) for a pure gradient border or with
    /// a solid one to tint. Requires a non-zero border width — the annulus is
    /// what the gradient is clipped to.
    pub fn border_gradient(mut self, gradient_id: u32) -> Self {
        self.inner.border_gradient_id = gradient_id;
        self
    }

    /// Sets a single drop shadow, replacing any existing shadow list.
    ///
    /// Sugar for a one-element [`box_shadow`](Self::box_shadow) with no spread,
    /// outer. `softness` is the CSS blur radius (σ = softness / 2).
    ///
    /// # Arguments
    /// * `softness` - Shadow blur radius in pixels
    /// * `color` - Shadow color (typically semi-transparent black)
    /// * `offset` - Shadow offset [x, y] in pixels
    pub fn shadow(mut self, softness: f32, color: Color, offset: [f32; 2]) -> Self {
        self.shadows = vec![Shadow {
            offset,
            blur: softness,
            spread: 0.0,
            color,
            inset: false,
        }];
        self
    }

    /// Sets the CSS `box-shadow` list: any number of stacked outer and inset
    /// shadows, composited in order. Replaces any existing shadows.
    pub fn box_shadow(mut self, shadows: impl Into<Vec<Shadow>>) -> Self {
        self.shadows = shadows.into();
        self
    }

    /// Removes every box-shadow, leaving the rest of the material as it is.
    pub fn clear_shadows(mut self) -> Self {
        self.shadows.clear();
        self
    }

    /// The box-shadow list set on this builder (before interning).
    pub fn shadows(&self) -> &[Shadow] {
        &self.shadows
    }

    /// The GPU-side material this builder has accumulated so far, shadows
    /// aside: what [`build`](Self::build) would return for a shadowless
    /// material. Read it to inspect or round-trip a material's fields
    /// (through [`BackdropConfig::from_material`](crate::compositor::BackdropConfig::from_material),
    /// say) without having to strip its shadows first.
    pub fn quad(&self) -> &QuadMaterial {
        &self.inner
    }

    /// Sets how this material's outer shadows are colored.
    ///
    /// [`ShadowMode::Caustic`] tints the shadow from the backdrop scene
    /// behind the shape, as if light focused through the glass onto the
    /// surface below. Requires a backdrop-capturing render path (any
    /// material with backdrop blur qualifies); elsewhere the shadow
    /// falls back to its solid color.
    ///
    /// # Example
    /// ```ignore
    /// Material::new()
    ///     .backdrop_blur(BackdropConfig::default())
    ///     .shadow(20.0, Color::BLACK.with_alpha(0.25), [0.0, 10.0])
    ///     .shadow_mode(ShadowMode::Caustic {
    ///         saturation_boost: 1.15,
    ///         brightness_boost: 0.05,
    ///     })
    /// ```
    pub fn shadow_mode(mut self, mode: ShadowMode) -> Self {
        match mode {
            ShadowMode::Solid => {
                self.inner.shadow_mode = 0;
                self.inner.shadow_saturation_boost = 1.0;
                self.inner.shadow_brightness_boost = 0.0;
            }
            ShadowMode::Caustic {
                saturation_boost,
                brightness_boost,
            } => {
                self.inner.shadow_mode = 1;
                self.inner.shadow_saturation_boost = saturation_boost;
                self.inner.shadow_brightness_boost = brightness_boost;
            }
        }
        self
    }

    /// Sets a simple linear gradient fill.
    ///
    /// The gradient is applied over the base color. Use transparent colors
    /// to disable. For multi-stop, radial, or conic gradients, use
    /// [`advanced_gradient()`](Self::advanced_gradient) instead.
    ///
    /// # Arguments
    /// * `start` - Gradient start color
    /// * `end` - Gradient end color
    /// * `angle_degrees` - Direction in degrees (0 = right, 90 = down)
    pub fn gradient(mut self, start: Color, end: Color, angle_degrees: f32) -> Self {
        self.inner.gradient_start = start.into();
        self.inner.gradient_end = end.into();
        self.inner.gradient_angle = angle_degrees.to_radians();
        self.inner.gradient_type = 0.0;
        self.inner.gradient_id = 0;
        self
    }

    /// Sets a simple 2-color conic (angular/sweep) gradient.
    ///
    /// The gradient sweeps angularly around the element center, interpolating
    /// from `start` to `end` over a full rotation. Use `start_angle_degrees`
    /// to offset the starting position (0 = top/12 o'clock, 90 = right).
    ///
    /// For multi-stop conic gradients with Oklab interpolation, use
    /// [`advanced_gradient()`](Self::advanced_gradient) with [`Gradient::conic()`](crate::Gradient::conic).
    pub fn conic_gradient(mut self, start: Color, end: Color, start_angle_degrees: f32) -> Self {
        self.inner.gradient_start = start.into();
        self.inner.gradient_end = end.into();
        self.inner.gradient_angle = start_angle_degrees.to_radians();
        self.inner.gradient_type = 1.0;
        self.inner.gradient_id = 0;
        self
    }

    /// Sets an advanced gradient from a [`GradientBuffer`](crate::GradientBuffer).
    ///
    /// Advanced gradients support:
    /// - Any number of color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    /// - Per-stop easing
    ///
    /// # Arguments
    /// * `gradient_id` - ID returned by [`GradientBuffer::add()`](crate::GradientBuffer::add)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, GradientBuffer, Material};
    ///
    /// // Create a sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()
    ///     .build();
    ///
    /// // Add to buffer and use in material
    /// let id = gradient_buffer.add(sunset);
    /// let material = Material::new().advanced_gradient(id).build();
    /// ```
    pub fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        self.inner.gradient_id = gradient_id;
        // Clear simple gradient colors so they don't interfere
        self.inner.gradient_start = [0.0, 0.0, 0.0, 0.0];
        self.inner.gradient_end = [0.0, 0.0, 0.0, 0.0];
        self
    }

    /// Sets a texture to blend with the base color.
    ///
    /// # Arguments
    /// * `id` - Texture ID from TextureManager
    /// * `blend` - Blend factor (0 = pure color, 1 = pure texture)
    pub fn texture(mut self, id: crate::api::TextureId, blend: f32) -> Self {
        self.inner.texture_id = id.0;
        self.inner.texture_blend = blend;
        self
    }

    /// Sets a texture with custom tiling scale.
    ///
    /// # Arguments
    /// * `id` - Texture ID from TextureManager
    /// * `blend` - Blend factor (0 = pure color, 1 = pure texture)
    /// * `scale` - Tiling scale [x, y] (values > 1 tile, < 1 stretch)
    pub fn texture_scaled(
        mut self,
        id: crate::api::TextureId,
        blend: f32,
        scale: [f32; 2],
    ) -> Self {
        self.inner.texture_id = id.0;
        self.inner.texture_blend = blend;
        self.inner.texture_scale = scale;
        self
    }

    /// Enables template rendering for the texture.
    ///
    /// In template mode, the texture's alpha channel acts as a stencil for the
    /// fill color: `output.rgb = fill_color.rgb`, `output.a = fill_color.a * texture.a`.
    pub fn texture_template(mut self, template: bool) -> Self {
        self.inner.texture_is_template = if template { 1 } else { 0 };
        self
    }

    /// Marks the texture as one of Lumina's own render targets, whose
    /// premultiplied texels the shader converts to straight linear colour.
    pub(crate) fn texture_render_target(mut self) -> Self {
        self.inner.texture_is_render_target = 1;
        self
    }

    /// Sets the normalized sub-rectangle `[u0, v0, u_span, v_span]` for an
    /// atlas-packed texture.
    pub(crate) fn texture_uv_rect(mut self, uv_rect: [f32; 4]) -> Self {
        self.inner.texture_uv_rect = uv_rect;
        self
    }

    /// Sets how the texture maps onto the quad's box.
    ///
    /// The fit is computed in the shader from the quad size and the bound
    /// texture's dimensions, so it needs no CPU-side knowledge of the
    /// texture. `Contain` and `ScaleDown` leave bars where the fill shows
    /// through, as CSS `object-fit` paints `background-color` there.
    pub fn texture_fit(mut self, fit: crate::api::ImageFit) -> Self {
        self.inner.image_fit = fit.material_code();
        self
    }

    /// Enables backdrop blur with full configuration.
    ///
    /// Backdrop blur samples the content behind the quad and applies a
    /// blur effect. The config specifies blur radius, vibrancy, brightness,
    /// noise, and tint for frosted glass effects.
    ///
    /// # Arguments
    /// * `config` - Full backdrop blur configuration
    ///
    /// # Example
    /// ```ignore
    /// let glass = Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .border(1.0, Color::WHITE.with_alpha(0.3))
    ///     .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 6.0])
    ///     .build();
    /// ```
    pub fn backdrop_blur(mut self, config: crate::compositor::BackdropConfig) -> Self {
        self.inner.backdrop_blur_enabled = 1;
        self.inner.backdrop_blur_radius = config.blur_radius;
        self.inner.backdrop_vibrancy = config.vibrancy;
        self.inner.backdrop_brightness = config.brightness;
        self.inner.backdrop_noise = config.noise_intensity;
        self.inner.backdrop_tint = config.tint.into();
        // Blur dispatch fields — carried on QuadMaterial purely so
        // `BackdropConfig::from_material` can round-trip them. The shader
        // never reads these.
        self.inner.backdrop_algorithm = config.algorithm as u32;
        self.inner.backdrop_capture_scale = config.capture_scale;
        let mut flags = 0;
        if !config.noise_stable {
            flags |= backdrop_flags::NOISE_UNSTABLE;
        }
        if config.blue_noise {
            flags |= backdrop_flags::BLUE_NOISE;
        }
        if config.reduced_transparency {
            flags |= backdrop_flags::REDUCED_TRANSPARENCY;
        }
        if !config.filter_space.is_linear() {
            flags |= backdrop_flags::FILTER_SRGB;
        }
        self.inner.backdrop_layer = config.layer;
        if let Some(color) = config.solid_fallback_color {
            flags |= backdrop_flags::SOLID_FALLBACK_SET;
            self.inner.backdrop_solid_fallback = color.into();
        } else {
            self.inner.backdrop_solid_fallback = [0.0; 4];
        }
        if let Some(ref adaptive) = config.adaptive {
            flags |= backdrop_flags::ADAPTIVE;
            self.inner.adaptive_sample_radius = adaptive.sample_radius;
            self.inner.adaptive_vibrancy_boost = adaptive.vibrancy_boost;
            self.inner.adaptive_border_blend = adaptive.border_blend;
            self.inner.adaptive_temporal_blend = adaptive.temporal_blend;
            self.inner.adaptive_blend_mode = adaptive.blend_mode as u32;
        } else {
            self.inner.adaptive_sample_radius = 0.0;
            self.inner.adaptive_vibrancy_boost = 0.0;
            self.inner.adaptive_border_blend = 0.0;
            self.inner.adaptive_temporal_blend = 0.0;
            self.inner.adaptive_blend_mode = 0;
        }
        match config.ramp {
            Some(crate::api::BlurRamp::Linear { from, to }) => {
                flags |= backdrop_flags::RAMP;
                self.inner.backdrop_ramp = [from[0], from[1], to[0], to[1]];
            }
            Some(crate::api::BlurRamp::Radial {
                center,
                inner,
                outer,
            }) => {
                flags |= backdrop_flags::RAMP | backdrop_flags::RAMP_RADIAL;
                self.inner.backdrop_ramp = [center[0], center[1], inner, outer];
            }
            None => self.inner.backdrop_ramp = [0.0; 4],
        }
        flags |= backdrop_flags::EFFECT_STRENGTH_SET;
        self.inner.backdrop_flags = flags;
        // Copy displacement settings from config
        self.inner.displacement_shape = config.displacement_shape;
        self.inner.displacement_strength = config.displacement_strength;
        self.inner.displacement_edge_strength = config.displacement_edge_strength;
        self.inner.displacement_ior = config.displacement_ior;
        self.inner.displacement_edge_band = [
            config.displacement_edge_width,
            config.displacement_edge_pull,
            0.0,
            0.0,
        ];
        self.inner.backdrop_glass_fill_color = config.glass_fill_color.into();
        self.inner.backdrop_effect = [config.effect_strength, 0.0, 0.0, 0.0];
        self.inner.backdrop_rim = [config.rim_width, config.rim_brightness, 0.0, 0.0];
        self.inner.backdrop_rim_fill_color = config.rim_fill_color.into();
        self.inner.backdrop_sample = [
            config.sample_offset[0],
            config.sample_offset[1],
            config.sample_scale,
            0.0,
        ];
        // Copy corner smoothing from config, but only if explicitly set (non-zero)
        // This allows .corner_smoothing(0.6).backdrop_blur(config) to work
        if config.corner_smoothing > 0.0 {
            self.inner.corner_smoothing = config.corner_smoothing;
        }

        // Warn if lens effects used without squircle corners (causes diagonal artifacts)
        let is_lens = config.displacement_shape == 1 || config.displacement_shape == 2;
        if is_lens && self.inner.corner_smoothing < 0.5 {
            tracing::warn!(
                "Lens displacement (ConvexLens/ConcaveLens) without corner_smoothing >= 0.5 \
                 will show diagonal artifacts. Use .corner_smoothing(0.6) or set \
                 BackdropConfig.corner_smoothing = 0.6 for G2+ continuous corners."
            );
        }
        self
    }

    /// Overrides the backdrop blur radius.
    ///
    /// This is useful for adjusting blur intensity on a preset like `glass(..)`
    /// without replacing the entire backdrop config.
    ///
    /// # Arguments
    /// * `radius` - Blur radius in logical pixels (0.0 = no blur)
    pub fn blur_radius(mut self, radius: f32) -> Self {
        self.inner.backdrop_blur_radius = radius.max(0.0);
        self
    }

    /// Sets horizontal and vertical skew for slanted geometry.
    ///
    /// # Arguments
    /// * `x` - Horizontal shear factor
    /// * `y` - Vertical shear factor
    pub fn skew(mut self, x: f32, y: f32) -> Self {
        self.inner.skew = [x, y];
        self
    }

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// # Arguments
    /// * `strength` - Distortion intensity (0 = none)
    pub fn distortion(mut self, strength: f32) -> Self {
        self.inner.distortion = strength;
        self
    }

    // =========================================================================
    // Optical Material Effects
    // =========================================================================

    /// Enables specular highlights.
    ///
    /// Creates bright edge highlights that simulate light reflecting off
    /// a curved surface. The highlight position depends on `light_position`
    /// and optionally responds to cursor movement via `dynamic_lighting`.
    ///
    /// # Arguments
    /// * `intensity` - Highlight brightness (0.0-1.0, typical: 0.4-0.8)
    /// * `power` - Highlight sharpness (1.0-64.0, typical: 8.0-24.0)
    ///
    /// # Example
    /// ```ignore
    /// // Sharp metallic highlight
    /// Material::new().specular(0.7, 24.0)
    ///
    /// // Soft diffuse glow
    /// Material::new().specular(0.4, 4.0)
    /// ```
    pub fn specular(mut self, intensity: f32, power: f32) -> Self {
        self.inner.specular_intensity = intensity;
        self.inner.specular_power = power;
        self
    }

    /// Sets the Fresnel rim intensity for specular highlights.
    ///
    /// Controls the Fresnel (edge glow) component independently from
    /// the Gaussian (center highlight) component. The specular result
    /// is `highlight * (1 - fresnel_weight) + fresnel * fresnel_weight`.
    ///
    /// # Arguments
    /// * `intensity` - Fresnel weight (0.0 = default 0.3, up to 1.0 = all Fresnel)
    ///
    /// # Example
    /// ```ignore
    /// // Strong edge glow, subtle center highlight
    /// Material::new()
    ///     .specular(0.5, 12.0)
    ///     .fresnel(0.6)
    /// ```
    pub fn fresnel(mut self, intensity: f32) -> Self {
        self.inner.fresnel_intensity = intensity.clamp(0.0, 2.0);
        self
    }

    /// Sets the light source position for specular highlights.
    ///
    /// Position is in normalized coordinates where [0.5, 0.0] is top-center
    /// and [0.0, 0.0] is top-left corner.
    ///
    /// # Arguments
    /// * `x` - Horizontal position (0.0 = left, 1.0 = right)
    /// * `y` - Vertical position (0.0 = top, 1.0 = bottom)
    pub fn light_position(mut self, x: f32, y: f32) -> Self {
        self.inner.light_position_x = x;
        self.inner.light_position_y = y;
        self
    }

    /// Enables an animated procedural surface effect.
    ///
    /// Surface effects add visual interest through color overlays and patterns,
    /// not actual optical distortion. They're great for sci-fi UIs, energy fields,
    /// and dynamic materials.
    ///
    /// # Arguments
    /// * `effect` - The type of surface effect (Shimmer, Pulse, Ripple, or Static)
    /// * `intensity` - Effect strength (0.0-1.0, typical: 0.1-0.4)
    ///
    /// # Example
    /// ```ignore
    /// // Holographic shimmer
    /// Material::new().surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///
    /// // Force field pulse
    /// Material::new().surface_effect(SurfaceEffect::Pulse, 0.4)
    ///
    /// // Water ripples
    /// Material::new().surface_effect(SurfaceEffect::Ripple, 0.25)
    /// ```
    pub fn surface_effect(mut self, effect: SurfaceEffect, intensity: f32) -> Self {
        self.inner.surface_effect = effect as u32;
        self.inner.surface_effect_intensity = intensity;
        self
    }

    /// Sets the animation speed for surface effects.
    ///
    /// Default speeds per effect: Shimmer=2.0, Pulse=1.5, Ripple=1.0.
    /// Use this to make effects faster or slower.
    ///
    /// # Example
    /// ```ignore
    /// // Fast shimmer
    /// Material::new()
    ///     .surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///     .surface_effect_speed(3.0)
    /// ```
    pub fn surface_effect_speed(mut self, speed: f32) -> Self {
        self.inner.surface_effect_speed = speed;
        self
    }

    /// Sets chromatic aberration amount for surface effects.
    ///
    /// Higher values create more color separation in the effect.
    /// Default: 1.5 (moderate). Range: 1.0-2.0.
    ///
    /// # Example
    /// ```ignore
    /// // Heavy chromatic aberration
    /// Material::new()
    ///     .surface_effect(SurfaceEffect::Shimmer, 0.3)
    ///     .surface_effect_chromatic(1.8)
    /// ```
    pub fn surface_effect_chromatic(mut self, chromatic: f32) -> Self {
        self.inner.surface_effect_chromatic = chromatic;
        self
    }

    /// Enables the bevel effect: directional, light-driven edge shading.
    ///
    /// Lights the edges facing the light and shadows the edges facing away,
    /// confined to a band near the rim — faking a bevelled 3-D edge without
    /// changing geometry. This is *not* a CSS inset shadow (see
    /// [`box_shadow`](Self::box_shadow) with `Shadow { inset: true, .. }`).
    ///
    /// # Arguments
    /// * `intensity` - Shading strength (0.0-1.0, typical: 0.2-0.5)
    /// * `spread` - How far the shading extends from the edge, in pixels (typical: 8.0-32.0)
    ///
    /// # Example
    /// ```ignore
    /// // Subtle glass depth
    /// Material::new().bevel(0.25, 24.0)
    ///
    /// // Deep machined bevel
    /// Material::new().bevel(0.5, 8.0)
    /// ```
    pub fn bevel(mut self, intensity: f32, spread: f32) -> Self {
        self.inner.bevel_intensity = intensity;
        self.inner.bevel_spread = spread;
        // Default to a black shadow side.
        self.inner.bevel_color = [0.0, 0.0, 0.0, 1.0];
        self
    }

    /// Sets the bevel shading colour (default: black).
    ///
    /// # Example
    /// ```ignore
    /// // Warm bevel for a wood panel
    /// Material::new()
    ///     .bevel(0.3, 16.0)
    ///     .bevel_color(Color::rgb(0.2, 0.1, 0.05))
    /// ```
    pub fn bevel_color(mut self, color: Color) -> Self {
        self.inner.bevel_color = color.into();
        self
    }

    /// Enables dynamic lighting response.
    ///
    /// Makes specular highlights shift based on cursor position or time,
    /// creating interactive, living surfaces.
    ///
    /// # Arguments
    /// * `mode` - Response mode: Static, Cursor, or Animated
    /// * `strength` - How much the mode affects highlights (0.0-1.0)
    ///
    /// # Example
    /// ```ignore
    /// // Touch-responsive kiosk button
    /// Material::new()
    ///     .specular(0.5, 12.0)
    ///     .dynamic_lighting(LightingMode::Cursor, 0.5)
    ///
    /// // Idle shimmer animation
    /// Material::new()
    ///     .specular(0.3, 8.0)
    ///     .dynamic_lighting(LightingMode::Animated, 0.2)
    /// ```
    pub fn dynamic_lighting(mut self, mode: LightingMode, strength: f32) -> Self {
        self.inner.lighting_mode = mode as u32;
        self.inner.lighting_strength = strength;
        self
    }

    /// Sets corner smoothing for squircle geometry.
    ///
    /// Standard rounded rectangles have abrupt curvature changes at corners.
    /// Corner smoothing blends toward a superellipse (squircle) for smoother
    /// optical effects, which lens refraction needs. The measured glass
    /// presets use `0.0`: the reference's corners are circular.
    ///
    /// # Arguments
    /// * `smoothing` - Smoothing factor:
    ///   - `0.0` = standard corners (default)
    ///   - `0.6` = squircle (recommended for UI)
    ///   - `1.0` = full superellipse
    ///
    /// # Example
    /// ```ignore
    /// // Squircle optical glass
    /// Material::refractive_glass()
    ///     .corner_smoothing(0.6)
    ///
    /// // Full superellipse for softer look
    /// Material::new()
    ///     .corner_smoothing(1.0)
    ///     .border(1.0, Color::WHITE.with_alpha(0.2))
    /// ```
    pub fn corner_smoothing(mut self, smoothing: f32) -> Self {
        self.inner.corner_smoothing = smoothing.clamp(0.0, 1.0);
        self
    }

    /// Enables UV displacement for true optical refraction.
    ///
    /// Unlike surface effects which add color overlays, displacement actually
    /// distorts the UV coordinates used to sample the backdrop texture, creating
    /// realistic refraction effects like looking through glass.
    ///
    /// For lens shapes, `strength` controls center magnification and
    /// `edge_strength` controls edge refraction independently. When
    /// `edge_strength` is 0.0, the shader uses `strength` for both.
    ///
    /// # Arguments
    /// * `shape` - The displacement pattern ([`DisplacementShape`])
    /// * `strength` - Center magnification amount (0.0-1.0, typical: 0.1-0.2)
    /// * `edge_strength` - Edge refraction amount (0.0-1.0, 0.0 = use center strength)
    /// * `ior` - Index of refraction (1.0-3.0, glass ≈ 1.5)
    ///
    /// # Corner Smoothing for Lens Effects
    ///
    /// **Important:** `ConvexLens` and `ConcaveLens` require `corner_smoothing >= 0.5`
    /// to avoid diagonal artifacts. Standard rounded rectangles have curvature
    /// discontinuities that cause visible "pinch" patterns in the refraction.
    ///
    /// Use `.corner_smoothing(0.6)` for squircle corners, or use the
    /// [`Material::refractive_glass()`] preset which includes this automatically.
    ///
    /// # Example
    /// ```ignore
    /// // Optical glass with convex lens (includes corner smoothing)
    /// Material::refractive_glass()
    ///
    /// // Manual setup: strong center magnification, subtle edge refraction
    /// Material::new()
    ///     .corner_smoothing(0.6)  // Required for lens effects!
    ///     .backdrop_blur_simple(1.0, Color::WHITE.with_alpha(0.1))
    ///     .displacement(DisplacementShape::ConvexLens, 0.15, 0.08, 1.5)
    /// ```
    pub fn displacement(
        mut self,
        shape: DisplacementShape,
        strength: f32,
        edge_strength: f32,
        ior: f32,
    ) -> Self {
        self.inner.displacement_shape = shape as u32;
        self.inner.displacement_strength = strength.clamp(0.0, 1.0);
        self.inner.displacement_edge_strength = edge_strength.clamp(0.0, 1.0);
        self.inner.displacement_ior = ior.clamp(1.0, 3.0);

        // Warn if lens effects used without squircle corners (causes diagonal artifacts)
        let is_lens =
            shape == DisplacementShape::ConvexLens || shape == DisplacementShape::ConcaveLens;
        if is_lens && self.inner.corner_smoothing < 0.5 {
            tracing::warn!(
                shape = ?shape,
                "Lens displacement without corner_smoothing >= 0.5 will show diagonal \
                 artifacts. Call .corner_smoothing(0.6) before .displacement() for G2+ \
                 continuous corners."
            );
        }
        self
    }

    // =========================================================================
    // Interaction Ripple & Reveal
    // =========================================================================

    /// Sets interaction ripple data from active ripple instances.
    ///
    /// This is called internally during quad generation — not typically
    /// used directly. Use `View::ripple(color)` to enable ripples on a view.
    ///
    /// # Arguments
    /// * `ripples` - Slice of active ripple instances (max 3)
    /// * `color` - Shared ripple overlay color
    pub fn interaction_ripples(
        mut self,
        ripples: &[crate::ripple::RippleInstance],
        color: Color,
    ) -> Self {
        let count = ripples.len().min(crate::ripple::MAX_RIPPLES_PER_VIEW);
        self.inner.ripple_count = count as u32;
        self.inner.ripple_color = color.into();

        if count > 0 {
            let r = &ripples[0];
            self.inner.ripple_0 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        if count > 1 {
            let r = &ripples[1];
            self.inner.ripple_1 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        if count > 2 {
            let r = &ripples[2];
            self.inner.ripple_2 = [r.origin[0], r.origin[1], r.progress, r.opacity()];
        }
        self
    }

    /// Sets reveal highlight data from active reveal state.
    ///
    /// This is called internally during quad generation — not typically
    /// used directly. Use `View::reveal_highlight(color)` to enable reveal on a view.
    ///
    /// # Arguments
    /// * `reveal` - Active reveal state
    pub fn interaction_reveal(mut self, reveal: &crate::ripple::RevealState) -> Self {
        self.inner.reveal = [
            reveal.position[0],
            reveal.position[1],
            reveal.opacity,
            0.35, // Fixed radius in normalized coordinates
        ];
        self.inner.reveal_color = reveal.color.into();
        self
    }

    // =========================================================================
    // Material Presets
    // =========================================================================

    /// Thick optical glass with every effect enabled: an effects showcase,
    /// not a measured material.
    ///
    /// Where [`glass`](Self::glass) is the measured frosted surface, this is
    /// the complete "thick optical glass" treatment:
    /// - G3-continuous squircle corners (smooth refraction seams)
    /// - Convex-lens refraction — center magnification, Snell edge bending
    /// - Light blur (24px) so content ghosts through instead of frosting out
    /// - Sharp "wet" specular highlights that follow the cursor
    /// - Caustic shadows tinted by the backdrop behind the glass
    /// - Thin light edge
    ///
    /// Pair with
    /// [`Compositor::enable_cursor_smoothing`](crate::Compositor::enable_cursor_smoothing)
    /// so the cursor-driven highlight trails the pointer with fluid inertia
    /// instead of rigid tracking.
    ///
    /// Best for: Premium floating panels, modals, system UI.
    pub fn refractive_glass() -> Self {
        use crate::compositor::BackdropConfig;

        let mut backdrop = BackdropConfig::default()
            .blur_radius(24.0)
            .vibrancy(1.05)
            .brightness(-0.05);
        backdrop.displacement_shape = DisplacementShape::ConvexLens as u32;
        backdrop.displacement_strength = 0.45;
        backdrop.displacement_edge_strength = 0.30;
        backdrop.displacement_ior = 1.45;

        Self::new()
            .corner_smoothing(0.6)
            .backdrop_blur(backdrop)
            .specular(0.75, 8.0)
            .fresnel(0.3)
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Cursor, 0.5)
            .bevel(0.12, 16.0)
            .shadow(20.0, Color::BLACK.with_alpha(0.25), [0.0, 10.0])
            .shadow_mode(ShadowMode::Caustic {
                saturation_boost: 1.15,
                brightness_boost: 0.05,
            })
            .border(1.0, Color::WHITE.with_alpha(0.1))
    }

    /// A measured glass surface: `variant` picks which of the reference's
    /// surfaces, `scheme` its light or dark appearance. Every constant in
    /// the result was fitted to captures of the reference over the probe
    /// suite (`tests/glass_fit.rs`), not set by eye: the interior colour
    /// stage in encoded sRGB, the blur, the edge band, and for the menu
    /// surface the rim band of that same colour stage. The corners are
    /// circular; the shapes carry no light stack and no shadow, because
    /// the reference draws none at rest.
    pub fn glass(variant: GlassVariant, scheme: ColorScheme) -> Self {
        use crate::compositor::BackdropConfig;

        let f = GlassFit::of(variant, scheme);
        let mut backdrop = BackdropConfig::default()
            .blur_radius(f.blur_radius)
            .vibrancy(f.vibrancy)
            .brightness(f.brightness)
            .filter_space(crate::backend::BlendSpace::Srgb);
        if let Some((pull, width)) = f.edge_band {
            backdrop = backdrop.edge_band(pull, width);
        }
        backdrop.glass_fill_color = Color::srgb(f.fill, f.fill, f.fill).with_alpha(f.fill_alpha);
        backdrop.effect_strength = f.effect_strength;
        let grey = f.solid_fallback;
        backdrop = backdrop.with_solid_fallback(Color::rgb(grey, grey, grey));
        if let Some(rim) = f.rim {
            backdrop = backdrop.rim(
                rim.width,
                Color::srgb(rim.fill, rim.fill, rim.fill).with_alpha(rim.fill_alpha),
                rim.brightness,
            );
        }

        let material = Self::new().corner_smoothing(0.0).backdrop_blur(backdrop);
        match f.halo {
            Some(h) => material.shadow(
                h.softness,
                Color::srgb(h.color, h.color, h.color).with_alpha(h.alpha),
                [0.0, 0.0],
            ),
            None => material,
        }
    }

    /// Apply a tint color to glass.
    ///
    /// The tint is overlaid on the fully-processed glass surface. Works with
    /// any glass preset.
    ///
    /// # Example
    ///
    /// ```ignore
    /// Material::glass(GlassVariant::Regular, ColorScheme::Light)
    ///     .glass_tint(Color::linear(0.2, 0.4, 0.9, 0.3))
    /// ```
    pub fn glass_tint(mut self, color: Color) -> Self {
        self.inner.backdrop_tint = color.into();
        self
    }

    /// Lighter optical glass with moderate convex-lens magnification and no drop shadow.
    ///
    /// Subtler refraction (`0.15` vs [`refractive_glass`](Self::refractive_glass)'s
    /// `0.45`) with tighter blur (`16px`) so backdrop detail stays legible behind
    /// interactive controls or hero accents.
    ///
    /// Best for: Featured cards, interactive elements, game UI
    pub fn glass_lens() -> Self {
        use crate::compositor::BackdropConfig;

        let mut backdrop = BackdropConfig::default()
            .blur_radius(16.0) // Less blur to show displacement
            .vibrancy(1.05)
            .brightness(-0.02);
        backdrop.displacement_shape = DisplacementShape::ConvexLens as u32;
        backdrop.displacement_strength = 0.15; // More visible center magnification
        backdrop.displacement_edge_strength = 0.10; // Visible edge refraction
        backdrop.displacement_ior = 1.45;
        backdrop.corner_smoothing = 0.6; // G2 corners for smooth normals

        Self::new()
            .corner_smoothing(0.6)
            .backdrop_blur(backdrop)
            .specular(0.4, 16.0)
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Cursor, 0.3)
            .bevel(0.1, 16.0)
            .border(1.0, Color::WHITE.with_alpha(0.12))
    }

    /// Subtle optical glass for smaller UI elements.
    ///
    /// Even more minimal for buttons, chips, and compact controls.
    pub fn glass_subtle() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::frosted_glass())
            .bevel(0.1, 12.0)
            .border(0.5, Color::WHITE.with_alpha(0.08))
    }

    /// Holographic projection effect.
    ///
    /// Subtle rim lighting with animated shimmer for sci-fi aesthetics.
    /// No bevel depth (holograms are projected light, not physical).
    ///
    /// Best for: Game HUDs, sci-fi interfaces, floating displays
    pub fn holographic() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(
                BackdropConfig::default()
                    .blur_radius(8.0)
                    .vibrancy(1.2)
                    .brightness(0.05),
            )
            .specular(0.35, 16.0) // Subtle rim, tighter highlight
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Animated, 0.4)
            .surface_effect(SurfaceEffect::Shimmer, 0.1) // Subtle shimmer effect
            .surface_effect_chromatic(1.3)
            .surface_effect_speed(1.5)
            .border(1.0, Color::linear(0.4, 0.8, 1.0, 0.4))
    }

    /// Energy shield / force field effect.
    ///
    /// Animated glow with edge emphasis. Perfect for
    /// damage indicators, shields, and protective barriers.
    ///
    /// Best for: Shield indicators, force fields, magic barriers
    pub fn energy_field() -> Self {
        Self::new()
            .specular(0.4, 12.0)
            .light_position(0.5, 0.5) // Center light
            .bevel(0.25, 16.0) // Edge glow via bevel
            .dynamic_lighting(LightingMode::Animated, 0.5)
            .surface_effect(SurfaceEffect::Pulse, 0.15) // Pulsing force field
            .surface_effect_chromatic(1.5)
            .surface_effect_speed(1.0)
            .border(2.0, Color::linear(0.3, 0.7, 1.0, 0.5))
    }

    /// Machined aluminum / brushed metal.
    ///
    /// Subtle metallic highlights with beveled edges.
    /// No backdrop blur (opaque metal).
    ///
    /// Best for: Audio knobs, hardware controls, premium buttons
    pub fn machined_metal() -> Self {
        Self::new()
            .specular(0.25, 32.0) // Subtle, tight metallic highlight
            .light_position(0.3, 0.1) // Top-left light (studio lighting)
            .bevel(0.3, 6.0) // Subtle bevel
            .dynamic_lighting(LightingMode::Cursor, 0.15)
    }

    /// Recessed display panel.
    ///
    /// VU meters, LCD displays, and status indicators that appear
    /// sunken behind protective glass.
    ///
    /// Best for: Meters, gauges, embedded displays
    pub fn recessed_display() -> Self {
        Self::new()
            .specular(0.15, 24.0) // Very subtle glass reflection
            .light_position(0.5, 0.0)
            .bevel(0.4, 12.0) // Deep recess
            .bevel_color(Color::linear(0.0, 0.0, 0.0, 0.6))
            .border(1.5, Color::linear(0.25, 0.25, 0.25, 1.0))
    }

    /// Touch-responsive surface for kiosks and embedded devices.
    ///
    /// Cursor-responsive highlight for tactile-like feedback before
    /// the user even touches the screen.
    ///
    /// Best for: Kiosk buttons, smart appliance controls, touch panels
    pub fn touch_surface() -> Self {
        Self::new()
            .specular(0.2, 20.0) // Subtle highlight
            .light_position(0.5, 0.0)
            .bevel(0.15, 10.0)
            .dynamic_lighting(LightingMode::Cursor, 0.4)
    }

    /// Pressed/active state for touch surfaces.
    ///
    /// Deeper bevel and shifted lighting to indicate activation.
    pub fn touch_surface_pressed() -> Self {
        Self::new()
            .specular(0.15, 20.0)
            .light_position(0.5, 0.2) // Light moves down
            .bevel(0.25, 12.0) // Deeper press
            .dynamic_lighting(LightingMode::Static, 0.0)
    }

    /// Window title bar with polished chrome look.
    ///
    /// Subtle specular across the top edge, minimal depth.
    ///
    /// Best for: Window decorations, toolbars, headers
    pub fn chrome_bar() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::default().blur_radius(20.0))
            .specular(0.2, 28.0) // Subtle, tight highlight
            .light_position(0.5, 0.0)
            .bevel(0.08, 3.0)
    }

    /// Modal dialog with depth separation.
    ///
    /// Stronger backdrop blur and bevel to visually separate from content.
    ///
    /// Best for: Dialogs, alerts, security prompts
    pub fn modal_panel() -> Self {
        use crate::compositor::BackdropConfig;
        Self::new()
            .backdrop_blur(BackdropConfig::default().blur_radius(40.0).brightness(-0.1))
            .specular(0.15, 24.0) // Very subtle top highlight
            .light_position(0.5, 0.0)
            .bevel(0.2, 16.0)
            .border(1.0, Color::WHITE.with_alpha(0.1))
    }

    /// Active data indicator with animated response.
    ///
    /// For real-time data that should draw attention.
    ///
    /// Best for: Live charts, streaming indicators, active connections
    pub fn live_data() -> Self {
        Self::new()
            .specular(0.2, 18.0) // Subtle animated highlight
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Animated, 0.25)
    }

    /// Uniform-zoom backdrop magnifier (loupe) sampling the scene at `offset`
    /// logical pixels from this element's center and zooming by `scale` (≥ 1.0).
    ///
    /// Captures at full physical resolution with blur disabled, so a `View`
    /// with `Shape::Ellipse` or rounded corners, a border, and a shadow renders
    /// directly as a touch selection loupe.
    pub fn magnifier(scale: f32, offset: [f32; 2]) -> Self {
        Self::new().backdrop_blur(crate::compositor::BackdropConfig::magnifier(scale, offset))
    }

    /// Returns true if this material uses UV displacement effects.
    ///
    /// Displacement requires the compositor's composite pass to run,
    /// so quads with displacement need the backdrop flag set.
    pub fn has_displacement(&self) -> bool {
        self.inner.displacement_shape != 0
    }

    /// Returns true when this material's lighting reacts to cursor position.
    #[inline]
    pub fn is_cursor_reactive(&self) -> bool {
        self.inner.is_cursor_reactive()
    }

    /// Returns true when this material's lighting or surface effect animates with time.
    #[inline]
    pub fn is_time_animated(&self) -> bool {
        self.inner.is_time_animated()
    }

    /// Returns the backdrop blur radius in pixels, or `0.0` when backdrop
    /// blur is disabled.
    pub fn backdrop_blur_radius(&self) -> f32 {
        if self.inner.backdrop_blur_enabled != 0 {
            self.inner.backdrop_blur_radius
        } else {
            0.0
        }
    }

    /// Converts the builder to the bare GPU representation.
    ///
    /// `build()` is for shadowless materials and the direct/dynamic buffer path.
    /// `QuadMaterial` has no shadow representation, so a material carrying
    /// box-shadows cannot be built directly — it returns
    /// [`MaterialError::ShadowsRequireCache`]. Interning shadows requires a
    /// [`MaterialCache`]; add such a material via
    /// [`get_or_insert`](MaterialCache::get_or_insert) instead.
    ///
    /// # Errors
    ///
    /// Returns [`MaterialError::ShadowsRequireCache`] if the builder carries any
    /// box-shadows (set via [`shadow`](Self::shadow) / [`box_shadow`](Self::box_shadow)).
    pub fn build(self) -> Result<QuadMaterial, MaterialError> {
        if !self.shadows.is_empty() {
            return Err(MaterialError::ShadowsRequireCache);
        }
        Ok(self.inner)
    }
}
