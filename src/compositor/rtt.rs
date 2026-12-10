//! Offscreen render-to-texture (RTT) rendering for transformed view subtrees.

use std::sync::Arc;

#[cfg(feature = "text")]
use crate::api::Color;
#[cfg(feature = "text")]
use crate::backend::buffers::RenderLayer;
#[cfg(feature = "text")]
use crate::backend::pipelines::TextUniforms;
use crate::compositor::Compositor;
#[cfg(feature = "text")]
use crate::compositor::compositor::GlyphSource;
#[cfg(feature = "text")]
use crate::compositor::diagnostics::trace_text_upload;
use crate::compositor::error::CompositorError;

/// A transformed tree's text's z in its image, normalised over `0..=max_z` as
/// the image's quads' are, so it stays inside the depth range.
#[cfg(feature = "text")]
fn rtt_glyph_z(z: f32, max_z: f32) -> f32 {
    if max_z > 0.0 {
        (z / max_z) * 0.999 + 0.0005
    } else {
        0.5
    }
}

impl Compositor {
    /// Renders quads and text directly to an offscreen texture.
    ///
    /// Takes a transformed tree's untransformed quads and text, renders them
    /// at the display's resolution into the top-left corner of a pooled
    /// target, and returns the target's index. See
    /// [`transformed_tree_quad`](Self::transformed_tree_quad), which shows it.
    ///
    /// # Arguments
    /// * `device` - GPU device for resource creation
    /// * `queue` - GPU queue for buffer uploads
    /// * `encoder` - Command encoder for render commands
    /// * `quads` - Quads to render (in untransformed coordinates)
    /// * `text` - Positioned text to render (in untransformed coordinates)
    /// * `bounds` - Bounds of the content for target sizing
    ///
    /// # Returns
    /// The target's index in the view-tree target pool, or an error if the
    /// pool is exhausted.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_quads_and_text_to_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        quads: &[crate::api::Quad],
        text: &[crate::layout::PositionedText],
        bounds: crate::layout::Rect,
        textures: Option<&crate::backend::textures::TextureManager>,
        time: f64,
        cursor: Option<&crate::backend::cursors::CursorPosition>,
    ) -> Result<usize, CompositorError> {
        #[cfg(feature = "text")]
        use crate::compositor::state::QueuedText;
        use crate::compositor::state::SortedRenderData;

        // The quads and glyphs below scale to device pixels, so the target and
        // its viewport must too.
        let (width, height) =
            crate::compositor::transformed_tree::physical_extent(bounds, self.state.scale_factor);

        // This pass populates the style table; make sure the frame's style
        // epoch has begun so the ids recorded here stay valid until the
        // terminal render call syncs and submits. No-op when a fade prep or
        // earlier RTT pass already began the epoch.
        self.prepare_frame_styles();

        // Acquire target from pool
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let target_index = resources
            .view_tree_targets
            .acquire(device, width, height, 1)
            .map_err(|e| {
                CompositorError::RenderFailed(format!("a transformed tree's image: {e}"))
            })?;

        // Convert Quad -> QuadInstance, translating to RTT texture coordinates.
        // The quads have positions in ViewTree's coordinate space (starting at bounds.x, bounds.y),
        // but the RTT texture viewport is (0, 0, width, height). We translate by -bounds.x/y.
        let offset_x = bounds.x;
        let offset_y = bounds.y;
        let quad_instances: Vec<_> = quads
            .iter()
            .map(|q| {
                let mut instance = q.to_instance(self);
                instance.position[0] -= offset_x;
                instance.position[1] -= offset_y;
                instance
            })
            .collect();

        // Convert PositionedText -> QueuedText with full TextStyle support
        // Also translate text positions to RTT texture coordinates
        #[cfg(feature = "text")]
        use crate::text::{TextStyle, TextTransform};
        #[cfg(feature = "text")]
        let queued_text: Vec<QueuedText> = text
            .iter()
            .map(|p| {
                let style = if p.shadow.is_some() || p.outline.is_some() {
                    Some(TextStyle {
                        fill: p.color,
                        shadow_color: p
                            .shadow
                            .as_ref()
                            .map(|s| s.color.into())
                            .unwrap_or_default(),
                        shadow_offset: p.shadow.as_ref().map(|s| s.offset).unwrap_or_default(),
                        shadow_blur: p.shadow.as_ref().map(|s| s.blur).unwrap_or_default(),
                        outline_color: p
                            .outline
                            .as_ref()
                            .map(|o| o.color.into())
                            .unwrap_or_default(),
                        outline_width: p.outline.as_ref().map(|o| o.width).unwrap_or_default(),
                        transform: TextTransform::default(),
                        letter_spacing: p.letter_spacing,
                    })
                } else {
                    None
                };
                // Translate text position and clip bounds to RTT texture coordinates
                let clip_bounds = p
                    .clip_bounds
                    .map(|[x, y, w, h]| [x - offset_x, y - offset_y, w, h]);
                QueuedText {
                    content: p.text.clone(),
                    spans: p.spans.clone(),
                    position: [p.x - offset_x, p.y - offset_y],
                    z_index: p.z_index,
                    font_size: p.font_size,
                    line_height: p.line_height,
                    color: Color::from_linear_array(p.color),
                    paper: p.paper.map(|[r, g, b]| Color::linear_rgb(r, g, b)),
                    max_width: Some(p.width),
                    scalable: p.scalable,
                    style,
                    clip_bounds,
                    vibrant: p.vibrant,
                    render_layer: RenderLayer::Background,
                    font_family: p.font_family.clone(),
                    letter_spacing: p.letter_spacing,
                    font_weight: p.font_weight,
                    font_style: p.font_style,
                    font_features: p.font_features.clone(),
                    text_scale: p.text_scale,
                    rotation: p.rotation,
                    overflow: p.overflow,
                    scroll_container_key: None,
                    // Whole subtree renders into one RTT here; nested filter
                    // routing is not handled on this render-transform path (as
                    // with `scroll_container_key` above).
                    filter_layer: None,
                    isolated_layer: None,
                    screen_layer: None,
                    view_key: None,
                    edit_text_id: None,
                    edit_info: None,
                }
            })
            .collect();

        // Build sorted render data (including span backgrounds, underlines,
        // strikethroughs, selections, and carets for transformed trees).
        #[cfg(feature = "text")]
        let render_data = {
            let scale = self.state.scale_factor;
            let decos = if let Some(resources) = self.resources.as_mut() {
                crate::compositor::render::text_helpers::generate_text_decoration_quads(
                    &mut self.state,
                    resources,
                    &queued_text,
                    scale,
                    false,
                )
            } else {
                crate::compositor::render::text_helpers::TextDecorationQuads::default()
            };
            let mut all_quads = quad_instances;
            all_quads.extend(decos.under_text);
            all_quads.extend(decos.over_text);
            let sdf_ready = self
                .resources
                .as_ref()
                .is_some_and(|r| r.has_sdf_text_support());
            SortedRenderData::from_items(&all_quads, queued_text, sdf_ready)
        };
        #[cfg(not(feature = "text"))]
        let render_data = {
            crate::compositor::note_dropped_text(text.len());
            self.note_dropped(super::Dropped::TextFeature, text.len());
            SortedRenderData::from_quads(&quad_instances)
        };

        // Store queue reference for text rendering
        self.state.stored_queue = Some(Arc::new(queue.clone()));

        // Append quads to rtt_buffer via the style-indexed instancing path
        // (Phase 15). `scale_and_append_to_buffer` converts each QuadInstance
        // into the CompactInstance format the SDF pipeline's vertex layout
        // expects, populates the shared style buffer, and z-normalizes to
        // [0,1] to avoid GPU clipping. It appends at the buffer's per-frame
        // cursor — this function runs once per transformed tree,
        // and its render passes execute at submit time, so a second call
        // writing at offset 0 would clobber the first pass's instances. Then
        // sync the material/gradient/polygon/style caches (the quads
        // registered materials via `to_instance`) so the bind group reflects
        // this RTT pass's data.
        let mut rtt_instance_base = 0u32;
        if !render_data.sorted_quads.is_empty() {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let (base, _count) = self.state.scale_and_append_to_buffer(
                device,
                queue,
                &mut resources.rtt_buffer,
                &mut resources.styles,
                &render_data.sorted_quads,
                Some(render_data.min_z),
                Some(render_data.max_z),
            );
            rtt_instance_base = base;

            resources.sync_tables(device, queue, true)?;
        }

        // Frame uniforms for the offscreen target size. Quads above were
        // shifted by (-offset_x, -offset_y) in logical space, so shift the
        // cursor by the same offset to keep cursor projection aligned.
        let mut frame_uniforms = self.frame_uniforms([width as f32, height as f32], time, cursor);
        frame_uniforms.cursor_x -= offset_x;
        frame_uniforms.cursor_y -= offset_y;
        let frame_bind_group = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(device, &frame_uniforms, None)
        };

        // Render batches to offscreen target
        use crate::compositor::state::RenderBatch;
        let mut is_first = true;
        for batch in &render_data.batches {
            match batch {
                RenderBatch::Quads { start, count } => {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let target_view = &resources.view_tree_targets.get(target_index).view;
                    let load_op = if is_first {
                        wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: 0.0,
                            b: 0.0,
                            a: 0.0,
                        })
                    } else {
                        wgpu::LoadOp::Load
                    };

                    let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("RTT Quads Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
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

                    render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    render_pass.set_bind_group(2, &frame_bind_group, &[]);
                    render_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    // Batch ranges are relative to this call's upload; the
                    // pass's instances were appended at `rtt_instance_base`.
                    // Textured quads bind their texture like the main pass
                    // does, or a raster image flattens to its bare fill.
                    crate::compositor::texture_batching::draw_appended_textured_instances(
                        &mut render_pass,
                        &resources.rtt_buffer,
                        &render_data.sorted_quads,
                        rtt_instance_base,
                        *start,
                        *count,
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::Text { lane, texts } => {
                    self.render_rtt_text_batch(
                        encoder,
                        target_index,
                        *lane,
                        texts,
                        width,
                        height,
                        is_first,
                        render_data.max_z,
                    )?;
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::VibrantText { config, texts } => {
                    self.render_rtt_vibrant_text_batch(
                        encoder,
                        target_index,
                        texts,
                        config,
                        width,
                        height,
                        is_first,
                        render_data.max_z,
                    )?;
                    is_first = false;
                }
            }
        }

        Ok(target_index)
    }

    /// Renders a text batch, all of whose texts draw through `lane`, to an
    /// RTT target.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        lane: crate::compositor::state::TextLane,
        texts: &[crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        use crate::compositor::state::TextLane;

        let texts: Vec<&crate::compositor::state::QueuedText> = texts.iter().collect();
        match lane {
            #[cfg(feature = "text-sdf")]
            TextLane::Scalable => self.render_rtt_sdf_text_batch(
                encoder,
                target_index,
                &texts,
                width,
                height,
                is_first,
                max_z,
            ),
            TextLane::Plain | TextLane::Styled => self.render_rtt_raster_text_batch(
                encoder,
                target_index,
                &texts,
                width,
                height,
                is_first,
                max_z,
            ),
        }
    }

    /// The plain glyph quads of a transformed tree's `texts`, in its image's
    /// device pixels, their z normalised over `0..=max_z` as the image's
    /// quads' are.
    #[cfg(feature = "text")]
    fn rtt_plain_glyphs(
        &mut self,
        texts: &[&crate::compositor::state::QueuedText],
        max_z: f32,
    ) -> Result<
        (
            Vec<crate::backend::buffers::TextInstance>,
            Vec<crate::backend::buffers::TextInstance>,
        ),
        CompositorError,
    > {
        let queue = self
            .state
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        let text_blend = self.state.text_blend_space;
        // Glyphs come out of shaping in logical units, and the target is in
        // device pixels, as the main text passes' glyphs and targets are.
        let scale = self.state.scale_factor;
        let mut text_instances = Vec::new();
        let mut color_instances = Vec::new();
        for text in texts {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources
                .text_renderer
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources
                .glyph_atlas
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let color_atlas = resources.color_glyph_atlas.as_mut();

            let buffer =
                crate::compositor::render::text_helpers::create_text_buffer(text_renderer, text);
            let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
            let per_glyph_assumed_paper =
                text.paper.is_none() && !text_blend.is_linear() && !resolved.is_empty();

            let prepared = text_renderer.prepare_buffer_rich_spaced(
                &buffer,
                glyph_atlas,
                color_atlas,
                queue,
                text.position,
                text.color.into(),
                text.letter_spacing,
                &resolved,
            );

            // Apply subtree scale and planar rotation to glyph quads
            let ts = text.text_scale;
            let has_ts = (ts - 1.0).abs() >= 0.001;
            let has_rot = text.rotation.abs() > 1e-6;
            let origin = text.position;
            let rot_pivot = [origin[0] * scale, origin[1] * scale];
            let default_paper = text.blend_paper(text_blend);
            // Set z_index on instances (normalized to [0,1] range to avoid GPU clipping)
            text_instances.extend(prepared.mask.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_plain_glyph(&i, ts, origin);
                }
                i = i.scaled(scale);
                if has_rot {
                    crate::compositor::render::text::rotate_plain_glyph(
                        &mut i,
                        text.rotation,
                        rot_pivot,
                    );
                }
                i.z_index[0] = rtt_glyph_z(text.z_index, max_z);
                i.paper = if per_glyph_assumed_paper {
                    let assumed = crate::math::text_blend::assumed_paper([
                        i.color[0], i.color[1], i.color[2],
                    ]);
                    [
                        assumed.paper[0],
                        assumed.paper[1],
                        assumed.paper[2],
                        assumed.strength,
                    ]
                } else {
                    default_paper
                };
                i
            }));
            color_instances.extend(prepared.color.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_plain_glyph(&i, ts, origin);
                }
                i = i.scaled(scale);
                if has_rot {
                    crate::compositor::render::text::rotate_plain_glyph(
                        &mut i,
                        text.rotation,
                        rot_pivot,
                    );
                }
                i.z_index[0] = rtt_glyph_z(text.z_index, max_z);
                i
            }));
        }

        Ok((text_instances, color_instances))
    }

    /// The styled glyph quads of a transformed tree's styled `texts` (each
    /// run's layers in paint order: shadows, rings, fills), plus any RGBA
    /// color glyphs in those runs, in the image's device pixels.
    #[cfg(feature = "text")]
    fn rtt_styled_glyphs(
        &mut self,
        texts: &[&crate::compositor::state::QueuedText],
        max_z: f32,
    ) -> Result<
        (
            Vec<crate::backend::buffers::StyledTextInstance>,
            Vec<crate::backend::buffers::TextInstance>,
        ),
        CompositorError,
    > {
        let queue = self
            .state
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let scale = self.state.scale_factor;
        let text_blend = self.state.text_blend_space;
        let mut glyphs = Vec::new();
        let mut color_glyphs = Vec::new();
        for text in texts {
            let Some(mut style) = text.style else {
                continue;
            };
            style.letter_spacing = text.letter_spacing;
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let text_renderer = resources
                .text_renderer
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let glyph_atlas = resources
                .glyph_atlas
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?;
            let color_atlas = resources.color_glyph_atlas.as_mut();

            let buffer =
                crate::compositor::render::text_helpers::create_text_buffer(text_renderer, text);
            let resolved = crate::text::spans::resolve_spans(&text.content, &text.spans);
            let prepared = text_renderer.prepare_buffer_rich_styled(
                &buffer,
                glyph_atlas,
                color_atlas,
                queue,
                text.position,
                style,
                &resolved,
            );

            let ts = text.text_scale;
            let has_ts = (ts - 1.0).abs() >= 0.001;
            let has_rot = text.rotation.abs() > 1e-6;
            let origin = text.position;
            let rot_pivot = [origin[0] * scale, origin[1] * scale];
            let enlarged = if has_ts { ts } else { 1.0 } * scale;
            let style_rows = self.resources.as_mut().map_or_else(
                || vec![0],
                |resources| {
                    crate::compositor::render::text_helpers::intern_span_glyph_styles(
                        resources,
                        text,
                        &resolved,
                        text_blend,
                        enlarged,
                        crate::text::GlyphDilation::Undilated,
                    )
                },
            );
            let base_style = style_rows.first().copied().unwrap_or(0);
            glyphs.extend(prepared.styled.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_styled_glyph(&i, ts, origin);
                }
                i = i.scaled(scale);
                if has_rot {
                    crate::compositor::render::text::rotate_styled_glyph(
                        &mut i,
                        text.rotation,
                        rot_pivot,
                    );
                }
                i.z_index[0] = rtt_glyph_z(text.z_index, max_z);
                i.style = style_rows
                    .get(i.style as usize)
                    .copied()
                    .unwrap_or(base_style);
                i
            }));
            color_glyphs.extend(prepared.color.into_iter().map(|mut i| {
                if has_ts {
                    i = crate::compositor::render::text::scale_plain_glyph(&i, ts, origin);
                }
                i = i.scaled(scale);
                if has_rot {
                    crate::compositor::render::text::rotate_plain_glyph(
                        &mut i,
                        text.rotation,
                        rot_pivot,
                    );
                }
                i.z_index[0] = rtt_glyph_z(text.z_index, max_z);
                i
            }));
        }
        Ok((glyphs, color_glyphs))
    }

    /// Draws RGBA color glyph instances into an RTT target via the shared
    /// append-only RTT text instance buffer.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_color_glyphs(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        color_instances: &[crate::backend::buffers::TextInstance],
        width: u32,
        height: u32,
        is_first: bool,
    ) -> Result<(), CompositorError> {
        if color_instances.is_empty() {
            return Ok(());
        }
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
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            resources.ensure_color_text_pipeline(&device, &queue);
        }
        let rtt_instances = self.append_rtt_glyphs(color_instances, "rtt-color", |resources| {
            resources.rtt_text_instance_buffer.as_mut()
        })?;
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
        let rtt_text_instance_buffer = resources
            .rtt_text_instance_buffer
            .as_ref()
            .ok_or(CompositorError::TextNotEnabled)?;

        let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
            .with_blend_space(self.blend_space());
        let uniform_bind_group = color_pipeline.create_uniform_bind_group(&device, &uniforms);
        let atlas_bind_group = color_pipeline.atlas_bind_group(&device, atlas_view);

        let load_op = if is_first {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };
        let target_view = &resources.view_tree_targets.get(target_index).view;
        let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("RTT Color Text Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target_view,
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
        render_pass.set_pipeline(color_pipeline.pipeline());
        render_pass.set_bind_group(0, &uniform_bind_group, &[]);
        render_pass.set_bind_group(1, &atlas_bind_group, &[]);
        render_pass.set_vertex_buffer(0, color_pipeline.vertex_buffer().slice(..));
        rtt_text_instance_buffer.draw(&mut render_pass, rtt_instances);
        Ok(())
    }

    /// Appends a transformed tree's `glyphs` to the RTT text buffer `buffer`
    /// picks, after any earlier RTT text pass this frame (one per transformed
    /// tree): an offset-0 write would clobber the earlier pass's glyphs before
    /// the GPU reads them. Returns where they landed.
    #[cfg(feature = "text")]
    fn append_rtt_glyphs<T: bytemuck::Pod>(
        &mut self,
        glyphs: &[T],
        pass: &'static str,
        buffer: impl FnOnce(
            &mut crate::compositor::resources::CompositorResources,
        ) -> Option<&mut crate::compositor::resources::InstanceBuffer<T>>,
    ) -> Result<std::ops::Range<u32>, CompositorError> {
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        let queue = self
            .state
            .stored_queue
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        trace_text_upload(glyphs.len() as u32, pass);
        let base = buffer(
            self.resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?,
        )
        .ok_or(CompositorError::TextNotEnabled)?
        .append_writer(&device)
        .write(queue, glyphs);
        if let Some(resources) = self.resources.as_mut() {
            resources.sync_glyph_styles(&device, queue)?;
        }
        Ok(base..base + glyphs.len() as u32)
    }

    /// Draws a transformed tree's vibrant `texts` into its image, adapting to
    /// what the image holds beneath them, as a scroll container's vibrant text
    /// adapts to the container's own content.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_vibrant_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[crate::compositor::state::QueuedText],
        config: &crate::api::text_content::VibrantTextConfig,
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        let texts: Vec<_> = texts.iter().collect();
        let (glyphs, color_glyphs) = self.rtt_plain_glyphs(&texts, max_z)?;
        let mut first = is_first;
        if !glyphs.is_empty() {
            let range = self.append_rtt_glyphs(&glyphs, "rtt-vibrant", |resources| {
                resources.rtt_text_instance_buffer.as_mut()
            })?;
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let queue = Arc::clone(
                self.state
                    .stored_queue
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?,
            );
            let target = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?
                .view_tree_targets
                .get(target_index)
                .view
                .clone();
            self.render_vibrant_text_instance_range(
                &device,
                &queue,
                encoder,
                &target,
                range.start,
                range.end - range.start,
                GlyphSource::TransformedTree,
                config,
                first.then_some(wgpu::Color::TRANSPARENT),
                width,
                height,
                [0.0, 0.0],
                None,
            )?;
            first = false;
        }
        self.render_rtt_color_glyphs(encoder, target_index, &color_glyphs, width, height, first)
    }

    /// Raster lane of [`render_rtt_text_batch`](Self::render_rtt_text_batch):
    /// its plain runs, then its styled runs, as the main passes draw a batch.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_raster_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        let (styled, plain): (Vec<_>, Vec<_>) = texts.iter().partition(|t| t.style.is_some());
        self.render_rtt_plain_text_batch(
            encoder,
            target_index,
            &plain,
            width,
            height,
            is_first,
            max_z,
        )?;
        self.render_rtt_styled_text_batch(
            encoder,
            target_index,
            &styled,
            width,
            height,
            is_first && plain.is_empty(),
            max_z,
        )
    }

    /// Styled runs (shadows and outlines) of the raster lane.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_styled_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        if texts.is_empty() {
            return Ok(());
        }
        let (glyphs, color_glyphs) = self.rtt_styled_glyphs(texts, max_z)?;
        let mut first = is_first;
        if !glyphs.is_empty() {
            let range = self.append_rtt_glyphs(&glyphs, "rtt-styled", |resources| {
                resources.rtt_styled_text_instance_buffer.as_mut()
            })?;
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            let target = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?
                .view_tree_targets
                .get(target_index)
                .view
                .clone();
            self.render_styled_text_instance_range(
                &device,
                encoder,
                &target,
                range.start,
                range.end - range.start,
                GlyphSource::TransformedTree,
                wgpu::Color::TRANSPARENT,
                first,
                width,
                height,
                None,
            )?;
            first = false;
        }
        self.render_rtt_color_glyphs(encoder, target_index, &color_glyphs, width, height, first)
    }

    /// Plain runs of the raster lane.
    #[cfg(feature = "text")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_plain_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        if texts.is_empty() {
            return Ok(());
        }
        let (text_instances, color_instances) = self.rtt_plain_glyphs(texts, max_z)?;
        let mut first = is_first;
        if !text_instances.is_empty() {
            let rtt_instances =
                self.append_rtt_glyphs(&text_instances, "rtt-plain", |resources| {
                    resources.rtt_text_instance_buffer.as_mut()
                })?;
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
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
            let rtt_text_instance_buffer = resources
                .rtt_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            // Each transformed tree renders at its own content size.
            let uniforms = TextUniforms::new([width as f32, height as f32], [0.0, 0.0])
                .with_blend_space(self.blend_space())
                .with_glyph_contrast(resources.glyph_contrast);
            let text_uniform_bind_group =
                text_pipeline.create_uniform_bind_group(&device, &uniforms);

            let atlas_bind_group =
                text_pipeline.atlas_bind_group(&device, glyph_atlas.texture_view());

            let load_op = if first {
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                })
            } else {
                wgpu::LoadOp::Load
            };

            // Get target view from resources
            let target_view = &resources.view_tree_targets.get(target_index).view;

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("RTT Text Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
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

            render_pass.set_pipeline(text_pipeline.pipeline());
            render_pass.set_bind_group(0, &text_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_vertex_buffer(0, text_pipeline.vertex_buffer().slice(..));
            rtt_text_instance_buffer.draw(&mut render_pass, rtt_instances);
            first = false;
        }
        self.render_rtt_color_glyphs(
            encoder,
            target_index,
            &color_instances,
            width,
            height,
            first,
        )
    }

    /// SDF (scalable) lane of [`render_rtt_text_batch`](Self::render_rtt_text_batch).
    ///
    /// Mirrors the raster lane: instances append at the dedicated RTT SDF
    /// buffer's per-frame cursor (an offset-0 write here would clobber an
    /// earlier transformed tree's glyphs before the GPU reads them, and the shared
    /// SDF buffer belongs to the clipped path's single per-frame upload).
    #[cfg(feature = "text-sdf")]
    #[allow(clippy::too_many_arguments)]
    fn render_rtt_sdf_text_batch(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target_index: usize,
        texts: &[&crate::compositor::state::QueuedText],
        width: u32,
        height: u32,
        is_first: bool,
        max_z: f32,
    ) -> Result<(), CompositorError> {
        use crate::backend::pipelines::SdfTextUniforms;

        if texts.is_empty() {
            return Ok(());
        }

        let queue = self
            .state
            .stored_queue
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        // Glyphs come out of shaping in logical units, and the target is in
        // device pixels — matching the raster lane.
        let scale = self.state.scale_factor;
        let mut sdf_instances = Vec::new();
        let mut color_instances = Vec::new();
        for text in texts {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            // Clip bounds arrive already translated to RTT-local space.
            let prepared = crate::compositor::render::text_helpers::sdf_text_instances(
                resources,
                &queue,
                text,
                scale,
                self.state.text_blend_space,
            )?;
            let z = if max_z > 0.0 {
                (text.z_index / max_z) * 0.999 + 0.0005
            } else {
                0.5
            };
            sdf_instances.extend(prepared.sdf.into_iter().map(|i| i.z(z)));
            color_instances.extend(prepared.color.into_iter().map(|i| i.z(z)));
        }

        let mut first = is_first;
        if !sdf_instances.is_empty() {
            let device = self
                .state
                .stored_device
                .clone()
                .ok_or(CompositorError::NotInitialized)?;
            // Append after any earlier transformed tree's SDF pass this frame.
            trace_text_upload(sdf_instances.len() as u32, "rtt-sdf");
            let rtt_base = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?
                .rtt_sdf_text_instance_buffer
                .as_mut()
                .ok_or(CompositorError::TextNotEnabled)?
                .append_writer(&device)
                .write(&queue, &sdf_instances);
            let rtt_instances = rtt_base..rtt_base + sdf_instances.len() as u32;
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
            let rtt_sdf_instance_buffer = resources
                .rtt_sdf_text_instance_buffer
                .as_ref()
                .ok_or(CompositorError::TextNotEnabled)?;

            // Each transformed tree renders at its own size.
            let sdf_uniforms = SdfTextUniforms::new(
                [width as f32, height as f32],
                [sdf_atlas.size() as f32, sdf_atlas.size() as f32],
                4.0, // SDF range - should match generator config
            )
            .with_blend_space(crate::backend::BlendSpace::of_format(
                resources.sdf_pipeline.surface_format(),
            ))
            .with_glyph_contrast(resources.glyph_contrast);
            let sdf_text_uniform_bind_group =
                sdf_text_pipeline.create_uniform_bind_group(&device, &sdf_uniforms);

            let atlas_bind_group =
                sdf_text_pipeline.atlas_bind_group(&device, sdf_atlas.texture_view());
            let style_bind_group = sdf_text_pipeline.create_style_bind_group(
                &device,
                resources
                    .glyph_styles
                    .as_ref()
                    .ok_or(CompositorError::TextNotEnabled)?
                    .gpu_buffer(),
            );

            let load_op = if first {
                wgpu::LoadOp::Clear(wgpu::Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                })
            } else {
                wgpu::LoadOp::Load
            };

            let target_view = &resources.view_tree_targets.get(target_index).view;

            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("RTT SDF Text Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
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
            render_pass.set_pipeline(sdf_text_pipeline.pipeline());
            render_pass.set_bind_group(0, &sdf_text_uniform_bind_group, &[]);
            render_pass.set_bind_group(1, &atlas_bind_group, &[]);
            render_pass.set_bind_group(2, &style_bind_group, &[]);
            render_pass.set_vertex_buffer(0, sdf_text_pipeline.vertex_buffer().slice(..));
            rtt_sdf_instance_buffer.draw(&mut render_pass, rtt_instances);
            first = false;
        }
        self.render_rtt_color_glyphs(
            encoder,
            target_index,
            &color_instances,
            width,
            height,
            first,
        )
    }
}
