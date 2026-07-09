//! Golden image tests for backdrop blur inside scroll-container groups.
//!
//! These tests verify that backdrop blur renders correctly when the group
//! belongs to a scroll container (has `scroll_container_key` set). The blur
//! composite targets the scroll RTT via `BackdropCompositeTarget::ScrollRtt`.
//!
//! Key architectural detail: the backdrop sub-pass sources from scene_tex
//! (the main scene rendered in Phase 0a), NOT from the scroll RTT itself.
//! The background must be in a separate (earlier) group without a scroll key
//! so it renders to the scene before Phase 0b processes the scroll container.
//! The scroll RTT is then blitted onto the scene at the container's position
//! in Phase 0c.

use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::{ClippedQuadGroup, ScrollContainerInfo};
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

/// Glass panel inside a scroll container over a checkerboard.
///
/// The checkerboard is in the main tree (no scroll key, renders in Phase 0a).
/// The glass panel is in a scroll-container group (renders in Phase 0b).
/// The backdrop sub-pass sources from scene_tex where the checkerboard lives,
/// and composites into the scroll RTT. Phase 0c blits the scroll RTT onto
/// the scene.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_scroll_single_panel() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(400, 300)).expect("Failed to create harness");

    let w = 400.0_f32;
    let h = 300.0_f32;

    // Group 0: checkerboard background (main tree, no scroll key)
    let background_quads = checkerboard_quads(20, 15, 20.0, w, h);

    // Group 1: glass panel in a scroll container group
    let glass_quads = vec![
        Quad::new()
            .at(60.0, 30.0)
            .z(1.0)
            .size(280.0, 240.0)
            .corner_radius(40.0)
            .with_material(Material::glass_clear()),
    ];

    let scroll_key = "test_scroll".to_string();

    let groups = vec![
        // Background group — no clipping, no scroll key, renders to scene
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
        // Scroll container group — glass panel with backdrop blur
        ClippedQuadGroup {
            filter: None,
            clip_rect: None,
            clip_shapes: vec![],
            alpha_mask: None,
            quads: glass_quads,
            overlay_index: None,
            screen_layer: None,
            scroll_container_key: Some(scroll_key.clone()),
        },
    ];

    let scroll_containers = vec![ScrollContainerInfo {
        key: scroll_key,
        bounds: [0.0, 0.0, w, h],
        clip: [0.0, 0.0, w, h],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
    }];

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &scroll_containers, true)
        .expect("Render failed");

    let result = harness
        .compare_golden("clipped_backdrop_scroll/single_panel", &pixels)
        .expect("Compare failed");

    assert!(
        result.matches,
        "Scroll-container backdrop regression: {:.2}% different",
        result.diff_percentage(),
    );
}
