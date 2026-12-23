//! Clipped-path render arms shared between the main scene and offscreen layer targets.
//!
//! `render_clipped_quad_groups` (scene target) and `render_groups_to_layer_target`
//! (cached scroll containers and transition screens) execute the same filter,
//! stencil, alpha-mask, and backdrop-stratum arms over a [`ClippedSurface`],
//! keeping both paths structurally identical so fixes to one apply to the other
//! automatically.

mod alpha_mask;
mod damage_plan;
mod filter_layer;
mod isolated_layer;
mod prepare;
mod record;
mod stencil;
mod text;

use std::collections::HashSet;
use std::sync::Arc;

use crate::backend::pipelines::SdfFrameUniforms;
use crate::backend::render_targets::{DepthStencilBuffer, DepthStencilMode};
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{ClippedGroupRange, collect_filter_span};
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::{
    BackdropCompositeTarget, BackdropSubPassCache, MaskWindow, RttCoordinateTransform,
    StencilTestParams, run_backdrop_sub_pass,
};
use crate::compositor::resources::ViewTreeTarget;

use self::damage_plan::ClippedBackdropCache;
use self::isolated_layer::OpenSum;

/// Destination surface for a clipped render arm (filter, stencil, alpha-mask,
/// or backdrop-stratum dispatch).
///
/// The main scene and an offscreen layer target (a cached scroll container or
/// a transition screen) run the same filter, stencil, alpha-mask, and
/// backdrop-stratum passes; they differ only in coordinate origin, backdrop
/// sampling source, and composite target variant.
#[derive(Clone, Copy)]
pub(super) enum ClippedSurface<'a> {
    /// The main scene target in window physical pixels (origin `[0.0, 0.0]`).
    Scene {
        view: &'a wgpu::TextureView,
        width: u32,
        height: u32,
    },
    /// An offscreen layer target (scroll container, transition screen, or
    /// filter layer RTT) whose pixel `(0, 0)` sits at `origin` in window
    /// physical pixels.
    Layer {
        view: &'a wgpu::TextureView,
        raw_view: Option<&'a wgpu::TextureView>,
        width: u32,
        height: u32,
        origin: [f32; 2],
        scissor: Option<[u32; 4]>,
    },
}

impl<'a> ClippedSurface<'a> {
    pub(super) fn view(self) -> &'a wgpu::TextureView {
        match self {
            Self::Scene { view, .. } | Self::Layer { view, .. } => view,
        }
    }

    pub(super) fn dims(self) -> (u32, u32) {
        match self {
            Self::Scene { width, height, .. } | Self::Layer { width, height, .. } => {
                (width, height)
            }
        }
    }

    pub(super) fn origin(self) -> [f32; 2] {
        match self {
            Self::Scene { .. } => [0.0, 0.0],
            Self::Layer { origin, .. } => origin,
        }
    }

    pub(super) fn bounds(self) -> [f32; 4] {
        let [ox, oy] = self.origin();
        let (w, h) = self.dims();
        [ox, oy, ox + w as f32, oy + h as f32]
    }

    pub(super) fn is_scene(self) -> bool {
        matches!(self, Self::Scene { .. })
    }
}

/// Intersects an optional logical-pixel clip rect with a required `[x, y, w, h]`
/// clip rect. Disjoint rects clamp to zero width/height, which the SDF and text
/// shaders discard unconditionally.
pub(super) fn intersect_logical_clip(existing: Option<[f32; 4]>, clip: [f32; 4]) -> [f32; 4] {
    match existing {
        Some([ax, ay, aw, ah]) => {
            let x0 = ax.max(clip[0]);
            let y0 = ay.max(clip[1]);
            let x1 = (ax + aw).min(clip[0] + clip[2]);
            let y1 = (ay + ah).min(clip[1] + clip[3]);
            [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
        }
        None => clip,
    }
}

/// Clamped physical scissor `(x, y, w, h)` when drawing on a partial-damage
/// surface (either `ClippedSurface::Scene` or a scissored `ClippedSurface::Layer`);
/// `None` when drawing full-target.
pub(super) fn partial_scene_scissor(
    surface: ClippedSurface<'_>,
    backdrop_cache: Option<ClippedBackdropCache<'_>>,
) -> Option<(u32, u32, u32, u32)> {
    match surface {
        ClippedSurface::Scene { width, height, .. } => {
            let dmg = backdrop_cache?.scene_damage_scissor?;
            if dmg.is_full_viewport(width, height) {
                return None;
            }
            let (x, y, sw, sh) = dmg.0.as_scissor_rect();
            crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height)
        }
        ClippedSurface::Layer {
            width,
            height,
            scissor,
            ..
        } => {
            let [x, y, sw, sh] = scissor?;
            if x == 0 && y == 0 && sw >= width && sh >= height {
                return None;
            }
            crate::compositor::clamp_scissor_rect(x, y, sw, sh, width, height)
        }
    }
}

/// Opens a pass that applies `load_op` to `target` and closes it: the clear a
/// clipped-path pass owes its surface before an arm that draws with
/// `LoadOp::Load` or blends over it. With `LoadOp::Load` it leaves the surface
/// as it is.
pub(super) fn apply_load_op(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    load_op: wgpu::LoadOp<wgpu::Color>,
) {
    let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("Lumina Surface Clear"),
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
}

/// Ensures `pending_load` has been applied to `target` when it is `Clear`,
/// flipping it to `Load` so subsequent passes preserve the cleared pixels.
pub(super) fn ensure_surface_cleared(
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,
    pending_load: &mut wgpu::LoadOp<wgpu::Color>,
) {
    if matches!(*pending_load, wgpu::LoadOp::Clear(_)) {
        apply_load_op(encoder, target, *pending_load);
        *pending_load = wgpu::LoadOp::Load;
    }
}

/// Encodes a pass that clears `view` to transparent black and draws nothing —
/// how an offscreen layer is initialised when its first content pass is not
/// the first thing written into it.
pub(super) fn clear_to_transparent(
    encoder: &mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    label: &'static str,
) {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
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

impl Compositor {
    /// Runs a stratum's backdrop blur sub-pass directly into `surface` (either
    /// the main scene or an offscreen layer target), optionally stencil-tested.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_surface_backdrop_sub_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        stratum: &crate::compositor::clip_planning::Stratum,
        clip_rect: Option<[f32; 4]>,
        stencil_test: Option<StencilTestParams<'_>>,
        scale: f32,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let is_scene = surface.is_scene();
        let frame_number = self.frame_number;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let (source_view, source_raw_view, source_dims, composite_target) = match surface {
            ClippedSurface::Scene {
                view,
                width,
                height,
            } => {
                let scene_target = resources
                    .clipped_scene_target
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let source_view = scene_target.view.clone();
                let source_raw_view = resources.clipped_scene_raw_view.clone();
                let clip_rect_phys = clip_rect.map(|[x, y, w, h]| {
                    crate::engine::DamageRegion::from_f32_bounds(
                        x * scale,
                        y * scale,
                        (x + w) * scale,
                        (y + h) * scale,
                    )
                    .rect_array()
                });
                (
                    source_view,
                    source_raw_view,
                    self.state.physical_size,
                    BackdropCompositeTarget::Scene {
                        view,
                        physical_dims: (width, height),
                        clip_rect: clip_rect_phys,
                        stencil_test,
                    },
                )
            }
            ClippedSurface::Layer {
                view,
                raw_view,
                width,
                height,
                ..
            } => (
                view.clone(),
                raw_view.cloned(),
                (width, height),
                BackdropCompositeTarget::ScrollRtt {
                    view,
                    physical_dims: (width, height),
                    stencil_test,
                },
            ),
        };

        let mut subpass_cache = backdrop_cache.map(|bc| BackdropSubPassCache {
            blur_cache: &mut self.state.blur_cache,
            precomputed_hits: bc.precomputed_hits,
            scene_item_cuts: bc.scene_item_cuts,
            frame_number,
            source_is_scene: is_scene,
            scene_damage_scissor: bc.scene_damage_scissor,
        });

        run_backdrop_sub_pass(
            resources,
            device,
            queue,
            encoder,
            &stratum.backdrop_regions,
            &stratum.region_indices,
            &source_view,
            source_raw_view.as_ref(),
            source_dims,
            composite_target,
            scale,
            &mut self.state.fidelity,
            subpass_cache.as_mut(),
        )
    }

    /// Runs a stratum's backdrop blur sub-pass into an alpha-mask pool RTT,
    /// sampling from `surface`'s backdrop source and transforming into the
    /// pool's mask-local pixels.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_alpha_mask_backdrop_sub_pass(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        stratum: &crate::compositor::clip_planning::Stratum,
        rtt_view: &wgpu::TextureView,
        window: &MaskWindow,
        tex_dims: (u32, u32),
        clip_scissor: Option<[u32; 4]>,
        scale: f32,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let transform = RttCoordinateTransform::alpha_mask_pool(
            window,
            crate::backend::allocate::max_texture_side(device),
        )
        .in_layer_space(surface.origin());
        debug_assert_eq!(
            transform.target_dims, tex_dims,
            "alpha-mask pool texture size must match the prepared uniforms"
        );

        let is_scene = surface.is_scene();
        let frame_number = self.frame_number;
        let resources = self
            .resources
            .as_mut()
            .ok_or(CompositorError::NotInitialized)?;
        let (source_view, source_raw_view, source_dims) = match surface {
            ClippedSurface::Scene { .. } => {
                let scene_target = resources
                    .clipped_scene_target
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                (
                    scene_target.view.clone(),
                    resources.clipped_scene_raw_view.clone(),
                    self.state.physical_size,
                )
            }
            ClippedSurface::Layer {
                view,
                raw_view,
                width,
                height,
                ..
            } => (view.clone(), raw_view.cloned(), (width, height)),
        };

        let mut subpass_cache = backdrop_cache.map(|bc| BackdropSubPassCache {
            blur_cache: &mut self.state.blur_cache,
            precomputed_hits: bc.precomputed_hits,
            scene_item_cuts: bc.scene_item_cuts,
            frame_number,
            source_is_scene: is_scene,
            scene_damage_scissor: None,
        });

        run_backdrop_sub_pass(
            resources,
            device,
            queue,
            encoder,
            &stratum.backdrop_regions,
            &stratum.region_indices,
            &source_view,
            source_raw_view.as_ref(),
            source_dims,
            BackdropCompositeTarget::Rtt {
                view: rtt_view,
                transform,
                clip_scissor,
            },
            scale,
            &mut self.state.fidelity,
            subpass_cache.as_mut(),
        )
    }

    /// Renders a multi-stratum plain group (interleaved content draws and
    /// backdrop blur sub-passes) into `surface`.
    #[allow(clippy::too_many_arguments)]
    fn render_backdrop_strata_group(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        gr: &ClippedGroupRange,
        frame_uniforms: &SdfFrameUniforms,
        frame_bind_group: &wgpu::BindGroup,
        pending_load: &mut wgpu::LoadOp<wgpu::Color>,
        target_opaque: bool,
        scale: f32,
        textures: Option<&crate::backend::textures::TextureManager>,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let label = if surface.is_scene() {
            "Lumina Clipped Backdrop Stratum Pass"
        } else {
            "Lumina Scroll RTT Backdrop Stratum Pass"
        };
        let scissor = partial_scene_scissor(surface, backdrop_cache);
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        for stratum in &gr.strata {
            if stratum.count > 0 {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let ranges = [(stratum.start, stratum.count)];
                let draws = crate::compositor::blend_draw::draw_blended_quad_ranges(
                    resources,
                    &device,
                    encoder,
                    crate::compositor::blend_draw::BlendDrawParams {
                        target: surface.view(),
                        target_size: surface.dims(),
                        target_opaque,
                        load_op: *pending_load,
                        scissor,
                        explicit_viewport: None,
                        stencil: None,
                        frame_uniforms,
                        frame_bind_group,
                        buffer_slot: crate::compositor::blend_draw::QuadBufferSlot::Background,
                        instance_base: 0,
                        instances: &self.state.scaled_quad_buffer,
                        ranges: &ranges,
                        scale,
                        instances_are_physical: true,
                        textures,
                        fallback_texture: None,
                        pass_label: label,
                        profiler_label: "clipped_backdrop_stratum",
                        gpu_timestamps: self.gpu_timestamps.as_ref(),
                    },
                )?;
                self.record_capture_phase(
                    "clipped_backdrop_stratum",
                    draws,
                    stratum.count,
                    surface.dims(),
                );
                *pending_load = wgpu::LoadOp::Load;
            }

            if !stratum.backdrop_regions.is_empty() {
                ensure_surface_cleared(encoder, surface.view(), pending_load);
                let queue = self
                    .state
                    .stored_queue
                    .clone()
                    .ok_or(CompositorError::NotInitialized)?;
                self.run_surface_backdrop_sub_pass(
                    &device,
                    &queue,
                    encoder,
                    surface,
                    stratum,
                    gr.clip_rect,
                    None,
                    scale,
                    backdrop_cache,
                )?;
            }
        }

        Ok(())
    }

    /// Renders the quad groups selected by `filter` into the main scene target,
    /// dispatching each group to its arm (isolated layer, filter layer, stencil
    /// clip, coalesced alpha mask, backdrop strata, or batched plain pass).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_clipped_quad_groups(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        group_ranges: &[ClippedGroupRange],
        load_op: wgpu::LoadOp<wgpu::Color>,
        frame_bind_group: &wgpu::BindGroup,
        width: u32,
        height: u32,
        scale: f32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        needs_stencil: bool,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
        trailing_text: Option<&crate::compositor::clip_planning::BandText>,
        text_scissor: Option<[u32; 4]>,
        filter: impl Fn(&ClippedGroupRange) -> bool,
    ) -> Result<usize, CompositorError> {
        let surface = ClippedSurface::Scene {
            view: target,
            width,
            height,
        };
        let batch_scissor = partial_scene_scissor(surface, backdrop_cache);
        let scene_scissor = backdrop_cache.and_then(|bc| bc.scene_damage_scissor);

        // Pre-process and coalesce consecutive alpha-mask groups (data prep
        // only, no render passes) so all mask quads upload in one batch.
        let (coalesced_masks, group_to_coalesced) = self.prepare_coalesced_alpha_masks(
            group_ranges,
            surface,
            scene_scissor.map(|d| d.0),
            scale,
            &filter,
        )?;

        // --- Unified rendering loop: render groups in their original order ---
        // Preserves the paint order established by view_tree_render.rs,
        // interleaving plain, stencil, alpha-mask, filter, and isolated groups.
        let scene_target_opaque = matches!(load_op, wgpu::LoadOp::Clear(c) if c.a >= 1.0)
            && self.state.surface_alpha_mode == wgpu::CompositeAlphaMode::Opaque;
        let mut pending_load = load_op;
        let mut rendered_coalesced: HashSet<usize> = HashSet::new();
        let mut open_sum: Option<OpenSum> = None;
        #[cfg(feature = "text")]
        let mut consumed_text_runs = 0usize;
        #[cfg(not(feature = "text"))]
        let consumed_text_runs = 0usize;
        let mut gi = 0;

        while gi < group_ranges.len() {
            let gr = &group_ranges[gi];

            if !filter(gr) {
                gi += 1;
                continue;
            }

            if let Some(layer) = gr.isolated_layer.clone() {
                open_sum = self.render_isolated_layer_group(
                    encoder,
                    target,
                    gr,
                    &layer,
                    open_sum,
                    &mut pending_load,
                    width,
                    height,
                    scale,
                    frame_uniforms,
                    textures,
                    scene_scissor,
                )?;
                gi += 1;
            } else if let Some(filter_layer) = gr.filter.clone() {
                let (span_indices, next_gi) = collect_filter_span(group_ranges, gi, &filter);
                self.render_filter_layer_span(
                    encoder,
                    surface,
                    group_ranges,
                    &span_indices,
                    &filter_layer,
                    &mut pending_load,
                    scale,
                    frame_uniforms,
                    textures,
                    needs_stencil,
                    backdrop_cache,
                )?;
                gi = next_gi;
            } else if gr.has_stencil && needs_stencil && gr.stencil_count > 0 {
                ensure_surface_cleared(encoder, target, &mut pending_load);
                self.render_stencil_clipped_group(
                    encoder,
                    surface,
                    gr,
                    frame_uniforms,
                    frame_bind_group,
                    None,
                    scene_target_opaque,
                    scale,
                    textures,
                    backdrop_cache,
                )?;
                gi += 1;
            } else if gr.has_alpha_mask {
                if let Some(&coalesced_idx) = group_to_coalesced.get(&gi)
                    && rendered_coalesced.insert(coalesced_idx)
                {
                    ensure_surface_cleared(encoder, target, &mut pending_load);
                    let coalesced = &coalesced_masks[coalesced_idx];
                    self.render_alpha_mask_set(
                        encoder,
                        surface,
                        group_ranges,
                        &coalesced.group_indices,
                        coalesced.window,
                        coalesced.mode,
                        scale,
                        frame_uniforms,
                        textures,
                        backdrop_cache,
                    )?;
                }
                gi += 1;
            } else if !gr.has_stencil && !gr.has_alpha_mask && gr.has_backdrop() {
                self.render_backdrop_strata_group(
                    encoder,
                    surface,
                    gr,
                    frame_uniforms,
                    frame_bind_group,
                    &mut pending_load,
                    scene_target_opaque,
                    scale,
                    textures,
                    backdrop_cache,
                )?;
                gi += 1;
            } else if !gr.has_stencil && !gr.has_alpha_mask {
                // --- Non-stencil group: batch consecutive plain groups into one pass ---
                let run_start = gi;
                gi += 1;
                // Advance past groups until we hit a group that owns its own
                // arm: stencil, alpha-mask, backdrop, filter, or isolation.
                // Batching one of those in would draw it straight into the
                // scene, silently discarding the very thing that makes it
                // special — for an isolated layer, its weight and its sum.
                while gi < group_ranges.len() {
                    let next = &group_ranges[gi];
                    if filter(next)
                        && (next.has_stencil
                            || next.has_alpha_mask
                            || next.has_backdrop()
                            || next.filter.is_some()
                            || next.isolated_layer.is_some())
                    {
                        break;
                    }
                    gi += 1;
                }

                let has_content = group_ranges[run_start..gi]
                    .iter()
                    .any(|g| filter(g) && !g.has_stencil && !g.has_alpha_mask);
                if !has_content {
                    continue;
                }

                let pass_load_op = pending_load;
                pending_load = wgpu::LoadOp::Load;

                let mut coalesced_ranges: Vec<(u32, u32)> = Vec::new();
                let mut total_instances = 0u32;
                for batch_gr in &group_ranges[run_start..gi] {
                    if !filter(batch_gr)
                        || batch_gr.has_stencil
                        || batch_gr.has_alpha_mask
                        || batch_gr.filter.is_some()
                    {
                        continue;
                    }
                    let count = batch_gr.content_count();
                    if count == 0 {
                        continue;
                    }
                    let start = batch_gr.content_start();
                    total_instances += count;
                    match coalesced_ranges.last_mut() {
                        Some((r_start, r_count)) if *r_start + *r_count == start => {
                            *r_count += count;
                        }
                        _ => coalesced_ranges.push((start, count)),
                    }
                }

                let has_non_normal = crate::compositor::blend_draw::any_non_normal_blend(
                    &self.state.scaled_quad_buffer,
                    &coalesced_ranges,
                );
                let is_final_matching_pass = !group_ranges[gi..].iter().any(&filter);

                if has_non_normal {
                    let device = self
                        .state
                        .stored_device
                        .clone()
                        .ok_or(CompositorError::NotInitialized)?;
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let batch_draws = crate::compositor::blend_draw::draw_blended_quad_ranges(
                        resources,
                        &device,
                        encoder,
                        crate::compositor::blend_draw::BlendDrawParams {
                            target,
                            target_size: (width, height),
                            target_opaque: scene_target_opaque,
                            load_op: pass_load_op,
                            scissor: batch_scissor,
                            explicit_viewport: None,
                            stencil: None,
                            frame_uniforms,
                            frame_bind_group,
                            buffer_slot: crate::compositor::blend_draw::QuadBufferSlot::Background,
                            instance_base: 0,
                            instances: &self.state.scaled_quad_buffer,
                            ranges: &coalesced_ranges,
                            scale,
                            instances_are_physical: true,
                            textures,
                            fallback_texture: None,
                            pass_label: "Lumina Clipped Quad Pass",
                            profiler_label: "clipped_quad_batch",
                            gpu_timestamps: self.gpu_timestamps.as_ref(),
                        },
                    )?;
                    self.record_capture_phase(
                        "clipped_quad_batch",
                        batch_draws,
                        total_instances,
                        self.state.physical_size,
                    );
                } else {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;

                    #[cfg(feature = "text")]
                    let fused_text = if is_final_matching_pass
                        && consumed_text_runs == 0
                        && let Some(band_text) = trailing_text
                    {
                        let device = self
                            .state
                            .stored_device
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let (prepared, consumed) = self::text::prepare_leading_glyph_runs(
                            resources,
                            device,
                            band_text,
                            width,
                            height,
                            [0.0, 0.0],
                            text_scissor,
                        )?;
                        consumed_text_runs = consumed;
                        prepared
                    } else {
                        Vec::new()
                    };
                    #[cfg(not(feature = "text"))]
                    let _ = (is_final_matching_pass, trailing_text, text_scissor);

                    let batch_draws = crate::compositor::gpu_timestamps::with_timestamped_pass(
                        self.gpu_timestamps.as_ref(),
                        "clipped_quad_batch",
                        encoder,
                        |encoder, timestamp_writes| {
                            let mut render_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("Lumina Clipped Quad Pass"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: target,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: pass_load_op,
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: None,
                                    timestamp_writes,
                                    occlusion_query_set: None,
                                    multiview_mask: None,
                                });

                            if let Some((cx, cy, cw, ch)) = batch_scissor {
                                render_pass.set_scissor_rect(cx, cy, cw, ch);
                            }

                            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                            render_pass.set_bind_group(
                                1,
                                &resources.materials_gradients_bind_group,
                                &[],
                            );
                            render_pass.set_bind_group(2, frame_bind_group, &[]);
                            render_pass.set_vertex_buffer(
                                0,
                                resources.sdf_pipeline.vertex_buffer().slice(..),
                            );

                            let mut batch_draws = 0u32;
                            for &(r_start, r_count) in &coalesced_ranges {
                                batch_draws +=
                                    crate::compositor::texture_batching::draw_textured_instances(
                                        &mut render_pass,
                                        &resources.background_buffer,
                                        &self.state.scaled_quad_buffer,
                                        r_start,
                                        r_count,
                                        &resources.materials,
                                        textures,
                                        None,
                                        resources.sdf_pipeline.dummy_texture_bind_group(),
                                    );
                            }
                            #[cfg(feature = "text")]
                            for glyph in &fused_text {
                                crate::compositor::render::glyph_draw::encode_prepared_glyph_draw(
                                    &mut render_pass,
                                    resources,
                                    glyph,
                                    (width, height),
                                );
                            }
                            batch_draws
                        },
                    );

                    self.record_capture_phase(
                        "clipped_quad_batch",
                        batch_draws,
                        total_instances,
                        self.state.physical_size,
                    );
                    #[cfg(feature = "text")]
                    for glyph in &fused_text {
                        self.record_capture_phase(
                            glyph.lane.label(),
                            1,
                            glyph.instances.len() as u32,
                            (width, height),
                        );
                    }
                }
            } else {
                // Stencil group with needs_stencil=false or stencil_count=0: skip
                gi += 1;
            }
        }

        // If the surface was never touched and load_op was Clear, emit a clear pass.
        ensure_surface_cleared(encoder, target, &mut pending_load);

        Ok(consumed_text_runs)
    }

    /// Renders the quad groups `matches` selects into an offscreen target, in
    /// document order, sharing the stencil, alpha-mask, and backdrop-stratum
    /// arms with [`render_clipped_quad_groups`](Self::render_clipped_quad_groups).
    ///
    /// Two callers, one contract: a cached scroll container selects one
    /// container key and z-band, and a screen of an in-flight transition selects
    /// one screen layer and z-band. Both need everything inside the subtree at
    /// full fidelity in a texture — which is also what makes the subtree an
    /// isolated layer, since a backdrop stratum inside it can only sample what
    /// this target already holds.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_groups_to_layer_target(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        target: &Arc<ViewTreeTarget>,
        matches: impl Fn(&ClippedGroupRange) -> bool,
        clear_rtt: bool,
        group_ranges: &[ClippedGroupRange],
        rtt_frame_bind_group: &wgpu::BindGroup,
        origin: [f32; 2],
        needs_stencil: bool,
        textures: Option<&crate::backend::textures::TextureManager>,
        frame_uniforms: &SdfFrameUniforms,
        scale: f32,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
        trailing_text: Option<&crate::compositor::clip_planning::BandText>,
        layer_scissor: Option<[u32; 4]>,
    ) -> Result<usize, CompositorError> {
        let device = self
            .state
            .stored_device
            .clone()
            .ok_or(CompositorError::NotInitialized)?;

        let surface = ClippedSurface::Layer {
            view: &target.view,
            raw_view: target.raw_view.as_ref(),
            width: target.width,
            height: target.height,
            origin,
            scissor: layer_scissor,
        };
        let batch_scissor = partial_scene_scissor(surface, backdrop_cache);

        // Transient stencil buffer for this subtree's stencil groups. The
        // main pass's clip_stencil_buffer is window-sized and can't attach to
        // a smaller color target.
        let any_stencil = group_ranges
            .iter()
            .filter(|gr| matches(gr))
            .any(|gr| gr.has_stencil && gr.stencil_count > 0 && gr.filter.is_none());
        let layer_stencil = if any_stencil && needs_stencil {
            DepthStencilBuffer::new(
                &device,
                target.width,
                target.height,
                DepthStencilMode::StencilOnly,
                Some("Layer Target Stencil Buffer"),
            )
            .ok()
        } else {
            None
        };

        let rtt_uniforms =
            frame_uniforms.for_rtt([target.width as f32, target.height as f32], origin);

        // The first band into this RTT clears; later bands compose over the
        // earlier ones (and over any text band drawn between them).
        let mut pending_load: wgpu::LoadOp<wgpu::Color> = if clear_rtt {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        #[cfg(feature = "text")]
        let mut consumed_text_runs = 0usize;
        #[cfg(not(feature = "text"))]
        let consumed_text_runs = 0usize;
        let mut gi = 0;
        while gi < group_ranges.len() {
            let gr = &group_ranges[gi];
            if !matches(gr) {
                gi += 1;
                continue;
            }
            if let Some(filter_layer) = gr.filter.clone() {
                let (span_indices, next_gi) = collect_filter_span(group_ranges, gi, &matches);
                self.render_filter_layer_span(
                    encoder,
                    surface,
                    group_ranges,
                    &span_indices,
                    &filter_layer,
                    &mut pending_load,
                    scale,
                    frame_uniforms,
                    textures,
                    needs_stencil,
                    backdrop_cache,
                )?;
                gi = next_gi;
                continue;
            } else if gr.has_stencil {
                // Stencil groups whose pipelines aren't available render
                // nowhere on the main target either (needs_stencil gating);
                // skip identically rather than draw unclipped.
                let Some(ds) = layer_stencil.as_ref() else {
                    gi += 1;
                    continue;
                };
                if gr.stencil_count == 0 {
                    gi += 1;
                    continue;
                }
                ensure_surface_cleared(encoder, &target.view, &mut pending_load);
                self.render_stencil_clipped_group(
                    encoder,
                    surface,
                    gr,
                    &rtt_uniforms,
                    rtt_frame_bind_group,
                    Some(ds),
                    false,
                    scale,
                    textures,
                    backdrop_cache,
                )?;
            } else if gr.has_alpha_mask
                && gr.alpha_mask.as_ref().is_some_and(|m| {
                    (m.bounds[2] * scale).ceil() >= 1.0 && (m.bounds[3] * scale).ceil() >= 1.0
                })
                && gr.content_count() > 0
            {
                ensure_surface_cleared(encoder, &target.view, &mut pending_load);
                self.render_alpha_mask_group_standalone(
                    encoder,
                    surface,
                    group_ranges,
                    gi,
                    scale,
                    frame_uniforms,
                    textures,
                    backdrop_cache,
                )?;
            } else if gr.has_backdrop() {
                self.render_backdrop_strata_group(
                    encoder,
                    surface,
                    gr,
                    &rtt_uniforms,
                    rtt_frame_bind_group,
                    &mut pending_load,
                    false,
                    scale,
                    textures,
                    backdrop_cache,
                )?;
            } else {
                // Batch consecutive plain groups into one render pass and merge
                // contiguous instance ranges to avoid per-group tile flushes.
                let run_start = gi;
                gi += 1;
                while gi < group_ranges.len() {
                    let next = &group_ranges[gi];
                    if matches(next)
                        && (next.filter.is_some()
                            || next.has_stencil
                            || (next.has_alpha_mask
                                && next.alpha_mask.as_ref().is_some_and(|m| {
                                    (m.bounds[2] * scale).ceil() >= 1.0
                                        && (m.bounds[3] * scale).ceil() >= 1.0
                                })
                                && next.content_count() > 0)
                            || next.has_backdrop())
                    {
                        break;
                    }
                    gi += 1;
                }

                let pass_load_op = pending_load;
                pending_load = wgpu::LoadOp::Load;

                let mut coalesced_ranges: Vec<(u32, u32)> = Vec::new();
                let mut total_instances = 0u32;
                for batch_gr in &group_ranges[run_start..gi] {
                    if !matches(batch_gr) {
                        continue;
                    }
                    let count = batch_gr.content_count();
                    if count == 0 {
                        continue;
                    }
                    let start = batch_gr.content_start();
                    total_instances += count;
                    match coalesced_ranges.last_mut() {
                        Some((r_start, r_count)) if *r_start + *r_count == start => {
                            *r_count += count;
                        }
                        _ => coalesced_ranges.push((start, count)),
                    }
                }

                let has_non_normal = crate::compositor::blend_draw::any_non_normal_blend(
                    &self.state.scaled_quad_buffer,
                    &coalesced_ranges,
                );
                let is_final_matching_pass = !group_ranges[gi..].iter().any(&matches);

                if has_non_normal {
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let draws = crate::compositor::blend_draw::draw_blended_quad_ranges(
                        resources,
                        &device,
                        encoder,
                        crate::compositor::blend_draw::BlendDrawParams {
                            target: &target.view,
                            target_size: (target.width, target.height),
                            target_opaque: false,
                            load_op: pass_load_op,
                            scissor: batch_scissor,
                            explicit_viewport: None,
                            stencil: None,
                            frame_uniforms: &rtt_uniforms,
                            frame_bind_group: rtt_frame_bind_group,
                            buffer_slot: crate::compositor::blend_draw::QuadBufferSlot::Background,
                            instance_base: 0,
                            instances: &self.state.scaled_quad_buffer,
                            ranges: &coalesced_ranges,
                            scale,
                            instances_are_physical: true,
                            textures,
                            fallback_texture: None,
                            pass_label: "Lumina Content Layer RTT Pass",
                            profiler_label: "content_layer_rtt",
                            gpu_timestamps: self.gpu_timestamps.as_ref(),
                        },
                    )?;
                    self.add_capture_render_target();
                    self.record_capture_phase(
                        "content_layer_rtt",
                        draws,
                        total_instances,
                        (target.width, target.height),
                    );
                } else {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;

                    #[cfg(feature = "text")]
                    let fused_text = if is_final_matching_pass
                        && consumed_text_runs == 0
                        && let Some(band_text) = trailing_text
                    {
                        let (prepared, consumed) = self::text::prepare_leading_glyph_runs(
                            resources,
                            &device,
                            band_text,
                            target.width,
                            target.height,
                            origin,
                            layer_scissor,
                        )?;
                        consumed_text_runs = consumed;
                        prepared
                    } else {
                        Vec::new()
                    };
                    #[cfg(not(feature = "text"))]
                    let _ = (is_final_matching_pass, trailing_text, layer_scissor);

                    let draws = crate::compositor::gpu_timestamps::with_timestamped_pass(
                        self.gpu_timestamps.as_ref(),
                        "content_layer_rtt",
                        encoder,
                        |encoder, timestamp_writes| {
                            let mut render_pass =
                                encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                    label: Some("Lumina Content Layer RTT Pass"),
                                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                        view: &target.view,
                                        resolve_target: None,
                                        ops: wgpu::Operations {
                                            load: pass_load_op,
                                            store: wgpu::StoreOp::Store,
                                        },
                                        depth_slice: None,
                                    })],
                                    depth_stencil_attachment: None,
                                    timestamp_writes,
                                    occlusion_query_set: None,
                                    multiview_mask: None,
                                });
                            if let Some((cx, cy, cw, ch)) = batch_scissor {
                                render_pass.set_scissor_rect(cx, cy, cw, ch);
                            }
                            render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                            render_pass.set_bind_group(
                                1,
                                &resources.materials_gradients_bind_group,
                                &[],
                            );
                            render_pass.set_bind_group(2, rtt_frame_bind_group, &[]);
                            render_pass.set_vertex_buffer(
                                0,
                                resources.sdf_pipeline.vertex_buffer().slice(..),
                            );

                            let mut batch_draws = 0u32;
                            for &(r_start, r_count) in &coalesced_ranges {
                                batch_draws +=
                                    crate::compositor::texture_batching::draw_textured_instances(
                                        &mut render_pass,
                                        &resources.background_buffer,
                                        &self.state.scaled_quad_buffer,
                                        r_start,
                                        r_count,
                                        &resources.materials,
                                        textures,
                                        None,
                                        resources.sdf_pipeline.dummy_texture_bind_group(),
                                    );
                            }
                            #[cfg(feature = "text")]
                            for glyph in &fused_text {
                                crate::compositor::render::glyph_draw::encode_prepared_glyph_draw(
                                    &mut render_pass,
                                    resources,
                                    glyph,
                                    (target.width, target.height),
                                );
                            }
                            batch_draws
                        },
                    );
                    self.add_capture_render_target();
                    self.record_capture_phase(
                        "content_layer_rtt",
                        draws,
                        total_instances,
                        (target.width, target.height),
                    );
                    #[cfg(feature = "text")]
                    for glyph in &fused_text {
                        self.record_capture_phase(
                            glyph.lane.label(),
                            1,
                            glyph.instances.len() as u32,
                            (target.width, target.height),
                        );
                    }
                }
                continue;
            }
            gi += 1;
        }

        // A container whose only matching groups were skipped (stencil
        // pipelines unavailable) must still start from a cleared texture.
        ensure_surface_cleared(encoder, &target.view, &mut pending_load);
        Ok(consumed_text_runs)
    }
}
