//! Integration tests for Phase 15 Adaptive Vibrancy system.

use lumina::compositor::{AdaptiveVibrancyConfig, MaterialQuality, VibrancyBlendMode};

#[test]
fn adaptive_config_defaults() {
    let config = AdaptiveVibrancyConfig::default();

    assert!((config.sample_radius - 1.0).abs() < 0.001); // 3x3 kernel
    assert!((config.vibrancy_boost - 0.0).abs() < 0.001);
    assert!((config.border_blend - 0.0).abs() < 0.001);
    assert!((config.temporal_blend - 0.2).abs() < 0.001);
    assert!(matches!(config.blend_mode, VibrancyBlendMode::Auto));
}

#[test]
fn preset_game_hud_has_temporal() {
    let config = AdaptiveVibrancyConfig::game_hud();

    // Game HUD preset should have temporal blending enabled
    assert!(config.temporal_blend > 0.0);
    assert!(config.temporal_blend <= 0.5);
}

#[test]
fn preset_augmented_reality_has_high_temporal() {
    let config = AdaptiveVibrancyConfig::augmented_reality();

    // AR overlay needs more temporal blending for stability
    assert!(config.temporal_blend >= 0.25);
}

#[test]
fn quality_scaling_clamps_sample_radius() {
    let config = AdaptiveVibrancyConfig {
        sample_radius: 2.5, // High sample radius
        ..Default::default()
    };

    // Performance mode should clamp to 1.0 (3x3 kernel)
    let performance = config.scaled_for_quality(MaterialQuality::Performance);
    assert!((performance.sample_radius - 1.0).abs() < 0.001);

    // Balanced mode should clamp to 1.5
    let balanced = config.scaled_for_quality(MaterialQuality::Balanced);
    assert!(balanced.sample_radius <= 1.5);

    // Quality/Ultra should preserve high sample radius
    let quality = config.scaled_for_quality(MaterialQuality::Quality);
    assert!((quality.sample_radius - 2.5).abs() < 0.001);
}

#[test]
fn temporal_blend_preserved_across_quality() {
    // Temporal blend should NOT be scaled by quality - it affects stability, not performance
    let config = AdaptiveVibrancyConfig {
        temporal_blend: 0.35,
        ..Default::default()
    };

    let performance = config.scaled_for_quality(MaterialQuality::Performance);
    let balanced = config.scaled_for_quality(MaterialQuality::Balanced);
    let quality = config.scaled_for_quality(MaterialQuality::Quality);
    let ultra = config.scaled_for_quality(MaterialQuality::Ultra);

    assert!((performance.temporal_blend - 0.35).abs() < 0.001);
    assert!((balanced.temporal_blend - 0.35).abs() < 0.001);
    assert!((quality.temporal_blend - 0.35).abs() < 0.001);
    assert!((ultra.temporal_blend - 0.35).abs() < 0.001);
}

#[test]
fn blend_mode_preserved_across_quality() {
    let config = AdaptiveVibrancyConfig {
        blend_mode: VibrancyBlendMode::Overlay,
        ..Default::default()
    };

    let scaled = config.scaled_for_quality(MaterialQuality::Performance);
    assert!(matches!(scaled.blend_mode, VibrancyBlendMode::Overlay));
}

#[test]
fn all_blend_modes_exist() {
    // Verify all documented blend modes are available
    let _auto = VibrancyBlendMode::Auto;
    let _lighten = VibrancyBlendMode::Lighten;
    let _darken = VibrancyBlendMode::Darken;
    let _overlay = VibrancyBlendMode::Overlay;
    let _soft_light = VibrancyBlendMode::SoftLight;
}

#[test]
fn sample_radius_valid_range() {
    // Sample radius should be between 1.0 (3x3) and 3.0 (7x7)
    let config = AdaptiveVibrancyConfig::default();
    assert!(config.sample_radius >= 1.0);
    assert!(config.sample_radius <= 3.0);

    let game_hud = AdaptiveVibrancyConfig::game_hud();
    assert!(game_hud.sample_radius >= 1.0);
    assert!(game_hud.sample_radius <= 3.0);
}

#[test]
fn temporal_blend_valid_range() {
    // Temporal blend should be between 0.0 and 0.5
    let config = AdaptiveVibrancyConfig::default();
    assert!(config.temporal_blend >= 0.0);
    assert!(config.temporal_blend <= 0.5);

    let ar = AdaptiveVibrancyConfig::augmented_reality();
    assert!(ar.temporal_blend >= 0.0);
    assert!(ar.temporal_blend <= 0.5);
}
