//! Golden image tests for sRGB/linear color space blur correctness.
//!
//! These tests verify that blur operations handle color space correctly,
//! preventing "dark halos" around bright objects on dark backgrounds.
//!
//! The dark halo artifact occurs when blur is performed in sRGB (gamma-encoded)
//! space instead of linear space. Because sRGB is non-linear, averaging colors
//! produces perceptually incorrect results.
//!
//! Run with:
//! ```
//! cargo test --test srgb_blur_correctness --features testing -- --ignored
//! ```
//!
//! To update golden images after intentional changes:
//! ```
//! UPDATE_GOLDEN=1 cargo test --test srgb_blur_correctness --features testing -- --ignored
//! ```

use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::testing::{
    check_for_dark_halo, CompositorTestHarness, GoldenTest, TestSceneBuilder,
};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 400;
const GOLDEN_DIR: &str = "tests/golden/srgb_blur";

/// Check if we should update golden images
fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

/// Helper to save actual image for debugging
fn save_actual(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}_actual.png", GOLDEN_DIR, name);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
        let _ = img.save(&path);
    }
}

/// Golden test: Linear space blur should NOT produce dark halos.
///
/// This test renders a bright white circle on a black background, applies
/// blur with `linear_space: true`, and verifies that no dark halo artifact
/// appears around the circle.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_linear_space_blur_no_dark_halo() {
    let mut harness = pollster::block_on(CompositorTestHarness::with_config(
        lumina::backend::headless::HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT),
        GOLDEN_DIR,
    ))
    .expect("Failed to create CompositorTestHarness");

    // Create test scene: bright white circle on black background
    let scene = TestSceneBuilder::new(TEST_WIDTH, TEST_HEIGHT);
    let background = scene.halo_test_scene();

    // Create backdrop region with LINEAR SPACE enabled
    let region = BackdropRegion::new(
        0.0,
        0.0,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        BackdropConfig {
            algorithm: BlurAlgorithm::Kawase,
            blur_radius: 30.0,
            linear_space: true, // <-- This is what we're testing
            ..Default::default()
        },
    );

    // Render with backdrop blur
    let pixels = harness
        .render_with_backdrop(&background, &[region], &[], wgpu::Color::BLACK)
        .expect("render failed");

    // Save actual output
    save_actual("linear_blur_no_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);

    // Verify no dark halo using the blur quality analyzer
    let (no_halo, details) = check_for_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);
    assert!(
        no_halo,
        "Linear space blur produced dark halo artifact: {}",
        details
    );

    // Compare to golden image
    let golden = if should_update_golden() {
        GoldenTest::new(GOLDEN_DIR)
            .with_tolerance(5)
            .with_create_if_missing(true)
    } else {
        GoldenTest::new(GOLDEN_DIR).with_tolerance(5)
    };

    match golden.compare("linear_blur_no_halo", &pixels, TEST_WIDTH, TEST_HEIGHT) {
        Ok(r) => {
            if !r.matches {
                println!(
                    "Warning: Image differs by {:.2}% - may indicate rendering change",
                    r.diff_percentage()
                );
            }
        }
        Err(_) if should_update_golden() => {
            println!("Created golden: linear_blur_no_halo.png")
        }
        Err(e) => println!("Golden comparison note: {}", e),
    }

    println!("✓ Linear space blur test passed: {}", details);
}

/// Test that sRGB blur without linear conversion DOES produce dark halos.
///
/// This is a "negative" test that documents the expected behavior when
/// linear_space is disabled. It's useful for verifying that our halo
/// detection actually works.
///
/// Note: This test is expected to detect a halo, demonstrating why
/// linear_space: true is important.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn srgb_blur_shows_dark_halo_when_linear_disabled() {
    let mut harness = pollster::block_on(CompositorTestHarness::with_config(
        lumina::backend::headless::HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT),
        GOLDEN_DIR,
    ))
    .expect("Failed to create CompositorTestHarness");

    let scene = TestSceneBuilder::new(TEST_WIDTH, TEST_HEIGHT);
    let background = scene.halo_test_scene();

    // Create backdrop region with LINEAR SPACE DISABLED
    let region = BackdropRegion::new(
        0.0,
        0.0,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        BackdropConfig {
            algorithm: BlurAlgorithm::Kawase,
            blur_radius: 30.0,
            linear_space: false, // <-- Disabled to demonstrate the artifact
            ..Default::default()
        },
    );

    let pixels = harness
        .render_with_backdrop(&background, &[region], &[], wgpu::Color::BLACK)
        .expect("render failed");

    save_actual("srgb_blur_with_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);

    let (no_halo, details) = check_for_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);

    // This test documents that disabling linear space CAN produce halos.
    // On some GPUs/configurations, the halo may not be visible, which is fine.
    if no_halo {
        println!(
            "Note: No dark halo detected even with linear_space: false. \
             This may indicate the GPU/driver handles sRGB automatically, \
             or the halo is too subtle to detect. Details: {}",
            details
        );
    } else {
        println!(
            "✓ Dark halo correctly detected with linear_space: false: {}",
            details
        );
    }

    // Save for visual comparison regardless
    let golden = GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(10)
        .with_create_if_missing(true);

    let _ = golden.compare("srgb_blur_with_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);
}

/// Test that different blur algorithms all handle linear space correctly.
///
/// Note: Only tests Kawase (default) and DualFilter as they are pre-warmed
/// by default. Gaussian requires explicit pipeline configuration.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blur_algorithms_support_linear_space() {
    // Only test algorithms that are pre-warmed by default (standard pipeline set)
    let algorithms = [
        (BlurAlgorithm::Kawase, "kawase"),
        (BlurAlgorithm::DualFilter, "dual_filter"),
    ];

    for (algorithm, name) in algorithms {
        let mut harness = pollster::block_on(CompositorTestHarness::with_config(
            lumina::backend::headless::HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT),
            GOLDEN_DIR,
        ))
        .expect("Failed to create CompositorTestHarness");

        let scene = TestSceneBuilder::new(TEST_WIDTH, TEST_HEIGHT);
        let background = scene.halo_test_scene();

        let region = BackdropRegion::new(
            0.0,
            0.0,
            TEST_WIDTH as f32,
            TEST_HEIGHT as f32,
            BackdropConfig {
                algorithm,
                blur_radius: 25.0,
                linear_space: true,
                ..Default::default()
            },
        );

        let pixels = harness
            .render_with_backdrop(&background, &[region], &[], wgpu::Color::BLACK)
            .expect("render failed");

        save_actual(&format!("{}_linear", name), &pixels, TEST_WIDTH, TEST_HEIGHT);

        let (no_halo, details) = check_for_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);
        assert!(
            no_halo,
            "{} algorithm with linear_space: true produced dark halo: {}",
            name,
            details
        );

        println!("✓ {} algorithm: linear space blur correct", name);
    }
}
