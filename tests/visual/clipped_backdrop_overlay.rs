//! Golden image tests for backdrop blur inside overlay groups.
//!
//! These tests verify that backdrop blur renders correctly when the glass
//! panel is in an overlay group (`overlay_index: Some(i)`). Overlays render
//! in separate phases after the main tree (Phase N in the phase order diagram),
//! so the backdrop sub-pass sources from `scene_tex` which already contains
//! the main tree content and any earlier overlays.
//!
//! The `render_clipped_groups_cached` path is used because overlay phasing
//! requires the full rendering pipeline with proper phase dispatch.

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

/// Glass panel in an overlay group over a checkerboard main tree.
///
/// The checkerboard is in the main tree (`overlay_index: None`, renders in
/// Phase 0a). The glass panel is in overlay 0 (`overlay_index: Some(0)`,
/// renders in Phase N). The backdrop sub-pass sources from `scene_tex`
/// where the main tree checkerboard already lives.
///
/// This verifies the overlay phasing: the compositor detects `overlay_index`
/// on the group and defers it to the overlay rendering phase, where the
/// per-stratum backdrop dispatch from Slice 5 handles the blur composite.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_overlay_single_panel() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    // Group 0: checkerboard background in the main tree
    let background_quads = checkerboard_quads(20, 15, 20.0, w, h);

    // Group 1: glass panel in overlay 0
    let glass_quads = vec![
        Quad::new()
            .at(60.0, 30.0)
            .z(1.0)
            .size(280.0, 240.0)
            .corner_radius(40.0)
            .with_material(Material::glass_clear()),
    ];

    let groups = vec![
        // Background group — main tree, no overlay
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: background_quads,
            overlay_index: None,
            screen_layer: None,
            scroll_container_key: None,
        },
        // Overlay group — glass panel deferred to Phase N
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: glass_quads,
            overlay_index: Some(0),
            screen_layer: None,
            scroll_container_key: None,
        },
    ];

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &[], true)
        .expect("Render failed");

    let result = harness
        .compare_golden("clipped_backdrop_overlay/single_panel", &pixels)
        .expect("Compare failed");

    assert!(
        result.matches,
        "Overlay backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
