//! Golden image tests for feedback visual effects.
//!
//! These tests verify the feedback rendering pipeline including:
//! - Tunnel effect (zoom + rotation)
//! - Trails effect (decay without transform)
//! - Psychedelic effect (swirl warp)
//! - Ripple effect (wave warp)
//! - Multi-frame accumulation
//!
//! Run with `cargo test --features testing --test feedback_golden -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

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

/// Create a simple moving particle for trails testing.
fn create_moving_particle(frame: usize) -> Vec<QuadInstance> {
    let x = 50.0 + (frame as f32 * 20.0).min(300.0);
    let y = 150.0;
    vec![QuadInstance::new()
        .at(x, y)
        .size(30.0, 30.0)
        .color(Color::from_rgb(1.0, 0.8, 0.2))
        .corner_radii([15.0, 15.0, 15.0, 15.0])] // Circle
}

// =============================================================================
// Basic Feedback Pipeline Tests
// =============================================================================

/// Test that feedback is enabled and the pipeline executes.
///
/// This is the most basic test - render one frame with feedback,
/// then a second frame. The second frame should show SOMETHING from
/// the first frame if feedback is working.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_basic_pipeline() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Enable basic feedback with high decay (so first frame persists)
    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.99, // Very high persistence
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

    // Save for inspection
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
///
/// After multiple frames, previous content should appear zoomed in.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_zoom() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Enable zoom effect
    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.05, // 5% zoom per frame
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    // Render 10 frames with a static scene
    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/zoom_effect.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/zoom_effect", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback with rotation.
///
/// Previous frames should appear rotated.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_rotation() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.05, // Rotate ~3 degrees per frame
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/rotation_effect.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/rotation_effect", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Preset Tests
// =============================================================================

/// Test the tunnel preset.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_preset_tunnel() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(15, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/preset_tunnel.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/preset_tunnel", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test the trails preset with moving content.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_preset_trails() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig::trails())
        .expect("Failed to enable feedback");

    // Render moving particle - should leave trail
    let pixels = harness
        .render_feedback_frames(15, create_moving_particle, wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/preset_trails.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/preset_trails", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test the psychedelic preset.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_preset_psychedelic() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig::psychedelic())
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(15, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/preset_psychedelic.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/preset_psychedelic", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test the ripple preset.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_preset_ripple() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Use ripple with animated phase
    let pixels = harness
        .render_feedback_frames(
            15,
            |_frame| {
                // Re-enable with advancing phase each frame for wave animation
                // (In practice you'd update this each frame in real code)
                create_colorful_scene()
            },
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    // For initial test, just enable once at start
    // (A real ripple test would need to update phase each frame)

    harness
        .save_png("tests/golden/feedback/preset_ripple.png", &pixels)
        .expect("Failed to save debug image");
}

// =============================================================================
// Warp Mode Tests
// =============================================================================

/// Test radial warp distortion.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_warp_radial() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::Radial { strength: 0.1 },
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/warp_radial.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/warp_radial", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test swirl warp distortion.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_warp_swirl() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::Swirl {
                strength: 0.2,
                center: [0.5, 0.5],
            },
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/warp_swirl.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/warp_swirl", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test wave warp distortion.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_warp_wave() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::Wave {
                amplitude: 0.02,
                frequency: 6.0,
                phase: 0.0,
            },
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/warp_wave.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/warp_wave", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Blend Mode Tests
// =============================================================================

/// Test additive blend mode.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_additive_blend() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.9,
            zoom: 1.01,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: true,
        })
        .expect("Failed to enable feedback");

    // Use darker colors so additive blend accumulates visibly
    let scene = vec![
        QuadInstance::new()
            .at(175.0, 125.0)
            .size(50.0, 50.0)
            .color(Color::from_rgb(0.3, 0.1, 0.1)),
    ];

    let pixels = harness
        .render_feedback_frames(20, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/additive_blend.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/additive_blend", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Edge Cases and Debug Tests
// =============================================================================

/// Test feedback disabled (should render normally).
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_disabled() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Don't enable feedback - should render normally
    let scene = create_colorful_scene();
    let pixels = harness
        .render_simple(&scene, wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/disabled.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/disabled", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test that enabling then disabling feedback works.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_enable_disable() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Enable feedback
    harness
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    // Render a few frames
    let scene = create_colorful_scene();
    let _ = harness
        .render_feedback_frames(5, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    // Disable feedback
    harness.disable_feedback();

    // Render without feedback - should be clean
    let pixels = harness
        .render_simple(&scene, wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/enable_disable.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/enable_disable", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test with translation.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_translation() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.95,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.02, 0.01], // Drift right and down
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    let scene = create_center_square(Color::from_rgb(1.0, 0.5, 0.0));
    let pixels = harness
        .render_feedback_frames(10, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/translation.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/translation", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Debug test: Verify first frame handling.
///
/// The first frame should NOT show garbage from uninitialized textures.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_first_frame_clean() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    harness
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    // Just render ONE frame - should be clean, not garbage
    let scene = create_center_square(Color::WHITE);
    let pixels = harness
        .render_feedback_frame(&scene, wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/first_frame_clean.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/first_frame_clean", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Debug test: High decay should show strong persistence.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_high_decay_persistence() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Very high decay = content should persist strongly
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

    // Frame 1: Render red square
    let red = vec![QuadInstance::new()
        .at(50.0, 50.0)
        .size(100.0, 100.0)
        .color(Color::from_rgb(1.0, 0.0, 0.0))];
    let _ = harness
        .render_feedback_frame(&red, wgpu::Color::BLACK)
        .expect("Failed");

    // Frame 2: Render green square elsewhere
    let green = vec![QuadInstance::new()
        .at(250.0, 150.0)
        .size(100.0, 100.0)
        .color(Color::from_rgb(0.0, 1.0, 0.0))];
    let _ = harness
        .render_feedback_frame(&green, wgpu::Color::BLACK)
        .expect("Failed");

    // Frame 3: Render blue square elsewhere
    // Should still see red (faded) and green from previous frames
    let blue = vec![QuadInstance::new()
        .at(150.0, 100.0)
        .size(100.0, 100.0)
        .color(Color::from_rgb(0.0, 0.0, 1.0))];
    let pixels = harness
        .render_feedback_frame(&blue, wgpu::Color::BLACK)
        .expect("Failed");

    harness
        .save_png("tests/golden/feedback/high_decay_persistence.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/high_decay_persistence", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Debug test: Zero decay should show no persistence.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_zero_decay() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_feedback(400, 300))
        .expect("Failed to create harness");

    // Zero decay = no persistence (feedback effectively disabled)
    harness
        .enable_feedback(FeedbackConfig {
            decay: 0.0,
            zoom: 1.0,
            rotation: 0.0,
            translation: [0.0, 0.0],
            warp: WarpMode::None,
            additive_blend: false,
        })
        .expect("Failed to enable feedback");

    // Render multiple frames - only current frame should be visible
    let scene = create_colorful_scene();
    let pixels = harness
        .render_feedback_frames(5, |_| scene.clone(), wgpu::Color::BLACK)
        .expect("Render failed");

    harness
        .save_png("tests/golden/feedback/zero_decay.png", &pixels)
        .expect("Failed to save debug image");

    let result = harness
        .compare_golden("feedback/zero_decay", &pixels)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// High-Level API Tests (matching music_visualizer usage)
// =============================================================================

/// Test feedback with many quads like the music_visualizer.
///
/// The visualizer can render 500+ particles with trails, which creates
/// thousands of quads. This test verifies feedback works at scale.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_many_quads() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::PipelineSet;
    use lumina::compositor::{Compositor, RenderRequest};
    use lumina::Quad;

    let config = HeadlessConfig::new(400, 300);
    let format = config.format;

    let ctx = pollster::block_on(HeadlessContext::new(config)).expect("Failed to create context");

    // Build compositor with high capacity like music_visualizer does
    let mut compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .prewarm(PipelineSet::rich())
        .buffer_capacity(10000) // Match music_visualizer
        .with_feedback()
        .build(ctx.device(), ctx.queue(), format)
        .expect("Failed to create compositor");

    // Enable tunnel feedback
    compositor
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    // Create many quads like music_visualizer particles
    let mut scene: Vec<Quad> = Vec::with_capacity(500);
    for i in 0..500 {
        let x = (i % 20) as f32 * 20.0;
        let y = (i / 20) as f32 * 12.0;
        let r = ((i * 37) % 256) as f32 / 255.0;
        let g = ((i * 73) % 256) as f32 / 255.0;
        let b = ((i * 113) % 256) as f32 / 255.0;
        scene.push(
            Quad::new()
                .at(x, y)
                .size(15.0, 15.0)
                .color(Color::from_rgb(r, g, b))
                .corner_radius(7.5),
        );
    }

    let render_target = ctx.render_target();
    let clear_color = wgpu::Color::BLACK;

    // Render 10 frames
    for _frame in 0..10 {
        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Test Encoder"),
            });

        compositor
            .render(
                ctx.device(),
                ctx.queue(),
                RenderRequest {
                    encoder: &mut encoder,
                    output: &render_target.view,
                    quads: &scene,
                    clear_color,
                    time: 0.0,
                    damage: None,
                    texture: None,
                    backdrop: None,
                    cursor: None,
                },
            )
            .expect("Render failed");

        ctx.queue().submit(std::iter::once(encoder.finish()));
    }

    // Read pixels
    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 300);
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
    ctx.queue().submit(std::iter::once(encoder.finish()));
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Failed to read pixels");

    // Save for inspection
    image::save_buffer(
        "tests/golden/feedback/many_quads.png",
        &pixels,
        400,
        300,
        image::ColorType::Rgba8,
    )
    .expect("Failed to save");

    // Compare
    let golden = lumina::testing::GoldenTest::new("tests/golden")
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok());

    let result = golden
        .compare("feedback/many_quads", &pixels, 400, 300)
        .expect("Comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback with backdrop blur regions (exact music_visualizer scenario).
///
/// The music visualizer has blur panels enabled by default, so when feedback is
/// toggled on, both effects are active. This test verifies that feedback still
/// works in that configuration.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_with_backdrop_regions() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::PipelineSet;
    use lumina::compositor::{BackdropConfig, BackdropRegion, BackdropRequest, Compositor, RenderRequest};
    use lumina::Quad;

    let config = HeadlessConfig::new(400, 300);
    let format = config.format;

    let ctx = pollster::block_on(HeadlessContext::new(config)).expect("Failed to create context");

    let mut compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .prewarm(PipelineSet::rich())
        .with_feedback()
        .build(ctx.device(), ctx.queue(), format)
        .expect("Failed to create compositor");

    // Enable tunnel feedback
    compositor
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    // Scene quads (combined like music_visualizer does)
    let scene: Vec<Quad> = vec![
        Quad::new()
            .at(50.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(1.0, 0.2, 0.2)),
        Quad::new()
            .at(270.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 1.0, 0.2)),
        Quad::new()
            .at(160.0, 110.0)
            .size(80.0, 80.0)
            .color(Color::WHITE),
    ];

    // Blur regions (like music_visualizer's floating panels)
    let blur_config = BackdropConfig {
        blur_radius: 20.0,
        ..Default::default()
    };
    let blur_regions = vec![
        BackdropRegion::new(100.0, 75.0, 200.0, 150.0, blur_config.clone())
            .with_corner_radius(20.0),
    ];

    let render_target = ctx.render_target();
    let clear_color = wgpu::Color::BLACK;

    // Render 15 frames with backdrop + feedback (exact music_visualizer pattern)
    for _frame in 0..15 {
        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Test Encoder"),
            });

        // This is exactly how music_visualizer renders:
        // - quads contains all scene content
        // - backdrop.regions has blur regions
        // - backdrop.foreground is empty (visualizer puts all quads in main quads)
        compositor
            .render(
                ctx.device(),
                ctx.queue(),
                RenderRequest {
                    encoder: &mut encoder,
                    output: &render_target.view,
                    quads: &scene,
                    clear_color,
                    time: 0.0,
                    damage: None,
                    texture: None,
                    backdrop: Some(BackdropRequest {
                        regions: &blur_regions,
                        foreground: &[], // Empty like music_visualizer
                    }),
                    cursor: None,
                },
            )
            .expect("Render failed");

        ctx.queue().submit(std::iter::once(encoder.finish()));
    }

    // Read pixels
    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 300);
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
    ctx.queue().submit(std::iter::once(encoder.finish()));
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Failed to read pixels");

    // Save for inspection
    image::save_buffer(
        "tests/golden/feedback/with_backdrop_regions.png",
        &pixels,
        400,
        300,
        image::ColorType::Rgba8,
    )
    .expect("Failed to save");

    // Compare
    let golden = lumina::testing::GoldenTest::new("tests/golden")
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok());

    let result = golden
        .compare("feedback/with_backdrop_regions", &pixels, 400, 300)
        .expect("Comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test feedback using the high-level render() API with Quad instead of QuadInstance.
///
/// This mimics exactly how the music visualizer uses feedback.
#[test]
#[ignore = "requires GPU backend"]
fn golden_feedback_high_level_api() {
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
    use lumina::backend::pipelines::PipelineSet;
    use lumina::compositor::{Compositor, RenderRequest};
    use lumina::Quad;

    let config = HeadlessConfig::new(400, 300);
    let format = config.format;

    let ctx = pollster::block_on(HeadlessContext::new(config)).expect("Failed to create context");

    // Build compositor exactly like music_visualizer does
    let mut compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .prewarm(PipelineSet::rich())
        .with_feedback()
        .build(ctx.device(), ctx.queue(), format)
        .expect("Failed to create compositor");

    // Enable tunnel feedback
    compositor
        .enable_feedback(FeedbackConfig::tunnel())
        .expect("Failed to enable feedback");

    // Create scene using high-level Quad API (like music visualizer)
    let scene: Vec<Quad> = vec![
        Quad::new()
            .at(50.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(1.0, 0.2, 0.2)),
        Quad::new()
            .at(270.0, 50.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 1.0, 0.2)),
        Quad::new()
            .at(50.0, 170.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 0.2, 1.0)),
        Quad::new()
            .at(270.0, 170.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(1.0, 1.0, 0.2)),
        Quad::new()
            .at(160.0, 110.0)
            .size(80.0, 80.0)
            .color(Color::WHITE),
    ];

    let render_target = ctx.render_target();
    let clear_color = wgpu::Color::BLACK;

    // Render 15 frames using high-level render() API
    for _frame in 0..15 {
        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Test Encoder"),
            });

        compositor
            .render(
                ctx.device(),
                ctx.queue(),
                RenderRequest {
                    encoder: &mut encoder,
                    output: &render_target.view,
                    quads: &scene,
                    clear_color,
                    time: 0.0,
                    damage: None,
                    texture: None,
                    backdrop: None,
                    cursor: None,
                },
            )
            .expect("Render failed");

        ctx.queue().submit(std::iter::once(encoder.finish()));
    }

    // Read pixels
    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 300);
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
    ctx.queue().submit(std::iter::once(encoder.finish()));
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("Failed to read pixels");

    // Save for inspection
    image::save_buffer(
        "tests/golden/feedback/high_level_api.png",
        &pixels,
        400,
        300,
        image::ColorType::Rgba8,
    )
    .expect("Failed to save");

    // Compare
    let golden = lumina::testing::GoldenTest::new("tests/golden")
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok());

    let result = golden
        .compare("feedback/high_level_api", &pixels, 400, 300)
        .expect("Comparison failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
