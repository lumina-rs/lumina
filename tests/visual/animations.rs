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

use lumina::api::{Color, ContinuousAnimation, Quad, Style, StyleOverride, Transition, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::{Spring1D, KeyframeAnimation, RepeatMode, TimingFunction};
use lumina::testing::CompositorTestHarness;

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
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 100))
        .expect("Failed to create harness");

    let mut spring = Spring1D::new(20.0).configure(180.0, 1.0);
    spring.set_target(250.0);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        spring.update(dt);
        let x = spring.position();

        let quads = vec![Quad::new()
            .at(x, 25.0)
            .size(50.0, 50.0)
            .color(Color::srgb(0.2, 0.6, 1.0))
            .corner_radii([10.0, 10.0, 10.0, 10.0])];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/spring_position_{frame:02}"),
                &pixels,
            )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 100))
        .expect("Failed to create harness");

    let mut spring = Spring1D::new(20.0).configure(200.0, 0.5); // Under-damped
    spring.set_target(200.0);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        spring.update(dt);
        let x = spring.position();

        let quads = vec![Quad::new()
            .at(x, 25.0)
            .size(50.0, 50.0)
            .color(Color::srgb(1.0, 0.4, 0.2))
            .corner_radii([25.0, 25.0, 25.0, 25.0])]; // Circle

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/spring_bouncy_{frame:02}"),
                &pixels,
            )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 80))
        .expect("Failed to create harness");

    let button = View::new()
        .key("btn")
        .style(
            Style::new()
                .width(140.0)
                .height(44.0)
                .background(Color::srgb(0.2, 0.4, 0.8))
                .corner_radius(10.0),
        )
        .hover_style(
            StyleOverride::new()
                .background(Color::srgb(0.4, 0.6, 1.0)),
        )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let mut anim = KeyframeAnimation::new(1.0)
        .keyframe(0.0, Color::srgb(1.0, 0.2, 0.2))  // Red
        .keyframe(0.5, Color::srgb(0.2, 0.9, 0.3))  // Green
        .keyframe(1.0, Color::srgb(0.2, 0.4, 1.0))  // Blue
        .timing(TimingFunction::EaseInOut)
        .timing(TimingFunction::EaseInOut);

    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let color = anim.value().unwrap();

        let quads = vec![Quad::new()
            .at(25.0, 25.0)
            .size(150.0, 150.0)
            .color(color)
            .corner_radii([20.0, 20.0, 20.0, 20.0])];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/keyframe_color_{frame:02}"),
                &pixels,
            )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(100, 300))
        .expect("Failed to create harness");

    // 0.5s animation at 20fps = 10 frames = exactly one full cycle
    let mut anim = KeyframeAnimation::new(0.5)
        .keyframe(0.0, 20.0_f32)   // Top
        .keyframe(1.0, 220.0)      // Bottom
        .timing(TimingFunction::EaseInOut)
        .repeat(RepeatMode::PingPong);

    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let y = anim.value().unwrap();

        let quads = vec![Quad::new()
            .at(25.0, y)
            .size(50.0, 50.0)
            .color(Color::srgb(0.8, 0.3, 0.7))
            .corner_radii([25.0, 25.0, 25.0, 25.0])];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/keyframe_pingpong_{frame:02}"),
                &pixels,
            )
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

    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    // 0.5s fade at 20fps = 10 frames
    let mut anim = TimedAnimation::new(0.0, 1.0, 0.5, TimingFunction::EaseOut);
    let dt = 1.0 / FPS;

    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let alpha = anim.value();

        let quads = vec![Quad::new()
            .at(25.0, 25.0)
            .size(150.0, 150.0)
            .color(Color::srgba(0.15, 0.15, 0.2, alpha))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.2 * alpha), [0.0, 4.0])];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/timed_fade_in_{frame:02}"),
                &pixels,
            )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 100))
        .expect("Failed to create harness");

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

        let quads = vec![Quad::new()
            .at(x, 25.0)
            .size(50.0, 50.0)
            .color(Color::srgb(0.3, 0.8, 0.4))
            .corner_radii([8.0, 8.0, 8.0, 8.0])];

        let pixels = harness
            .render_quads(&quads, wgpu::Color::WHITE)
            .expect("Render failed");

        let result = harness
            .compare_golden(
                &format!("animations/spring_interrupt_{frame:02}"),
                &pixels,
            )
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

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
                            .corner_radii([4.0, 4.0, 4.0, 30.0]),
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(100, 100))
        .expect("Failed to create harness");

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
                            .corner_radius(20.0),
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
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 60))
        .expect("Failed to create harness");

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
                .corner_radius(4.0),
        )
        .value_style(StyleOverride::new().width_percent(100.0))
        .value_transition(Transition::SMOOTH);

    let track = View::new()
        .style(
            Style::new()
                .width(260.0)
                .height(12.0)
                .background(Color::srgb(0.9, 0.9, 0.9))
                .corner_radius(4.0),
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
