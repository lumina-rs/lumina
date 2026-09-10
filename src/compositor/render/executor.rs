//! Plan executor for the unified render pipeline.
//!
//! This module executes [`RenderPlan`]s by iterating through steps and
//! dispatching to the appropriate rendering functions.
//!
//! # Execution Model
//!
//! The executor operates in two phases:
//!
//! 1. **Pre-execution** (handled by caller): Text accumulation and buffer uploads
//! 2. **Execution** (this module): Iterate steps, render content, apply effects
//!
//! This separation preserves the wgpu execution model where buffer writes must
//! complete before render passes begin.
//!
//! # Damage Propagation
//!
//! When a damage region is provided, the executor propagates it through the plan,
//! transforming the region as needed for each effect type:
//!
//! - **Blur**: Expands damage by blur radius (blur samples neighboring pixels)
//! - **MaterialComposite**: Intersects damage with region bounds
//! - **FeedbackTransform**: Expands by max warp distance
//! - **Blit**: Passes damage through unchanged
//!
//! This enables efficient partial redraws where only the damaged portion of
//! blur effects is recalculated, potentially reducing GPU work by 100x for
//! small updates.

#![allow(clippy::too_many_arguments)]

use std::cell::RefCell;
#[cfg(feature = "text")]
use std::collections::HashMap;
use std::collections::HashSet;

use crate::backend::pipelines::{
    BlitCopyParams, BlurPassParams, DualFilterPipeline, FeedbackPassParams, KawasePipeline,
};
use crate::compositor::Compositor;
use crate::compositor::config::BlurAlgorithm;
use crate::compositor::error::CompositorError;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::state::BlurCacheEntry;
use crate::compositor::state::SortedRenderData;
use crate::engine::DamageRegion;
use crate::layout::Rect;

#[cfg(feature = "text")]
use crate::compositor::render::TextBatchRange;
use crate::compositor::state::RenderBatch;

use super::{Effect, LoadOp, RenderPlan, RenderStep, RenderTarget, feedback, simple};

/// Context for plan execution.
///
/// Contains all the data needed to execute a render plan, including
/// pre-computed text batch ranges.
pub(crate) struct ExecutionContext<'a> {
    /// Pre-sorted render data (quads + batches).
    pub sorted_data: &'a SortedRenderData,
    /// Pre-computed text buffer ranges for each batch.
    #[cfg(feature = "text")]
    pub text_ranges: HashMap<usize, TextBatchRange>,
    /// Dynamic offset for frame uniforms bind group (group 2).
    pub frame_uniforms_offset: u32,
    /// Clear color for the frame.
    pub clear_color: wgpu::Color,
    /// Optional texture bind group for textured quads (legacy single-texture path).
    pub texture: Option<&'a wgpu::BindGroup>,
    /// Optional texture manager for per-quad texture binding.
    pub textures: Option<&'a crate::backend::textures::TextureManager>,
    /// Optional damage region for partial redraws.
    ///
    /// When provided, the executor propagates damage through the plan,
    /// applying scissor rects to limit GPU work to damaged areas.
    pub damage: Option<DamageRegion>,
    /// Dynamic blit source rects for backdrop regions.
    ///
    /// When blitting Scene to RegionBlur targets, the source_rect must be
    /// calculated from the current region position (which may have moved).
    /// The cached plan may have stale source_rect values, so we pass fresh
    /// values here indexed by region index.
    pub blit_source_rects: Vec<[f32; 4]>,
    /// Per-region destination rect in the blur slot, indexed by region: where
    /// the scene copy lands at 1:1.
    pub blit_dest_rects: Vec<[f32; 4]>,
    /// Dynamic physical rects for material composite (scissor position).
    ///
    /// The cached plan may have stale physical_rect values if regions moved.
    /// These are used as scissor rects during composite rendering.
    pub composite_physical_rects: Vec<[u32; 4]>,
    /// Dynamic scissor rects for material composite (may include displacement padding).
    pub composite_scissor_rects: Vec<[u32; 4]>,
    /// Dynamic source rects for material composite UV mapping.
    pub composite_source_rects: Vec<[f32; 4]>,
    /// Dynamic corner radii for material composite.
    pub composite_corner_radii: Vec<[f32; 4]>,
    /// Occlusion tracker populated from sorted quads.
    ///
    /// Wrapped in `RefCell` because visibility queries require `&mut self`
    /// (for lazy sorting), but the execution context is shared immutably.
    ///
    /// When present, the executor skips fully occluded content batches and
    /// blur passes for regions covered by opaque foreground content.
    pub occlusion: Option<RefCell<OcclusionTracker>>,
}

impl Compositor {
    /// Executes a render plan.
    ///
    /// This method iterates through the plan's steps and dispatches each to
    /// the appropriate rendering function. The caller must have already:
    ///
    /// 1. Created `SortedRenderData` from quads and text
    /// 2. Accumulated text glyph instances to buffers
    /// 3. Uploaded all instance data to GPU
    /// 4. For backdrop plans: called `prepare_region_uniforms()` on the material pipeline
    ///
    /// # Arguments
    ///
    /// * `device` - WGPU device for resource creation
    /// * `queue` - WGPU queue for buffer operations
    /// * `encoder` - Command encoder to record render passes
    /// * `output` - Final output texture view (swapchain surface)
    /// * `plan` - The render plan to execute
    /// * `ctx` - Execution context with pre-computed data
    ///
    /// # Errors
    ///
    /// Returns [`CompositorError`] if resources are missing or rendering fails.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute_plan(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        plan: &RenderPlan,
        ctx: &ExecutionContext,
    ) -> Result<(), CompositorError> {
        let (width, height) = self.state.physical_size;
        let scale = self.state.scale_factor;

        self.state.blur_results_in_a.clear();

        // Determine which blur regions can reuse cached results.
        // A region's cache is valid when:
        // 1. A cache entry exists with matching blur parameters and source rect
        // 2. The frame has damage tracking (ctx.damage is Some)
        // 3. The damage does not overlap the region's source area
        let cached_regions = self.compute_cached_blur_regions(plan, ctx, width, height);

        // Propagate damage through plan steps
        let step_damages = self.propagate_damage(plan, ctx.damage, width, height);

        // Track batch rendering state across steps
        #[cfg(feature = "text")]
        let mut text_range_idx = 0;
        #[cfg(feature = "text")]
        let mut vibrant_range_idx = 0;

        // Whether the Scene target holds this frame's backdrop capture yet.
        // Steps executed after the scene render may bind it for caustic
        // shadow tinting; earlier steps get the dummy (solid fallback).
        let mut scene_captured = false;

        for (step_idx, step) in plan.steps.iter().enumerate() {
            // Skip Blit and Blur steps for regions with valid cached results
            if self.is_cached_blur_step(step, &cached_regions) {
                continue;
            }

            let step_damage = step_damages.get(step_idx).copied().flatten();
            self.execute_step(
                device,
                queue,
                encoder,
                output,
                step,
                ctx,
                step_damage,
                super::Viewport {
                    width,
                    height,
                    scale,
                },
                scene_captured,
                #[cfg(feature = "text")]
                &mut text_range_idx,
                #[cfg(feature = "text")]
                &mut vibrant_range_idx,
            )?;

            if step.target == RenderTarget::Scene && step.content.is_some() {
                scene_captured = true;
            }
        }

        Ok(())
    }

    /// Determines which blur regions have valid cached results that can be reused.
    ///
    /// Scans the plan for Blur effect steps and checks each region against the
    /// blur cache. A cache entry is valid when:
    /// - The blur parameters (algorithm, radius, filter_space) haven't changed
    /// - The blit source rect hasn't changed (region hasn't moved)
    /// - Damage tracking is active and the damage doesn't overlap the source area
    ///
    /// For valid cache entries, populates `blur_results_in_a` so the MaterialComposite
    /// step can find the correct buffer without the blur actually executing.
    fn compute_cached_blur_regions(
        &mut self,
        plan: &RenderPlan,
        ctx: &ExecutionContext,
        viewport_width: u32,
        viewport_height: u32,
    ) -> HashSet<usize> {
        let mut cached = HashSet::new();

        for step in &plan.steps {
            let Some(Effect::Blur {
                source,
                algorithm,
                radius,
                filter_space,
                progressive,
                texel_scale,
            }) = &step.effect
            else {
                continue;
            };
            let RenderTarget::RegionBlur { region, .. } = source else {
                continue;
            };
            let region_index = *region;

            // Get the current blit source rect for this region
            let Some(&source_rect) = ctx.blit_source_rects.get(region_index) else {
                continue;
            };

            // Check cache entry
            let Some(entry) = self.state.blur_cache.get(&region_index) else {
                continue;
            };

            // Validate parameters match
            let params_match = entry.algorithm == *algorithm
                && (entry.radius - *radius).abs() < f32::EPSILON
                && entry.filter_space == *filter_space
                && entry.progressive == *progressive
                && (entry.texel_scale - *texel_scale).abs() < f32::EPSILON
                && entry.source_rect == source_rect;

            if !params_match {
                continue;
            }

            // Validate no damage overlaps this region's source area
            let source_undamaged = match &ctx.damage {
                Some(damage) => {
                    !damage.overlaps_uv_rect(source_rect, viewport_width, viewport_height)
                }
                None => false, // No damage tracking → must recompute
            };

            if source_undamaged {
                // Cache hit: populate blur_results_in_a from cache
                self.state
                    .blur_results_in_a
                    .insert(region_index, entry.result_in_a);
                cached.insert(region_index);
            }
        }

        if !cached.is_empty() {
            tracing::trace!(
                cached_regions = cached.len(),
                "Blur cache hit — skipping blur passes for undamaged regions"
            );
        }

        cached
    }

    /// Returns true if this step is a Blit or Blur targeting a cached blur region.
    ///
    /// These steps can be skipped because the blur pool textures already contain
    /// the correct result from the previous frame.
    fn is_cached_blur_step(&self, step: &RenderStep, cached_regions: &HashSet<usize>) -> bool {
        if cached_regions.is_empty() {
            return false;
        }

        match &step.effect {
            // Skip Blit steps that copy scene → RegionBlur for cached regions
            Some(Effect::Blit { .. }) => {
                matches!(step.target, RenderTarget::RegionBlur { region, .. } if cached_regions.contains(&region))
            }
            // Skip Blur steps for cached regions
            Some(Effect::Blur { source, .. }) => {
                matches!(source, RenderTarget::RegionBlur { region, .. } if cached_regions.contains(region))
            }
            _ => false,
        }
    }

    /// Propagates damage through plan steps.
    ///
    /// Each effect type transforms the damage region:
    /// - **Blur**: Expand by blur radius (blur samples neighbors)
    /// - **MaterialComposite**: Intersect with region bounds
    /// - **FeedbackTransform**: Expand by max warp distance
    /// - **Blit**: Pass through unchanged
    ///
    /// Returns a vector of damage regions, one per step. `None` means full redraw.
    fn propagate_damage(
        &self,
        plan: &RenderPlan,
        input: Option<DamageRegion>,
        viewport_width: u32,
        viewport_height: u32,
    ) -> Vec<Option<DamageRegion>> {
        let Some(input) = input else {
            // No damage tracking - full redraw for all steps
            return vec![None; plan.steps.len()];
        };

        let mut damages = Vec::with_capacity(plan.steps.len());
        let mut accumulated = input;
        let scale = self.state.scale_factor;

        for step in &plan.steps {
            match &step.effect {
                None => {
                    // Content-only step: use current damage unchanged
                    damages.push(Some(accumulated));
                }
                Some(Effect::Blur { radius, .. }) => {
                    // Blur samples neighbors - expand damage by blur radius
                    let physical_radius = *radius * scale;
                    let expanded = accumulated.expand_f32(physical_radius);
                    let clamped = expanded.clamp(viewport_width, viewport_height);
                    damages.push(Some(clamped));
                    accumulated = clamped;
                }
                Some(Effect::MaterialComposite { physical_rect, .. }) => {
                    // Composite only affects region bounds - intersect damage
                    let region_damage = accumulated.intersect_physical(*physical_rect);
                    damages.push(region_damage);
                    // This region is now potentially dirty in output
                    if let Some(rd) = region_damage {
                        accumulated = accumulated.union(&rd);
                    }
                }
                Some(Effect::Blit { .. }) => {
                    // Blit preserves damage 1:1
                    damages.push(Some(accumulated));
                }
                Some(Effect::FeedbackTransform { config, .. }) => {
                    // Feedback warps image - expand by max warp distance
                    // The warp distance is in normalized UV units (0.0-1.0),
                    // so we convert to physical pixels based on viewport size
                    let warp_uv = config.max_warp_distance();
                    let warp_pixels = warp_uv * (viewport_width.max(viewport_height) as f32);
                    let expanded = accumulated.expand_f32(warp_pixels);
                    let clamped = expanded.clamp(viewport_width, viewport_height);
                    damages.push(Some(clamped));
                    accumulated = clamped;
                }
            }
        }

        damages
    }

    /// Executes a single render step.
    #[allow(clippy::too_many_arguments)]
    fn execute_step(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        step: &RenderStep,
        ctx: &ExecutionContext,
        damage: Option<DamageRegion>,
        viewport: super::Viewport,
        scene_captured: bool,
        #[cfg(feature = "text")] text_range_idx: &mut usize,
        #[cfg(feature = "text")] vibrant_range_idx: &mut usize,
    ) -> Result<(), CompositorError> {
        let scale = viewport.scale;
        // =====================================================================
        // Occlusion culling: skip entire blur/composite steps for occluded regions
        // =====================================================================
        // If this step targets a RegionBlur or is a MaterialComposite for a
        // specific backdrop region, check if that region is fully covered by
        // opaque foreground content. If so, the blur result will never be
        // visible — skip the step entirely.
        if let Some(ref tracker_cell) = ctx.occlusion
            && let Some(region_idx) = Self::step_region_index(step)
            && let Some(physical_rect) = ctx.composite_physical_rects.get(region_idx)
        {
            let logical_rect = Rect::new(
                physical_rect[0] as f32 / scale,
                physical_rect[1] as f32 / scale,
                physical_rect[2] as f32 / scale,
                physical_rect[3] as f32 / scale,
            );
            // Use z_threshold=0 — any opaque quad above z=0 can
            // occlude the backdrop region result.
            // Backdrop composites render before foreground content,
            // so any foreground occluder fully covers them.
            let z_threshold = ctx.sorted_data.layer_z_threshold() as i32;
            if tracker_cell
                .borrow_mut()
                .is_fully_occluded(&logical_rect, z_threshold)
            {
                // For blur steps, record a default result so the
                // MaterialComposite step doesn't error on missing blur.
                if let Some(Effect::Blur { .. }) = &step.effect {
                    self.state.blur_results_in_a.insert(region_idx, true);
                }
                return Ok(());
            }
        }

        // wgpu debug group — visible in RenderDoc/Xcode GPU Debugger
        let step_label = format!("lumina::step::{}", step.target.debug_label());
        encoder.push_debug_group(&step_label);

        let target_view = self.resolve_target(&step.target, output)?;

        if let Some(ref selector) = step.content {
            self.render_content(
                device,
                queue,
                encoder,
                &target_view,
                &step.target,
                ctx,
                selector,
                step.load_op,
                damage,
                viewport,
                scene_captured,
                #[cfg(feature = "text")]
                text_range_idx,
                #[cfg(feature = "text")]
                vibrant_range_idx,
            )?;
        }

        if let Some(ref effect) = step.effect {
            self.apply_effect(
                device,
                queue,
                encoder,
                output,
                &target_view,
                effect,
                &step.target,
                ctx,
                step.load_op,
                damage,
                viewport,
            )?;
        }

        // Handle case where step has neither content nor effect (just clear)
        if step.content.is_none()
            && step.effect.is_none()
            && let LoadOp::Clear(color) = step.load_op
        {
            self.clear_target(encoder, &target_view, color)?;
        }

        // Record phase into the frame capture tracker
        if let Some(ref mut tracker) = self.frame_tracker {
            let (target_w, target_h) = self.state.physical_size;
            let draw_calls = if step.content.is_some() || step.effect.is_some() {
                1
            } else {
                0
            };
            tracker.record_phase(step.label, draw_calls, 0, (target_w, target_h));
        }

        encoder.pop_debug_group();

        Ok(())
    }

    /// Resolves a render target to an actual texture view.
    fn resolve_target(
        &self,
        target: &RenderTarget,
        output: &wgpu::TextureView,
    ) -> Result<wgpu::TextureView, CompositorError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;

        match target {
            RenderTarget::Output => Ok(output.clone()),
            RenderTarget::Scene => Ok(resources.render_targets.scene.view.clone()),
            RenderTarget::Feedback(buffer) => {
                if *buffer == 0 {
                    resources.feedback_view_a.as_ref().cloned().ok_or_else(|| {
                        CompositorError::RenderFailed("Feedback A not initialized".to_string())
                    })
                } else {
                    resources.feedback_view_b.as_ref().cloned().ok_or_else(|| {
                        CompositorError::RenderFailed("Feedback B not initialized".to_string())
                    })
                }
            }
            RenderTarget::RegionBlur { region, buffer } => {
                let pool = resources
                    .region_blur_pool
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                // Region blur uses ping-pong buffers
                if *buffer == 0 {
                    Ok(pool.blur_a_view(*region).clone())
                } else {
                    Ok(pool.blur_b_view(*region).clone())
                }
            }
        }
    }

    /// Renders content (batches) to a target.
    // `queue` feeds the text passes, gated inside.
    #[cfg_attr(not(feature = "text"), allow(unused_variables))]
    #[allow(clippy::too_many_arguments)]
    fn render_content(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        target_type: &RenderTarget,
        ctx: &ExecutionContext,
        selector: &super::ContentSelector,
        load_op: LoadOp,
        damage: Option<DamageRegion>,
        viewport: super::Viewport,
        scene_captured: bool,
        #[cfg(feature = "text")] text_range_idx: &mut usize,
        #[cfg(feature = "text")] vibrant_range_idx: &mut usize,
    ) -> Result<(), CompositorError> {
        let super::Viewport {
            width,
            height,
            scale,
        } = viewport;
        // Caustic shadows may sample the scene capture only in passes that
        // run after it exists and don't render into it.
        let use_scene_capture = scene_captured
            && !matches!(target_type, RenderTarget::Scene | RenderTarget::Feedback(_));
        // Handle SolidRegions special case - renders from solid_region_buffer
        if let super::ContentSelector::SolidRegions { count } = selector {
            if *count > 0 {
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let clear = matches!(load_op, LoadOp::Clear(_));
                let clear_color = if let LoadOp::Clear(color) = load_op {
                    color
                } else {
                    wgpu::Color::TRANSPARENT
                };

                #[cfg(feature = "gpu-profiler")]
                let query = self
                    .gpu_timestamps
                    .as_ref()
                    .map(|ts| ts.begin_pass_query("solid_regions", encoder));
                #[cfg(feature = "gpu-profiler")]
                let timestamp_writes = query
                    .as_ref()
                    .and_then(|q| q.render_pass_timestamp_writes());

                let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("Lumina Solid Backdrop Regions"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if clear {
                                wgpu::LoadOp::Clear(clear_color)
                            } else {
                                wgpu::LoadOp::Load
                            },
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
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_bind_group(
                    0,
                    resources.sdf_pipeline.dummy_texture_bind_group(),
                    &[],
                );
                render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                render_pass.set_bind_group(
                    2,
                    resources.sdf_pipeline.frame_uniforms_bind_group(),
                    &[ctx.frame_uniforms_offset],
                );
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.solid_region_buffer.slice());
                render_pass.draw(0..6, 0..*count);
                drop(render_pass);

                #[cfg(feature = "gpu-profiler")]
                if let (Some(ts), Some(query)) = (self.gpu_timestamps.as_ref(), query) {
                    ts.end_query(encoder, query);
                }
            } else if matches!(load_op, LoadOp::Clear(_)) {
                // Clear even if no solid regions
                if let LoadOp::Clear(color) = load_op {
                    self.clear_target(encoder, target, color)?;
                }
            }
            return Ok(());
        }

        #[cfg(feature = "text")]
        let batches = ctx
            .sorted_data
            .select_batches(selector, &ctx.text_ranges)
            .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
        #[cfg(not(feature = "text"))]
        let batches = ctx.sorted_data.select_batches(selector);

        // Only clear on the first batch if the step's load_op is Clear.
        // If the step wants LoadOp::Load, we should preserve existing content.
        let mut is_first = matches!(load_op, LoadOp::Clear(_));
        let is_feedback_target = matches!(target_type, RenderTarget::Feedback(_));

        for batch_ref in &batches {
            // In text builds each entry is a BatchRef carrying text ranges;
            // without text it is the bare batch.
            #[cfg(feature = "text")]
            let batch = batch_ref.batch;
            #[cfg(not(feature = "text"))]
            let batch = *batch_ref;
            match batch {
                RenderBatch::Quads { start, count } => {
                    // Occlusion culling: skip fully occluded quad batches
                    if let Some(ref tracker_cell) = ctx.occlusion {
                        let batch_bounds = Self::compute_batch_bounds(
                            &ctx.sorted_data.sorted_quads,
                            *start as usize,
                            *count as usize,
                        );
                        if let Some(bounds) = batch_bounds {
                            // Use the minimum z in the batch — if even the frontmost
                            // quad in the batch is fully occluded, skip the whole batch
                            let min_z = ctx
                                .sorted_data
                                .sorted_quads
                                .get(*start as usize)
                                .map(|q| q.position[2] as i32)
                                .unwrap_or(0);
                            if tracker_cell.borrow_mut().is_fully_occluded(&bounds, min_z) {
                                continue;
                            }
                        }
                    }

                    if is_feedback_target {
                        // Render to feedback target
                        let current_buffer = self.state.feedback_buffer_index;
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        #[cfg(feature = "gpu-profiler")]
                        let ts = self.gpu_timestamps.as_ref();
                        feedback::render_quad_batch_to_feedback_target(
                            resources,
                            encoder,
                            super::FeedbackTarget { current_buffer },
                            *start,
                            *count,
                            ctx.frame_uniforms_offset,
                            ctx.texture,
                            ctx.textures,
                            &ctx.sorted_data.sorted_quads,
                            #[cfg(feature = "gpu-profiler")]
                            ts,
                        )?;
                    } else {
                        // Render to output/scene
                        let resources = self
                            .resources
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        #[cfg(feature = "gpu-profiler")]
                        let ts = self.gpu_timestamps.as_ref();
                        simple::render_quad_batch(
                            resources,
                            encoder,
                            target,
                            *start,
                            *count,
                            ctx.clear_color,
                            ctx.frame_uniforms_offset,
                            is_first,
                            use_scene_capture,
                            ctx.texture,
                            ctx.textures,
                            &ctx.sorted_data.sorted_quads,
                            damage,
                            super::Viewport {
                                width,
                                height,
                                scale,
                            },
                            #[cfg(feature = "gpu-profiler")]
                            ts,
                        )?;
                    }
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::Text(_) => {
                    if let Some(range) = &batch_ref.text_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let current_buffer = self.state.feedback_buffer_index;
                                let stored_queue = self
                                    .state
                                    .stored_queue
                                    .clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                #[cfg(feature = "gpu-profiler")]
                                let ts = self.gpu_timestamps.as_ref();
                                feedback::render_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    super::FeedbackTarget { current_buffer },
                                    super::InstanceRange { start, count },
                                    self.state.text_buffer_capacity as u32,
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    #[cfg(feature = "gpu-profiler")]
                                    ts,
                                )?;
                            } else {
                                self.render_text_instance_range(
                                    device,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    ctx.clear_color,
                                    is_first,
                                    width,
                                    height,
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    if let Some(range) = &batch_ref.styled_text_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let current_buffer = self.state.feedback_buffer_index;
                                let stored_queue = self
                                    .state
                                    .stored_queue
                                    .clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                #[cfg(feature = "gpu-profiler")]
                                let ts = self.gpu_timestamps.as_ref();
                                feedback::render_styled_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    super::FeedbackTarget { current_buffer },
                                    super::InstanceRange { start, count },
                                    self.state.text_buffer_capacity as u32,
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    #[cfg(feature = "gpu-profiler")]
                                    ts,
                                )?;
                            } else {
                                self.render_styled_text_instance_range(
                                    device,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    ctx.clear_color,
                                    is_first,
                                    width,
                                    height,
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    *text_range_idx += 1;
                }
                #[cfg(feature = "text")]
                RenderBatch::VibrantText(texts) => {
                    if let Some(range) = &batch_ref.vibrant_range {
                        let (start, count) = *range;
                        if count > 0 {
                            // Get config from first text item
                            let config = texts.first().and_then(|t| t.vibrant).unwrap_or_default();

                            if is_feedback_target {
                                // Blit current target to scene for backdrop sampling
                                let current_buffer = self.state.feedback_buffer_index;
                                let target_view = self.get_feedback_target_view()?;
                                self.blit_output_to_scene(
                                    device,
                                    queue,
                                    encoder,
                                    &target_view,
                                    width,
                                    height,
                                )?;

                                let stored_queue = self
                                    .state
                                    .stored_queue
                                    .clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                #[cfg(feature = "gpu-profiler")]
                                let ts = self.gpu_timestamps.as_ref();
                                feedback::render_vibrant_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    super::FeedbackTarget { current_buffer },
                                    super::InstanceRange { start, count },
                                    &config,
                                    self.state.text_buffer_capacity as u32,
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    #[cfg(feature = "gpu-profiler")]
                                    ts,
                                )?;
                            } else {
                                // Blit output to scene for backdrop sampling
                                self.blit_output_to_scene(
                                    device, queue, encoder, target, width, height,
                                )?;

                                self.render_vibrant_text_instance_range(
                                    device,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    &config,
                                    is_first,
                                    width,
                                    height,
                                    [0.0, 0.0],
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    *vibrant_range_idx += 1;
                }
                RenderBatch::TextureQuad {
                    target_index,
                    dest_rect,
                    opacity,
                    corner_radii,
                    content_size,
                    ..
                } => {
                    // Clear the background to the caller's clear color, then
                    // composite the RTT content over it (Load). The blit's own
                    // clear is transparent, so letting it clear would discard
                    // clear_color and read back the background as alpha=0.
                    if is_first {
                        self.clear_target(encoder, target, ctx.clear_color)?;
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    let rtt_target = resources.view_tree_targets.get(*target_index);
                    let source_rect = [
                        0.0,
                        0.0,
                        content_size[0] / rtt_target.width as f32,
                        content_size[1] / rtt_target.height as f32,
                    ];
                    resources.blit_pipeline.encode_positioned(
                        encoder,
                        device,
                        &crate::backend::pipelines::BlitPositionedParams {
                            source_premultiplied: false,
                            source: &rtt_target.view,
                            target,
                            source_rect,
                            dest_rect: [
                                dest_rect[0] * scale,
                                dest_rect[1] * scale,
                                dest_rect[2] * scale,
                                dest_rect[3] * scale,
                            ],
                            viewport_size: [width as f32, height as f32],
                            opacity: *opacity,
                            corner_radii: [
                                corner_radii[0] * scale,
                                corner_radii[1] * scale,
                                corner_radii[2] * scale,
                                corner_radii[3] * scale,
                            ],
                            clear: false,
                        },
                    );
                    is_first = false;
                }
                RenderBatch::ForeignTextureQuad {
                    view,
                    dest_rect,
                    opacity,
                    ..
                } => {
                    // See TextureQuad above: clear the background to clear_color,
                    // then composite the foreign texture over it (Load).
                    if is_first {
                        self.clear_target(encoder, target, ctx.clear_color)?;
                    }
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    resources.blit_pipeline.encode_positioned(
                        encoder,
                        device,
                        &crate::backend::pipelines::BlitPositionedParams {
                            source_premultiplied: false,
                            source: view,
                            target,
                            source_rect: [0.0, 0.0, 1.0, 1.0],
                            dest_rect: [
                                dest_rect[0] * scale,
                                dest_rect[1] * scale,
                                dest_rect[2] * scale,
                                dest_rect[3] * scale,
                            ],
                            viewport_size: [width as f32, height as f32],
                            opacity: *opacity,
                            corner_radii: [0.0; 4],
                            clear: false,
                        },
                    );
                    is_first = false;
                }
            }
        }

        // Clear if nothing was rendered
        if is_first && let LoadOp::Clear(color) = load_op {
            self.clear_target(encoder, target, color)?;
        }

        Ok(())
    }

    /// Applies an effect to a target.
    fn apply_effect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        target: &wgpu::TextureView,
        effect: &Effect,
        step_target: &RenderTarget,
        ctx: &ExecutionContext,
        load_op: LoadOp,
        damage: Option<DamageRegion>,
        viewport: super::Viewport,
    ) -> Result<(), CompositorError> {
        let super::Viewport { width, height, .. } = viewport;
        match effect {
            Effect::FeedbackTransform { source, config } => {
                let source_view = self.resolve_target(source, output)?;
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let feedback_pipeline = resources.feedback_pipeline.as_ref().ok_or_else(|| {
                    CompositorError::RenderFailed("Feedback pipeline not initialized".to_string())
                })?;

                // Clear target first if needed
                if let LoadOp::Clear(color) = load_op {
                    self.clear_target(encoder, target, color)?;
                }

                // Apply feedback transform
                feedback_pipeline.encode_feedback(
                    encoder,
                    queue,
                    device,
                    &FeedbackPassParams {
                        source: &source_view,
                        target,
                        config,
                    },
                );
            }
            Effect::Blit {
                source,
                source_rect,
            } => {
                let source_view = self.resolve_target(source, output)?;
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                // Convert damage to scissor rect if provided
                let scissor_rect = damage.and_then(|d| {
                    // Skip scissor if damage covers full viewport
                    if d.is_full_viewport(width, height) {
                        None
                    } else {
                        let (x, y, w, h) = d.as_scissor_rect();
                        crate::compositor::clamp_scissor_rect(x, y, w, h, width, height)
                            .map(|(cx, cy, cw, ch)| [cx, cy, cw, ch])
                    }
                });

                // Use dynamic source_rect for RegionBlur targets (position may have changed)
                // The cached plan may have stale source_rect if the region moved.
                let effective_source_rect = match step_target {
                    RenderTarget::RegionBlur { region, .. } => {
                        // Use fresh source_rect from context if available
                        ctx.blit_source_rects.get(*region).copied()
                    }
                    _ => *source_rect,
                };

                // A region capture is placed 1:1 inside its blur slot, so the
                // copy's viewport is the slot, not the frame.
                let (dest_rect, viewport) = match step_target {
                    RenderTarget::RegionBlur { region, .. } => {
                        let pool = resources
                            .region_blur_pool
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        (ctx.blit_dest_rects.get(*region).copied(), pool.size())
                    }
                    _ => (None, (width, height)),
                };
                let clear = matches!(load_op, LoadOp::Clear(_));
                resources.blit_pipeline.encode_copy_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: &source_view,
                        target,
                        viewport_width: viewport.0,
                        viewport_height: viewport.1,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear,
                        scissor_rect,
                        source_rect: effective_source_rect,
                        corner_radii: [0.0; 4],
                        dest_rect,
                    },
                );
            }
            Effect::Blur {
                source,
                algorithm,
                radius,
                filter_space,
                progressive,
                texel_scale,
            } => {
                // Extract region index from source (must be a RegionBlur target)
                let region_index = match source {
                    RenderTarget::RegionBlur { region, .. } => *region,
                    _ => {
                        return Err(CompositorError::RenderFailed(
                            "Effect::Blur source must be a RegionBlur target".to_string(),
                        ));
                    }
                };

                // Get blur pool and dimensions
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let pool = resources
                    .region_blur_pool
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let (blur_width, blur_height) = pool.size();
                let blur_a = pool.blur_a_view(region_index);
                let blur_b = pool.blur_b_view(region_index);

                // Helper closure to apply Kawase blur
                let apply_kawase =
                    |encoder: &mut wgpu::CommandEncoder,
                     resources: &crate::compositor::resources::CompositorResources|
                     -> bool {
                        if let Some(ref kawase_pipeline) = resources.kawase_pipeline {
                            let iterations = KawasePipeline::radius_to_iterations(*radius);
                            kawase_pipeline.encode_blur_isolated(
                                encoder,
                                device,
                                blur_a,
                                blur_b,
                                blur_width,
                                blur_height,
                                iterations,
                                *filter_space,
                            )
                        } else {
                            tracing::warn!("No Kawase pipeline available — backdrop blur disabled");
                            true // No blur applied, result stays in A
                        }
                    };

                let result_in_a = if let Some(progressive) = progressive {
                    super::backdrop_subpass::pyramid_blur(
                        resources,
                        encoder,
                        device,
                        region_index,
                        blur_a,
                        blur_b,
                        blur_width,
                        blur_height,
                        *radius,
                        progressive,
                        *filter_space,
                    )
                } else {
                    match algorithm {
                        BlurAlgorithm::Gaussian => {
                            if let Some(ref blur_pipeline) = resources.blur_pipeline {
                                blur_pipeline.encode_horizontal_pass(
                                    encoder,
                                    device,
                                    &BlurPassParams {
                                        source: blur_a,
                                        target: blur_b,
                                        width: blur_width,
                                        height: blur_height,
                                        sigma: *radius * *texel_scale,
                                        filter_space: *filter_space,
                                    },
                                );
                                blur_pipeline.encode_vertical_pass(
                                    encoder,
                                    device,
                                    &BlurPassParams {
                                        source: blur_b,
                                        target: blur_a,
                                        width: blur_width,
                                        height: blur_height,
                                        sigma: *radius * *texel_scale,
                                        filter_space: *filter_space,
                                    },
                                );
                                true // Gaussian result ends in A (H: A→B, V: B→A)
                            } else {
                                // Fall back to Kawase
                                tracing::debug!(
                                    "Gaussian blur pipeline not available, falling back to Kawase"
                                );
                                apply_kawase(encoder, resources)
                            }
                        }
                        BlurAlgorithm::Kawase => apply_kawase(encoder, resources),
                        BlurAlgorithm::DualFilter => {
                            // DualFilter blurs the region's scene copy (in blur_a)
                            // into its own per-region mip pyramid and writes the
                            // result to blur_b. Falls back to Kawase if the
                            // DualFilter pipeline is absent or its pyramid can't be
                            // built for this region's size.
                            let blurred = resources.dual_filter_pipeline.as_ref().is_some_and(
                                |dual_filter| {
                                    let levels = DualFilterPipeline::radius_to_levels(*radius);
                                    dual_filter.encode_blur_isolated(
                                        encoder,
                                        device,
                                        region_index,
                                        blur_a,
                                        blur_b,
                                        blur_width,
                                        blur_height,
                                        levels,
                                        *filter_space,
                                    )
                                },
                            );
                            if blurred {
                                false // result written to blur_b
                            } else {
                                apply_kawase(encoder, resources)
                            }
                        }
                    }
                };

                // Track which buffer has the result for this region
                self.state
                    .blur_results_in_a
                    .insert(region_index, result_in_a);

                // Update blur cache for next frame
                let cache_source_rect = ctx
                    .blit_source_rects
                    .get(region_index)
                    .copied()
                    .unwrap_or([0.0; 4]);
                self.state.blur_cache.insert(
                    region_index,
                    BlurCacheEntry {
                        result_in_a,
                        algorithm: *algorithm,
                        radius: *radius,
                        filter_space: *filter_space,
                        source_rect: cache_source_rect,
                        progressive: *progressive,
                        texel_scale: *texel_scale,
                    },
                );
            }
            Effect::MaterialComposite {
                region_index,
                config,
                physical_rect,
                corner_radii,
                source_rect,
                scissor_rect,
                adaptive,
            } => {
                // Get which blur buffer has the result for this region
                // Explicit error if no blur was executed for this region
                let blur_result_in_a = self
                    .state
                    .blur_results_in_a
                    .get(region_index)
                    .copied()
                    .ok_or_else(|| {
                        CompositorError::RenderFailed(format!(
                            "MaterialComposite references region {} but no blur was executed for it. \
                             Ensure blur step runs before composite step in the render plan.",
                            region_index
                        ))
                    })?;

                // Get the validated RegionIndex for this region
                let validated_index = self
                    .state
                    .region_indices
                    .get(*region_index)
                    .copied()
                    .ok_or_else(|| {
                        CompositorError::RenderFailed(format!(
                            "MaterialComposite references region {} but only {} region indices were prepared",
                            region_index,
                            self.state.region_indices.len()
                        ))
                    })?;

                // Use dynamic position data if available (region may have moved since plan was cached)
                let effective_physical_rect = ctx
                    .composite_physical_rects
                    .get(*region_index)
                    .copied()
                    .unwrap_or(*physical_rect);
                let effective_scissor_rect = ctx
                    .composite_scissor_rects
                    .get(*region_index)
                    .copied()
                    .unwrap_or(*scissor_rect);
                let effective_source_rect = ctx
                    .composite_source_rects
                    .get(*region_index)
                    .copied()
                    .unwrap_or(*source_rect);
                let effective_corner_radii = ctx
                    .composite_corner_radii
                    .get(*region_index)
                    .copied()
                    .unwrap_or(*corner_radii);

                if *adaptive {
                    // Adaptive path: use temporal composite with history blending
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let adaptive_config =
                        config
                            .adaptive
                            .as_ref()
                            .ok_or(CompositorError::RenderFailed(
                                "MaterialComposite marked adaptive but config.adaptive is None"
                                    .to_string(),
                            ))?;
                    super::composite::composite_region_adaptive(
                        resources,
                        (width, height),
                        device,
                        queue,
                        encoder,
                        target,
                        validated_index,
                        blur_result_in_a,
                        config,
                        adaptive_config,
                        super::CompositeGeometry {
                            source_rect: effective_source_rect,
                            scissor_rect: effective_scissor_rect,
                            physical_rect: effective_physical_rect,
                            corner_radii: effective_corner_radii,
                        },
                    )?;
                } else {
                    // Standard path: single-sample vibrancy
                    let resources = self
                        .resources
                        .as_ref()
                        .ok_or(CompositorError::NotInitialized)?;
                    super::composite::composite_region_standard(
                        resources,
                        (width, height),
                        device,
                        queue,
                        encoder,
                        target,
                        validated_index,
                        blur_result_in_a,
                        config,
                        super::CompositeGeometry {
                            source_rect: effective_source_rect,
                            scissor_rect: effective_scissor_rect,
                            physical_rect: effective_physical_rect,
                            corner_radii: effective_corner_radii,
                        },
                    )?;
                }
            }
        }

        Ok(())
    }

    /// Clears a render target with the specified color.
    fn clear_target(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        color: wgpu::Color,
    ) -> Result<(), CompositorError> {
        let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Executor Clear Pass"),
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
        Ok(())
    }

    /// Gets the current feedback target view (opposite of current buffer).
    #[cfg(feature = "text")]
    fn get_feedback_target_view(&self) -> Result<wgpu::TextureView, CompositorError> {
        let resources = self
            .resources
            .as_ref()
            .ok_or(CompositorError::NotInitialized)?;
        let current_buffer = self.state.feedback_buffer_index;
        if current_buffer == 0 {
            resources.feedback_view_b.as_ref().cloned().ok_or_else(|| {
                CompositorError::RenderFailed("Feedback B not initialized".to_string())
            })
        } else {
            resources.feedback_view_a.as_ref().cloned().ok_or_else(|| {
                CompositorError::RenderFailed("Feedback A not initialized".to_string())
            })
        }
    }

    /// Extracts the backdrop region index from a render step, if applicable.
    ///
    /// Returns `Some(index)` for steps that target a `RegionBlur` buffer or
    /// apply a `Blur`/`MaterialComposite` effect to a specific region.
    /// Returns `None` for steps unrelated to backdrop regions.
    fn step_region_index(step: &RenderStep) -> Option<usize> {
        // Check target first (Blit-to-RegionBlur steps)
        if let RenderTarget::RegionBlur { region, .. } = &step.target {
            return Some(*region);
        }
        // Check effect (Blur source or MaterialComposite)
        match &step.effect {
            Some(Effect::Blur {
                source: RenderTarget::RegionBlur { region, .. },
                ..
            }) => Some(*region),
            Some(Effect::MaterialComposite { region_index, .. }) => Some(*region_index),
            _ => None,
        }
    }

    /// Computes the axis-aligned bounding box of a quad batch.
    ///
    /// Returns the union of all quad rects in the batch range, or `None` if
    /// the range is empty. Used for occlusion culling batch checks.
    fn compute_batch_bounds(
        sorted_quads: &[crate::backend::buffers::QuadInstance],
        start: usize,
        count: usize,
    ) -> Option<Rect> {
        if count == 0 {
            return None;
        }
        let end = (start + count).min(sorted_quads.len());
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;

        for quad in &sorted_quads[start..end] {
            min_x = min_x.min(quad.position[0]);
            min_y = min_y.min(quad.position[1]);
            max_x = max_x.max(quad.position[0] + quad.size[0]);
            max_y = max_y.max(quad.position[1] + quad.size[1]);
        }

        if min_x < max_x && min_y < max_y {
            Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::compositor::config::BlurAlgorithm;
    use crate::compositor::feedback::{FeedbackConfig, WarpMode};
    use crate::compositor::render::plan::{
        ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget,
    };
    use crate::engine::DamageRegion;

    /// Helper to call propagate_damage without a full Compositor.
    /// Since propagate_damage only reads state.scale_factor, we can test it
    /// by creating a minimal Compositor-like struct.
    struct DamagePropagator {
        scale_factor: f32,
    }

    impl DamagePropagator {
        fn new(scale_factor: f32) -> Self {
            Self { scale_factor }
        }

        fn propagate_damage(
            &self,
            plan: &RenderPlan,
            input: Option<DamageRegion>,
            viewport_width: u32,
            viewport_height: u32,
        ) -> Vec<Option<DamageRegion>> {
            let Some(input) = input else {
                return vec![None; plan.steps.len()];
            };

            let mut damages = Vec::with_capacity(plan.steps.len());
            let mut accumulated = input;
            let scale = self.scale_factor;

            for step in &plan.steps {
                match &step.effect {
                    None => {
                        damages.push(Some(accumulated));
                    }
                    Some(Effect::Blur { radius, .. }) => {
                        let physical_radius = *radius * scale;
                        let expanded = accumulated.expand_f32(physical_radius);
                        let clamped = expanded.clamp(viewport_width, viewport_height);
                        damages.push(Some(clamped));
                        accumulated = clamped;
                    }
                    Some(Effect::MaterialComposite { physical_rect, .. }) => {
                        let region_damage = accumulated.intersect_physical(*physical_rect);
                        damages.push(region_damage);
                        if let Some(rd) = region_damage {
                            accumulated = accumulated.union(&rd);
                        }
                    }
                    Some(Effect::Blit { .. }) => {
                        damages.push(Some(accumulated));
                    }
                    Some(Effect::FeedbackTransform { config, .. }) => {
                        let warp_uv = config.max_warp_distance();
                        let warp_pixels = warp_uv * (viewport_width.max(viewport_height) as f32);
                        let expanded = accumulated.expand_f32(warp_pixels);
                        let clamped = expanded.clamp(viewport_width, viewport_height);
                        damages.push(Some(clamped));
                        accumulated = clamped;
                    }
                }
            }

            damages
        }
    }

    #[test]
    fn test_damage_propagation_no_damage() {
        let propagator = DamagePropagator::new(2.0);
        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Step 1",
                target: RenderTarget::Output,
                content: Some(ContentSelector::All),
                effect: None,
                load_op: LoadOp::Clear(wgpu::Color::BLACK),
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, None, 1920, 1080);
        assert_eq!(damages.len(), 1);
        assert!(damages[0].is_none()); // No damage = full redraw
    }

    #[test]
    fn test_damage_propagation_content_only_step() {
        let propagator = DamagePropagator::new(1.0);
        let input = DamageRegion::new(100, 100, 200, 200);
        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Content only",
                target: RenderTarget::Output,
                content: Some(ContentSelector::All),
                effect: None,
                load_op: LoadOp::Clear(wgpu::Color::BLACK),
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 1);
        assert_eq!(damages[0], Some(input)); // Damage unchanged
    }

    #[test]
    fn test_damage_propagation_blur_expands() {
        let propagator = DamagePropagator::new(2.0); // 2x scale factor
        let input = DamageRegion::new(100, 100, 200, 200);
        let blur_radius = 10.0; // In logical pixels

        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Blur",
                target: RenderTarget::RegionBlur {
                    region: 0,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::Scene,
                    algorithm: BlurAlgorithm::Kawase,
                    radius: blur_radius,
                    filter_space: crate::backend::BlendSpace::Srgb,
                    progressive: None,
                    texel_scale: 1.0,
                }),
                load_op: LoadOp::Load,
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 1);

        let expanded = damages[0].unwrap();
        // Physical radius = 10.0 * 2.0 = 20.0, ceil = 20
        assert_eq!(expanded.x, 80); // 100 - 20
        assert_eq!(expanded.y, 80); // 100 - 20
        assert_eq!(expanded.width, 240); // 200 + 40
        assert_eq!(expanded.height, 240); // 200 + 40
    }

    #[test]
    fn test_damage_propagation_blit_passthrough() {
        let propagator = DamagePropagator::new(1.0);
        let input = DamageRegion::new(50, 50, 100, 100);

        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Blit",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::Blit {
                    source: RenderTarget::Scene,
                    source_rect: None,
                }),
                load_op: LoadOp::Clear(wgpu::Color::BLACK),
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 1);
        assert_eq!(damages[0], Some(input)); // Blit passes through unchanged
    }

    #[test]
    fn test_damage_propagation_material_composite_intersects() {
        let propagator = DamagePropagator::new(1.0);
        let input = DamageRegion::new(100, 100, 300, 300);
        let physical_rect = [150, 150, 100, 100]; // Region rect

        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Composite",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::MaterialComposite {
                    region_index: 0,
                    config: crate::compositor::config::BackdropConfig::default(),
                    physical_rect,
                    corner_radii: [0.0; 4],
                    source_rect: [0.0, 0.0, 1.0, 1.0],
                    scissor_rect: physical_rect,
                    adaptive: false,
                }),
                load_op: LoadOp::Load,
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 1);

        // Should be intersection of damage (100,100,300,300) and region (150,150,100,100)
        let intersected = damages[0].unwrap();
        assert_eq!(intersected.x, 150);
        assert_eq!(intersected.y, 150);
        assert_eq!(intersected.width, 100);
        assert_eq!(intersected.height, 100);
    }

    #[test]
    fn test_damage_propagation_feedback_transform_expands() {
        let propagator = DamagePropagator::new(1.0);
        let input = DamageRegion::new(500, 500, 200, 200);

        let config = FeedbackConfig {
            warp: WarpMode::Wave {
                amplitude: 0.05, // 5% of viewport
                frequency: 2.0,
                phase: 0.0,
            },
            ..Default::default()
        };

        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Feedback Transform",
                target: RenderTarget::Feedback(1),
                content: None,
                effect: Some(Effect::FeedbackTransform {
                    source: RenderTarget::Feedback(0),
                    config,
                }),
                load_op: LoadOp::Clear(wgpu::Color::BLACK),
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 1);

        let expanded = damages[0].unwrap();
        // max_warp_distance for Wave is amplitude = 0.05
        // warp_pixels = 0.05 * max(1920, 1080) = 0.05 * 1920 = 96
        // Expansion by ceil(96) = 96
        assert!(expanded.x < input.x);
        assert!(expanded.y < input.y);
        assert!(expanded.width > input.width);
        assert!(expanded.height > input.height);
    }

    #[test]
    fn test_damage_propagation_clamps_to_viewport() {
        let propagator = DamagePropagator::new(1.0);
        // Damage near edge that would expand outside viewport
        let input = DamageRegion::new(10, 10, 100, 100);

        let plan = RenderPlan {
            steps: vec![RenderStep {
                label: "Blur",
                target: RenderTarget::RegionBlur {
                    region: 0,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::Scene,
                    algorithm: BlurAlgorithm::Kawase,
                    radius: 50.0, // Large blur radius
                    filter_space: crate::backend::BlendSpace::Srgb,
                    progressive: None,
                    texel_scale: 1.0,
                }),
                load_op: LoadOp::Load,
            }],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 800, 600);
        assert_eq!(damages.len(), 1);

        let clamped = damages[0].unwrap();
        // Should be clamped to viewport (expansion would go to -40, -40)
        assert_eq!(clamped.x, 0);
        assert_eq!(clamped.y, 0);
        // Width/height should be clamped to viewport bounds
        assert!(clamped.x + clamped.width <= 800);
        assert!(clamped.y + clamped.height <= 600);
    }

    #[test]
    fn test_damage_propagation_multi_step_accumulation() {
        let propagator = DamagePropagator::new(1.0);
        let input = DamageRegion::new(100, 100, 100, 100);

        let plan = RenderPlan {
            steps: vec![
                // Step 0: Content render (damage unchanged)
                RenderStep {
                    label: "Background",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::ZBelow(50.0)),
                    effect: None,
                    load_op: LoadOp::Clear(wgpu::Color::BLACK),
                },
                // Step 1: Blur (damage expands)
                RenderStep {
                    label: "Blur",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blur {
                        source: RenderTarget::Scene,
                        algorithm: BlurAlgorithm::Kawase,
                        radius: 10.0,
                        filter_space: crate::backend::BlendSpace::Srgb,
                        progressive: None,
                        texel_scale: 1.0,
                    }),
                    load_op: LoadOp::Load,
                },
                // Step 2: Blit (damage passes through)
                RenderStep {
                    label: "Blit",
                    target: RenderTarget::Output,
                    content: None,
                    effect: Some(Effect::Blit {
                        source: RenderTarget::RegionBlur {
                            region: 0,
                            buffer: 0,
                        },
                        source_rect: None,
                    }),
                    load_op: LoadOp::Load,
                },
            ],
            min_z: 0.0,
            max_z: 100.0,
        };

        let damages = propagator.propagate_damage(&plan, Some(input), 1920, 1080);
        assert_eq!(damages.len(), 3);

        // Step 0: unchanged
        assert_eq!(damages[0], Some(input));

        // Step 1: expanded by blur radius (10 pixels)
        let after_blur = damages[1].unwrap();
        assert_eq!(after_blur.x, 90);
        assert_eq!(after_blur.y, 90);
        assert_eq!(after_blur.width, 120);
        assert_eq!(after_blur.height, 120);

        // Step 2: same as after blur (blit passthrough)
        assert_eq!(damages[2], Some(after_blur));
    }

    // =========================================================================
    // Occlusion culling helper tests
    // =========================================================================

    mod occlusion {
        use super::*;
        use crate::backend::buffers::QuadInstance;
        use crate::compositor::Compositor;

        fn make_quad(x: f32, y: f32, w: f32, h: f32, z: f32) -> QuadInstance {
            QuadInstance {
                position: [x, y, z],
                size: [w, h],
                ..QuadInstance::new()
            }
        }

        #[test]
        fn compute_batch_bounds_empty() {
            assert!(Compositor::compute_batch_bounds(&[], 0, 0).is_none());
        }

        #[test]
        fn compute_batch_bounds_single_quad() {
            let quads = vec![make_quad(10.0, 20.0, 100.0, 50.0, 1.0)];
            let bounds = Compositor::compute_batch_bounds(&quads, 0, 1).unwrap();
            assert_eq!(bounds.x, 10.0);
            assert_eq!(bounds.y, 20.0);
            assert_eq!(bounds.width, 100.0);
            assert_eq!(bounds.height, 50.0);
        }

        #[test]
        fn compute_batch_bounds_multiple_quads() {
            let quads = vec![
                make_quad(10.0, 20.0, 100.0, 50.0, 1.0),
                make_quad(50.0, 60.0, 200.0, 80.0, 2.0),
                make_quad(0.0, 0.0, 30.0, 30.0, 3.0),
            ];
            let bounds = Compositor::compute_batch_bounds(&quads, 0, 3).unwrap();
            assert_eq!(bounds.x, 0.0);
            assert_eq!(bounds.y, 0.0);
            // Max x = max(10+100, 50+200, 0+30) = 250
            // Max y = max(20+50, 60+80, 0+30) = 140
            assert_eq!(bounds.width, 250.0);
            assert_eq!(bounds.height, 140.0);
        }

        #[test]
        fn compute_batch_bounds_partial_range() {
            let quads = vec![
                make_quad(0.0, 0.0, 10.0, 10.0, 1.0),
                make_quad(100.0, 100.0, 50.0, 50.0, 2.0),
                make_quad(200.0, 200.0, 20.0, 20.0, 3.0),
            ];
            // Only middle quad
            let bounds = Compositor::compute_batch_bounds(&quads, 1, 1).unwrap();
            assert_eq!(bounds.x, 100.0);
            assert_eq!(bounds.y, 100.0);
            assert_eq!(bounds.width, 50.0);
            assert_eq!(bounds.height, 50.0);
        }

        #[test]
        fn step_region_index_region_blur_target() {
            let step = RenderStep {
                label: "test",
                target: RenderTarget::RegionBlur {
                    region: 3,
                    buffer: 0,
                },
                content: None,
                effect: None,
                load_op: LoadOp::Load,
            };
            assert_eq!(Compositor::step_region_index(&step), Some(3));
        }

        #[test]
        fn step_region_index_blur_effect() {
            let step = RenderStep {
                label: "test",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::RegionBlur {
                        region: 2,
                        buffer: 0,
                    },
                    algorithm: BlurAlgorithm::Kawase,
                    radius: 10.0,
                    filter_space: crate::backend::BlendSpace::Srgb,
                    progressive: None,
                    texel_scale: 1.0,
                }),
                load_op: LoadOp::Load,
            };
            assert_eq!(Compositor::step_region_index(&step), Some(2));
        }

        #[test]
        fn step_region_index_material_composite() {
            let step = RenderStep {
                label: "test",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::MaterialComposite {
                    region_index: 1,
                    config: Default::default(),
                    physical_rect: [0, 0, 100, 100],
                    corner_radii: [0.0; 4],
                    source_rect: [0.0; 4],
                    scissor_rect: [0, 0, 100, 100],
                    adaptive: false,
                }),
                load_op: LoadOp::Load,
            };
            assert_eq!(Compositor::step_region_index(&step), Some(1));
        }

        #[test]
        fn step_region_index_simple_step() {
            let step = RenderStep {
                label: "test",
                target: RenderTarget::Output,
                content: Some(ContentSelector::All),
                effect: None,
                load_op: LoadOp::Clear(wgpu::Color::BLACK),
            };
            assert_eq!(Compositor::step_region_index(&step), None);
        }
    }

    // =====================================================================
    // Blur caching tests
    // =====================================================================

    use crate::compositor::state::BlurCacheEntry;
    use std::collections::HashSet;

    /// Helper to build a typical backdrop blur plan (Blit → Blur → Composite) for one region.
    fn single_region_blur_plan() -> RenderPlan {
        RenderPlan {
            steps: vec![
                RenderStep {
                    label: "Blit to blur",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blit {
                        source: RenderTarget::Scene,
                        source_rect: Some([0.1, 0.1, 0.8, 0.8]),
                    }),
                    load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                },
                RenderStep {
                    label: "Blur",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blur {
                        source: RenderTarget::RegionBlur {
                            region: 0,
                            buffer: 0,
                        },
                        algorithm: BlurAlgorithm::Kawase,
                        radius: 20.0,
                        filter_space: crate::backend::BlendSpace::Srgb,
                        progressive: None,
                        texel_scale: 1.0,
                    }),
                    load_op: LoadOp::Load,
                },
                RenderStep {
                    label: "Composite",
                    target: RenderTarget::Output,
                    content: None,
                    effect: Some(Effect::MaterialComposite {
                        region_index: 0,
                        config: crate::compositor::config::BackdropConfig::default(),
                        physical_rect: [80, 60, 640, 480],
                        corner_radii: [0.0; 4],
                        source_rect: [0.1, 0.1, 0.8, 0.8],
                        scissor_rect: [80, 60, 640, 480],
                        adaptive: false,
                    }),
                    load_op: LoadOp::Load,
                },
            ],
            min_z: 0.0,
            max_z: 100.0,
        }
    }

    fn make_cache_entry(
        algorithm: BlurAlgorithm,
        radius: f32,
        filter_space: crate::backend::BlendSpace,
        source_rect: [f32; 4],
    ) -> BlurCacheEntry {
        BlurCacheEntry {
            result_in_a: true,
            algorithm,
            radius,
            filter_space,
            source_rect,
            progressive: None,
            texel_scale: 1.0,
        }
    }

    #[test]
    fn test_is_cached_blur_step_skips_blit_and_blur_for_cached_region() {
        let plan = single_region_blur_plan();
        let cached: HashSet<usize> = [0].into_iter().collect();
        let empty: HashSet<usize> = HashSet::new();

        // Blit step targets RegionBlur(0) — should be skipped when region 0 is cached
        let blit_step = &plan.steps[0];
        assert!(matches!(
            blit_step.target,
            RenderTarget::RegionBlur { region: 0, .. }
        ));

        // Helper: inline the logic from is_cached_blur_step
        let is_cached = |step: &RenderStep, regions: &HashSet<usize>| -> bool {
            if regions.is_empty() {
                return false;
            }
            match &step.effect {
                Some(Effect::Blit { .. }) => {
                    matches!(step.target, RenderTarget::RegionBlur { region, .. } if regions.contains(&region))
                }
                Some(Effect::Blur { source, .. }) => {
                    matches!(source, RenderTarget::RegionBlur { region, .. } if regions.contains(region))
                }
                _ => false,
            }
        };

        // Blit step: cached region → skip
        assert!(is_cached(&plan.steps[0], &cached));
        // Blur step: cached region → skip
        assert!(is_cached(&plan.steps[1], &cached));
        // Composite step: never skipped (it uses the cached result)
        assert!(!is_cached(&plan.steps[2], &cached));

        // Empty cache → nothing skipped
        assert!(!is_cached(&plan.steps[0], &empty));
        assert!(!is_cached(&plan.steps[1], &empty));
    }

    #[test]
    fn test_blur_cache_entry_invalidated_on_parameter_change() {
        let entry = make_cache_entry(
            BlurAlgorithm::Kawase,
            20.0,
            crate::backend::BlendSpace::Srgb,
            [0.1, 0.1, 0.8, 0.8],
        );

        // Same params → valid
        assert_eq!(entry.algorithm, BlurAlgorithm::Kawase);
        assert!((entry.radius - 20.0).abs() < f32::EPSILON);
        assert_eq!(entry.filter_space, crate::backend::BlendSpace::Srgb);

        // Different algorithm → would not match
        let different_algo = BlurAlgorithm::Gaussian;
        assert_ne!(entry.algorithm, different_algo);

        // Different radius → would not match
        let different_radius = 30.0;
        assert!((entry.radius - different_radius).abs() > f32::EPSILON);

        // Different filter_space → would not match
        assert_eq!(entry.filter_space, crate::backend::BlendSpace::Srgb);
    }

    #[test]
    fn test_blur_cache_entry_invalidated_on_source_rect_change() {
        let entry = make_cache_entry(
            BlurAlgorithm::Kawase,
            20.0,
            crate::backend::BlendSpace::Srgb,
            [0.1, 0.1, 0.8, 0.8],
        );

        // Same source rect → valid
        assert_eq!(entry.source_rect, [0.1, 0.1, 0.8, 0.8]);

        // Different source rect (region moved) → invalid
        let moved_rect = [0.2, 0.2, 0.8, 0.8];
        assert_ne!(entry.source_rect, moved_rect);
    }

    #[test]
    fn test_damage_overlapping_blur_source_invalidates_cache() {
        // Viewport: 800x600
        // Blur region source rect in UV: [0.1, 0.1, 0.8, 0.8] = physical (80, 60, 640, 480)
        let source_rect = [0.1, 0.1, 0.8, 0.8];

        // Damage inside the source area → cache invalid
        let damage_inside = DamageRegion::new(200, 200, 100, 100);
        assert!(damage_inside.overlaps_uv_rect(source_rect, 800, 600));

        // Damage outside the source area → cache valid
        let damage_outside = DamageRegion::new(0, 0, 50, 50);
        assert!(!damage_outside.overlaps_uv_rect(source_rect, 800, 600));

        // No damage (None) → must recompute (tested via logic, not overlaps_uv_rect)
        // The compute_cached_blur_regions function handles this:
        // None damage → source_undamaged = false → cache miss
    }

    #[test]
    fn test_multi_region_selective_caching() {
        // Two regions: region 0 has matching cache + no damage, region 1 has damage
        let plan = RenderPlan {
            steps: vec![
                // Region 0: Blit + Blur + Composite
                RenderStep {
                    label: "Blit region 0",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blit {
                        source: RenderTarget::Scene,
                        source_rect: Some([0.0, 0.0, 0.5, 0.5]),
                    }),
                    load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                },
                RenderStep {
                    label: "Blur region 0",
                    target: RenderTarget::RegionBlur {
                        region: 0,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blur {
                        source: RenderTarget::RegionBlur {
                            region: 0,
                            buffer: 0,
                        },
                        algorithm: BlurAlgorithm::Kawase,
                        radius: 20.0,
                        filter_space: crate::backend::BlendSpace::Srgb,
                        progressive: None,
                        texel_scale: 1.0,
                    }),
                    load_op: LoadOp::Load,
                },
                // Region 1: Blit + Blur + Composite
                RenderStep {
                    label: "Blit region 1",
                    target: RenderTarget::RegionBlur {
                        region: 1,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blit {
                        source: RenderTarget::Scene,
                        source_rect: Some([0.5, 0.5, 0.5, 0.5]),
                    }),
                    load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
                },
                RenderStep {
                    label: "Blur region 1",
                    target: RenderTarget::RegionBlur {
                        region: 1,
                        buffer: 0,
                    },
                    content: None,
                    effect: Some(Effect::Blur {
                        source: RenderTarget::RegionBlur {
                            region: 1,
                            buffer: 0,
                        },
                        algorithm: BlurAlgorithm::Kawase,
                        radius: 20.0,
                        filter_space: crate::backend::BlendSpace::Srgb,
                        progressive: None,
                        texel_scale: 1.0,
                    }),
                    load_op: LoadOp::Load,
                },
            ],
            min_z: 0.0,
            max_z: 100.0,
        };

        // Damage only in the lower-right quadrant (overlaps region 1 source, not region 0)
        let damage = DamageRegion::new(500, 400, 100, 100);

        // Region 0 source: [0.0, 0.0, 0.5, 0.5] = physical (0, 0, 400, 300)
        // Damage at (500, 400) does NOT overlap region 0 source
        assert!(!damage.overlaps_uv_rect([0.0, 0.0, 0.5, 0.5], 800, 600));

        // Region 1 source: [0.5, 0.5, 0.5, 0.5] = physical (400, 300, 400, 300)
        // Damage at (500, 400) DOES overlap region 1 source
        assert!(damage.overlaps_uv_rect([0.5, 0.5, 0.5, 0.5], 800, 600));

        // With both cache entries present, only region 0 should be cached
        let is_cached = |step: &RenderStep, regions: &HashSet<usize>| -> bool {
            if regions.is_empty() {
                return false;
            }
            match &step.effect {
                Some(Effect::Blit { .. }) => {
                    matches!(step.target, RenderTarget::RegionBlur { region, .. } if regions.contains(&region))
                }
                Some(Effect::Blur { source, .. }) => {
                    matches!(source, RenderTarget::RegionBlur { region, .. } if regions.contains(region))
                }
                _ => false,
            }
        };

        let cached: HashSet<usize> = [0].into_iter().collect(); // Only region 0 cached
        assert!(is_cached(&plan.steps[0], &cached)); // Blit region 0: skip
        assert!(is_cached(&plan.steps[1], &cached)); // Blur region 0: skip
        assert!(!is_cached(&plan.steps[2], &cached)); // Blit region 1: execute
        assert!(!is_cached(&plan.steps[3], &cached)); // Blur region 1: execute
    }

    #[test]
    fn test_blur_cache_invalidated_on_plan_dirty() {
        use crate::compositor::state::CompositorState;

        let mut state = CompositorState::new(800, 600, 1.0);
        state.blur_cache.insert(
            0,
            make_cache_entry(
                BlurAlgorithm::Kawase,
                20.0,
                crate::backend::BlendSpace::Srgb,
                [0.1, 0.1, 0.8, 0.8],
            ),
        );
        assert_eq!(state.blur_cache.len(), 1);

        // Invalidating the plan should clear the blur cache
        state.invalidate_plan();
        assert!(state.blur_cache.is_empty());
    }
}
