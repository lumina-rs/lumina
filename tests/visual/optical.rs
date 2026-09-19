//! Golden image tests for optical material effects.
//!
//! These tests verify the optical material rendering pipeline including:
//! - Specular highlights with Fresnel rim lighting
//! - Inset shadows for physical depth
//! - Material presets (liquid_glass, holographic, machined_metal, etc.)
//! - Corner smoothing (squircle) SDF correctness

use crate::common::GradientTestHarness;
use lumina::Material;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::{ColorScheme, GlassVariant};

// =============================================================================
// Specular Highlight Tests
// =============================================================================

/// Test specular highlights with static lighting
#[test]
#[ignore = "requires GPU backend"]
fn golden_specular_static() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Create material with specular highlights
    let material = Material::new()
        .specular(0.8, 32.0)
        .light_position(0.3, 0.3)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.3, 0.5, 0.7))
        .material(mat_id)
        .corner_radii([24.0; 4])];

    let result = harness
        .render_and_compare("optical/specular_static", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test specular highlights with high intensity (strong reflection)
#[test]
#[ignore = "requires GPU backend"]
fn golden_specular_high_intensity() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Strong specular with tight highlight
    let material = Material::new()
        .specular(1.0, 64.0)
        .light_position(0.5, 0.2)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.2, 0.2, 0.25))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/specular_high_intensity",
            &quads,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Inset Shadow Tests
// =============================================================================

/// Test inset shadows (edge darkening)
#[test]
#[ignore = "requires GPU backend"]
fn golden_inset_shadow() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Inset shadow for recessed appearance
    let material = Material::new().bevel(0.6, 8.0).build().unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.9, 0.9, 0.9))
        .material(mat_id)
        .corner_radii([12.0; 4])];

    let result = harness
        .render_and_compare("optical/inset_shadow", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test colored inset shadows
#[test]
#[ignore = "requires GPU backend"]
fn golden_bevel_colored() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Colored inset for stylized depth
    let material = Material::new()
        .bevel(0.5, 12.0)
        .bevel_color(Color::srgba(0.1, 0.2, 0.4, 0.8))
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.7, 0.75, 0.85))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare("optical/bevel_colored", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Combined Effects Tests
// =============================================================================

/// Test combined specular + inset for glass-like appearance
#[test]
#[ignore = "requires GPU backend"]
fn golden_specular_and_inset() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Combined for realistic glass panel
    let material = Material::new()
        .specular(0.6, 48.0)
        .light_position(0.4, 0.25)
        .bevel(0.3, 6.0)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.85, 0.9, 0.95, 0.9))
        .material(mat_id)
        .corner_radii([20.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/specular_and_inset",
            &quads,
            wgpu::Color {
                r: 0.1,
                g: 0.12,
                b: 0.15,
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

// =============================================================================
// Material Preset Tests
// =============================================================================

/// Test liquid_glass preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_liquid_glass() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::glass(GlassVariant::Regular, ColorScheme::Light);
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    // Dark semi-transparent fill - this is Apple's actual aesthetic
    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
        .material(mat_id)
        .corner_radii([24.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/preset_liquid_glass",
            &quads,
            wgpu::Color {
                r: 0.2,
                g: 0.25,
                b: 0.3,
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

/// Test holographic preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_holographic() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::holographic().build().unwrap();
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.2, 0.4, 0.6, 0.7))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/preset_holographic",
            &quads,
            wgpu::Color {
                r: 0.02,
                g: 0.03,
                b: 0.05,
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

/// Test machined_metal preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_machined_metal() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::machined_metal();
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.7, 0.72, 0.75))
        .material(mat_id)
        .corner_radii([8.0; 4])];

    let result = harness
        .render_and_compare("optical/preset_machined_metal", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test touch_surface preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_touch_surface() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::touch_surface();
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.15, 0.18, 0.22))
        .material(mat_id)
        .corner_radii([12.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/preset_touch_surface",
            &quads,
            wgpu::Color {
                r: 0.08,
                g: 0.08,
                b: 0.1,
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

/// Test chrome_bar preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_chrome_bar() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::chrome_bar();
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.85, 0.87, 0.9, 0.9))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare("optical/preset_chrome_bar", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test energy_field preset
#[test]
#[ignore = "requires GPU backend"]
fn golden_preset_energy_field() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    let material = Material::energy_field().build().unwrap();
    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.2, 0.6, 0.9, 0.6))
        .material(mat_id)
        .corner_radii([20.0; 4])];

    let result = harness
        .render_and_compare(
            "optical/preset_energy_field",
            &quads,
            wgpu::Color {
                r: 0.02,
                g: 0.04,
                b: 0.08,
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

// =============================================================================
// Multiple Elements Test
// =============================================================================

// =============================================================================
// Surface Effect Tests
// =============================================================================

/// Test static surface effect (constant refraction pattern, no animation)
#[test]
#[ignore = "requires GPU backend"]
fn golden_surface_effect_static() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    use lumina::SurfaceEffect;

    let material = Material::new()
        .surface_effect(SurfaceEffect::Static, 0.15)
        .surface_effect_chromatic(1.5)
        .specular(0.2, 16.0)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.3, 0.6, 0.9, 0.8))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare_at_time(
            "optical/surface_effect_static",
            &quads,
            wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
            1.0, // time = 1.0 second
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test shimmer surface effect (iridescent waves, holographic effect)
#[test]
#[ignore = "requires GPU backend"]
fn golden_surface_effect_shimmer() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    use lumina::SurfaceEffect;

    let material = Material::new()
        .surface_effect(SurfaceEffect::Shimmer, 0.2)
        .surface_effect_chromatic(1.3)
        .surface_effect_speed(2.0)
        .specular(0.15, 12.0)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(1.0, 0.7, 0.4, 0.75))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare_at_time(
            "optical/surface_effect_shimmer",
            &quads,
            wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
            1.5, // time = 1.5 seconds (mid-animation)
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test pulse surface effect (radial energy waves, force field effect)
#[test]
#[ignore = "requires GPU backend"]
fn golden_surface_effect_pulse() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    use lumina::SurfaceEffect;

    let material = Material::new()
        .surface_effect(SurfaceEffect::Pulse, 0.25)
        .surface_effect_chromatic(1.6)
        .surface_effect_speed(1.5)
        .specular(0.3, 12.0)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.4, 0.7, 1.0, 0.7))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare_at_time(
            "optical/surface_effect_pulse",
            &quads,
            wgpu::Color {
                r: 0.02,
                g: 0.03,
                b: 0.06,
                a: 1.0,
            },
            2.0, // time = 2.0 seconds
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test ripple surface effect (concentric waves, water caustics)
#[test]
#[ignore = "requires GPU backend"]
fn golden_surface_effect_ripple() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    use lumina::SurfaceEffect;

    let material = Material::new()
        .surface_effect(SurfaceEffect::Ripple, 0.3)
        .surface_effect_chromatic(1.4)
        .surface_effect_speed(1.0)
        .specular(0.2, 16.0)
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgba(0.3, 0.8, 0.7, 0.75))
        .material(mat_id)
        .corner_radii([16.0; 4])];

    let result = harness
        .render_and_compare_at_time(
            "optical/surface_effect_ripple",
            &quads,
            wgpu::Color {
                r: 0.02,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
            1.0, // time = 1.0 second
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test all four surface effect modes in a gallery layout
#[test]
#[ignore = "requires GPU backend"]
fn golden_surface_effect_gallery() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(600, 400)).expect("Failed to create harness");

    use lumina::SurfaceEffect;

    // Static (top-left) - glass refraction
    let static_mat = Material::new()
        .surface_effect(SurfaceEffect::Static, 0.12)
        .surface_effect_chromatic(1.45)
        .specular(0.2, 16.0)
        .build()
        .unwrap();

    // Shimmer (top-right) - holographic
    let shimmer_mat = Material::new()
        .surface_effect(SurfaceEffect::Shimmer, 0.15)
        .surface_effect_chromatic(1.3)
        .surface_effect_speed(2.0)
        .specular(0.15, 12.0)
        .build()
        .unwrap();

    // Pulse (bottom-left) - force field
    let pulse_mat = Material::new()
        .surface_effect(SurfaceEffect::Pulse, 0.18)
        .surface_effect_chromatic(1.6)
        .surface_effect_speed(1.5)
        .specular(0.25, 12.0)
        .build()
        .unwrap();

    // Ripple (bottom-right) - water surface
    let ripple_mat = Material::new()
        .surface_effect(SurfaceEffect::Ripple, 0.2)
        .surface_effect_chromatic(1.4)
        .surface_effect_speed(1.0)
        .specular(0.2, 16.0)
        .build()
        .unwrap();

    let static_id = harness.add_custom_material(static_mat);
    let shimmer_id = harness.add_custom_material(shimmer_mat);
    let pulse_id = harness.add_custom_material(pulse_mat);
    let ripple_id = harness.add_custom_material(ripple_mat);
    harness.sync().expect("sync failed");

    let quads = [
        // Top-left: Static (glass blue)
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(260.0, 160.0)
            .color(Color::srgba(0.7, 0.85, 0.95, 0.8))
            .material(static_id)
            .corner_radii([12.0; 4]),
        // Top-right: Shimmer (warm orange)
        QuadInstance::new()
            .at(320.0, 20.0)
            .size(260.0, 160.0)
            .color(Color::srgba(1.0, 0.85, 0.6, 0.75))
            .material(shimmer_id)
            .corner_radii([12.0; 4]),
        // Bottom-left: Pulse (energy blue)
        QuadInstance::new()
            .at(20.0, 220.0)
            .size(260.0, 160.0)
            .color(Color::srgba(0.4, 0.7, 1.0, 0.7))
            .material(pulse_id)
            .corner_radii([12.0; 4]),
        // Bottom-right: Ripple (aqua)
        QuadInstance::new()
            .at(320.0, 220.0)
            .size(260.0, 160.0)
            .color(Color::srgba(0.5, 0.9, 0.8, 0.75))
            .material(ripple_id)
            .corner_radii([12.0; 4]),
    ];

    let result = harness
        .render_and_compare_at_time(
            "optical/surface_effect_gallery",
            &quads,
            wgpu::Color {
                r: 0.06,
                g: 0.06,
                b: 0.09,
                a: 1.0,
            },
            1.5, // time = 1.5 seconds
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Multiple Elements Test
// =============================================================================

// =============================================================================
// Corner Smoothing (Squircle) Tests
// =============================================================================

/// Test standard corners (corner_smoothing = 0.0, baseline)
#[test]
#[ignore = "requires GPU backend"]
fn golden_corner_smoothing_0() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Standard corners - no smoothing
    let material = Material::new()
        .corner_smoothing(0.0)
        .border(2.0, Color::srgba(0.0, 0.0, 0.0, 0.5))
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.9, 0.9, 0.95))
        .material(mat_id)
        .corner_radii([40.0; 4])]; // Large radius to show corner shape

    let result = harness
        .render_and_compare("optical/corner_smoothing_0", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test squircle corners (corner_smoothing = 0.6, recommended for UI)
#[test]
#[ignore = "requires GPU backend"]
fn golden_corner_smoothing_06() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Squircle - smooth corners with G3 continuity
    let material = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.0, 0.0, 0.0, 0.5))
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.9, 0.9, 0.95))
        .material(mat_id)
        .corner_radii([40.0; 4])]; // Large radius to show corner shape

    let result = harness
        .render_and_compare("optical/corner_smoothing_06", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test full superellipse (corner_smoothing = 1.0)
#[test]
#[ignore = "requires GPU backend"]
fn golden_corner_smoothing_10() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(400, 300)).expect("Failed to create harness");

    // Full superellipse - maximum smoothing
    let material = Material::new()
        .corner_smoothing(1.0)
        .border(2.0, Color::srgba(0.0, 0.0, 0.0, 0.5))
        .build()
        .unwrap();

    let mat_id = harness.add_custom_material(material);
    harness.sync().expect("sync failed");

    let quads = [QuadInstance::new()
        .at(50.0, 50.0)
        .size(300.0, 200.0)
        .color(Color::srgb(0.9, 0.9, 0.95))
        .material(mat_id)
        .corner_radii([40.0; 4])]; // Large radius to show corner shape

    let result = harness
        .render_and_compare("optical/corner_smoothing_10", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Test corner smoothing comparison (0.0, 0.6, 1.0 side-by-side)
#[test]
#[ignore = "requires GPU backend"]
fn golden_corner_smoothing_comparison() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(600, 280)).expect("Failed to create harness");

    // Standard corners (0.0)
    let standard = Material::new()
        .corner_smoothing(0.0)
        .border(2.0, Color::srgba(0.2, 0.4, 0.8, 0.8))
        .build()
        .unwrap();

    // Squircle (0.6)
    let squircle = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.2, 0.7, 0.5, 0.8))
        .build()
        .unwrap();

    // Full superellipse (1.0)
    let superellipse = Material::new()
        .corner_smoothing(1.0)
        .border(2.0, Color::srgba(0.7, 0.3, 0.5, 0.8))
        .build()
        .unwrap();

    let standard_id = harness.add_custom_material(standard);
    let squircle_id = harness.add_custom_material(squircle);
    let superellipse_id = harness.add_custom_material(superellipse);
    harness.sync().expect("sync failed");

    let quads = [
        // Left: Standard (0.0)
        QuadInstance::new()
            .at(20.0, 40.0)
            .size(170.0, 200.0)
            .color(Color::srgb(0.85, 0.9, 0.95))
            .material(standard_id)
            .corner_radii([40.0; 4]),
        // Center: Squircle (0.6)
        QuadInstance::new()
            .at(215.0, 40.0)
            .size(170.0, 200.0)
            .color(Color::srgb(0.85, 0.95, 0.9))
            .material(squircle_id)
            .corner_radii([40.0; 4]),
        // Right: Superellipse (1.0)
        QuadInstance::new()
            .at(410.0, 40.0)
            .size(170.0, 200.0)
            .color(Color::srgb(0.95, 0.85, 0.9))
            .material(superellipse_id)
            .corner_radii([40.0; 4]),
    ];

    let result = harness
        .render_and_compare(
            "optical/corner_smoothing_comparison",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

// =============================================================================
// Multiple Elements Test
// =============================================================================

/// Test multiple cards with different optical materials
#[test]
#[ignore = "requires GPU backend"]
fn golden_optical_material_gallery() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(600, 400)).expect("Failed to create harness");

    // Create all preset materials
    let liquid_glass_id =
        harness.add_custom_material(Material::glass(GlassVariant::Regular, ColorScheme::Light));
    let machined_metal_id = harness.add_custom_material(Material::machined_metal());
    let touch_surface_id = harness.add_custom_material(Material::touch_surface());
    let chrome_bar_id = harness.add_custom_material(Material::chrome_bar());
    harness.sync().expect("sync failed");

    let quads = [
        // Top-left: liquid glass (dark translucent fill)
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(260.0, 160.0)
            .color(Color::srgba(0.1, 0.1, 0.12, 0.7))
            .material(liquid_glass_id)
            .corner_radii([16.0; 4]),
        // Top-right: machined metal
        QuadInstance::new()
            .at(320.0, 20.0)
            .size(260.0, 160.0)
            .color(Color::srgb(0.7, 0.72, 0.75))
            .material(machined_metal_id)
            .corner_radii([8.0; 4]),
        // Bottom-left: touch surface
        QuadInstance::new()
            .at(20.0, 220.0)
            .size(260.0, 160.0)
            .color(Color::srgb(0.15, 0.18, 0.22))
            .material(touch_surface_id)
            .corner_radii([12.0; 4]),
        // Bottom-right: chrome bar
        QuadInstance::new()
            .at(320.0, 220.0)
            .size(260.0, 160.0)
            .color(Color::srgba(0.85, 0.87, 0.9, 0.9))
            .material(chrome_bar_id)
            .corner_radii([16.0; 4]),
    ];

    let result = harness
        .render_and_compare(
            "optical/material_gallery",
            &quads,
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

// =============================================================================
// Corner Smoothing SDF Correctness Tests
// =============================================================================
//
// These tests pin properties that the Iquilez cubic smooth-corner SDF must
// preserve, and which the previous Lp-norm-in-corner-region implementation
// violated:
//
// 1. Corner radius is honored across the full smoothing range — small `r`
//    yields tight corners and large `r` yields rounded corners regardless
//    of `smoothing`.
//
// 2. The SDF is a true distance field (uniform anti-aliasing across all
//    aspect ratios; no compression along the long axis of wide shapes).
//
// 3. The shape stays a rounded rect with smoothly curved corners (no bowing
//    of the flat edges), matching the visual character of Apple's continuous
//    corner style.

/// Corner radius is honored at smoothing=0.6.
///
/// Two shapes with identical smoothing but radii 15px vs 50px are placed
/// side-by-side. The left shape has noticeably tighter corners than the right,
/// confirming that `r` flows through the smooth-corner path. The previous
/// pure-superellipse implementation ignored `r` and rendered both identically.
#[test]
#[ignore = "requires GPU backend"]
fn golden_squircle_radius_ignored() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(500, 300)).expect("Failed to create harness");

    // Both use smoothing=0.6 but very different radii
    let small_radius = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.8, 0.2, 0.2, 0.9))
        .build()
        .unwrap();
    let large_radius = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.2, 0.2, 0.8, 0.9))
        .build()
        .unwrap();

    let small_id = harness.add_custom_material(small_radius);
    let large_id = harness.add_custom_material(large_radius);
    harness.sync().expect("sync failed");

    let quads = [
        // Left: radius 15 (should be tight corners)
        QuadInstance::new()
            .at(25.0, 50.0)
            .size(200.0, 200.0)
            .color(Color::srgb(0.95, 0.90, 0.90))
            .material(small_id)
            .corner_radii([15.0; 4]),
        // Right: radius 50 (should be very rounded corners)
        QuadInstance::new()
            .at(275.0, 50.0)
            .size(200.0, 200.0)
            .color(Color::srgb(0.90, 0.90, 0.95))
            .material(large_id)
            .corner_radii([50.0; 4]),
    ];

    let result = harness
        .render_and_compare(
            "optical/squircle_radius_ignored",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Wide rectangles keep flat sides at smoothing=0.6.
///
/// A 440x100 pill shape with smoothing=0.6 vs the same shape with
/// smoothing=0.0. The flat edges remain straight in both — no outward
/// bowing — and the distance field is uniform across the long axis. The
/// previous superellipse implementation bowed the long sides and compressed
/// distances along the major axis from `min(b.x, b.y)` scaling.
#[test]
#[ignore = "requires GPU backend"]
fn golden_squircle_aspect_ratio() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(500, 350)).expect("Failed to create harness");

    let standard = Material::new()
        .corner_smoothing(0.0)
        .border(2.0, Color::srgba(0.2, 0.4, 0.8, 0.9))
        .build()
        .unwrap();
    let squircle = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.8, 0.2, 0.3, 0.9))
        .build()
        .unwrap();

    let standard_id = harness.add_custom_material(standard);
    let squircle_id = harness.add_custom_material(squircle);
    harness.sync().expect("sync failed");

    let quads = [
        // Top: wide pill, standard corners (correct flat sides)
        QuadInstance::new()
            .at(30.0, 25.0)
            .size(440.0, 100.0)
            .color(Color::srgb(0.85, 0.90, 0.95))
            .material(standard_id)
            .corner_radii([40.0; 4]),
        // Middle: wide pill, squircle (bowed sides visible here)
        QuadInstance::new()
            .at(30.0, 150.0)
            .size(440.0, 100.0)
            .color(Color::srgb(0.95, 0.88, 0.88))
            .material(squircle_id)
            .corner_radii([40.0; 4]),
        // Bottom: even wider to exaggerate (440x60)
        QuadInstance::new()
            .at(30.0, 275.0)
            .size(440.0, 60.0)
            .color(Color::srgb(0.95, 0.93, 0.85))
            .material(squircle_id)
            .corner_radii([25.0; 4]),
    ];

    let result = harness
        .render_and_compare("optical/squircle_aspect_ratio", &quads, wgpu::Color::WHITE)
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}

/// Per-corner radii are honored at smoothing=0.6.
///
/// A shape with asymmetric corner radii (large top-left, small others)
/// at smoothing=0.0 vs smoothing=0.6. Both versions clearly show one big
/// corner and three small ones, confirming that per-corner `r` selection
/// flows through the smooth-corner path. The previous superellipse
/// implementation collapsed all four corners to a uniform shape.
#[test]
#[ignore = "requires GPU backend"]
fn golden_squircle_asymmetric_radii() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(500, 300)).expect("Failed to create harness");

    let standard = Material::new()
        .corner_smoothing(0.0)
        .border(2.0, Color::srgba(0.2, 0.5, 0.3, 0.9))
        .build()
        .unwrap();
    let squircle = Material::new()
        .corner_smoothing(0.6)
        .border(2.0, Color::srgba(0.5, 0.2, 0.5, 0.9))
        .build()
        .unwrap();

    let standard_id = harness.add_custom_material(standard);
    let squircle_id = harness.add_custom_material(squircle);
    harness.sync().expect("sync failed");

    // Asymmetric: big top-left (50), small others (10)
    let radii = [50.0, 10.0, 10.0, 10.0];

    let quads = [
        // Left: standard — clearly shows one big corner, three small
        QuadInstance::new()
            .at(25.0, 50.0)
            .size(200.0, 200.0)
            .color(Color::srgb(0.88, 0.95, 0.90))
            .material(standard_id)
            .corner_radii(radii),
        // Right: squircle — per-corner distinction is lost
        QuadInstance::new()
            .at(275.0, 50.0)
            .size(200.0, 200.0)
            .color(Color::srgb(0.93, 0.88, 0.95))
            .material(squircle_id)
            .corner_radii(radii),
    ];

    let result = harness
        .render_and_compare(
            "optical/squircle_asymmetric_radii",
            &quads,
            wgpu::Color::WHITE,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Visual regression: {:.2}% different",
        result.diff_percentage()
    );
}
