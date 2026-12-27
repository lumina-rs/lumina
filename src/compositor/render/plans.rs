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

use crate::compositor::Compositor;
use crate::compositor::backdrop::BackdropRegion;
use crate::compositor::region_blur_pool::ExpandedRect;
use crate::compositor::state::SortedRenderData;

use super::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

impl Compositor {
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

    /// Builds the render plan for a frame with feedback.
    ///
    /// The frame draws into the feedback buffer that does not hold the
    /// previous frame, starting from the clear colour, then shows it:
    ///
    /// ```text
    /// normal:   previous frame, transformed and faded → content over it → output
    /// additive: content → previous frame, transformed and faded, added → output
    /// ```
    ///
    /// Fading is an alpha fade toward the clear colour, so `decay` 0 keeps
    /// nothing and 1 keeps everything. The first frame after feedback is
    /// enabled has no previous frame: the buffers hold whatever an earlier
    /// session left, so it draws the content alone.
    ///
    /// # Arguments
    ///
    /// * `clear_color` - Background the frame starts from
    /// * `sorted_data` - Pre-sorted render data for z-range bounds
    pub(crate) fn plan_feedback(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
    ) -> Option<RenderPlan> {
        let config = self.state.feedback_config?;
        let previous = self.state.feedback_buffer_index as u8;
        let target = 1 - previous;

        let has_overlay = sorted_data.has_overlay();
        let content_selector = if has_overlay {
            ContentSelector::NonOverlay
        } else {
            ContentSelector::All
        };

        let transform = (!self.state.feedback_needs_clear).then_some(RenderStep {
            label: "Feedback: Previous frame",
            target: RenderTarget::Feedback(target),
            content: None,
            effect: Some(Effect::FeedbackTransform {
                source: RenderTarget::Feedback(previous),
                config,
            }),
            load_op: LoadOp::Load,
        });
        let content = Some(RenderStep {
            label: "Feedback: Content",
            target: RenderTarget::Feedback(target),
            content: Some(content_selector),
            effect: None,
            load_op: LoadOp::Load,
        });
        let drawn = if config.additive_blend {
            [content, transform]
        } else {
            [transform, content]
        };
        let mut steps: Vec<RenderStep> = drawn.into_iter().flatten().collect();
        if let Some(first) = steps.first_mut() {
            first.load_op = LoadOp::Clear(clear_color);
        }
        steps.push(RenderStep {
            label: "Feedback: Blit to output",
            target: RenderTarget::Output,
            content: None,
            effect: Some(Effect::Blit {
                source: RenderTarget::Feedback(target),
                source_rect: None,
                dest_rect: None,
                raw_srgb: false,
            }),
            load_op: LoadOp::Load,
        });
        if has_overlay {
            steps.push(RenderStep {
                label: "Feedback: Overlay",
                target: RenderTarget::Output,
                content: Some(ContentSelector::Overlay),
                effect: None,
                load_op: LoadOp::Load,
            });
        }

        Some(RenderPlan {
            steps,
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        })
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
        fallback_positions: &[usize],
        time: f64,
    ) -> RenderPlan {
        let scale = self.state.scale_factor;
        let (width, height) = self.state.physical_size;
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        let mut steps = Vec::new();

        // Every region is captured into its slot at this frame's density; a
        // compositor without a pool cannot blur at all, so 1:1 into a
        // viewport-sized slot stands in and the executor reports the real error.
        let placement = self
            .resources
            .as_ref()
            .and_then(|r| super::backdrop_subpass::slot_placement(r, scale).ok())
            .unwrap_or(crate::compositor::region_blur_pool::SlotPlacement {
                scale_factor: scale,
                slot: (width, height),
            });

        // Background to output
        steps.push(RenderStep {
            label: "Backdrop: Background to output",
            target: RenderTarget::Output,
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Clear(clear_color),
        });

        // Background to scene (for blur sampling)
        steps.push(RenderStep {
            label: "Backdrop: Background to scene",
            target: RenderTarget::Scene,
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Clear(clear_color),
        });

        // Fallbacks are drawn in list order: each after the composites of
        // the blurring regions before it. A fallback placed past the last
        // region (or past regions dropped this frame) draws after them all.
        let mut fallbacks_drawn = 0;
        let mut draw_fallbacks_before = |region: usize, steps: &mut Vec<RenderStep>| {
            let first = fallbacks_drawn;
            fallbacks_drawn += fallback_positions[first..]
                .iter()
                .take_while(|&&position| position <= region)
                .count();
            if fallbacks_drawn > first {
                steps.push(RenderStep {
                    label: "Backdrop: Solid fallbacks",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::SolidRegions {
                        first: first as u32,
                        count: (fallbacks_drawn - first) as u32,
                    }),
                    effect: None,
                    load_op: LoadOp::Load,
                });
            }
        };

        // Steps 3-N: Per-region blur processing
        for (i, region) in regions.iter().enumerate() {
            draw_fallbacks_before(i, &mut steps);
            let config = &region.config;

            // Calculate expanded rect with padding for clean blur edges.
            // Use the AABB of the rotated rect so the blit covers the full rotated shape.
            let aabb = region.aabb();
            let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
            let expanded =
                ExpandedRect::for_backdrop(aabb_rect, config, (logical_width, logical_height));

            // Source UV rect for blitting from scene
            let source_uv = expanded.source_uv_rect((logical_width, logical_height));
            let placed = placement.place(&expanded, config.effective_capture_scale());
            let progressive = config.ramp.map(|ramp| {
                crate::compositor::backdrop::ProgressiveBackdrop::for_region(
                    ramp,
                    config.blur_radius,
                    &placed,
                )
            });

            // Blit scene region to blur target
            steps.push(RenderStep {
                label: "Backdrop: Blit region to blur",
                target: RenderTarget::RegionBlur {
                    region: i,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blit {
                    source: RenderTarget::Scene,
                    source_rect: Some(source_uv),
                    dest_rect: Some(placed.dest_rect),
                    raw_srgb: config.filter_space == crate::backend::BlendSpace::Srgb,
                }),
                load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
            });

            // Apply blur (ping-pongs internally)
            steps.push(RenderStep {
                label: "Backdrop: Blur region",
                target: RenderTarget::RegionBlur {
                    region: i,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::RegionBlur {
                        region: i,
                        buffer: 0,
                    },
                    algorithm: config.algorithm,
                    radius: config.blur_radius,
                    filter_space: config.filter_space,
                    progressive,
                    texel_scale: placed.texel_scale,
                }),
                load_op: LoadOp::Load,
            });

            let geometry = super::backdrop_subpass::compute_composite_geometry(
                region, scale, width, height, &placed,
            );

            // Composite to output with material effects
            steps.push(RenderStep {
                label: "Backdrop: Composite region",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::MaterialComposite {
                    region_index: i,
                    config: Box::new(*config),
                    physical_rect: geometry.physical_rect,
                    corner_radii: geometry.corner_radii,
                    source_rect: geometry.source_rect,
                    scissor_rect: geometry.scissor_rect,
                    adaptive: config.adaptive.is_some(),
                    opacity: region.opacity,
                }),
                load_op: LoadOp::Load,
            });
        }

        draw_fallbacks_before(usize::MAX, &mut steps);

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

    /// Builds a render plan combining temporal feedback with backdrop blur.
    ///
    /// Background content (`BelowContentBoundary`) feeds back across frames in
    /// `Feedback(target)`, which is then blitted to `Output`. Each blurred
    /// backdrop region captures from `Feedback(target)` (blurring the live
    /// feedback trails + background) and composites onto `Output` interleaved
    /// with any reduced-transparency solid fallbacks, followed by crisp
    /// foreground content (`AtOrAboveContentBoundary`) on `Output`.
    pub(crate) fn plan_feedback_backdrop(
        &self,
        clear_color: wgpu::Color,
        sorted_data: &SortedRenderData,
        regions: &[BackdropRegion],
        fallback_positions: &[usize],
        time: f64,
    ) -> Option<RenderPlan> {
        let feedback_config = self.state.feedback_config?;
        let previous = self.state.feedback_buffer_index as u8;
        let target = 1 - previous;
        let scale = self.state.scale_factor;
        let (width, height) = self.state.physical_size;
        let logical_width = width as f32 / scale;
        let logical_height = height as f32 / scale;

        let placement = self
            .resources
            .as_ref()
            .and_then(|r| super::backdrop_subpass::slot_placement(r, scale).ok())
            .unwrap_or(crate::compositor::region_blur_pool::SlotPlacement {
                scale_factor: scale,
                slot: (width, height),
            });

        let transform = (!self.state.feedback_needs_clear).then_some(RenderStep {
            label: "FeedbackBackdrop: Previous frame",
            target: RenderTarget::Feedback(target),
            content: None,
            effect: Some(Effect::FeedbackTransform {
                source: RenderTarget::Feedback(previous),
                config: feedback_config,
            }),
            load_op: LoadOp::Load,
        });
        let background = Some(RenderStep {
            label: "FeedbackBackdrop: Background",
            target: RenderTarget::Feedback(target),
            content: Some(ContentSelector::BelowContentBoundary),
            effect: None,
            load_op: LoadOp::Load,
        });
        let drawn = if feedback_config.additive_blend {
            [background, transform]
        } else {
            [transform, background]
        };
        let mut steps: Vec<RenderStep> = drawn.into_iter().flatten().collect();
        if let Some(first) = steps.first_mut() {
            first.load_op = LoadOp::Clear(clear_color);
        }

        steps.push(RenderStep {
            label: "FeedbackBackdrop: Blit feedback to output",
            target: RenderTarget::Output,
            content: None,
            effect: Some(Effect::Blit {
                source: RenderTarget::Feedback(target),
                source_rect: None,
                dest_rect: None,
                raw_srgb: false,
            }),
            load_op: LoadOp::Load,
        });

        let mut fallbacks_drawn = 0;
        let mut draw_fallbacks_before = |region: usize, steps: &mut Vec<RenderStep>| {
            let first = fallbacks_drawn;
            fallbacks_drawn += fallback_positions[first..]
                .iter()
                .take_while(|&&position| position <= region)
                .count();
            if fallbacks_drawn > first {
                steps.push(RenderStep {
                    label: "FeedbackBackdrop: Solid fallbacks",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::SolidRegions {
                        first: first as u32,
                        count: (fallbacks_drawn - first) as u32,
                    }),
                    effect: None,
                    load_op: LoadOp::Load,
                });
            }
        };

        for (i, region) in regions.iter().enumerate() {
            draw_fallbacks_before(i, &mut steps);
            let config = &region.config;

            let aabb = region.aabb();
            let aabb_rect = [aabb.0, aabb.1, aabb.2, aabb.3];
            let expanded =
                ExpandedRect::for_backdrop(aabb_rect, config, (logical_width, logical_height));

            let source_uv = expanded.source_uv_rect((logical_width, logical_height));
            let placed = placement.place(&expanded, config.effective_capture_scale());
            let progressive = config.ramp.map(|ramp| {
                crate::compositor::backdrop::ProgressiveBackdrop::for_region(
                    ramp,
                    config.blur_radius,
                    &placed,
                )
            });

            steps.push(RenderStep {
                label: "FeedbackBackdrop: Blit region to blur",
                target: RenderTarget::RegionBlur {
                    region: i,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blit {
                    source: RenderTarget::Feedback(target),
                    source_rect: Some(source_uv),
                    dest_rect: Some(placed.dest_rect),
                    raw_srgb: config.filter_space == crate::backend::BlendSpace::Srgb,
                }),
                load_op: LoadOp::Clear(wgpu::Color::TRANSPARENT),
            });

            steps.push(RenderStep {
                label: "FeedbackBackdrop: Blur region",
                target: RenderTarget::RegionBlur {
                    region: i,
                    buffer: 0,
                },
                content: None,
                effect: Some(Effect::Blur {
                    source: RenderTarget::RegionBlur {
                        region: i,
                        buffer: 0,
                    },
                    algorithm: config.algorithm,
                    radius: config.blur_radius,
                    filter_space: config.filter_space,
                    progressive,
                    texel_scale: placed.texel_scale,
                }),
                load_op: LoadOp::Load,
            });

            let geometry = super::backdrop_subpass::compute_composite_geometry(
                region, scale, width, height, &placed,
            );

            steps.push(RenderStep {
                label: "FeedbackBackdrop: Composite region",
                target: RenderTarget::Output,
                content: None,
                effect: Some(Effect::MaterialComposite {
                    region_index: i,
                    config: Box::new(*config),
                    physical_rect: geometry.physical_rect,
                    corner_radii: geometry.corner_radii,
                    source_rect: geometry.source_rect,
                    scissor_rect: geometry.scissor_rect,
                    adaptive: config.adaptive.is_some(),
                    opacity: region.opacity,
                }),
                load_op: LoadOp::Load,
            });
        }

        draw_fallbacks_before(usize::MAX, &mut steps);

        steps.push(RenderStep {
            label: "FeedbackBackdrop: Foreground to output",
            target: RenderTarget::Output,
            content: Some(ContentSelector::AtOrAboveContentBoundary),
            effect: None,
            load_op: LoadOp::Load,
        });

        let _ = time;

        Some(RenderPlan {
            steps,
            min_z: sorted_data.min_z,
            max_z: sorted_data.max_z,
        })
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
                // Background content
                RenderStep {
                    label: "SolidBackdrop: Background to output",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::BelowContentBoundary),
                    effect: None,
                    load_op: LoadOp::Clear(clear_color),
                },
                // Solid region quads
                RenderStep {
                    label: "SolidBackdrop: Solid regions",
                    target: RenderTarget::Output,
                    content: Some(ContentSelector::SolidRegions {
                        first: 0,
                        count: solid_region_count,
                    }),
                    effect: None,
                    load_op: LoadOp::Load,
                },
                // Foreground content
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
    fn test_plan_feedback_structure() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = false;
        let data = mock_sorted_data();

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data).unwrap();

        assert_eq!(plan.steps.len(), 3);

        // Transform
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(1)); // target is opposite of current (0)
        assert!(plan.steps[0].content.is_none());
        assert!(matches!(
            plan.steps[0].effect,
            Some(Effect::FeedbackTransform { .. })
        ));

        // Render content
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(1));
        assert_eq!(plan.steps[1].content, Some(ContentSelector::All));
        assert!(plan.steps[1].effect.is_none());

        // Blit to output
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

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data).unwrap();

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
    fn test_plan_feedback_draws_overlay_on_output_after_blit() {
        use crate::RenderLayer;
        use crate::backend::buffers::QuadInstance;

        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::tunnel());
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = false;

        let quads = [
            QuadInstance::new().at(0.0, 0.0).size(100.0, 100.0).z(0.0),
            QuadInstance::new()
                .at(10.0, 10.0)
                .size(200.0, 40.0)
                .z(0.0)
                .layer(RenderLayer::Overlay),
        ];
        let data = SortedRenderData::from_quads(&quads);
        assert!(data.has_overlay());

        let plan = compositor.plan_feedback(wgpu::Color::BLACK, &data).unwrap();
        assert_eq!(plan.steps.len(), 4);
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(1));
        assert_eq!(plan.steps[1].content, Some(ContentSelector::NonOverlay));
        assert_eq!(plan.steps[2].target, RenderTarget::Output);
        assert!(matches!(plan.steps[2].effect, Some(Effect::Blit { .. })));
        assert_eq!(plan.steps[3].target, RenderTarget::Output);
        assert_eq!(plan.steps[3].content, Some(ContentSelector::Overlay));
    }

    fn feedback_plan(config: FeedbackConfig, fresh_start: bool) -> RenderPlan {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(config);
        compositor.state.feedback_buffer_index = 0;
        compositor.state.feedback_needs_clear = fresh_start;
        compositor
            .plan_feedback(wgpu::Color::BLUE, &mock_sorted_data())
            .unwrap()
    }

    fn labels_and_loads(plan: &RenderPlan) -> Vec<(&'static str, bool)> {
        plan.steps
            .iter()
            .map(|step| (step.label, matches!(step.load_op, LoadOp::Clear(_))))
            .collect()
    }

    #[test]
    fn every_feedback_frame_starts_from_the_clear_colour() {
        assert_eq!(
            labels_and_loads(&feedback_plan(FeedbackConfig::default(), false)),
            [
                ("Feedback: Previous frame", true),
                ("Feedback: Content", false),
                ("Feedback: Blit to output", false),
            ]
        );
    }

    #[test]
    fn a_fresh_start_draws_the_content_alone() {
        assert_eq!(
            labels_and_loads(&feedback_plan(FeedbackConfig::default(), true)),
            [
                ("Feedback: Content", true),
                ("Feedback: Blit to output", false)
            ]
        );
    }

    #[test]
    fn additive_feedback_adds_the_previous_frame_after_the_content() {
        let additive = FeedbackConfig {
            additive_blend: true,
            ..FeedbackConfig::default()
        };
        assert_eq!(
            labels_and_loads(&feedback_plan(additive, false)),
            [
                ("Feedback: Content", true),
                ("Feedback: Previous frame", false),
                ("Feedback: Blit to output", false),
            ]
        );
    }

    #[test]
    fn fallbacks_draw_in_region_order_between_composites() {
        use crate::compositor::backdrop::{BackdropRegion, ClipShape};
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();
        let region = BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [0.0; 4],
            config: BackdropConfig::default(),
            rotation: 0.0,
            shape: ClipShape::RoundedRect,
            opacity: 1.0,
            transform_3d: None,
        };
        // Fallbacks listed before the first region, two between the regions,
        // and one after both.
        let plan = compositor.plan_backdrop(
            wgpu::Color::BLACK,
            &data,
            &[region, region],
            &[0, 1, 1, 2],
            0.0,
        );

        let drawn: Vec<(&str, Option<ContentSelector>)> = plan
            .steps
            .iter()
            .filter(|step| step.label.contains("Composite") || step.label.contains("Solid"))
            .map(|step| (step.label, step.content.clone()))
            .collect();
        let fallbacks = |first, count| {
            (
                "Backdrop: Solid fallbacks",
                Some(ContentSelector::SolidRegions { first, count }),
            )
        };
        let composite = ("Backdrop: Composite region", None);
        assert_eq!(
            drawn,
            [
                fallbacks(0, 1),
                composite.clone(),
                fallbacks(1, 2),
                composite,
                fallbacks(3, 1),
            ]
        );
        assert_eq!(
            plan.steps.last().map(|step| step.label),
            Some("Backdrop: Foreground to output")
        );
    }

    #[test]
    fn test_plan_backdrop_structure() {
        use crate::compositor::backdrop::{BackdropRegion, ClipShape};
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        // Create a test region
        let regions = vec![BackdropRegion {
            rect: [100.0, 100.0, 200.0, 150.0],
            corner_radii: [10.0, 10.0, 10.0, 10.0],
            config: BackdropConfig::default(),
            rotation: 0.0,
            shape: ClipShape::RoundedRect,
            opacity: 1.0,
            transform_3d: None,
        }];

        let plan = compositor.plan_backdrop(wgpu::Color::BLACK, &data, &regions, &[], 0.0);

        // Should have 6 steps:
        // 1. Background to output
        // 2. Background to scene
        // 3. Blit region to blur
        // 4. Blur region
        // 5. Composite region
        // 6. Foreground to output
        assert_eq!(plan.steps.len(), 6);

        // Background to output
        assert_eq!(plan.steps[0].label, "Backdrop: Background to output");
        assert_eq!(plan.steps[0].target, RenderTarget::Output);
        assert_eq!(
            plan.steps[0].content,
            Some(ContentSelector::BelowContentBoundary)
        );

        // Background to scene
        assert_eq!(plan.steps[1].label, "Backdrop: Background to scene");
        assert_eq!(plan.steps[1].target, RenderTarget::Scene);

        // Blit region to blur
        assert_eq!(plan.steps[2].label, "Backdrop: Blit region to blur");
        assert_eq!(
            plan.steps[2].target,
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            }
        );
        assert!(matches!(plan.steps[2].effect, Some(Effect::Blit { .. })));

        // Blur region
        assert_eq!(plan.steps[3].label, "Backdrop: Blur region");
        assert!(matches!(plan.steps[3].effect, Some(Effect::Blur { .. })));

        // Composite region
        assert_eq!(plan.steps[4].label, "Backdrop: Composite region");
        assert!(matches!(
            plan.steps[4].effect,
            Some(Effect::MaterialComposite { .. })
        ));

        // Foreground to output
        assert_eq!(plan.steps[5].label, "Backdrop: Foreground to output");
        assert_eq!(
            plan.steps[5].content,
            Some(ContentSelector::AtOrAboveContentBoundary)
        );
    }

    #[test]
    fn test_plan_backdrop_multiple_regions() {
        use crate::compositor::backdrop::{BackdropRegion, ClipShape};
        use crate::compositor::config::BackdropConfig;

        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        // Create two test regions
        let regions = vec![
            BackdropRegion {
                rect: [100.0, 100.0, 200.0, 150.0],
                corner_radii: [10.0, 10.0, 10.0, 10.0],
                config: BackdropConfig::default(),
                rotation: 0.0,
                shape: ClipShape::RoundedRect,
                opacity: 1.0,
                transform_3d: None,
            },
            BackdropRegion {
                rect: [400.0, 200.0, 150.0, 100.0],
                corner_radii: [5.0, 5.0, 5.0, 5.0],
                config: BackdropConfig::default(),
                rotation: 0.0,
                shape: ClipShape::RoundedRect,
                opacity: 1.0,
                transform_3d: None,
            },
        ];

        let plan = compositor.plan_backdrop(wgpu::Color::BLACK, &data, &regions, &[], 0.0);

        // Should have 9 steps:
        // 2 (bg to output + scene) + 3 per region * 2 + 1 (fg to output) = 9
        assert_eq!(plan.steps.len(), 9);

        // Check region indices
        assert_eq!(
            plan.steps[2].target,
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            }
        );
        assert_eq!(
            plan.steps[5].target,
            RenderTarget::RegionBlur {
                region: 1,
                buffer: 0
            }
        );
    }

    #[test]
    fn test_plan_solid_backdrop_structure() {
        let compositor = Compositor::create_empty(800, 600, 1.0);
        let data = mock_sorted_data();

        let plan = compositor.plan_solid_backdrop(wgpu::Color::BLACK, &data, 2);

        // Should have 3 steps: background, solid regions, foreground
        assert_eq!(plan.steps.len(), 3);

        // Background to output
        assert_eq!(plan.steps[0].label, "SolidBackdrop: Background to output");
        assert_eq!(plan.steps[0].target, RenderTarget::Output);
        assert_eq!(
            plan.steps[0].content,
            Some(ContentSelector::BelowContentBoundary)
        );
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));

        // Solid regions
        assert_eq!(plan.steps[1].label, "SolidBackdrop: Solid regions");
        assert_eq!(plan.steps[1].target, RenderTarget::Output);
        assert_eq!(
            plan.steps[1].content,
            Some(ContentSelector::SolidRegions { first: 0, count: 2 })
        );
        assert!(matches!(plan.steps[1].load_op, LoadOp::Load));

        // Foreground to output
        assert_eq!(plan.steps[2].label, "SolidBackdrop: Foreground to output");
        assert_eq!(plan.steps[2].target, RenderTarget::Output);
        assert_eq!(
            plan.steps[2].content,
            Some(ContentSelector::AtOrAboveContentBoundary)
        );
        assert!(matches!(plan.steps[2].load_op, LoadOp::Load));
    }

    #[test]
    fn test_plan_feedback_backdrop_structure() {
        let mut compositor = Compositor::create_empty(800, 600, 1.0);
        compositor.state.feedback_config = Some(FeedbackConfig::default());
        compositor.state.feedback_needs_clear = false;
        compositor.state.feedback_buffer_index = 0;

        let data = mock_sorted_data();
        let regions = vec![BackdropRegion::new(
            100.0,
            100.0,
            200.0,
            150.0,
            crate::compositor::config::BackdropConfig::default(),
        )];

        let plan = compositor
            .plan_feedback_backdrop(wgpu::Color::BLACK, &data, &regions, &[], 0.0)
            .expect("feedback backdrop plan");

        // 2 feedback steps (transform + bg) + blit feedback->output
        // + 3 region steps (blit from feedback, blur, composite) + fg = 7
        assert_eq!(plan.steps.len(), 7);
        assert!(matches!(
            plan.steps[0].effect,
            Some(Effect::FeedbackTransform {
                source: RenderTarget::Feedback(0),
                ..
            })
        ));
        assert_eq!(plan.steps[0].target, RenderTarget::Feedback(1));
        assert!(matches!(plan.steps[0].load_op, LoadOp::Clear(_)));
        assert_eq!(
            plan.steps[1].content,
            Some(ContentSelector::BelowContentBoundary)
        );
        assert_eq!(plan.steps[1].target, RenderTarget::Feedback(1));
        assert!(matches!(
            plan.steps[2].effect,
            Some(Effect::Blit {
                source: RenderTarget::Feedback(1),
                ..
            })
        ));
        assert_eq!(plan.steps[2].target, RenderTarget::Output);
        assert!(matches!(
            plan.steps[3].effect,
            Some(Effect::Blit {
                source: RenderTarget::Feedback(1),
                ..
            })
        ));
        assert_eq!(
            plan.steps[3].target,
            RenderTarget::RegionBlur {
                region: 0,
                buffer: 0
            }
        );
        assert!(matches!(plan.steps[4].effect, Some(Effect::Blur { .. })));
        assert!(matches!(
            plan.steps[5].effect,
            Some(Effect::MaterialComposite {
                region_index: 0,
                ..
            })
        ));
        assert_eq!(plan.steps[5].target, RenderTarget::Output);
        assert_eq!(
            plan.steps[6].content,
            Some(ContentSelector::AtOrAboveContentBoundary)
        );
        assert_eq!(plan.steps[6].target, RenderTarget::Output);
    }
}
