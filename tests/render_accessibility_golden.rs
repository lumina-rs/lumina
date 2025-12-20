//! Golden image tests for accessibility rendering features.
//!
//! These tests verify accessibility-related rendering including:
//! - Reduced transparency fallback (per-region config)
//! - Solid color alternatives to blur effects
//! - High contrast modes
//!
//! Run with `cargo test --features testing --test render_accessibility_golden -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::CompositorTestHarness;

/// Helper to create a colorful background pattern
fn create_background() -> Vec<QuadInstance> {
    vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::from_rgb(0.2, 0.4, 0.8)),
        QuadInstance::new()
            .at(200.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::from_rgb(0.8, 0.3, 0.5)),
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(1.0, 0.8, 0.2)),
        QuadInstance::new()
            .at(250.0, 150.0)
            .size(80.0, 80.0)
            .color(Color::from_rgb(0.2, 0.8, 0.4)),
    ]
}

/// Test reduced transparency mode - blur replaced with solid fallback
#[test]
#[ignore = "requires GPU backend"]
fn golden_reduced_transparency() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // Use with_reduced_transparency to enable solid fallback for this region
    let config = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::from_rgba(0.9, 0.9, 0.92, 0.95)));

    let regions = [BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(12.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/reduced_transparency",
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

/// Test solid fallback color customization (dark mode)
#[test]
#[ignore = "requires GPU backend"]
fn golden_solid_fallback_dark() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // Vibrant dark with reduced transparency shows dark solid fallback
    let config = BackdropConfig::vibrant_dark()
        .with_reduced_transparency(Some(Color::from_rgba(0.15, 0.15, 0.18, 0.95)));

    let regions = [BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(12.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/solid_fallback_dark",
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

/// Test multiple solid fallback regions with different configs
#[test]
#[ignore = "requires GPU backend"]
fn golden_multiple_solid_regions() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // Multiple regions with different reduced_transparency colors
    let config_light = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::from_rgba(0.95, 0.95, 0.95, 0.95)));

    let config_dark = BackdropConfig::vibrant_dark()
        .with_reduced_transparency(Some(Color::from_rgba(0.15, 0.15, 0.15, 0.95)));

    // Third region uses blur (no reduced_transparency)
    let config_blur = BackdropConfig::frosted_glass();

    let regions = [
        BackdropRegion::new(30.0, 50.0, 150.0, 100.0, config_light).with_corner_radius(8.0),
        BackdropRegion::new(220.0, 50.0, 150.0, 100.0, config_dark).with_corner_radius(8.0),
        BackdropRegion::new(125.0, 170.0, 150.0, 100.0, config_blur).with_corner_radius(8.0),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/multiple_solid_regions",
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

/// Test blur vs solid side by side
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_vs_solid_comparison() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // Left region uses blur
    let config_blur = BackdropConfig::frosted_glass();

    // Right region uses solid fallback
    let config_solid = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::from_rgba(0.9, 0.9, 0.92, 0.9)));

    let regions = [
        BackdropRegion::new(30.0, 75.0, 150.0, 150.0, config_blur).with_corner_radius(12.0),
        BackdropRegion::new(220.0, 75.0, 150.0, 150.0, config_solid).with_corner_radius(12.0),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/blur_vs_solid",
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

/// Test solid fallback with custom colors
#[test]
#[ignore = "requires GPU backend"]
fn golden_custom_fallback_colors() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // Custom colored fallbacks
    let config_blue = BackdropConfig::default()
        .with_reduced_transparency(Some(Color::from_rgba(0.2, 0.4, 0.8, 0.9)));

    let config_green = BackdropConfig::default()
        .with_reduced_transparency(Some(Color::from_rgba(0.2, 0.7, 0.3, 0.9)));

    let config_red = BackdropConfig::default()
        .with_reduced_transparency(Some(Color::from_rgba(0.8, 0.2, 0.2, 0.9)));

    let regions = [
        BackdropRegion::new(30.0, 100.0, 100.0, 100.0, config_blue).with_corner_radius(12.0),
        BackdropRegion::new(150.0, 100.0, 100.0, 100.0, config_green).with_corner_radius(12.0),
        BackdropRegion::new(270.0, 100.0, 100.0, 100.0, config_red).with_corner_radius(12.0),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/custom_fallback_colors",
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

/// Test solid fallback preserves corner radii
#[test]
#[ignore = "requires GPU backend"]
fn golden_fallback_corner_radii() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    // All regions use reduced_transparency to test solid rendering with various corners
    let config = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::from_rgba(0.9, 0.9, 0.92, 0.9)));

    let regions = [
        // Sharp corners
        BackdropRegion::new(20.0, 20.0, 120.0, 80.0, config.clone()),
        // Uniform corners
        BackdropRegion::new(160.0, 20.0, 120.0, 80.0, config.clone()).with_corner_radius(16.0),
        // Mixed corners
        BackdropRegion::new(20.0, 120.0, 120.0, 80.0, config.clone())
            .with_corner_radii([0.0, 24.0, 0.0, 24.0]),
        // Pill shape
        BackdropRegion::new(160.0, 120.0, 120.0, 80.0, config.clone()).with_corner_radius(40.0),
        // Large single corner
        BackdropRegion::new(90.0, 220.0, 220.0, 60.0, config)
            .with_corner_radii([32.0, 4.0, 32.0, 4.0]),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "accessibility/fallback_corner_radii",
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
