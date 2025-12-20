//! Golden image tests for backdrop blur rendering.
//!
//! These tests verify the multi-pass backdrop blur pipeline including:
//! - Single and multiple blur regions
//! - Different blur algorithms (Gaussian, Kawase, DualFilter)
//! - Different blur radii
//! - Vibrancy and color overlays
//!
//! Run with `cargo test --features testing --test render_backdrop_golden -- --ignored`
//! Update golden images with `UPDATE_GOLDEN=1 cargo test ...`

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::testing::CompositorTestHarness;

/// Helper to create a colorful background pattern
fn create_background() -> Vec<QuadInstance> {
    vec![
        // Base gradient-like pattern
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::from_rgb(0.2, 0.4, 0.8)),
        QuadInstance::new()
            .at(200.0, 0.0)
            .size(200.0, 300.0)
            .color(Color::from_rgb(0.8, 0.3, 0.5)),
        // Some overlaid shapes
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

/// Test single backdrop blur region with default config
#[test]
#[ignore = "requires GPU backend"]
fn golden_single_blur_region() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();
    let regions = [BackdropRegion::frosted_glass(100.0, 75.0, 200.0, 150.0)
        .with_corner_radius(12.0)];

    let foreground = [
        // Semi-transparent overlay on the blur region
        QuadInstance::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.1))
            .corner_radii([12.0, 12.0, 12.0, 12.0]),
    ];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/single_region",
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

/// Test multiple backdrop blur regions
#[test]
#[ignore = "requires GPU backend"]
fn golden_multiple_blur_regions() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();
    let regions = [
        BackdropRegion::frosted_glass(20.0, 20.0, 150.0, 100.0).with_corner_radius(8.0),
        BackdropRegion::frosted_glass(230.0, 50.0, 150.0, 100.0).with_corner_radius(8.0),
        BackdropRegion::frosted_glass(100.0, 180.0, 200.0, 100.0).with_corner_radius(8.0),
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/multiple_regions",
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

/// Test backdrop blur with Kawase algorithm
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_kawase() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    let mut config = BackdropConfig::default();
    config.blur_radius = 20.0;
    config.algorithm = BlurAlgorithm::Kawase;

    let regions = [BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(16.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/blur_kawase",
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

/// Test backdrop blur with Gaussian algorithm
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_gaussian() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    let mut config = BackdropConfig::default();
    config.blur_radius = 15.0;
    config.algorithm = BlurAlgorithm::Gaussian;

    let regions = [BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(16.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/blur_gaussian",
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

/// Test backdrop blur with DualFilter algorithm
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_dual_filter() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    let mut config = BackdropConfig::default();
    config.blur_radius = 25.0;
    config.algorithm = BlurAlgorithm::DualFilter;

    let regions = [BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(16.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/blur_dual_filter",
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

/// Test different blur radii
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_radii_comparison() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(600, 200))
        .expect("Failed to create harness");

    // Striped background to show blur effect clearly
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(600.0, 200.0)
            .color(Color::WHITE),
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(60.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(120.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(180.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(240.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(300.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(360.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(420.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(480.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
        QuadInstance::new()
            .at(540.0, 0.0)
            .size(30.0, 200.0)
            .color(Color::BLACK),
    ];

    let regions = [
        // Small blur
        {
            let mut config = BackdropConfig::default();
            config.blur_radius = 5.0;
            BackdropRegion::new(20.0, 50.0, 120.0, 100.0, config)
        },
        // Medium blur
        {
            let mut config = BackdropConfig::default();
            config.blur_radius = 15.0;
            BackdropRegion::new(160.0, 50.0, 120.0, 100.0, config)
        },
        // Large blur
        {
            let mut config = BackdropConfig::default();
            config.blur_radius = 30.0;
            BackdropRegion::new(300.0, 50.0, 120.0, 100.0, config)
        },
        // Very large blur
        {
            let mut config = BackdropConfig::default();
            config.blur_radius = 50.0;
            BackdropRegion::new(440.0, 50.0, 120.0, 100.0, config)
        },
    ];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/blur_radii",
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

/// Test vibrant dark style (macOS-like dark material)
#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_dark() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    // Light colorful background
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::from_rgb(0.9, 0.85, 0.8)),
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.8, 0.3, 0.3)),
        QuadInstance::new()
            .at(250.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.3, 0.7, 0.3)),
        QuadInstance::new()
            .at(150.0, 150.0)
            .size(100.0, 100.0)
            .color(Color::from_rgb(0.3, 0.3, 0.8)),
    ];

    let regions = [BackdropRegion::vibrant_dark(80.0, 100.0, 240.0, 120.0).with_corner_radius(16.0)];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/vibrant_dark",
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

/// Test backdrop with foreground content
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_with_foreground() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();

    let regions = [BackdropRegion::frosted_glass(75.0, 50.0, 250.0, 200.0).with_corner_radius(20.0)];

    // Foreground content on top of the blur
    let foreground = vec![
        // Panel border
        QuadInstance::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.3))
            .corner_radii([20.0, 20.0, 20.0, 20.0])
            .border(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.5)),
        // Title bar
        QuadInstance::new()
            .at(85.0, 60.0)
            .size(230.0, 30.0)
            .color(Color::from_rgba(0.0, 0.0, 0.0, 0.2))
            .corner_radii([8.0, 8.0, 0.0, 0.0]),
        // Button
        QuadInstance::new()
            .at(150.0, 180.0)
            .size(100.0, 40.0)
            .color(Color::from_rgba(0.2, 0.5, 0.9, 0.9))
            .corner_radii([8.0, 8.0, 8.0, 8.0]),
    ];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/with_foreground",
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

/// Test empty backdrop regions (should render background only)
#[test]
#[ignore = "requires GPU backend"]
fn golden_empty_regions() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness");

    let background = create_background();
    let regions: &[BackdropRegion] = &[];
    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/empty_regions",
            &background,
            regions,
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
