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
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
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
            shared_element: false,
            isolated_layer: None,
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
            shared_element: false,
            isolated_layer: None,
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

/// Main-tree text under an overlay glass panel (sibling of the goldened
/// quad-only test above, so its baseline stays untouched).
///
/// The overlay's backdrop sub-pass sources from `scene_tex`, which must
/// already contain the main tree's *text*, not just its quads — glyphs
/// missing from the overlay's backdrop input were exactly the class of bug
/// that shipped while quad-only fixtures stayed green.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_overlay_shows_main_tree_text() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("Failed to create harness");

    // Uniform dark main tree; glass panel at (140, 60) 200x160 in overlay 0.
    let groups = || {
        vec![
            ClippedQuadGroup {
                quads: vec![
                    Quad::new()
                        .at(0.0, 0.0)
                        .z(0.0)
                        .size(400.0, 300.0)
                        .color(Color::srgb(0.1, 0.12, 0.18)),
                ],
                ..Default::default()
            },
            ClippedQuadGroup {
                quads: vec![
                    Quad::new()
                        .at(140.0, 60.0)
                        .z(1.0)
                        .size(200.0, 160.0)
                        .corner_radius(24.0)
                        .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
                ],
                overlay_index: Some(0),
                ..Default::default()
            },
        ]
    };
    let queue_text = |harness: &mut CompositorTestHarness| {
        // Under the overlay panel — must reach scene_tex before Phase N.
        harness
            .compositor_mut()
            .text("Behind the overlay")
            .at(150.0, 110.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(0.0)
            .queue();
        // Away from the panel — the plain main-pass control.
        harness
            .compositor_mut()
            .text("Outside")
            .at(10.0, 255.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(0.0)
            .queue();
    };

    queue_text(&mut harness);
    let with_text = harness
        .render_clipped_groups_cached(&groups(), wgpu::Color::BLACK, 1, &[], true)
        .expect("render with text");
    let without_text = harness
        .render_clipped_groups_cached(&groups(), wgpu::Color::BLACK, 1, &[], true)
        .expect("render without text");

    // Control: main-pass text coexists with overlay phasing.
    let outside = with_text
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let (x, y) = (i % 400, i / 400);
            (10..135).contains(&x) && (250..285).contains(&y) && p[0] > 200 && p[1] > 200
        })
        .count();
    assert!(
        outside > 30,
        "main-tree text outside the overlay must render: {outside} bright pixels"
    );

    // The overlay glass must refract the main-tree text beneath it: the
    // panel interior changes when that text exists.
    let mut behind_contributes = 0;
    for y in 100..160usize {
        for x in 145..335usize {
            let o = y * 400 * 4 + x * 4;
            if (0..3)
                .any(|c| (with_text[o + c] as i32 - without_text[o + c] as i32).unsigned_abs() > 2)
            {
                behind_contributes += 1;
            }
        }
    }
    assert!(
        behind_contributes > 50,
        "main-tree text must be in scene_tex when the overlay backdrop samples it: \
         only {behind_contributes} panel pixels changed"
    );
}
