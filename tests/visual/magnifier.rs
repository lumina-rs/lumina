//! Visual tests for uniform-zoom, offset backdrop magnifiers
//! (`Material::magnifier` / `BackdropConfig::magnifier`).
//!
//! Verifies:
//! 1. An ellipse loupe in overlay band 0 samples the scene at `sample_offset`
//!    (not the dark region directly beneath the loupe), magnifying a 20 px bar
//!    to 40 px at `2.0x` and 25 px at `1.25x` with sharp unblurred edges.
//! 2. Pixels outside the ellipse (within its bounding box corners) keep the
//!    underlying background — confirming SDF ellipse clipping via the material
//!    composite pipeline.
//! 3. Magnifier sampling stays live under `TransparencyPreference::Reduced`.

use crate::common::frame::Frame;
use lumina::api::{Color, Quad, Shape};
use lumina::backend::materials::Material;
use lumina::layout::ClippedQuadGroup;
use lumina::testing::CompositorTestHarness;
use lumina::{SystemPreferences, TransparencyPreference};

const W: u32 = 400;
const H: u32 = 300;

/// Background is dark slate; lower scene has a crisp red 20 px-wide vertical
/// stripe centered at x = 200, y = 160 flanked by blue, plus white text.
/// An ellipse loupe at (140, 30) size 120x80 (center = (200, 70)) sits over
/// the plain dark top half and samples `[0.0, 90.0]` below (center = (200, 160)).
fn render_magnifier_scene(
    harness: &mut CompositorTestHarness,
    scale: f32,
    offset: [f32; 2],
    reduced_transparency: bool,
) -> Frame {
    let bg = Color::rgb(20, 24, 32);
    let band_blue = Color::rgb(30, 90, 220);
    let stripe_red = Color::rgb(235, 55, 55);

    let mut prefs = SystemPreferences::default();
    if reduced_transparency {
        prefs.transparency = TransparencyPreference::Reduce;
    }
    harness.compositor_mut().set_preferences(prefs);

    let groups = vec![
        ClippedQuadGroup {
            quads: vec![
                // Full dark background
                Quad::new()
                    .at(0.0, 0.0)
                    .z(0.0)
                    .size(W as f32, H as f32)
                    .color(bg),
                // Lower blue band y = 120..200
                Quad::new()
                    .at(0.0, 120.0)
                    .z(0.1)
                    .size(W as f32, 80.0)
                    .color(band_blue),
                // Crisp 20 px red vertical stripe centered at x = 200 (x = 190..210)
                Quad::new()
                    .at(190.0, 120.0)
                    .z(0.2)
                    .size(20.0, 80.0)
                    .color(stripe_red),
            ],
            ..Default::default()
        },
        ClippedQuadGroup {
            quads: vec![
                Quad::new()
                    .at(140.0, 30.0)
                    .z(1.0)
                    .size(120.0, 80.0)
                    .with_style(lumina::api::Style::new().shape(Shape::Ellipse))
                    .with_material(
                        Material::magnifier(scale, offset)
                            .border(2.0, Color::WHITE.with_alpha(0.8)),
                    ),
            ],
            overlay_index: Some(0),
            ..Default::default()
        },
    ];

    let pixels = harness
        .render_clipped_groups_cached(&groups, wgpu::Color::BLACK, 1, &[], true)
        .expect("render magnifier scene");
    Frame::new(pixels, W, H)
}

fn is_red(px: [u8; 4]) -> bool {
    px[0] > 190 && px[1] < 100 && px[2] < 100
}

fn is_blue(px: [u8; 4]) -> bool {
    px[2] > 180 && px[0] < 80
}

fn is_dark_bg(px: [u8; 4]) -> bool {
    px[0] < 45 && px[1] < 45 && px[2] < 55
}

#[test]
#[ignore = "requires GPU backend"]
fn magnifier_ellipse_samples_offset_and_zooms_uniformly() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(W, H)).expect("compositor test harness");

    // --- 2.0x uniform zoom, offset (0, +90) ---
    let frame_2x = render_magnifier_scene(&mut harness, 2.0, [0.0, 90.0], false);
    frame_2x.capture("magnifier/ellipse_2x_offset");

    // Center of loupe (200, 70) samples (200, 160) -> red stripe.
    let center = frame_2x.at(200, 70);
    assert!(
        is_red(center),
        "loupe center (200, 70) should show offset red stripe, got {center:?}"
    );

    // At 2.0x zoom, a 20 px stripe (half-width 10) magnifies to 40 px wide
    // (half-width 20 -> x in [180, 220]).
    // Check well inside the magnified stripe (x = 184, 216 -> red) and just
    // outside it inside the loupe (x = 175, 225 -> blue).
    assert!(
        is_red(frame_2x.at(184, 70)),
        "2x magnified red stripe should cover x=184, got {:?}",
        frame_2x.at(184, 70)
    );
    assert!(
        is_red(frame_2x.at(216, 70)),
        "2x magnified red stripe should cover x=216, got {:?}",
        frame_2x.at(216, 70)
    );
    assert!(
        is_blue(frame_2x.at(175, 70)),
        "2x loupe outside magnified stripe at x=175 should be blue, got {:?}",
        frame_2x.at(175, 70)
    );
    assert!(
        is_blue(frame_2x.at(225, 70)),
        "2x loupe outside magnified stripe at x=225 should be blue, got {:?}",
        frame_2x.at(225, 70)
    );

    // Bounding-box corner of the ellipse (143, 33) must stay dark background
    // (proves Shape::Ellipse clipping through the material shader).
    let corner = frame_2x.at(143, 33);
    assert!(
        is_dark_bg(corner),
        "ellipse bounding-box corner (143, 33) must stay background, got {corner:?}"
    );

    // --- 1.25x uniform zoom (Android magnifier factor), offset (0, +90) ---
    let frame_125x = render_magnifier_scene(&mut harness, 1.25, [0.0, 90.0], false);
    frame_125x.capture("magnifier/ellipse_1_25x_offset");

    // At 1.25x, a 20 px stripe (half-width 10) becomes 25 px wide (half-width 12.5
    // -> x in [187.5, 212.5]). x = 190/210 are red; x = 182/218 are blue.
    assert!(
        is_red(frame_125x.at(190, 70)),
        "1.25x magnified red stripe should cover x=190, got {:?}",
        frame_125x.at(190, 70)
    );
    assert!(
        is_blue(frame_125x.at(182, 70)),
        "1.25x loupe at x=182 should be blue (not 2x wide), got {:?}",
        frame_125x.at(182, 70)
    );
    assert!(
        is_blue(frame_125x.at(218, 70)),
        "1.25x loupe at x=218 should be blue (not 2x wide), got {:?}",
        frame_125x.at(218, 70)
    );

    // --- Reduced transparency must NOT collapse the magnifier to solid gray ---
    let frame_rt = render_magnifier_scene(&mut harness, 2.0, [0.0, 90.0], true);
    assert!(
        is_red(frame_rt.at(200, 70)),
        "magnifier must stay live under Reduced transparency, got {:?}",
        frame_rt.at(200, 70)
    );
}
