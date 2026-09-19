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
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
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
            shared_element: false,
            isolated_layer: None,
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
            shared_element: false,
            isolated_layer: None,
            scroll_container_key: Some(scroll_key.clone()),
        },
    ];

    let scroll_containers = vec![ScrollContainerInfo {
        key: scroll_key,
        bounds: [0.0, 0.0, w, h],
        clip: [0.0, 0.0, w, h],
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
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

/// Text inside a scroll container that also composites a backdrop panel
/// (sibling of the goldened quad-only test above, so its baseline stays
/// untouched).
///
/// The container sits at (260, 160) with size 120x100 — its window-space
/// coordinates lie entirely past its own texture-local range on both axes,
/// the geometry that exposed the builder bug where text shaders clipped
/// texture-local fragments against window-space rects and every glyph in
/// offset RTTs was discarded. The glyphs carry a real window-space
/// `clip_bounds` for the same reason.
///
/// The text's z (1.5) deliberately sits above every quad in the frame: the
/// clipped path once normalized depth against a quad-only max_z, pushing
/// such glyphs past the far plane and silently dropping them (the auto
/// path folds text into max_z and never had the bug).
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_scroll_container_renders_text() {
    use lumina::TextOverflow;
    use lumina::api::View;
    use lumina::layout::PositionedText;

    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("Failed to create harness");

    let scroll_key = "text_scroll".to_string();
    let bounds = [260.0, 160.0, 120.0, 100.0];

    let groups = vec![
        // Checkerboard scene content the backdrop panel samples.
        ClippedQuadGroup {
            quads: checkerboard_quads(20, 15, 20.0, 400.0, 300.0),
            ..Default::default()
        },
        // Inside the container: an opaque dark card plus a glass panel, so
        // the text renders into an RTT that also runs the backdrop sub-pass.
        ClippedQuadGroup {
            clip_rect: Some(bounds),
            quads: vec![
                Quad::new()
                    .at(260.0, 160.0)
                    .z(0.5)
                    .size(120.0, 100.0)
                    .color(Color::srgb(0.08, 0.08, 0.14)),
                Quad::new()
                    .at(270.0, 170.0)
                    .z(1.0)
                    .size(100.0, 40.0)
                    .corner_radius(12.0)
                    .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
            ],
            scroll_container_key: Some(scroll_key.clone()),
            ..Default::default()
        },
    ];
    let scroll_containers = vec![ScrollContainerInfo {
        key: scroll_key.clone(),
        bounds,
        clip: bounds,
        offset: (0.0, 0.0),
        overscan: [0.0; 4],
        z: 0.0,
    }];

    let text = PositionedText {
        view_id: View::new().id(),
        text: "Panel".to_string(),
        x: 268.0,
        y: 222.0,
        z_index: 1.5,
        width: 104.0,
        height: 30.0,
        font_size: 22.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: Some(bounds),
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: Some(scroll_key),
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    };
    harness.compositor_mut().queue_positioned_text(vec![text]);

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &scroll_containers, true)
        .expect("Render failed");

    // The glyphs sit on the dark card below the glass: bright pixels there
    // mean the text survived the RTT bake and the blit.
    let mut bright = 0usize;
    for y in 215..255usize {
        for x in 262..378usize {
            let o = y * 400 * 4 + x * 4;
            if pixels[o] > 180 && pixels[o + 1] > 180 && pixels[o + 2] > 180 {
                bright += 1;
            }
        }
    }
    assert!(
        bright > 20,
        "text inside an offset scroll container with a backdrop panel must \
         render into the RTT and survive the blit; found {bright} bright pixels"
    );
}
