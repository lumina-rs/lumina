//! Cross-rebuild base-style transitions for views that opt in with
//! [`View::animate_style_changes`](crate::View::animate_style_changes) or
//! [`View::style_transition`](crate::View::style_transition).
//!
//! When a keyed view's base visual style changes between rebuilds (e.g. a
//! selection fill, border color, icon rotation, or text color computed directly
//! in the build closure), [`BaseStyleTransition`] captures the previously
//! displayed visual snapshot and springs it out `1.0 -> 0.0` at the lowest
//! layer of [`ViewTree::style_overrides`](super::ViewTree), so interactive
//! state overrides (`hover_style`, `pressed_style`, `focused_style`,
//! `selected_style`) still compose cleanly on top.

use crate::api::{Transition, View, VisualStyleSnapshot};
use crate::math::Spring1D;

#[derive(Debug, Clone)]
struct ActiveStyleTransition {
    from: VisualStyleSnapshot,
    spring: Spring1D,
}

/// Per-key cross-rebuild base-style transition state held in
/// [`InteractionContext`](super::InteractionContext).
#[derive(Debug, Clone)]
pub(crate) struct BaseStyleTransition {
    target: VisualStyleSnapshot,
    active: Option<ActiveStyleTransition>,
    generation: u64,
}

impl BaseStyleTransition {
    /// Seeds a newly observed keyed view at rest with no active transition.
    pub(crate) fn new(snapshot: VisualStyleSnapshot) -> Self {
        Self {
            target: snapshot,
            active: None,
            generation: 0,
        }
    }

    /// Captures a view's visual base style snapshot resolved for `dir`.
    pub(crate) fn snapshot_for(
        view: &View,
        dir: crate::api::ResolvedDirection,
    ) -> VisualStyleSnapshot {
        VisualStyleSnapshot::from_style_for(&view.style, dir)
    }

    /// Reconciles a rebuilt view's visual snapshot against the last observed
    /// target, starting or retargeting a spring when any visual field changed.
    ///
    /// Returns `true` if the transition state changed (a new transition
    /// started or an active transition snapped under reduced motion).
    pub(crate) fn sync(
        &mut self,
        snapshot: VisualStyleSnapshot,
        transition: Transition,
        reduce_motion: bool,
    ) -> bool {
        if self.target == snapshot {
            if let Some(active) = &mut self.active {
                if reduce_motion {
                    self.active = None;
                    self.generation = self.generation.wrapping_add(1);
                    return true;
                }
                active.spring.transition = transition;
            }
            return false;
        }

        if reduce_motion {
            self.target = snapshot;
            let was_active = self.active.take().is_some();
            if was_active {
                self.generation = self.generation.wrapping_add(1);
            }
            return true;
        }

        let current_displayed = match &self.active {
            Some(active) => self
                .target
                .lerp_toward(&active.from, active.spring.position()),
            None => self.target.clone(),
        };
        self.target = snapshot;
        let mut spring = Spring1D::new(1.0).configure(transition);
        spring.set_target(0.0);
        self.active = Some(ActiveStyleTransition {
            from: current_displayed,
            spring,
        });
        self.generation = self.generation.wrapping_add(1);
        true
    }

    /// Advances the active spring by `dt` seconds. Returns `true` while still
    /// animating, clearing `active` once settled at `0.0`.
    pub(crate) fn update(&mut self, dt: f32) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if active.spring.update(dt) {
            true
        } else {
            self.active = None;
            false
        }
    }

    /// Snaps any in-flight transition directly to the target style.
    pub(crate) fn settle(&mut self) {
        if self.active.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Returns `true` while a base-style transition is in flight.
    #[inline]
    pub(crate) fn is_animating(&self) -> bool {
        self.active.is_some()
    }

    /// Returns the outgoing `from` snapshot and current blend weight `t`
    /// (`1.0` = `from`, `0.0` = `target`) while a transition is in flight.
    #[inline]
    pub(crate) fn active_blend(&self) -> Option<(&VisualStyleSnapshot, f32)> {
        self.active.as_ref().map(|a| (&a.from, a.spring.position()))
    }

    /// Returns `(generation, position_bits)` for scene-cache interaction hashing.
    #[inline]
    pub(crate) fn hash_parts(&self) -> (u64, u32) {
        let pos_bits = self
            .active
            .as_ref()
            .map_or(0u32, |a| a.spring.position().to_bits());
        (self.generation, pos_bits)
    }
}

#[cfg(test)]
mod tests {
    use crate::api::{Color, MotionPreference, Space, Style, StyleOverride, Transition, View};
    use crate::backend::gradients::Gradient;
    use crate::layout::{InteractionContext, TextMeasurer, ViewTree};
    use std::time::Duration;

    struct NoText;
    impl TextMeasurer for NoText {
        fn measure_text(
            &mut self,
            _: &str,
            _: f32,
            _: f32,
            _: Option<f32>,
            _: Option<u16>,
            _: Option<&str>,
        ) -> (f32, f32) {
            (40.0, 14.0)
        }
    }

    const DT: f32 = 1.0 / 60.0;

    fn assert_near(actual: f32, expected: f32, eps: f32, label: &str) {
        assert!(
            (actual - expected).abs() <= eps,
            "{label}: expected {expected} ± {eps}, got {actual}"
        );
    }

    #[test]
    fn first_frame_is_at_rest_and_rebuild_animates_base_style() {
        let mut ctx = InteractionContext::new();
        let build = |bg: Color, rot: f32, text_color: Color| {
            View::new()
                .key("chip")
                .text("Tag")
                .text_color(text_color)
                .style(
                    Style::new()
                        .width(100.0)
                        .height(32.0)
                        .background(bg)
                        .border_bottom(2.0, bg)
                        .rotate_degrees(rot),
                )
                .style_transition(Transition::spring(Duration::from_millis(240), 0.0))
        };

        let mut tree = ViewTree::new(build(Color::RED, 0.0, Color::WHITE)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");

        assert!(!ctx.is_animating(), "first frame must start at rest");
        let eff0 = tree.compute_effective_style(tree.root(), &ctx);
        assert_near(eff0.background.linear_r(), 1.0, 1e-4, "initial bg r");
        assert!(
            eff0.border_widths()[0] == 0.0,
            "untouched border_top stays 0"
        );

        // Rebuild with blue background, 90° rotation, and black text color.
        tree.set_root(build(Color::BLUE, 90.0, Color::BLACK))
            .expect("rebuild");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        assert!(ctx.is_animating(), "style change must start spring");

        // Step a few frames mid-flight.
        for _ in 0..4 {
            ctx.update_animations(DT);
        }
        let eff_mid = tree.compute_effective_style(tree.root(), &ctx);
        assert!(
            eff_mid.background.linear_r() > 0.05 && eff_mid.background.linear_r() < 0.95,
            "bg red channel should be mid-flight, got {}",
            eff_mid.background.linear_r()
        );
        assert!(
            eff_mid.background.linear_b() > 0.05 && eff_mid.background.linear_b() < 0.95,
            "bg blue channel should be mid-flight, got {}",
            eff_mid.background.linear_b()
        );
        assert!(
            eff_mid.border_widths()[0] == 0.0,
            "per-edge border transition must not bleed onto border_top"
        );
        let mid_rot = eff_mid.rotation.to_degrees();
        assert!(
            mid_rot > 5.0 && mid_rot < 85.0,
            "rotation should be mid-flight, got {mid_rot}"
        );
        assert_eq!(
            eff_mid.rotation_3d_val(),
            crate::api::Rotation3D::None,
            "2D rotation transition must not promote rotation_3d to an identity quaternion"
        );
        let mid_inst = crate::api::Quad::new()
            .with_style(eff_mid.clone())
            .to_instance_for_test();
        let emitted_deg = (2.0_f32 * mid_inst.rotation[2].atan2(mid_inst.rotation[3])).to_degrees();
        assert_near(emitted_deg, mid_rot, 1e-3, "emitted GPU quad rotation");
        let mid_tc = eff_mid.text_color.expect("blended text_color");
        assert!(
            mid_tc.linear_r() > 0.05 && mid_tc.linear_r() < 0.95,
            "View::text_color should animate smoothly, got {}",
            mid_tc.linear_r()
        );

        // Settle and verify exact target.
        for _ in 0..120 {
            ctx.update_animations(DT);
        }
        assert!(!ctx.is_animating(), "spring must settle");
        let eff_end = tree.compute_effective_style(tree.root(), &ctx);
        assert_near(eff_end.background.linear_b(), 1.0, 1e-4, "settled bg b");
        assert_near(eff_end.background.linear_r(), 0.0, 1e-4, "settled bg r");
        assert_near(eff_end.rotation.to_degrees(), 90.0, 1e-3, "settled rot");
    }

    #[test]
    fn mid_flight_interruption_continues_without_jump() {
        let mut ctx = InteractionContext::new();
        let build = |opacity: f32| {
            View::new()
                .key("panel")
                .style(Style::new().width(80.0).height(80.0).opacity(opacity))
                .style_transition(Transition::spring(Duration::from_millis(300), 0.0))
        };

        let mut tree = ViewTree::new(build(0.0)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");

        tree.set_root(build(1.0)).expect("to 1.0");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        for _ in 0..5 {
            ctx.update_animations(DT);
        }
        let before_interrupt = tree.compute_effective_style(tree.root(), &ctx).opacity;
        assert!(before_interrupt > 0.1 && before_interrupt < 0.9);

        // Reverse back to 0.0 mid-flight: right after rebuild (before next tick)
        // the effective opacity must match `before_interrupt` with zero snap.
        tree.set_root(build(0.0)).expect("back to 0.0");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 2");
        let right_after = tree.compute_effective_style(tree.root(), &ctx).opacity;
        assert_near(
            right_after,
            before_interrupt,
            1e-4,
            "continuous interruption",
        );
    }

    #[test]
    fn interactive_overrides_layer_on_top_of_base_style_transition() {
        let mut ctx = InteractionContext::new();
        let build = |bg: Color| {
            View::new()
                .key("btn")
                .style(Style::new().width(80.0).height(32.0).background(bg))
                .hover_style(StyleOverride::new().scale(1.1))
                .animate_style_changes()
        };

        let mut tree = ViewTree::new(build(Color::RED)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");
        ctx.set_hovered(Some("btn"));
        ctx.settle_animations();

        // Trigger base background change while hovered.
        tree.set_root(build(Color::BLUE)).expect("rebuild");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        ctx.update_animations(DT);

        let eff = tree.compute_effective_style(tree.root(), &ctx);
        assert!(eff.background.linear_r() > 0.0 && eff.background.linear_b() > 0.0);
        assert_near(
            eff.scale_3d_val()[0],
            1.1,
            1e-3,
            "hover scale still applies",
        );
    }

    #[test]
    fn reduced_motion_and_settle_snap_base_style_changes() {
        let mut ctx = InteractionContext::new();
        let build = |bg: Color| {
            View::new()
                .key("box")
                .style(Style::new().width(50.0).height(50.0).background(bg))
                .animate_style_changes()
        };

        let mut tree = ViewTree::new(build(Color::RED)).expect("tree");
        tree.set_motion_preference(MotionPreference::Reduce);
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");

        tree.set_root(build(Color::BLUE)).expect("rebuild");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        assert!(!ctx.is_animating(), "reduced motion must snap immediately");

        // Normal motion + settle_animations snaps cleanly.
        tree.set_motion_preference(MotionPreference::NoPreference);
        tree.set_root(build(Color::GREEN)).expect("rebuild 2");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 2");
        assert!(ctx.is_animating());
        ctx.settle_animations();
        assert!(!ctx.is_animating());
    }

    #[test]
    fn non_visual_layout_change_does_not_start_style_transition() {
        let mut ctx = InteractionContext::new();
        let build = |pad: f32| {
            View::new()
                .key("box")
                .style(
                    Style::new()
                        .width(100.0)
                        .height(40.0)
                        .padding(Space::Px(pad))
                        .background(Color::RED),
                )
                .animate_style_changes()
        };

        let mut tree = ViewTree::new(build(4.0)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");
        tree.set_root(build(12.0)).expect("rebuild");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        assert!(
            !ctx.is_animating(),
            "layout-only change must not start a base-style transition"
        );
    }

    #[test]
    fn flat_to_gradient_and_back_transitions_smoothly() {
        let mut ctx = InteractionContext::new();
        let grad = Gradient::linear(0.0)
            .stop(Color::BLUE, 0.0)
            .stop(Color::GREEN, 1.0)
            .build();

        let build = |with_grad: bool| {
            let mut style = Style::new().width(80.0).height(32.0).background(Color::RED);
            if with_grad {
                style = style.inline_gradient(grad.clone());
            }
            View::new()
                .key("gloss")
                .style(style)
                .style_transition(Transition::spring(Duration::from_millis(200), 0.0))
        };

        let mut tree = ViewTree::new(build(false)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");

        tree.set_root(build(true)).expect("to gradient");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        ctx.update_animations(DT);
        let mid = tree.compute_effective_style(tree.root(), &ctx);
        assert!(
            mid.inline_gradient_ref().is_some(),
            "blending into a gradient produces an interpolated gradient"
        );

        ctx.settle_animations();
        tree.set_root(build(false)).expect("back to flat");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 2");
        ctx.update_animations(DT);
        let mid_back = tree.compute_effective_style(tree.root(), &ctx);
        assert!(
            mid_back.inline_gradient_ref().is_some(),
            "blending back to flat keeps interpolated gradient mid-flight"
        );
        ctx.settle_animations();
        let settled_back = tree.compute_effective_style(tree.root(), &ctx);
        assert!(settled_back.inline_gradient_ref().is_none());
    }

    #[test]
    fn scene_cache_interaction_hash_tracks_transition_and_opt_out_or_prune_clears() {
        use crate::layout::scene_cache::compute_interaction_hash;

        let mut ctx = InteractionContext::new();
        let build = |bg: Color, opted_in: bool| {
            let v = View::new()
                .key("badge")
                .style(Style::new().width(60.0).height(24.0).background(bg));
            if opted_in {
                v.style_transition(Transition::spring(Duration::from_millis(200), 0.0))
            } else {
                v
            }
        };

        let mut tree = ViewTree::new(build(Color::RED, true)).expect("tree");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 0");
        let h0 = compute_interaction_hash("badge", &ctx);

        tree.set_root(build(Color::BLUE, true)).expect("rebuild");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 1");
        let h1 = compute_interaction_hash("badge", &ctx);
        assert_ne!(h0, h1, "starting transition must change interaction hash");

        ctx.update_animations(DT);
        let h2 = compute_interaction_hash("badge", &ctx);
        assert_ne!(h1, h2, "advancing spring must invalidate cached fragment");

        // Opting out drops the transition immediately.
        tree.set_root(build(Color::BLUE, false)).expect("opt out");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 2");
        assert!(!ctx.is_animating(), "opting out must clear active spring");

        // Re-opt in, start another transition, then remove the view and prune.
        tree.set_root(build(Color::RED, true)).expect("re-opt in");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 3");
        tree.set_root(build(Color::GREEN, true))
            .expect("trigger again");
        ctx.layout_frame(&mut tree, 200.0, 100.0, DT, &mut NoText)
            .expect("layout 4");
        assert!(ctx.is_animating());

        tree.set_root(View::new().key("other")).expect("replace");
        ctx.prune_animations(&tree);
        assert!(
            !ctx.is_animating(),
            "prune_animations must drop removed views' base-style transitions"
        );
    }
}
