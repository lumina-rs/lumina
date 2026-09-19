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
            .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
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
        shared_element: false,
        isolated_layer: None,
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

/// Text through the clipped backdrop path (sibling of the goldened
/// quad-only test above, so its baseline stays untouched).
///
/// Known divergence from the auto path, pinned here as-is: the clipped
/// path draws all main-phase text after the backdrop strata composite, so
/// z-low text under a glass panel renders crisp on top instead of blurred
/// beneath (`backdrop_text.rs` shows the auto path blurring it). Routing
/// glyphs into the per-stratum backdrop interleave is a missing compositor
/// capability; until it exists, this test asserts what must always hold —
/// glyphs at any z render and are never silently dropped.
#[test]
#[ignore = "requires GPU backend"]
fn clipped_backdrop_text_renders_at_any_z() {
    let mut harness = pollster::block_on(CompositorTestHarness::new_with_text(400, 300))
        .expect("Failed to create harness");

    // Uniform dark background + one glass panel at (140, 60) 200x160.
    let scene_quads = || {
        vec![
            Quad::new()
                .at(0.0, 0.0)
                .z(0.0)
                .size(400.0, 300.0)
                .color(Color::srgb(0.1, 0.12, 0.18)),
            Quad::new()
                .at(140.0, 60.0)
                .z(1.0)
                .size(200.0, 160.0)
                .corner_radius(24.0)
                .with_material(Material::glass(GlassVariant::Clear, ColorScheme::Light)),
        ]
    };
    let group = |quads| {
        vec![ClippedQuadGroup {
            quads,
            ..Default::default()
        }]
    };
    // "Behind" sits under the panel; z selects which side of the backdrop
    // composite it lands on. "Outside" is the plain main-pass control.
    let queue_text = |harness: &mut CompositorTestHarness, behind_z: f32| {
        harness
            .compositor_mut()
            .text("Behind the glass")
            .at(150.0, 110.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(behind_z)
            .queue();
        harness
            .compositor_mut()
            .text("Outside")
            .at(10.0, 255.0)
            .size(24.0)
            .color(Color::WHITE)
            .z(0.0)
            .queue();
    };
    let region_pixels_differing = |a: &[u8], b: &[u8]| -> usize {
        let mut n = 0;
        for y in 100..160usize {
            for x in 145..335usize {
                let o = y * 400 * 4 + x * 4;
                if (0..3).any(|c| (a[o + c] as i32 - b[o + c] as i32).unsigned_abs() > 2) {
                    n += 1;
                }
            }
        }
        n
    };

    queue_text(&mut harness, 0.0);
    let with_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text");

    let without_text = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render without text");

    queue_text(&mut harness, 10.0);
    let text_on_top = harness
        .render_clipped_groups(&group(scene_quads()), wgpu::Color::BLACK)
        .expect("render with text on top");

    // Control: the outside label renders through the clipped path at all.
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
        "text outside the glass must render: {outside} bright pixels"
    );

    // The z-low text must appear in the panel interior: the region changes
    // when the text exists. Catches glyphs silently dropped on this path.
    // (Today it appears crisp — see the header on the compositing order.)
    let behind_contributes = region_pixels_differing(&with_text, &without_text);
    assert!(
        behind_contributes > 50,
        "z-low text under the glass must not be dropped: \
         only {behind_contributes} panel pixels changed"
    );

    // The z-high glyphs must actually be there, crisp, on top of the glass.
    // The clipped path once normalized depth against a quad-only max_z, so
    // text above every quad (z 10 here, quads top out at 1) was pushed past
    // the far plane and silently dropped.
    let on_top_crisp = text_on_top
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, p)| {
            let (x, y) = (i % 400, i / 400);
            (145..335).contains(&x) && (100..160).contains(&y) && p[0] > 200 && p[1] > 200
        })
        .count();
    assert!(
        on_top_crisp > 30,
        "text with z above every quad must still render (crisp, over the \
         glass): {on_top_crisp} bright pixels"
    );
}
