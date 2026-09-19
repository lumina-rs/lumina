//! Golden image tests for backdrop blur rendering.
//!
//! These tests verify the multi-pass backdrop blur pipeline including:
//! - Single and multiple blur regions
//! - Different blur algorithms (Gaussian, Kawase, DualFilter)
//! - Different blur radii
//! - Vibrancy and color overlays

use crate::common::create_backdrop_background;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm};
use lumina::testing::CompositorTestHarness;
use lumina::{ColorScheme, GlassVariant};

/// Test single backdrop blur region with default config
#[test]
#[ignore = "requires GPU backend"]
fn golden_single_blur_region() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create harness")
        .with_blur_criterion();

    let background = create_backdrop_background();
    let regions =
        [BackdropRegion::frosted_glass(100.0, 75.0, 200.0, 150.0).with_corner_radius(12.0)];

    let foreground = [
        // Semi-transparent overlay on the blur region
        QuadInstance::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .color(Color::srgba(1.0, 1.0, 1.0, 0.1))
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
        .expect("Failed to create harness")
        .with_blur_criterion();

    let background = create_backdrop_background();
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
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let background = create_backdrop_background();

    let config = BackdropConfig {
        blur_radius: 20.0,
        algorithm: BlurAlgorithm::Kawase,
        ..BackdropConfig::default()
    };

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
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let background = create_backdrop_background();

    let config = BackdropConfig {
        blur_radius: 15.0,
        algorithm: BlurAlgorithm::Gaussian,
        ..BackdropConfig::default()
    };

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
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let background = create_backdrop_background();

    let config = BackdropConfig {
        blur_radius: 25.0,
        algorithm: BlurAlgorithm::DualFilter,
        ..BackdropConfig::default()
    };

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

/// Every algorithm lands on the same σ, and each one actually runs.
///
/// The same scene is rendered with Kawase, DualFilter and Gaussian at a radius
/// inside Kawase's reach: the frames must agree closely (the planners target
/// one σ) yet not be bit-identical (a silent fallback to one pipeline would
/// reproduce it exactly). Past Kawase's reach the plan escalates to DualFilter,
/// so those two frames are the same bytes.
#[test]
#[ignore = "requires GPU backend"]
fn every_algorithm_lands_on_the_same_sigma_and_kawase_escalates_past_its_reach() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let background = create_backdrop_background();
    let foreground: Vec<QuadInstance> = vec![];
    let mut render = |algorithm, blur_radius| {
        let region = [BackdropRegion::new(
            100.0,
            75.0,
            200.0,
            150.0,
            BackdropConfig {
                blur_radius,
                algorithm,
                ..BackdropConfig::default()
            },
        )
        .with_corner_radius(16.0)];
        harness
            .render_with_backdrop(&background, &region, &foreground, wgpu::Color::WHITE)
            .expect("render failed")
    };
    let differing = |a: &[u8], b: &[u8], tolerance: i16| {
        assert_eq!(a.len(), b.len(), "frame sizes must match");
        a.as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .filter(|(k, d)| (0..3).any(|c| (k[c] as i16 - d[c] as i16).abs() > tolerance))
            .count()
    };
    let total = (400 * 300) as f32;

    let kawase = render(BlurAlgorithm::Kawase, 16.0);
    let dual_filter = render(BlurAlgorithm::DualFilter, 16.0);
    let gaussian = render(BlurAlgorithm::Gaussian, 16.0);
    for (name, other) in [("DualFilter", &dual_filter), ("Gaussian", &gaussian)] {
        assert!(
            differing(&kawase, other, 0) > 0,
            "{name} rendered the same bytes as Kawase; its pipeline did not run"
        );
        let percent = differing(&kawase, other, 8) as f32 / total * 100.0;
        assert!(
            percent < 1.0,
            "{name} differs from Kawase by more than 8/255 on {percent:.2}% of pixels; \
             the planners disagree on σ"
        );
    }

    let kawase = render(BlurAlgorithm::Kawase, 25.0);
    let dual_filter = render(BlurAlgorithm::DualFilter, 25.0);
    assert_eq!(
        differing(&kawase, &dual_filter, 0),
        0,
        "blur(25) is past Kawase's eight iterations at capture 0.5; the plan should escalate"
    );
}

/// Test different blur radii
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_radii_comparison() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(600, 200)).expect("Failed to create harness");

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
        BackdropRegion::new(
            20.0,
            50.0,
            120.0,
            100.0,
            BackdropConfig {
                blur_radius: 5.0,
                ..BackdropConfig::default()
            },
        ),
        // Medium blur
        BackdropRegion::new(
            160.0,
            50.0,
            120.0,
            100.0,
            BackdropConfig {
                blur_radius: 15.0,
                ..BackdropConfig::default()
            },
        ),
        // Large blur
        BackdropRegion::new(
            300.0,
            50.0,
            120.0,
            100.0,
            BackdropConfig {
                blur_radius: 30.0,
                ..BackdropConfig::default()
            },
        ),
        // Very large blur
        BackdropRegion::new(
            440.0,
            50.0,
            120.0,
            100.0,
            BackdropConfig {
                blur_radius: 50.0,
                ..BackdropConfig::default()
            },
        ),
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
        .expect("Failed to create harness")
        .with_blur_criterion();

    // Light colorful background
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::srgb(0.9, 0.85, 0.8)),
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::srgb(0.8, 0.3, 0.3)),
        QuadInstance::new()
            .at(250.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::srgb(0.3, 0.7, 0.3)),
        QuadInstance::new()
            .at(150.0, 150.0)
            .size(100.0, 100.0)
            .color(Color::srgb(0.3, 0.3, 0.8)),
    ];

    let regions =
        [BackdropRegion::vibrant_dark(80.0, 100.0, 240.0, 120.0).with_corner_radius(16.0)];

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
        .expect("Failed to create harness")
        .with_blur_criterion();

    let background = create_backdrop_background();

    let regions =
        [BackdropRegion::frosted_glass(75.0, 50.0, 250.0, 200.0).with_corner_radius(20.0)];

    // Foreground content on top of the blur
    let foreground = vec![
        // Panel
        QuadInstance::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .color(Color::srgba(1.0, 1.0, 1.0, 0.3))
            .corner_radii([20.0, 20.0, 20.0, 20.0]),
        // Title bar
        QuadInstance::new()
            .at(85.0, 60.0)
            .size(230.0, 30.0)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.2))
            .corner_radii([8.0, 8.0, 0.0, 0.0]),
        // Button
        QuadInstance::new()
            .at(150.0, 180.0)
            .size(100.0, 40.0)
            .color(Color::srgba(0.2, 0.5, 0.9, 0.9))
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
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let background = create_backdrop_background();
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

/// Test convex lens UV displacement (Liquid Glass Phase 2)
///
/// This tests the magnification effect where the center of the glass element
/// appears to magnify the content behind it, simulating a convex glass lens.
#[test]
#[ignore = "requires GPU backend"]
fn golden_convex_lens_displacement() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a striped pattern background to make displacement visible
    let mut background = vec![
        // Base white background
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
    ];

    // Add vertical stripes to make displacement visible
    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.3, 0.5, 0.8)
        } else {
            Color::srgb(0.8, 0.5, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    // Also add horizontal stripes
    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.2, 0.7, 0.2, 0.3)
        } else {
            Color::srgba(0.7, 0.2, 0.7, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config with convex lens displacement
    let config = BackdropConfig {
        blur_radius: 6.0,            // Slight blur for softness
        displacement_shape: 1,       // ConvexLens
        displacement_strength: 0.35, // Moderate magnification - clearly visible
        displacement_ior: 1.5,       // Glass-like IOR
        ..BackdropConfig::default()
    };

    let regions = [BackdropRegion::new_rounded(
        120.0, 80.0, 160.0, 140.0, [20.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/convex_lens",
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

/// Test concave lens UV displacement (fisheye effect)
///
/// This tests the minification effect where the center of the glass element
/// appears to shrink the content behind it, like a peephole or security camera.
#[test]
#[ignore = "requires GPU backend"]
fn golden_concave_lens_displacement() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a striped pattern background to make displacement visible
    let mut background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
    ];

    // Add vertical stripes
    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.3, 0.5, 0.8)
        } else {
            Color::srgb(0.8, 0.5, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    // Add horizontal stripes
    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.2, 0.7, 0.2, 0.3)
        } else {
            Color::srgba(0.7, 0.2, 0.7, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config with concave lens displacement
    let config = BackdropConfig {
        blur_radius: 6.0,
        displacement_shape: 2, // ConcaveLens
        displacement_strength: 0.35,
        displacement_ior: 1.5,
        ..BackdropConfig::default()
    };

    let regions = [BackdropRegion::new_rounded(
        120.0, 80.0, 160.0, 140.0, [20.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/concave_lens",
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

/// Test ripple displacement (animated water waves)
///
/// This tests the concentric wave effect that simulates water ripples.
/// The test captures a single frame at time=0.
#[test]
#[ignore = "requires GPU backend"]
fn golden_ripple_displacement() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a striped pattern background
    let mut background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
    ];

    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.2, 0.4, 0.8)
        } else {
            Color::srgb(0.8, 0.6, 0.2)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.1, 0.6, 0.3, 0.3)
        } else {
            Color::srgba(0.6, 0.1, 0.6, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config with ripple displacement
    let config = BackdropConfig {
        blur_radius: 4.0,
        displacement_shape: 3,       // Ripple
        displacement_strength: 0.12, // Wave amplitude
        displacement_ior: 1.5,       // Wave frequency multiplier
        ..BackdropConfig::default()
    };

    let regions = [BackdropRegion::new_rounded(
        120.0, 80.0, 160.0, 140.0, [20.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/ripple",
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

/// Test heat haze displacement (animated shimmer)
///
/// This tests the wavy distortion effect that simulates heat rising.
/// The test captures a single frame at time=0.
#[test]
#[ignore = "requires GPU backend"]
fn golden_heat_haze_displacement() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a striped pattern background
    let mut background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
    ];

    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.8, 0.3, 0.2)
        } else {
            Color::srgb(0.9, 0.7, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.9, 0.5, 0.1, 0.3)
        } else {
            Color::srgba(0.7, 0.2, 0.1, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config with heat haze displacement
    let config = BackdropConfig {
        blur_radius: 4.0,
        displacement_shape: 4,       // HeatHaze
        displacement_strength: 0.06, // Distortion amount
        displacement_ior: 1.2,       // Noise scale
        ..BackdropConfig::default()
    };

    let regions = [BackdropRegion::new_rounded(
        120.0, 80.0, 160.0, 140.0, [20.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/heat_haze",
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

/// Test swirl displacement (rotational vortex)
///
/// This tests the swirling effect that rotates UVs around the center.
/// The rotation amount is strongest at the center and fades toward edges.
#[test]
#[ignore = "requires GPU backend"]
fn golden_swirl_displacement() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a striped pattern background
    let mut background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
    ];

    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.4, 0.2, 0.7)
        } else {
            Color::srgb(0.2, 0.7, 0.6)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.5, 0.1, 0.8, 0.3)
        } else {
            Color::srgba(0.1, 0.5, 0.8, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config with swirl displacement
    let config = BackdropConfig {
        blur_radius: 4.0,
        displacement_shape: 5,      // Swirl
        displacement_strength: 0.8, // Rotation in radians
        displacement_ior: 2.0,      // Falloff exponent
        ..BackdropConfig::default()
    };

    let regions = [BackdropRegion::new_rounded(
        120.0, 80.0, 160.0, 140.0, [20.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/swirl",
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

/// Test liquid_glass preset with full optical effects
///
/// This tests the complete liquid glass effect including:
/// - Corner smoothing (squircle geometry)
/// - Convex lens displacement (center magnification)
/// - Subtle blur with vibrancy
/// - Specular highlights
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_liquid_glass() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create a colorful striped pattern to show displacement clearly
    let mut background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::srgb(0.15, 0.18, 0.22)),
    ];

    // Vertical stripes - alternating warm/cool colors
    for i in 0..20 {
        let x = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgb(0.3, 0.5, 0.8)
        } else {
            Color::srgb(0.8, 0.5, 0.3)
        };
        background.push(
            QuadInstance::new()
                .at(x, 0.0)
                .size(10.0, 300.0)
                .color(color),
        );
    }

    // Horizontal stripes - semi-transparent for layered effect
    for i in 0..15 {
        let y = i as f32 * 20.0;
        let color = if i % 2 == 0 {
            Color::srgba(0.2, 0.7, 0.4, 0.4)
        } else {
            Color::srgba(0.7, 0.2, 0.5, 0.4)
        };
        background.push(
            QuadInstance::new()
                .at(0.0, y)
                .size(400.0, 10.0)
                .color(color),
        );
    }

    // Create backdrop config based on Material::glass(GlassVariant::Regular, ColorScheme::Light) but with
    // stronger displacement to clearly show the effect in the golden image
    let mut config = BackdropConfig::default()
        .blur_radius(12.0) // Less blur to show displacement more clearly
        .vibrancy(1.05)
        .brightness(-0.05);
    config.displacement_shape = 1; // ConvexLens
    config.displacement_strength = 0.25; // Higher than preset (0.06) for visibility
    config.displacement_ior = 1.5;
    config.corner_smoothing = 0.6; // Match Material::glass(GlassVariant::Regular, ColorScheme::Light) — squircle corners

    let regions = [BackdropRegion::new_rounded(
        75.0, 50.0, 250.0, 200.0, [24.0; 4], config,
    )];

    // Foreground panel with the liquid glass appearance
    let foreground = [QuadInstance::new()
        .at(75.0, 50.0)
        .size(250.0, 200.0)
        .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
        .corner_radii([24.0; 4])];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/liquid_glass",
            &background,
            &regions,
            &foreground,
            wgpu::Color {
                r: 0.15,
                g: 0.18,
                b: 0.22,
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

/// Validates displacement edge clipping with liquid_glass material.
/// Uses squircle corner_smoothing, auto-backdrop detection, and
/// colored circles at edges to catch clipping artifacts.
#[test]
#[ignore = "requires GPU backend"]
fn golden_displacement_edge_clipping() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(500, 400)).expect("Failed to create harness");

    // Register liquid_glass material (has corner_smoothing=0.6 and backdrop blur)
    let liquid_glass = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let material_id = harness
        .compositor_mut()
        .materials_mut()
        .expect("compositor initialized")
        .get_or_insert(liquid_glass);

    // Glass panel dimensions (matching demo proportions)
    let glass_x = 50.0;
    let glass_y = 50.0;
    let glass_w = 400.0;
    let glass_h = 300.0;
    let glass_right = glass_x + glass_w;
    let glass_bottom = glass_y + glass_h;
    let glass_center_x = glass_x + glass_w / 2.0;
    let glass_center_y = glass_y + glass_h / 2.0;

    let mut quads = Vec::new();

    // === BACKGROUND CIRCLES (rendered BEFORE glass, will be blurred through it) ===
    let circle_radius = 60.0;

    // Left edge - cyan circle
    quads.push(
        Quad::new()
            .at(glass_x - circle_radius, glass_center_y - circle_radius)
            .size(circle_radius * 2.0, circle_radius * 2.0)
            .color(Color::srgba(0.2, 0.8, 0.9, 0.9))
            .corner_radius(circle_radius),
    );

    // Right edge - purple circle
    quads.push(
        Quad::new()
            .at(glass_right - circle_radius, glass_center_y - circle_radius)
            .size(circle_radius * 2.0, circle_radius * 2.0)
            .color(Color::srgba(0.7, 0.3, 0.9, 0.9))
            .corner_radius(circle_radius),
    );

    // Top edge - green circle
    quads.push(
        Quad::new()
            .at(glass_center_x - circle_radius, glass_y - circle_radius)
            .size(circle_radius * 2.0, circle_radius * 2.0)
            .color(Color::srgba(0.3, 0.8, 0.4, 0.9))
            .corner_radius(circle_radius),
    );

    // Bottom edge - yellow circle
    quads.push(
        Quad::new()
            .at(glass_center_x - circle_radius, glass_bottom - circle_radius)
            .size(circle_radius * 2.0, circle_radius * 2.0)
            .color(Color::srgba(0.9, 0.85, 0.2, 0.9))
            .corner_radius(circle_radius),
    );

    // Corner circles - smaller
    let corner_radius = 45.0;

    // Top-left corner - red
    quads.push(
        Quad::new()
            .at(glass_x - corner_radius * 0.3, glass_y - corner_radius * 0.3)
            .size(corner_radius * 2.0, corner_radius * 2.0)
            .color(Color::srgba(0.9, 0.3, 0.3, 0.9))
            .corner_radius(corner_radius),
    );

    // Top-right corner - blue
    quads.push(
        Quad::new()
            .at(
                glass_right - corner_radius * 1.7,
                glass_y - corner_radius * 0.3,
            )
            .size(corner_radius * 2.0, corner_radius * 2.0)
            .color(Color::srgba(0.3, 0.4, 0.9, 0.9))
            .corner_radius(corner_radius),
    );

    // Bottom-left corner - orange
    quads.push(
        Quad::new()
            .at(
                glass_x - corner_radius * 0.3,
                glass_bottom - corner_radius * 1.7,
            )
            .size(corner_radius * 2.0, corner_radius * 2.0)
            .color(Color::srgba(0.95, 0.6, 0.2, 0.9))
            .corner_radius(corner_radius),
    );

    // Bottom-right corner - pink
    quads.push(
        Quad::new()
            .at(
                glass_right - corner_radius * 1.7,
                glass_bottom - corner_radius * 1.7,
            )
            .size(corner_radius * 2.0, corner_radius * 2.0)
            .color(Color::srgba(0.95, 0.4, 0.7, 0.9))
            .corner_radius(corner_radius),
    );

    // === GLASS PANEL (has liquid_glass material with backdrop blur) ===
    // This is the foreground element that triggers auto-backdrop detection
    quads.push(
        Quad::new()
            .at(glass_x, glass_y)
            .size(glass_w, glass_h)
            .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
            .corner_radius(32.0)
            .material(material_id),
    );

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/liquid_glass_demo_replica",
            &quads,
            wgpu::Color {
                r: 0.05,
                g: 0.08,
                b: 0.15,
                a: 1.0,
            },
            0.0, // time
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Colored shapes with explicit BackdropRegion - blur should soften shape edges.
#[test]
#[ignore = "requires GPU backend"]
fn golden_blur_stripes() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create colored shapes that will have visibly soft edges when blurred
    let background = vec![
        // Background
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::WHITE),
        // Red square - edges should blur
        QuadInstance::new()
            .at(130.0, 100.0)
            .size(60.0, 60.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        // Blue square - edges should blur
        QuadInstance::new()
            .at(210.0, 120.0)
            .size(60.0, 60.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
    ];

    let config = BackdropConfig::default().blur_radius(20.0);

    let regions = [BackdropRegion::new_rounded(
        100.0, 75.0, 200.0, 150.0, [0.0; 4], config,
    )];

    let foreground: Vec<QuadInstance> = vec![];

    let result = harness
        .render_backdrop_and_compare(
            "backdrop/blur_stripes",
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

/// Auto-backdrop path with Material::glass(GlassVariant::Regular, ColorScheme::Light) preset.
#[test]
#[ignore = "requires GPU backend"]
fn golden_liquid_glass_preset() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // Use exact liquid_glass preset
    let material = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    // Create colored shapes as background (z=0)
    let quads = vec![
        // White background
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        // Red square - should blur
        Quad::new()
            .at(130.0, 100.0)
            .size(60.0, 60.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        // Blue square - should blur
        Quad::new()
            .at(210.0, 120.0)
            .size(60.0, 60.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        // Glass panel with liquid_glass material (z=1.0)
        // Use transparent color so we see the blur effect
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/liquid_glass_preset",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Pure blur without material effects - validates clean blur path isolation.
#[test]
#[ignore = "requires GPU backend"]
fn golden_liquid_glass_no_displacement() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    // MINIMAL material: just blur, no vibrancy/brightness to skip material path
    let config = BackdropConfig::default()
        .blur_radius(40.0)
        .vibrancy(1.0) // neutral
        .brightness(0.0); // neutral - this should trigger simple blit path
    let material = Material::new().backdrop_blur(config).build().unwrap();
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(130.0, 100.0)
            .size(60.0, 60.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(210.0, 120.0)
            .size(60.0, 60.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(100.0, 75.0)
            .size(200.0, 150.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/liquid_glass_no_displacement",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test the regular glass preset over white background with colored content.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_regular() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(50.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(160.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.6, 0.0)),
        Quad::new()
            .at(270.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare("backdrop/glass_regular", &quads, wgpu::Color::WHITE, 0.0)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test the clear glass preset over white background with colored content.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_clear() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Clear, ColorScheme::Light);
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(50.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(160.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.6, 0.0)),
        Quad::new()
            .at(270.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare("backdrop/glass_clear", &quads, wgpu::Color::WHITE, 0.0)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test regular glass with green tint applied.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_regular_tinted() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Regular, ColorScheme::Light)
        .glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25));
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(50.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(160.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.6, 0.0)),
        Quad::new()
            .at(270.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/glass_regular_tinted",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test clear glass with green tint applied.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_clear_tinted() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Clear, ColorScheme::Light)
        .glass_tint(Color::srgba(0.2, 0.7, 0.3, 0.25));
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(50.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(160.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.6, 0.0)),
        Quad::new()
            .at(270.0, 80.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(75.0, 50.0)
            .size(250.0, 200.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/glass_clear_tinted",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test regular glass with circle (ellipse) shape for dome specular effect.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_regular_circle() {
    use lumina::{Material, Quad, Shape, Style};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(80.0, 60.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(200.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(100.0, 50.0)
            .size(200.0, 200.0)
            .z(1.0)
            .with_style(
                Style::new()
                    .shape(Shape::Ellipse)
                    .background(Color::TRANSPARENT)
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
            ),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/glass_regular_circle",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test clear glass with circle (ellipse) shape for dome specular effect.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_clear_circle() {
    use lumina::{Material, Quad, Shape, Style};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::WHITE),
        Quad::new()
            .at(80.0, 60.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(1.0, 0.0, 0.0)),
        Quad::new()
            .at(200.0, 100.0)
            .size(80.0, 80.0)
            .z(0.0)
            .color(Color::srgb(0.0, 0.0, 1.0)),
        Quad::new()
            .at(100.0, 50.0)
            .size(200.0, 200.0)
            .z(1.0)
            .with_style(
                Style::new()
                    .shape(Shape::Ellipse)
                    .background(Color::TRANSPARENT)
                    .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
            ),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/glass_clear_circle",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test that backdrop blur region rotates with the quad when rotation is applied.
///
/// Renders a 30° rotated clear glass panel over a checkerboard background.
/// The frosted glass effect (blit region, blur, SDF mask) must rotate with the
/// quad's geometry — if only the rim/border rotates but the blur stays
/// axis-aligned, this test will catch it.
#[test]
#[ignore = "requires GPU backend"]
fn golden_glass_clear_rotated() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Clear, ColorScheme::Light);
    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(material);

    // Build checkerboard background (20px squares, dark/light gray)
    let mut quads = Vec::new();
    let checker_size = 20.0;
    for row in 0..15 {
        for col in 0..20 {
            let is_dark = (row + col) % 2 == 0;
            let color = if is_dark {
                Color::srgb(0.3, 0.3, 0.3)
            } else {
                Color::srgb(0.9, 0.9, 0.9)
            };
            quads.push(
                Quad::new()
                    .at(col as f32 * checker_size, row as f32 * checker_size)
                    .size(checker_size, checker_size)
                    .z(0.0)
                    .color(color),
            );
        }
    }

    // Rotated glass panel (square at 45° — maximum AABB divergence)
    quads.push(
        Quad::new()
            .at(100.0, 50.0)
            .size(200.0, 200.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .rotate_degrees(45.0)
            .material(mat_id),
    );

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/glass_clear_rotated",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Caustic shadows tint from the backdrop scene; solid shadows only darken.
///
/// Renders the same glass panel twice over a saturated green backdrop — once
/// with a solid black shadow, once with `ShadowMode::Caustic` — and asserts
/// behaviorally that the caustic shadow region is brighter in green than the
/// solid one (focused light, not darkening). Both renders are also golden-
/// compared for regression.
#[test]
#[ignore = "requires GPU backend"]
fn golden_caustic_shadow_tint() {
    use lumina::{Material, Quad, ShadowMode};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let solid_mat = Material::new()
        .backdrop_blur(BackdropConfig::default().blur_radius(16.0))
        .shadow(30.0, Color::srgba(0.0, 0.0, 0.0, 0.5), [0.0, 40.0]);
    let caustic_mat = solid_mat.clone().shadow_mode(ShadowMode::Caustic {
        saturation_boost: 1.2,
        brightness_boost: 0.1,
    });

    let (solid_id, caustic_id) = {
        let materials = harness.materials_mut().expect("materials");
        (
            materials.get_or_insert(solid_mat),
            materials.get_or_insert(caustic_mat),
        )
    };

    let scene = |mat_id: u32| {
        vec![
            // Saturated green backdrop everywhere the shadow falls
            Quad::new()
                .at(0.0, 0.0)
                .size(400.0, 300.0)
                .z(0.0)
                .color(Color::srgb(0.1, 0.7, 0.2)),
            // Glass panel casting a large soft shadow downward
            Quad::new()
                .at(150.0, 60.0)
                .size(100.0, 80.0)
                .z(1.0)
                .color(Color::TRANSPARENT)
                .corner_radius(16.0)
                .material(mat_id),
        ]
    };

    let solid_pixels = harness
        .render_auto_backdrop(&scene(solid_id), wgpu::Color::WHITE, 0.0)
        .expect("solid render failed");
    let caustic_pixels = harness
        .render_auto_backdrop(&scene(caustic_id), wgpu::Color::WHITE, 0.0)
        .expect("caustic render failed");

    // Sample the shadow core below the panel (panel bottom y=140, offset 40,
    // strongest around y≈150-175 before the gaussian tail fades).
    let sample = |pixels: &[u8], x: u32, y: u32| -> [u8; 3] {
        let i = ((y * 400 + x) * 4) as usize;
        [pixels[i], pixels[i + 1], pixels[i + 2]]
    };
    let solid_px = sample(&solid_pixels, 200, 165);
    let caustic_px = sample(&caustic_pixels, 200, 165);

    // The solid shadow darkens the green field; the caustic shadow projects
    // boosted backdrop color instead, so its green channel must be brighter.
    assert!(
        caustic_px[1] > solid_px[1].saturating_add(15),
        "caustic shadow should be brighter green than solid: caustic={caustic_px:?} solid={solid_px:?}"
    );
    // And the caustic shadow must still read green, not gray.
    assert!(
        caustic_px[1] > caustic_px[0] && caustic_px[1] > caustic_px[2],
        "caustic shadow should carry the backdrop hue: {caustic_px:?}"
    );

    let result = harness
        .compare_golden("backdrop/caustic_shadow_solid", &solid_pixels)
        .expect("golden compare failed");
    assert!(
        result.matches,
        "Visual regression (solid): {:.2}% different",
        result.diff_percentage()
    );
    let result = harness
        .compare_golden("backdrop/caustic_shadow_tint", &caustic_pixels)
        .expect("golden compare failed");
    assert!(
        result.matches,
        "Visual regression (caustic): {:.2}% different",
        result.diff_percentage()
    );
}

/// Full liquid_glass_v2 preset: squircle corners, convex-lens refraction,
/// light blur, specular highlights, caustic shadow, thin border — static
/// frame (cursor at origin, time 0).
#[test]
#[ignore = "requires GPU backend"]
fn golden_liquid_glass_v2_static() {
    use lumina::{Material, Quad};

    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let mat_id = harness
        .materials_mut()
        .expect("materials")
        .get_or_insert(Material::liquid_glass_v2());

    let quads = vec![
        // Colorful backdrop: field + shapes to refract and to tint the shadow
        Quad::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .z(0.0)
            .color(Color::srgb(0.95, 0.9, 0.8)),
        Quad::new()
            .at(60.0, 40.0)
            .size(120.0, 220.0)
            .z(0.1)
            .color(Color::srgb(0.9, 0.25, 0.2)),
        Quad::new()
            .at(220.0, 40.0)
            .size(120.0, 220.0)
            .z(0.1)
            .color(Color::srgb(0.15, 0.4, 0.9)),
        // The glass panel
        Quad::new()
            .at(100.0, 70.0)
            .size(200.0, 120.0)
            .z(1.0)
            .color(Color::TRANSPARENT)
            .corner_radius(24.0)
            .material(mat_id),
    ];

    let result = harness
        .render_auto_backdrop_and_compare(
            "backdrop/liquid_glass_v2_static",
            &quads,
            wgpu::Color::WHITE,
            0.0,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
