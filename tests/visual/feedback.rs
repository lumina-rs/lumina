//! Golden image tests for feedback visual effects.
//!
//! These tests verify the feedback rendering pipeline including:
//! - Tunnel effect (zoom + rotation)
//! - Trails effect (decay without transform)
//! - Psychedelic effect (swirl warp)
//! - Ripple effect (wave warp)
//! - Multi-frame accumulation

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{FeedbackConfig, WarpMode};
use lumina::testing::CompositorTestHarness;

/// Create a bright colored quad that will show feedback effects clearly.
fn create_center_square(color: Color) -> Vec<QuadInstance> {
    vec![QuadInstance::new()
        .at(150.0, 100.0)
        .size(100.0, 100.0)
        .color(color)
        .corner_radii([8.0, 8.0, 8.0, 8.0])]
}

/// Create a set of colorful shapes to show feedback effects.
fn create_colorful_scene() -> Vec<QuadInstance> {
    vec![
        // Red square top-left
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(1.0, 0.2, 0.2)),
        // Green square top-right
        QuadInstance::new()
            .at(270.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 1.0, 0.2)),
        // Blue square bottom-left
        QuadInstance::new()
            .at(50.0, 170.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 0.2, 1.0)),
        // Yellow square bottom-right
        QuadInstance::new()
            .at(270.0, 170.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(1.0, 1.0, 0.2)),
        // White center square
        QuadInstance::new()
            .at(160.0, 110.0)
            .size(80.0, 80.0)
            .color(Color::WHITE),
    ]
}

// =============================================================================
// Basic Feedback Pipeline Tests
// =============================================================================

/// Test that feedback is enabled and the pipeline executes.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_basic_pipeline() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.99,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    // Frame 1: Render a bright red square in center
    let red_square = vec![QuadInstance::new()
        .at(175.0, 125.0)
        .size(50.0, 50.0)
        .color(Color::from_rgb(1.0, 0.0, 0.0))];
    let _ = harness
        .render_feedback_frame(&red_square, wgpu::Color::BLACK)
        .expect("Frame 1 failed");

    // Frame 2: Render a small GREEN square offset (should see red from frame 1)
    let green_square = vec![QuadInstance::new()
        .at(50.0, 50.0)
        .size(30.0, 30.0)
        .color(Color::from_rgb(0.0, 1.0, 0.0))];
    let pixels = harness
        .render_feedback_frame(&green_square, wgpu::Color::BLACK)
        .expect("Frame 2 failed");

    harness
        .save_png("tests/golden/feedback/basic_pipeline.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/basic_pipeline", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback with zoom (tunnel effect).
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_zoom() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.05,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    // Render multiple frames to build up the zoom effect
    let mut pixels = vec![];
    for _ in 0..10 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/zoom.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/zoom", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback with rotation (kaleidoscope effect).
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_rotation() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.05, // ~3 degrees per frame
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    let mut pixels = vec![];
    for _ in 0..15 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/rotation.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/rotation", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback tunnel effect (zoom + rotation combined).
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_tunnel() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.92,
            zoom: 1.03,
            rotation: 0.02,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    let mut pixels = vec![];
    for _ in 0..20 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/tunnel.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/tunnel", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test trails effect (high decay, no transform).
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_trails() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.85,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    // Create moving particle for trails
    let mut pixels = vec![];
    for frame in 0..15 {
        let x = 50.0 + (frame as f32 * 20.0).min(300.0);
        let particle = vec![QuadInstance::new()
            .at(x, 135.0)
            .size(30.0, 30.0)
            .color(Color::from_rgb(1.0, 0.8, 0.2))
            .corner_radii([15.0, 15.0, 15.0, 15.0])];

        pixels = harness
            .render_feedback_frame(&particle, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/trails.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/trails", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test swirl warp effect.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_swirl() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.92,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::Swirl { strength: 0.3, center: [0.5, 0.5] },
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    let mut pixels = vec![];
    for _ in 0..15 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/swirl.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/swirl", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test wave warp effect.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_wave() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.92,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::Wave {
                amplitude: 0.02,
                frequency: 8.0,
                phase: 0.0,
            },
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    let mut pixels = vec![];
    for _ in 0..15 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/wave.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/wave", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test additive blend mode.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_additive() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.7,
            zoom: 1.02,
            rotation: 0.01,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: true,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();

    let mut pixels = vec![];
    for _ in 0..12 {
        pixels = harness
            .render_feedback_frame(&scene, wgpu::Color::BLACK)
            .expect("Frame failed");
    }

    harness
        .save_png("tests/golden/feedback/additive.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/additive", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
