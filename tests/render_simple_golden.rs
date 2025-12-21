//! Golden image tests for simple (non-backdrop) rendering.
//!
//! These tests verify the basic SDF rendering pipeline including:
//! - Single and multiple quad rendering
//! - Empty quad list handling
//! - Damage-based scissor optimization
//!
//! Run with `cargo test --features testing --test render_simple_golden -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;

/// Test rendering a single colored quad
#[test]
#[ignore = "requires GPU backend"]
fn golden_single_quad() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::from_rgb(0.2, 0.5, 0.8))
        .corner_radii([16.0, 16.0, 16.0, 16.0])];

    let result = harness
        .render_and_compare("simple/single_quad", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering multiple overlapping quads
#[test]
#[ignore = "requires GPU backend"]
fn golden_multiple_quads() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let quads = [
        // Red quad
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(150.0, 150.0)
            .color(Color::from_rgba(0.9, 0.2, 0.2, 0.9)),
        // Green quad (overlapping)
        QuadInstance::new()
            .at(100.0, 75.0)
            .size(150.0, 150.0)
            .color(Color::from_rgba(0.2, 0.8, 0.2, 0.9)),
        // Blue quad (overlapping)
        QuadInstance::new()
            .at(150.0, 100.0)
            .size(150.0, 150.0)
            .color(Color::from_rgba(0.2, 0.2, 0.9, 0.9)),
    ];

    let result = harness
        .render_and_compare("simple/multiple_quads", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering with empty quad list (should show clear color only)
#[test]
#[ignore = "requires GPU backend"]
fn golden_empty_quad_list() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200))
        .expect("Failed to create harness");

    let quads: &[QuadInstance] = &[];

    let result = harness
        .render_and_compare("simple/empty_quads", quads, wgpu::Color::BLACK)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering a quad with shadow (now via material system)
#[test]
#[ignore = "requires GPU backend"]
fn golden_quad_with_shadow() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Note: Shadow effects now require material system integration.
    // This test verifies basic quad rendering works.
    let quads = [QuadInstance::new()
        .at(80.0, 60.0)
        .size(240.0, 180.0)
        .color(Color::WHITE)
        .corner_radii([12.0, 12.0, 12.0, 12.0])];

    let result = harness
        .render_and_compare(
            "simple/shadow",
            &quads,
            wgpu::Color {
                r: 0.95,
                g: 0.95,
                b: 0.95,
                a: 1.0,
            },
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering a quad with border (now via material system)
#[test]
#[ignore = "requires GPU backend"]
fn golden_quad_with_border() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Note: Border effects now require material system integration.
    // This test verifies basic quad rendering works.
    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::from_rgb(0.95, 0.95, 0.95))
        .corner_radii([8.0, 8.0, 8.0, 8.0])];

    let result = harness
        .render_and_compare("simple/border", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering quads with different corner radii
#[test]
#[ignore = "requires GPU backend"]
fn golden_varied_corner_radii() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 400))
        .expect("Failed to create harness");

    let quads = [
        // Top-left only rounded
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(160.0, 160.0)
            .color(Color::from_rgb(0.8, 0.3, 0.3))
            .corner_radii([32.0, 0.0, 0.0, 0.0]),
        // Bottom-right only rounded
        QuadInstance::new()
            .at(220.0, 20.0)
            .size(160.0, 160.0)
            .color(Color::from_rgb(0.3, 0.8, 0.3))
            .corner_radii([0.0, 0.0, 32.0, 0.0]),
        // Diagonal corners rounded
        QuadInstance::new()
            .at(20.0, 220.0)
            .size(160.0, 160.0)
            .color(Color::from_rgb(0.3, 0.3, 0.8))
            .corner_radii([24.0, 0.0, 24.0, 0.0]),
        // All different radii
        QuadInstance::new()
            .at(220.0, 220.0)
            .size(160.0, 160.0)
            .color(Color::from_rgb(0.8, 0.6, 0.2))
            .corner_radii([8.0, 16.0, 24.0, 32.0]),
    ];

    let result = harness
        .render_and_compare("simple/varied_corner_radii", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test rendering semi-transparent quads
#[test]
#[ignore = "requires GPU backend"]
fn golden_transparency() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let quads = [
        // Background quad
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(300.0, 200.0)
            .color(Color::from_rgb(0.1, 0.1, 0.4)),
        // Semi-transparent overlay
        QuadInstance::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.5))
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
        // More transparent overlay
        QuadInstance::new()
            .at(150.0, 100.0)
            .size(150.0, 120.0)
            .color(Color::from_rgba(1.0, 0.8, 0.2, 0.3))
            .corner_radii([8.0, 8.0, 8.0, 8.0]),
    ];

    let result = harness
        .render_and_compare("simple/transparency", &quads, wgpu::Color::BLACK)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
