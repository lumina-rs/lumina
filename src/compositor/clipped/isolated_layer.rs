//! Isolated-layer / morph-sum render arm.
//!
//! Layers sharing a `sum` flatten into their own scratch target, add into a
//! half-float accumulation buffer over transparent black at each layer's
//! weight, and composite the finished sum source-over into the scene through
//! the shared rounded clip. A sum with a single visible layer skips the
//! accumulation target and composites its scratch directly.

use crate::backend::pipelines::{PremultCompositeParams, SdfFrameUniforms};
use crate::compositor::Compositor;
use crate::compositor::clip_planning::ClippedGroupRange;
use crate::compositor::compositor::IDLE_SCRATCH_SCREENS;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::{intersect_scissor, isolation_extent};
use crate::compositor::resources::{IdleLimit, ViewTreeTargetPool};
use crate::engine::PhysicalDamage;
use crate::layout::IsolatedLayer;

use super::ensure_surface_cleared;

/// Targets a shared-element morph's sum takes from each isolation pool: the
/// scratch each layer flattens into, and the accumulation the add writes
/// while sampling it. A sum of one layer takes the scratch alone. Like a
/// filter layer's, they are scratch: once the sum's composite is recorded the
/// next sum draws into them, so a frame holds any number of morphs.
const TARGETS_PER_SUM: usize = 1;

/// The format an isolation sum accumulates in. Its layers flatten at the
/// render format, but an 8-bit sum rounds after each layer it adds: the
/// result then depends on the order the layers add in, and a content both
/// layers hold comes back a level off. Half floats carry the sum to well
/// under a level, and are renderable and blendable on every WebGPU, Vulkan,
/// Metal and DX12 device.
const ISOLATION_SUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The isolation sum currently open: the scratch its layers flatten through
/// and, when it has more than one layer, the accumulation they add into, both
/// at the extent its layers share. At most one is open at a time — a sum's
/// layers are consecutive in paint order and land in one band.
#[derive(Clone, Copy)]
pub(super) struct OpenSum {
    sum: u64,
    scratch: usize,
    accumulation: Option<usize>,
}

impl Compositor {
    /// Renders one isolated-layer group into its scratch target, adds it into
    /// the open sum when multi-layer, and composites the sum into `target` on
    /// the last layer. Returns the updated `open_sum` handle.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_isolated_layer_group(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        gr: &ClippedGroupRange,
        layer: &IsolatedLayer,
        open_sum: Option<OpenSum>,
        pending_load: &mut wgpu::LoadOp<wgpu::Color>,
        width: u32,
        height: u32,
        scale: f32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        scene_scissor: Option<PhysicalDamage>,
    ) -> Result<Option<OpenSum>, CompositorError> {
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

        // Layer extent in physical px, fitted to the device. The origin keeps
        // its fractional part: the quad pass shifts by it through
        // `viewport_offset` and the text was pre-shifted by the same extent,
        // so rounding here would slide the glyphs off the quads.
        let [bx, by, bw, bh] = layer.bounds;
        let [origin_x, origin_y, extent_w, extent_h] = isolation_extent(
            layer.bounds,
            scale,
            crate::backend::allocate::max_texture_side(&device),
            (width, height),
        );
        let sx = origin_x.max(0.0);
        let sy = origin_y.max(0.0);
        let ex = ((bx + bw) * scale).min(width as f32);
        let ey = ((by + bh) * scale).min(height as f32);
        if ex - sx < 1.0 || ey - sy < 1.0 {
            return Ok(None);
        }
        let mut composite_scissor = crate::engine::DamageRegion::from_f32_bounds(sx, sy, ex, ey)
            .clamp(width, height)
            .rect_array();
        if let Some(dmg) = scene_scissor
            && !dmg.is_full_viewport(width, height)
        {
            composite_scissor = intersect_scissor(composite_scissor, dmg.rect_array());
            if composite_scissor[2] == 0 || composite_scissor[3] == 0 {
                return Ok(None);
            }
        }
        let layer_w = extent_w as u32;
        let layer_h = extent_h as u32;

        let format = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources.sdf_pipeline.surface_format()
        };
        // A morph's extent moves every frame of its flight but settles in its
        // tail, where last frame's targets fit again.
        let idle_scratch = IdleLimit::Texels(IDLE_SCRATCH_SCREENS * self.screen_texels());
        {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            for (pool, pool_format) in [
                (&mut resources.isolation_scratch, format),
                (&mut resources.isolation_sums, ISOLATION_SUM_FORMAT),
            ] {
                pool.get_or_insert_with(|| {
                    ViewTreeTargetPool::with_capacity(pool_format, TARGETS_PER_SUM)
                })
                .set_idle_limit(idle_scratch);
            }
            if resources.isolation_add.is_none() {
                resources.isolation_add = Some(
                    resources
                        .blit_pipeline
                        .create_premult_add_variant(&device, ISOLATION_SUM_FORMAT),
                );
            }
            if resources.layer_filter_composite.is_none() {
                resources.layer_filter_composite = Some(
                    resources
                        .blit_pipeline
                        .create_premult_composite_variant(&device, format),
                );
            }
        }

        // A sum's first layer takes the sum's targets; the rest flatten through
        // its scratch.
        let (sum, opening) = match open_sum {
            Some(open) if open.sum == layer.sum => (open, false),
            _ => {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let unavailable =
                    || CompositorError::RenderFailed("isolation pools not available".into());
                let scratch_pool = resources
                    .isolation_scratch
                    .as_mut()
                    .ok_or_else(unavailable)?;
                let sum_pool = resources.isolation_sums.as_mut().ok_or_else(unavailable)?;
                let acquire = |pool: &mut ViewTreeTargetPool| {
                    pool.release_active();
                    pool.acquire(&device, layer_w, layer_h, 1).map_err(|e| {
                        CompositorError::RenderFailed(format!("a morph sum's target: {e}"))
                    })
                };
                let scratch = acquire(scratch_pool)?;
                let accumulation = if layer.last {
                    sum_pool.release_active();
                    None
                } else {
                    Some(acquire(sum_pool)?)
                };
                let open = OpenSum {
                    sum: layer.sum,
                    scratch,
                    accumulation,
                };
                (open, true)
            }
        };
        let (scratch_view, accumulation_view) = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let unavailable =
                || CompositorError::RenderFailed("isolation pools not available".into());
            let scratch_pool = resources
                .isolation_scratch
                .as_ref()
                .ok_or_else(unavailable)?;
            let sum_pool = resources.isolation_sums.as_ref().ok_or_else(unavailable)?;
            (
                scratch_pool.get(sum.scratch).view.clone(),
                sum.accumulation
                    .map(|index| sum_pool.get(index).view.clone()),
            )
        };

        // Flatten this layer: quads source-over into a cleared target, then its
        // glyphs over them. The clear runs even with no quads — a text-only
        // layer must not inherit the previous one's pixels.
        let layer_uniforms =
            frame_uniforms.for_rtt([layer_w as f32, layer_h as f32], [origin_x, origin_y]);
        let layer_frame_bind_group = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(&device, &layer_uniforms, None)
        };
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let draws = crate::compositor::gpu_timestamps::with_timestamped_pass(
                self.gpu_timestamps.as_ref(),
                "isolated_layer_rtt",
                encoder,
                |encoder, timestamp_writes| {
                    let mut layer_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Lumina Isolated Layer Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &scratch_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    layer_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                    layer_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    layer_pass.set_bind_group(2, &layer_frame_bind_group, &[]);
                    layer_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    if gr.content_count() > 0 {
                        crate::compositor::texture_batching::draw_textured_instances(
                            &mut layer_pass,
                            &resources.background_buffer,
                            &self.state.scaled_quad_buffer,
                            gr.content_start(),
                            gr.content_count(),
                            &resources.materials,
                            textures,
                            None,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                        )
                    } else {
                        0
                    }
                },
            );
            self.add_capture_render_target();
            self.record_capture_phase(
                "isolated_layer_rtt",
                draws,
                gr.content_count(),
                (layer_w, layer_h),
            );
        }

        #[cfg(feature = "text")]
        if !gr.layer_text.is_empty() {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            super::text::draw_glyph_runs(
                resources,
                &device,
                encoder,
                &scratch_view,
                &gr.layer_text,
                layer_w,
                layer_h,
            )?;
        }

        // Where the flattened layer goes: added into the accumulation when the
        // sum has one, otherwise straight to the scene.
        if let Some(accumulation_view) = &accumulation_view {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let add = resources.isolation_add.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("isolation add not initialized".into())
            })?;
            add.encode_pooled(
                encoder,
                &queue,
                &device,
                &PremultCompositeParams {
                    source: &scratch_view,
                    target: accumulation_view,
                    source_rect: [0.0, 0.0, 1.0, 1.0],
                    dest_rect: [0.0, 0.0, layer_w as f32, layer_h as f32],
                    viewport_size: [layer_w as f32, layer_h as f32],
                    opacity: layer.weight,
                    clip_rect: [0.0; 4],
                    clip_corner_radii: [0.0; 4],
                    scissor_rect: None,
                    clear: opening,
                },
            );
        }

        if layer.last {
            let (source_view, opacity) = match &accumulation_view {
                Some(accumulation_view) => (accumulation_view, 1.0),
                None => (&scratch_view, layer.weight),
            };

            // Isolation first, clip second — the same order the filter arm
            // composites in. Rounded corners ride the SDF mask; a square layer
            // clips by scissor alone.
            let rounded = layer.corner_radii.iter().any(|&r| r > 0.0);
            let clip_rect = if rounded {
                [bx * scale, by * scale, bw * scale, bh * scale]
            } else {
                [0.0; 4]
            };
            let clip_corner_radii = if rounded {
                layer.corner_radii.map(|r| r * scale)
            } else {
                [0.0; 4]
            };
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let composite = resources.layer_filter_composite.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("layer filter composite not initialized".into())
            })?;
            ensure_surface_cleared(encoder, target, pending_load);
            composite.encode_pooled(
                encoder,
                &queue,
                &device,
                &PremultCompositeParams {
                    source: source_view,
                    target,
                    source_rect: [0.0, 0.0, 1.0, 1.0],
                    dest_rect: [origin_x, origin_y, layer_w as f32, layer_h as f32],
                    viewport_size: [width as f32, height as f32],
                    opacity,
                    clip_rect,
                    clip_corner_radii,
                    scissor_rect: Some(composite_scissor),
                    clear: false,
                },
            );
        }

        Ok((!layer.last).then_some(sum))
    }
}
