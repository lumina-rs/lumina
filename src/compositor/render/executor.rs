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

use std::collections::HashMap;

use crate::backend::pipelines::{BlitCopyParams, BlurPassParams, FeedbackPassParams, KawasePipeline, SdfPushConstants};
use crate::compositor::config::BlurAlgorithm;
use crate::compositor::error::CompositorError;
use crate::compositor::state::SortedRenderData;
use crate::compositor::Compositor;

#[cfg(feature = "text")]
use crate::compositor::render::TextBatchRange;
#[cfg(feature = "text")]
use crate::compositor::state::RenderBatch;

use super::{simple, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

#[cfg(feature = "text")]
use super::feedback;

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
    /// Push constants for SDF pipeline.
    pub push_constants: SdfPushConstants,
    /// Clear color for the frame.
    pub clear_color: wgpu::Color,
    /// Optional texture bind group for textured quads.
    pub texture: Option<&'a wgpu::BindGroup>,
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

        // Clear blur result tracking for this frame
        self.state.blur_results_in_a.clear();

        // Track batch rendering state across steps
        #[cfg(feature = "text")]
        let mut text_range_idx = 0;
        #[cfg(feature = "text")]
        let mut vibrant_range_idx = 0;

        // Note: text_ranges are accessed directly in render_content via ctx.text_ranges

        for step in &plan.steps {
            self.execute_step(
                device,
                queue,
                encoder,
                output,
                step,
                ctx,
                width,
                height,
                scale,
                #[cfg(feature = "text")]
                &mut text_range_idx,
                #[cfg(feature = "text")]
                &mut vibrant_range_idx,
            )?;
        }

        Ok(())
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
        width: u32,
        height: u32,
        scale: f32,
        #[cfg(feature = "text")] text_range_idx: &mut usize,
        #[cfg(feature = "text")] vibrant_range_idx: &mut usize,
    ) -> Result<(), CompositorError> {
        // Resolve target texture view
        let target_view = self.resolve_target(&step.target, output)?;

        // Render content if specified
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
                width,
                height,
                scale,
                #[cfg(feature = "text")]
                text_range_idx,
                #[cfg(feature = "text")]
                vibrant_range_idx,
            )?;
        }

        // Apply effect if specified
        if let Some(ref effect) = step.effect {
            self.apply_effect(
                device,
                queue,
                encoder,
                output,
                &target_view,
                effect,
                step.load_op,
                width,
                height,
            )?;
        }

        // Handle case where step has neither content nor effect (just clear)
        if step.content.is_none() && step.effect.is_none() {
            if let LoadOp::Clear(color) = step.load_op {
                self.clear_target(encoder, &target_view, color)?;
            }
        }

        Ok(())
    }

    /// Resolves a render target to an actual texture view.
    fn resolve_target(
        &self,
        target: &RenderTarget,
        output: &wgpu::TextureView,
    ) -> Result<wgpu::TextureView, CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

        match target {
            RenderTarget::Output => Ok(output.clone()),
            RenderTarget::Scene => Ok(resources.render_targets.scene.view.clone()),
            RenderTarget::Feedback(buffer) => {
                if *buffer == 0 {
                    resources
                        .feedback_view_a
                        .as_ref()
                        .cloned()
                        .ok_or_else(|| CompositorError::RenderFailed("Feedback A not initialized".to_string()))
                } else {
                    resources
                        .feedback_view_b
                        .as_ref()
                        .cloned()
                        .ok_or_else(|| CompositorError::RenderFailed("Feedback B not initialized".to_string()))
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
        width: u32,
        height: u32,
        scale: f32,
        #[cfg(feature = "text")] text_range_idx: &mut usize,
        #[cfg(feature = "text")] vibrant_range_idx: &mut usize,
    ) -> Result<(), CompositorError> {
        // Handle SolidRegions special case - renders from solid_region_buffer
        if let super::ContentSelector::SolidRegions { count } = selector {
            if *count > 0 {
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let clear = matches!(load_op, LoadOp::Clear(_));
                let clear_color = if let LoadOp::Clear(color) = load_op {
                    color
                } else {
                    wgpu::Color::TRANSPARENT
                };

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
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                render_pass.set_pipeline(resources.sdf_pipeline.pipeline());
                render_pass.set_push_constants(
                    wgpu::ShaderStages::VERTEX_FRAGMENT,
                    0,
                    ctx.push_constants.as_bytes(),
                );
                render_pass.set_bind_group(0, resources.sdf_pipeline.dummy_texture_bind_group(), &[]);
                render_pass.set_bind_group(1, &resources.materials_gradients_bind_group, &[]);
                render_pass.set_vertex_buffer(0, resources.sdf_pipeline.vertex_buffer().slice(..));
                render_pass.set_vertex_buffer(1, resources.solid_region_buffer.slice());
                render_pass.draw(0..6, 0..*count);
            } else if matches!(load_op, LoadOp::Clear(_)) {
                // Clear even if no solid regions
                if let LoadOp::Clear(color) = load_op {
                    self.clear_target(encoder, target, color)?;
                }
            }
            return Ok(());
        }

        // Select batches based on selector
        #[cfg(feature = "text")]
        let batches = ctx.sorted_data.select_batches(selector, &ctx.text_ranges);

        #[cfg(not(feature = "text"))]
        let _ = selector; // Suppress unused warning

        let mut is_first = true;
        let is_feedback_target = matches!(target_type, RenderTarget::Feedback(_));

        #[cfg(feature = "text")]
        for batch_ref in &batches {
            match batch_ref.batch {
                RenderBatch::Quads { start, count } => {
                    if is_feedback_target {
                        // Render to feedback target
                        let current_buffer = self.state.feedback_buffer_index;
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        feedback::render_quad_batch_to_feedback_target(
                            resources,
                            encoder,
                            current_buffer,
                            *start,
                            *count,
                            &ctx.push_constants,
                            ctx.texture,
                        )?;
                    } else {
                        // Render to output/scene
                        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                        simple::render_quad_batch(
                            resources,
                            encoder,
                            target,
                            *start,
                            *count,
                            ctx.clear_color,
                            &ctx.push_constants,
                            is_first,
                            ctx.texture,
                            None, // TODO: damage
                            scale,
                            width,
                            height,
                        )?;
                    }
                    is_first = false;
                }
                RenderBatch::Text(_) => {
                    if let Some(range) = &batch_ref.text_range {
                        let (start, count) = *range;
                        if count > 0 {
                            if is_feedback_target {
                                let current_buffer = self.state.feedback_buffer_index;
                                let stored_queue = self.state.stored_queue.clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                feedback::render_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    current_buffer,
                                    start,
                                    count,
                                    width,
                                    height,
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
                                let stored_queue = self.state.stored_queue.clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                feedback::render_styled_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    current_buffer,
                                    start,
                                    count,
                                    width,
                                    height,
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
                RenderBatch::VibrantText(texts) => {
                    if let Some(range) = &batch_ref.vibrant_range {
                        let (start, count) = *range;
                        if count > 0 {
                            // Get config from first text item
                            let config = texts.first()
                                .and_then(|t| t.vibrant)
                                .unwrap_or_default();

                            if is_feedback_target {
                                // Blit current target to scene for backdrop sampling
                                let current_buffer = self.state.feedback_buffer_index;
                                let target_view = self.get_feedback_target_view()?;
                                self.blit_output_to_scene(device, queue, encoder, &target_view, width, height)?;

                                let stored_queue = self.state.stored_queue.clone()
                                    .ok_or(CompositorError::NotInitialized)?;
                                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                                feedback::render_vibrant_text_instance_range_to_feedback_target(
                                    resources,
                                    &stored_queue,
                                    device,
                                    encoder,
                                    current_buffer,
                                    start,
                                    count,
                                    &config,
                                    width,
                                    height,
                                )?;
                            } else {
                                // Blit output to scene for backdrop sampling
                                self.blit_output_to_scene(device, queue, encoder, target, width, height)?;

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
                                )?;
                            }
                            is_first = false;
                        }
                    }
                    *vibrant_range_idx += 1;
                }
                RenderBatch::TextureQuad { target_index, dest_rect, opacity, corner_radii, content_size, .. } => {
                    let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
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
                            clear: is_first,
                        },
                    );
                    is_first = false;
                }
            }
        }

        // Non-text path: just render quads
        #[cfg(not(feature = "text"))]
        {
            let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
            let count = resources.background_buffer.len();
            if count > 0 {
                simple::render_quad_batch(
                    resources,
                    encoder,
                    target,
                    0,
                    count as u32,
                    ctx.clear_color,
                    &ctx.push_constants,
                    true,
                    ctx.texture,
                    None,
                    scale,
                    width,
                    height,
                )?;
            }
        }

        // Clear if nothing was rendered
        if is_first {
            if let LoadOp::Clear(color) = load_op {
                self.clear_target(encoder, target, color)?;
            }
        }

        Ok(())
    }

    /// Applies an effect to a target.
    #[allow(clippy::too_many_arguments)]
    fn apply_effect(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        target: &wgpu::TextureView,
        effect: &Effect,
        load_op: LoadOp,
        width: u32,
        height: u32,
    ) -> Result<(), CompositorError> {
        match effect {
            Effect::FeedbackTransform { source, config } => {
                let source_view = self.resolve_target(source, output)?;
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let feedback_pipeline = resources
                    .feedback_pipeline
                    .as_ref()
                    .ok_or_else(|| CompositorError::RenderFailed("Feedback pipeline not initialized".to_string()))?;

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
            Effect::Blit { source, source_rect } => {
                let source_view = self.resolve_target(source, output)?;
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;

                let clear = matches!(load_op, LoadOp::Clear(_));
                resources.blit_pipeline.encode_copy_isolated(
                    encoder,
                    queue,
                    device,
                    &BlitCopyParams {
                        source: &source_view,
                        target,
                        viewport_width: width,
                        viewport_height: height,
                        tint: [1.0, 1.0, 1.0, 1.0],
                        clear,
                        scissor_rect: None,
                        source_rect: *source_rect,
                        corner_radii: [0.0; 4],
                    },
                );
            }
            Effect::Blur { source, algorithm, radius, linear_space } => {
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
                let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                let pool = resources
                    .region_blur_pool
                    .as_ref()
                    .ok_or(CompositorError::NotInitialized)?;
                let (blur_width, blur_height) = pool.size();
                let blur_a = pool.blur_a_view(region_index);
                let blur_b = pool.blur_b_view(region_index);

                // Helper closure to apply Kawase blur
                let apply_kawase = |encoder: &mut wgpu::CommandEncoder, resources: &crate::compositor::resources::CompositorResources| -> bool {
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
                            *linear_space,
                        )
                    } else {
                        log::warn!("No Kawase pipeline available - backdrop blur disabled");
                        true // No blur applied, result stays in A
                    }
                };

                let result_in_a = match algorithm {
                    BlurAlgorithm::Gaussian => {
                        if let Some(ref blur_pipeline) = resources.blur_pipeline {
                            blur_pipeline.encode_horizontal_pass(
                                encoder,
                                queue,
                                device,
                                &BlurPassParams {
                                    source: blur_a,
                                    target: blur_b,
                                    width: blur_width,
                                    height: blur_height,
                                    sigma: *radius,
                                },
                            );
                            blur_pipeline.encode_vertical_pass(
                                encoder,
                                queue,
                                device,
                                &BlurPassParams {
                                    source: blur_b,
                                    target: blur_a,
                                    width: blur_width,
                                    height: blur_height,
                                    sigma: *radius,
                                },
                            );
                            true // Gaussian result ends in A (H: A→B, V: B→A)
                        } else {
                            // Fall back to Kawase
                            log::debug!("Gaussian blur pipeline not available, falling back to Kawase");
                            apply_kawase(encoder, resources)
                        }
                    }
                    BlurAlgorithm::Kawase | BlurAlgorithm::DualFilter => {
                        // Use Kawase for both (DualFilter falls back to Kawase in per-region mode)
                        apply_kawase(encoder, resources)
                    }
                };

                // Track which buffer has the result for this region
                // Ensure we have enough slots
                while self.state.blur_results_in_a.len() <= region_index {
                    self.state.blur_results_in_a.push(true);
                }
                self.state.blur_results_in_a[region_index] = result_in_a;
            }
            Effect::MaterialComposite {
                source: _,
                region_index,
                config,
                physical_rect,
                corner_radii,
                source_rect,
                scissor_rect,
                adaptive,
            } => {
                // Get which blur buffer has the result for this region
                let blur_result_in_a = self
                    .state
                    .blur_results_in_a
                    .get(*region_index)
                    .copied()
                    .unwrap_or(true);

                if *adaptive {
                    // Adaptive path: use temporal composite with history blending
                    let resources = self
                        .resources
                        .as_mut()
                        .ok_or(CompositorError::NotInitialized)?;
                    let adaptive_config = config
                        .adaptive
                        .as_ref()
                        .ok_or(CompositorError::RenderFailed(
                            "MaterialComposite marked adaptive but config.adaptive is None".to_string(),
                        ))?;
                    super::composite::composite_region_adaptive(
                        resources,
                        (width, height),
                        device,
                        queue,
                        encoder,
                        target,
                        *region_index,
                        blur_result_in_a,
                        config,
                        adaptive_config,
                        *source_rect,
                        *scissor_rect,
                        *corner_radii,
                    )?;
                } else {
                    // Standard path: single-sample vibrancy
                    let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
                    super::composite::composite_region_standard(
                        resources,
                        (width, height),
                        device,
                        queue,
                        encoder,
                        target,
                        *region_index,
                        blur_result_in_a,
                        config,
                        *source_rect,
                        *physical_rect,
                        *corner_radii,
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
        });
        Ok(())
    }

    /// Gets the current feedback target view (opposite of current buffer).
    #[cfg(feature = "text")]
    fn get_feedback_target_view(&self) -> Result<wgpu::TextureView, CompositorError> {
        let resources = self.resources.as_ref().ok_or(CompositorError::NotInitialized)?;
        let current_buffer = self.state.feedback_buffer_index;
        if current_buffer == 0 {
            resources
                .feedback_view_b
                .as_ref()
                .cloned()
                .ok_or_else(|| CompositorError::RenderFailed("Feedback B not initialized".to_string()))
        } else {
            resources
                .feedback_view_a
                .as_ref()
                .cloned()
                .ok_or_else(|| CompositorError::RenderFailed("Feedback A not initialized".to_string()))
        }
    }
}
