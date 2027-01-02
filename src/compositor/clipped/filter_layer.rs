//! Layer-filter render arm (`filter: blur()`, color matrix, progressive blur,
//! drop-shadow, and cross-frame caching).
//!
//! A filtered element isolates its subtree into an offscreen RTT, runs its
//! [`FilterChain`] over three fungible scratch targets, optionally persists the
//! finished image into [`LayerFilterCache`], and composites the result back
//! into the scene with any inherited ancestor clip applied at composite time
//! ("filter first, ancestor clip second").

use crate::backend::pipelines::{
    ApplyMaskParams, BlitCopyParams, BlurPassParams, BlurPipeline, ColorMatrixParams,
    ColorMatrixPipeline, DropShadowParams, DropShadowPipeline, EvalMaskParams, MipPyramidPipeline,
    PYRAMID_VARIANCE_SCALE, PremultCompositeParams, PyramidResolveParams, PyramidTarget,
    SdfFrameUniforms, TextureMaskPipeline, TextureMaskUniforms, pyramid_levels,
};
use crate::backend::render_targets::{DepthStencilBuffer, DepthStencilMode};
use crate::compositor::Compositor;
use crate::compositor::clip_planning::{ClippedGroupRange, FilterLayer};
use crate::compositor::compositor::IDLE_SCRATCH_SCREENS;
use crate::compositor::error::CompositorError;
use crate::compositor::render::backdrop_subpass::{
    BackdropCompositeTarget, BackdropSubPassCache, intersect_scissor, run_backdrop_sub_pass,
};
use crate::compositor::resources::{IdleLimit, ViewTreeTarget, ViewTreeTargetPool};
use crate::engine::DamageRegion;

use super::damage_plan::ClippedBackdropCache;
use super::{ClippedSurface, clear_to_transparent, ensure_surface_cleared};

/// Targets a filter layer takes: its subtree RTT and two ping-pongs for the
/// chain. A fade region, which only composites, takes one. They are scratch:
/// nothing reads them once the layer's composite is recorded, so the next
/// layer draws into the same targets and a frame holds any number of layers.
const TARGETS_PER_FILTER: usize = 3;

/// Targets a [`View::mask`](crate::View::mask) takes at once from
/// `view_mask_pool`: one element-sized offscreen RTT holding the rendered mask
/// subtree while [`TextureMaskPipeline`] samples it into the host filter
/// layer's scratch targets. Each masked layer releases the previous one before
/// acquiring, so a frame holds any number of view-masked layers.
const TARGETS_PER_VIEW_MASK: usize = 1;

/// The views the layer-filter arm needs of one scratch target: the base level
/// to draw into and sample from, and — for a chain with a progressive blur —
/// the whole mip chain the pyramid passes read and write.
struct ScratchLayer {
    base: wgpu::TextureView,
    all: wgpu::TextureView,
    levels: Vec<wgpu::TextureView>,
}

impl ScratchLayer {
    fn of(target: &ViewTreeTarget) -> Self {
        Self {
            base: target.level_views[0].clone(),
            all: target.view.clone(),
            levels: target.level_views.clone(),
        }
    }

    fn pyramid(&self, width: u32, height: u32) -> PyramidTarget<'_> {
        PyramidTarget {
            view: &self.all,
            level_views: &self.levels,
            width,
            height,
        }
    }
}

impl Compositor {
    /// Renders one filtered span (`subtree groups + text → single RTT → filter
    /// chain → composite`) into `surface` (either the main scene or an
    /// offscreen layer target).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_filter_layer_span(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        surface: ClippedSurface<'_>,
        group_ranges: &[ClippedGroupRange],
        span_indices: &[usize],
        filter_layer: &FilterLayer,
        pending_load: &mut wgpu::LoadOp<wgpu::Color>,
        scale: f32,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        needs_stencil: bool,
        backdrop_cache: Option<ClippedBackdropCache<'_>>,
    ) -> Result<(), CompositorError> {
        let FilterLayer {
            region: filter_region,
            target: layer,
            cache_key,
            ancestor_clip,
            ancestor_alpha_mask,
            prepared_view_mask,
            ..
        } = filter_layer;
        let layer = *layer;
        let cache_key = *cache_key;
        let ancestor_clip = *ancestor_clip;

        // A layer composited at zero opacity paints nothing: a fade at its
        // start or end, or a view suppressed for a shared element. Skip it
        // rather than render a target for it.
        if filter_region.opacity <= crate::layout::FADE_OPACITY_MIN {
            return Ok(());
        }

        let [surface_ox, surface_oy] = surface.origin();
        let (width, height) = surface.dims();
        let (origin_x, origin_y) = layer.origin;
        let (rtt_w, rtt_h) = layer.target_dims;
        let base_scissor = ancestor_clip.map(|clip| {
            crate::compositor::pixel_centre_scissor_with_origin(
                clip,
                scale,
                [surface_ox, surface_oy],
            )
        });
        let effective_scissor = if surface.is_scene()
            && let Some(dmg) = backdrop_cache.and_then(|bc| bc.scene_damage_scissor)
            && !dmg.is_full_viewport(width, height)
        {
            let dest_bounds = DamageRegion::from_f32_bounds(
                origin_x,
                origin_y,
                origin_x + rtt_w as f32,
                origin_y + rtt_h as f32,
            )
            .clamp(width, height);
            let mut sc = intersect_scissor(dest_bounds.rect_array(), dmg.rect_array());
            if let Some(base) = base_scissor {
                sc = intersect_scissor(sc, base);
            }
            if sc[2] == 0 || sc[3] == 0 {
                if let Some(k) = cache_key {
                    self.layer_filter_cache
                        .retain_if_cached(k, rtt_w, rtt_h, self.frame_number);
                }
                return Ok(());
            }
            Some(sc)
        } else {
            base_scissor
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

        let chain = &filter_region.chain;
        let segments = chain.segments();
        let active_texture_mask = filter_region
            .texture_mask()
            .copied()
            .filter(|m| m.texture != crate::api::TextureId::NONE);
        let active_view_mask_cfg = filter_region.view_mask().map(|vm| vm.config);
        let has_any_mask = active_texture_mask.is_some()
            || (active_view_mask_cfg.is_some() && prepared_view_mask.is_some());
        let any_mask_blurred = active_texture_mask.is_some_and(|m| m.effective_blur_radius() > 0.0)
            || active_view_mask_cfg.is_some_and(|m| m.effective_blur_radius() > 0.0);

        // The pool, blur, and composite all work at the compositor render
        // format — the format the SDF pipeline renders to, so the subtree pass
        // validates and the premult composite reads the RTT back correctly.
        let render_format = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources.sdf_pipeline.surface_format()
        };
        let idle_scratch = IdleLimit::Texels(IDLE_SCRATCH_SCREENS * self.screen_texels());
        let layer_cache_budget = self.layer_cache_budget();
        if let Some(resources) = self.resources.as_mut() {
            resources
                .layer_filter_pool
                .get_or_insert_with(|| {
                    ViewTreeTargetPool::with_capacity(render_format, TARGETS_PER_FILTER)
                })
                .set_idle_limit(idle_scratch);
            if active_view_mask_cfg.is_some() {
                resources
                    .view_mask_pool
                    .get_or_insert_with(|| {
                        ViewTreeTargetPool::with_capacity(render_format, TARGETS_PER_VIEW_MASK)
                    })
                    .set_idle_limit(idle_scratch);
            }
            if resources.blur_pipeline.is_none() {
                resources.blur_pipeline = Some(BlurPipeline::new(&device, render_format));
            }
            if resources.layer_filter_composite.is_none() {
                resources.layer_filter_composite = Some(
                    resources
                        .blit_pipeline
                        .create_premult_composite_variant(&device, render_format),
                );
            }
            if resources.layer_filter_color.is_none() {
                resources.layer_filter_color = Some(ColorMatrixPipeline::new_premultiplied(
                    &device,
                    render_format,
                ));
            }
            if resources.layer_filter_shadow.is_none() {
                resources.layer_filter_shadow =
                    Some(DropShadowPipeline::new(&device, render_format));
            }
            if chain.needs_pyramid() && resources.layer_filter_pyramid.is_none() {
                resources.layer_filter_pyramid =
                    Some(MipPyramidPipeline::new(&device, render_format));
            }
            if has_any_mask && resources.layer_filter_texture_mask.is_none() {
                resources.layer_filter_texture_mask =
                    Some(TextureMaskPipeline::new(&device, render_format));
            }
        }

        // A progressive blur resolves from a mip pyramid, so its layer's
        // scratch targets carry the chain; every other chain works on one
        // level. All three targets match, so the ping-pong rotation below
        // never has to care which one a segment lands in.
        let mip_levels = if chain.needs_pyramid() {
            pyramid_levels(rtt_w, rtt_h)
        } else {
            1
        };

        let frame_number = self.frame_number;

        // The finished layer to composite. A cache hit reuses the stored
        // texture and skips render + chain entirely; a miss renders the
        // subtree, runs the chain, and (when keyed) persists the result so the
        // next unchanged frame hits.
        let final_view: wgpu::TextureView = if let Some(cached) =
            cache_key.and_then(|k| self.layer_filter_cache.get(k, rtt_w, rtt_h, frame_number))
        {
            cached.view.clone()
        } else {
            // Acquire exact-size targets: the subtree RTT, plus two ping-pongs
            // when there is a chain to run. A fade region only composites, so
            // its RTT is its result. Exact sizing means the RTT viewport
            // matches its texture, so the composite samples the whole texture
            // (source_rect = full).
            let target_count = if segments.is_empty() && !has_any_mask {
                1
            } else if segments.is_empty() && !any_mask_blurred {
                2
            } else {
                TARGETS_PER_FILTER
            };
            let target_indices: Vec<usize> = {
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let pool = resources.layer_filter_pool.as_mut().ok_or_else(|| {
                    CompositorError::RenderFailed("layer filter pool not initialized".into())
                })?;
                // The previous layer's composite is recorded, and passes run in
                // recording order: its scratch is this layer's.
                pool.release_active();
                (0..target_count)
                    .map(|_| pool.acquire(&device, rtt_w, rtt_h, mip_levels))
                    .collect::<Result<_, _>>()
                    .map_err(|e| {
                        CompositorError::RenderFailed(format!("a filter layer's target: {e}"))
                    })?
            };

            // Clone the views so the resources borrow drops before the passes.
            let bufs: Vec<ScratchLayer> = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let pool = resources.layer_filter_pool.as_ref().ok_or_else(|| {
                    CompositorError::RenderFailed("layer filter pool not available".into())
                })?;
                target_indices
                    .iter()
                    .map(|&i| ScratchLayer::of(pool.get(i)))
                    .collect()
            };
            let rtt_view = bufs[0].base.clone();

            // --- Pass 1: render every member group + interleaved text into one RTT ---
            // Member groups may carry inner rectangular clips, inner rounded
            // alpha masks, inner stencil clips, or backdrop strata — all
            // resolved into the shared RTT before Pass 2 runs the filter chain.
            let rtt_uniforms =
                frame_uniforms.for_rtt([rtt_w as f32, rtt_h as f32], [origin_x, origin_y]);
            let rtt_frame_bind_group = {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                resources
                    .sdf_pipeline
                    .create_frame_bind_group(&device, &rtt_uniforms, None)
            };
            let rtt_surface = ClippedSurface::Layer {
                view: &rtt_view,
                raw_view: None,
                width: rtt_w,
                height: rtt_h,
                origin: [origin_x, origin_y],
                scissor: None,
            };
            let any_inner_stencil = needs_stencil
                && span_indices.iter().any(|&gi| {
                    let g = &group_ranges[gi];
                    let text_has_stencil = {
                        #[cfg(feature = "text")]
                        {
                            g.filter_text.iter().any(|r| r.stencil_range.is_some())
                        }
                        #[cfg(not(feature = "text"))]
                        {
                            false
                        }
                    };
                    (g.has_stencil && g.stencil_count > 0) || text_has_stencil
                });
            let filter_stencil = if any_inner_stencil {
                DepthStencilBuffer::new(
                    &device,
                    rtt_w,
                    rtt_h,
                    DepthStencilMode::StencilOnly,
                    Some("Layer Filter Stencil Buffer"),
                )
                .ok()
            } else {
                None
            };

            let mut rtt_cleared = false;
            for &gi in span_indices {
                let gr = &group_ranges[gi];
                let has_inner_alpha_mask =
                    gr.filter.as_ref().is_some_and(|f| f.has_inner_alpha_mask);

                if gr.has_stencil && needs_stencil && gr.stencil_count > 0 {
                    if let Some(ds) = filter_stencil.as_ref() {
                        if !rtt_cleared {
                            clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                            rtt_cleared = true;
                        }
                        self.render_stencil_clipped_group(
                            encoder,
                            rtt_surface,
                            gr,
                            &rtt_uniforms,
                            &rtt_frame_bind_group,
                            Some(ds),
                            false,
                            scale,
                            textures,
                            None,
                        )?;
                    }
                } else if has_inner_alpha_mask {
                    if gr.alpha_mask.as_ref().is_some_and(|m| {
                        (m.bounds[2] * scale).ceil() >= 1.0 && (m.bounds[3] * scale).ceil() >= 1.0
                    }) && gr.content_count() > 0
                    {
                        if !rtt_cleared {
                            clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                            rtt_cleared = true;
                        }
                        self.render_alpha_mask_group_standalone(
                            encoder,
                            rtt_surface,
                            group_ranges,
                            gi,
                            scale,
                            frame_uniforms,
                            textures,
                            None,
                        )?;
                    }
                } else {
                    let inner_backdrop_scissor = gr
                        .clip_rect
                        .filter(|&clip| Some(clip) != ancestor_clip)
                        .map(|clip| {
                            crate::compositor::pixel_centre_scissor_with_origin(
                                clip,
                                scale,
                                [origin_x, origin_y],
                            )
                        });
                    for stratum in &gr.strata {
                        if stratum.count > 0 {
                            let resources = self
                                .resources
                                .as_mut()
                                .ok_or(CompositorError::NotInitialized)?;
                            let load = if rtt_cleared {
                                wgpu::LoadOp::Load
                            } else {
                                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                            };
                            rtt_cleared = true;
                            let ranges = [(stratum.start, stratum.count)];
                            let draws = crate::compositor::blend_draw::draw_blended_quad_ranges(
                                resources,
                                &device,
                                encoder,
                                crate::compositor::blend_draw::BlendDrawParams {
                                    target: &rtt_view,
                                    target_size: (rtt_w, rtt_h),
                                    target_opaque: false,
                                    load_op: load,
                                    scissor: None,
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
                                    pass_label: "Layer Filter RTT Pass",
                                    profiler_label: "filter_layer_rtt",
                                    gpu_timestamps: self.gpu_timestamps.as_ref(),
                                },
                            )?;
                            self.add_capture_render_target();
                            self.record_capture_phase(
                                "filter_layer_rtt",
                                draws,
                                stratum.count,
                                (rtt_w, rtt_h),
                            );
                        }

                        if !stratum.backdrop_regions.is_empty() {
                            // A glass card is usually its group's first quad, so the
                            // first stratum is empty: the composite must still land on
                            // a cleared layer, and the next content pass must load over
                            // it rather than wipe it.
                            if !rtt_cleared {
                                clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                                rtt_cleared = true;
                            }
                            ensure_surface_cleared(encoder, surface.view(), pending_load);
                            let is_scene = surface.is_scene();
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
                                &device,
                                &queue,
                                encoder,
                                &stratum.backdrop_regions,
                                &stratum.region_indices,
                                &source_view,
                                source_raw_view.as_ref(),
                                source_dims,
                                BackdropCompositeTarget::Rtt {
                                    view: &rtt_view,
                                    transform: layer.in_layer_space(surface.origin()),
                                    clip_scissor: inner_backdrop_scissor,
                                },
                                scale,
                                &mut self.state.fidelity,
                                subpass_cache.as_mut(),
                            )?;
                        }
                    }
                }

                // --- Pass 1.5: render glyphs attached to this member group ---
                // Drawn before any higher-z member group and before Pass 2 so
                // text filters with the layer and keeps paint order.
                #[cfg(feature = "text")]
                if !gr.filter_text.is_empty() {
                    if !rtt_cleared {
                        clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
                        rtt_cleared = true;
                    }
                    self.draw_layer_glyph_runs(
                        &device,
                        encoder,
                        &rtt_view,
                        &gr.filter_text,
                        rtt_w,
                        rtt_h,
                        &rtt_frame_bind_group,
                        filter_stencil.as_ref(),
                    )?;
                }
            }
            // A layer holding only empty groups must still initialize its RTT.
            if !rtt_cleared {
                clear_to_transparent(encoder, &rtt_view, "Layer Filter RTT Clear");
            }

            // Render any attached `View::mask` subtree into a pooled element-sized
            // offscreen mask RTT before Pass 2 runs the filter chain.
            let rendered_view_mask: Option<(wgpu::TextureView, (u32, u32))> =
                if let (Some(_cfg), Some(pvm)) =
                    (active_view_mask_cfg, prepared_view_mask.as_deref())
                {
                    let mask_view = self.render_view_mask_rtt(
                        encoder,
                        &device,
                        pvm,
                        frame_uniforms,
                        textures,
                        needs_stencil,
                    )?;
                    Some((mask_view, pvm.dims))
                } else {
                    None
                };

            // --- Pass 2: run the chain over fungible scratch targets ---
            // When a `texture_mask` or `View::mask` is attached, apply it right
            // before the first `DropShadow` segment (so drop shadows follow the
            // masked silhouette) or after all segments when there is no
            // `DropShadow` (so inner blur stays crisp against the mask edge).
            let mut cur = 0usize;
            let mut mask_applied = false;
            let apply_mask_view =
                |cur: &mut usize,
                 encoder: &mut wgpu::CommandEncoder,
                 resources: &crate::compositor::resources::CompositorResources,
                 mask_view: &wgpu::TextureView,
                 base_uniforms: TextureMaskUniforms,
                 blur_radius: f32|
                 -> Result<(), CompositorError> {
                    let mask_pipeline =
                        resources
                            .layer_filter_texture_mask
                            .as_ref()
                            .ok_or_else(|| {
                                CompositorError::RenderFailed(
                                    "texture mask pipeline not initialized".into(),
                                )
                            })?;
                    let blur_sigma_px = (blur_radius / 2.0) * scale;
                    if blur_sigma_px > 0.0 && bufs.len() >= 3 {
                        let mid = (*cur + 1) % bufs.len();
                        let out = (*cur + 2) % bufs.len();
                        let eval_uniforms = TextureMaskUniforms {
                            invert: 0,
                            pre_evaluated: 0,
                            ..base_uniforms
                        };
                        mask_pipeline.encode_eval_mask_pooled(
                            encoder,
                            &device,
                            &queue,
                            &EvalMaskParams {
                                mask: mask_view,
                                target: &bufs[mid].base,
                                uniforms: eval_uniforms,
                            },
                        );
                        let blur = resources.blur_pipeline.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed("blur pipeline not initialized".into())
                        })?;
                        blur.encode_horizontal_pass_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            &BlurPassParams {
                                source: &bufs[mid].base,
                                target: &bufs[out].base,
                                width: rtt_w,
                                height: rtt_h,
                                sigma: blur_sigma_px,
                                filter_space: crate::backend::BlendSpace::Linear,
                            },
                        );
                        blur.encode_vertical_pass_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            &BlurPassParams {
                                source: &bufs[out].base,
                                target: &bufs[mid].base,
                                width: rtt_w,
                                height: rtt_h,
                                sigma: blur_sigma_px,
                                filter_space: crate::backend::BlendSpace::Linear,
                            },
                        );
                        let apply_uniforms = TextureMaskUniforms {
                            pre_evaluated: 1,
                            ..base_uniforms
                        };
                        mask_pipeline.encode_apply_mask_pooled(
                            encoder,
                            &device,
                            &queue,
                            &ApplyMaskParams {
                                source: &bufs[*cur].base,
                                mask: &bufs[mid].base,
                                target: &bufs[out].base,
                                uniforms: apply_uniforms,
                            },
                        );
                        *cur = out;
                    } else {
                        let out = (*cur + 1) % bufs.len();
                        mask_pipeline.encode_apply_mask_pooled(
                            encoder,
                            &device,
                            &queue,
                            &ApplyMaskParams {
                                source: &bufs[*cur].base,
                                mask: mask_view,
                                target: &bufs[out].base,
                                uniforms: base_uniforms,
                            },
                        );
                        *cur = out;
                    }
                    Ok(())
                };

            let apply_all_masks =
                |cur: &mut usize,
                 encoder: &mut wgpu::CommandEncoder,
                 resources: &crate::compositor::resources::CompositorResources|
                 -> Result<(), CompositorError> {
                    let [ex, ey, ew, eh] = filter_region.element;
                    if let Some(mask_cfg) = active_texture_mask {
                        match textures {
                            None => {
                                tracing::warn!(
                                    texture = ?mask_cfg.texture,
                                    "texture_mask ignored because no TextureManager was provided"
                                );
                            }
                            Some(tm) => {
                                if let (Some(mask_view), Some((mw, mh))) = (
                                    tm.texture_view(mask_cfg.texture),
                                    tm.dimensions(mask_cfg.texture),
                                ) {
                                    let base_uniforms = TextureMaskUniforms {
                                        element_rect: [
                                            ex * scale - origin_x,
                                            ey * scale - origin_y,
                                            ew * scale,
                                            eh * scale,
                                        ],
                                        mask_size: [mw as f32 * scale, mh as f32 * scale],
                                        offset: [
                                            mask_cfg.offset.0 * scale,
                                            mask_cfg.offset.1 * scale,
                                        ],
                                        fit: mask_cfg.fit.to_u32(),
                                        mode: mask_cfg.mode.to_u32(),
                                        invert: u32::from(mask_cfg.invert),
                                        pre_evaluated: 0,
                                    };
                                    apply_mask_view(
                                        cur,
                                        encoder,
                                        resources,
                                        mask_view,
                                        base_uniforms,
                                        mask_cfg.effective_blur_radius(),
                                    )?;
                                } else {
                                    tracing::warn!(
                                        texture = ?mask_cfg.texture,
                                        "texture_mask references an unknown or removed TextureId"
                                    );
                                }
                            }
                        }
                    }
                    if let (Some(vm_cfg), Some((mask_view, (mw, mh)))) =
                        (active_view_mask_cfg, &rendered_view_mask)
                    {
                        // Mode 2 = premultiplied Rec. 709 luminance for offscreen RTTs.
                        let mode_u32 = match vm_cfg.mode {
                            crate::api::MaskMode::Alpha => 0,
                            crate::api::MaskMode::Luminance => 2,
                        };
                        let base_uniforms = TextureMaskUniforms {
                            element_rect: [
                                ex * scale - origin_x,
                                ey * scale - origin_y,
                                ew * scale,
                                eh * scale,
                            ],
                            mask_size: [*mw as f32, *mh as f32],
                            offset: [vm_cfg.offset.0 * scale, vm_cfg.offset.1 * scale],
                            fit: crate::api::MaskFit::Fill.to_u32(),
                            mode: mode_u32,
                            invert: u32::from(vm_cfg.invert),
                            pre_evaluated: 0,
                        };
                        apply_mask_view(
                            cur,
                            encoder,
                            resources,
                            mask_view,
                            base_uniforms,
                            vm_cfg.effective_blur_radius(),
                        )?;
                    }
                    Ok(())
                };

            for segment in &segments {
                if !mask_applied
                    && matches!(segment, crate::api::FilterSegment::DropShadow { .. })
                    && has_any_mask
                {
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    apply_all_masks(&mut cur, encoder, resources)?;
                    mask_applied = true;
                }
                match segment {
                    crate::api::FilterSegment::Blur(sigma) => {
                        let mid = (cur + 1) % bufs.len();
                        let out = (mid + 1) % bufs.len();
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let blur = resources.blur_pipeline.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed("blur pipeline not initialized".into())
                        })?;
                        let sigma_px = sigma * scale;
                        blur.encode_horizontal_pass_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            &BlurPassParams {
                                source: &bufs[cur].base,
                                target: &bufs[mid].base,
                                width: rtt_w,
                                height: rtt_h,
                                sigma: sigma_px,
                                filter_space: chain.filter_space,
                            },
                        );
                        blur.encode_vertical_pass_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            &BlurPassParams {
                                source: &bufs[mid].base,
                                target: &bufs[out].base,
                                width: rtt_w,
                                height: rtt_h,
                                sigma: sigma_px,
                                filter_space: chain.filter_space,
                            },
                        );
                        cur = out;
                    }
                    crate::api::FilterSegment::Color(matrix) => {
                        if matrix.is_identity() {
                            continue;
                        }
                        let next = (cur + 1) % bufs.len();
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let color = resources.layer_filter_color.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "layer filter colour pipeline not initialized".into(),
                            )
                        })?;
                        color.encode_pooled(
                            encoder,
                            &queue,
                            &device,
                            &ColorMatrixParams {
                                source: &bufs[cur].base,
                                target: &bufs[next].base,
                                matrix,
                                clear: true,
                                filter_space: chain.filter_space,
                            },
                        );
                        cur = next;
                    }
                    crate::api::FilterSegment::ProgressiveBlur { sigma, ramp } => {
                        let out = (cur + 1) % bufs.len();
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let pyramid = resources.layer_filter_pyramid.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "layer filter pyramid pipeline not initialized".into(),
                            )
                        })?;
                        let source = bufs[cur].pyramid(rtt_w, rtt_h);
                        pyramid.encode_downsample_chain_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            source,
                            chain.filter_space,
                        );
                        let [bx, by, bw, bh] = filter_region.element;
                        pyramid.encode_resolve_pooled(
                            encoder,
                            &device,
                            Some(&queue),
                            &PyramidResolveParams {
                                source,
                                target: &bufs[out].base,
                                ramp: *ramp,
                                element_origin: [bx * scale - origin_x, by * scale - origin_y],
                                element_size: [bw * scale, bh * scale],
                                sigma_px: sigma * scale,
                                variance_scale: PYRAMID_VARIANCE_SCALE,
                                filter_space: chain.filter_space,
                            },
                        );
                        cur = out;
                    }
                    crate::api::FilterSegment::DropShadow {
                        offset,
                        blur,
                        color,
                    } => {
                        let next = (cur + 1) % bufs.len();
                        let sigma_px = (blur.max(0.0) / 2.0) * scale;
                        let blurred = if sigma_px > 0.0 {
                            let out = (next + 1) % bufs.len();
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            let blur_pipeline =
                                resources.blur_pipeline.as_ref().ok_or_else(|| {
                                    CompositorError::RenderFailed(
                                        "blur pipeline not initialized".into(),
                                    )
                                })?;
                            blur_pipeline.encode_horizontal_pass_pooled(
                                encoder,
                                &device,
                                Some(&queue),
                                &BlurPassParams {
                                    source: &bufs[cur].base,
                                    target: &bufs[next].base,
                                    width: rtt_w,
                                    height: rtt_h,
                                    sigma: sigma_px,
                                    filter_space: chain.filter_space,
                                },
                            );
                            blur_pipeline.encode_vertical_pass_pooled(
                                encoder,
                                &device,
                                Some(&queue),
                                &BlurPassParams {
                                    source: &bufs[next].base,
                                    target: &bufs[out].base,
                                    width: rtt_w,
                                    height: rtt_h,
                                    sigma: sigma_px,
                                    filter_space: chain.filter_space,
                                },
                            );
                            out
                        } else {
                            cur
                        };
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        let shadow = resources.layer_filter_shadow.as_ref().ok_or_else(|| {
                            CompositorError::RenderFailed(
                                "layer filter shadow pipeline not initialized".into(),
                            )
                        })?;
                        shadow.encode_pooled(
                            encoder,
                            &queue,
                            &device,
                            &DropShadowParams {
                                blurred: &bufs[blurred].base,
                                content: &bufs[cur].base,
                                target: &bufs[next].base,
                                width: rtt_w,
                                height: rtt_h,
                                offset: [offset[0] * scale, offset[1] * scale],
                                color: color.to_linear_rgba(),
                                filter_space: chain.filter_space,
                            },
                        );
                        cur = next;
                    }
                }
            }
            if !mask_applied && has_any_mask {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                apply_all_masks(&mut cur, encoder, resources)?;
            }
            let current = bufs[cur].base.clone();

            // Persist the finished layer for later frames when keyed and within
            // budget; otherwise composite straight from scratch.
            if let Some(persistent) = cache_key.and_then(|k| {
                self.layer_filter_cache.allocate(
                    &device,
                    render_format,
                    k,
                    rtt_w,
                    rtt_h,
                    frame_number,
                    layer_cache_budget,
                )
            }) {
                let persistent_view = persistent.view.clone();
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                resources.blit_pipeline.encode_copy_opaque_isolated(
                    encoder,
                    &queue,
                    &device,
                    &BlitCopyParams {
                        source: &current,
                        target: &persistent_view,
                        viewport_width: rtt_w,
                        viewport_height: rtt_h,
                        tint: [1.0; 4],
                        clear: true,
                        scissor_rect: None,
                        source_rect: None,
                        corner_radii: [0.0; 4],
                        sdf_clip_rect: None,
                        dest_rect: None,
                    },
                );
                persistent_view
            } else {
                current
            }
        };

        // --- Pass 3: composite the filtered layer into the target surface ---
        // Inherited ancestor clip is applied here, after the chain: rounded
        // alpha mask → SDF clip_rect/radii; sharp clip_rect → scissor.
        {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let composite = resources.layer_filter_composite.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("layer filter composite not initialized".into())
            })?;
            let (clip_rect, clip_corner_radii) = match ancestor_alpha_mask.as_ref() {
                Some(m) => (
                    [
                        m.bounds[0] * scale - surface_ox,
                        m.bounds[1] * scale - surface_oy,
                        m.bounds[2] * scale,
                        m.bounds[3] * scale,
                    ],
                    [
                        m.corner_radii[0] * scale,
                        m.corner_radii[1] * scale,
                        m.corner_radii[2] * scale,
                        m.corner_radii[3] * scale,
                    ],
                ),
                None => ([0.0; 4], [0.0; 4]),
            };
            ensure_surface_cleared(encoder, surface.view(), pending_load);
            composite.encode_pooled(
                encoder,
                &queue,
                &device,
                &PremultCompositeParams {
                    source: &final_view,
                    target: surface.view(),
                    source_rect: [0.0, 0.0, 1.0, 1.0],
                    dest_rect: [
                        origin_x - surface_ox,
                        origin_y - surface_oy,
                        rtt_w as f32,
                        rtt_h as f32,
                    ],
                    viewport_size: [width as f32, height as f32],
                    opacity: filter_region.opacity,
                    clip_rect,
                    clip_corner_radii,
                    scissor_rect: effective_scissor,
                    clear: false,
                },
            );
        }

        Ok(())
    }

    /// Renders a prepared [`View::mask`](crate::View::mask) subtree into an
    /// offscreen target acquired from `resources.view_mask_pool` and returns
    /// its base [`wgpu::TextureView`].
    #[allow(clippy::too_many_arguments)]
    fn render_view_mask_rtt(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        pvm: &crate::compositor::clip_planning::PreparedViewMask,
        frame_uniforms: &SdfFrameUniforms,
        textures: Option<&crate::backend::textures::TextureManager>,
        needs_stencil: bool,
    ) -> Result<wgpu::TextureView, CompositorError> {
        let (mask_w, mask_h) = pvm.dims;
        let mask_scale = pvm.mask_scale;
        let target_idx = {
            let resources = self
                .resources
                .as_mut()
                .ok_or(CompositorError::NotInitialized)?;
            let pool = resources.view_mask_pool.as_mut().ok_or_else(|| {
                CompositorError::RenderFailed("view mask pool not initialized".into())
            })?;
            pool.release_active();
            pool.acquire(device, mask_w, mask_h, 1)
                .map_err(|e| CompositorError::RenderFailed(format!("a view mask target: {e}")))?
        };
        let mask_view = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            let pool = resources.view_mask_pool.as_ref().ok_or_else(|| {
                CompositorError::RenderFailed("view mask pool not available".into())
            })?;
            pool.get(target_idx).level_views[0].clone()
        };

        let mask_uniforms = frame_uniforms.for_rtt([mask_w as f32, mask_h as f32], [0.0, 0.0]);
        let mask_frame_bg = {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources
                .sdf_pipeline
                .create_frame_bind_group(device, &mask_uniforms, None)
        };
        let mask_surface = ClippedSurface::Layer {
            view: &mask_view,
            raw_view: None,
            width: mask_w,
            height: mask_h,
            origin: [0.0, 0.0],
            scissor: None,
        };
        let mask_stencil = if pvm.needs_stencil && needs_stencil {
            DepthStencilBuffer::new(
                device,
                mask_w,
                mask_h,
                DepthStencilMode::StencilOnly,
                Some("View Mask Stencil Buffer"),
            )
            .ok()
        } else {
            None
        };

        let mut cleared = false;
        for mg in &pvm.groups {
            if mg.content_count == 0 {
                continue;
            }
            if mg.stencil_count > 0 && needs_stencil {
                if let Some(ds) = mask_stencil.as_ref() {
                    if !cleared {
                        clear_to_transparent(encoder, &mask_view, "View Mask RTT Clear");
                        cleared = true;
                    }
                    let temp = ClippedGroupRange {
                        clip_rect: mg.clip_rect,
                        has_stencil: true,
                        has_alpha_mask: false,
                        alpha_mask: None,
                        filter: None,
                        stencil_start: mg.stencil_start,
                        stencil_count: mg.stencil_count,
                        strata: vec![crate::compositor::clip_planning::Stratum {
                            start: mg.content_start,
                            count: mg.content_count,
                            backdrop_regions: Vec::new(),
                            region_indices: Vec::new(),
                        }],
                        overlay_index: None,
                        screen_layer: None,
                        shared_element: false,
                        isolated_layer: None,
                        scroll_container_key: None,
                        z_band: 0,
                        #[cfg(feature = "text")]
                        min_z: 0.0,
                        #[cfg(feature = "text")]
                        filter_text: Vec::new(),
                        #[cfg(feature = "text")]
                        layer_text: Vec::new(),
                    };
                    self.render_stencil_clipped_group(
                        encoder,
                        mask_surface,
                        &temp,
                        &mask_uniforms,
                        &mask_frame_bg,
                        Some(ds),
                        false,
                        mask_scale,
                        textures,
                        None,
                    )?;
                }
            } else if let Some(ref am) = mg.alpha_mask {
                if (am.bounds[2] * mask_scale).ceil() >= 1.0
                    && (am.bounds[3] * mask_scale).ceil() >= 1.0
                {
                    if !cleared {
                        clear_to_transparent(encoder, &mask_view, "View Mask RTT Clear");
                        cleared = true;
                    }
                    let temp = [ClippedGroupRange {
                        clip_rect: mg.clip_rect,
                        has_stencil: false,
                        has_alpha_mask: true,
                        alpha_mask: Some(am.clone()),
                        filter: None,
                        stencil_start: 0,
                        stencil_count: 0,
                        strata: vec![crate::compositor::clip_planning::Stratum {
                            start: mg.content_start,
                            count: mg.content_count,
                            backdrop_regions: Vec::new(),
                            region_indices: Vec::new(),
                        }],
                        overlay_index: None,
                        screen_layer: None,
                        shared_element: false,
                        isolated_layer: None,
                        scroll_container_key: None,
                        z_band: 0,
                        #[cfg(feature = "text")]
                        min_z: 0.0,
                        #[cfg(feature = "text")]
                        filter_text: Vec::new(),
                        #[cfg(feature = "text")]
                        layer_text: Vec::new(),
                    }];
                    self.render_alpha_mask_group_standalone(
                        encoder,
                        mask_surface,
                        &temp,
                        0,
                        mask_scale,
                        frame_uniforms,
                        textures,
                        None,
                    )?;
                }
            } else {
                let load = if cleared {
                    wgpu::LoadOp::Load
                } else {
                    wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                };
                cleared = true;
                let resources = self
                    .resources
                    .as_mut()
                    .ok_or(CompositorError::NotInitialized)?;
                let ranges = [(mg.content_start, mg.content_count)];
                let draws = crate::compositor::blend_draw::draw_blended_quad_ranges(
                    resources,
                    device,
                    encoder,
                    crate::compositor::blend_draw::BlendDrawParams {
                        target: &mask_view,
                        target_size: (mask_w, mask_h),
                        target_opaque: false,
                        load_op: load,
                        scissor: None,
                        explicit_viewport: None,
                        stencil: None,
                        frame_uniforms: &mask_uniforms,
                        frame_bind_group: &mask_frame_bg,
                        buffer_slot: crate::compositor::blend_draw::QuadBufferSlot::Background,
                        instance_base: 0,
                        instances: &self.state.scaled_quad_buffer,
                        ranges: &ranges,
                        scale: mask_scale,
                        instances_are_physical: true,
                        textures,
                        fallback_texture: None,
                        pass_label: "View Mask RTT Pass",
                        profiler_label: "view_mask_rtt",
                        gpu_timestamps: None,
                    },
                )?;
                self.add_capture_render_target();
                self.record_capture_phase(
                    "view_mask_rtt",
                    draws,
                    mg.content_count,
                    (mask_w, mask_h),
                );
            }
        }

        #[cfg(feature = "text")]
        if !pvm.text_runs.is_empty() {
            if !cleared {
                clear_to_transparent(encoder, &mask_view, "View Mask RTT Clear");
                cleared = true;
            }
            self.draw_layer_glyph_runs(
                device,
                encoder,
                &mask_view,
                &pvm.text_runs,
                mask_w,
                mask_h,
                &mask_frame_bg,
                mask_stencil.as_ref(),
            )?;
        }

        if !cleared {
            clear_to_transparent(encoder, &mask_view, "View Mask RTT Clear");
        }

        Ok(mask_view)
    }
}
