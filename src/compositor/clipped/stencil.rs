//! Unified stencil-clip render arm for scene and offscreen layer targets.
//!
//! Writes a group's clip shapes into the stencil attachment (Pass 1), then
//! renders the group's content strata with the stencil test enabled (Pass 2),
//! interleaving stencil-tested backdrop blur sub-passes when the group contains
//! backdrop regions.

use crate::backend::render_targets::DepthStencilBuffer;
use crate::compositor::Compositor;
use crate::compositor::clip_planning::ClippedGroupRange;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::StencilTestParams;

use super::damage_plan::ClippedBackdropCache;
use super::{ClippedSurface, partial_scene_scissor};

impl Compositor {
    /// Renders a stencil-clipped group into `surface` (the caller must have
    /// already ensured `surface` is cleared if its initial load op was `Clear`,
    /// since stencil passes load color).
    ///
    /// Pass `stencil_override = None` for the main scene (uses
    /// `resources.clip_stencil_buffer`) or `Some(ds)` for an offscreen layer
    /// target's transient stencil buffer.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_stencil_clipped_group(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        gr: &ClippedGroupRange,
        frame_bind_group: &wgpu::BindGroup,
        stencil_override: Option<&DepthStencilBuffer>,
        scale: f32,
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let is_scene = surface.is_scene();
        let scissor = partial_scene_scissor(surface, backdrop_cache);
        if is_scene
            && backdrop_cache
                .and_then(|bc| bc.scene_damage_scissor)
                .is_some_and(|dmg| !dmg.is_full_viewport(surface.dims().0, surface.dims().1))
            && scissor.is_none()
        {
            return Ok(());
        }

        // Pass 1: Clear stencil and write clip shapes.
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let stencil_write = resources.sdf_stencil_write.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("stencil write pipeline not initialized".into())
            })?;
            let ds = match stencil_override {
                Some(ds) => ds,
                None => resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                    CompositorError::RenderFailed("clip stencil buffer not initialized".into())
                })?,
            };

            if is_scene {
                tracing::debug!(
                    stencil_start = gr.stencil_start,
                    stencil_count = gr.stencil_count,
                    content_start = gr.content_start(),
                    content_count = gr.content_count(),
                    clip_rect = ?gr.clip_rect,
                    stencil_buf = ?(ds.width, ds.height),
                    viewport = ?surface.dims(),
                    "Stencil clip group rendering"
                );
            }

            #[cfg(feature = "gpu-profiler")]
            let query = if is_scene {
                self.gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("clipped_stencil_write", encoder))
            } else {
                None
            };
            #[cfg(feature = "gpu-profiler")]
            let timestamp_writes = query
                .as_ref()
                .and_then(|q| q.render_pass_timestamp_writes());

            let mut stencil_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if is_scene {
                    "Lumina Stencil Write Pass"
                } else {
                    "Lumina Scroll RTT Stencil Write Pass"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: surface.view(),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(ds.as_stencil_attachment(true)),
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

            if let Some((cx, cy, cw, ch)) = scissor {
                stencil_pass.set_scissor_rect(cx, cy, cw, ch);
            }
            stencil_pass.set_pipeline(stencil_write.pipeline());
            stencil_pass.set_stencil_reference(stencil_write.stencil_reference());
            stencil_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
            stencil_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            stencil_pass.set_bind_group(2, frame_bind_group, &[]);
            stencil_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            resources.background_buffer.draw(
                &mut stencil_pass,
                gr.stencil_start..gr.stencil_start + gr.stencil_count,
            );
            drop(stencil_pass);

            #[cfg(feature = "gpu-profiler")]
            if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                ts.end_query(encoder, query);
            }
            self.record_capture_phase("clipped_stencil_write", 1, gr.stencil_count, surface.dims());
        }

        // Pass 2: Content with stencil test.
        // The stencil buffer persists across all strata — written once above,
        // never cleared between stratum boundaries.
        if gr.has_backdrop() {
            for stratum in &gr.strata {
                if stratum.count > 0 {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let stencil_test = resources.sdf_stencil_test.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed(
                            "stencil test pipeline not initialized".into(),
                        )
                    })?;
                    let ds = match stencil_override {
                        Some(ds) => ds,
                        None => resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "clip stencil buffer not initialized".into(),
                            )
                        })?,
                    };

                    let mut content_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(if is_scene {
                            "Lumina Stencil Backdrop Stratum Pass"
                        } else {
                            "Lumina Scroll RTT Stencil Content Pass"
                        }),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: surface.view(),
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Load,
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: Some(ds.as_stencil_attachment(false)),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });

                    if let Some((cx, cy, cw, ch)) = scissor {
                        content_pass.set_scissor_rect(cx, cy, cw, ch);
                    }
                    content_pass.set_pipeline(stencil_test.pipeline());
                    content_pass.set_stencil_reference(stencil_test.stencil_reference());
                    content_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    content_pass.set_bind_group(2, frame_bind_group, &[]);
                    content_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

                    let draws = crate::compositor::texture_batching::draw_textured_instances(
                        &mut content_pass,
                        &resources.background_buffer,
                        &self.state.scaled_quad_buffer,
                        stratum.start,
                        stratum.count,
                        &resources.materials,
                        textures,
                        None,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                    );
                    drop(content_pass);
                    self.record_capture_phase(
                        "clipped_stencil_backdrop_stratum",
                        draws,
                        stratum.count,
                        surface.dims(),
                    );
                }

                if !stratum.backdrop_regions.is_empty() {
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
                    let (stencil_view, stencil_reference) = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let stencil_reference = resources
                            .sdf_stencil_test
                            .as_ref()
                            .map(|p| p.stencil_reference())
                            .unwrap_or(1);
                        let view = match stencil_override {
                            Some(ds) => ds.view.clone(),
                            None => resources
                                .clip_stencil_buffer
                                .as_ref()
                                .ok_or_else(|| {
                                    CompositorError::RenderFailed(
                                        "clip stencil buffer not initialized".into(),
                                    )
                                })?
                                .view
                                .clone(),
                        };
                        (view, stencil_reference)
                    };

                    self.run_surface_backdrop_sub_pass(
                        &device,
                        &queue,
                        encoder,
                        surface,
                        stratum,
                        gr.clip_rect,
                        Some(StencilTestParams {
                            depth_stencil_view: &stencil_view,
                            stencil_reference,
                        }),
                        scale,
                        backdrop_cache,
                    )?;
                }
            }
        } else {
            // Single-shot stencil test pass (no backdrop regions).
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let stencil_test = resources.sdf_stencil_test.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("stencil test pipeline not initialized".into())
            })?;
            let ds = match stencil_override {
                Some(ds) => ds,
                None => resources.clip_stencil_buffer.as_ref().ok_or_else(|| {
                    CompositorError::RenderFailed("clip stencil buffer not initialized".into())
                })?,
            };

            #[cfg(feature = "gpu-profiler")]
            let query = if is_scene {
                self.gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("clipped_stencil_test", encoder))
            } else {
                None
            };
            #[cfg(feature = "gpu-profiler")]
            let timestamp_writes = query
                .as_ref()
                .and_then(|q| q.render_pass_timestamp_writes());

            let mut content_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(if is_scene {
                    "Lumina Stencil Test Pass"
                } else {
                    "Lumina Scroll RTT Stencil Content Pass"
                }),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: surface.view(),
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: Some(ds.as_stencil_attachment(false)),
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

            if let Some((cx, cy, cw, ch)) = scissor {
                content_pass.set_scissor_rect(cx, cy, cw, ch);
            }
            content_pass.set_pipeline(stencil_test.pipeline());
            content_pass.set_stencil_reference(stencil_test.stencil_reference());
            content_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
            content_pass.set_bind_group(2, frame_bind_group, &[]);
            content_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

            let draws = crate::compositor::texture_batching::draw_textured_instances(
                &mut content_pass,
                &resources.background_buffer,
                &self.state.scaled_quad_buffer,
                gr.content_start(),
                gr.content_count(),
                &resources.materials,
                textures,
                None,
                resources.sdf_pipeline.dummy_texture_bind_group(),
            );
            drop(content_pass);

            #[cfg(feature = "gpu-profiler")]
            if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                ts.end_query(encoder, query);
            }
            self.record_capture_phase(
                "clipped_stencil_test",
                draws,
                gr.content_count(),
                surface.dims(),
            );
        }

        Ok(())
    }
}
