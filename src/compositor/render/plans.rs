//! Plan builders for the unified render pipeline.
//!
//! This module contains the plan builder methods that create [`RenderPlan`]s
//! based on render configuration. Each builder produces an optimal plan for
//! its scenario.
//!
//! # Plan Builders
//!
//! - [`plan_simple`](Compositor::plan_simple) - Single pass, all content to output
//! - [`plan_feedback`](Compositor::plan_feedback) - Transform + render + blit for feedback effects
//! - [`plan_backdrop`](Compositor::plan_backdrop) - Multi-pass blur with per-region material effects

use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::region_blur_pool::ExpandedRect;
use crate::compositor::state::SortedRenderData;
use crate::compositor::Compositor;

use super::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

/// Configuration for building a render plan.
///
/// Contains all the parameters needed to select and build the appropriate plan.
#[derive(Debug, Clone)]
pub struct PlanConfig<'a> {
    /// Clear color for the frame.
    pub clear_color: wgpu::Color,
    /// Optional backdrop configuration.
    pub backdrop: Option<BackdropPlanConfig<'a>>,
}

/// Backdrop-specific plan configuration.
#[derive(Debug, Clone)]
pub struct BackdropPlanConfig<'a> {
    /// Backdrop regions to render.
    pub regions: &'a [BackdropRegion],
    /// Current frame time for animated effects.
    pub time: f32,
    /// Number of solid region quads (for solid backdrop path).
    /// If > 0 and any region has reduced_transparency, uses solid backdrop.
    pub solid_region_count: u32,
}

impl Compositor {
    /// Builds a render plan based on request configuration.
    ///
    /// Automatically selects the appropriate plan builder based on:
    /// - Feedback enabled → `plan_feedback`
    /// - Otherwise → `plan_simple`
    ///
    /// For plans with backdrop effects, use [`build_render_plan`](Self::build_render_plan) instead.
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color for the frame
    /// * `sorted_data` - Pre-sorted render data (quads + text batches)
    ///
    /// # Returns
    ///
    /// A `RenderPlan` ready for execution via [`execute_plan`](Self::execute_plan).
    pub(crate) fn build_plan(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
    ) -> RenderPlan {
        if self.state.feedback_config.is_some() {
            self.plan_feedback(clear_color, sorted_data)
        } else {
            self.plan_simple(clear_color, sorted_data)
        }
    }

    /// Builds a render plan supporting all configurations.
    ///
    /// Automatically selects the appropriate plan builder based on:
    /// - Backdrop with reduced_transparency → `plan_solid_backdrop`
    /// - Backdrop + Feedback → `plan_backdrop_with_feedback`
    /// - Backdrop only → `plan_backdrop`
    /// - Feedback only → `plan_feedback`
    /// - Otherwise → `plan_simple`
    ///
    /// # Arguments
    ///
    /// * `sorted_data` - Pre-sorted render data (quads + text batches)
    /// * `config` - Plan configuration including clear color and optional backdrop
    ///
    /// # Returns
    ///
    /// A `RenderPlan` ready for execution via [`execute_plan`](Self::execute_plan).
    pub(crate) fn build_render_plan(
        &self,
        sorted_data: &SortedRenderData,
        config: &PlanConfig,
    ) -> RenderPlan {
        let has_feedback = self.state.feedback_config.is_some();

        match &config.backdrop {
            Some(backdrop) => {
                // Check if any region has reduced_transparency
                let any_reduced_transparency = backdrop
                    .regions
                    .iter()
                    .any(|r| r.config.reduced_transparency);

                if any_reduced_transparency && backdrop.solid_region_count > 0 {
                    // Solid backdrop path (accessibility)
                    self.plan_solid_backdrop(
                        config.clear_color,
                        sorted_data,
                        backdrop.solid_region_count,
                    )
                } else if has_feedback {
                    // Backdrop + Feedback (new capability!)
                    self.plan_backdrop_with_feedback(
                        config.clear_color,
                        sorted_data,
                        backdrop.regions,
                        backdrop.time,
                    )
                } else {
                    // Backdrop only
                    self.plan_backdrop(
                        config.clear_color,
                        sorted_data,
                        backdrop.regions,
                        backdrop.time,
                    )
                }
            }
            None => {
                // No backdrop
                if has_feedback {
                    self.plan_feedback(config.clear_color, sorted_data)
                } else {
                    self.plan_simple(config.clear_color, sorted_data)
                }
            }
        }
    }

    /// Builds the simplest possible render plan.
    ///
    /// Creates a single-step plan that renders all content to the output target.
    /// This is the fast path for frames without feedback or backdrop effects.
    ///
    /// # Plan Structure
    ///
    /// ```text
    /// RenderPlan (1 step):
    ///   0. All content to output → Output [content: All]
    /// ```
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    pub(crate) fn plan_simple(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
    ) -> RenderPlan {
        RenderPlan {
            steps: vec![RenderStep {
                label: "Simple: All content to output",
                target: RenderTarget::Output,
                content: Some(ContentSelector::All),
                effect: None,
                load_op: LoadOp::Clear(clear_color),
            }],
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        }
    }

    /// Builds a render plan with feedback effects.
    ///
    /// Creates a three-step plan that:
    /// 1. Transforms the previous frame's feedback buffer (zoom, rotate, warp, fade)
    /// 2. Renders current frame content on top of the transformed feedback
    /// 3. Blits the result to the output
    ///
    /// # Plan Structure
    ///
    /// ```text
    /// RenderPlan (3 steps):
    ///   0. Feedback: Transform previous → Feedback(target) [effect: FeedbackTransform]
    ///   1. Feedback: Render content → Feedback(target) [content: All]
    ///   2. Feedback: Blit to output → Output [effect: Blit]
    /// ```
    ///
    /// # Buffer Management
    ///
    /// Feedback uses ping-pong buffers (A and B):
    /// - Current frame reads from buffer at `feedback_buffer_index`
    /// - Renders to the opposite buffer (target)
    /// - After execution, caller swaps the index
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color (used for initial clear if needed)
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    pub(crate) fn plan_feedback(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
    ) -> RenderPlan {
        let config = self.state.feedback_config.expect("plan_feedback called without feedback config");
        let current_buffer = self.state.feedback_buffer_index as u8;
        let target_buffer = 1 - current_buffer;

        // Determine load operation based on whether feedback needs initial clear
        let transform_load_op = if self.state.feedback_needs_clear {
            LoadOp::Clear(clear_color)
        } else {
            LoadOp::Load
        };

        RenderPlan {
            steps: vec![
                // Step 1: Transform previous frame into target buffer
                RenderStep {
                    label: "Feedback: Transform previous",
                    target: RenderTarget::Feedback(target_buffer),
                    content: None,
                    effect: Some(Effect::FeedbackTransform {
                        source: RenderTarget::Feedback(current_buffer),
                        config,
                    }),
                    load_op: transform_load_op,
                },
                // Step 2: Render new content on top
                RenderStep {
                    label: "Feedback: Render content",
                    target: RenderTarget::Feedback(target_buffer),
                    content: Some(ContentSelector::All),
                    effect: None,
                    load_op: LoadOp::Load,
                },
                // Step 3: Blit to output
                RenderStep {
                    label: "Feedback: Blit to output",
                    target: RenderTarget::Output,
                    content: None,
                    effect: Some(Effect::Blit {
                        source: RenderTarget::Feedback(target_buffer),
                        source_rect: None, // Full texture
                    }),
                    load_op: LoadOp::Load,
                },
            ],
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        }
    }

    /// Builds a render plan for backdrop blur effects.
    ///
    /// Creates a multi-step plan that:
    /// 1. Renders background content to output and scene texture
    /// 2. For each backdrop region: blits, blurs, and composites
    /// 3. Renders foreground content on top
    ///
    /// # Plan Structure (single region example)
    ///
    /// ```text
    /// RenderPlan (6 steps):
    ///   0. Backdrop: Background to output → Output [content: BelowContentBoundary]
    ///   1. Backdrop: Background to scene → Scene [content: BelowContentBoundary]
    ///   2. Backdrop: Blit region 0 → RegionBlur(0, A) [effect: Blit]
    ///   3. Backdrop: Blur region 0 → RegionBlur(0, A) [effect: Blur]
    ///   4. Backdrop: Composite region 0 → Output [effect: MaterialComposite]
    ///   5. Backdrop: Foreground to output → Output [content: AtOrAboveContentBoundary]
    /// ```
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    /// * `regions` - Backdrop regions with blur configuration
    /// * `time` - Current frame time for animated effects
    pub(crate) fn plan_backdrop(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
        regions: &[BackdropRegion],
        time: f32,
    ) -> RenderPlan {
        let scale = self.state.scale_factor;
        let (width, height) = self.state.physical_size;
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        let mut steps = Vec::new();

        // Step 1: Background to output
        steps.push(RenderStep {
            label: "Backdrop: Background to output",
            target: RenderTarget::Output,
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Clear(clear_color),
        });

        // Step 2: Background to scene (for blur sampling)
        steps.push(RenderStep {
            label: "Backdrop: Background to scene",
            target: RenderTarget::Scene,
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Clear(clear_color),
        });

        // Steps 3-N: Per-region blur processing
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;

            // Calculate expanded rect with padding for clean blur edges
            let expanded = ExpandedRect::new(
                region.rect,
                config.blur_radius,
                (logical_width, logical_height),
            );

            // Source UV rect for blitting from scene
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));

            // Blit scene region to blur target
            steps.push(RenderStep {
                label: "Backdrop: Blit region to blur",
                target: RenderTarget::RegionBlur { region: i, buffer: 0 },
                content: None,
                effect: Some(Effect::Blit {
                    source: RenderTarget::Scene,
                    source_rect: Some(source_uv),
                }),
                load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
            });

            // Apply blur (ping-pongs internally)
            steps.push(RenderStep {
                label: "Backdrop: Blur region",
                target: RenderTarget::RegionBlur { region: i, buffer: 0 },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::RegionBlur { region: i, buffer: 0 },
                    algorithm: config.algorithm,
                    radius: config.blur_radius,
                    linear_space: config.linear_space,
                }),
                load_op: LoadOp::Load,
            });

            // Calculate physical rect and scissor for composite
            let (rx, ry, rw, rh) = region.bounds();
            let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            // Calculate scissor rect - expanded when displacement is enabled
            let scissor_rect = if config.displacement_strength > 0.001 {
                let effective_strength = config.displacement_strength.max(config.displacement_edge_strength);
                let max_uv_displacement = effective_strength
                    * config.displacement_ior.max(1.0);
                let region_size = rw.max(rh);
                let displacement_padding = (region_size * max_uv_displacement).ceil() + 8.0;
                let padding = displacement_padding * scale;

                let sx = (physical_rect_f[0] - padding).max(0.0);
                let sy = (physical_rect_f[1] - padding).max(0.0);
                let sr = (physical_rect_f[0] + physical_rect_f[2] + padding).min(width as f32);
                let sb = (physical_rect_f[1] + physical_rect_f[3] + padding).min(height as f32);
                [sx as u32, sy as u32, (sr - sx).ceil() as u32, (sb - sy).ceil() as u32]
            } else {
                physical_rect
            };

            // Calculate adjusted source_rect for proper UV mapping
            let scissor_rect_f = [
                scissor_rect[0] as f32,
                scissor_rect[1] as f32,
                scissor_rect[2] as f32,
                scissor_rect[3] as f32,
            ];
            let adjusted_source_rect = expanded
                .adjusted_source_rect_for_scissor(scissor_rect_f, (width as f32, height as f32));

            // Physical corner radii
            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Composite to output with material effects
            steps.push(RenderStep {
                label: "Backdrop: Composite region",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::MaterialComposite {
                    source: RenderTarget::RegionBlur { region: i, buffer: 0 },
                    region_index: i,
                    config: config.clone(),
                    physical_rect,
                    corner_radii: physical_corner_radii,
                    source_rect: adjusted_source_rect,
                    scissor_rect,
                    adaptive: config.adaptive.is_some(),
                    shape_type: region.shape_type,
                }),
                load_op: LoadOp::Load,
            });
        }

        // Final step: Foreground to output
        steps.push(RenderStep {
            label: "Backdrop: Foreground to output",
            target: RenderTarget::Output,
            content: Some(ContentSelector::AtOrAboveContentBoundary),
            effect: None,
            load_op: LoadOp::Load,
        });

        // Suppress unused warnings (used for animated effects in uniforms)
        let _ = time;
        let _ = sorted_data;

        RenderPlan {
            steps,
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        }
    }

    /// Builds a render plan for solid backdrop (accessibility path).
    ///
    /// Creates a plan that renders solid-colored quads instead of blur effects.
    /// Used when `reduced_transparency` is enabled on backdrop regions, providing
    /// an accessible alternative for users who prefer reduced visual effects.
    ///
    /// # Plan Structure
    ///
    /// ```text
    /// RenderPlan (3 steps):
    ///   0. SolidBackdrop: Background to output → Output [content: BelowContentBoundary]
    ///   1. SolidBackdrop: Solid regions → Output [content: SolidRegions(count)]
    ///   2. SolidBackdrop: Foreground to output → Output [content: AtOrAboveContentBoundary]
    /// ```
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    /// * `solid_region_count` - Number of solid region quads (pre-uploaded to solid_region_buffer)
    pub(crate) fn plan_solid_backdrop(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
        solid_region_count: u32,
    ) -> RenderPlan {
        // Suppress unused warning (min_z/max_z used for plan metadata)
        let _ = sorted_data;

        RenderPlan {
            steps: vec![
                // Step 1: Background content
                RenderStep {
                    label: "SolidBackdrop: Background to output",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::BelowContentBoundary),
                    effect: None,
                    load_op: LoadOp::Clear(clear_color),
                },
                // Step 2: Solid region quads
                RenderStep {
                    label: "SolidBackdrop: Solid regions",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::SolidRegions {
                        count: solid_region_count,
                    }),
                    effect: None,
                    load_op: LoadOp::Load,
                },
                // Step 3: Foreground content
                RenderStep {
                    label: "SolidBackdrop: Foreground to output",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::AtOrAboveContentBoundary),
                    effect: None,
                    load_op: LoadOp::Load,
                },
            ],
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        }
    }

    /// Builds a render plan combining feedback effects with backdrop blur.
    ///
    /// This is a new capability that was previously impossible - feedback and backdrop
    /// were mutually exclusive. The plan renders content to the feedback buffer with
    /// backdrop blur regions applied.
    ///
    /// # Plan Structure (single region example)
    ///
    /// ```text
    /// RenderPlan (9 steps):
    ///   0. Transform previous → Feedback(target) [effect: FeedbackTransform]
    ///   1. Background to feedback → Feedback(target) [content: BelowContentBoundary]
    ///   2. Background to scene → Scene [content: BelowContentBoundary]
    ///   3. Blit region to blur → RegionBlur(0, A) [effect: Blit]
    ///   4. Blur region → RegionBlur(0, A) [effect: Blur]
    ///   5. Composite region → Feedback(target) [effect: MaterialComposite]
    ///   6. Foreground to feedback → Feedback(target) [content: AtOrAboveContentBoundary]
    ///   7. Blit to output → Output [effect: Blit]
    /// ```
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background clear color
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    /// * `regions` - Backdrop regions with blur configuration
    /// * `time` - Current frame time for animated effects
    pub(crate) fn plan_backdrop_with_feedback(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
        regions: &[BackdropRegion],
        time: f32,
    ) -> RenderPlan {
        let scale = self.state.scale_factor;
        let (width, height) = self.state.physical_size;
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        let config = self.state.feedback_config.expect("plan_backdrop_with_feedback called without feedback config");
        let current_buffer = self.state.feedback_buffer_index as u8;
        let target_buffer = 1 - current_buffer;

        // Determine load operation for transform step
        let transform_load_op = if self.state.feedback_needs_clear {
            LoadOp::Clear(clear_color)
        } else {
            LoadOp::Load
        };

        let mut steps = Vec::new();

        // Step 1: Transform previous frame's feedback
        steps.push(RenderStep {
            label: "FeedbackBackdrop: Transform previous",
            target: RenderTarget::Feedback(target_buffer),
            content: None,
            effect: Some(Effect::FeedbackTransform {
                source: RenderTarget::Feedback(current_buffer),
                config,
            }),
            load_op: transform_load_op,
        });

        // Step 2: Background to feedback buffer
        steps.push(RenderStep {
            label: "FeedbackBackdrop: Background to feedback",
            target: RenderTarget::Feedback(target_buffer),
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Load,
        });

        // Step 3: Background to scene (for blur sampling)
        steps.push(RenderStep {
            label: "FeedbackBackdrop: Background to scene",
            target: RenderTarget::Scene,
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Clear(clear_color),
        });

        // Steps 4-N: Per-region blur processing (same as plan_backdrop but composite to feedback)
        for (i, region) in regions.iter().enumerate() {
            let config = &region.config;

            // Calculate expanded rect with padding
            let expanded = ExpandedRect::new(
                region.rect,
                config.blur_radius,
                (logical_width, logical_height),
            );

            // Source UV rect for blitting from scene
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));

            // Blit scene region to blur target
            steps.push(RenderStep {
                label: "FeedbackBackdrop: Blit region to blur",
                target: RenderTarget::RegionBlur { region: i, buffer: 0 },
                content: None,
                effect: Some(Effect::Blit {
                    source: RenderTarget::Scene,
                    source_rect: Some(source_uv),
                }),
                load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
            });

            // Apply blur
            steps.push(RenderStep {
                label: "FeedbackBackdrop: Blur region",
                target: RenderTarget::RegionBlur { region: i, buffer: 0 },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::RegionBlur { region: i, buffer: 0 },
                    algorithm: config.algorithm,
                    radius: config.blur_radius,
                    linear_space: config.linear_space,
                }),
                load_op: LoadOp::Load,
            });

            // Calculate physical rect and scissor
            let (rx, ry, rw, rh) = region.bounds();
            let physical_rect_f = [rx * scale, ry * scale, rw * scale, rh * scale];
            let physical_rect = [
                physical_rect_f[0] as u32,
                physical_rect_f[1] as u32,
                physical_rect_f[2].ceil() as u32,
                physical_rect_f[3].ceil() as u32,
            ];

            let scissor_rect = if config.displacement_strength > 0.001 {
                let effective_strength = config.displacement_strength.max(config.displacement_edge_strength);
                let max_uv_displacement = effective_strength
                    * config.displacement_ior.max(1.0);
                let region_size = rw.max(rh);
                let displacement_padding = (region_size * max_uv_displacement).ceil() + 8.0;
                let padding = displacement_padding * scale;

                let sx = (physical_rect_f[0] - padding).max(0.0);
                let sy = (physical_rect_f[1] - padding).max(0.0);
                let sr = (physical_rect_f[0] + physical_rect_f[2] + padding).min(width as f32);
                let sb = (physical_rect_f[1] + physical_rect_f[3] + padding).min(height as f32);
                [sx as u32, sy as u32, (sr - sx).ceil() as u32, (sb - sy).ceil() as u32]
            } else {
                physical_rect
            };

            let scissor_rect_f = [
                scissor_rect[0] as f32,
                scissor_rect[1] as f32,
                scissor_rect[2] as f32,
                scissor_rect[3] as f32,
            ];
            let adjusted_source_rect = expanded
                .adjusted_source_rect_for_scissor(scissor_rect_f, (width as f32, height as f32));

            let physical_corner_radii = [
                region.corner_radii[0] * scale,
                region.corner_radii[1] * scale,
                region.corner_radii[2] * scale,
                region.corner_radii[3] * scale,
            ];

            // Composite to FEEDBACK buffer (not output)
            steps.push(RenderStep {
                label: "FeedbackBackdrop: Composite region",
                target: RenderTarget::Feedback(target_buffer),
                content: None,
                effect: Some(Effect::MaterialComposite {
                    source: RenderTarget::RegionBlur { region: i, buffer: 0 },
                    region_index: i,
                    config: config.clone(),
                    physical_rect,
                    corner_radii: physical_corner_radii,
                    source_rect: adjusted_source_rect,
                    scissor_rect,
                    adaptive: config.adaptive.is_some(),
                    shape_type: region.shape_type,
                }),
                load_op: LoadOp::Load,
            });
        }

        // Foreground to feedback buffer
        steps.push(RenderStep {
            label: "FeedbackBackdrop: Foreground to feedback",
            target: RenderTarget::Feedback(target_buffer),
            content: Some(ContentSelector::AtOrAboveContentBoundary),
            effect: None,
            load_op: LoadOp::Load,
        });

        // Final blit to output
        steps.push(RenderStep {
            label: "FeedbackBackdrop: Blit to output",
            target: RenderTarget::Output,
            content: None,
            effect: Some(Effect::Blit {
                source: RenderTarget::Feedback(target_buffer),
                source_rect: None,
            }),
            load_op: LoadOp::Load,
        });

        // Suppress unused warnings
        let _ = time;
        let _ = sorted_data;

        RenderPlan {
            steps,
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::feedback::FeedbackConfig;

    fn mock_sorted_data() -> SortedRenderData {
        SortedRenderData {
            sorted_quads: vec![],
            batches: vec![],
            min_z: 0.0,
            max_z: 100.0,
        }
    }

    #[test]
    fn test_plan_simple_structure() {
        // Create minimal compositor without GPU resources for testing
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.plan_simple(wgpu::Color::BLACK, &data);

        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].target, RenderTarget::Output);
        assert_eq!(plan.steps[0].content, Some(ContentSelector::All));
        assert!(plan.steps[0].effect.is_none());
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));
        assert_eq!(plan.min_z, 0.0);
        assert_eq!(plan.max_z, 100.0);
    }

    #[test]
    fn test_plan_simple_summary() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.plan_simple(wgpu::Color::RED, &data);
        let summary = plan.summary();

        assert!(summary.contains("1 steps"));
        assert!(summary.contains("Simple: All content to output"));
        assert!(summary.contains("Output"));
        assert!(summary.contains("[content: All]"));
    }

    #[test]
    fn test_build_plan_selects_simple_without_feedback() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.build_plan(wgpu::Color::BLACK, &data);

        // Without feedback, should be simple plan (1 step)
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].label, "Simple: All content to output");
    }

    #[test]
    fn test_plan_feedback_structure() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = false;
        let data = mock_sorted_data();

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data);

        assert_eq!(plan.steps.len(), 3);

        // Step 0: Transform
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(1)); // target is opposite of current (0)
        assert!(plan.steps[0].content.is_none());
        assert!(matches!(plan.steps[0].effect, Some(Effect::FeedbackTransform { .. })));

        // Step 1: Render content
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(1));
        assert_eq!(plan.steps[1].content, Some(ContentSelector::All));
        assert!(plan.steps[1].effect.is_none());

        // Step 2: Blit to output
        assert_eq!(plan.steps[2].target, RenderTarget::Output);
        assert!(plan.steps[2].content.is_none());
        assert!(matches!(plan.steps[2].effect, Some(Effect::Blit { .. })));
    }

    #[test]
    fn test_plan_feedback_respects_buffer_index() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 1; // Current is B
        compositor.state.feedback_needs_clear = false;
        let data = mock_sorted_data();

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data);

        // Should render to buffer 0 (A) since current is 1 (B)
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(0));
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(0));

        // Blit source should be buffer 0
        if let Some(Effect::Blit { source, .. }) = &plan.steps[2].effect {
            assert_eq!(*source, RenderTarget::Feedback(0));
        } else {
            panic!("Expected Blit effect");
        }
    }

    #[test]
    fn test_plan_feedback_clears_when_needed() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = true; // First frame needs clear
        let data = mock_sorted_data();

        let plan = compositor.plan_feedback(wgpu::Color::BLUE, &data);

        // Transform step should clear when feedback_needs_clear is true
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));
    }

    #[test]
    fn test_plan_feedback_loads_when_not_first_frame() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = false; // Subsequent frame
        let data = mock_sorted_data();

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data);

        // Transform step should load (preserve) when not first frame
        assert!(matches!(plan.steps[0].load_op, LoadOp::Load));
    }

    #[test]
    fn test_build_plan_selects_feedback_when_enabled() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        let data = mock_sorted_data();

        let plan = compositor.build_plan(wgpu::Color::BLACK, &data);

        // With feedback enabled, should be feedback plan (3 steps)
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].label, "Feedback: Transform previous");
    }

    #[test]
    fn test_plan_backdrop_structure() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        // Create a test region
        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default(),
            shape_type: 0,
            polygon_id: 0,
            vertex_count: 0,
        }];

        let plan = compositor.plan_backdrop(wgpu::Color::BLACK, &data, &regions, 0.0);

        // Should have 6 steps:
        // 1. Background to output
        // 2. Background to scene
        // 3. Blit region to blur
        // 4. Blur region
        // 5. Composite region
        // 6. Foreground to output
        assert_eq!(plan.steps.len(), 6);

        // Step 0: Background to output
        assert_eq!(plan.steps[0].label, "Backdrop: Background to output");
        assert_eq!(plan.steps[0].target, RenderTarget::Output);
        assert_eq!(plan.steps[0].content, Some(ContentSelector::BelowContentBoundary));

        // Step 1: Background to scene
        assert_eq!(plan.steps[1].label, "Backdrop: Background to scene");
        assert_eq!(plan.steps[1].target, RenderTarget::Scene);

        // Step 2: Blit region to blur
        assert_eq!(plan.steps[2].label, "Backdrop: Blit region to blur");
        assert_eq!(
            plan.steps[2].target,
            RenderTarget::RegionBlur { region: 0, buffer: 0 }
        );
        assert!(matches!(plan.steps[2].effect, Some(Effect::Blit { .. })));

        // Step 3: Blur region
        assert_eq!(plan.steps[3].label, "Backdrop: Blur region");
        assert!(matches!(plan.steps[3].effect, Some(Effect::Blur { .. })));

        // Step 4: Composite region
        assert_eq!(plan.steps[4].label, "Backdrop: Composite region");
        assert!(matches!(
            plan.steps[4].effect,
            Some(Effect::MaterialComposite { .. })
        ));

        // Step 5: Foreground to output
        assert_eq!(plan.steps[5].label, "Backdrop: Foreground to output");
        assert_eq!(plan.steps[5].content, Some(ContentSelector::AtOrAboveContentBoundary));
    }

    #[test]
    fn test_plan_backdrop_multiple_regions() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        // Create two test regions
        let regions = vec![
            BackdropRegion {
                rect: [100.0, 100.0, 200.0, 150.0],
                corner_radii: [10.0, 10.0, 10.0, 10.0],
                config: BackdropConfig::default(),
                shape_type: 0,
                polygon_id: 0,
                vertex_count: 0,
            },
            BackdropRegion {
                rect: [400.0, 200.0, 150.0, 100.0],
                corner_radii: [5.0, 5.0, 5.0, 5.0],
                config: BackdropConfig::default(),
                shape_type: 0,
                polygon_id: 0,
                vertex_count: 0,
            },
        ];

        let plan = compositor.plan_backdrop(wgpu::Color::BLACK, &data, &regions, 0.0);

        // Should have 9 steps:
        // 2 (bg to output + scene) + 3 per region * 2 + 1 (fg to output) = 9
        assert_eq!(plan.steps.len(), 9);

        // Check region indices
        assert_eq!(
            plan.steps[2].target,
            RenderTarget::RegionBlur { region: 0, buffer: 0 }
        );
        assert_eq!(
            plan.steps[5].target,
            RenderTarget::RegionBlur { region: 1, buffer: 0 }
        );
    }

    #[test]
    fn test_plan_solid_backdrop_structure() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.plan_solid_backdrop(wgpu::Color::BLACK, &data, 2);

        // Should have 3 steps: background, solid regions, foreground
        assert_eq!(plan.steps.len(), 3);

        // Step 0: Background to output
        assert_eq!(plan.steps[0].label, "SolidBackdrop: Background to output");
        assert_eq!(plan.steps[0].target, RenderTarget::Output);
        assert_eq!(plan.steps[0].content, Some(ContentSelector::BelowContentBoundary));
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));

        // Step 1: Solid regions
        assert_eq!(plan.steps[1].label, "SolidBackdrop: Solid regions");
        assert_eq!(plan.steps[1].target, RenderTarget::Output);
        assert_eq!(plan.steps[1].content, Some(ContentSelector::SolidRegions { count: 2 }));
        assert!(matches!(plan.steps[1].load_op, LoadOp::Load));

        // Step 2: Foreground to output
        assert_eq!(plan.steps[2].label, "SolidBackdrop: Foreground to output");
        assert_eq!(plan.steps[2].target, RenderTarget::Output);
        assert_eq!(plan.steps[2].content, Some(ContentSelector::AtOrAboveContentBoundary));
        assert!(matches!(plan.steps[2].load_op, LoadOp::Load));
    }

    #[test]
    fn test_plan_solid_backdrop_summary() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.plan_solid_backdrop(wgpu::Color::BLACK, &data, 3);
        let summary = plan.summary();

        assert!(summary.contains("3 steps"));
        assert!(summary.contains("SolidBackdrop: Background to output"));
        assert!(summary.contains("SolidBackdrop: Solid regions"));
        assert!(summary.contains("SolidBackdrop: Foreground to output"));
        assert!(summary.contains("[content: SolidRegions"));
    }

    #[test]
    fn test_plan_backdrop_with_feedback_structure() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = false;
        let data = mock_sorted_data();

        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default(),
            shape_type: 0,
            polygon_id: 0,
            vertex_count: 0,
        }];

        let plan = compositor.plan_backdrop_with_feedback(wgpu::Color::BLACK, &data, &regions, 0.0);

        // Should have 8 steps:
        // 1. FeedbackTransform
        // 2. Background to feedback
        // 3. Background to scene
        // 4. Blit region to blur
        // 5. Blur region
        // 6. Composite region (to feedback)
        // 7. Foreground to feedback
        // 8. Blit to output
        assert_eq!(plan.steps.len(), 8);

        // Step 0: FeedbackTransform
        assert_eq!(plan.steps[0].label, "FeedbackBackdrop: Transform previous");
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(1)); // target is opposite of current (0)
        assert!(matches!(plan.steps[0].effect, Some(Effect::FeedbackTransform { .. })));

        // Step 1: Background to feedback
        assert_eq!(plan.steps[1].label, "FeedbackBackdrop: Background to feedback");
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(1));
        assert_eq!(plan.steps[1].content, Some(ContentSelector::BelowContentBoundary));

        // Step 2: Background to scene
        assert_eq!(plan.steps[2].label, "FeedbackBackdrop: Background to scene");
        assert_eq!(plan.steps[2].target, RenderTarget::Scene);

        // Step 3: Blit region to blur
        assert_eq!(plan.steps[3].label, "FeedbackBackdrop: Blit region to blur");
        assert!(matches!(plan.steps[3].effect, Some(Effect::Blit { .. })));

        // Step 4: Blur region
        assert_eq!(plan.steps[4].label, "FeedbackBackdrop: Blur region");
        assert!(matches!(plan.steps[4].effect, Some(Effect::Blur { .. })));

        // Step 5: Composite region (to FEEDBACK, not output)
        assert_eq!(plan.steps[5].label, "FeedbackBackdrop: Composite region");
        assert_eq!(plan.steps[5].target, RenderTarget::Feedback(1));
        assert!(matches!(plan.steps[5].effect, Some(Effect::MaterialComposite { .. })));

        // Step 6: Foreground to feedback
        assert_eq!(plan.steps[6].label, "FeedbackBackdrop: Foreground to feedback");
        assert_eq!(plan.steps[6].target, RenderTarget::Feedback(1));
        assert_eq!(plan.steps[6].content, Some(ContentSelector::AtOrAboveContentBoundary));

        // Step 7: Blit to output
        assert_eq!(plan.steps[7].label, "FeedbackBackdrop: Blit to output");
        assert_eq!(plan.steps[7].target, RenderTarget::Output);
        assert!(matches!(plan.steps[7].effect, Some(Effect::Blit { .. })));
    }

    #[test]
    fn test_plan_backdrop_with_feedback_multiple_regions() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 1;
        compositor.state.feedback_needs_clear = true;
        let data = mock_sorted_data();

        let regions = vec![
            BackdropRegion {
                rect: [100.0, 100.0, 200.0, 150.0],
                corner_radii: [10.0, 10.0, 10.0, 10.0],
                config: BackdropConfig::default(),
                shape_type: 0,
                polygon_id: 0,
                vertex_count: 0,
            },
            BackdropRegion {
                rect: [400.0, 200.0, 150.0, 100.0],
                corner_radii: [5.0, 5.0, 5.0, 5.0],
                config: BackdropConfig::default(),
                shape_type: 0,
                polygon_id: 0,
                vertex_count: 0,
            },
        ];

        let plan = compositor.plan_backdrop_with_feedback(wgpu::Color::BLACK, &data, &regions, 0.0);

        // Should have 11 steps:
        // 1. FeedbackTransform
        // 2. Background to feedback
        // 3. Background to scene
        // 4-6. Region 0 (blit, blur, composite)
        // 7-9. Region 1 (blit, blur, composite)
        // 10. Foreground to feedback
        // 11. Blit to output
        assert_eq!(plan.steps.len(), 11);

        // Verify target buffer is opposite of current (1) = 0
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(0));
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(0));

        // Verify clear on first frame
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));
    }

    // ===== build_render_plan tests =====

    #[test]
    fn test_build_render_plan_selects_simple() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let config = PlanConfig {
            clear_color: wgpu::Color::BLACK,
            backdrop: None,
        };

        let plan = compositor.build_render_plan(&data, &config);

        // Should select simple plan (1 step)
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.steps[0].label, "Simple: All content to output");
    }

    #[test]
    fn test_build_render_plan_selects_feedback() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        let data = mock_sorted_data();

        let config = PlanConfig {
            clear_color: wgpu::Color::BLACK,
            backdrop: None,
        };

        let plan = compositor.build_render_plan(&data, &config);

        // Should select feedback plan (3 steps)
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].label, "Feedback: Transform previous");
    }

    #[test]
    fn test_build_render_plan_selects_backdrop() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default(),
            shape_type: 0,
            polygon_id: 0,
            vertex_count: 0,
        }];

        let config = PlanConfig {
            clear_color: wgpu::Color::BLACK,
            backdrop: Some(BackdropPlanConfig {
                regions: &regions,
                time: 0.0,
                solid_region_count: 0,
            }),
        };

        let plan = compositor.build_render_plan(&data, &config);

        // Should select backdrop plan (6 steps for 1 region)
        assert_eq!(plan.steps.len(), 6);
        assert_eq!(plan.steps[0].label, "Backdrop: Background to output");
    }

    #[test]
    fn test_build_render_plan_selects_solid_backdrop() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default().with_reduced_transparency(None),
            shape_type: 0,
            polygon_id: 0,
            vertex_count: 0,
        }];

        let config = PlanConfig {
            clear_color: wgpu::Color::BLACK,
            backdrop: Some(BackdropPlanConfig {
                regions: &regions,
                time: 0.0,
                solid_region_count: 1, // Has solid regions
            }),
        };

        let plan = compositor.build_render_plan(&data, &config);

        // Should select solid backdrop plan (3 steps)
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(plan.steps[0].label, "SolidBackdrop: Background to output");
        assert_eq!(plan.steps[1].label, "SolidBackdrop: Solid regions");
    }

    #[test]
    fn test_build_render_plan_selects_backdrop_with_feedback() {
        use crate::compositor::backdrop::BackdropRegion;
        use crate::compositor::config::BackdropConfig;

        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        let data = mock_sorted_data();

        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default(),
            shape_type: 0,
            polygon_id: 0,
            vertex_count: 0,
        }];

        let config = PlanConfig {
            clear_color: wgpu::Color::BLACK,
            backdrop: Some(BackdropPlanConfig {
                regions: &regions,
                time: 0.0,
                solid_region_count: 0,
            }),
        };

        let plan = compositor.build_render_plan(&data, &config);

        // Should select backdrop+feedback plan (8 steps for 1 region)
        assert_eq!(plan.steps.len(), 8);
        assert_eq!(plan.steps[0].label, "FeedbackBackdrop: Transform previous");
        assert_eq!(plan.steps[7].label, "FeedbackBackdrop: Blit to output");
    }
}
