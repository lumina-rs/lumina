//! Direct rendering, occlusion culling, and render-to-texture API on [`Compositor`](super::Compositor).

use super::*;

impl Compositor {
    // =========================================================================
    // Game Engine Integration (Render-to-Texture)
    // =========================================================================

    /// Renders quads to an external texture view.
    ///
    /// This method is designed for game engine integration where you want to
    /// render UI to a texture that can be composited over your game scene.
    ///
    /// The compositor must have been created with [`from_device`](Self::from_device)
    /// to use this method.
    ///
    /// This path has no backdrop pass: a quad whose material blurs its
    /// backdrop draws its own fill alone, and the frame's
    /// [`FidelityReport`](crate::FidelityReport) counts it as
    /// [`Dropped::SimplePathBackdrop`](crate::Dropped::SimplePathBackdrop).
    /// [`render_with_auto_backdrop`](Self::render_with_auto_backdrop) draws it.
    ///
    /// # Arguments
    ///
    /// * `encoder` - Command encoder for recording GPU commands
    /// * `target` - The texture view to render to (must have `RENDER_ATTACHMENT` usage)
    /// * `quads` - Quad instances to render (in logical pixels)
    /// * `clear_color` - Color to clear the target with, or `None` to preserve existing content
    /// * `time` - Current time for animated effects
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Create a render target texture
    /// let ui_texture = device.create_texture(&wgpu::TextureDescriptor {
    ///     label: Some("lumina_ui"),
    ///     size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
    ///     format: wgpu::TextureFormat::Rgba8UnormSrgb,
    ///     usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    ///     // ...
    /// });
    ///
    /// // Render UI to this texture
    /// compositor.render_to_view(
    ///     &mut encoder,
    ///     &ui_texture.create_view(&Default::default()),
    ///     &quads,
    ///     Some(Color::TRANSPARENT),
    ///     time,
    /// )?;
    /// ```
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let recorded =
            self.record_to_view(encoder, target, quads, clear_color, time, textures, cursor);
        self.end_render_call();
        recorded
    }

    /// [`render_to_view`](Self::render_to_view), short of ending the render call.
    // `textures` and `scale` feed the text passes, gated inside.
    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    fn record_to_view(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f64,
        textures: Option<&crate::backend::textures::TextureManager>,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<(), CompositorError> {
        let _span =
            tracing::trace_span!("Compositor::render_to_view", quads = quads.len()).entered();
        self.note_backdrops_without_a_pass(quads);
        let drawn = self.with_transparency_fallbacks(quads);
        let quads = drawn.as_ref();

        // Start frame capture tracker
        let mut tracker =
            crate::compositor::frame_capture::FrameCaptureTracker::new(self.frame_number + 1);
        tracker.add_quads(quads.len() as u32);
        #[cfg(feature = "text")]
        tracker.add_text_regions(self.state.queued_text.len() as u32);
        tracker.set_render_target_count(1);
        self.frame_tracker = Some(tracker);

        // Begin the frame's style epoch if no prep pass (an RTT loop in the
        // same encoder) already did, then mark the frame consumed so the
        // next one starts afresh. Every in-tree caller submits this call's
        // encoder before the next compositor entry runs, which is what makes
        // the immediate reset safe — the next entry's clear cannot outrun
        // this call's recorded passes.
        self.prepare_frame_styles();
        self.state.frame_resources_prepared = false;

        // Prepare the owned instance buffers for this frame (reset append
        // cursors + clear the debug overlapping-write log). Any RTT passes
        // wrote `rtt_buffer` before this terminal call; clearing here readies
        // it for the next frame without masking an intra-frame double-write,
        // which would already have tripped during the RTT loop.
        if let Some(resources) = self.resources.as_mut() {
            resources.begin_frame();
        }

        let (width, height) = self.state.physical_size;
        #[cfg(feature = "text")]
        let scale = self.state.scale_factor;

        // Convert clear_color to wgpu::Color. Clear values are linear-light
        // at the API; the blend space decides what the pass must write (a
        // gamma target stores raw bytes, so dark clears need encoding here).
        let wgpu_clear_color = clear_color
            .map(|c| {
                self.blend_space().clear_color(wgpu::Color {
                    r: c.r as f64,
                    g: c.g as f64,
                    b: c.b as f64,
                    a: c.a as f64,
                })
            })
            .unwrap_or(wgpu::Color::TRANSPARENT);

        // Sync materials, gradients, and polygons to GPU
        // This is critical - without this, gradient/material data isn't uploaded
        {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            if let Some(resources) = self.resources.as_mut() {
                resources.sync_tables(&device, &queue, false)?;
            }
        }

        // Prepare frame uniforms
        let frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        let frame_bind_group = {
            let device = self
                .state
                .stored_device
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(device, &frame_uniforms, None)
        };

        // =========================================================================
        // Unified rendering: interleave quads and text by z-index (painter's algorithm)
        // =========================================================================
        {
            use crate::compositor::state::RenderBatch;

            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = self
                .state
                .stored_queue
                .clone()
                .ok_or(CompositorError::NotInitialized)?;

            let render_data = self.sort_frame_items(quads)?;

            // Upload ALL sorted quads to GPU buffer ONCE using the global z
            // range for consistent normalization between quads and text.
            if !render_data.sorted_quads.is_empty() {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                // `background_buffer` is bound via `.slice()` fresh each frame — no
                // bind group holds a long-lived reference — so the reallocation
                // signal from `scale_and_upload_to_buffer_with_z_range` is dropped here.
                self.state.scale_and_upload_to_buffer_with_z_range(
                    &device,
                    &queue,
                    &mut resources.background_buffer,
                    &mut resources.styles,
                    &render_data.sorted_quads,
                    Some(render_data.min_z),
                    Some(render_data.max_z),
                );
            }

            // Sync styles to GPU after quad upload populated them.
            {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                resources.sync_styles(&device, &queue)?;
            }

            // Every batch's glyphs are written before any pass is recorded:
            // buffer writes are immediate and passes deferred, so glyphs
            // written between passes would clobber the batch before them.
            #[cfg(feature = "text")]
            let text_ranges = crate::compositor::render::text_helpers::prepare_batch_text(
                &mut self.state,
                self.resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?,
                &device,
                &queue,
                &render_data,
                scale,
            )?;

            // =========================================================================
            // RENDER PASS: Interleave quad, text, and vibrant text batches in z-order
            // =========================================================================
            // The first written pass clears, and only when the caller asked for
            // a clear color at all: `None` draws over what the target holds.
            let mut first_batch = true;
            let first_clear = clear_color.is_some();

            #[cfg_attr(not(feature = "text"), allow(unused_variables))]
            for (batch_idx, batch) in render_data.batches.iter().enumerate() {
                #[cfg(feature = "text")]
                let ranges = text_ranges.get(&batch_idx).cloned().unwrap_or_default();
                match batch {
                    RenderBatch::Quads { start, count } => {
                        self.render_quad_batch_to_view(
                            encoder,
                            target,
                            *start,
                            *count,
                            wgpu_clear_color,
                            &frame_bind_group,
                            [width as f32, height as f32],
                            first_batch && first_clear,
                            textures,
                        )?;
                        first_batch = false;
                    }
                    #[cfg(feature = "text")]
                    RenderBatch::Text { .. } => {
                        if let Some((start, count)) = ranges.plain {
                            self.render_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.styled {
                            self.render_styled_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                GlyphSource::Frame,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        #[cfg(feature = "text-sdf")]
                        if let Some((start, count)) = ranges.sdf {
                            self.render_sdf_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.color {
                            self.render_color_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                    }
                    #[cfg(feature = "text")]
                    RenderBatch::VibrantText { config, .. } => {
                        if let Some((start, count)) = ranges.vibrant {
                            self.render_vibrant_text_instance_range(
                                &device,
                                &queue,
                                encoder,
                                target,
                                start,
                                count,
                                GlyphSource::Frame,
                                config,
                                (first_batch && first_clear).then_some(wgpu_clear_color),
                                width,
                                height,
                                [0.0, 0.0],
                                None,
                            )?;
                            first_batch = false;
                        }
                        if let Some((start, count)) = ranges.color {
                            self.render_color_text_instance_range(
                                &device,
                                encoder,
                                target,
                                start,
                                count,
                                wgpu_clear_color,
                                first_batch && first_clear,
                                width,
                                height,
                                None,
                            )?;
                            first_batch = false;
                        }
                    }
                }
            }

            // If no batches were rendered, honor a requested clear.
            if first_batch && first_clear {
                Self::clear_view_background(encoder, target, wgpu_clear_color);
            }
        }

        self.finalize_frame_tracker();
        Ok(())
    }

    /// Sorts `quads` (plus queued text and edit decoration quads when `text` is
    /// enabled) by z-index into interleaved render batches, and records the
    /// global z range for downstream text passes.
    pub(crate) fn sort_frame_items(
        &mut self,
        quads: &[QuadInstance],
    ) -> Result<crate::compositor::state::SortedRenderData, CompositorError> {
        use crate::compositor::state::SortedRenderData;

        #[cfg(feature = "text")]
        let render_data = {
            let all_text = std::mem::take(&mut self.state.queued_text);
            let scale = self.state.scale_factor;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let decos = crate::compositor::render::text_helpers::generate_text_decoration_quads(
                &mut self.state,
                resources,
                &all_text,
                scale,
                true,
            );
            let merged_quads;
            let all_quads: &[QuadInstance] =
                if decos.under_text.is_empty() && decos.over_text.is_empty() {
                    quads
                } else {
                    merged_quads = quads
                        .iter()
                        .copied()
                        .chain(decos.under_text)
                        .chain(decos.over_text)
                        .collect::<Vec<_>>();
                    &merged_quads
                };
            let sdf_ready = self
                .resources
                .as_ref()
                .is_some_and(|r| r.has_sdf_text_support());
            SortedRenderData::from_items(all_quads, all_text, sdf_ready)
        };
        #[cfg(not(feature = "text"))]
        let render_data = SortedRenderData::from_quads(quads);

        self.state.current_min_z = Some(render_data.min_z);
        self.state.current_max_z = Some(render_data.max_z);
        Ok(render_data)
    }

    /// Clears `target` to `color` in a dedicated pass, for a frame that
    /// draws no batch to carry the clear.
    fn clear_view_background(
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        color: wgpu::Color,
    ) {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Background Clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(color),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
    }

    /// Renders a range of quads to a view (helper for render_to_view unified batching).
    #[allow(clippy::too_many_arguments)]
    fn render_quad_batch_to_view(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        frame_bind_group: &wgpu::BindGroup,
        viewport_size: [f32; 2],
        is_first: bool,
        textures: Option<&crate::backend::textures::TextureManager>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Quad Batch Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Set viewport - important for RTT where texture may be larger
        render_pass.set_viewport(0.0, 0.0, viewport_size[0], viewport_size[1], 0.0, 1.0);

        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
        render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
        render_pass.set_bind_group(2, frame_bind_group, &[]);
        render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

        crate::compositor::texture_batching::draw_textured_instances(
            &mut render_pass,
            &resources.background_buffer,
            &self.state.scaled_quad_buffer,
            start,
            count,
            &resources.materials,
            textures,
            None,
            resources.sdf_pipeline.dummy_texture_bind_group(),
        );

        Ok(())
    }

    /// Renders a range of pre-uploaded text instances.
    ///
    /// This method is used by the unified render_to_view batching system where all
    /// text glyph instances are pre-accumulated and uploaded once before any render
    /// passes. Each text batch then renders its corresponding instance range.
    ///
    /// # Arguments
    /// * `device` - The GPU device
    /// * `encoder` - Command encoder for GPU commands
    /// * `target` - Target texture view to render to
    /// * `start` - Starting instance index in the text instance buffer
    /// * `count` - Number of instances to render
    /// * `clear_color` - Background clear color (used if is_first)
    /// * `is_first` - Whether this is the first render pass (clears target)
    /// * `width` - Target width in pixels
    /// * `height` - Target height in pixels
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => {
                match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                    Some(sc) => Some(sc),
                    None => return Ok(()),
                }
            }
            None => None,
        };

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
        let text_instance_buffer = resources
            .text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space())
            .with_glyph_contrast(resources.glyph_contrast);
        let text_uniform_bind_group =
            text_pipeline.create_uniform_bind_group(device, &text_uniforms);

        let atlas_bind_group = text_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

        // Create render pass
        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Text Instance Range Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(text_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
        text_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a pre-uploaded range of RGBA color glyph instances from
    /// `color_text_instance_buffer`.
    #[cfg(feature = "text")]
    pub(crate) fn render_color_text_instance_range(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => {
                match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                    Some(sc) => Some(sc),
                    None => return Ok(()),
                }
            }
            None => None,
        };

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let color_pipeline = resources
            .color_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let color_atlas = resources
            .color_glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let Some(atlas_view) = color_atlas.texture_view() else {
            return Ok(());
        };
        let color_instance_buffer = resources
            .color_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let text_uniform_bind_group =
            color_pipeline.create_uniform_bind_group(device, &text_uniforms);
        let atlas_bind_group = color_pipeline.atlas_bind_group(device, atlas_view);

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("color_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Color Text Instance Range Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(color_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, color_pipeline.vertex_buffer().slice(..));
        color_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a range of the frame's pre-uploaded scalable (SDF) text
    /// instances, as `render_text_instance_range` does the raster ones:
    /// clearing to `clear_color` first when `is_first`.
    #[cfg(feature = "text-sdf")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_sdf_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => {
                match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                    Some(sc) => Some(sc),
                    None => return Ok(()),
                }
            }
            None => None,
        };

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let sdf_text_pipeline = resources
            .sdf_text_pipeline
            .as_ref()
            .ok_or(CompositorError::TextPipelineNotInitialized)?;
        let sdf_atlas = resources
            .sdf_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let sdf_generator = resources
            .sdf_generator
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let sdf_instance_buffer = resources
            .sdf_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let sdf_uniforms = crate::backend::pipelines::SdfTextUniforms::new(
            [width as f32, height as f32],
            [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
            sdf_generator.range(),
        )
        .with_blend_space(crate::backend::BlendSpace::of_format(
            resources.sdf_pipeline.surface_format(),
        ))
        .with_glyph_contrast(resources.glyph_contrast);
        let uniform_bind_group = sdf_text_pipeline.create_uniform_bind_group(device, &sdf_uniforms);
        let atlas_bind_group = sdf_text_pipeline.atlas_bind_group(device, sdf_atlas.texture_view());
        let style_bind_group = sdf_text_pipeline.create_style_bind_group(
            device,
            resources
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?
                .gpu_buffer(),
        );

        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("sdf_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina SDF Text Instance Range Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(sdf_text_pipeline.pipeline());
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &style_bind_group, &[]);
        render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
        sdf_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Renders a range of pre-uploaded styled text instances.
    ///
    /// Similar to `render_text_instance_range` but for styled text (with
    /// shadow/outline effects), through the StyledTextPipeline, reading the
    /// instances from the styled buffer `glyphs` names.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::compositor) fn render_styled_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        glyphs: GlyphSource,
        clear_color: wgpu::Color,
        is_first: bool,
        width: u32,
        height: u32,
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::TextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => {
                match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                    Some(sc) => Some(sc),
                    None => return Ok(()),
                }
            }
            None => None,
        };

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let styled_pipeline =
            resources
                .styled_text_pipeline
                .as_ref()
                .ok_or(CompositorError::RenderFailed(
                    "StyledTextPipeline not initialized".to_string(),
                ))?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let styled_instance_buffer = match glyphs {
            GlyphSource::Frame => resources.styled_text_instance_buffer.as_ref(),
            GlyphSource::TransformedTree => resources.rtt_styled_text_instance_buffer.as_ref(),
        }
        .ok_or(CompositorError::TextNotEnabled)?;

        // Update uniforms
        let text_uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space())
            .with_glyph_contrast(resources.glyph_contrast);
        let text_uniform_bind_group =
            styled_pipeline.create_uniform_bind_group(device, &text_uniforms);

        let atlas_bind_group = styled_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());
        let style_bind_group = styled_pipeline.create_style_bind_group(
            device,
            resources
                .glyph_styles
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?
                .gpu_buffer(),
        );

        // Create render pass
        let load_op = if is_first {
            wgpu::LoadOp::Clear(clear_color)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("styled_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Styled Text Instance Range Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(styled_pipeline.pipeline());
        render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &style_bind_group, &[]);
        render_pass.set_vertex_buffer(0, styled_pipeline.vertex_buffer().slice(..));
        styled_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Readies a vibrant draw into `output`, `width × height`: the vibrant
    /// pipeline, created on first use, and the backdrop the text adapts to,
    /// `output` copied texel for texel to the vibrant backdrop's top-left, the
    /// backdrop grown to hold it first. Returns the share of the backdrop the
    /// copy covers, which the vibrant shader scales its screen UVs by.
    #[cfg(feature = "text")]
    pub(in crate::compositor) fn ready_vibrant_draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        width: u32,
        height: u32,
    ) -> Result<[f32; 2], CompositorError> {
        use crate::backend::pipelines::BlitCopyParams;
        use crate::backend::render_targets::RenderTarget;

        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        resources.ensure_vibrant_text_pipeline(device, queue);
        // The blit pipeline draws in the scene target's format.
        let format = resources.render_targets.scene.format;
        let (held_width, held_height, held_format) = resources
            .vibrant_backdrop
            .as_ref()
            .map_or((0, 0, format), |held| {
                (held.width, held.height, held.format)
            });
        if width > held_width || height > held_height || held_format != format {
            resources.vibrant_backdrop = Some(RenderTarget::new(
                device,
                width.max(held_width),
                height.max(held_height),
                format,
                Some("Vibrant Text Backdrop"),
            )?);
        }
        let backdrop = resources
            .vibrant_backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        // Blit through the isolated method (avoids uniform buffer conflicts).
        resources.blit_pipeline.encode_copy_isolated(
            encoder,
            queue,
            device,
            &BlitCopyParams {
                source: output,
                target: &backdrop.view,
                source_rect: None,
                tint: [1.0, 1.0, 1.0, 1.0],
                scissor_rect: None,
                corner_radii: [0.0; 4],
                sdf_clip_rect: None,
                dest_rect: Some([0.0, 0.0, width as f32, height as f32]),
                clear: false,
                viewport_width: backdrop.width,
                viewport_height: backdrop.height,
            },
        );

        Ok([
            width as f32 / backdrop.width as f32,
            height as f32 / backdrop.height as f32,
        ])
    }

    /// Renders a range of pre-uploaded vibrant text instances.
    ///
    /// Vibrant text automatically adapts color based on backdrop luminance:
    /// what `target` holds beneath it, copied into the vibrant backdrop first
    /// ([`ready_vibrant_draw`](Self::ready_vibrant_draw)).
    ///
    /// # Arguments
    /// * `device` - GPU device for bind group creation
    /// * `queue` - Queue for the backdrop copy's uniforms
    /// * `encoder` - Command encoder for render commands
    /// * `target` - Output texture view
    /// * `start` - Start index in vibrant instance buffer
    /// * `count` - Number of instances to render
    /// * `glyphs` - Which buffer holds those instances
    /// * `config` - Vibrant text configuration (colors, thresholds)
    /// * `clear` - The colour to clear `target` to first, when this is the
    ///   first pass to draw into it: the text adapts to that colour, so the
    ///   clear comes before the backdrop copy
    /// * `width` - Target width in pixels
    /// * `height` - Target height in pixels
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::compositor) fn render_vibrant_text_instance_range(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        start: u32,
        count: u32,
        glyphs: GlyphSource,
        config: &crate::api::text_content::VibrantTextConfig,
        clear: Option<wgpu::Color>,
        width: u32,
        height: u32,
        viewport_offset: [f32; 2],
        scissor_rect: Option<[u32; 4]>,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::VibrantTextUniforms;

        if count == 0 {
            return Ok(());
        }
        let clamped_scissor = match scissor_rect {
            Some([x, y, w, h]) => {
                match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                    Some(sc) => Some(sc),
                    None => return Ok(()),
                }
            }
            None => None,
        };
        if let Some(color) = clear {
            self.clear_target(encoder, target, color)?;
        }
        let backdrop_scale =
            self.ready_vibrant_draw(device, queue, encoder, target, width, height)?;

        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let vibrant_pipeline = resources
            .vibrant_text_pipeline
            .as_ref()
            .ok_or(CompositorError::VibrantTextPipelineNotInitialized)?;
        let glyph_atlas = resources
            .glyph_atlas
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;
        let vibrant_instance_buffer = match glyphs {
            GlyphSource::Frame => resources.vibrant_text_instance_buffer.as_ref(),
            GlyphSource::TransformedTree => resources.rtt_text_instance_buffer.as_ref(),
        }
        .ok_or(CompositorError::TextNotEnabled)?;
        let backdrop_view = &resources
            .vibrant_backdrop
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?
            .view;

        // Update uniforms with this config
        let uniforms = VibrantTextUniforms {
            viewport_size: [width as f32, height as f32],
            backdrop_scale,
            primary_color: config.primary_color,
            secondary_color: config.secondary_color,
            vibrancy_params: [
                config.lum_min,
                config.lum_max,
                config.contrast_boost,
                0.0, // reserved
            ],
            viewport_offset,
            _padding: [0.0, 0.0],
        };
        let vibrant_uniform_bind_group =
            vibrant_pipeline.create_uniform_bind_group(device, &uniforms);

        // Create bind groups for atlas and backdrop
        let atlas_bind_group =
            vibrant_pipeline.atlas_bind_group(device, glyph_atlas.texture_view());

        let backdrop_bind_group = vibrant_pipeline.backdrop_bind_group(device, backdrop_view);

        #[cfg(feature = "gpu-profiler")]
        let query = self
            .gpu_timestamps
            .as_ref()
            .map(|ts| ts.begin_pass_query("vibrant_text_instance_range", encoder));
        #[cfg(feature = "gpu-profiler")]
        let timestamp_writes = query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes());

        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Lumina Vibrant Text Instance Range Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: {
                #[cfg(feature = "gpu-profiler")]
                {
                    timestamp_writes
                }
                #[cfg(not(feature = "gpu-profiler"))]
                {
                    None
                }
            },
            occlusion_query_set: None,
            multiview_mask: None,
        });

        if let Some((cx, cy, cw, ch)) = clamped_scissor {
            render_pass.set_scissor_rect(cx, cy, cw, ch);
        }
        render_pass.set_pipeline(vibrant_pipeline.pipeline());
        render_pass.set_bind_group(0, &vibrant_uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_bind_group(2, &backdrop_bind_group, &[]);
        render_pass.set_vertex_buffer(0, vibrant_pipeline.vertex_buffer_slice());
        vibrant_instance_buffer.draw(&mut render_pass, start..start + count);

        drop(render_pass);

        #[cfg(feature = "gpu-profiler")]
        if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
            ts.end_query(encoder, query);
        }

        Ok(())
    }

    /// Returns the set of scroll container keys with valid content layer caches.
    ///
    /// Pass this to [`ViewTree::generate_clipped_scene_with_cache`] to skip
    /// generating quads/text for containers that will be blitted from cache.
    pub fn valid_content_layer_keys(
        &self,
        rebuild_counter: u64,
    ) -> std::collections::HashSet<String> {
        self.content_layer_cache.valid_keys(rebuild_counter)
    }

    /// Returns the scroll container keys whose cached content layers can
    /// serve *this frame*: per-container validity at the current interpolated
    /// offsets (epoch + quiescent render + offset within coverage), stale
    /// descendant offsets and the nesting rule accounted for.
    ///
    /// This is the renderer's per-frame decision; pass the result to
    /// [`ViewTree::generate_clipped_scene_with_cache`].
    pub fn valid_content_layer_keys_for_frame(
        &self,
        tree: &crate::layout::ViewTree,
        alpha: f32,
        rebuild_counter: u64,
    ) -> std::collections::HashSet<String> {
        self.content_layer_cache.valid_keys_for_frame(
            tree,
            alpha,
            rebuild_counter,
            self.state.scale_factor,
        )
    }

    /// Returns true if the content layer cache has no entries.
    ///
    /// Used in tests to verify that resize properly clears stale RTT textures.
    pub fn content_layer_cache_is_empty(&self) -> bool {
        self.content_layer_cache.is_empty()
    }

    /// Returns and resets the layer-filter cache `(hits, misses)` since the last call.
    ///
    /// Lets tests assert that a static filtered element is rendered + blurred once
    /// (a miss) and then composited from cache (hits) on subsequent frames.
    pub fn take_layer_filter_cache_stats(&mut self) -> (u32, u32) {
        self.layer_filter_cache.take_stats()
    }

    /// Texels the layer-filter cache holds; its memory is this many texels of
    /// the render format.
    pub fn layer_filter_cache_texels(&self) -> u64 {
        self.layer_filter_cache.texels()
    }

    /// Texels the layer-filter cache may hold: [`CACHED_LAYER_SCREENS`] of the
    /// window.
    pub(in crate::compositor) fn layer_cache_budget(&self) -> u64 {
        CACHED_LAYER_SCREENS * self.screen_texels()
    }

    /// Texels in the window: the unit layer memory is budgeted in, since it
    /// tracks both the device and how much filtered content can show.
    pub(in crate::compositor) fn screen_texels(&self) -> u64 {
        let (width, height) = self.state.physical_size;
        u64::from(width) * u64::from(height)
    }

    /// Renders quads immediately without managing the command encoder.
    ///
    /// Creates an encoder internally and submits immediately. For batched
    /// submission with other GPU work, use [`render_to_view`](Self::render_to_view)
    /// instead.
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError::NotInitialized`] if the compositor was not created
    /// with [`from_device`](Self::from_device).
    pub fn render_to_view_immediate(
        &mut self,
        target: &wgpu::TextureView,
        quads: &[QuadInstance],
        clear_color: Option<Color>,
        time: f64,
    ) -> Result<(), CompositorError> {
        // Clone Arcs to avoid borrow conflict
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Lumina Overlay Encoder"),
        });

        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.gpu_timestamps {
            timestamps.begin_frame(&device, &queue);
        }

        self.render_to_view(&mut encoder, target, quads, clear_color, time, None, None)?;

        queue.submit(std::iter::once(encoder.finish()));

        #[cfg(feature = "gpu-profiler")]
        if let Some(ref mut timestamps) = self.gpu_timestamps {
            timestamps.after_submit();
        }

        Ok(())
    }

    // ========================================================================
    // Occlusion Culling
    // ========================================================================

    /// Enables occlusion culling for render optimization.
    ///
    /// When enabled, the compositor tracks opaque regions and can skip rendering
    /// content that is fully occluded by layers above. This is particularly useful
    /// for desktop compositor scenarios where a fullscreen window occludes the wallpaper.
    ///
    /// # Performance
    ///
    /// - Fullscreen window over wallpaper: ~78% render cost reduction
    /// - Partial window coverage: proportional reduction
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::compositor::{OpaqueRegion, OcclusionResult};
    /// use lumina::layout::Rect;
    ///
    /// // Enable occlusion culling
    /// compositor.enable_occlusion_culling();
    ///
    /// // Each frame, clear and add opaque regions
    /// compositor.occlusion_tracker_mut().unwrap().clear();
    ///
    /// // Add fullscreen window as opaque (z=10)
    /// compositor.occlusion_tracker_mut().unwrap().add_opaque(
    ///     OpaqueRegion::new(0.0, 0.0, 1920.0, 1080.0, 10)
    /// );
    ///
    /// // Query: should we render the wallpaper (z=0)?
    /// let wallpaper = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    /// if compositor.is_layer_visible(&wallpaper, 0) {
    ///     // Render wallpaper
    /// } else {
    ///     // Skip wallpaper rendering - it's fully occluded
    /// }
    /// ```
    pub fn enable_occlusion_culling(&mut self) {
        if self.state.occlusion_tracker.is_none() {
            let (w, h) = self.logical_size();
            self.state.occlusion_tracker = Some(OcclusionTracker::new(w, h));
        }
    }

    /// Disables occlusion culling and frees the tracker.
    pub fn disable_occlusion_culling(&mut self) {
        self.state.occlusion_tracker = None;
    }

    /// Returns true if occlusion culling is enabled.
    #[inline]
    pub fn occlusion_culling_enabled(&self) -> bool {
        self.state.occlusion_tracker.is_some()
    }

    /// Returns a reference to the occlusion tracker, if enabled.
    ///
    /// Use this for read-only queries like visibility checks.
    #[inline]
    pub fn occlusion_tracker(&self) -> Option<&OcclusionTracker> {
        self.state.occlusion_tracker.as_ref()
    }

    /// Returns a mutable reference to the occlusion tracker, if enabled.
    ///
    /// Use this to add opaque regions and clear per-frame.
    #[inline]
    pub fn occlusion_tracker_mut(&mut self) -> Option<&mut OcclusionTracker> {
        self.state.occlusion_tracker.as_mut()
    }

    /// Queries whether a layer at the given z-index is visible.
    ///
    /// Returns `true` if the layer should be rendered, `false` if it's fully
    /// occluded and can be skipped.
    ///
    /// If occlusion culling is disabled, always returns `true`.
    ///
    /// # Arguments
    ///
    /// * `bounds` - The layer's bounds in logical pixels
    /// * `z_index` - The layer's z-index (lower = further back)
    pub fn is_layer_visible(&mut self, bounds: &crate::layout::Rect, z_index: i32) -> bool {
        match self.state.occlusion_tracker.as_mut() {
            Some(tracker) => !tracker.is_fully_occluded(bounds, z_index),
            None => true, // Culling disabled = always visible
        }
    }

    /// Clears the occlusion tracker for a new frame.
    ///
    /// Call this at the start of each frame before adding new opaque regions.
    /// If occlusion culling is disabled, this is a no-op.
    pub fn clear_occlusion(&mut self) {
        if let Some(tracker) = &mut self.state.occlusion_tracker {
            tracker.clear();
        }
    }

    // ==========================================================================
    // Render-to-Texture API
    // ==========================================================================

    /// Begins the clipped path's frame: the style registry's epoch, then the
    /// instance buffers' write tracking and append cursors.
    ///
    /// Buffer writes are immediate while render passes are deferred, so an
    /// RTT prep pass (a transformed tree's `render_quads_and_text_to_texture`)
    /// that records draws referencing style slots must not have those slots
    /// re-assigned by the terminal render call's own registration. The
    /// registry clears only if no prep pass began the epoch already; the
    /// caller then closes the frame by clearing the flag. Materials, like
    /// polygons, live while render calls draw them (`end_render_call`).
    ///
    /// The buffers' frame begins regardless, as the auto-backdrop path's
    /// terminal call begins it: prep passes write only the RTT buffers, which
    /// nothing writes after them, so resetting their cursors here readies the
    /// next frame without clobbering this one — and skipping it would carry one
    /// frame's write log and cursors into the next.
    ///
    /// Clearing styles each frame also keeps the dedup map from growing
    /// unbounded: without it, each new `InstanceStyle` (e.g. when material
    /// IDs shift between frames) would append forever.
    pub(in crate::compositor) fn prepare_frame_resources(&mut self) {
        let began_epoch = std::mem::replace(&mut self.state.frame_resources_prepared, true);
        if let Some(resources) = self.resources.as_mut() {
            if !began_epoch {
                resources.styles.clear();
                #[cfg(feature = "text")]
                if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                    glyph_styles.begin_frame();
                }
                #[cfg(feature = "text")]
                if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                    glyph_styles.begin_frame();
                }
            }
            resources.begin_frame();
        }
    }

    /// Starts the frame's style epoch for the direct render entry points
    /// (`render`, `render_with_auto_backdrop`, `render_instances`,
    /// `render_to_view`): clears the style dedup table once per frame so
    /// per-frame-unique appearances (animated colors) cannot accumulate
    /// across frames — unbounded growth re-uploads the whole table every
    /// frame and eventually exceeds wgpu's 128 MiB buffer-binding limit.
    ///
    /// Guarded by the same `frame_resources_prepared` flag as
    /// [`prepare_frame_resources`](Self::prepare_frame_resources), because
    /// the epoch must span *all* of a frame's calls: an RTT prep pass
    /// (`render_quads_and_text_to_texture`) records deferred passes whose
    /// style ids must still be valid when a later terminal call syncs the
    /// style buffer into the same submission. Style ids are append-stable
    /// within an epoch, so only the first call of the frame may clear.
    /// Every entry point then resets the flag immediately after preparing,
    /// mirroring `render_clipped_quads` — safe because prep passes begin
    /// the epoch themselves before the entry point runs, and every in-tree
    /// `render_to_view` caller submits its encoder before the next entry.
    pub(crate) fn prepare_frame_styles(&mut self) {
        if self.state.frame_resources_prepared {
            return;
        }
        self.state.frame_resources_prepared = true;
        if let Some(resources) = self.resources.as_mut() {
            resources.styles.clear();
            #[cfg(feature = "text")]
            if let Some(glyph_styles) = resources.glyph_styles.as_mut() {
                glyph_styles.begin_frame();
            }
        }
    }

    /// Resets the ViewTree target pool for the next frame.
    ///
    /// Call at the end of each frame to return all acquired targets to the pool.
    /// This must be called after all rendering is complete but before starting
    /// the next frame. Released images wait for reuse up to the frame's image
    /// budget, so the next frame's trees find theirs.
    pub fn reset_view_tree_targets(&mut self) {
        let idle = crate::compositor::resources::IdleLimit::Texels(self.transformed_tree_budget());
        if let Some(resources) = self.resources.as_mut() {
            let pool = &mut resources.view_tree_targets;
            pool.set_idle_limit(idle);
            pool.end_frame();
        }
    }
}
