//! Golden image tests for multi-stratum backdrop blur within a single group.

use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;
use lumina::{ColorScheme, GlassVariant};

/// Checkerboard background.
fn checkerboard_quads(cols: u32, rows: u32, cell: f32, w: f32, h: f32) -> Vec<Quad> {
    let mut quads = vec![
        Quad::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(w, h)
            .color(Color::WHITE),
    ];
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 0 {
                quads.push(
                    Quad::new()
                        .at(c as f32 * cell, r as f32 * cell)
                        .z(0.0)
                        .size(cell, cell)
                        .color(Color::BLACK),
                );
            }
        }
    }
    quads
}

/// Two identical clear glass panels with a red circle overlapping the right
/// edge of the lower panel. The circle sits between the two panels in z,
/// so if multi-stratum works, the upper panel's blur should show the red
/// circle blurred into its frost. The circle crosses the lower panel's
/// boundary so part of it is directly visible (control).
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_nested_two_panels() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    let mut quads = checkerboard_quads(20, 15, 20.0, w, h);

    // Red circle below both glass panels, above checkerboard (z=0.5).
    // MUST be pushed before the glass panels so it's in z-order —
    // the stratum accumulator assumes z-sorted input.
    // Overlaps the right edge of the upper panel so part is directly visible.
    // Both panels should show the red blurred into their frost.
    quads.push(
        Quad::new()
            .at(300.0, 120.0)
            .z(0.5)
            .size(100.0, 100.0)
            .gradient(Color::rgba(0, 0, 255, 255), Color::rgba(255, 0, 0, 255))
            .corner_radius(50.0),
    );

    // Lower glass panel
    quads.push(
        Quad::new()
            .at(30.0, 20.0)
            .z(1.0)
            .size(340.0, 260.0)
            .corner_radius(24.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    );

    // Red quad between the two glass panels (z=1.5).
    // Must be pushed after lower glass to maintain z-order (accumulator
    // assumes z-sorted input). If multi-stratum works, the upper panel's
    // rotated blur should show this red blurred into the frost.
    quads.push(
        Quad::new()
            .at(50.0, 40.0)
            .z(1.5)
            .size(150.0, 110.0)
            .color(Color::rgba(255, 0, 0, 255)),
    );

    // Upper glass panel — same material as lower, rotated 25°.
    // Verifies the clipped path threads rotation through the backdrop region
    // so the lens distortion follows the rotated quad geometry.
    quads.push(
        Quad::new()
            .at(60.0, 30.0)
            .z(2.0)
            .size(240.0, 200.0)
            .corner_radius(24.0)
            .rotate_degrees(25.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    );

    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }];

    let result = harness
        .render_clipped_groups_and_compare(
            "clipped_backdrop_nested/two_panels",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Nested multi-stratum backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
