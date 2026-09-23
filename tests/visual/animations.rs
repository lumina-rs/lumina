//! Golden animation tests for frame-by-frame visual regression.
//!
//! These tests capture animation sequences as frame series and compare
//! each frame against golden baselines. This catches regressions in:
//! - Spring physics (position, velocity, damping)
//! - Hover/focus/press transitions
//! - Keyframe animations (color, position)
//! - Ripple/reveal effects
//!
//! Run with:
//! ```bash
//! cargo test --features testing --test visual animations -- --ignored
//! UPDATE_GOLDEN=1 cargo test --features testing --test visual animations -- --ignored
//! ```

use lumina::api::{
    ChildAnimation, Color, ContinuousAnimation, Edge, Quad, Style, StyleOverride, Transition,
    TransitionContent, View,
};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::{KeyframeAnimation, RepeatMode, Spring1D, TimingFunction};
use lumina::testing::{CompositorTestHarness, GoldenTest};
use lumina::{Radius, Space};

/// Number of frames to capture per animation test.
/// 10 frames is enough to verify motion without bloating golden storage.
const FRAME_COUNT: usize = 10;

/// FPS for animation capture. Lower = bigger time steps = more visible motion per frame.
const FPS: f32 = 20.0;

// ============================================================================
// Spring position animation
// ============================================================================

/// Golden test: spring-driven horizontal position animation.
///
/// A quad starts at x=20 and springs toward x=250. Each frame captures the
/// spring's intermediate position, verifying the critically damped motion curve.
#[test]
#[ignore = "requires GPU backend"]
fn golden_spring_position() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 100)).expect("Failed to create harness");

    let mut spring = Spring1D::new(20.0).configure(180.0, 1.0);
    spring.set_target(250.0);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        spring.update(dt);
        let x = spring.position();

        let quads = vec![
            Quad::new()
                .at(x, 25.0)
                .size(50.0, 50.0)
                .color(Color::srgb(0.2, 0.6, 1.0))
                .corner_radii([10.0, 10.0, 10.0, 10.0]),
        ];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/spring_position_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Bouncy spring animation
// ============================================================================

/// Golden test: under-damped (bouncy) spring animation.
///
/// Uses damping < 1.0 so the quad overshoots the target and oscillates.
/// This verifies that underdamped springs produce visible overshoot.
#[test]
#[ignore = "requires GPU backend"]
fn golden_spring_bouncy() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 100)).expect("Failed to create harness");

    let mut spring = Spring1D::new(20.0).configure(200.0, 0.5); // Under-damped
    spring.set_target(200.0);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        spring.update(dt);
        let x = spring.position();

        let quads = vec![
            Quad::new()
                .at(x, 25.0)
                .size(50.0, 50.0)
                .color(Color::srgb(1.0, 0.4, 0.2))
                .corner_radii([25.0, 25.0, 25.0, 25.0]),
        ]; // Circle

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/spring_bouncy_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Hover transition (ViewTree + InteractionContext)
// ============================================================================

/// Golden test: hover transition on a styled button.
///
/// Creates a button with a blue base color and a lighter hover_style.
/// Sets hovered state, then captures frames as the spring transition
/// interpolates between base and hover styles.
#[test]
#[ignore = "requires GPU backend"]
fn golden_hover_transition() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 80)).expect("Failed to create harness");

    let button = View::new()
        .key("btn")
        .style(
            Style::new()
                .width(140.0)
                .height(44.0)
                .background(Color::srgb(0.2, 0.4, 0.8))
                .corner_radius(Radius::Px(10.0)),
        )
        .hover_style(StyleOverride::new().background(Color::srgb(0.4, 0.6, 1.0)))
        .transition(Transition::SMOOTH);

    let mut tree = ViewTree::new(
        View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(80.0)
                    .background(Color::srgb(0.95, 0.95, 0.97))
                    .center(),
            )
            .child(button),
    )
    .expect("Failed to create ViewTree");

    tree.compute_layout(200.0, 80.0).expect("Layout failed");

    let mut ctx = InteractionContext::new();
    ctx.set_hovered(Some("btn"));

    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        ctx.update_animations(dt);
        let quads = tree.generate_animated_quads(&ctx);

        let result = harness
            .render_quads_and_compare(
                &format!("animations/hover_transition_{frame:02}"),
                &quads,
                wgpu::Color {
                    r: 0.95,
                    g: 0.95,
                    b: 0.97,
                    a: 1.0,
                },
            )
            .expect("Render failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Keyframe color animation
// ============================================================================

/// Golden test: keyframe-driven color interpolation.
///
/// A quad transitions through red → green → blue over the animation duration.
/// Each frame captures the interpolated color at that point in time.
#[test]
#[ignore = "requires GPU backend"]
fn golden_keyframe_color() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let mut anim = KeyframeAnimation::new(1.0)
        .keyframe(0.0, Color::srgb(1.0, 0.2, 0.2)) // Red
        .keyframe(0.5, Color::srgb(0.2, 0.9, 0.3)) // Green
        .keyframe(1.0, Color::srgb(0.2, 0.4, 1.0)) // Blue
        .timing(TimingFunction::EaseInOut)
        .timing(TimingFunction::EaseInOut);

    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let color = anim.value().unwrap();

        let quads = vec![
            Quad::new()
                .at(25.0, 25.0)
                .size(150.0, 150.0)
                .color(color)
                .corner_radii([20.0, 20.0, 20.0, 20.0]),
        ];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/keyframe_color_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Keyframe position (ping-pong bounce)
// ============================================================================

/// Golden test: ping-pong keyframe animation of vertical position.
///
/// A quad bounces up and down with ping-pong repeat. Captures one
/// full cycle to verify the direction reversal.
#[test]
#[ignore = "requires GPU backend"]
fn golden_keyframe_pingpong() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(100, 300)).expect("Failed to create harness");

    // 0.5s animation at 20fps = 10 frames = exactly one full cycle
    let mut anim = KeyframeAnimation::new(0.5)
        .keyframe(0.0, 20.0_f32) // Top
        .keyframe(1.0, 220.0) // Bottom
        .timing(TimingFunction::EaseInOut)
        .repeat(RepeatMode::PingPong);

    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let y = anim.value().unwrap();

        let quads = vec![
            Quad::new()
                .at(25.0, y)
                .size(50.0, 50.0)
                .color(Color::srgb(0.8, 0.3, 0.7))
                .corner_radii([25.0, 25.0, 25.0, 25.0]),
        ];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/keyframe_pingpong_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Timed opacity fade-in
// ============================================================================

/// Golden test: timed ease-out opacity fade-in.
///
/// A card fades in from fully transparent to fully opaque using a
/// TimedAnimation with EaseOut easing.
#[test]
#[ignore = "requires GPU backend"]
fn golden_timed_fade_in() {
    use lumina::math::timing::TimedAnimation;

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    // 0.5s fade at 20fps = 10 frames
    let mut anim = TimedAnimation::new(0.0, 1.0, 0.5, TimingFunction::EaseOut);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let alpha = anim.value();

        let quads = vec![
            Quad::new()
                .at(25.0, 25.0)
                .size(150.0, 150.0)
                .color(Color::srgba(0.15, 0.15, 0.2, alpha))
                .corner_radii([16.0, 16.0, 16.0, 16.0])
                .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.2 * alpha), [0.0, 4.0]),
        ];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/timed_fade_in_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Spring interruption (retarget mid-flight)
// ============================================================================

/// Golden test: spring retarget mid-animation.
///
/// A quad starts springing right, then at frame 5 the target changes to
/// the left. This verifies velocity preservation during interruption.
#[test]
#[ignore = "requires GPU backend"]
fn golden_spring_interrupt() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 100)).expect("Failed to create harness");

    let mut spring = Spring1D::new(50.0).configure(180.0, 1.0);
    spring.set_target(350.0);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        // Interrupt at frame 5: reverse direction
        if frame == 5 {
            spring.set_target(50.0);
        }

        spring.update(dt);
        let x = spring.position();

        let quads = vec![
            Quad::new()
                .at(x, 25.0)
                .size(50.0, 50.0)
                .color(Color::srgb(0.3, 0.8, 0.4))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
        ];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(&format!("animations/spring_interrupt_{frame:02}"), &pixels)
            .expect("Golden comparison failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// ContinuousAnimation::Rotate
// ============================================================================

/// Golden test: ContinuousAnimation::Rotate on a view.
///
/// A rounded-rect view with asymmetric corners rotates at 1 rev/sec.
/// Each frame advances time, verifying the rotation angle is correctly
/// applied during animated quad generation.
#[test]
#[ignore = "requires GPU backend"]
fn golden_continuous_rotate() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(200, 200)).expect("Failed to create harness");

    let dt = 1.0 / FPS;
    let mut ctx = InteractionContext::new();

    for frame in 0..FRAME_COUNT {
        let time = (frame + 1) as f32 * dt;
        ctx.set_time(time);

        let view = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .background(Color::srgb(0.95, 0.95, 0.97))
                    .center(),
            )
            .child(
                View::new()
                    .style(
                        Style::new()
                            .size(80.0, 80.0)
                            .background(Color::srgb(0.2, 0.5, 1.0))
                            .corner_radii([
                                Radius::Px(4.0),
                                Radius::Px(4.0),
                                Radius::Px(4.0),
                                Radius::Px(30.0),
                            ]),
                    )
                    .animate(ContinuousAnimation::Rotate(1.0)),
            );

        let mut tree = ViewTree::new(view).expect("Failed to create ViewTree");
        tree.compute_layout(200.0, 200.0).expect("Layout failed");

        let quads = tree.generate_animated_quads(&ctx);
        let result = harness
            .render_quads_and_compare(
                &format!("animations/continuous_rotate_{frame:02}"),
                &quads,
                wgpu::Color::WHITE,
            )
            .expect("Render failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// ContinuousAnimation::Pulse
// ============================================================================

/// Golden test: ContinuousAnimation::Pulse on a dot.
///
/// A green dot pulses opacity between 0.2 and 1.0 at 2 Hz.
/// Each frame advances time, verifying smooth opacity oscillation.
#[test]
#[ignore = "requires GPU backend"]
fn golden_continuous_pulse() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(100, 100)).expect("Failed to create harness");

    let dt = 1.0 / FPS;
    let mut ctx = InteractionContext::new();

    for frame in 0..FRAME_COUNT {
        let time = (frame + 1) as f32 * dt;
        ctx.set_time(time);

        let view = View::new()
            .style(
                Style::new()
                    .width(100.0)
                    .height(100.0)
                    .background(Color::srgb(0.95, 0.95, 0.97))
                    .center(),
            )
            .child(
                View::new()
                    .style(
                        Style::new()
                            .size(40.0, 40.0)
                            .background(Color::srgb(0.2, 0.8, 0.3))
                            .corner_radius(Radius::Px(20.0)),
                    )
                    .animate(ContinuousAnimation::Pulse {
                        frequency: 2.0,
                        min: 0.2,
                        max: 1.0,
                    }),
            );

        let mut tree = ViewTree::new(view).expect("Failed to create ViewTree");
        tree.compute_layout(100.0, 100.0).expect("Layout failed");

        let quads = tree.generate_animated_quads(&ctx);
        let result = harness
            .render_quads_and_compare(
                &format!("animations/continuous_pulse_{frame:02}"),
                &quads,
                wgpu::Color::WHITE,
            )
            .expect("Render failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Value spring (animated width via value_style)
// ============================================================================

/// Golden test: value spring animating width_percent via value_style.
///
/// A fill bar starts at 20% width and springs toward 80%. Each frame
/// captures the interpolated width, verifying the value spring integration
/// with StyleOverride::width_percent.
#[test]
#[ignore = "requires GPU backend"]
fn golden_value_spring_width() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(300, 60)).expect("Failed to create harness");

    let dt = 1.0 / FPS;
    let mut ctx = InteractionContext::new();

    // Set initial value (will be snapped on init)
    ctx.set_value("fill", 0.2);

    let fill = View::new()
        .key("fill")
        .style(
            Style::new()
                .width_percent(0.0)
                .height_percent(100.0)
                .background(Color::srgb(0.2, 0.6, 1.0))
                .corner_radius(Radius::Px(4.0)),
        )
        .value_style(StyleOverride::new().width_percent(100.0))
        .value_transition(Transition::SMOOTH);

    let track = View::new()
        .style(
            Style::new()
                .width(260.0)
                .height(12.0)
                .background(Color::srgb(0.9, 0.9, 0.9))
                .corner_radius(Radius::Px(4.0)),
        )
        .child(fill);

    let root = View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(60.0)
                .background(Color::WHITE)
                .center(),
        )
        .child(track);

    let mut tree = ViewTree::new(root).expect("Failed to create ViewTree");
    tree.compute_layout(300.0, 60.0).expect("Layout failed");

    // Initialize animations — snaps value spring to 0.2
    ctx.init_animations_from_tree(&tree, Transition::SMOOTH);

    // Change target to 0.8 — spring will animate from 0.2 toward 0.8
    ctx.set_value("fill", 0.8);

    for frame in 0..FRAME_COUNT {
        ctx.update_animations(dt);

        // Apply value spring to Taffy nodes and re-layout
        if tree.apply_value_overrides_to_layout(&ctx) {
            tree.compute_layout(300.0, 60.0).expect("Re-layout failed");
        }

        let quads = tree.generate_animated_quads(&ctx);
        let result = harness
            .render_quads_and_compare(
                &format!("animations/value_spring_width_{frame:02}"),
                &quads,
                wgpu::Color::WHITE,
            )
            .expect("Render failed");

        assert!(
            result.matches,
            "Frame {frame}: {:.2}% different",
            result.diff_percentage()
        );
    }
}

// ============================================================================
// Presence: enter / exit / FLIP animation (animate_children)
// ============================================================================
//
// These render through `HeadlessContext::render_clipped_view_tree` — the
// clipped-scene path is the one that renders exit ghosts and group-opacity
// fades — while `update_presence_animations` drives the springs, exactly as
// the production frame loop does.

const PRESENCE_W: u32 = 240;
const PRESENCE_H: u32 = 220;
const PRESENCE_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};

/// A vertical "toast stack": one keyed, solid row per key, colored by
/// identity (a = red, b = blue, c = green, d = amber) so each row stays
/// recognizable across enters, exits, and reorders.
fn presence_stack(spec: ChildAnimation, keys: &[&str]) -> View {
    fn color_for(key: &str) -> Color {
        match key {
            "a" => Color::srgb(0.85, 0.25, 0.25),
            "b" => Color::srgb(0.25, 0.45, 0.85),
            "c" => Color::srgb(0.25, 0.70, 0.40),
            _ => Color::srgb(0.90, 0.65, 0.20),
        }
    }
    let mut stack = View::new().key("stack").animate_children(spec).style(
        Style::new()
            .width(PRESENCE_W as f32)
            .height(PRESENCE_H as f32)
            .column()
            .gap(Space::Px(8.0))
            .padding(Space::Px(16.0)),
    );
    for key in keys {
        stack = stack.child(
            View::new().key((*key).to_owned()).style(
                Style::new()
                    .height(36.0)
                    .background(color_for(key))
                    .corner_radius(Radius::Px(8.0)),
            ),
        );
    }
    stack
}

fn presence_tree(spec: ChildAnimation, keys: &[&str]) -> ViewTree {
    let mut tree = ViewTree::new(presence_stack(spec, keys)).expect("Failed to create tree");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("Layout failed");
    tree
}

/// Drives the presence pipeline until it settles (initial enters are not the
/// subject of every test), then warms the scene-fragment cache so a
/// subsequent removal has fragments to freeze its exit ghost from.
fn settle_and_warm(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let dt = 1.0 / FPS;
    for _ in 0..600 {
        if !ctx
            .interaction_state_mut()
            .update_presence_animations(tree, dt)
        {
            let _ = tree.generate_clipped_scene(ctx.interaction_state(), 0.0);
            return;
        }
    }
    panic!("presence did not settle in 30s of simulated time");
}

/// Ticks presence and renders `FRAME_COUNT` frames, comparing each against
/// its committed baseline.
fn compare_presence_frames(ctx: &mut HeadlessContext, tree: &mut ViewTree, name: &str) {
    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
        ctx.interaction_state_mut()
            .update_presence_animations(tree, dt);
        let pixels = ctx
            .render_clipped_view_tree(tree, PRESENCE_CLEAR)
            .expect("Render failed");
        let result = GoldenTest::from_env("tests/golden")
            .with_subdir("animations")
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info())
            .compare(
                &format!("{name}_{frame:02}"),
                &pixels,
                PRESENCE_W,
                PRESENCE_H,
            )
            .expect("Golden comparison failed");
        assert!(
            result.matches,
            "{name} frame {frame}: {} differing pixels ({:.2}%)",
            result.differing_pixels,
            result.diff_percentage()
        );
    }
}

/// Golden test: toasts entering — staggered slide-in from the right + fade.
#[test]
#[ignore = "requires GPU backend"]
fn golden_presence_toast_enter() {
    let config = HeadlessConfig::new(PRESENCE_W, PRESENCE_H);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let spec = ChildAnimation::slide(Edge::Right, 32.0).stagger(0.08);
    let mut tree = presence_tree(spec, &["a", "b", "c"]);

    compare_presence_frames(&mut ctx, &mut tree, "presence_toast_enter");
}

/// Golden test: the middle toast dismisses — its ghost slides out to the
/// right and fades while the toast below FLIP-glides up into the gap.
#[test]
#[ignore = "requires GPU backend"]
fn golden_presence_middle_dismiss_flip() {
    let config = HeadlessConfig::new(PRESENCE_W, PRESENCE_H);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let spec = ChildAnimation::slide(Edge::Right, 32.0);
    let mut tree = presence_tree(spec.clone(), &["a", "b", "c"]);
    settle_and_warm(&mut ctx, &mut tree);

    tree.set_root(presence_stack(spec, &["a", "c"]))
        .expect("set_root failed");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("Layout failed");
    assert!(
        tree.has_active_presence(ctx.interaction_state()),
        "the dismissal must leave an exit ghost in flight"
    );

    compare_presence_frames(&mut ctx, &mut tree, "presence_middle_dismiss_flip");
}

/// Golden test: filtering a list — two rows fade out in place as ghosts
/// while the two survivors FLIP up to close the gaps.
#[test]
#[ignore = "requires GPU backend"]
fn golden_presence_list_filter() {
    let config = HeadlessConfig::new(PRESENCE_W, PRESENCE_H);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let spec = ChildAnimation::new(); // fade enter/exit, FLIP on
    let mut tree = presence_tree(spec.clone(), &["a", "b", "c", "d"]);
    settle_and_warm(&mut ctx, &mut tree);

    tree.set_root(presence_stack(spec, &["b", "d"]))
        .expect("set_root failed");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("Layout failed");
    assert!(
        tree.has_active_presence(ctx.interaction_state()),
        "the filtered rows must leave exit ghosts in flight"
    );

    compare_presence_frames(&mut ctx, &mut tree, "presence_list_filter");
}

/// Golden test: reordering — every moved row FLIP-glides to its new slot,
/// with no fades and no ghosts.
#[test]
#[ignore = "requires GPU backend"]
fn golden_presence_reorder() {
    let config = HeadlessConfig::new(PRESENCE_W, PRESENCE_H);
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let spec = ChildAnimation::new();
    let mut tree = presence_tree(spec.clone(), &["a", "b", "c"]);
    settle_and_warm(&mut ctx, &mut tree);

    tree.set_root(presence_stack(spec, &["c", "a", "b"]))
        .expect("set_root failed");
    tree.compute_layout(PRESENCE_W as f32, PRESENCE_H as f32)
        .expect("Layout failed");

    compare_presence_frames(&mut ctx, &mut tree, "presence_reorder");
}

// ============================================================================
// Shared element transitions (hero morphs)
// ============================================================================
//
// Frame sequences of the card→detail morph: the container quad lerps
// geometrically (rect, radius, background) while the frozen endpoint content
// cross-fades. Rendered through `render_clipped_view_tree` — the path that
// carries the rounded morph clip and the dedicated shared-element phase —
// with `update_shared_transition` driving the spring exactly as the
// production frame loop does. Fixtures carry text so the text lanes morph in
// the baselines, not just quads.

const HERO_W: u32 = 320;
const HERO_H: u32 = 240;
const HERO_CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};
/// Slow enough that ten frames at 20 fps sweep the whole flight.
const HERO_SPRING: Transition = Transition::spring(150.0, 1.0);

/// The old route: a small red rounded card with a label, top-left.
fn hero_card_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.16, 0.13, 0.19))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                })
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// The new route: a wide blue square-cornered header with a larger label,
/// lower down.
fn hero_detail_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.10, 0.16, 0.15))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(14.0))
                })
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                ),
        )
}

fn hero_ctx() -> HeadlessContext {
    let config = HeadlessConfig::new(HERO_W, HERO_H).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext")
}

fn hero_layout(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
    tree.compute_layout_with_text(HERO_W as f32, HERO_H as f32, measurer)
        .expect("Layout failed");
}

/// Ticks the shared-element (and any screen) transition and renders
/// `FRAME_COUNT` frames, comparing each against its committed baseline.
fn compare_hero_frames(ctx: &mut HeadlessContext, tree: &mut ViewTree, name: &str) {
    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
        tree.update_screen_transition(dt);
        tree.update_shared_transition(dt);
        let pixels = ctx
            .render_clipped_view_tree(tree, HERO_CLEAR)
            .expect("Render failed");
        let result = GoldenTest::from_env("tests/golden")
            .with_subdir("animations")
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info())
            .compare(&format!("{name}_{frame:02}"), &pixels, HERO_W, HERO_H)
            .expect("Golden comparison failed");
        assert!(
            result.matches,
            "{name} frame {frame}: {} differing pixels ({:.2}%)",
            result.differing_pixels,
            result.diff_percentage()
        );
    }
}

/// Golden sequence: the card→detail morph across a rebuild. The red rounded
/// card grows into the blue square header — silhouette continuous (radius
/// sweeps 14→0, background lerps red→blue) while "Card" fades out and
/// "Detail" fades in; the suppressed live destination never double-renders.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_morph() {
    let mut ctx = hero_ctx();
    let mut tree = ViewTree::new(hero_card_route()).expect("Failed to create tree");
    hero_layout(&mut ctx, &mut tree);
    // Warm the fragment cache (the state a live app is in at a route change).
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_detail_route()).expect("set_root failed");
    hero_layout(&mut ctx, &mut tree);
    // One warm render + cache pass so the destination's content binds on the
    // first ticked frame (production reaches this state one frame after the
    // rebuild).
    let _ = ctx
        .render_clipped_view_tree(&tree, HERO_CLEAR)
        .expect("warm render");
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    compare_hero_frames(&mut ctx, &mut tree, "shared_element_morph");
}

/// The paragraph both relayout endpoints carry — long enough to wrap to
/// several lines in the narrow card and lay out on one line in the wide header.
const HERO_PARA: &str = "A shared element morph that reflows its paragraph line by line";

/// Relayout old route: a narrow card whose paragraph wraps to several lines.
fn hero_relayout_card_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.16, 0.13, 0.19))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .transition_content(TransitionContent::Relayout)
                .with_style(|s| {
                    s.width(120.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(12.0))
                        .column()
                })
                .child(
                    View::new()
                        .text(HERO_PARA)
                        .wrap()
                        .font_size(15.0)
                        .line_height(20.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Relayout new route: a wide header whose same paragraph is a single line.
fn hero_relayout_detail_route() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.10, 0.16, 0.15))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(90.0)))
        .child(
            View::new()
                .transition_id("hero")
                .transition_content(TransitionContent::Relayout)
                .with_style(|s| {
                    s.width(300.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(14.0))
                        .column()
                })
                .child(
                    View::new()
                        .text(HERO_PARA)
                        .wrap()
                        .font_size(15.0)
                        .line_height(20.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Like [`compare_hero_frames`] but re-runs layout each frame after ticking —
/// the state a real app runner is in while animating (tick → layout → render).
/// Relayout heroes reflow at the layout tail, so the sequence is meaningless
/// without the per-frame layout the cross-fade goldens can skip.
fn compare_hero_frames_relayout(ctx: &mut HeadlessContext, tree: &mut ViewTree, name: &str) {
    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
        tree.update_shared_transition(dt);
        hero_layout(ctx, tree);
        let pixels = ctx
            .render_clipped_view_tree(tree, HERO_CLEAR)
            .expect("Render failed");
        let result = GoldenTest::from_env("tests/golden")
            .with_subdir("animations")
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info())
            .compare(&format!("{name}_{frame:02}"), &pixels, HERO_W, HERO_H)
            .expect("Golden comparison failed");
        assert!(
            result.matches,
            "{name} frame {frame}: {} differing pixels ({:.2}%)",
            result.differing_pixels,
            result.diff_percentage()
        );
    }
}

/// Golden sequence: a text-heavy hero opted into per-frame relayout (§5.5).
/// The paragraph starts wrapped to several lines in the narrow card and
/// reflows — line by line, tracking the widening box — to a single line in the
/// wide header, instead of double-exposing two frozen copies. The container
/// still morphs geometrically (red rounded → blue square).
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_relayout() {
    let mut ctx = hero_ctx();
    let mut tree = ViewTree::new(hero_relayout_card_route()).expect("Failed to create tree");
    hero_layout(&mut ctx, &mut tree);
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_relayout_detail_route())
        .expect("set_root failed");
    hero_layout(&mut ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, HERO_CLEAR)
        .expect("warm render");
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    compare_hero_frames_relayout(&mut ctx, &mut tree, "shared_element_relayout");
}

/// Golden sequence: the hero riding a screen push. Both screens slide on the
/// shared spring while the card flies from the outgoing screen's layout to
/// the incoming screen's — above both screens, with both live copies hidden.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_push() {
    use lumina::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut ctx = hero_ctx();
    let mut outgoing = ViewTree::new(hero_card_route()).expect("outgoing tree");
    hero_layout(&mut ctx, &mut outgoing);
    let mut incoming = ViewTree::new(hero_detail_route()).expect("incoming tree");
    hero_layout(&mut ctx, &mut incoming);

    let mut main = ViewTree::new(View::new().with_style(|s| {
        s.background(Color::srgb(0.08, 0.09, 0.11))
            .width_percent(100.0)
            .height_percent(100.0)
    }))
    .expect("main tree");
    hero_layout(&mut ctx, &mut main);

    main.begin_screen_transition(ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        HERO_SPRING,
    ));
    assert!(
        main.shared_transition().is_some(),
        "screen push should auto-match the tagged hero"
    );

    compare_hero_frames(&mut ctx, &mut main, "shared_element_push");
}

/// The shadowed old route: an elevated white card on a warm light page —
/// light backgrounds so the elevation is the visible claim.
fn hero_card_route_shadowed() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.92, 0.91, 0.89))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.99, 0.98, 0.97))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                        .shadow(10.0, Color::srgba(0.1, 0.08, 0.06, 0.45), [0.0, 5.0])
                })
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::srgb(0.15, 0.13, 0.11)),
                ),
        )
}

/// The shadowed new route: a wide floating header with a larger, cooler
/// shadow on a cool light page.
fn hero_detail_route_shadowed() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.88, 0.90, 0.92))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.97, 0.98, 1.0))
                        .padding(Space::Px(14.0))
                        .shadow(28.0, Color::srgba(0.05, 0.08, 0.2, 0.35), [0.0, 14.0])
                })
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::srgb(0.1, 0.12, 0.2)),
                ),
        )
}

/// Golden sequence: an elevated hero's shadow tracks the flying box — one
/// coherent interpolated shadow (blur 10→28, offset 5→14) under the morph
/// container, not two cross-fading silhouette shadows, and no
/// double-darkening at either endpoint (the frozen fragments' own
/// silhouette shadows are stripped; the container paints elevation once).
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_shadow() {
    let mut ctx = hero_ctx();
    let mut tree = ViewTree::new(hero_card_route_shadowed()).expect("Failed to create tree");
    hero_layout(&mut ctx, &mut tree);
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_detail_route_shadowed())
        .expect("set_root failed");
    hero_layout(&mut ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, HERO_CLEAR)
        .expect("warm render");
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    compare_hero_frames(&mut ctx, &mut tree, "shared_element_shadow");
}

/// Golden sequence: reversal continuity. Frames 00 and 01 straddle a reverse
/// arm mid-flight — the container box must be at the same place in both
/// (within the one spring step the arm consumed), with both contents still
/// present at their mid-fade alphas, not teleported to rest for a fresh
/// flight. Frames 02+ show the box flying *back* toward the card. Frame 01
/// renders immediately after the rebuild, before any scene regeneration, so
/// it also proves the carried to-content: an unbound fragment would leave a
/// visible hole at mid-alpha.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_reversal() {
    let mut ctx = hero_ctx();
    let mut tree = ViewTree::new(hero_card_route()).expect("Failed to create tree");
    hero_layout(&mut ctx, &mut tree);
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_detail_route()).expect("set_root failed");
    hero_layout(&mut ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, HERO_CLEAR)
        .expect("warm render");
    let _ = tree.generate_clipped_scene_with_cache(
        ctx.interaction_state(),
        1.0,
        &std::collections::HashSet::new(),
    );

    let dt = 1.0 / FPS;
    let compare = |ctx: &mut HeadlessContext, tree: &ViewTree, frame: usize| {
        let pixels = ctx
            .render_clipped_view_tree(tree, HERO_CLEAR)
            .expect("Render failed");
        let result = GoldenTest::from_env("tests/golden")
            .with_subdir("animations")
            .with_tolerance(2)
            .with_adapter(ctx.adapter_info())
            .compare(
                &format!("shared_element_reversal_{frame:02}"),
                &pixels,
                HERO_W,
                HERO_H,
            )
            .expect("Golden comparison failed");
        assert!(
            result.matches,
            "shared_element_reversal frame {frame}: {} differing pixels ({:.2}%)",
            result.differing_pixels,
            result.diff_percentage()
        );
    };

    // Fly partway toward the detail header…
    for _ in 0..3 {
        tree.update_shared_transition(dt);
    }
    compare(&mut ctx, &tree, 0);

    // …then navigate back mid-flight.
    tree.begin_shared_transition(HERO_SPRING);
    tree.set_root(hero_card_route()).expect("reverse set_root");
    hero_layout(&mut ctx, &mut tree);
    compare(&mut ctx, &tree, 1);

    for frame in 2..6 {
        tree.update_shared_transition(dt);
        compare(&mut ctx, &tree, frame);
    }
}

/// The card route with a continuously rotating accent bar inside the hero —
/// the live content whose advance through the flight is the claim under
/// test. 0.75 rev/s at 20 fps turns the bar 13.5° per golden frame.
fn hero_card_route_live() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.16, 0.13, 0.19))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(16.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(110.0)
                        .height(52.0)
                        .background(Color::srgb(0.85, 0.25, 0.25))
                        .corner_radius(Radius::Px(14.0))
                        .padding(Space::Px(10.0))
                        .row()
                        .gap(Space::Px(8.0))
                })
                .child(
                    View::new()
                        .with_style(|s| {
                            s.width(22.0)
                                .height(6.0)
                                .background(Color::WHITE)
                                .corner_radius(Radius::Px(3.0))
                        })
                        .animate(ContinuousAnimation::Rotate(0.75)),
                )
                .child(
                    View::new()
                        .text("Card")
                        .font_size(15.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// The detail route with the same rotating bar, larger, in the header.
fn hero_detail_route_live() -> View {
    View::new()
        .with_style(|s| {
            s.background(Color::srgb(0.10, 0.16, 0.15))
                .width_percent(100.0)
                .height_percent(100.0)
                .column()
                .gap(Space::Px(0.0))
        })
        .child(View::new().with_style(|s| s.width(10.0).height(100.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(300.0)
                        .height(120.0)
                        .background(Color::srgb(0.20, 0.35, 0.85))
                        .padding(Space::Px(14.0))
                        .row()
                        .gap(Space::Px(12.0))
                })
                .child(
                    View::new()
                        .with_style(|s| {
                            s.width(40.0)
                                .height(10.0)
                                .background(Color::WHITE)
                                .corner_radius(Radius::Px(5.0))
                        })
                        .animate(ContinuousAnimation::Rotate(0.75)),
                )
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Golden sequence: an *animated* hero riding a screen push — §5.3's live
/// endpoint fragments. Both screens slide while the hero flies between
/// them, and the white bars inside both endpoint fragments visibly rotate
/// across the frames: the outgoing content no longer freezes at full alpha
/// (corner 3) and the incoming content no longer stutters through the slide
/// (corner 2). The subtree-scoped generation refreshes exactly one hero per
/// screen per tick.
#[test]
#[ignore = "requires GPU backend"]
fn golden_shared_element_live_push() {
    use lumina::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut ctx = hero_ctx();
    let mut outgoing = ViewTree::new(hero_card_route_live()).expect("outgoing tree");
    hero_layout(&mut ctx, &mut outgoing);
    let mut incoming = ViewTree::new(hero_detail_route_live()).expect("incoming tree");
    hero_layout(&mut ctx, &mut incoming);

    let mut main = ViewTree::new(View::new().with_style(|s| {
        s.background(Color::srgb(0.08, 0.09, 0.11))
            .width_percent(100.0)
            .height_percent(100.0)
    }))
    .expect("main tree");
    hero_layout(&mut ctx, &mut main);

    main.begin_screen_transition(ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        HERO_SPRING,
    ));
    assert!(
        main.shared_transition().is_some(),
        "screen push should auto-match the tagged hero"
    );

    compare_hero_frames(&mut ctx, &mut main, "shared_element_live_push");
}
