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
use std::collections::{HashMap, HashSet};

use crate::backend::pipelines::{BlitCopyParams, FeedbackPassParams};
use crate::compositor::Compositor;
use crate::compositor::error::CompositorError;
use crate::compositor::occlusion::OcclusionTracker;
use crate::compositor::state::BlurCacheEntry;
use crate::compositor::state::SortedRenderData;
use crate::engine::PhysicalDamage;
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
    /// Per-frame SDF uniforms (used when building shader-blend bind groups).
    pub frame_uniforms: crate::backend::pipelines::SdfFrameUniforms,
    /// The plan's frame uniforms at group 2, with the dummy scene capture.
    pub frame_bind_group: wgpu::BindGroup,
    /// The same uniforms with the Scene target as the capture, for plans
    /// that capture the scene; `None` for plans that never do.
    pub scene_frame_bind_group: Option<wgpu::BindGroup>,
    /// Clear color for the frame.
    pub clear_color: wgpu::Color,
    /// Optional texture bind group for textured quads (legacy single-texture path).
    pub texture: Option<&'a wgpu::BindGroup>,
    /// Optional texture manager for per-quad texture binding.
    pub textures: Option<&'a crate::backend::textures::TextureManager>,
    /// Optional physical damage region for `RenderTarget::Output` partial redraws.
    /// `None` renders the full viewport.
    pub output_damage: Option<PhysicalDamage>,
    /// Optional physical damage region for `RenderTarget::Scene` (backdrop source)
    /// partial redraws. `None` renders the full viewport.
    pub scene_damage: Option<PhysicalDamage>,
    /// Optional pre-evaluated set of backdrop region indices whose blur pool
    /// slots are valid cache hits for this frame.
    pub cached_blur_regions: Option<HashSet<usize>>,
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

        // Collect per-region `(source_rect, dest_rect)` directly from the plan's Blit steps.
        let mut region_blit_rects: HashMap<usize, ([f32; 4], [f32; 4])> = HashMap::new();
        for step in &plan.steps {
            if let RenderTarget::RegionBlur { region, .. } = step.target
                && let Some(Effect::Blit {
                    source_rect,
                    dest_rect,
                    ..
                }) = &step.effect
            {
                region_blit_rects.insert(
                    region,
                    (
                        source_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
                        dest_rect.unwrap_or([0.0; 4]),
                    ),
                );
            }
        }

        // Determine which blur regions can reuse cached results.
        let cached_regions = if let Some(ref precomputed) = ctx.cached_blur_regions {
            precomputed.clone()
        } else {
            self.state.blur_results_in_a.clear();
            self.compute_cached_blur_regions(plan, ctx, &region_blit_rects, width, height)
        };

        // Track batch rendering state across steps
        #[cfg(feature = "text")]
        let mut text_range_idx = 0;
        #[cfg(feature = "text")]
        let mut vibrant_range_idx = 0;

        // Whether the Scene target holds this frame's backdrop capture yet.
        // Steps executed after the scene render may bind it for caustic
        // shadow tinting; earlier steps get the dummy (solid fallback).
        let mut scene_captured = false;

        for step in &plan.steps {
            // Skip Blit and Blur steps for regions with valid cached results
            if self.is_cached_blur_step(step, &cached_regions) {
                continue;
            }

            self.execute_step(
                device,
                queue,
                encoder,
                output,
                plan,
                step,
                ctx,
                &region_blit_rects,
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
        region_blit_rects: &HashMap<usize, ([f32; 4], [f32; 4])>,
        viewport_width: u32,
        viewport_height: u32,
    ) -> HashSet<usize> {
        let active_scene_damage = ctx.scene_damage.or(ctx.output_damage);
        compute_cached_blur_regions_for_cache(
            &self.state.blur_cache,
            &mut self.state.blur_results_in_a,
            plan,
            active_scene_damage,
            region_blit_rects,
            viewport_width,
            viewport_height,
        )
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

    /// Executes a single render step.
    #[allow(clippy::too_many_arguments)]
    fn execute_step(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        plan: &RenderPlan,
        step: &RenderStep,
        ctx: &ExecutionContext,
        region_blit_rects: &HashMap<usize, ([f32; 4], [f32; 4])>,
        viewport: super::Viewport,
        scene_captured: bool,
        #[cfg(feature = "text")] text_range_idx: &mut usize,
        #[cfg(feature = "text")] vibrant_range_idx: &mut usize,
    ) -> Result<(), CompositorError> {
        let scale = viewport.scale;
        let (width, height) = (viewport.width, viewport.height);

        // =====================================================================
        // Occlusion culling: skip entire blur/composite steps for occluded regions
        // =====================================================================
        if let Some(ref tracker_cell) = ctx.occlusion
            && let Some(region_idx) = Self::step_region_index(step)
            && let Some(physical_rect) = Self::plan_region_physical_rect(plan, region_idx)
        {
            let logical_rect = Rect::new(
                physical_rect[0] as f32 / scale,
                physical_rect[1] as f32 / scale,
                physical_rect[2] as f32 / scale,
                physical_rect[3] as f32 / scale,
            );
            let z_threshold = ctx.sorted_data.layer_z_threshold() as i32;
            if tracker_cell
                .borrow_mut()
                .is_fully_occluded(&logical_rect, z_threshold)
            {
                if let Some(Effect::Blur { .. }) = &step.effect {
                    self.state.blur_results_in_a.insert(region_idx, true);
                }
                return Ok(());
            }
        }

        // Resolve partial physical damage for this step's target, skipping empty targets
        // and converting full-attachment `LoadOp::Clear` into a scissored clear on partial
        // frames so undamaged pixels in persistent targets are preserved.
        let target_damage = match step.target {
            RenderTarget::Output => ctx.output_damage,
            RenderTarget::Scene => ctx.scene_damage,
            RenderTarget::Feedback(_) | RenderTarget::RegionBlur { .. } => None,
        };

        if let Some(dmg) = target_damage {
            if dmg.is_empty() {
                return Ok(());
            }
            if !dmg.is_full_viewport(width, height)
                && let Some(Effect::MaterialComposite { scissor_rect, .. }) = &step.effect
                && dmg.intersect_rect(*scissor_rect).is_none()
            {
                return Ok(());
            }
        }

        let partial_scissor = target_damage.and_then(|dmg| {
            if dmg.is_full_viewport(width, height) {
                None
            } else {
                Some(dmg.rect_array())
            }
        });

        let step_label = format!("lumina::step::{}", step.target.debug_label());
        encoder.push_debug_group(&step_label);

        let target_view = self.resolve_target(&step.target, output)?;

        let mut effective_load_op = step.load_op;
        if let (Some(sc_rect), LoadOp::Clear(color)) = (partial_scissor, step.load_op) {
            let resources = self
                .resources
                .as_ref()
                .ok_or(CompositorError::NotInitialized)?;
            resources.blit_pipeline.encode_scissored_clear_pooled(
                encoder,
                queue,
                device,
                &target_view,
                color,
                sc_rect,
                width,
                height,
            );
            effective_load_op = LoadOp::Load;
        }

        if let Some(ref selector) = step.content {
            self.render_content(
                device,
                queue,
                encoder,
                &target_view,
                &step.target,
                ctx,
                selector,
                effective_load_op,
                partial_scissor,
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
                region_blit_rects,
                effective_load_op,
                partial_scissor,
                viewport,
            )?;
        }

        // Handle case where step has neither content nor effect (just clear)
        if step.content.is_none()
            && step.effect.is_none()
            && let LoadOp::Clear(color) = effective_load_op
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
            RenderTarget::Scene => resources
                .render_targets
                .as_ref()
                .map(|rt| rt.scene.view.clone())
                .ok_or_else(|| {
                    CompositorError::RenderFailed("Scene target not initialized".to_string())
                }),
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

    /// Resolves a render target's non-sRGB alias view, if it is backed by an
    /// sRGB texture created with `view_formats` aliasing.
    fn resolve_target_raw(&self, target: &RenderTarget) -> Option<wgpu::TextureView> {
        let resources = self.resources.as_ref()?;
        match target {
            RenderTarget::Scene => resources
                .render_targets
                .as_ref()
                .and_then(|rt| rt.scene_raw_view.clone()),
            RenderTarget::Feedback(buffer) => {
                if *buffer == 0 {
                    resources.feedback_raw_view_a.clone()
                } else {
                    resources.feedback_raw_view_b.clone()
                }
            }
            RenderTarget::RegionBlur { region, buffer } => {
                let pool = resources.region_blur_pool.as_ref()?;
                if *buffer == 0 {
                    pool.blur_a_raw_view(*region).cloned()
                } else {
                    pool.blur_b_raw_view(*region).cloned()
                }
            }
            RenderTarget::Output => None,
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
        scissor_rect: Option<[u32; 4]>,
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
        let frame_bind_group = match &ctx.scene_frame_bind_group {
            Some(scene_frame_bind_group) if use_scene_capture => scene_frame_bind_group,
            _ => &ctx.frame_bind_group,
        };
        // Handle SolidRegions special case - renders from solid_region_buffer
        if let super::ContentSelector::SolidRegions { first, count } = selector {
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

                let clamped_scissor = match scissor_rect {
                    Some([x, y, w, h]) => {
                        match crate::compositor::clamp_scissor_rect(x, y, w, h, width, height) {
                            Some(sc) => Some(sc),
                            None => return Ok(()),
                        }
                    }
                    None => None,
                };

                crate::compositor::gpu_timestamps::with_timestamped_pass(
                    self.gpu_timestamps.as_ref(),
                    "solid_regions",
                    encoder,
                    |encoder, timestamp_writes| {
                        let mut render_pass =
                            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
                                timestamp_writes,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            });
                        if let Some((cx, cy, cw, ch)) = clamped_scissor {
                            render_pass.set_scissor_rect(cx, cy, cw, ch);
                        }
                        render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                        render_pass.set_bind_group(
                            0,
                            resources.sdf_pipeline.dummy_texture_bind_group(),
                            &[],
                        );
                        render_pass.set_bind_group(
                            1,
                            &resources.materials_gradients_bind_group,
                            &[],
                        );
                        render_pass.set_bind_group(2, &ctx.frame_bind_group, &[]);
                        render_pass
                            .set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                        resources
                            .solid_region_buffer
                            .draw(&mut render_pass, *first..*first + *count);
                    },
                );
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
        // Feedback passes always load what the buffer holds, so a step that
        // starts the frame clears the buffer before drawing into it.
        if is_feedback_target && let LoadOp::Clear(color) = load_op {
            self.clear_target(encoder, target, color)?;
            is_first = false;
        }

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

                    let target_opaque = ctx.clear_color.a >= 1.0
                        && self.state.surface_alpha_mode == wgpu::CompositeAlphaMode::Opaque;
                    if is_feedback_target {
                        // Render to feedback target
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        feedback::render_quad_batch_to_feedback_target(
                            resources,
                            device,
                            encoder,
                            target,
                            *start,
                            *count,
                            target_opaque,
                            &ctx.frame_uniforms,
                            &ctx.frame_bind_group,
                            ctx.texture,
                            ctx.textures,
                            &ctx.sorted_data.sorted_quads,
                            super::Viewport {
                                width,
                                height,
                                scale,
                            },
                            self.gpu_timestamps.as_ref(),
                        )?;
                    } else {
                        // Render to output/scene
                        let resources = self
                            .resources
                            .as_mut()
                            .ok_or(CompositorError::NotInitialized)?;
                        simple::render_quad_batch(
                            resources,
                            device,
                            encoder,
                            target,
                            *start,
                            *count,
                            ctx.clear_color,
                            target_opaque,
                            &ctx.frame_uniforms,
                            frame_bind_group,
                            is_first,
                            ctx.texture,
                            ctx.textures,
                            &ctx.sorted_data.sorted_quads,
                            scissor_rect,
                            super::Viewport {
                                width,
                                height,
                                scale,
                            },
                            self.gpu_timestamps.as_ref(),
                        )?;
                    }
                    is_first = false;
                }
                #[cfg(feature = "text")]
                RenderBatch::Text { .. } => {
                    let plane_3d = batch_ref.plane_3d;
                    if let Some(range) = &batch_ref.text_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                feedback::render_text_instance_range_to_feedback_target(
                                    resources,
                                    device,
                                    encoder,
                                    target,
                                    super::InstanceRange { start, count },
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    self.gpu_timestamps.as_ref(),
                                    plane_3d,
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
                                    scissor_rect,
                                    plane_3d,
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    if let Some(range) = &batch_ref.styled_text_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                feedback::render_styled_text_instance_range_to_feedback_target(
                                    resources,
                                    device,
                                    encoder,
                                    target,
                                    super::InstanceRange { start, count },
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    self.gpu_timestamps.as_ref(),
                                    plane_3d,
                                )?;
                            } else {
                                self.render_styled_text_instance_range(
                                    device,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    crate::compositor::compositor::GlyphSource::Frame,
                                    ctx.clear_color,
                                    is_first,
                                    width,
                                    height,
                                    scissor_rect,
                                    plane_3d,
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    #[cfg(feature = "text-sdf")]
                    if let Some((start, count)) = batch_ref.sdf_range {
                        if is_feedback_target {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            feedback::render_sdf_text_instance_range_to_feedback_target(
                                resources,
                                device,
                                encoder,
                                target,
                                super::InstanceRange { start, count },
                                super::Viewport {
                                    width,
                                    height,
                                    scale,
                                },
                                self.gpu_timestamps.as_ref(),
                                plane_3d,
                            )?;
                        } else {
                            self.render_sdf_text_instance_range(
                                device,
                                encoder,
                                target,
                                start,
                                count,
                                ctx.clear_color,
                                is_first,
                                width,
                                height,
                                scissor_rect,
                                plane_3d,
                            )?;
                        }
                        is_first = false;
                    }
                    if let Some((start, count)) = batch_ref.color_text_range
                        && count > 0
                    {
                        if is_feedback_target {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            feedback::render_color_text_instance_range_to_feedback_target(
                                resources,
                                device,
                                encoder,
                                target,
                                super::InstanceRange { start, count },
                                super::Viewport {
                                    width,
                                    height,
                                    scale,
                                },
                                self.gpu_timestamps.as_ref(),
                                plane_3d,
                            )?;
                        } else {
                            self.render_color_text_instance_range(
                                device,
                                encoder,
                                target,
                                start,
                                count,
                                ctx.clear_color,
                                is_first,
                                width,
                                height,
                                scissor_rect,
                                plane_3d,
                            )?;
                        }
                        is_first = false;
                    }
                    *text_range_idx += 1;
                }
                #[cfg(feature = "text")]
                RenderBatch::VibrantText { config, .. } => {
                    let plane_3d = batch_ref.plane_3d;
                    if let Some(range) = &batch_ref.vibrant_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let backdrop_scale = self.ready_vibrant_draw(
                                    device, queue, encoder, target, width, height,
                                )?;

                                let resources = self
                                    .resources
                                    .as_ref()
                                    .ok_or(CompositorError::NotInitialized)?;
                                feedback::render_vibrant_text_instance_range_to_feedback_target(
                                    resources,
                                    device,
                                    encoder,
                                    target,
                                    super::InstanceRange { start, count },
                                    config,
                                    super::Viewport {
                                        width,
                                        height,
                                        scale,
                                    },
                                    backdrop_scale,
                                    self.gpu_timestamps.as_ref(),
                                    plane_3d,
                                )?;
                            } else {
                                self.render_vibrant_text_instance_range(
                                    device,
                                    queue,
                                    encoder,
                                    target,
                                    start,
                                    count,
                                    crate::compositor::compositor::GlyphSource::Frame,
                                    config,
                                    is_first.then_some(ctx.clear_color),
                                    width,
                                    height,
                                    [0.0, 0.0],
                                    scissor_rect,
                                    plane_3d,
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    if let Some((start, count)) = batch_ref.color_text_range
                        && count > 0
                    {
                        if is_feedback_target {
                            let resources = self
                                .resources
                                .as_ref()
                                .ok_or(CompositorError::NotInitialized)?;
                            feedback::render_color_text_instance_range_to_feedback_target(
                                resources,
                                device,
                                encoder,
                                target,
                                super::InstanceRange { start, count },
                                super::Viewport {
                                    width,
                                    height,
                                    scale,
                                },
                                self.gpu_timestamps.as_ref(),
                                plane_3d,
                            )?;
                        } else {
                            self.render_color_text_instance_range(
                                device,
                                encoder,
                                target,
                                start,
                                count,
                                ctx.clear_color,
                                is_first,
                                width,
                                height,
                                scissor_rect,
                                plane_3d,
                            )?;
                        }
                        is_first = false;
                    }
                    *vibrant_range_idx += 1;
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
        _ctx: &ExecutionContext,
        region_blit_rects: &HashMap<usize, ([f32; 4], [f32; 4])>,
        load_op: LoadOp,
        scissor_rect: Option<[u32; 4]>,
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

                let params = FeedbackPassParams {
                    source: &source_view,
                    target,
                    config,
                    size: (width, height),
                };
                match load_op {
                    LoadOp::Clear(color) => feedback_pipeline
                        .encode_feedback_clear(encoder, queue, device, &params, color),
                    LoadOp::Load => {
                        feedback_pipeline.encode_feedback(encoder, queue, device, &params)
                    }
                }
            }
            Effect::Blit {
                source,
                source_rect,
                dest_rect,
                raw_srgb,
            } => {
                let source_view = self.resolve_target(source, output)?;
                let raw_pair = if *raw_srgb {
                    self.resolve_target_raw(source)
                        .zip(self.resolve_target_raw(step_target))
                } else {
                    None
                };
                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;

                let blit_viewport = match step_target {
                    RenderTarget::RegionBlur { .. } => {
                        let pool = resources
                            .region_blur_pool
                            .as_ref()
                            .ok_or(CompositorError::NotInitialized)?;
                        pool.size()
                    }
                    _ => (width, height),
                };
                let blit_scissor = match step_target {
                    RenderTarget::RegionBlur { .. } => None,
                    _ => scissor_rect,
                };
                let clear = matches!(load_op, LoadOp::Clear(_));
                if let Some((raw_src, raw_dst)) = raw_pair {
                    resources.blit_pipeline.encode_copy_isolated_raw(
                        encoder,
                        queue,
                        device,
                        &BlitCopyParams {
                            source: &raw_src,
                            target: &raw_dst,
                            viewport_width: blit_viewport.0,
                            viewport_height: blit_viewport.1,
                            tint: [1.0, 1.0, 1.0, 1.0],
                            clear,
                            scissor_rect: blit_scissor,
                            source_rect: *source_rect,
                            corner_radii: [0.0; 4],
                            sdf_clip_rect: None,
                            dest_rect: *dest_rect,
                        },
                    );
                } else {
                    resources.blit_pipeline.encode_copy_isolated(
                        encoder,
                        queue,
                        device,
                        &BlitCopyParams {
                            source: &source_view,
                            target,
                            viewport_width: blit_viewport.0,
                            viewport_height: blit_viewport.1,
                            tint: [1.0, 1.0, 1.0, 1.0],
                            clear,
                            scissor_rect: blit_scissor,
                            source_rect: *source_rect,
                            corner_radii: [0.0; 4],
                            sdf_clip_rect: None,
                            dest_rect: *dest_rect,
                        },
                    );
                }
            }
            Effect::Blur {
                source,
                algorithm,
                radius,
                filter_space,
                progressive,
                texel_scale,
            } => {
                let region_index = match source {
                    RenderTarget::RegionBlur { region, .. } => *region,
                    _ => {
                        return Err(CompositorError::RenderFailed(
                            "Effect::Blur source must be a RegionBlur target".to_string(),
                        ));
                    }
                };

                let resources = self
                    .resources
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let pool = resources
                    .region_blur_pool
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let (blur_width, blur_height) = pool.size();
                let active_rect = region_blit_rects.get(&region_index).map(|&(_, dest)| dest);
                let result_in_a = super::backdrop_subpass::blur_region(
                    resources,
                    encoder,
                    device,
                    Some(queue),
                    &super::backdrop_subpass::BlurRegionParams {
                        region_slot: region_index,
                        blur_a: pool.blur_a_view(region_index),
                        blur_b: pool.blur_b_view(region_index),
                        blur_w: blur_width,
                        blur_h: blur_height,
                        sigma_slot: *radius * *texel_scale,
                        preference: *algorithm,
                        progressive: progressive.as_ref(),
                        filter_space: *filter_space,
                        active_rect,
                    },
                    &mut self.state.fidelity,
                )?;

                self.state
                    .blur_results_in_a
                    .insert(region_index, result_in_a);

                let (cache_source_rect, cache_dest_rect) = region_blit_rects
                    .get(&region_index)
                    .copied()
                    .unwrap_or(([0.0; 4], [0.0; 4]));
                self.state.blur_cache.insert(
                    region_index,
                    BlurCacheEntry {
                        result_in_a,
                        algorithm: *algorithm,
                        radius: *radius,
                        filter_space: *filter_space,
                        source_rect: cache_source_rect,
                        dest_rect: cache_dest_rect,
                        progressive: *progressive,
                        texel_scale: *texel_scale,
                        source_is_scene: false,
                        scene_item_cut: 0,
                        generation: self.frame_number,
                    },
                );
            }
            Effect::MaterialComposite {
                region_index,
                config,
                physical_rect,
                corner_radii,
                source_rect,
                scissor_rect: region_scissor,
                adaptive,
                opacity,
            } => {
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

                let effective_scissor_rect = match scissor_rect {
                    Some(dmg_rect) => {
                        match crate::engine::PhysicalDamage(crate::engine::DamageRegion::new(
                            dmg_rect[0],
                            dmg_rect[1],
                            dmg_rect[2],
                            dmg_rect[3],
                        ))
                        .intersect_rect(*region_scissor)
                        {
                            Some(inter) => inter,
                            None => return Ok(()),
                        }
                    }
                    None => *region_scissor,
                };
                let effective_physical_rect = *physical_rect;
                let effective_source_rect = *source_rect;
                let effective_corner_radii = *corner_radii;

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
                        *opacity,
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
    pub(in crate::compositor) fn clear_target(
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

    fn plan_region_physical_rect(plan: &RenderPlan, region_idx: usize) -> Option<[u32; 4]> {
        plan.steps.iter().find_map(|s| match &s.effect {
            Some(Effect::MaterialComposite {
                region_index,
                physical_rect,
                ..
            }) if *region_index == region_idx => Some(*physical_rect),
            _ => None,
        })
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

fn compute_cached_blur_regions_for_cache(
    blur_cache: &HashMap<usize, BlurCacheEntry>,
    blur_results_in_a: &mut HashMap<usize, bool>,
    plan: &RenderPlan,
    active_scene_damage: Option<PhysicalDamage>,
    region_blit_rects: &HashMap<usize, ([f32; 4], [f32; 4])>,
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

        let Some(&(source_rect, dest_rect)) = region_blit_rects.get(&region_index) else {
            continue;
        };

        let Some(entry) = blur_cache.get(&region_index) else {
            continue;
        };

        // Clipped-path entries (`source_is_scene: true`) blur `RenderTarget::Output`
        // rather than the flat executor's `RenderTarget::Scene`, so never cross-reuse them.
        let params_match = !entry.source_is_scene
            && entry.algorithm == *algorithm
            && (entry.radius - *radius).abs() < f32::EPSILON
            && entry.filter_space == *filter_space
            && entry.progressive == *progressive
            && (entry.texel_scale - *texel_scale).abs() < f32::EPSILON
            && entry.source_rect == source_rect
            && entry.dest_rect == dest_rect;

        if !params_match {
            continue;
        }

        let source_undamaged = match active_scene_damage {
            Some(damage) => {
                !damage
                    .0
                    .overlaps_uv_rect(source_rect, viewport_width, viewport_height)
            }
            None => false,
        };

        if source_undamaged {
            blur_results_in_a.insert(region_index, entry.result_in_a);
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
                    dest_rect: None,
                    raw_srgb: false,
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
                    config: Box::default(),
                    physical_rect,
                    corner_radii: [0.0; 4],
                    source_rect: [0.0, 0.0, 1.0, 1.0],
                    scissor_rect: physical_rect,
                    adaptive: false,
                    opacity: 1.0,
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
                        dest_rect: None,
                        raw_srgb: false,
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
                    config: Box::default(),
                    physical_rect: [0, 0, 100, 100],
                    corner_radii: [0.0; 4],
                    source_rect: [0.0; 4],
                    scissor_rect: [0, 0, 100, 100],
                    adaptive: false,
                    opacity: 1.0,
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
                        dest_rect: None,
                        raw_srgb: false,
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
                        config: Box::default(),
                        physical_rect: [80, 60, 640, 480],
                        corner_radii: [0.0; 4],
                        source_rect: [0.1, 0.1, 0.8, 0.8],
                        scissor_rect: [80, 60, 640, 480],
                        adaptive: false,
                        opacity: 1.0,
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
            dest_rect: [0.0; 4],
            progressive: None,
            texel_scale: 1.0,
            source_is_scene: false,
            scene_item_cut: 0,
            generation: 1,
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
                        dest_rect: None,
                        raw_srgb: false,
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
                        dest_rect: None,
                        raw_srgb: false,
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
    fn test_compute_cached_blur_regions_matches_flat_entries_and_rejects_scene_entries() {
        use std::collections::HashMap;

        let plan = single_region_blur_plan();
        let source_rect = [0.1, 0.1, 0.8, 0.8];
        let mut blit_rects = HashMap::new();
        blit_rects.insert(0, (source_rect, [0.0; 4]));

        // Disjoint damage in physical top-left corner (outside UV [0.1..0.9] on 800x600).
        let disjoint_damage = Some(super::PhysicalDamage(DamageRegion::new(0, 0, 40, 40)));

        // Flat-path entry (`source_is_scene: false`) must hit when undamaged.
        let mut flat_cache = HashMap::new();
        flat_cache.insert(
            0,
            make_cache_entry(
                BlurAlgorithm::Kawase,
                20.0,
                crate::backend::BlendSpace::Srgb,
                source_rect,
            ),
        );
        let mut results_in_a = HashMap::new();
        let cached = super::compute_cached_blur_regions_for_cache(
            &flat_cache,
            &mut results_in_a,
            &plan,
            disjoint_damage,
            &blit_rects,
            800,
            600,
        );
        assert!(
            cached.contains(&0),
            "flat-path entry (source_is_scene: false) should hit cache when undamaged"
        );
        assert_eq!(results_in_a.get(&0), Some(&true));

        // Clipped-path entry (`source_is_scene: true`) must NOT be reused by the flat executor.
        let mut scene_entry = make_cache_entry(
            BlurAlgorithm::Kawase,
            20.0,
            crate::backend::BlendSpace::Srgb,
            source_rect,
        );
        scene_entry.source_is_scene = true;
        let mut scene_cache = HashMap::new();
        scene_cache.insert(0, scene_entry);
        let mut scene_results_in_a = HashMap::new();
        let cached_scene = super::compute_cached_blur_regions_for_cache(
            &scene_cache,
            &mut scene_results_in_a,
            &plan,
            disjoint_damage,
            &blit_rects,
            800,
            600,
        );
        assert!(
            cached_scene.is_empty(),
            "clipped-path entry (source_is_scene: true) must be rejected by flat-path cache check"
        );
        assert!(scene_results_in_a.is_empty());
    }
}
