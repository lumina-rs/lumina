//! Gradient, material, distortion, interaction, outline, and HDR builders on [`Style`](super::Style).

use super::*;

impl Style {
    // === Gradient Builders ===

    /// Sets a linear gradient background.
    ///
    /// When enabled, the gradient replaces the solid background color. The gradient
    /// interpolates linearly between the start and end colors.
    ///
    /// # Arguments
    ///
    /// * `start` - Starting color of the gradient
    /// * `end` - Ending color of the gradient
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Red to blue horizontal gradient
    /// Style::new()
    ///     .gradient(Color::RED, Color::BLUE);
    ///
    /// // Sunset gradient at 45 degrees
    /// Style::new()
    ///     .gradient(Color::linear_rgb(1.0, 0.6, 0.2), Color::linear_rgb(0.8, 0.2, 0.4))
    ///     .gradient_angle_degrees(45.0);
    /// ```
    #[inline]
    pub fn gradient(mut self, start: Color, end: Color) -> Self {
        let fx = self.effects_mut();
        fx.gradient_start = start;
        fx.gradient_end = end;
        fx.gradient_enabled = true;
        fx.gradient_conic = false;
        self
    }

    /// Sets the gradient angle in radians.
    ///
    /// - 0.0: Left to right
    /// - PI/2: Top to bottom
    /// - PI: Right to left
    /// - 3*PI/2: Bottom to top
    #[inline]
    pub fn gradient_angle(mut self, radians: f32) -> Self {
        self.effects_mut().gradient_angle = radians;
        self
    }

    /// Sets the gradient angle in degrees.
    ///
    /// - 0: Left to right
    /// - 90: Top to bottom
    /// - 180: Right to left
    /// - 270: Bottom to top
    #[inline]
    pub fn gradient_angle_degrees(mut self, degrees: f32) -> Self {
        self.effects_mut().gradient_angle = degrees * std::f32::consts::PI / 180.0;
        self
    }

    /// Sets a conic (angular/sweep) gradient from `start` to `end`.
    ///
    /// The gradient sweeps angularly around the element center. Use
    /// `gradient_angle()` to offset the starting position (default: top).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Style, Color};
    ///
    /// // Spinner trail: transparent → blue sweeping from top
    /// Style::new()
    ///     .conic_gradient(Color::TRANSPARENT, Color::hex(0x007AFF))
    ///     .size(24.0, 24.0);
    /// ```
    #[inline]
    pub fn conic_gradient(mut self, start: Color, end: Color) -> Self {
        let fx = self.effects_mut();
        fx.gradient_start = start;
        fx.gradient_end = end;
        fx.gradient_enabled = true;
        fx.gradient_conic = true;
        self
    }

    /// Sets the interpolation color space for the simple 2-color gradient.
    ///
    /// Mirrors CSS `linear-gradient(in <space>, …)`:
    /// - [`ColorSpace::LinearSrgb`](crate::ColorSpace::LinearSrgb) — linear
    ///   light (CSS `in srgb-linear`; the default)
    /// - [`ColorSpace::Srgb`](crate::ColorSpace::Srgb) — gamma-encoded (CSS
    ///   `in srgb`, the browser default; use for verbatim CSS ports)
    /// - [`ColorSpace::Oklab`](crate::ColorSpace::Oklab) — perceptually
    ///   uniform (CSS `in oklab`)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // CSS: linear-gradient(in srgb, black, white)
    /// Style::new()
    ///     .gradient(Color::BLACK, Color::WHITE)
    ///     .gradient_color_space(ColorSpace::Srgb);
    /// ```
    #[inline]
    pub fn gradient_color_space(mut self, space: crate::backend::gradients::ColorSpace) -> Self {
        self.effects_mut().gradient_color_space = space;
        self
    }

    /// Disables the gradient, reverting to solid background color.
    #[inline]
    pub fn no_gradient(mut self) -> Self {
        if let Some(fx) = self.effects.as_deref_mut() {
            fx.gradient_enabled = false;
        }
        self
    }

    /// Sets an advanced multi-stop gradient from a GradientBuffer.
    ///
    /// Advanced gradients support:
    /// - Any number of color stops
    /// - Linear, radial, and conic types
    /// - Perceptual Oklab color interpolation
    /// - Tile modes (clamp, repeat, mirror)
    /// - Per-stop easing
    ///
    /// # Arguments
    ///
    /// * `gradient_id` - ID returned by [`GradientBuffer::add()`](crate::GradientBuffer::add)
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Style, Color};
    ///
    /// // Create a sunset gradient
    /// let sunset = Gradient::linear(45.0)
    ///     .stop(Color::hex("#FF6B6B"), 0.0)
    ///     .stop(Color::hex("#FFE66D"), 0.5)
    ///     .stop(Color::hex("#845EC2"), 1.0)
    ///     .in_oklab()
    ///     .build();
    ///
    /// // Add to gradient buffer and use in style
    /// let gradient_id = compositor.gradients_mut()
    ///     .expect("compositor initialized")
    ///     .add(sunset);
    ///
    /// Style::new()
    ///     .advanced_gradient(gradient_id)
    ///     .corner_radius(Radius::Xl)
    /// ```
    #[inline]
    pub fn advanced_gradient(mut self, gradient_id: u32) -> Self {
        let fx = self.effects_mut();
        fx.advanced_gradient_id = gradient_id;
        fx.gradient_enabled = true;
        self
    }

    /// Sets an inline multi-stop gradient that is auto-registered during rendering.
    ///
    /// Unlike [`advanced_gradient()`](Self::advanced_gradient), this does not require
    /// pre-registering with a [`GradientBuffer`](crate::GradientBuffer). The gradient
    /// definition is stored on the style and automatically registered when the quad
    /// is converted to a GPU instance.
    ///
    /// This is the preferred way to use multi-stop gradients in widgets and
    /// declarative UI code that doesn't have direct compositor access.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Gradient, Style, Color};
    ///
    /// let hue_spectrum = Gradient::linear(0.0)
    ///     .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
    ///     .stop(Color::srgb(1.0, 1.0, 0.0), 0.166)
    ///     .stop(Color::srgb(0.0, 1.0, 0.0), 0.333)
    ///     .stop(Color::srgb(0.0, 1.0, 1.0), 0.5)
    ///     .stop(Color::srgb(0.0, 0.0, 1.0), 0.666)
    ///     .stop(Color::srgb(1.0, 0.0, 1.0), 0.833)
    ///     .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
    ///     .build();
    ///
    /// Style::new()
    ///     .inline_gradient(hue_spectrum)
    ///     .height(14.0)
    /// ```
    #[inline]
    pub fn inline_gradient(
        mut self,
        gradient: crate::backend::gradients::GradientDefinition,
    ) -> Self {
        let fx = self.effects_mut();
        fx.inline_gradient = Some(Box::new(gradient));
        fx.gradient_enabled = true;
        self
    }

    /// Promotes the simple 2-color gradient to a full `GradientDefinition`
    /// when it needs a non-default interpolation space.
    ///
    /// The GPU's simple gradient path only mixes in linear light; Oklab and
    /// gamma-sRGB interpolation live in the multi-stop sampler, so those
    /// spaces route through it as an equivalent 2-stop definition. Returns
    /// `None` when the simple path already renders this gradient correctly,
    /// or when an advanced/inline gradient takes precedence.
    ///
    /// Under gamma compositing (`blend_space == Srgb`) an unset gradient
    /// space follows the blend space: browsers interpolate default CSS
    /// gradients on encoded values, so that is what "default" means there.
    /// Advanced and inline gradients keep their explicitly authored spaces.
    pub(crate) fn promoted_simple_gradient(
        &self,
        blend_space: crate::backend::BlendSpace,
    ) -> Option<crate::backend::gradients::GradientDefinition> {
        use crate::backend::gradients::{ColorSpace, Gradient};

        let fx = self.effects.as_deref()?;
        let space = if fx.gradient_color_space == ColorSpace::LinearSrgb && !blend_space.is_linear()
        {
            ColorSpace::Srgb
        } else {
            fx.gradient_color_space
        };

        if !fx.gradient_enabled
            || space == ColorSpace::LinearSrgb
            || fx.advanced_gradient_id > 0
            || fx.inline_gradient.is_some()
        {
            return None;
        }

        let base = if fx.gradient_conic {
            // The simple conic path sweeps clockwise from 12 o'clock (-y),
            // while the multi-stop sampler measures clockwise from +x:
            // shift by -PI/2 so angle 0 lands at 12 o'clock on both paths.
            Gradient::conic()
                .start_angle((fx.gradient_angle - std::f32::consts::FRAC_PI_2).to_degrees())
        } else {
            Gradient::linear(fx.gradient_angle.to_degrees())
        };

        let graded = match space {
            ColorSpace::Oklab => base.in_oklab(),
            ColorSpace::Srgb => base.in_srgb(),
            // Unreachable: the guard above returned for the default space.
            ColorSpace::LinearSrgb => return None,
        };

        Some(
            graded
                .stop(fx.gradient_start, 0.0)
                .stop(fx.gradient_end, 1.0)
                .build(),
        )
    }

    // === Material Builders ===

    /// Applies a texture overlay with the specified blend factor.
    ///
    /// - `texture`: The texture to apply
    /// - `mix`: Blend factor (0.0 = pure color, 1.0 = pure texture)
    #[inline]
    pub fn texture(mut self, texture: TextureId, mix: f32) -> Self {
        let fx = self.effects_mut();
        fx.texture = texture;
        fx.texture_mix = mix;
        self
    }

    /// Applies a grunge/overlay texture with partial opacity.
    ///
    /// This is optimized for textures with alpha channels that act as masks.
    /// The texture's alpha modulates the final opacity for worn/damaged effects.
    #[inline]
    pub fn grunge_texture(mut self, texture: TextureId, intensity: f32) -> Self {
        let fx = self.effects_mut();
        fx.texture = texture;
        fx.texture_mix = intensity;
        self
    }

    /// Sets texture tiling scale.
    ///
    /// Values > 1.0 tile the texture, values < 1.0 stretch it.
    #[inline]
    pub fn texture_scale(mut self, scale_x: f32, scale_y: f32) -> Self {
        self.effects_mut().texture_scale = [scale_x, scale_y];
        self
    }

    /// Sets uniform texture tiling scale.
    #[inline]
    pub fn texture_tile(mut self, scale: f32) -> Self {
        self.effects_mut().texture_scale = [scale, scale];
        self
    }

    /// Enables or disables template rendering for the texture.
    ///
    /// In template mode, the texture's alpha channel acts as a stencil for the
    /// fill color: `output.rgb = fill_color.rgb`, `output.a = fill_color.a * texture.a`.
    /// This enables icon tinting — rasterize an SVG once in white, then tint to
    /// any color at render time via `background()`.
    #[inline]
    pub fn texture_template(mut self, template: bool) -> Self {
        self.effects_mut().texture_is_template = template;
        self
    }

    /// Sets how an image texture maps to the view's layout box.
    ///
    /// See [`ImageFit`] for available modes (Cover, Contain, Fill, ScaleDown).
    #[inline]
    pub fn image_fit(mut self, fit: ImageFit) -> Self {
        self.effects_mut().image_fit = fit;
        self
    }

    /// Sets the texture array layer index.
    ///
    /// When using [`TextureArray`](crate::backend::TextureArray) for batched rendering of many same-sized textures,
    /// this specifies which layer (texture) to sample.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create array for icons
    /// let icons = TextureArray::new(&device, layout, 32, 32, 256, Some("Icons"));
    /// let sword_layer = icons.add(&queue, &sword_pixels)?;
    /// let shield_layer = icons.add(&queue, &shield_pixels)?;
    ///
    /// // Use layers in quads
    /// let sword_quad = Quad::new()
    ///     .with_texture_layer(sword_layer, 1.0);
    /// ```
    #[inline]
    pub fn texture_layer(mut self, layer: u32) -> Self {
        self.effects_mut().texture_layer = layer;
        self
    }

    // === Distortion Builders ===

    /// Sets SDF distortion for wobbly/hand-painted edges.
    ///
    /// - 0.0: Crisp, mathematically perfect edges
    /// - 0.5-2.0: Subtle organic wobble
    /// - 3.0+: Pronounced hand-drawn effect
    #[inline]
    pub fn distortion(mut self, strength: f32) -> Self {
        self.effects_mut().distortion = strength;
        self
    }

    /// Alias for distortion - creates hand-painted edge effect.
    #[inline]
    pub fn wobbly_edges(mut self, strength: f32) -> Self {
        self.effects_mut().distortion = strength;
        self
    }

    // === Interaction Builders ===

    /// Sets the cursor style when hovering over this view.
    ///
    /// The cursor changes when the pointer hovers over a view, providing
    /// visual feedback about interactive elements.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Clickable button
    /// Style::new()
    ///     .cursor(CursorStyle::Pointer)
    ///     .background(Color::BLUE);
    ///
    /// // Text input field
    /// Style::new()
    ///     .cursor(CursorStyle::Text);
    ///
    /// // Resize handle
    /// Style::new()
    ///     .cursor(CursorStyle::EwResize);
    /// ```
    #[inline]
    pub const fn cursor(mut self, cursor: CursorStyle) -> Self {
        self.cursor = cursor;
        self
    }

    /// Disables pointer events for this view.
    ///
    /// When disabled, this view does not participate in hit testing.
    /// Pointer events pass through to views behind it. This is useful
    /// for visual-only elements like decorations or overlays that
    /// shouldn't block interaction with underlying content.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Visual decoration that doesn't block clicks
    /// Style::new()
    ///     .pointer_events_none()
    ///     .background(Color::RED.with_alpha(0.5));
    ///
    /// // Scrollbar track that lets parent handle events
    /// Style::new()
    ///     .pointer_events_none()
    ///     .background(Color::BLACK.with_alpha(0.1));
    /// ```
    #[inline]
    pub const fn pointer_events_none(mut self) -> Self {
        self.pointer_events = false;
        self
    }

    /// Enables or disables pointer events for this view.
    ///
    /// See [`pointer_events_none`](Self::pointer_events_none) for details.
    #[inline]
    pub const fn pointer_events(mut self, enabled: bool) -> Self {
        self.pointer_events = enabled;
        self
    }

    /// Expands this view's pointer hit-test target outward on all four edges
    /// by `all` logical pixels without changing layout or painted geometry.
    ///
    /// Useful for thin draggable dividers, resize handles, or small icon
    /// buttons that need an ergonomic grab area larger than their visual size.
    /// Negative or non-finite values clamp to `0.0`.
    ///
    /// Hit slop is scaled with the view's rendered scale and remains bounded
    /// by any clipping ancestor (`Overflow::Hidden` / `Overflow::Scroll`) and
    /// the viewport. To ensure the expanded zone takes priority over later
    /// siblings at the same level, pair it with a higher [`z_index`](Self::z_index).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // 1px visual divider with an 8px horizontal grab target (±3.5px)
    /// Style::new()
    ///     .width(1.0)
    ///     .hit_slop_vh(0.0, 3.5)
    ///     .z_index(1.0)
    /// ```
    #[inline]
    pub fn hit_slop(self, all: f32) -> Self {
        self.hit_slop_edges(all, all, all, all)
    }

    /// Expands this view's pointer hit-test target symmetrically along the
    /// vertical (top/bottom) and horizontal (left/right) axes in logical
    /// pixels without changing layout or painted geometry.
    ///
    /// Negative or non-finite values clamp to `0.0`. See
    /// [`hit_slop`](Self::hit_slop) for clipping and stacking semantics.
    #[inline]
    pub fn hit_slop_vh(self, vertical: f32, horizontal: f32) -> Self {
        self.hit_slop_edges(vertical, horizontal, vertical, horizontal)
    }

    /// Expands this view's pointer hit-test target outward per edge
    /// (`top`, `right`, `bottom`, `left`) in logical pixels without changing
    /// layout or painted geometry.
    ///
    /// Negative or non-finite values clamp to `0.0`. See
    /// [`hit_slop`](Self::hit_slop) for clipping and stacking semantics.
    #[inline]
    pub fn hit_slop_edges(mut self, top: f32, right: f32, bottom: f32, left: f32) -> Self {
        let sanitize = |v: f32| if v.is_finite() { v.max(0.0) } else { 0.0 };
        let insets = [
            sanitize(top),
            sanitize(right),
            sanitize(bottom),
            sanitize(left),
        ];
        if insets == [0.0; 4] && self.insets.is_none() {
            return self;
        }
        self.insets_mut().hit_slop = insets;
        self
    }

    /// Returns this view's outward pointer hit-test expansion
    /// `[top, right, bottom, left]` in logical pixels (`[0.0; 4]` by default).
    #[inline]
    pub fn hit_slop_insets(&self) -> [f32; 4] {
        self.insets.as_deref().map_or([0.0; 4], |i| i.hit_slop)
    }

    /// Makes this view and its entire subtree inert (non-interactive).
    ///
    /// An inert subtree is rendered normally but receives no pointer events,
    /// scroll events, or keyboard focus. Unlike [`pointer_events_none`](Self::pointer_events_none),
    /// which only skips the view itself, `inert` cascades to all descendants.
    ///
    /// This is useful for rendering real widgets purely for visual fidelity
    /// (e.g., a design tool canvas) without their internal handlers interfering.
    ///
    /// ```ignore
    /// // Render a widget tree that looks real but can't be interacted with
    /// View::new()
    ///     .style(Style::new().inert())
    ///     .child(interactive_widget_tree)
    /// ```
    #[inline]
    pub const fn inert(mut self) -> Self {
        self.inert = true;
        self
    }

    /// Sets whether this view and its entire subtree are inert.
    ///
    /// See [`inert`](Self::inert) for details.
    #[inline]
    pub const fn set_inert(mut self, inert: bool) -> Self {
        self.inert = inert;
        self
    }

    /// Keeps scrolls that begin inside this view from chaining to scrollers
    /// above it.
    ///
    /// A scroll the scrollers under the pointer decline climbs to the next
    /// scroller up the tree; this ends the climb here. The equivalent of CSS
    /// `overscroll-behavior: contain`.
    ///
    /// ```ignore
    /// // A dialog's list stops at its end instead of scrolling the page.
    /// View::new()
    ///     .style(Style::new().contain_scroll())
    ///     .child(long_list)
    /// ```
    #[inline]
    pub const fn contain_scroll(mut self) -> Self {
        self.contain_scroll = true;
        self
    }

    /// Sets whether scrolls stay inside this view. See
    /// [`contain_scroll()`](Self::contain_scroll).
    #[inline]
    pub const fn set_contain_scroll(mut self, contain: bool) -> Self {
        self.contain_scroll = contain;
        self
    }

    // === Ripple & Reveal Builders ===

    /// Enables a Material Design-style ripple effect on pointer interaction.
    ///
    /// The ripple originates from the click/touch point and expands to fill
    /// the view's bounds, clipped by the element's shape.
    ///
    /// # Arguments
    /// * `color` - Ripple overlay color (typically `theme.text.with_alpha(0.12)`)
    #[inline]
    pub fn ripple(mut self, color: Color) -> Self {
        self.effects_mut().ripple_color = Some(color);
        self
    }

    /// Enables a Windows Fluent-style reveal highlight on hover.
    ///
    /// A soft radial gradient follows the pointer position continuously,
    /// fading when the pointer leaves. Creates interactive, touch-responsive surfaces.
    ///
    /// # Arguments
    /// * `color` - Reveal overlay color (typically `theme.text.with_alpha(0.08)`)
    #[inline]
    pub fn reveal_highlight(mut self, color: Color) -> Self {
        self.effects_mut().reveal_color = Some(color);
        self
    }

    // === Outline Builders ===

    /// Sets the outline (focus ring) properties.
    ///
    /// Outlines render outside the element bounds, similar to CSS `outline`.
    /// Unlike borders, outlines don't affect layout and are commonly used
    /// for focus indicators.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // Focus ring for accessibility
    /// Style::new()
    ///     .outline(2.0, Color::hex(0x3B82F6));
    ///
    /// // Thick outline with custom offset
    /// Style::new()
    ///     .outline(3.0, Color::WHITE)
    ///     .outline_offset(4.0);
    /// ```
    #[inline]
    pub fn outline(mut self, width: f32, color: Color) -> Self {
        let fx = self.effects_mut();
        fx.outline_width = width;
        fx.outline_color = color;
        self
    }

    /// Sets the outline width.
    #[inline]
    pub fn outline_width(mut self, width: f32) -> Self {
        self.effects_mut().outline_width = width;
        self
    }

    /// Sets the outline color.
    #[inline]
    pub fn outline_color(mut self, color: Color) -> Self {
        self.effects_mut().outline_color = color;
        self
    }

    /// Sets the gap between element border and outline.
    ///
    /// A positive value creates space between the element and its outline.
    /// Defaults to 0.0: the outline hugs the element's edge.
    #[inline]
    pub fn outline_offset(mut self, offset: f32) -> Self {
        self.effects_mut().outline_offset = offset;
        self
    }

    // === HDR Builders ===

    /// Marks this view as containing HDR content.
    ///
    /// HDR views can contain color values > 1.0 that flow through the
    /// Rgba16Float compositor intermediate and are tone-mapped at the
    /// final output stage. Standard UI views (widgets, text, panels)
    /// don't need this — their values stay in `[0,1]`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // HDR image preview panel
    /// Style::new()
    ///     .hdr_content(true)
    ///     .exposure(1.5)
    /// ```
    #[inline]
    pub fn hdr_content(mut self, enabled: bool) -> Self {
        self.effects_mut().hdr_content = enabled;
        self
    }

    /// Sets per-view exposure adjustment in EV stops.
    ///
    /// Applied as `color *= pow(2.0, ev)` in the fragment shader before
    /// compositing. 0.0 = no change, +1.0 = double brightness,
    /// -1.0 = half brightness.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev`
    /// sets the baseline, and this shifts relative to it.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Bright accent element (1 stop brighter)
    /// Style::new()
    ///     .hdr_content(true)
    ///     .exposure(1.0)
    ///     .background(Color::linear(2.0, 0.5, 0.1, 1.0))
    /// ```
    #[inline]
    pub fn exposure(mut self, ev: f32) -> Self {
        self.effects_mut().exposure = ev;
        self
    }
}
