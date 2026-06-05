//! Golden image tests for backdrop blur in the clipped rendering path.
//!
//! Each test renders the same scene through both the auto-backdrop path
//! (`render_with_auto_backdrop`) and the clipped path (`render_clipped_quads`)
//! so regressions in the clipped path can be diagnosed against the auto-path
//! control.

use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;

/// Checkerboard background — displacement bends the grid lines unambiguously.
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

/// Single glass panel over a checkerboard, rendered through both paths.
///
/// The checkerboard makes displacement clearly visible (grid lines warp)
/// and any color corruption would be obvious (black and white only).
/// Both auto-path and clipped-path goldens are generated so the clipped
/// path can be compared against the auto-path control.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_single_panel() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let mut quads = checkerboard_quads(20, 15, 20.0, 400.0, 300.0);
    quads.push(
        Quad::new()
            .at(60.0, 30.0)
            .z(1.0)
            .size(280.0, 240.0)
            .corner_radius(40.0)
            .with_material(Material::glass_clear()),
    );

    // Auto-path control
    let auto_pixels = harness
        .render_auto_backdrop(&quads, wgpu::Color::BLACK, 0.0)
        .expect("Auto render failed");
    let auto_result = harness
        .compare_golden("clipped_backdrop/single_panel_auto", &auto_pixels)
        .expect("Auto compare failed");
    assert!(
        auto_result.matches,
        "Auto-path regression: {:.2}% different",
        auto_result.diff_percentage(),
    );

    // Clipped path under test
    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        scroll_container_key: None,
    }];

    let result = harness
        .render_clipped_groups_and_compare(
            "clipped_backdrop/single_panel",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Clipped-path regression: {:.2}% different",
        result.diff_percentage(),
    );
}
