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

use crate::compositor::state::SortedRenderData;
use crate::compositor::Compositor;

use super::{ContentSelector, Effect, LoadOp, RenderPlan, RenderStep, RenderTarget};

impl Compositor {
    /// Builds a render plan based on request configuration.
    ///
    /// Automatically selects the appropriate plan builder based on:
    /// - Feedback enabled → `plan_feedback`
    /// - Otherwise → `plan_simple`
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
                    }),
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
        if let Some(Effect::Blit { source }) = &plan.steps[2].effect {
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
}
