//! Unified stencil-clip render arm for scene and offscreen layer targets.
//!
//! Writes a group's clip shapes into the stencil attachment (Pass 1), then
//! renders the group's content strata with the stencil test enabled (Pass 2),
//! interleaving stencil-tested backdrop blur sub-passes when the group contains
//! backdrop regions.

use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::render_targets::DepthStencilBuffer;
use crate::compositor::Compositor;
use crate::compositor::blend_draw::{
    BlendDrawParams, BlendStencilTarget, QuadBufferSlot, draw_blended_quad_ranges,
};
use crate::compositor::clip_planning::ClippedGroupRange;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::StencilTestParams;

use super::damage_plan::ClippedBackdropCache;
use super::{ClippedSurface, partial_scene_scissor};

impl Compositor {
    /// Clears `ds` to `0` and writes `stencil_count` nested clip shapes from
    /// `background_buffer[stencil_start..stencil_start + stencil_count]` into
    /// `ds` in a single render pass using `CompareFunction::Equal` +
    /// `StencilOperation::IncrementClamp`.
    ///
    /// Shape `level` (`0..stencil_count`) tests `stencil == level` and
    /// increments matching pixels to `level + 1`, so after the pass a pixel has
    /// `stencil == stencil_count` if and only if it lies inside the exact
    /// geometric intersection of every ancestor clip shape. Clearing on entry
    /// guarantees sibling groups and nested RTTs never observe stale stencil
    /// bits from prior draws.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_stencil_intersection_write(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        color_view: &wgpu::TextureView,
        surface_dims: (u32, u32),
        is_scene: bool,
        scissor: Option<(u32, u32, u32, u32)>,
        frame_bind_group: &wgpu::BindGroup,
        stencil_override: Option<&DepthStencilBuffer>,
        stencil_start: u32,
        stencil_count: u32,
    ) -> Result<(), CompositorError> {
        if stencil_count == 0 {
            return Ok(());
        }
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

        crate::compositor::gpu_timestamps::with_timestamped_pass(
            is_scene.then_some(self.gpu_timestamps.as_ref()).flatten(),
            "clipped_stencil_write",
            encoder,
            |encoder, timestamp_writes| {
                let mut stencil_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(if is_scene {
                        "Lumina Stencil Write Pass"
                    } else {
                        "Lumina RTT Stencil Write Pass"
                    }),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: color_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: Some(ds.as_stencil_attachment(true)),
                    timestamp_writes,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });

                if let Some((cx, cy, cw, ch)) = scissor {
                    stencil_pass.set_scissor_rect(cx, cy, cw, ch);
                }
                stencil_pass.set_pipeline(stencil_write.pipeline());
                stencil_pass.set_bind_group(
                    0,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                    &[],
                );
                stencil_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                stencil_pass.set_bind_group(2, frame_bind_group, &[]);
                stencil_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

                // Draw each nested shape in order: level 0 increments 0->1,
                // level 1 increments 1->2 only where level 0 passed, ...,
                // level k increments k->k+1 only in the intersection of 0..=k.
                for level in 0..stencil_count {
                    stencil_pass.set_stencil_reference(level);
                    resources.background_buffer.draw(
                        &mut stencil_pass,
                        stencil_start + level..stencil_start + level + 1,
                    );
                }
            },
        );
        self.record_capture_phase(
            "clipped_stencil_write",
            stencil_count,
            stencil_count,
            surface_dims,
        );
        Ok(())
    }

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
        frame_uniforms: &SdfFrameUniforms,
        frame_bind_group: &wgpu::BindGroup,
        stencil_override: Option<&DepthStencilBuffer>,
        target_opaque: bool,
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

        // Pass 1: Clear stencil to 0 and intersect all nested clip shapes
        // (`0 -> 1 -> ... -> gr.stencil_count`).
        if is_scene {
            tracing::debug!(
                stencil_start = gr.stencil_start,
                stencil_count = gr.stencil_count,
                content_start = gr.content_start(),
                content_count = gr.content_count(),
                clip_rect = ?gr.clip_rect,
                viewport = ?surface.dims(),
                "Stencil clip group rendering"
            );
        }
        self.encode_stencil_intersection_write(
            encoder,
            surface.view(),
            surface.dims(),
            is_scene,
            scissor,
            frame_bind_group,
            stencil_override,
            gr.stencil_start,
            gr.stencil_count,
        )?;
        let stencil_depth = gr.stencil_count;

        // Pass 2: Content with stencil test (`stencil == stencil_depth`).
        // The stencil buffer persists across all strata — written once above,
        // never cleared between stratum boundaries.
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;
        if gr.has_backdrop() {
            for stratum in &gr.strata {
                if stratum.count > 0 {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let ranges = [(stratum.start, stratum.count)];
                    let stencil_target = match stencil_override {
                        Some(buffer) => BlendStencilTarget::Override {
                            buffer,
                            reference: stencil_depth,
                        },
                        None => BlendStencilTarget::ClipBuffer {
                            reference: stencil_depth,
                        },
                    };
                    let draws = draw_blended_quad_ranges(
                        resources,
                        &device,
                        encoder,
                        BlendDrawParams {
                            target: surface.view(),
                            target_size: surface.dims(),
                            target_opaque,
                            load_op: wgpu::LoadOp::Load,
                            scissor,
                            explicit_viewport: None,
                            stencil: Some(stencil_target),
                            frame_uniforms,
                            frame_bind_group,
                            buffer_slot: QuadBufferSlot::Background,
                            instance_base: 0,
                            instances: &self.state.scaled_quad_buffer,
                            ranges: &ranges,
                            scale,
                            instances_are_physical: true,
                            textures,
                            fallback_texture: None,
                            pass_label: if is_scene {
                                "Lumina Stencil Backdrop Stratum Pass"
                            } else {
                                "Lumina Scroll RTT Stencil Content Pass"
                            },
                            profiler_label: "clipped_stencil_backdrop_stratum",
                            gpu_timestamps: None,
                        },
                    )?;
                    self.record_capture_phase(
                        "clipped_stencil_backdrop_stratum",
                        draws,
                        stratum.count,
                        surface.dims(),
                    );
                }

                if !stratum.backdrop_regions.is_empty() {
                    let queue = self
                        .state
                        .stored_queue
                        .clone()
                        .ok_or(CompositorError::NotInitialized)?;
                    let stencil_view = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        match stencil_override {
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
                        }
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
                            stencil_reference: stencil_depth,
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
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let ranges = [(gr.content_start(), gr.content_count())];
            let stencil_target = match stencil_override {
                Some(buffer) => BlendStencilTarget::Override {
                    buffer,
                    reference: stencil_depth,
                },
                None => BlendStencilTarget::ClipBuffer {
                    reference: stencil_depth,
                },
            };
            let draws = draw_blended_quad_ranges(
                resources,
                &device,
                encoder,
                BlendDrawParams {
                    target: surface.view(),
                    target_size: surface.dims(),
                    target_opaque,
                    load_op: wgpu::LoadOp::Load,
                    scissor,
                    explicit_viewport: None,
                    stencil: Some(stencil_target),
                    frame_uniforms,
                    frame_bind_group,
                    buffer_slot: QuadBufferSlot::Background,
                    instance_base: 0,
                    instances: &self.state.scaled_quad_buffer,
                    ranges: &ranges,
                    scale,
                    instances_are_physical: true,
                    textures,
                    fallback_texture: None,
                    pass_label: if is_scene {
                        "Lumina Stencil Test Pass"
                    } else {
                        "Lumina Scroll RTT Stencil Content Pass"
                    },
                    profiler_label: "clipped_stencil_test",
                    gpu_timestamps: is_scene.then_some(self.gpu_timestamps.as_ref()).flatten(),
                },
            )?;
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
