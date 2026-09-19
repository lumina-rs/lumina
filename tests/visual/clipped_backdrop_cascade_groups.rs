//! Golden image tests for backdrop blur across multiple consecutive groups.
//!
//! These tests verify that cross-group batching breaks correctly on
//! `has_backdrop()`. When multiple plain groups each contain a glass panel,
//! each group's backdrop composites independently — group 1's blur uses
//! the scene as it existed after group 0 rendered, and group 2's blur uses
//! the scene after groups 0 and 1 rendered.
//!
//! This catches bugs where batching logic merges adjacent backdrop groups
//! into a single draw call, which would break the scene-state dependency
//! between groups.

use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;
use lumina::{ColorScheme, GlassVariant};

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

/// Two glass panels in separate consecutive groups over a checkerboard.
///
/// Group 0: checkerboard background (no clipping, no backdrop).
/// Group 1: left glass panel — backdrop composites against the scene
///          containing the checkerboard.
/// Group 2: right glass panel — backdrop composites against the scene
///          containing the checkerboard + group 1's composited glass.
///
/// The panels are side-by-side so the right panel's blur region does NOT
/// overlap the left panel. This means both panels should show the same
/// frosted-checkerboard appearance. If cross-group batching is broken
/// (merging groups 1 and 2), the blur source would be incorrect.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_cascade_two_groups() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    // Group 0: checkerboard background
    let background_quads = checkerboard_quads(20, 15, 20.0, w, h);

    // Group 1: left glass panel
    let left_glass = vec![
        Quad::new()
            .at(20.0, 40.0)
            .z(1.0)
            .size(160.0, 220.0)
            .corner_radius(24.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    ];

    // Group 2: right glass panel
    let right_glass = vec![
        Quad::new()
            .at(220.0, 40.0)
            .z(1.0)
            .size(160.0, 220.0)
            .corner_radius(24.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    ];

    let groups = vec![
        // Background — no clipping, no backdrop
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: background_quads,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        },
        // Left glass panel — own group, backdrop composites independently
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: left_glass,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        },
        // Right glass panel — own group, backdrop composites independently
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: right_glass,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        },
    ];

    let result = harness
        .render_clipped_groups_and_compare(
            "clipped_backdrop_cascade_groups/two_groups",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Cascade groups backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
