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
        self.state.text.queued_text.clear();
    }

    /// Returns the number of text items currently queued.
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn queued_text_count(&self) -> usize {
        self.state.text.queued_text.len()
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
        self.queue_overlay_text(text_items, layer, None);
    }

    /// Queues one tree's text, tagging items with `overlay_index` when they
    /// belong to a tree overlay so the clipped path routes them to that
    /// overlay's phase even when the overlay emits no quad groups.
    #[cfg(feature = "text")]
    pub(crate) fn queue_overlay_text(
        &mut self,
        text_items: Vec<PositionedText>,
        layer: Option<&str>,
        overlay_index: Option<usize>,
    ) {
        self.queue_overlay_text_ordered(text_items, layer, overlay_index, 0);
    }

    /// Like [`queue_overlay_text`](Self::queue_overlay_text), tagging each item
    /// with the frame submission `call_order` so flat-path equal-`z` sorting
    /// honors call order across layered trees and quads.
    #[cfg(feature = "text")]
    pub(crate) fn queue_overlay_text_ordered(
        &mut self,
        text_items: Vec<PositionedText>,
        layer: Option<&str>,
        overlay_index: Option<usize>,
        call_order: u32,
    ) {
        use crate::compositor::state::QueuedText;
        use crate::text::TextStyle;

        for item in text_items {
            // Build TextStyle if shadow or outline is present
            let style = if item.shadow.is_some() || item.outline.is_some() {
                let mut ts = TextStyle::new().fill(item.color);

                if let Some(shadow) = &item.shadow {
                    let shadow_color = shadow.color.to_linear_rgba();
                    if shadow.blur > 0.0 {
                        ts = ts.shadow_blur(shadow_color, shadow.offset, shadow.blur);
                    } else {
                        ts = ts.shadow(shadow_color, shadow.offset);
                    }
                }

                if let Some(outline) = &item.outline {
                    let outline_color = outline.color.to_linear_rgba();
                    ts = ts.outline(outline_color, outline.width);
                }

                Some(ts)
            } else {
                None
            };

            self.state.text.queued_text.push(QueuedText {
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
                font_variations: item.font_variations,
                text_scale: item.text_scale,
                rotation: item.rotation,
                overflow: item.overflow,
                scroll_container_key: item.scroll_container_key,
                filter_layer: item.filter_layer,
                isolated_layer: item.isolated_layer,
                screen_layer: item.screen_layer,
                overlay_index,
                edit_text_id: item
                    .edit_info
                    .as_ref()
                    .and(item.view_key.as_deref())
                    .map(|key| crate::a11y::PublishedNodeId::for_key(layer, key)),
                view_key: item.view_key,
                edit_info: item.edit_info,
                direction: item.direction,
                align: item.align,
                paragraph_direction: item.paragraph_direction,
                align_in_buffer: item.align_in_buffer,
                call_order,
                plane_3d: item.plane_3d,
                clip_shapes: item.clip_shapes,
                prepared_stencil_range: None,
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
    /// * `text_items` - Positioned text items from [`ViewTree::generate_positioned_text`](crate::ViewTree::generate_positioned_text)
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
    /// Returns `Ok(true)` if the font was loaded, `Ok(false)` if the font
    /// loader rejected the data (malformed or unsupported format), and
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
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::TextNotEnabled)?;
        let shared = resources.text.shared_resources.clone();
        let text_renderer = resources
            .text
            .text_renderer
            .as_mut()
            .ok_or(CompositorError::TextNotEnabled)?;
        let loaded = if let Some(shared) = shared {
            let synced_epoch = &mut resources.text.synced_font_epoch;
            fonts
                .iter()
                .filter(|data| shared.append_shared_font(data, text_renderer, synced_epoch))
                .count()
        } else {
            fonts
                .iter()
                .filter(|data| text_renderer.load_font_data(data.to_vec()))
                .count()
        };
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
        let resources = self.resources.as_mut()?;
        resources.text.sync_shared_fonts();
        resources.text.text_renderer.as_mut()
    }

    /// Returns an immutable reference to the internal TextRenderer.
    ///
    /// Use this for read-only operations like hit-testing and measuring.
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_renderer(&self) -> Option<&crate::text::TextRenderer> {
        self.resources
            .as_ref()
            .and_then(|r| r.text.text_renderer.as_ref())
    }

    /// Returns a mutable reference to the internal [`GlyphAtlas`](crate::text::GlyphAtlas)
    /// when this compositor owns its atlas exclusively.
    ///
    /// Returns a reference to the internal glyph atlas when this compositor
    /// owns it exclusively.
    ///
    /// Returns `None` when text is disabled or shared via
    /// [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn glyph_atlas(&self) -> Option<&crate::text::GlyphAtlas> {
        self.resources
            .as_ref()
            .and_then(|r| r.text.glyph_atlas.as_ref())
            .and_then(|slot| slot.as_owned())
    }

    /// Returns a mutable reference to the internal glyph atlas when this
    /// compositor owns it exclusively.
    ///
    /// Returns `None` when text is disabled or when this compositor shares an
    /// atlas through [`SharedGpuResources`](crate::compositor::SharedGpuResources)
    /// (in which case use
    /// [`SharedGpuResources::with_glyph_atlas`](crate::compositor::SharedGpuResources::with_glyph_atlas)).
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn glyph_atlas_mut(&mut self) -> Option<&mut crate::text::GlyphAtlas> {
        self.resources
            .as_mut()
            .and_then(|r| r.text.glyph_atlas.as_mut())
            .and_then(|slot| slot.as_owned_mut())
    }

    /// Returns a reference to the internal SDF glyph atlas when scalable text
    /// has initialized it and this compositor owns it exclusively.
    ///
    /// Returns `None` when scalable text has not been initialized yet or when
    /// the atlas is shared via
    /// [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    ///
    /// Requires the `text-sdf` feature.
    #[cfg(feature = "text-sdf")]
    pub fn sdf_atlas(&self) -> Option<&crate::text::SdfAtlas> {
        self.resources
            .as_ref()
            .and_then(|r| r.text.sdf_atlas.as_ref())
            .and_then(|slot| slot.as_owned())
    }

    /// Returns a mutable reference to the internal RGBA color glyph atlas when
    /// this compositor owns it exclusively.
    ///
    /// Returns `None` when text is disabled or shared via
    /// [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas_mut(&mut self) -> Option<&mut crate::text::ColorGlyphAtlas> {
        self.resources
            .as_mut()
            .and_then(|r| r.text.color_glyph_atlas.as_mut())
            .and_then(|slot| slot.as_owned_mut())
    }

    /// Returns a reference to the internal RGBA color glyph atlas when this
    /// compositor owns it exclusively.
    ///
    /// Returns `None` when text is disabled or shared via
    /// [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn color_glyph_atlas(&self) -> Option<&crate::text::ColorGlyphAtlas> {
        self.resources
            .as_ref()
            .and_then(|r| r.text.color_glyph_atlas.as_ref())
            .and_then(|slot| slot.as_owned())
    }

    /// Returns mutable references to both the TextRenderer and owned GlyphAtlas.
    ///
    /// Returns `None` when text is disabled or when the glyph atlas is shared
    /// via [`SharedGpuResources`](crate::compositor::SharedGpuResources).
    ///
    /// Requires the `text` feature.
    #[cfg(feature = "text")]
    pub fn text_resources_mut(
        &mut self,
    ) -> Option<(&mut crate::text::TextRenderer, &mut crate::text::GlyphAtlas)> {
        let resources = self.resources.as_mut()?;
        resources.text.sync_shared_fonts();
        match (
            resources.text.text_renderer.as_mut(),
            resources
                .text
                .glyph_atlas
                .as_mut()
                .and_then(|slot| slot.as_owned_mut()),
        ) {
            (Some(tr), Some(ga)) => Some((tr, ga)),
            _ => None,
        }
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
        let _ = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;

        if instances.is_empty() {
            return Ok(());
        }

        let width = self.state.width();
        let height = self.state.height();
        let scale = self.state.scale_factor;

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

        let scissor_rect = damage.and_then(|dmg| {
            let physical_damage = dmg.to_physical(scale);
            if physical_damage.is_full_viewport(width, height) {
                None
            } else {
                let (x, y, w, h) = physical_damage.as_scissor_rect();
                Some([x, y, w, h])
            }
        });

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        crate::compositor::render::glyph_draw::draw_glyph_pass(
            resources,
            device,
            encoder,
            crate::compositor::render::glyph_draw::GlyphPassSpec {
                label: "Text Render Pass",
                target: output_view,
                load_op: wgpu::LoadOp::Load,
                width,
                height,
                viewport_offset: [0.0, 0.0],
                explicit_viewport: false,
                scissor_rect,
                instances: 0..count as u32,
                plane_3d: None,
                kind: crate::compositor::render::glyph_draw::GlyphDrawKind::Plain {
                    source: crate::compositor::render::glyph_draw::PlainGlyphSource::External {
                        atlas_view,
                        buffer: instance_buffer,
                    },
                },
            },
            None,
        )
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

        let scaled = self.state.scaled_text(instances);
        let count = scaled.len() as u32;
        self.resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .text
            .extra_text_instance_buffer
            .as_mut()
            .ok_or(CompositorError::TextNotEnabled)?
            .upload(device, queue, scaled);
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        crate::compositor::render::glyph_draw::draw_glyph_pass(
            resources,
            device,
            encoder,
            crate::compositor::render::glyph_draw::GlyphPassSpec {
                label: "Extra Text Render Pass",
                target: output_view,
                load_op: wgpu::LoadOp::Load,
                width,
                height,
                viewport_offset: [0.0, 0.0],
                explicit_viewport: false,
                scissor_rect: None,
                instances: 0..count,
                plane_3d: None,
                kind: crate::compositor::render::glyph_draw::GlyphDrawKind::Plain {
                    source: crate::compositor::render::glyph_draw::PlainGlyphSource::Extra,
                },
            },
            None,
        )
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
    /// Unmaps every staging belt chunk written during this render call and
    /// schedules automatic re-mapping once `encoder` is submitted.
    pub(crate) fn finish_staging(&mut self, encoder: &wgpu::CommandEncoder) {
        if let Some(resources) = self.resources.as_mut() {
            resources.staging_uploader.finish(encoder);
        }
    }

    pub(crate) fn end_render_call(&mut self) {
        self.state.flat_quad_orders.clear();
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
        let queue = self.state.stored_queue.as_deref();
        if resources
            .text
            .end_render_call(queue, &mut self.state.fidelity)
        {
            if let Some(text) = &mut resources.text_pipeline {
                text.clear_bind_group_cache();
            }
            if let Some(styled) = &mut resources.styled_text_pipeline {
                styled.clear_bind_group_cache();
            }
            if let Some(color_text) = &mut resources.color_text_pipeline {
                color_text.clear_bind_group_cache();
            }
            if let Some(vibrant) = &mut resources.vibrant_text_pipeline {
                vibrant.clear_bind_group_cache();
            }
            #[cfg(feature = "text-sdf")]
            if let Some(sdf) = &mut resources.text.sdf_text_pipeline {
                sdf.clear_bind_group_cache();
            }
        }
        self.tick_idle_blur_pool();
        self.tick_idle_aux_targets();
    }

    /// Clears all pipeline bind group caches.
    ///
    /// Call this when render targets are resized or recreated to avoid
    /// holding references to stale texture views.
    pub(crate) fn clear_bind_group_caches(&mut self) {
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
