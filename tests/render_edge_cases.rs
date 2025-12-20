//! Edge case tests for rendering robustness.
//!
//! These tests verify that the rendering pipeline handles unusual or
//! boundary conditions correctly without crashes or visual artifacts.
//!
//! Run with `cargo test --features testing --test render_edge_cases -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::CompositorTestHarness;

/// Test rendering zero-sized quads (should be invisible but not crash)
#[test]
#[ignore = "requires GPU backend"]
fn golden_zero_size_quads() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let quads = [
        // Zero width
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(0.0, 100.0)
            .color(Color::from_rgb(1.0, 0.0, 0.0)), // Red
        // Zero height
        QuadInstance::new()
            .at(100.0, 50.0)
            .size(100.0, 0.0)
            .color(Color::from_rgb(0.0, 1.0, 0.0)), // Green
        // Both zero
        QuadInstance::new()
            .at(75.0, 100.0)
            .size(0.0, 0.0)
            .color(Color::from_rgb(0.0, 0.0, 1.0)), // Blue
        // Normal quad for reference
        QuadInstance::new()
            .at(60.0, 60.0)
            .size(80.0, 80.0)
            .color(Color::from_rgba(0.5, 0.5, 0.5, 0.5)),
    ];

    let result = harness
        .render_and_compare("edge_cases/zero_size_quads", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering quads with negative coordinates
#[test]
#[ignore = "requires GPU backend"]
fn golden_negative_position() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let quads = [
        // Partially offscreen left
        QuadInstance::new()
            .at(-50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.8, 0.2, 0.2)),
        // Partially offscreen top
        QuadInstance::new()
            .at(100.0, -30.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 0.8, 0.2)),
        // Partially offscreen top-left corner
        QuadInstance::new()
            .at(-25.0, -25.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.2, 0.2, 0.8)),
    ];

    let result = harness
        .render_and_compare("edge_cases/negative_position", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering quads larger than viewport
#[test]
#[ignore = "requires GPU backend"]
fn golden_oversized_quads() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let quads = [
        // Much larger than viewport
        QuadInstance::new()
            .at(-100.0, -100.0)
            .size(400.0, 400.0)
            .color(Color::from_rgb(0.3, 0.5, 0.7)),
        // Smaller overlay for reference
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.5)),
    ];

    let result = harness
        .render_and_compare("edge_cases/oversized_quads", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering with extremely large corner radii (larger than quad)
#[test]
#[ignore = "requires GPU backend"]
fn golden_oversized_corner_radii() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 200))
        .expect("Failed to create harness");

    let quads = [
        // Radius larger than half the smaller dimension (should clamp to pill)
        QuadInstance::new()
            .at(20.0, 50.0)
            .size(80.0, 100.0)
            .color(Color::from_rgb(0.8, 0.3, 0.3))
            .corner_radii([100.0, 100.0, 100.0, 100.0]),
        // Radius larger than both dimensions
        QuadInstance::new()
            .at(120.0, 50.0)
            .size(60.0, 80.0)
            .color(Color::from_rgb(0.3, 0.8, 0.3))
            .corner_radii([200.0, 200.0, 200.0, 200.0]),
        // Normal for comparison
        QuadInstance::new()
            .at(200.0, 50.0)
            .size(80.0, 100.0)
            .color(Color::from_rgb(0.3, 0.3, 0.8))
            .corner_radii([20.0, 20.0, 20.0, 20.0]),
    ];

    let result = harness
        .render_and_compare("edge_cases/oversized_corner_radii", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test backdrop region near viewport edge (within bounds)
#[test]
#[ignore = "requires GPU backend"]
fn golden_backdrop_at_edge() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 200))
        .expect("Failed to create harness");

    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(300.0, 200.0)
            .color(Color::from_rgb(0.3, 0.5, 0.7)),
        QuadInstance::new()
            .at(100.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.9, 0.8, 0.2)),
    ];

    let regions = [
        // Region at right edge (but within bounds)
        BackdropRegion::frosted_glass(200.0, 50.0, 100.0, 100.0),
        // Region at bottom edge (but within bounds)
        BackdropRegion::frosted_glass(50.0, 100.0, 100.0, 100.0),
        // Region at corner
        BackdropRegion::frosted_glass(200.0, 100.0, 100.0, 100.0),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "edge_cases/backdrop_at_edge",
            &background,
            &regions,
            &foreground,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test backdrop with zero blur radius (should just composite without blur)
#[test]
#[ignore = "requires GPU backend"]
fn golden_zero_blur_radius() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 200))
        .expect("Failed to create harness");

    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(150.0, 200.0)
            .color(Color::from_rgb(0.8, 0.2, 0.2)),
        QuadInstance::new()
            .at(150.0, 0.0)
            .size(150.0, 200.0)
            .color(Color::from_rgb(0.2, 0.2, 0.8)),
    ];

    let mut config = BackdropConfig::default();
    config.blur_radius = 0.0;

    let regions = [BackdropRegion::new(75.0, 50.0, 150.0, 100.0, config).with_corner_radius(12.0)];

    let foreground = vec![QuadInstance::new()
        .at(75.0, 50.0)
        .size(150.0, 100.0)
        .color(Color::from_rgba(1.0, 1.0, 1.0, 0.3))
        .corner_radii([12.0, 12.0, 12.0, 12.0])];

    let result = harness
        .render_backdrop_and_compare(
            "edge_cases/zero_blur_radius",
            &background,
            &regions,
            &foreground,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test many overlapping quads (stress test for blending)
#[test]
#[ignore = "requires GPU backend"]
fn golden_many_overlapping_quads() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 300))
        .expect("Failed to create harness");

    // Create 100 overlapping semi-transparent quads
    let mut quads = Vec::with_capacity(100);
    for i in 0..100 {
        let x = (i % 10) as f32 * 20.0 + 20.0;
        let y = (i / 10) as f32 * 20.0 + 20.0;
        let hue = (i as f32 / 100.0) * 360.0;

        // Simple HSL-like color mapping
        let (r, g, b) = hsl_to_rgb(hue, 0.7, 0.5);

        quads.push(
            QuadInstance::new()
                .at(x, y)
                .size(60.0, 60.0)
                .color(Color::from_rgba(r, g, b, 0.3))
                .corner_radii([8.0, 8.0, 8.0, 8.0]),
        );
    }

    let result = harness
        .render_and_compare("edge_cases/many_overlapping", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Simple HSL to RGB conversion for test colors
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}

/// Test extremely small quads (subpixel rendering)
#[test]
#[ignore = "requires GPU backend"]
fn golden_subpixel_quads() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let quads = [
        // 1px quad
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(1.0, 1.0)
            .color(Color::BLACK),
        // 0.5px quad
        QuadInstance::new()
            .at(100.0, 50.0)
            .size(0.5, 0.5)
            .color(Color::BLACK),
        // Very thin line
        QuadInstance::new()
            .at(50.0, 100.0)
            .size(100.0, 0.5)
            .color(Color::BLACK),
        // Normal quad for reference
        QuadInstance::new()
            .at(70.0, 130.0)
            .size(60.0, 40.0)
            .color(Color::from_rgb(0.5, 0.5, 0.5)),
    ];

    let result = harness
        .render_and_compare("edge_cases/subpixel_quads", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test transparency extremes
#[test]
#[ignore = "requires GPU backend"]
fn golden_transparency_extremes() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 200))
        .expect("Failed to create harness");

    let quads = [
        // Fully opaque
        QuadInstance::new()
            .at(20.0, 50.0)
            .size(60.0, 100.0)
            .color(Color::from_rgba(0.8, 0.2, 0.2, 1.0)),
        // Very slightly transparent
        QuadInstance::new()
            .at(90.0, 50.0)
            .size(60.0, 100.0)
            .color(Color::from_rgba(0.2, 0.8, 0.2, 0.99)),
        // 50% transparent
        QuadInstance::new()
            .at(160.0, 50.0)
            .size(60.0, 100.0)
            .color(Color::from_rgba(0.2, 0.2, 0.8, 0.5)),
        // Very transparent
        QuadInstance::new()
            .at(230.0, 50.0)
            .size(60.0, 100.0)
            .color(Color::from_rgba(0.8, 0.8, 0.2, 0.01)),
        // Fully transparent (invisible)
        QuadInstance::new()
            .at(100.0, 75.0)
            .size(100.0, 50.0)
            .color(Color::from_rgba(0.0, 0.0, 0.0, 0.0)),
    ];

    let result = harness
        .render_and_compare("edge_cases/transparency_extremes", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
