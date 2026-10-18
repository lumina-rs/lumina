//! The flat SDF path at its simplest: opaque and translucent quads, square and
//! rounded, drawn straight onto the target.
//!
//! Each scene is predicted on the CPU (`common::zorder`): a quad on whole
//! pixels covers a pixel clear of its rounded edges fully or not at all, and
//! the pixel stores the quads over it laid on the clear colour in linear
//! light, in draw order. Where a rounded edge covers a pixel partly, the
//! shape's coverage, read off renders of it in white on black and in black on
//! white (`common::coverage`), adds up to its area. Every scene also goes to
//! review under its old golden's name.

use crate::common::coverage::{self, ARC_ALLOWANCE};
use crate::common::frame::{Frame, linear_rgb};
use crate::common::rounded_rect::RoundedRect;
use crate::common::zorder::{Layer, Scene};
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::testing::CompositorTestHarness;

fn harness(width: u32, height: u32) -> CompositorTestHarness {
    pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness")
}

/// Draws `quads` over `clear`, a linear-light colour.
fn render(harness: &mut CompositorTestHarness, quads: &[QuadInstance], clear: [f32; 3]) -> Frame {
    let [r, g, b] = clear.map(f64::from);
    let pixels = harness
        .render_simple(quads, wgpu::Color { r, g, b, a: 1.0 })
        .expect("frame renders");
    let (width, height) = harness.dimensions();
    Frame::new(pixels, width, height)
}

/// Asserts each of `shapes`, drawn alone, covers its area.
fn assert_areas(harness: &mut CompositorTestHarness, shapes: &[RoundedRect], what: &str) {
    for (i, shape) in shapes.iter().enumerate() {
        let coverage = coverage::of_quads(harness, &[shape.instance(Color::WHITE)]);
        coverage.assert_area(
            |x, y| shape.distance(x, y),
            shape.area(),
            shape.turns() * ARC_ALLOWANCE,
            &format!("{what}, shape {i}"),
        );
    }
}

/// One rounded quad lands where it is placed, at its size and in its colour,
/// with its corners cut by its radius: every pixel clear of the corners is
/// the fill or the white clear, and the shape covers its rect less its
/// corners.
#[test]
#[ignore = "requires GPU backend"]
fn a_rounded_quad_fills_its_rect_less_its_corners() {
    let mut harness = harness(400, 300);
    let card = RoundedRect::uniform([50.0, 50.0, 300.0, 200.0], 16.0);
    let fill = Color::rgb(51, 128, 204);

    let frame = render(&mut harness, &[card.instance(fill)], [1.0; 3]);
    frame.capture("simple/single_quad");
    let scene = Scene::new([1.0; 3], vec![card.layer(0.0, fill)]);
    frame.assert_stores(0, "one rounded quad", |x, y| scene.at(x, y));
    assert_areas(&mut harness, &[card], "one rounded quad");
}

/// Three overlapping 90% quads blend in the order they are drawn: each
/// region of the overlap stores the quads over it laid on white in turn.
#[test]
#[ignore = "requires GPU backend"]
fn overlapping_translucent_quads_blend_in_draw_order() {
    let mut harness = harness(400, 300);
    let quads = [
        ([50.0, 50.0, 150.0, 150.0], Color::rgb(230, 51, 51)),
        ([100.0, 75.0, 150.0, 150.0], Color::rgb(51, 204, 51)),
        ([150.0, 100.0, 150.0, 150.0], Color::rgb(51, 51, 230)),
    ]
    .map(|(rect, color)| (RoundedRect::uniform(rect, 0.0), color.with_alpha(0.9)));

    let instances = quads.map(|(shape, color)| shape.instance(color));
    let frame = render(&mut harness, &instances, [1.0; 3]);
    frame.capture("simple/multiple_quads");
    let scene = Scene::new(
        [1.0; 3],
        quads
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(1, "three overlapping quads", |x, y| scene.at(x, y));
}

/// A frame with nothing to draw is its clear colour, opaque, everywhere.
#[test]
#[ignore = "requires GPU backend"]
fn an_empty_frame_is_its_clear_colour() {
    let mut harness = harness(200, 200);
    let frame = render(&mut harness, &[], [0.0; 3]);
    frame.capture("simple/empty_quads");
    for (x, y) in frame.coordinates() {
        assert_eq!(frame.at(x, y), [0, 0, 0, 255], "pixel ({x}, {y})");
    }
}

/// Each corner takes its own radius, in the order top-left, top-right,
/// bottom-right, bottom-left: a rounded corner leaves its box's corner pixel
/// white and a square one fills it, and each quad covers its rect less the
/// corners its radii cut.
#[test]
#[ignore = "requires GPU backend"]
fn each_corner_takes_its_own_radius() {
    let mut harness = harness(400, 400);
    let quads = [
        ([20.0, 20.0], [32.0, 0.0, 0.0, 0.0], Color::rgb(204, 77, 77)),
        (
            [220.0, 20.0],
            [0.0, 0.0, 32.0, 0.0],
            Color::rgb(77, 204, 77),
        ),
        (
            [20.0, 220.0],
            [24.0, 0.0, 24.0, 0.0],
            Color::rgb(77, 77, 204),
        ),
        (
            [220.0, 220.0],
            [8.0, 16.0, 24.0, 32.0],
            Color::rgb(204, 153, 51),
        ),
    ]
    .map(|([x, y], radii, color)| (RoundedRect::new([x, y, 160.0, 160.0], radii), color));

    let instances = quads.map(|(shape, color)| shape.instance(color));
    let frame = render(&mut harness, &instances, [1.0; 3]);
    frame.capture("simple/varied_corner_radii");
    let scene = Scene::new(
        [1.0; 3],
        quads
            .iter()
            .map(|(shape, color)| shape.layer(0.0, *color))
            .collect(),
    );
    frame.assert_stores(0, "per-corner radii", |x, y| scene.at(x, y));
    // Spelled out for the corner the radii index: the second quad rounds
    // only its bottom-right, so that box corner is white and the others fill.
    let second = linear_rgb(quads[1].1);
    assert_eq!(frame.linear(379, 179), [1.0; 3], "bottom-right rounded");
    for (x, y) in [(220, 20), (379, 20), (220, 179)] {
        assert_eq!(frame.linear(x, y), second, "({x}, {y}) is a square corner");
    }
    assert_areas(
        &mut harness,
        &quads.map(|(shape, _)| shape),
        "per-corner radii",
    );
}

/// Translucent rounded overlays blend over an opaque quad on black: 50%
/// white, then 30% yellow over both, each cut by its own corners.
#[test]
#[ignore = "requires GPU backend"]
fn rounded_overlays_blend_over_an_opaque_quad() {
    let mut harness = harness(400, 300);
    let layers = [
        (
            RoundedRect::uniform([50.0, 50.0, 300.0, 200.0], 0.0),
            Color::rgb(26, 26, 102),
        ),
        (
            RoundedRect::uniform([100.0, 75.0, 200.0, 150.0], 12.0),
            Color::WHITE.with_alpha(0.5),
        ),
        (
            RoundedRect::uniform([150.0, 100.0, 150.0, 120.0], 8.0),
            Color::rgb(255, 204, 51).with_alpha(0.3),
        ),
    ];

    let instances = layers.map(|(shape, color)| shape.instance(color));
    let frame = render(&mut harness, &instances, [0.0; 3]);
    frame.capture("simple/transparency");
    let layers: Vec<Layer> = layers
        .iter()
        .map(|(shape, color)| shape.layer(0.0, *color))
        .collect();
    let scene = Scene::new([0.0; 3], layers);
    frame.assert_stores(1, "rounded overlays", |x, y| scene.at(x, y));
}
