//! Unified alpha-mask render arm for scene and offscreen layer targets.
//!
//! Renders one or more consecutive groups sharing an [`AlphaMaskRegion`] into
//! a pooled content texture in mask-local space (interleaving backdrop
//! sub-passes between strata when present), renders the SDF mask shape into the
//! pool's paired mask texture, and masked-blits the window into the target
//! surface.

use std::collections::HashMap;

use crate::backend::buffers::{CompactInstance, QuadInstance};
use crate::backend::pipelines::{BlitPositionedParams, MaskedBlitParams, SdfFrameUniforms};
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{ClippedGroupRange, alpha_masks_match};
use crate::compositor::diagnostics::trace_quad_upload;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::MaskWindow;
use crate::compositor::resources::AlphaMaskViews;
use crate::engine::DamageRegion;
use crate::layout::AlphaMaskRegion;

use super::damage_plan::ClippedBackdropCache;
use super::prepare::{normalize_rounded_clip_radii, quad_conservative_logical_aabb};
use super::{ClippedSurface, clear_to_transparent};

/// Composite strategy for a coalesced alpha-mask set.
#[derive(Clone, Copy)]
pub(super) enum AlphaMaskMode {
    /// Analytical rounded-rect SDF in `blit.wgsl::fs_copy` (2 passes: content
    /// RTT + positioned blit, zero `R8Unorm` mask allocation or write pass).
    AnalyticalRoundedRect {
        /// Normalized physical corner radii `[tl, tr, br, bl]`.
        corner_radii_phys: [f32; 4],
    },
    /// General SDF shape or feathered mask (3 passes: content RTT + `R8Unorm`
    /// mask write + masked blit).
    TextureMask {
        mask_instance_start: u32,
        mask_instance_count: u32,
    },
}

/// A coalesced set of alpha-mask groups sharing the same mask shape.
/// All content renders into one RTT with per-group scissor rects.
pub(super) struct CoalescedMask {
    /// Indices into `group_ranges` for all groups in this set.
    pub(super) group_indices: Vec<usize>,
    /// The part of the set's mask box the target shows.
    pub(super) window: MaskWindow,
    pub(super) mode: AlphaMaskMode,
}

/// Returns `true` when `mask` can be evaluated analytically in the composite
/// blit (`BlitPipeline::encode_positioned_pooled`) with subpixel parity to
/// `fs_mask_write`, eliminating Pass 2 and the `R8Unorm` mask texture.
#[inline]
fn is_analytical_rounded_rect_mask(mask: &AlphaMaskRegion) -> bool {
    matches!(mask.shape, crate::api::Shape::RoundedRect) && mask.feather <= 0.0
}

#[inline]
fn analytical_corner_radii_phys(mask: &AlphaMaskRegion, scale: f32) -> [f32; 4] {
    let norm = normalize_rounded_clip_radii(mask.corner_radii, [mask.bounds[2], mask.bounds[3]]);
    [
        norm[0] * scale,
        norm[1] * scale,
        norm[2] * scale,
        norm[3] * scale,
    ]
}

/// Computes the window-space physical damage rect `[x0, y0, x1, y1]` for
/// `surface`, or `None` when the full surface is damaged.
fn surface_damage_bounds(
    surface: ClippedSurface<'_>,
    scene_damage_scissor: Option<DamageRegion>,
) -> Option<[f32; 4]> {
    match surface {
        ClippedSurface::Scene { width, height, .. } => {
            let dmg = scene_damage_scissor?;
            if dmg.x == 0 && dmg.y == 0 && dmg.width >= width && dmg.height >= height {
                None
            } else {
                Some([
                    dmg.x as f32,
                    dmg.y as f32,
                    (dmg.x + dmg.width) as f32,
                    (dmg.y + dmg.height) as f32,
                ])
            }
        }
        ClippedSurface::Layer {
            width,
            height,
            origin: [ox, oy],
            scissor: Some([sx, sy, sw, sh]),
            ..
        } if sx > 0 || sy > 0 || sw < width || sh < height => Some([
            ox + sx as f32,
            oy + sy as f32,
            ox + (sx + sw) as f32,
            oy + (sy + sh) as f32,
        ]),
        ClippedSurface::Layer { .. } => None,
    }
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

    /// Computes a tightened [`MaskWindow`] for `group_indices` on `surface`.
    ///
    /// Backdrop-bearing masks keep the full visible mask box so their RTT
    /// geometry agrees with upfront backdrop uniform preparation. Backdrop-free
    /// masks intersect with both the painted content AABB and any partial
    /// damage rect, returning `None` when nothing visible/damaged intersects
    /// the mask box (skipping the set completely).
    fn compute_mask_window(
        &self,
        mask: &AlphaMaskRegion,
        group_ranges: &[ClippedGroupRange],
        group_indices: &[usize],
        surface: ClippedSurface<'_>,
        scene_damage_scissor: Option<DamageRegion>,
        scale: f32,
    ) -> Option<MaskWindow> {
        let target_bounds = surface.bounds();
        let any_has_backdrop = group_indices
            .iter()
            .any(|&gi| group_ranges[gi].has_backdrop());
        if any_has_backdrop {
            return Some(MaskWindow::new(mask.bounds, scale, target_bounds));
        }

        let mut clip = target_bounds;
        if let Some(dmg) = surface_damage_bounds(surface, scene_damage_scissor) {
            clip[0] = clip[0].max(dmg[0]);
            clip[1] = clip[1].max(dmg[1]);
            clip[2] = clip[2].min(dmg[2]);
            clip[3] = clip[3].min(dmg[3]);
            if clip[2] <= clip[0] || clip[3] <= clip[1] {
                return None;
            }
        }

        if let Some(resources) = self.resources.as_ref() {
            let mut content = [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ];
            for &gi in group_indices {
                let gr = &group_ranges[gi];
                let start = gr.content_start() as usize;
                let end =
                    (start + gr.content_count() as usize).min(self.state.scaled_quad_buffer.len());
                let group_clip = gr.clip_rect.map(|[cx, cy, cw, ch]| {
                    [cx * scale, cy * scale, (cx + cw) * scale, (cy + ch) * scale]
                });
                for q in &self.state.scaled_quad_buffer[start..end] {
                    let mat = resources.materials.get(q.material_id);
                    let shadow_reach_phys = resources
                        .materials
                        .outer_shadow_reach_logical(q.material_id)
                        * scale;
                    let (sx, sy) = mat.map_or((0.0, 0.0), |m| (m.skew[0], m.skew[1]));
                    let Some(mut aabb) =
                        quad_conservative_logical_aabb(q, shadow_reach_phys, sx, sy)
                    else {
                        continue;
                    };
                    if let Some(gc) = group_clip {
                        aabb[0] = aabb[0].max(gc[0]);
                        aabb[1] = aabb[1].max(gc[1]);
                        aabb[2] = aabb[2].min(gc[2]);
                        aabb[3] = aabb[3].min(gc[3]);
                        if aabb[2] <= aabb[0] || aabb[3] <= aabb[1] {
                            continue;
                        }
                    }
                    content[0] = content[0].min(aabb[0]);
                    content[1] = content[1].min(aabb[1]);
                    content[2] = content[2].max(aabb[2]);
                    content[3] = content[3].max(aabb[3]);
                }
            }
            if content[0] >= content[2] || content[1] >= content[3] {
                return None;
            }
            if content[0].is_finite() {
                clip[0] = clip[0].max(content[0].floor());
            }
            if content[1].is_finite() {
                clip[1] = clip[1].max(content[1].floor());
            }
            if content[2].is_finite() {
                clip[2] = clip[2].min(content[2].ceil());
            }
            if content[3].is_finite() {
                clip[3] = clip[3].min(content[3].ceil());
            }
        }

        let box_x0 = (mask.bounds[0] * scale).floor();
        let box_x1 = box_x0 + (mask.bounds[2] * scale).ceil();
        let box_y0 = (mask.bounds[1] * scale).floor();
        let box_y1 = box_y0 + (mask.bounds[3] * scale).ceil();
        if box_x1.min(clip[2]) <= box_x0.max(clip[0]) || box_y1.min(clip[3]) <= box_y0.max(clip[1])
        {
            return None;
        }

        Some(MaskWindow::new(mask.bounds, scale, clip))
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
        scene_damage_scissor: Option<DamageRegion>,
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
            let Some(window) = self.compute_mask_window(
                first_mask,
                group_ranges,
                &group_indices,
                surface,
                scene_damage_scissor,
                scale,
            ) else {
                continue;
            };

            let mode = if is_analytical_rounded_rect_mask(first_mask) {
                AlphaMaskMode::AnalyticalRoundedRect {
                    corner_radii_phys: analytical_corner_radii_phys(first_mask, scale),
                }
            } else {
                let mask_quad = build_mask_quad(first_mask, &window, scale);
                let instances = self.convert_quads(&[mask_quad]);
                let mask_instance_start = all_mask_instances.len() as u32;
                let mask_instance_count = instances.len() as u32;
                all_mask_instances.extend(instances);
                AlphaMaskMode::TextureMask {
                    mask_instance_start,
                    mask_instance_count,
                }
            };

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
                mode,
            });
        }

        if !all_mask_instances.is_empty() {
            self.ensure_alpha_mask_pipelines(&device);
            // Sync materials/polygons before compact conversion populates styles.
            if let Some(resources) = self.resources.as_mut() {
                resources.sync_tables(&device, &queue, false)?;
            }
            let base = self.upload_mask_instances(&device, &queue, &all_mask_instances)?;
            for cm in &mut coalesced_masks {
                if let AlphaMaskMode::TextureMask {
                    mask_instance_start,
                    ..
                } = &mut cm.mode
                {
                    *mask_instance_start += base;
                }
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
        let scene_damage = backdrop_cache
            .and_then(|bc| bc.scene_damage_scissor)
            .map(|d| d.0);
        let Some(window) = self.compute_mask_window(
            &mask_region,
            group_ranges,
            &[gi],
            surface,
            scene_damage,
            scale,
        ) else {
            return Ok(());
        };

        let mode = if is_analytical_rounded_rect_mask(&mask_region) {
            AlphaMaskMode::AnalyticalRoundedRect {
                corner_radii_phys: analytical_corner_radii_phys(&mask_region, scale),
            }
        } else {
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

            let mask_quad = build_mask_quad(&mask_region, &window, scale);
            let mask_instances = self.convert_quads(&[mask_quad]);
            if let Some(resources) = self.resources.as_mut() {
                resources.sync_tables(&device, &queue, false)?;
            }
            let mask_instance_start =
                self.upload_mask_instances(&device, &queue, &mask_instances)?;
            let mask_instance_count = mask_instances.len() as u32;
            AlphaMaskMode::TextureMask {
                mask_instance_start,
                mask_instance_count,
            }
        };

        self.render_alpha_mask_set(
            encoder,
            surface,
            group_ranges,
            &[gi],
            window,
            mode,
            scale,
            frame_uniforms,
            textures,
            backdrop_cache,
        )
    }

    /// Executes the alpha-mask passes (2 passes for analytical rounded rects,
    /// 3 passes for general shapes / feathered masks) for `group_indices`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_alpha_mask_set(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        group_ranges: &[ClippedGroupRange],
        group_indices: &[usize],
        window: MaskWindow,
        mode: AlphaMaskMode,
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
        // to reuse. Analytical rounded-rect masks skip R8 mask allocation.
        let (rtt_view, mask_view, tex_w, tex_h) = match mode {
            AlphaMaskMode::AnalyticalRoundedRect { .. } => {
                let (content, w, h) = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?
                    .alpha_mask_targets
                    .acquire_content_only(&device, window.size.0, window.size.1)
                    .map_err(|e| {
                        CompositorError::RenderFailed(format!("an alpha mask's target: {e}"))
                    })?;
                (content, None, w, h)
            }
            AlphaMaskMode::TextureMask { .. } => {
                let AlphaMaskViews {
                    content,
                    mask,
                    width,
                    height,
                } = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?
                    .alpha_mask_targets
                    .acquire(&device, window.size.0, window.size.1)
                    .map_err(|e| {
                        CompositorError::RenderFailed(format!("an alpha mask's target: {e}"))
                    })?;
                (content, Some(mask), width, height)
            }
        };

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
        let mut mask_written = false;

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
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        let ranges = [(stratum.start, stratum.count)];
                        crate::compositor::blend_draw::draw_blended_quad_ranges(
                            resources,
                            &device,
                            encoder,
                            crate::compositor::blend_draw::BlendDrawParams {
                                target: &rtt_view,
                                target_size: (tex_w, tex_h),
                                target_opaque: false,
                                load_op: load,
                                scissor: Some((cx, cy, cw, ch)),
                                explicit_viewport: None,
                                stencil: None,
                                frame_uniforms: &rtt_uniforms,
                                frame_bind_group: &rtt_frame_bind_group,
                                buffer_slot:
                                    crate::compositor::blend_draw::QuadBufferSlot::Background,
                                instance_base: 0,
                                instances: &self.state.scaled_quad_buffer,
                                ranges: &ranges,
                                scale,
                                instances_are_physical: true,
                                textures,
                                fallback_texture: None,
                                pass_label: "Alpha Mask RTT Stratum Pass",
                                profiler_label: "alpha_mask_content",
                                gpu_timestamps: self.gpu_timestamps.as_ref(),
                            },
                        )?;
                    }

                    if !stratum.backdrop_regions.is_empty()
                        && let Some((cx, cy, cw, ch)) = content_scissor
                    {
                        if rtt_cleared {
                            // Preceding strata in this alpha-mask set live only
                            // in `rtt_view`, whereas the backdrop sub-pass
                            // samples `surface`. Flush them to `surface` first
                            // so glass inside a rounded-clipped container blurs
                            // siblings behind it (such as an overlay scrim),
                            // then clear `rtt_view` so the final blit does not
                            // composite those strata twice.
                            self.composite_alpha_mask_rtt(
                                encoder,
                                &device,
                                &queue,
                                surface,
                                &rtt_view,
                                mask_view.as_ref(),
                                (tex_w, tex_h),
                                &window,
                                mode,
                                frame_uniforms,
                                composite_scissor,
                                &mut mask_written,
                            )?;
                            clear_to_transparent(
                                encoder,
                                &rtt_view,
                                "Alpha Mask RTT Clear (post-flush)",
                            );
                        } else {
                            // A stratum with count=0 before the first backdrop
                            // quad must still clear the RTT so the composite
                            // doesn't land on stale pool pixels and the next
                            // stratum loads over it.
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
            let any_non_normal = group_indices.iter().any(|&content_gi| {
                let content_gr = &group_ranges[content_gi];
                crate::compositor::blend_draw::any_non_normal_blend(
                    &self.state.scaled_quad_buffer,
                    &[(content_gr.content_start(), content_gr.content_count())],
                )
            });

            if any_non_normal {
                let mut rtt_cleared = false;
                let mut rtt_draws = 0u32;
                let mut rtt_instances = 0u32;
                for &content_gi in group_indices {
                    let content_gr = &group_ranges[content_gi];
                    let scissor = if let Some(clip) = content_gr.clip_rect {
                        match window.scissor(clip, scale, (tex_w, tex_h)) {
                            Some(sc) => sc,
                            None => continue,
                        }
                    } else {
                        (0, 0, window.size.0.min(tex_w), window.size.1.min(tex_h))
                    };
                    let load_op = if rtt_cleared {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    };
                    rtt_cleared = true;
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let ranges = [(content_gr.content_start(), content_gr.content_count())];
                    rtt_draws += crate::compositor::blend_draw::draw_blended_quad_ranges(
                        resources,
                        &device,
                        encoder,
                        crate::compositor::blend_draw::BlendDrawParams {
                            target: &rtt_view,
                            target_size: (tex_w, tex_h),
                            target_opaque: false,
                            load_op,
                            scissor: Some(scissor),
                            explicit_viewport: None,
                            stencil: None,
                            frame_uniforms: &rtt_uniforms,
                            frame_bind_group: &rtt_frame_bind_group,
                            buffer_slot: crate::compositor::blend_draw::QuadBufferSlot::Background,
                            instance_base: 0,
                            instances: &self.state.scaled_quad_buffer,
                            ranges: &ranges,
                            scale,
                            instances_are_physical: true,
                            textures,
                            fallback_texture: None,
                            pass_label: "Alpha Mask RTT Pass",
                            profiler_label: "alpha_mask_content",
                            gpu_timestamps: self.gpu_timestamps.as_ref(),
                        },
                    )?;
                    rtt_instances += content_gr.content_count();
                }
                if !rtt_cleared {
                    clear_to_transparent(encoder, &rtt_view, "Alpha Mask RTT Clear");
                }
                self.add_capture_render_target();
                self.record_capture_phase(
                    "alpha_mask_content",
                    rtt_draws,
                    rtt_instances,
                    (tex_w, tex_h),
                );
            } else {
                // Fast path: no backdrop or non-normal blend in any group — single pass.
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
                            let mut rtt_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
        }

        self.composite_alpha_mask_rtt(
            encoder,
            &device,
            &queue,
            surface,
            &rtt_view,
            mask_view.as_ref(),
            (tex_w, tex_h),
            &window,
            mode,
            frame_uniforms,
            composite_scissor,
            &mut mask_written,
        )
    }

    /// Composites `rtt_view` into `surface` through `mode`'s mask, lazily
    /// rasterizing `mask_view` once for `AlphaMaskMode::TextureMask` when the
    /// same set flushes mid-way before a backdrop sub-pass.
    #[allow(clippy::too_many_arguments)]
    fn composite_alpha_mask_rtt(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface: ClippedSurface<'_>,
        rtt_view: &wgpu::TextureView,
        mask_view: Option<&wgpu::TextureView>,
        (tex_w, tex_h): (u32, u32),
        window: &MaskWindow,
        mode: AlphaMaskMode,
        frame_uniforms: &SdfFrameUniforms,
        composite_scissor: Option<[u32; 4]>,
        mask_written: &mut bool,
    ) -> Result<(), CompositorError> {
        let [origin_x, origin_y] = surface.origin();
        let (target_w, target_h) = surface.dims();
        let source_rect = [
            0.0,
            0.0,
            window.size.0 as f32 / tex_w as f32,
            window.size.1 as f32 / tex_h as f32,
        ];
        let dest_rect = [
            window.origin.0 - origin_x,
            window.origin.1 - origin_y,
            window.size.0 as f32,
            window.size.1 as f32,
        ];

        match mode {
            AlphaMaskMode::AnalyticalRoundedRect { corner_radii_phys } => {
                // --- Pass 2: Analytical rounded-rect blit into target surface ---
                let sdf_clip_rect = Some([
                    window.origin.0 + window.box_offset.0 - origin_x,
                    window.origin.1 + window.box_offset.1 - origin_y,
                    window.box_size.0,
                    window.box_size.1,
                ]);
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources.blit_pipeline.encode_positioned_pooled(
                        encoder,
                        queue,
                        device,
                        &BlitPositionedParams {
                            source: rtt_view,
                            target: surface.view(),
                            source_rect,
                            dest_rect,
                            viewport_size: [target_w as f32, target_h as f32],
                            opacity: 1.0,
                            corner_radii: corner_radii_phys,
                            sdf_clip_rect,
                            clear: false,
                            source_premultiplied: true,
                            scissor_rect: composite_scissor,
                        },
                        self.gpu_timestamps.as_ref(),
                        "alpha_mask_blit",
                    );
                }
                self.record_capture_phase("alpha_mask_blit", 1, 1, (target_w, target_h));
            }
            AlphaMaskMode::TextureMask {
                mask_instance_start,
                mask_instance_count,
            } => {
                let mask_view = mask_view.ok_or_else(|| {
                    CompositorError::RenderFailed("missing alpha mask texture view".into())
                })?;

                if !*mask_written {
                    // --- Pass 2: Render mask shape (once) ---
                    // Over the whole texture too, so the mask's pixels line up
                    // with the content's.
                    let mask_uniforms =
                        frame_uniforms.for_rtt([tex_w as f32, tex_h as f32], [0.0, 0.0]);
                    let mask_frame_bind_group = {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        resources
                            .sdf_pipeline
                            .create_frame_bind_group(device, &mask_uniforms, None)
                    };

                    {
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let mask_write_pipeline =
                            resources.sdf_mask_write.as_ref().ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "mask write pipeline not initialized".into(),
                                )
                            })?;

                        crate::compositor::gpu_timestamps::with_timestamped_pass(
                            self.gpu_timestamps.as_ref(),
                            "alpha_mask_write",
                            encoder,
                            |encoder, timestamp_writes| {
                                let mut mask_pass =
                                    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                        label: Some("Alpha Mask Write Pass"),
                                        color_attachments: &[Some(
                                            wgpu::RenderPassColorAttachment {
                                                view: mask_view,
                                                resolve_target: None,
                                                ops: wgpu::Operations {
                                                    load: wgpu::LoadOp::Clear(
                                                        wgpu::Color::TRANSPARENT,
                                                    ),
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
                                mask_pass.set_bind_group(
                                    1,
                                    &resources.materials_gradients_bind_group,
                                    &[],
                                );
                                mask_pass.set_bind_group(2, &mask_frame_bind_group, &[]);
                                mask_pass.set_vertex_buffer(
                                    0,
                                    resources.sdf_pipeline.vertex_buffer().slice(..),
                                );
                                resources.foreground_buffer.draw(
                                    &mut mask_pass,
                                    mask_instance_start..mask_instance_start + mask_instance_count,
                                );
                            },
                        );
                        self.add_capture_render_target();
                        self.record_capture_phase(
                            "alpha_mask_write",
                            1,
                            mask_instance_count,
                            (tex_w, tex_h),
                        );
                    }
                    *mask_written = true;
                }

                // --- Pass 3: Masked blit into target surface ---
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let masked_blit = resources.masked_blit.as_ref().ok_or_else(|| {
                        CompositorError::RenderFailed("masked blit pipeline not initialized".into())
                    })?;
                    masked_blit.encode_pooled(
                        encoder,
                        queue,
                        device,
                        &MaskedBlitParams {
                            source: rtt_view,
                            mask: mask_view,
                            target: surface.view(),
                            source_rect,
                            dest_rect,
                            viewport_size: [target_w as f32, target_h as f32],
                            opacity: 1.0,
                            corner_radii: [0.0; 4],
                            clear: false,
                            scissor_rect: composite_scissor,
                        },
                    );
                }
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytical_rounded_rect_mask_selection() {
        let rounded = AlphaMaskRegion {
            shape: crate::api::Shape::RoundedRect,
            bounds: [10.0, 20.0, 200.0, 100.0],
            corner_radii: [12.0; 4],
            feather: 0.0,
        };
        assert!(is_analytical_rounded_rect_mask(&rounded));
        assert_eq!(analytical_corner_radii_phys(&rounded, 2.0), [24.0; 4]);

        let feathered = AlphaMaskRegion {
            feather: 2.0,
            ..rounded.clone()
        };
        assert!(!is_analytical_rounded_rect_mask(&feathered));

        let ellipse = AlphaMaskRegion {
            shape: crate::api::Shape::Ellipse,
            ..rounded
        };
        assert!(!is_analytical_rounded_rect_mask(&ellipse));
    }
}
