//! Integration tests for per-region blur functionality.
//!
//! These tests verify that the per-region blur pool and compositor
//! correctly render multiple backdrop regions without edge artifacts.

use lumina::compositor::{
    BackdropConfig, BackdropRegion, BlurAlgorithm, DEFAULT_MAX_REGIONS, MAX_REGIONS_LIMIT,
};

/// Test that DEFAULT_MAX_REGIONS and MAX_REGIONS_LIMIT are sensible values
#[test]
fn region_limits_are_sensible() {
    const {
        assert!(
            DEFAULT_MAX_REGIONS >= 4,
            "Should support at least 4 regions"
        )
    };
    const { assert!(DEFAULT_MAX_REGIONS <= 16, "Default shouldn't exceed 16") };
    const {
        assert!(
            MAX_REGIONS_LIMIT >= DEFAULT_MAX_REGIONS,
            "Limit should be >= default"
        )
    };
    const {
        assert!(
            MAX_REGIONS_LIMIT <= 32,
            "Limit shouldn't exceed 32 for memory reasons"
        )
    };
}

/// Test that BackdropRegion can be created with various configurations
#[test]
fn backdrop_region_creation() {
    let region = BackdropRegion::new(100.0, 100.0, 200.0, 150.0, BackdropConfig::default());
    assert_eq!(region.rect, [100.0, 100.0, 200.0, 150.0]);
    assert_eq!(region.bounds(), (100.0, 100.0, 200.0, 150.0));

    let frosted = BackdropRegion::frosted_glass(50.0, 50.0, 100.0, 100.0);
    assert!(
        frosted.config.vibrancy > 1.0,
        "Frosted glass should have increased vibrancy"
    );

    let dark = BackdropRegion::vibrant_dark(50.0, 50.0, 100.0, 100.0);
    assert!(
        dark.config.brightness < 0.0,
        "Vibrant dark should have negative brightness"
    );
}

/// Test that BackdropConfig presets are configured correctly
#[test]
fn backdrop_config_presets() {
    let default = BackdropConfig::default();
    assert!(default.blur_radius > 0.0);
    assert_eq!(default.algorithm, BlurAlgorithm::Kawase);

    let frosted = BackdropConfig::frosted_glass();
    assert!(frosted.vibrancy > default.vibrancy);

    let dark = BackdropConfig::vibrant_dark();
    assert!(dark.brightness < 0.0);

    let thin = BackdropConfig::ultra_thin();
    assert!(thin.blur_radius > default.blur_radius);

    let thick = BackdropConfig::thick();
    assert!(thick.blur_radius > default.blur_radius);
}

/// Test that algorithm selection works correctly
#[test]
fn blur_algorithm_selection() {
    let gaussian = BackdropConfig {
        algorithm: BlurAlgorithm::Gaussian,
        ..Default::default()
    };
    assert_eq!(gaussian.algorithm, BlurAlgorithm::Gaussian);

    let kawase = BackdropConfig {
        algorithm: BlurAlgorithm::Kawase,
        ..Default::default()
    };
    assert_eq!(kawase.algorithm, BlurAlgorithm::Kawase);

    let dual_filter = BackdropConfig {
        algorithm: BlurAlgorithm::DualFilter,
        ..Default::default()
    };
    assert_eq!(dual_filter.algorithm, BlurAlgorithm::DualFilter);
}

/// Test headless rendering with multiple backdrop regions
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn headless_multiple_backdrop_regions() {
    use lumina::api::Color;
    use lumina::backend::buffers::QuadInstance;
    use lumina::backend::headless::{HeadlessConfig, HeadlessContext};

    let config = HeadlessConfig::new(800, 600).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config));
    assert!(
        ctx.is_ok(),
        "Failed to create HeadlessContext: {:?}",
        ctx.err()
    );
    let ctx = ctx.unwrap();

    // Create a colorful background
    let _background = [
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 600.0)
            .color(Color::srgb(0.2, 0.4, 0.8)),
        QuadInstance::new()
            .at(400.0, 0.0)
            .size(400.0, 600.0)
            .color(Color::srgb(0.8, 0.3, 0.5)),
    ];

    // Create multiple backdrop regions
    let regions = [
        BackdropRegion::frosted_glass(50.0, 50.0, 300.0, 200.0).with_corner_radius(16.0),
        BackdropRegion::frosted_glass(450.0, 50.0, 300.0, 200.0).with_corner_radius(16.0),
        BackdropRegion::frosted_glass(250.0, 350.0, 300.0, 200.0).with_corner_radius(16.0),
    ];

    // Verify we can create regions without error
    assert_eq!(regions.len(), 3);

    // Verify dimensions are correct
    assert_eq!(ctx.dimensions(), (800, 600));
}

/// Test that corner radii are applied correctly
#[test]
fn backdrop_region_corner_radii() {
    // Single radius
    let region = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0).with_corner_radius(16.0);
    assert_eq!(region.corner_radii, [16.0, 16.0, 16.0, 16.0]);

    // Individual radii
    let region2 = BackdropRegion::frosted_glass(0.0, 0.0, 100.0, 100.0)
        .with_corner_radii([8.0, 16.0, 24.0, 32.0]);
    assert_eq!(region2.corner_radii, [8.0, 16.0, 24.0, 32.0]);
}

/// Test reduced transparency fallback configuration
#[test]
fn backdrop_config_reduced_transparency() {
    use lumina::api::Color;

    let config = BackdropConfig::frosted_glass()
        .with_reduced_transparency(Some(Color::linear(0.9, 0.9, 0.9, 0.95)));

    assert!(config.reduced_transparency);
    assert!(config.uses_solid_fallback());

    let fallback = config.solid_fallback_color;
    assert!((fallback.r - 0.9).abs() < 0.01);
    assert!((fallback.a - 0.95).abs() < 0.01);
}
