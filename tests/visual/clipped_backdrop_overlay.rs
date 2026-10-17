//! Backdrop blur inside overlay groups (`overlay_index: Some(i)`). Overlays
//! render in their own phases after the main tree, so an overlay panel's
//! backdrop sub-pass samples `scene_tex` with the main tree, and any earlier
//! overlay, already in it.

use crate::clipped_backdrop::{H, PANEL, W, checkerboard, glass, group, harness};
use crate::common::frame::Frame;
use lumina::api::{Color, Quad};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{ColorScheme, GlassVariant};

/// A glass panel in overlay 0 over a main-tree checkerboard draws the same
/// bytes as the panel in the main tree's own group.
#[test]
#[ignore = "requires GPU backend"]
fn an_overlay_panel_frosts_the_main_tree_like_a_main_tree_panel() {
    let mut harness = harness();
    let mut render = |groups: &[ClippedQuadGroup]| {
        let pixels = harness
            .render_clipped_groups_cached(groups, wgpu::Color::BLACK, 1, &[], true)
            .expect("render");
        Frame::new(pixels, W, H)
    };
    let overlay = render(&[
        group(checkerboard()),
        ClippedQuadGroup {
            overlay_index: Some(0),
            ..group(vec![glass(PANEL)])
        },
    ]);
    overlay.capture("clipped_backdrop_overlay/single_panel");
    let main_tree = render(&[group(checkerboard()), group(vec![glass(PANEL)])]);

    compare_renders(
        "clipped_backdrop_overlay/single_panel",
        &main_tree.pixels,
        &overlay.pixels,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("an overlay panel frosts what the main tree drew");
}

/// Main-tree text under an overlay glass panel.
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
