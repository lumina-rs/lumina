//! Raster buffer preparation (plain, styled, rich, per-char) and measurement.

use cosmic_text::Buffer;

use super::*;

/// Result of preparing a plain raster text run: monochrome mask glyphs and
/// RGBA color glyphs separated into their respective lanes.
pub(crate) struct PreparedPlainText {
    pub mask: Vec<TextInstance>,
    pub color: Vec<TextInstance>,
}

/// Result of preparing a styled raster text run: styled mask glyphs (outline /
/// shadow) and unstyled RGBA color glyphs (carrying only transform and alpha).
pub(crate) struct PreparedStyledText {
    pub styled: Vec<StyledTextInstance>,
    pub color: Vec<TextInstance>,
}

/// `glyphs`, one instance each, repeated a layer at a time in the order a run
/// in `style` paints them.
pub(super) fn in_paint_order<T: Copy>(
    glyphs: &[T],
    style: &TextStyle,
    on_layer: impl Fn(T, GlyphLayer) -> T,
) -> Vec<T> {
    let on_layer = &on_layer;
    style
        .layers()
        .flat_map(|layer| glyphs.iter().map(move |&glyph| on_layer(glyph, layer)))
        .collect()
}

impl TextRenderer {
    /// Prepares text for rendering by rasterizing glyphs and uploading to the atlas.
    ///
    /// Returns a list of TextInstance quads ready for GPU rendering. All coordinates
    /// in the returned instances are in **logical pixels**, matching the position
    /// parameter. The compositor will handle scaling to physical pixels.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Atlas Residency
    ///
    /// The instances hold their glyphs' places in `atlas`, which keeps them
    /// only through the frame they were prepared in: after
    /// [`GlyphAtlas::end_frame`], which the compositor calls at the end of each
    /// render call, a full atlas may give those places to another frame's
    /// glyphs. Prepare instances in each frame that draws them.
    ///
    /// A glyph is left out only when the glyphs one frame draws fill the atlas
    /// at its maximum size, or the glyph alone is larger than it; the
    /// compositor counts it as [`Dropped::Glyph`](crate::Dropped::Glyph), and
    /// it is rasterized once, not every frame it is missing. Animating size
    /// with [`TextTransform::scaled()`] rather than font size keeps that set
    /// small.
    ///
    /// # Large Text
    ///
    /// A glyph drawn larger than
    /// [`MAX_RASTER_PX_PER_EM`](super::MAX_RASTER_PX_PER_EM) device pixels
    /// per em is not rasterized at its size: its instance draws the raster of
    /// that size, stretched, so its `size` is larger than the texels its `uv`
    /// spans. The compositor counts it as
    /// [`Degraded::Glyph`](crate::Degraded::Glyph).
    pub fn prepare_buffer(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        self.prepare_buffer_spaced(buffer, atlas, queue, position, color, 0.0)
    }

    /// The glyph `key` in `atlas`, rasterized and inserted when the atlas does
    /// not hold it.
    ///
    /// `None` for a glyph with no texels, such as a space, and for one the
    /// atlas has no room for, which counts toward the skipped glyphs. A glyph
    /// the atlas refused is not rasterized again while it has no room. A glyph
    /// with no texels is rasterized again each time it is asked for: finding
    /// it empty costs about what drawing a held glyph does.
    pub(super) fn atlas_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        key: GlyphKey,
    ) -> Option<AtlasGlyph> {
        match self.resolve_glyph(atlas, None, queue, key)? {
            ResolvedGlyph::Mask(glyph) | ResolvedGlyph::Color(glyph) => Some(glyph),
        }
    }

    /// Resolves `key` into either the mask atlas or (when `color_atlas` is
    /// provided and the glyph produces color pixels) the RGBA color atlas.
    pub(super) fn resolve_glyph(
        &mut self,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        key: GlyphKey,
    ) -> Option<ResolvedGlyph> {
        if let Some(glyph) = atlas.get(&key) {
            return Some(ResolvedGlyph::Mask(glyph));
        }
        if let Some(ca) = color_atlas.as_deref_mut()
            && let Some(glyph) = ca.get(&key.glyph)
        {
            return Some(ResolvedGlyph::Color(glyph));
        }
        if atlas.refuses(&key)
            || color_atlas
                .as_deref_mut()
                .is_some_and(|ca| ca.refuses(&key.glyph))
        {
            self.skipped_glyphs += 1;
            return None;
        }
        let image = self.rasterizer.image(&mut self.font_system, key)?;
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        if image.content == cosmic_text::SwashContent::Color
            && let Some(ca) = color_atlas
        {
            self.glyphs_rasterized += 1;
            let pixels = match image.source {
                swash::scale::Source::ColorOutline(_) => {
                    srgb_premul_to_linear_premul_srgb(&image.data)
                }
                _ => straight_srgb_to_linear_premul_srgb(&image.data),
            };
            return match ca.insert(queue, key.glyph, placement, &pixels) {
                Ok(glyph) => Some(ResolvedGlyph::Color(glyph)),
                Err(_) => {
                    self.skipped_glyphs += 1;
                    None
                }
            };
        }
        self.glyphs_rasterized += 1;
        match atlas.insert(queue, key, placement, &coverage(image)) {
            Ok(glyph) => Some(ResolvedGlyph::Mask(glyph)),
            Err(_) => {
                self.skipped_glyphs += 1;
                None
            }
        }
    }

    /// Prepares text for rendering with letter spacing applied.
    ///
    /// Like [`prepare_buffer`](Self::prepare_buffer) but with an additional
    /// `letter_spacing` (in logical pixels): each glyph moves right by its
    /// index in the line times the spacing, spaces counted, as layout
    /// measures a spaced line.
    pub fn prepare_buffer_spaced(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        letter_spacing: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_rich_spaced(
            buffer,
            atlas,
            None,
            queue,
            position,
            color,
            letter_spacing,
            &crate::text::spans::ResolvedSpans::default(),
        )
        .mask
    }

    /// Prepares plain raster glyph instances, resolving per-glyph span colors
    /// from `resolved` via each glyph's `metadata` slot and routing RGBA color
    /// glyphs into `color_atlas` when provided.
    pub(crate) fn prepare_buffer_rich_spaced(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        letter_spacing: f32,
        resolved: &crate::text::spans::ResolvedSpans,
    ) -> PreparedPlainText {
        let mut mask = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let spacing_offset = glyph_index as f32 * letter_spacing;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, color)
                } else {
                    color
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        mask.push(TextInstance::new(
                            quad.position,
                            quad.size,
                            quad.uv,
                            glyph_color,
                        ));
                    }
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        color_instances.push(TextInstance::new(
                            quad.position,
                            quad.size,
                            quad.uv,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                        ));
                    }
                }
            }
        }

        PreparedPlainText {
            mask,
            color: color_instances,
        }
    }

    /// Prepares text for rendering with affine transforms.
    ///
    /// Similar to [`prepare_buffer`](Self::prepare_buffer), but applies skew,
    /// rotation, and/or scale transforms to each glyph for stylized effects.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `transform` - Transform parameters (skew, rotation, scale)
    ///
    /// # Example
    /// ```ignore
    /// let transform = TextTransform::italic(-0.3);
    /// let instances = text_renderer.prepare_buffer_with_transform(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], transform,
    /// );
    /// ```
    pub fn prepare_buffer_with_transform(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        transform: TextTransform,
    ) -> Vec<TextInstance> {
        let mut instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        // Extract transform scale - we apply this CPU-side to both positions AND sizes
        // This ensures proper kerning when scaling text
        let (scale_x, scale_y) = transform.scale;
        let origin = snap_origin(position, scale).position;

        for run in buffer.layout_runs() {
            for glyph in run.glyphs.iter() {
                let placement = place_on_grid(glyph, &run, origin, 0.0, scale, self.glyph_hinting);
                let Some(quad) = self.raster_quad(atlas, queue, placement, color) else {
                    continue;
                };
                let quad = quad.scaled(inv_scale);
                let uv = quad.uv;

                // Offsets from the snapped origin, so the scale (applied CPU-side
                // to positions as well as sizes, which keeps kerning) grows the
                // run from its origin rather than from the page corner.
                let offset_x = quad.position[0] - origin[0];
                let offset_y = quad.position[1] - origin[1];
                let glyph_x = origin[0] + offset_x * scale_x;
                let glyph_y = origin[1] + offset_y * scale_y;
                let glyph_w = quad.size[0] * scale_x;
                let glyph_h = quad.size[1] * scale_y;

                // The pivot for skew and rotation, from the quad's corner. By
                // default the glyph's left edge on the baseline, which lies
                // `top` below the corner: a skew then leans every glyph about
                // the line it sits on, as an oblique face does.
                let origin = match transform.origin {
                    None => [0.0, quad.baseline * scale_y],
                    Some((x, y)) => [x * scale_x, y * scale_y],
                };

                // Pass skew/rotation to shader, but scale is already applied (use 1.0)
                instances.push(TextInstance::with_transform(
                    [glyph_x, glyph_y],
                    [glyph_w, glyph_h],
                    uv,
                    color,
                    [transform.skew, transform.rotation, 1.0, 1.0], // Scale already applied
                    origin,
                ));
            }
        }

        instances
    }

    /// Convenience method: prepare buffer with italic skew.
    ///
    /// This is a shorthand for `prepare_buffer_with_transform` with just a skew value.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    /// * `skew` - Skew factor (negative = italic left, e.g., -0.3)
    ///
    /// # Example
    /// ```ignore
    /// // Render italic text
    /// let instances = text_renderer.prepare_buffer_italic(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0], -0.35,
    /// );
    /// ```
    pub fn prepare_buffer_italic(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
        skew: f32,
    ) -> Vec<TextInstance> {
        self.prepare_buffer_with_transform(
            buffer,
            atlas,
            queue,
            position,
            color,
            TextTransform::italic(skew),
        )
    }

    /// Prepares styled text with outline and shadow effects.
    ///
    /// Returns [`StyledTextInstance`] quads for rendering with the
    /// [`StyledTextPipeline`]. Use this for titles, menu text, and
    /// other stylized text that needs outlines or shadows. They come a layer
    /// at a time in the order the run paints them, every glyph in each
    /// ([`GlyphLayer`]), so drawn in order every shadow lies under every ring
    /// and every ring under every fill.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `style` - Text styling (fill, outline, shadow, transform)
    ///
    /// # Example
    /// ```ignore
    /// let style = TextStyle::new()
    ///     .fill([1.0, 1.0, 1.0, 1.0])
    ///     .outline([0.1, 0.1, 0.3, 1.0], 2.0)
    ///     .shadow([0.0, 0.0, 0.0, 0.6], [2.0, 2.0])
    ///     .italic(-0.2);
    ///
    /// let instances = text_renderer.prepare_buffer_styled(
    ///     &buffer, atlas, queue, [100.0, 200.0], style,
    /// );
    /// ```
    pub fn prepare_buffer_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
    ) -> Vec<StyledTextInstance> {
        self.prepare_buffer_rich_styled(
            buffer,
            atlas,
            None,
            queue,
            position,
            style,
            &crate::text::spans::ResolvedSpans::default(),
        )
        .styled
    }

    /// Prepares styled raster glyph instances, resolving per-glyph dilation ink
    /// from `resolved` and tagging each instance's `style` field with its
    /// `glyph.metadata` palette slot (`0` = base, `k >= 1` = `palette[k - 1]`).
    /// Color glyphs bypass outline/shadow effects and emit into `color` with
    /// the run's transform and fill alpha.
    pub(crate) fn prepare_buffer_rich_styled(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        mut color_atlas: Option<&mut ColorGlyphAtlas>,
        queue: &wgpu::Queue,
        position: [f32; 2],
        style: TextStyle,
        resolved: &crate::text::spans::ResolvedSpans,
    ) -> PreparedStyledText {
        let mut instances = Vec::new();
        let mut color_instances = Vec::new();
        let scale = self.scale_factor;
        let inv_scale = 1.0 / scale;

        let transform = style.transform;
        let (scale_x, scale_y) = transform.scale;
        let letter_spacing = style.letter_spacing;
        let origin = snap_origin(position, scale).position;
        let has_spans = !resolved.is_empty();

        for run in buffer.layout_runs() {
            for (glyph_index, glyph) in run.glyphs.iter().enumerate() {
                let spacing_offset = glyph_index as f32 * letter_spacing;
                let placement = place_on_grid(
                    glyph,
                    &run,
                    origin,
                    spacing_offset,
                    scale,
                    self.glyph_hinting,
                );
                let glyph_color = if has_spans {
                    resolved.color_for(glyph.metadata, style.fill)
                } else {
                    style.fill
                };
                let Some(routed) = self.raster_quad_routed(
                    atlas,
                    color_atlas.as_deref_mut(),
                    queue,
                    placement,
                    glyph_color,
                ) else {
                    continue;
                };
                match routed {
                    RoutedQuad::Color(quad) => {
                        let quad = quad.scaled(inv_scale);
                        let offset_x = quad.position[0] - origin[0];
                        let offset_y = quad.position[1] - origin[1];
                        let glyph_x = origin[0] + offset_x * scale_x;
                        let glyph_y = origin[1] + offset_y * scale_y;
                        let glyph_w = quad.size[0] * scale_x;
                        let glyph_h = quad.size[1] * scale_y;
                        let pivot = match transform.origin {
                            None => [0.0, quad.baseline * scale_y],
                            Some((x, y)) => [x * scale_x, y * scale_y],
                        };
                        color_instances.push(TextInstance::with_transform(
                            [glyph_x, glyph_y],
                            [glyph_w, glyph_h],
                            quad.uv,
                            [1.0, 1.0, 1.0, glyph_color[3]],
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            pivot,
                        ));
                    }
                    RoutedQuad::Mask(quad) => {
                        let quad = quad.scaled(inv_scale);
                        let uv = quad.uv;

                        let offset_x = quad.position[0] - origin[0];
                        let offset_y = quad.position[1] - origin[1];
                        let glyph_x = origin[0] + offset_x * scale_x;
                        let glyph_y = origin[1] + offset_y * scale_y;
                        let glyph_w = quad.size[0] * scale_x;
                        let glyph_h = quad.size[1] * scale_y;

                        // Calculate padding needed for outline and shadow
                        // The quad needs to be expanded to have room for effects outside the glyph
                        let outline_pad = style.outline_width;
                        let shadow_pad_x = style.shadow_offset[0].abs() + style.shadow_blur;
                        let shadow_pad_y = style.shadow_offset[1].abs() + style.shadow_blur;
                        let pad_x = outline_pad.max(shadow_pad_x);
                        let pad_y = outline_pad.max(shadow_pad_y);

                        // Expanded quad position and size
                        let expanded_x = glyph_x - pad_x;
                        let expanded_y = glyph_y - pad_y;
                        let expanded_w = glyph_w + pad_x * 2.0;
                        let expanded_h = glyph_h + pad_y * 2.0;

                        // Calculate expanded UV coordinates
                        // UV per pixel for the original glyph
                        let [u0, v0, u1, v1] = uv;
                        let uv_per_px_x = (u1 - u0) / glyph_w;
                        let uv_per_px_y = (v1 - v0) / glyph_h;

                        // Expand UV range (these may go "outside" the glyph, which is fine -
                        // the shader will return 0 when sampling outside glyph_uv_bounds)
                        let expanded_u0 = u0 - pad_x * uv_per_px_x;
                        let expanded_v0 = v0 - pad_y * uv_per_px_y;
                        let expanded_u1 = u1 + pad_x * uv_per_px_x;
                        let expanded_v1 = v1 + pad_y * uv_per_px_y;

                        // The pivot, from the padded quad's corner: by default the
                        // glyph's left edge on the baseline (see
                        // `prepare_buffer_with_transform`).
                        let origin = match transform.origin {
                            None => [pad_x, quad.baseline * scale_y + pad_y],
                            Some((x, y)) => [x * scale_x + pad_x, y * scale_y + pad_y],
                        };

                        let mut instance = StyledTextInstance::with_transform(
                            [expanded_x, expanded_y],
                            [expanded_w, expanded_h],
                            [expanded_u0, expanded_v0, expanded_u1, expanded_v1],
                            [transform.skew, transform.rotation, 1.0, 1.0],
                            origin,
                        );
                        // Set the original glyph UV bounds for sampling bounds checking
                        instance.glyph_uv_bounds = uv;
                        instance.style = if has_spans { glyph.metadata as u32 } else { 0 };
                        instances.push(instance);
                    }
                }
            }
        }

        PreparedStyledText {
            styled: in_paint_order(&instances, &style, StyledTextInstance::on_layer),
            color: color_instances,
        }
    }

    /// Prepares text with per-character instances for animation.
    ///
    /// Returns a vector of instances in character order. The index in the
    /// returned vector corresponds to the character index, enabling staggered
    /// animations (e.g., wave effects, typewriter reveals).
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `atlas` - The glyph atlas to upload glyphs to
    /// * `queue` - The GPU command queue for texture uploads
    /// * `position` - Base position [x, y] in logical pixels
    /// * `color` - Text color [r, g, b, a]
    ///
    /// # Example
    /// ```ignore
    /// // Prepare once
    /// let char_instances = text_renderer.prepare_buffer_per_char(
    ///     &buffer, atlas, queue, [100.0, 200.0], [1.0, 1.0, 1.0, 1.0],
    /// );
    ///
    /// // Each frame - animate by character index
    /// for (i, inst) in char_instances.iter_mut().enumerate() {
    ///     let delay = i as f32 * 0.05;
    ///     let t = (time - delay).max(0.0).min(1.0);
    ///     // Apply wave effect
    ///     inst.position[1] += (t * std::f32::consts::PI).sin() * 5.0;
    /// }
    /// ```
    pub fn prepare_buffer_per_char(
        &mut self,
        buffer: &Buffer,
        atlas: &mut GlyphAtlas,
        queue: &wgpu::Queue,
        position: [f32; 2],
        color: [f32; 4],
    ) -> Vec<TextInstance> {
        // This is the same as prepare_buffer, but guaranteed to be in character order
        // (which prepare_buffer already does, but this method makes the contract explicit)
        self.prepare_buffer(buffer, atlas, queue, position, color)
    }

    /// Measures the size of text without rendering.
    ///
    /// Returns (width, height) in **logical pixels**.
    pub fn measure(&self, buffer: &Buffer) -> (f32, f32) {
        measure_buffer(buffer, self.scale_factor)
    }

    /// Measures the width of a text buffer in logical pixels.
    pub fn measure_buffer_width(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).0
    }

    /// Measures the height of a text buffer in logical pixels.
    pub fn measure_buffer_height(&self, buffer: &Buffer) -> f32 {
        self.measure(buffer).1
    }
}
