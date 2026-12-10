//! High-level text queueing and font management API on [`Compositor`](super::Compositor).

use super::*;

impl Compositor {
    // ==============================
    // High-level text API
    // ==============================

    /// Returns whether high-level text support is enabled.
    ///
    /// When enabled, you can use `compositor.text("Hello").at(x, y).queue()`
    /// and text will be automatically rendered in `render()`.
    ///
    /// Text support is enabled by calling [`CompositorBuilder::with_text()`].
    /// Returns `false` if the `text` feature is not enabled.
    pub fn has_text_support(&self) -> bool {
        self.resources
            .as_ref()
            .is_some_and(|r| r.has_text_support())
    }

    /// Queues text for rendering via the high-level text API.
    ///
    /// Returns a [`TextBuilder`] for configuring the text. Call `.queue()` to
    /// add the text to the render queue, which will be automatically rendered
    /// when [`render()`](Self::render) is called.
    ///
    /// # Requirements
    ///
    /// This requires high-level text support to be enabled via
    /// [`CompositorBuilder::with_text()`]. If not enabled, queued text
    /// is silently ignored.
    ///
    /// Requires the `text` feature.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::api::Color;
    ///
    /// compositor.text("Hello, World!")
    ///     .at(100.0, 50.0)
    ///     .size(24.0)
    ///     .color(Color::WHITE)
    ///     .queue();
    ///
    /// compositor.render(...)?;  // Queued text is automatically rendered
    /// ```
    ///
    /// [`TextBuilder`]: crate::compositor::TextBuilder
    #[cfg(feature = "text")]
    pub fn text(&mut self, content: &str) -> TextBuilder<'_> {
        TextBuilder::new(self, content.to_string())
    }

    /// Starts building a queued rich text run from a [`RichText`](crate::RichText).
    ///
    /// Flattens the rich text's spans into byte-range [`StyledSpan`](crate::StyledSpan)s
    /// on the returned [`TextBuilder`]. Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn rich_text(&mut self, rich: &crate::api::RichText) -> TextBuilder<'_> {
        let (text, spans) = rich.to_text_and_spans();
        TextBuilder::new(self, text).spans(spans)
    }

    /// Clears all queued text.
    ///
    /// This is called automatically after `render()`, but can be called
    /// manually if you want to discard queued text without rendering.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn clear_text_queue(&mut self) {
        self.state.queued_text.clear();
    }

    /// Returns the number of text items currently queued.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn queued_text_count(&self) -> usize {
        self.state.queued_text.len()
    }

    /// Queues all text from a ViewTree's positioned text output.
    ///
    /// This bridges ViewTree's declarative text content to the compositor's
    /// rendering pipeline, allowing you to use ViewTree's layout-aware text
    /// positioning with compositor's text rendering.
    ///
    /// Text is rendered in the next `render()` call and automatically cleared.
    ///
    /// Requires the `text` feature.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut tree = ViewTree::new(root_view)?;
    /// tree.compute_layout_with_text(width, height, &mut text_measurer)?;
    ///
    /// let quads = tree.generate_quads();
    /// let positioned_text = tree.generate_positioned_text();
    ///
    /// compositor.queue_positioned_text(&positioned_text);
    /// compositor.render(&device, &queue, RenderRequest {
    ///     quads: &quads,
    ///     ..
    /// })?;
    /// ```
    #[cfg(feature = "text")]
    pub fn queue_positioned_text(&mut self, text_items: Vec<PositionedText>) {
        self.queue_layer_text(text_items, None);
    }

    /// Queues the text of one laid-out tree, as
    /// [`queue_positioned_text`](Self::queue_positioned_text) does, where
    /// `layer` is the overlay layer that tree is (`None` for the main tree).
    ///
    /// The layer is how an edited text's layout is filed for the
    /// accessibility tree, which scopes keys per tree as views do
    /// ([`PublishedNodeId`](crate::a11y::PublishedNodeId)). Requires the `text`
    /// feature.
    #[cfg(feature = "text")]
    pub fn queue_layer_text(&mut self, text_items: Vec<PositionedText>, layer: Option<&str>) {
        use crate::compositor::state::QueuedText;
        use crate::text::TextStyle;

        for item in text_items {
            // Build TextStyle if shadow or outline is present
            let style = if item.shadow.is_some() || item.outline.is_some() {
                let mut ts = TextStyle::new().fill(item.color);

                if let Some(shadow) = &item.shadow {
                    let shadow_color = [
                        shadow.color.r,
                        shadow.color.g,
                        shadow.color.b,
                        shadow.color.a,
                    ];
                    if shadow.blur > 0.0 {
                        ts = ts.shadow_blur(shadow_color, shadow.offset, shadow.blur);
                    } else {
                        ts = ts.shadow(shadow_color, shadow.offset);
                    }
                }

                if let Some(outline) = &item.outline {
                    let outline_color = [
                        outline.color.r,
                        outline.color.g,
                        outline.color.b,
                        outline.color.a,
                    ];
                    ts = ts.outline(outline_color, outline.width);
                }

                Some(ts)
            } else {
                None
            };

            self.state.queued_text.push(QueuedText {
                content: item.text,
                spans: item.spans,
                position: [item.x, item.y],
                z_index: item.z_index,
                font_size: item.font_size,
                line_height: item.line_height,
                color: Color::linear(item.color[0], item.color[1], item.color[2], item.color[3]),
                paper: item.paper.map(|[r, g, b]| Color::linear_rgb(r, g, b)),
                max_width: Some(item.width),
                scalable: item.scalable,
                style,
                clip_bounds: item.clip_bounds,
                vibrant: item.vibrant,
                render_layer: item.render_layer,
                font_family: item.font_family,
                letter_spacing: item.letter_spacing,
                font_weight: item.font_weight,
                font_style: item.font_style,
                font_features: item.font_features,
                text_scale: item.text_scale,
                rotation: item.rotation,
                overflow: item.overflow,
                scroll_container_key: item.scroll_container_key,
                filter_layer: item.filter_layer,
                isolated_layer: item.isolated_layer,
                screen_layer: item.screen_layer,
                edit_text_id: item
                    .edit_info
                    .as_ref()
                    .and(item.view_key.as_deref())
                    .map(|key| crate::a11y::PublishedNodeId::for_key(layer, key)),
                view_key: item.view_key,
                edit_info: item.edit_info,
            });
        }
    }

    /// Queues positioned text from a ViewTree with an offset applied.
    ///
    /// This is a convenience method for rendering sub-trees at specific positions.
    /// All positions in the input are offset by (offset_x, offset_y) before queuing.
    ///
    /// Requires the `text` feature.
    ///
    /// # Arguments
    /// * `text_items` - Positioned text items from [`ViewTree::generate_positioned_text`]
    /// * `offset_x` - X offset to apply to all positions
    /// * `offset_y` - Y offset to apply to all positions
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Render a sub-tree at position (100, 200)
    /// let sub_tree_text = sub_tree.generate_positioned_text();
    /// compositor.queue_positioned_text_offset(&sub_tree_text, 100.0, 200.0);
    /// ```
    #[cfg(feature = "text")]
    pub fn queue_positioned_text_offset(
        &mut self,
        text_items: Vec<PositionedText>,
        offset_x: f32,
        offset_y: f32,
    ) {
        let offset_items: Vec<_> = text_items
            .into_iter()
            .map(|item| item.offset(offset_x, offset_y))
            .collect();
        self.queue_positioned_text(offset_items);
    }

    /// Loads a font from raw bytes (TTF/OTF/TTC/WOFF/WOFF2).
    ///
    /// The font becomes available immediately for all subsequent text
    /// rendering — both by family name and as a shaping fallback when the
    /// primary family lacks glyphs for certain characters. Text already
    /// queued or rendered picks up the new coverage on the next frame: all
    /// shaped-text caches and rendered-pixel caches holding pre-load output
    /// are invalidated here.
    ///
    /// Returns `Ok(true)` if the font was loaded, `Ok(false)` if fontdb
    /// rejected the data (malformed or unsupported format), and
    /// `Err(CompositorError::TextNotEnabled)` when built without
    /// `CompositorBuilder::with_text()`.
    ///
    /// Trigger a redraw after loading; the compositor does not render on its
    /// own.
    ///
    /// # Example
    /// ```ignore
    /// compositor.load_font(include_bytes!("fonts/NotoSansJP-Regular.ttf"))?;
    /// ```
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn load_font(&mut self, data: &[u8]) -> Result<bool, CompositorError> {
        self.load_fonts(&[data]).map(|loaded| loaded > 0)
    }

    /// Loads multiple fonts at once. Returns how many were accepted.
    ///
    /// Equivalent to calling [`load_font`](Self::load_font) per font, but
    /// the rendered-pixel caches are dropped once at the end rather than
    /// per font.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn load_fonts(&mut self, fonts: &[&[u8]]) -> Result<usize, CompositorError> {
        let text_renderer = self
            .text_renderer_mut()
            .ok_or(CompositorError::TextNotEnabled)?;
        let loaded = fonts
            .iter()
            .filter(|data| text_renderer.load_font_data(data.to_vec()))
            .count();
        if loaded > 0 {
            // The TextRenderer invalidated shaped state (buffer cache, font
            // generation). Rendered-pixel caches still hold frames drawn with
            // the old coverage — tofu, or fallback glyphs the new font now
            // overrides — so drop them the same way resize() does.
            self.drop_rendered_pixel_caches();
        }
        Ok(loaded)
    }

    /// Sets the OpenType features every run in `family` is shaped with
    /// unless the run sets the same tag itself.
    ///
    /// See [`TextRenderer::set_family_default_features`] for the contract.
    /// On top of it, this drops the rendered-pixel caches, since frames
    /// drawn before the change hold the old glyph selection.
    ///
    /// Requires the `text` feature.
    ///
    /// [`TextRenderer::set_family_default_features`]: crate::text::TextRenderer::set_family_default_features
    #[cfg(feature = "text")]
    pub fn set_family_default_features(
        &mut self,
        family: impl Into<String>,
        features: crate::api::FontFeatures,
    ) -> Result<(), CompositorError> {
        self.text_renderer_mut()
            .ok_or(CompositorError::TextNotEnabled)?
            .set_family_default_features(family, features);
        self.drop_rendered_pixel_caches();
        Ok(())
    }

    /// Drops every cache holding rendered pixels, the way `resize()` does,
    /// after a change that alters how already-drawn text shapes.
    #[cfg(feature = "text")]
    fn drop_rendered_pixel_caches(&mut self) {
        self.state.blur_cache.clear();
        self.content_layer_cache.clear();
        self.layer_filter_cache.clear();
        self.state.scene_damage.request_full_redraw();
    }

    /// Returns a mutable reference to the internal TextRenderer.
    ///
    /// This is only available when high-level text support is enabled.
    /// Use this for advanced text operations like loading custom fonts —
    /// though prefer [`load_font`](Self::load_font), which also invalidates
    /// shaped-text and rendered-pixel caches.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_renderer_mut(&mut self) -> Option<&mut crate::text::TextRenderer> {
        self.resources
            .as_mut()
            .and_then(|r| r.text_renderer.as_mut())
    }

    /// Returns an immutable reference to the internal TextRenderer.
    ///
    /// Use this for read-only operations like hit-testing and measuring.
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_renderer(&self) -> Option<&crate::text::TextRenderer> {
        self.resources
            .as_ref()
            .and_then(|r| r.text_renderer.as_ref())
    }

    /// Returns a mutable reference to the internal GlyphAtlas.
    ///
    /// This is only available when high-level text support is enabled.
    /// Use this for advanced operations like checking atlas usage or clearing the cache.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn glyph_atlas_mut(&mut self) -> Option<&mut crate::text::GlyphAtlas> {
        self.resources.as_mut().and_then(|r| r.glyph_atlas.as_mut())
    }

    /// Returns a mutable reference to the internal RGBA color glyph atlas.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas_mut(&mut self) -> Option<&mut crate::text::ColorGlyphAtlas> {
        self.resources
            .as_mut()
            .and_then(|r| r.color_glyph_atlas.as_mut())
    }

    /// Returns a reference to the internal RGBA color glyph atlas.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas(&self) -> Option<&crate::text::ColorGlyphAtlas> {
        self.resources
            .as_ref()
            .and_then(|r| r.color_glyph_atlas.as_ref())
    }

    /// Returns mutable references to both the TextRenderer and GlyphAtlas.
    ///
    /// This is useful when you need to call methods like `prepare_buffer`
    /// that require both resources simultaneously.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_resources_mut(
        &mut self,
    ) -> Option<(&mut crate::text::TextRenderer, &mut crate::text::GlyphAtlas)> {
        self.resources.as_mut().and_then(|r| {
            match (r.text_renderer.as_mut(), r.glyph_atlas.as_mut()) {
                (Some(tr), Some(ga)) => Some((tr, ga)),
                _ => None,
            }
        })
    }

    /// Renders text on top of existing content.
    ///
    /// This should be called after other rendering passes to ensure text
    /// appears on top of all effects. All instance coordinates should be in
    /// **logical pixels**. The compositor automatically scales them to physical
    /// pixels based on the configured scale factor.
    ///
    /// # Arguments
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `device` - WGPU device
    /// * `queue` - WGPU queue
    /// * `output_view` - The render target
    /// * `atlas_view` - The glyph atlas texture view
    /// * `instance_buffer` - Buffer containing text instances
    /// * `instances` - Text instances in logical pixels
    /// * `damage` - Optional damage region for partial redraw optimization (in logical pixels)
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::TextPipelineNotInitialized`] if
    /// [`initialize`](Self::initialize) has not been called.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub fn render_text(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        atlas_view: &wgpu::TextureView,
        instance_buffer: &wgpu::Buffer,
        instances: &[TextInstance],
        damage: Option<&DamageRegion>,
    ) -> Result<(), CompositorError> {
        let _span =
            tracing::trace_span!("Compositor::render_text", instances = instances.len()).entered();
        self.ensure_pipeline(device, queue, Pipeline::Text)?;
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;

        if instances.is_empty() {
            return Ok(());
        }

        let width = self.state.width();
        let height = self.state.height();
        let scale = self.state.scale_factor;

        // Update text uniforms (always use physical size)
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space())
            .with_glyph_contrast(resources.glyph_contrast);
        let text_uniform_bind_group = text_pipeline.create_uniform_bind_group(device, &uniforms);

        // The caller's buffer holds what fits; the rest is reported.
        let fits = (instance_buffer.size() / std::mem::size_of::<TextInstance>() as u64) as usize;
        let scaled = self.state.scaled_text(instances);
        let count = scaled.len().min(fits);
        queue.write_buffer(instance_buffer, 0, bytemuck::cast_slice(&scaled[..count]));
        if count < instances.len() {
            self.state.fidelity.note_dropped(
                crate::compositor::Dropped::TextInstance,
                instances.len() - count,
            );
        }

        // Ensure atlas bind group is cached (returns key for lookup)
        let atlas_bind_group = text_pipeline.atlas_bind_group(device, atlas_view);

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Text Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load, // Don't clear, blend on top
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Apply damage-aware scissor rect if provided
        if let Some(dmg) = damage {
            let physical_damage = dmg.to_physical(scale);
            if !physical_damage.is_full_viewport(width, height) {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                if let Some((cx, cy, cw, ch)) =
                    crate::compositor::clamp_scissor_rect(x, y, w, h, width, height)
                {
                    render_pass.set_scissor_rect(cx, cy, cw, ch);
                }
            }
        }

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        // Borrow cache for reading during render pass
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        render_pass.set_vertex_buffer(1, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..count as u32);

        Ok(())
    }

    /// Renders additional text instances using internal resources.
    ///
    /// This is a convenience method for rendering pre-prepared text instances
    /// (e.g., from IME preedit buffers) without needing direct access to the
    /// internal glyph atlas and instance buffer.
    ///
    /// Requires the `text` feature and high-level text support enabled via
    /// [`CompositorBuilder::with_text()`].
    #[cfg(feature = "text")]
    pub fn render_extra_text(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output_view: &wgpu::TextureView,
        instances: &[TextInstance],
    ) -> Result<(), CompositorError> {
        if instances.is_empty() {
            return Ok(());
        }

        let width = self.state.width();
        let height = self.state.height();
        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space())
            .with_glyph_contrast(self.state.glyph_contrast);

        let scaled = self.state.scaled_text(instances);
        let count = scaled.len() as u32;
        self.resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .extra_text_instance_buffer
            .as_mut()
            .ok_or(CompositorError::TextNotEnabled)?
            .upload(device, queue, scaled);
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let text_pipeline = resources
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let instance_buffer = resources
            .extra_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let text_uniform_bind_group = text_pipeline.create_uniform_bind_group(device, &uniforms);

        // Ensure atlas bind group is cached
        let atlas_bind_group = text_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

        // Render pass
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Extra Text Render Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        instance_buffer.draw(&mut render_pass, 0..count);

        Ok(())
    }

    /// Ends a render call once it has recorded its draws: the glyphs it drew,
    /// the runs it shaped and the polygon rows it drew stay, and what it did
    /// not use may be evicted from the next call on.
    ///
    /// Every caller submits a render call's encoder before the next compositor
    /// entry prepares text or polygons — the contract the frame's style epoch
    /// already rests on ([`prepare_frame_styles`](Self::prepare_frame_styles))
    /// — so no later insert can overwrite texels or rows ahead of the draws
    /// that read them. Work done before the render call (a transformed tree's
    /// prep pass, a caller's own instances, layout) belongs to the same call.
    /// The style table still holds the call's appearances here (the next
    /// epoch clears it), so its polygon IDs are the rows the call drew,
    /// instances a caller converted in an earlier frame included.
    pub(crate) fn end_render_call(&mut self) {
        let Some(resources) = self.resources.as_mut() else {
            return;
        };
        resources
            .polygons
            .end_render_call(resources.styles.polygon_ids());
        resources
            .materials
            .end_render_call(resources.styles.material_ids());
        // After the materials: a gradient lives while a live material reads it.
        resources
            .gradients
            .end_render_call(resources.materials.gradient_ids());
        let dropped = resources.styles.take_dropped();
        self.state
            .fidelity
            .note_dropped(crate::compositor::Dropped::TableFull, dropped);
        #[cfg(feature = "text")]
        if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
            self.state.fidelity.note_dropped(
                crate::compositor::Dropped::TableFull,
                glyph_styles.take_dropped(),
            );
        }
        #[cfg(feature = "text")]
        {
            if let Some(atlas) = resources.glyph_atlas.as_mut() {
                atlas.end_frame();
            }
            if let Some(atlas) = resources.color_glyph_atlas.as_mut() {
                atlas.end_frame();
            }
            if let Some(text_renderer) = resources.text_renderer.as_mut() {
                text_renderer.end_frame();
            }
            #[cfg(feature = "text-sdf")]
            if let Some(atlas) = resources.sdf_atlas.as_mut() {
                atlas.end_frame();
            }
        }
    }

    /// Clears all pipeline bind group caches.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub fn clear_bind_group_caches(&mut self) {
        if let Some(ref mut resources) = self.resources {
            // Kawase and DualFilter no longer hold pointer-keyed bind-group
            // caches — their isolated encode paths build fresh bind groups per
            // pass — so there is nothing to clear here for them.
            resources.blit_pipeline.clear_bind_group_cache();
            if let Some(material) = &mut resources.material_pipeline {
                material.clear_bind_group_cache();
            }
            if let Some(text) = &mut resources.text_pipeline {
                text.clear_bind_group_cache();
            }
            if let Some(color_text) = &mut resources.color_text_pipeline {
                color_text.clear_bind_group_cache();
            }
        }
    }
}
