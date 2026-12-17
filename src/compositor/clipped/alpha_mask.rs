//! Unified alpha-mask render arm for scene and offscreen layer targets.
//!
//! Renders one or more consecutive groups sharing an [`AlphaMaskRegion`] into
//! a pooled content texture in mask-local space (interleaving backdrop
//! sub-passes between strata when present), renders the SDF mask shape into the
//! pool's paired mask texture, and masked-blits the window into the target
//! surface.

use std::collections::HashMap;

use crate::backend::buffers::{CompactInstance, QuadInstance};
use crate::backend::pipelines::{MaskedBlitParams, SdfFrameUniforms};
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{ClippedGroupRange, alpha_masks_match};
use crate::compositor::diagnostics::trace_quad_upload;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::MaskWindow;
use crate::compositor::resources::AlphaMaskViews;
use crate::engine::DamageRegion;
use crate::layout::AlphaMaskRegion;

use super::damage_plan::ClippedBackdropCache;
use super::{ClippedSurface, clear_to_transparent};

/// A coalesced set of alpha-mask groups sharing the same mask shape.
/// All content renders into one RTT with per-group scissor rects.
pub(super) struct CoalescedMask {
    /// Indices into `group_ranges` for all groups in this set.
    pub(super) group_indices: Vec<usize>,
    /// The part of the set's mask box the target shows.
    pub(super) window: MaskWindow,
    pub(super) mask_instance_start: u32,
    pub(super) mask_instance_count: u32,
}

/// Builds the mask-shape quad for `mask_region` positioned inside `window`.
///
/// The mask-write shader reads the feather width from the quad colour's alpha
/// channel and renders the mask box's full shape at `window.box_offset` so
/// masks clipped by the target edge keep their true corner geometry.
fn build_mask_quad(
    mask_region: &AlphaMaskRegion,
    window: &MaskWindow,
    scale: f32,
) -> crate::api::Quad {
    crate::api::Quad {
        position: [window.box_offset.0, window.box_offset.1, 0.5],
        size: [window.box_size.0, window.box_size.1],
        style: crate::api::Style::new()
            .background(crate::api::Color::linear(
                1.0,
                1.0,
                1.0,
                mask_region.feather * scale,
            ))
            .with_corner_radii_px([
                mask_region.corner_radii[0] * scale,
                mask_region.corner_radii[1] * scale,
                mask_region.corner_radii[2] * scale,
                mask_region.corner_radii[3] * scale,
            ])
            .shape(mask_region.shape.clone()),
        render_layer: Default::default(),
        camera: None,
    }
}

impl Compositor {
    /// Lazily creates the mask-write and masked-blit pipeline variants on first
    /// alpha-mask use.
    fn ensure_alpha_mask_pipelines(&mut self, device: &wgpu::Device) {
        if let Some(resources) = self.resources.as_mut() {
            if resources.sdf_mask_write.is_none() {
                resources.sdf_mask_write =
                    Some(resources.sdf_pipeline.create_mask_write_variant(device));
            }
            if resources.masked_blit.is_none() {
                resources.masked_blit = Some(
                    resources
                        .blit_pipeline
                        .create_masked_variant(device, resources.sdf_pipeline.surface_format()),
                );
            }
        }
    }

    /// Compacts `mask_instances`, appends them to `foreground_buffer` through
    /// its per-frame `AppendWriter` cursor (so successive calls — main tree,
    /// overlays, and layer targets — never clobber one another), and syncs the
    /// style buffer. Returns the absolute start index in `foreground_buffer`.
    fn upload_mask_instances(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mask_instances: &[QuadInstance],
    ) -> Result<u32, CompositorError> {
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let compact_masks: Vec<CompactInstance> = mask_instances
            .iter()
            .map(|q| resources.styles.compact(q))
            .collect();
        trace_quad_upload(mask_instances, 1, "foreground");

        let base = resources
            .foreground_buffer
            .append_writer(device)
            .write(queue, &compact_masks);
        resources.sync_styles(device, queue)?;
        Ok(base)
    }

    /// Pre-processes and coalesces consecutive eligible alpha-mask groups for
    /// `render_clipped_quad_groups`, uploading all mask shapes in a single
    /// batch before any render pass starts.
    ///
    /// A filtered group is owned by the filter arm even when it also carries an
    /// inherited alpha mask (the mask becomes the composite clip), so it is
    /// excluded here.
    pub(super) fn prepare_coalesced_alpha_masks(
        &mut self,
        group_ranges: &[ClippedGroupRange],
        surface: ClippedSurface<'_>,
        scale: f32,
        filter: &impl Fn(&ClippedGroupRange) -> bool,
    ) -> Result<(Vec<CoalescedMask>, HashMap<usize, usize>), CompositorError> {
        let mut coalesced_masks: Vec<CoalescedMask> = Vec::new();
        let mut group_to_coalesced: HashMap<usize, usize> = HashMap::new();

        let has_alpha_mask_groups = group_ranges
            .iter()
            .any(|g| filter(g) && g.has_alpha_mask && g.filter.is_none());
        if !has_alpha_mask_groups {
            return Ok((coalesced_masks, group_to_coalesced));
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

        self.ensure_alpha_mask_pipelines(&device);

        // Collect eligible alpha-mask group indices (filtered, non-empty, valid mask).
        let eligible: Vec<usize> = group_ranges
            .iter()
            .enumerate()
            .filter(|(_, gr)| {
                filter(gr)
                    && gr.has_alpha_mask
                    && gr.filter.is_none()
                    && gr.content_count() > 0
                    && gr.alpha_mask.is_some()
            })
            .filter(|(_, gr)| {
                gr.alpha_mask.as_ref().is_some_and(|m| {
                    let w = (m.bounds[2] * scale).ceil() as u32;
                    let h = (m.bounds[3] * scale).ceil() as u32;
                    w > 0 && h > 0
                })
            })
            .map(|(i, _)| i)
            .collect();

        // Build coalesced sets from consecutive eligible groups with matching masks.
        // Two groups can coalesce only if:
        //   1. Their AlphaMaskRegions match (same bounds, radii, shape, feather)
        //   2. No filtered-in non-alpha-mask group exists between them
        let target_bounds = surface.bounds();
        let mut all_mask_instances: Vec<QuadInstance> = Vec::new();
        let mut ei = 0;
        while ei < eligible.len() {
            let set_start = ei;
            let first_gi = eligible[ei];
            let Some(first_mask) = group_ranges[first_gi].alpha_mask.as_ref() else {
                continue;
            };
            ei += 1;

            while ei < eligible.len() {
                let prev_gi = eligible[ei - 1];
                let curr_gi = eligible[ei];
                let Some(curr_mask) = group_ranges[curr_gi].alpha_mask.as_ref() else {
                    break;
                };

                if !alpha_masks_match(first_mask, curr_mask) {
                    break;
                }

                let has_interleaved = (prev_gi + 1..curr_gi).any(|between| {
                    let bg = &group_ranges[between];
                    filter(bg) && !bg.has_alpha_mask
                });
                if has_interleaved {
                    break;
                }

                ei += 1;
            }

            let group_indices: Vec<usize> = eligible[set_start..ei].to_vec();
            let window = MaskWindow::new(first_mask.bounds, scale, target_bounds);
            let mask_quad = build_mask_quad(first_mask, &window, scale);
            let instances = self.convert_quads(&[mask_quad]);
            let mask_instance_start = all_mask_instances.len() as u32;
            let mask_instance_count = instances.len() as u32;
            all_mask_instances.extend(instances);

            let coalesced_idx = coalesced_masks.len();
            for &gi in &group_indices {
                group_to_coalesced.insert(gi, coalesced_idx);
            }

            tracing::debug!(
                group_count = group_indices.len(),
                groups = ?group_indices,
                mask_window = ?window,
                "Coalesced alpha-mask groups"
            );

            coalesced_masks.push(CoalescedMask {
                group_indices,
                window,
                mask_instance_start,
                mask_instance_count,
            });
        }

        // Sync materials/polygons before compact conversion populates styles.
        if !coalesced_masks.is_empty()
            && let Some(resources) = self.resources.as_mut()
        {
            resources.sync_tables(&device, &queue, false)?;
        }

        if !all_mask_instances.is_empty() {
            let base = self.upload_mask_instances(&device, &queue, &all_mask_instances)?;
            for cm in &mut coalesced_masks {
                cm.mask_instance_start += base;
            }
        }

        Ok((coalesced_masks, group_to_coalesced))
    }

    /// Renders a single standalone alpha-masked group into `surface` (used by
    /// offscreen layer targets, where re-renders are rare so coalescing across
    /// groups is skipped).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_alpha_mask_group_standalone(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        group_ranges: &[ClippedGroupRange],
        gi: usize,
        scale: f32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let Some(mask_region) = group_ranges[gi].alpha_mask.clone() else {
            return Ok(());
        };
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

        let window = MaskWindow::new(mask_region.bounds, scale, surface.bounds());
        self.ensure_alpha_mask_pipelines(&device);

        let mask_quad = build_mask_quad(&mask_region, &window, scale);
        let mask_instances = self.convert_quads(&[mask_quad]);
        let mask_instance_start = self.upload_mask_instances(&device, &queue, &mask_instances)?;
        let mask_instance_count = mask_instances.len() as u32;

        self.render_alpha_mask_set(
            encoder,
            surface,
            group_ranges,
            &[gi],
            window,
            mask_instance_start,
            mask_instance_count,
            scale,
            frame_uniforms,
            textures,
            backdrop_cache,
        )
    }

    /// Executes the three alpha-mask passes (content into pool RTT, mask shape
    /// into pool mask texture, masked blit into `surface`) for `group_indices`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_alpha_mask_set(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        group_ranges: &[ClippedGroupRange],
        group_indices: &[usize],
        window: MaskWindow,
        mask_instance_start: u32,
        mask_instance_count: u32,
        scale: f32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let composite_scissor = match surface {
            ClippedSurface::Scene { width, height, .. } => {
                if let Some(dmg) = backdrop_cache.and_then(|bc| bc.scene_damage_scissor)
                    && !dmg.is_full_viewport(width, height)
                {
                    let mask_bounds = DamageRegion::from_f32_bounds(
                        window.origin.0,
                        window.origin.1,
                        window.origin.0 + window.size.0 as f32,
                        window.origin.1 + window.size.1 as f32,
                    );
                    let Some(clipped) = mask_bounds.intersection(&dmg.0) else {
                        return Ok(());
                    };
                    Some(clipped.rect_array())
                } else {
                    None
                }
            }
            ClippedSurface::Layer {
                width,
                height,
                origin: [ox, oy],
                scissor: Some([sx, sy, sw, sh]),
                ..
            } if sx > 0 || sy > 0 || sw < width || sh < height => {
                let dmg = DamageRegion::new(sx, sy, sw, sh).clamp(width, height);
                let mask_bounds = DamageRegion::from_f32_bounds(
                    window.origin.0 - ox,
                    window.origin.1 - oy,
                    window.origin.0 - ox + window.size.0 as f32,
                    window.origin.1 - oy + window.size.1 as f32,
                );
                let Some(clipped) = mask_bounds.intersection(&dmg) else {
                    return Ok(());
                };
                Some(clipped.rect_array())
            }
            ClippedSurface::Layer { .. } => None,
        };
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

        // The previous set's blit is recorded, so its textures are this set's
        // to reuse.
        let AlphaMaskViews {
            content: rtt_view,
            mask: mask_view,
            width: tex_w,
            height: tex_h,
        } = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?
            .alpha_mask_targets
            .acquire(&device, window.size.0, window.size.1)
            .map_err(|e| CompositorError::RenderFailed(format!("an alpha mask's target: {e}")))?;

        // --- Pass 1: Render content groups into pool RTT ---
        // The uniforms' viewport is the whole pool texture, which the pass
        // covers, so content lands 1:1 in its top-left corner rather than
        // stretched over it.
        let rtt_uniforms = frame_uniforms.for_rtt(
            [tex_w as f32, tex_h as f32],
            [window.origin.0, window.origin.1],
        );
        let rtt_frame_bind_group = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(&device, &rtt_uniforms, None)
        };

        let any_has_backdrop = group_indices
            .iter()
            .any(|&cgi| group_ranges[cgi].has_backdrop());

        if any_has_backdrop {
            // Per-stratum rendering so the encoder is free for backdrop
            // sub-passes between strata.
            let mut rtt_cleared = false;

            for &content_gi in group_indices {
                let content_gr = &group_ranges[content_gi];
                let content_scissor = match content_gr.clip_rect {
                    Some(clip) => window.scissor(clip, scale, (tex_w, tex_h)),
                    None => Some((0, 0, tex_w, tex_h)),
                };

                for stratum in &content_gr.strata {
                    if stratum.count > 0
                        && let Some((cx, cy, cw, ch)) = content_scissor
                    {
                        let load = if rtt_cleared {
                            wgpu::LoadOp::Load
                        } else {
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        };
                        rtt_cleared = true;

                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        crate::compositor::gpu_timestamps::with_timestamped_pass(
                            self.gpu_timestamps.as_ref(),
                            "alpha_mask_content",
                            encoder,
                            |encoder, timestamp_writes| {
                                let mut rtt_pass =
                                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                        label: Some("Alpha Mask RTT Stratum Pass"),
                                        color_attachments: &[Some(
                                            wgpu::RenderPassColorAttachment {
                                                view: &rtt_view,
                                                resolve_target: None,
                                                ops: wgpu::Operations {
                                                    load,
                                                    store: wgpu::StoreOp::Store,
                                                },
                                                depth_slice: None,
                                            },
                                        )],
                                        depth_stencil_attachment: None,
                                        timestamp_writes,
                                        occlusion_query_set: None,
                                        multiview_mask: None,
                                    });

                                rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                                rtt_pass.set_bind_group(
                                    1,
                                    &resources.materials_gradients_bind_group,
                                    &[],
                                );
                                rtt_pass.set_bind_group(2, &rtt_frame_bind_group, &[]);
                                rtt_pass.set_vertex_buffer(
                                    0,
                                    resources.sdf_pipeline.vertex_buffer().slice(..),
                                );
                                rtt_pass.set_scissor_rect(cx, cy, cw, ch);

                                crate::compositor::texture_batching::draw_textured_instances(
                                    &mut rtt_pass,
                                    &resources.background_buffer,
                                    &self.state.scaled_quad_buffer,
                                    stratum.start,
                                    stratum.count,
                                    &resources.materials,
                                    textures,
                                    None,
                                    resources.sdf_pipeline.dummy_texture_bind_group(),
                                );
                            },
                        );
                    }

                    if !stratum.backdrop_regions.is_empty()
                        && let Some((cx, cy, cw, ch)) = content_scissor
                    {
                        // A stratum with count=0 before the first backdrop quad
                        // must still clear the RTT so the composite doesn't land
                        // on stale pool pixels and the next stratum loads over it.
                        if !rtt_cleared {
                            clear_to_transparent(
                                encoder,
                                &rtt_view,
                                "Alpha Mask RTT Clear (pre-backdrop)",
                            );
                            rtt_cleared = true;
                        }
                        self.run_alpha_mask_backdrop_sub_pass(
                            &device,
                            &queue,
                            encoder,
                            surface,
                            stratum,
                            &rtt_view,
                            &window,
                            (tex_w, tex_h),
                            Some([cx, cy, cw, ch]),
                            scale,
                            backdrop_cache,
                        )?;
                    }
                }
            }

            // A set whose every stratum was skipped still blits the pool
            // texture below; it must hold transparent, not stale content.
            if !rtt_cleared {
                clear_to_transparent(encoder, &rtt_view, "Alpha Mask RTT Clear");
            }
        } else {
            // Fast path: no backdrop in any group — single pass for all content.
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let (rtt_draws, rtt_instances) =
                crate::compositor::gpu_timestamps::with_timestamped_pass(
                    self.gpu_timestamps.as_ref(),
                    "alpha_mask_content",
                    encoder,
                    |encoder, timestamp_writes| {
                        let mut rtt_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("Alpha Mask RTT Pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: &rtt_view,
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

                        rtt_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        rtt_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                        rtt_pass.set_bind_group(2, &rtt_frame_bind_group, &[]);
                        rtt_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));

                        let mut rtt_draws = 0u32;
                        let mut rtt_instances = 0u32;
                        for &content_gi in group_indices {
                            let content_gr = &group_ranges[content_gi];
                            if let Some(clip) = content_gr.clip_rect {
                                if let Some((cx, cy, cw, ch)) =
                                    window.scissor(clip, scale, (tex_w, tex_h))
                                {
                                    rtt_pass.set_scissor_rect(cx, cy, cw, ch);
                                } else {
                                    continue;
                                }
                            } else {
                                rtt_pass.set_scissor_rect(
                                    0,
                                    0,
                                    window.size.0.min(tex_w),
                                    window.size.1.min(tex_h),
                                );
                            }

                            rtt_draws +=
                                crate::compositor::texture_batching::draw_textured_instances(
                                    &mut rtt_pass,
                                    &resources.background_buffer,
                                    &self.state.scaled_quad_buffer,
                                    content_gr.content_start(),
                                    content_gr.content_count(),
                                    &resources.materials,
                                    textures,
                                    None,
                                    resources.sdf_pipeline.dummy_texture_bind_group(),
                                );
                            rtt_instances += content_gr.content_count();
                        }
                        (rtt_draws, rtt_instances)
                    },
                );
            self.add_capture_render_target();
            self.record_capture_phase(
                "alpha_mask_content",
                rtt_draws,
                rtt_instances,
                (tex_w, tex_h),
            );
        }

        // --- Pass 2: Render mask shape (once) ---
        // Over the whole texture too, so the mask's pixels line up with the
        // content's.
        let mask_uniforms = frame_uniforms.for_rtt([tex_w as f32, tex_h as f32], [0.0, 0.0]);
        let mask_frame_bind_group = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(&device, &mask_uniforms, None)
        };

        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let mask_write_pipeline = resources.sdf_mask_write.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("mask write pipeline not initialized".into())
            })?;

            crate::compositor::gpu_timestamps::with_timestamped_pass(
                self.gpu_timestamps.as_ref(),
                "alpha_mask_write",
                encoder,
                |encoder, timestamp_writes| {
                    let mut mask_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("Alpha Mask Write Pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &mask_view,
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

                    mask_pass.set_pipeline(mask_write_pipeline.pipeline());
                    mask_pass.set_scissor_rect(
                        0,
                        0,
                        window.size.0.min(tex_w),
                        window.size.1.min(tex_h),
                    );
                    mask_pass.set_bind_group(
                        0,
                        resources.sdf_pipeline.dummy_texture_bind_group(),
                        &[],
                    );
                    mask_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                    mask_pass.set_bind_group(2, &mask_frame_bind_group, &[]);
                    mask_pass
                        .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                    resources.foreground_buffer.draw(
                        &mut mask_pass,
                        mask_instance_start..mask_instance_start + mask_instance_count,
                    );
                },
            );
            self.add_capture_render_target();
            self.record_capture_phase("alpha_mask_write", 1, mask_instance_count, (tex_w, tex_h));
        }

        // --- Pass 3: Masked blit into target surface ---
        {
            let [origin_x, origin_y] = surface.origin();
            let (target_w, target_h) = surface.dims();
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let masked_blit = resources.masked_blit.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("masked blit pipeline not initialized".into())
            })?;
            masked_blit.encode(
                encoder,
                &device,
                &MaskedBlitParams {
                    source: &rtt_view,
                    mask: &mask_view,
                    target: surface.view(),
                    source_rect: [
                        0.0,
                        0.0,
                        window.size.0 as f32 / tex_w as f32,
                        window.size.1 as f32 / tex_h as f32,
                    ],
                    dest_rect: [
                        window.origin.0 - origin_x,
                        window.origin.1 - origin_y,
                        window.size.0 as f32,
                        window.size.1 as f32,
                    ],
                    viewport_size: [target_w as f32, target_h as f32],
                    opacity: 1.0,
                    corner_radii: [0.0; 4],
                    clear: false,
                    scissor_rect: composite_scissor,
                },
            );
        }

        Ok(())
    }
}
