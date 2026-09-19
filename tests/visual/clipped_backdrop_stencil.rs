//! Golden image tests for backdrop blur inside stencil-clipped groups.
//!
//! These tests verify that backdrop blur renders correctly when the group
//! is clipped by an arbitrary stencil shape (e.g., an ellipse). The blur
//! composite must be stencil-tested so the blurred region doesn't spill
//! outside the clip shape.

use lumina::api::{Color, Quad, Shape};
use lumina::backend::materials::Material;
use lumina::layout::{ClipRegion, ClippedQuadGroup};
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

/// Glass panel inside an ellipse stencil clip over a checkerboard.
///
/// The ellipse stencil clips both the content quads and the backdrop blur
/// composite. The golden verifies that blur is contained within the
/// elliptical stencil shape — no rectangular spillover outside the clip.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_stencil_ellipse() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    let mut quads = checkerboard_quads(20, 15, 20.0, w, h);
    quads.push(
        Quad::new()
            .at(60.0, 30.0)
            .z(1.0)
            .size(280.0, 240.0)
            .corner_radius(40.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    );

    // Stencil-clipped group: ellipse clip shape encompassing most of the viewport
    let groups = vec![ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![ClipRegion {
            shape: Shape::Ellipse,
            bounds: [20.0, 10.0, w - 40.0, h - 20.0],
            corner_radii: [0.0; 4],
            depth: 1,
        }],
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
            "clipped_backdrop_stencil/ellipse",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Stencil-clipped backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
