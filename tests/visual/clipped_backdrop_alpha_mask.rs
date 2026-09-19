//! Golden image tests for backdrop blur inside alpha-mask-clipped groups.
//!
//! These tests verify that backdrop blur renders correctly when the group
//! uses alpha-mask clipping (e.g., `overflow:hidden` with `corner_radius`).
//! The blur composite targets the alpha-mask RTT, and the masked blit
//! applies the mask shape after compositing.
//!
//! Key architectural detail: the backdrop sub-pass sources from scene_tex
//! (the main scene), NOT from the alpha-mask RTT. The background must be
//! in a separate (earlier) group that renders to the scene before the
//! alpha-mask group processes. This mirrors real usage: the wallpaper is
//! outside the overflow:hidden container; only the glass card is inside.

use lumina::api::{Color, Quad, Shape};
use lumina::backend::materials::Material;
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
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

/// Glass panel inside a rounded-rect alpha-mask group over a checkerboard.
///
/// The checkerboard is in a separate (first) group that renders to the scene.
/// The glass panel is in the alpha-mask group — its backdrop sub-pass sources
/// from scene_tex where the checkerboard already lives. The alpha mask clips
/// the glass panel and its blur to a rounded rectangle.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_alpha_mask_rounded() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    // Group 0: checkerboard background (renders to scene first, no clip)
    let background_quads = checkerboard_quads(20, 15, 20.0, w, h);

    // Group 1: glass panel in an alpha-mask group (renders to RTT, backdrop
    // sub-pass sources from scene_tex where the checkerboard lives)
    let glass_quads = vec![
        Quad::new()
            .at(60.0, 30.0)
            .z(1.0)
            .size(280.0, 240.0)
            .corner_radius(40.0)
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
    ];

    let groups = vec![
        // Background group — no clipping, renders to scene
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
        // Alpha-mask group — glass panel clipped to rounded rect
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: Some(AlphaMaskRegion {
                shape: Shape::RoundedRect,
                bounds: [40.0, 20.0, w - 80.0, h - 40.0],
                corner_radii: [30.0; 4],
                feather: 0.0,
            }),
            quads: glass_quads,
            overlay_index: None,
            screen_layer: None,
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: None,
        },
    ];

    let result = harness
        .render_clipped_groups_and_compare(
            "clipped_backdrop_alpha_mask/rounded",
            &groups,
            wgpu::Color::BLACK,
        )
        .expect("Render failed");

    assert!(
        result.matches,
        "Alpha-mask-clipped backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
