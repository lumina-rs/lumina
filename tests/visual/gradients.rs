//! Gradients: how `t` runs across the box for linear, radial and conic
//! gradients, how stops mix in each colour space, and what the tile modes do
//! past the stops.
//!
//! The scenes draw gradient-filled boxes over white, and each test predicts
//! every pixel clear of a box's edge from what `Gradient` documents
//! (`common::gradient`): inside, the gradient over the box's white fill;
//! outside, the white clear. Pixels within an edge's anti-aliasing belong to
//! the shape tests. Every scene also goes to review
//! (`lumina::testing::capture`) under its old name.

use crate::common::GradientTestHarness;
use crate::common::frame::{Frame, over};
use crate::common::gradient::{conic_t, radial_t, sample};
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::math::sdf::sd_rounded_box;
use lumina::{Radius, Space};

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
const CLEAR_OF_EDGE: f32 = 0.75;

/// One level of rounding when the GPU's float result and the prediction
/// straddle a byte boundary.
const ROUNDING: u8 = 1;

/// A gradient-filled box. The quad is drawn from it and its distance field and
/// box-normalised positions are evaluated from it, so the two cannot disagree
/// on where the box is.
#[derive(Debug, Clone, Copy)]
struct Card {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    radius: f32,
}

impl Card {
    const fn new(x: f32, y: f32, width: f32, height: f32, radius: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
            radius,
        }
    }

    fn quad(self, material: u32) -> QuadInstance {
        QuadInstance::new()
            .at(self.x, self.y)
            .size(self.width, self.height)
            .material(material)
            .corner_radii([self.radius; 4])
    }

    /// Signed distance from pixel `(x, y)`'s centre to the box's edge,
    /// negative inside.
    fn distance(self, x: u32, y: u32) -> f32 {
        let p = [
            x as f32 + 0.5 - (self.x + self.width / 2.0),
            y as f32 + 0.5 - (self.y + self.height / 2.0),
        ];
        sd_rounded_box(p, [self.width / 2.0, self.height / 2.0], [self.radius; 4])
    }

    /// Pixel `(x, y)`'s centre, box-normalised: `(0, 0)` at the top-left
    /// corner and `(1, 1)` at the bottom-right.
    fn uv(self, x: u32, y: u32) -> (f32, f32) {
        (
            (x as f32 + 0.5 - self.x) / self.width,
            (y as f32 + 0.5 - self.y) / self.height,
        )
    }
}

/// Asserts that every pixel clear of every card's edge stores what the scene
/// predicts: inside card `i`, `paint(i, u, v)` (straight alpha in linear light,
/// at the box-normalised position `(u, v)`) over the card's white fill; outside
/// them all, the white clear. Where `paint` gives `None` nothing is checked.
fn assert_paints(
    frame: &Frame,
    cards: &[Card],
    what: &str,
    paint: impl Fn(usize, f32, f32) -> Option<[f32; 4]>,
) {
    frame.assert_stores(ROUNDING, what, |x, y| {
        let mut outside = true;
        for (i, card) in cards.iter().enumerate() {
            let d = card.distance(x, y);
            if d < -CLEAR_OF_EDGE {
                let (u, v) = card.uv(x, y);
                let [r, g, b, a] = paint(i, u, v)?;
                return Some(over([1.0; 3], [r, g, b], a));
            }
            outside &= d > CLEAR_OF_EDGE;
        }
        outside.then_some([1.0; 3])
    });
}

fn harness(width: u32, height: u32) -> GradientTestHarness {
    pollster::block_on(GradientTestHarness::new(width, height)).expect("headless harness")
}

/// Draws each card filled with its gradient over white and reads the frame back.
fn draw(harness: &mut GradientTestHarness, cards: &[(Card, &GradientDefinition)]) -> Frame {
    let quads: Vec<QuadInstance> = cards
        .iter()
        .map(|(card, gradient)| {
            let id = harness.add_gradient((*gradient).clone());
            card.quad(harness.add_material(id))
        })
        .collect();
    harness
        .context
        .render(&quads, wgpu::Color::WHITE)
        .expect("frame renders");
    let (width, height) = harness.context.dimensions();
    Frame::new(
        harness.context.read_pixels().expect("read pixels"),
        width,
        height,
    )
}

/// The 300 × 200 card at (50, 50) in a 400 × 300 frame that most scenes draw.
const STANDARD: Card = Card::new(50.0, 50.0, 300.0, 200.0, 16.0);

/// The 300 × 250 card at (50, 25) the radial scenes draw.
const RADIAL: Card = Card::new(50.0, 25.0, 300.0, 250.0, 16.0);

/// The 300 px circle at (50, 50) in a 400 × 400 frame the conic scenes draw.
const WHEEL: Card = Card::new(50.0, 50.0, 300.0, 300.0, 150.0);

// =============================================================================
// Linear
// =============================================================================

/// At 0° `t` runs left to right across the box: every column is the stops'
/// linear-light mix at its distance along, whatever its row.
#[test]
#[ignore = "requires GPU backend"]
fn a_0_degree_gradient_runs_left_to_right() {
    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(1.0, 0.2, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 1.0), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(STANDARD, &gradient)]);
    frame.capture("gradients/linear_horizontal");

    assert_paints(&frame, &[STANDARD], "a 0° gradient", |_, u, _| {
        Some(sample(&gradient, u))
    });
}

/// At 90° `t` runs top to bottom.
#[test]
#[ignore = "requires GPU backend"]
fn a_90_degree_gradient_runs_top_to_bottom() {
    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(0.2, 0.8, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 0.8), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(STANDARD, &gradient)]);
    frame.capture("gradients/linear_vertical");

    assert_paints(&frame, &[STANDARD], "a 90° gradient", |_, _, v| {
        Some(sample(&gradient, v))
    });
}

/// At 45° the ramp runs down and to the right: every channel moves one way
/// along each row and each column, and the top-left of the box holds the first
/// stop's colour while the bottom-right holds the last's. How far along the
/// diagonal each colour falls is
/// `linear_gradients_run_corner_to_corner_at_every_angle`'s question.
#[test]
#[ignore = "requires GPU backend"]
fn a_45_degree_gradient_runs_down_and_to_the_right() {
    let gradient = Gradient::linear(45.0)
        .stop(Color::srgb(1.0, 0.6, 0.2), 0.0)
        .stop(Color::srgb(0.6, 0.2, 1.0), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(STANDARD, &gradient)]);
    frame.capture("gradients/linear_diagonal");

    let card = STANDARD;
    let inside = |x: u32, y: u32| card.distance(x, y) < -CLEAR_OF_EDGE;
    // Red and green fall from the first stop to the last, blue rises.
    let falls = [true, true, false];
    let steps: [(u32, u32); 2] = [(1, 0), (0, 1)];
    for (x, y) in frame.coordinates() {
        for (dx, dy) in steps {
            let (nx, ny) = (x + dx, y + dy);
            if !inside(x, y) || !inside(nx, ny) {
                continue;
            }
            let (here, next) = (frame.at(x, y), frame.at(nx, ny));
            for (c, falls) in falls.iter().enumerate() {
                let (from, to) = if *falls {
                    (here[c], next[c])
                } else {
                    (next[c], here[c])
                };
                assert!(
                    to <= from,
                    "a 45° gradient moves every channel one way: channel {c} goes from \
                     {here:?} at ({x}, {y}) to {next:?} at ({nx}, {ny})"
                );
            }
        }
    }

    // Seven pixels in from each corner's arc, within a tenth of the ramp of
    // its stop.
    let [first, last] = [0.0, 1.0].map(|t| sample(&gradient, t));
    let near = |x: u32, y: u32, stop: [f32; 4], other: [f32; 4], which: &str| {
        let got = frame.linear(x, y);
        for c in 0..3 {
            let reach = (got[c] - stop[c]).abs() / (other[c] - stop[c]).abs();
            assert!(
                reach < 0.1,
                "the {which} corner of a 45° gradient holds that stop's colour: \
                 ({x}, {y}) stores {got:?}, {reach:.2} of the way to the other stop"
            );
        }
    };
    near(61, 61, first, last, "top-left");
    near(338, 238, last, first, "bottom-right");

    assert_paints(&frame, &[STANDARD], "outside a 45° gradient", |_, _, _| {
        None
    });
}

/// A linear gradient runs from the corner its angle points away from to the
/// corner it points toward: through the box's centre at the stops' midpoint,
/// with `t` the projection on its direction, scaled so the two corners land on
/// 0 and 1 (CSS's gradient line). Drawn on square boxes, where that is also
/// the box-normalised diagonal, so the contract holds however the angle is
/// finally measured on boxes that are not square.
///
/// Fails today: `gradient_compute_linear_t` (sdf.wgsl) projects the
/// box-normalised position measured from the top-left corner without
/// rescaling, so a 45° gradient reaches its last stop 71% of the way along
/// and any angle past 90° clamps most of the box to its first stop (180°,
/// documented right to left, paints the first stop everywhere).
#[test]
#[should_panic(expected = "run corner to corner across their box")]
#[ignore = "requires GPU backend"]
fn linear_gradients_run_corner_to_corner_at_every_angle() {
    const SIDE: f32 = 64.0;
    const PITCH: f32 = 72.0;
    let angles = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
    let cards: Vec<Card> = (0..angles.len())
        .map(|i| {
            let (column, row) = ((i % 4) as f32, (i / 4) as f32);
            Card::new(8.0 + column * PITCH, 8.0 + row * PITCH, SIDE, SIDE, 0.0)
        })
        .collect();
    let gradients: Vec<GradientDefinition> = angles
        .iter()
        .map(|&angle| {
            Gradient::linear(angle)
                .stop(Color::rgb(255, 0, 0), 0.0)
                .stop(Color::rgb(0, 0, 255), 1.0)
                .build()
        })
        .collect();
    let scene: Vec<(Card, &GradientDefinition)> = cards.iter().copied().zip(&gradients).collect();
    let frame = draw(&mut harness(296, 152), &scene);
    frame.capture("gradients/linear_angles");

    assert_paints(
        &frame,
        &cards,
        "linear gradients at every angle run corner to corner across their box",
        |i, u, v| {
            let (sin, cos) = angles[i].to_radians().sin_cos();
            let t = ((u - 0.5) * cos + (v - 0.5) * sin) / (cos.abs() + sin.abs()) + 0.5;
            Some(sample(&gradients[i], t))
        },
    );
}

/// Five stops at 90°: each span mixes its two stops over its own quarter of
/// the box.
#[test]
#[ignore = "requires GPU backend"]
fn each_span_mixes_its_two_stops() {
    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(1.0, 0.4, 0.4), 0.0)
        .stop(Color::srgb(1.0, 0.7, 0.3), 0.25)
        .stop(Color::srgb(1.0, 0.9, 0.4), 0.5)
        .stop(Color::srgb(0.5, 0.3, 0.8), 0.75)
        .stop(Color::srgb(0.2, 0.1, 0.4), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(STANDARD, &gradient)]);
    frame.capture("gradients/linear_multi_stop");

    assert_paints(&frame, &[STANDARD], "a five-stop gradient", |_, _, v| {
        Some(sample(&gradient, v))
    });
}

// =============================================================================
// Radial
// =============================================================================

/// A radial gradient's `t` is the distance from its centre in units of its
/// radii, both given relative to the box: on a 300 × 250 box radii of 0.5
/// reach the edges as an ellipse, and past it the last stop holds.
#[test]
#[ignore = "requires GPU backend"]
fn radial_t_is_the_distance_from_the_centre_in_radii() {
    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::srgb(1.0, 1.0, 0.8), 0.0)
        .stop(Color::srgb(0.8, 0.4, 0.1), 0.5)
        .stop(Color::srgb(0.2, 0.1, 0.05), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(RADIAL, &gradient)]);
    frame.capture("gradients/radial_centered");

    assert_paints(&frame, &[RADIAL], "a centred radial gradient", |_, u, v| {
        Some(sample(&gradient, radial_t(&gradient, u, v)))
    });
}

/// Radii of different lengths draw an ellipse of their own proportions, not
/// the box's: 0.6 × 0.3 of a 300 × 250 box is 180 px across by 75 px tall.
#[test]
#[ignore = "requires GPU backend"]
fn radial_gradient_radii_set_the_ellipse() {
    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.6, 0.3)
        .stop(Color::srgb(0.3, 0.7, 1.0), 0.0)
        .stop(Color::srgb(0.1, 0.2, 0.5), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(RADIAL, &gradient)]);
    frame.capture("gradients/radial_ellipse");

    assert_paints(
        &frame,
        &[RADIAL],
        "an elliptical radial gradient",
        |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
    );
}

/// An off-centre radial gradient ending in translucent black: the brightest
/// point sits on its centre, and past its radius the box shows that black over
/// its white fill.
#[test]
#[ignore = "requires GPU backend"]
fn an_off_centre_radial_gradient_fades_over_the_fill() {
    let gradient = Gradient::radial()
        .center(0.3, 0.3)
        .radius(0.7, 0.7)
        .stop(Color::srgb(1.0, 1.0, 1.0), 0.0)
        .stop(Color::srgba(0.0, 0.0, 0.0, 0.8), 1.0)
        .build();
    let frame = draw(&mut harness(400, 300), &[(RADIAL, &gradient)]);
    frame.capture("gradients/radial_spotlight");

    assert_paints(
        &frame,
        &[RADIAL],
        "an off-centre radial gradient",
        |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
    );
}

/// Whether `t` lies within a hair of a repeating gradient's period boundary,
/// where the colour jumps from the last stop back to the first and the GPU and
/// the CPU may round to either side.
fn at_a_seam(t: f32, period: f32) -> bool {
    let cycles = t / period;
    (cycles - cycles.round()).abs() < 1e-3
}

/// A repeating radial gradient tiles its stops outward in rings, each as wide
/// as the last stop's position.
#[test]
#[ignore = "requires GPU backend"]
fn radial_gradient_repeats_in_rings() {
    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::srgb(0.2, 0.4, 0.8), 0.0)
        .stop(Color::srgb(0.9, 0.9, 0.3), 0.25)
        .repeating()
        .build();
    let card = Card::new(50.0, 50.0, 300.0, 300.0, 8.0);
    let frame = draw(&mut harness(400, 400), &[(card, &gradient)]);
    frame.capture("gradients/radial_repeating");

    assert_paints(&frame, &[card], "a repeating radial gradient", |_, u, v| {
        let t = radial_t(&gradient, u, v);
        (!at_a_seam(t, 0.25)).then(|| sample(&gradient, t))
    });
}

/// A mirrored radial gradient runs its stops outward, then back, ring after
/// ring (SVG `spreadMethod="reflect"`), so it has no seams.
///
/// Fails today: `gradient_apply_tile_mode` (sdf.wgsl) doubles `t` before
/// reflecting, so each ring runs out and back within one stop period, at
/// twice the documented rate.
#[test]
#[should_panic(expected = "reflects its stops on alternate rings")]
#[ignore = "requires GPU backend"]
fn radial_gradient_mirrors_in_rings() {
    let gradient = Gradient::radial()
        .center(0.5, 0.5)
        .radius(0.5, 0.5)
        .stop(Color::srgb(0.9, 0.2, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 0.9), 0.25)
        .mirrored()
        .build();
    let card = Card::new(50.0, 50.0, 300.0, 300.0, 8.0);
    let frame = draw(&mut harness(400, 400), &[(card, &gradient)]);
    frame.capture("gradients/radial_mirrored");

    assert_paints(
        &frame,
        &[card],
        "a mirrored radial gradient reflects its stops on alternate rings",
        |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
    );
}

// =============================================================================
// Conic
// =============================================================================

/// A conic gradient sweeps clockwise from 3 o'clock: seven stops make a colour
/// wheel, red at 3 o'clock, between yellow and green at 6, cyan at 9.
#[test]
#[ignore = "requires GPU backend"]
fn a_conic_gradient_sweeps_clockwise_from_3_oclock() {
    let gradient = Gradient::conic()
        .center(0.5, 0.5)
        .start_angle(0.0)
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 0.0), 0.166)
        .stop(Color::srgb(0.0, 1.0, 0.0), 0.333)
        .stop(Color::srgb(0.0, 1.0, 1.0), 0.5)
        .stop(Color::srgb(0.0, 0.0, 1.0), 0.666)
        .stop(Color::srgb(1.0, 0.0, 1.0), 0.833)
        .stop(Color::srgb(1.0, 0.0, 0.0), 1.0)
        .build();
    let frame = draw(&mut harness(400, 400), &[(WHEEL, &gradient)]);
    frame.capture("gradients/conic_color_wheel");

    assert_paints(&frame, &[WHEEL], "a conic colour wheel", |_, u, v| {
        Some(sample(&gradient, conic_t(&gradient, u, v)))
    });
}

/// A start angle turns where the sweep begins: at -135° a gauge starts green
/// at half past ten and runs clockwise through yellow to red, back where it
/// started.
#[test]
#[ignore = "requires GPU backend"]
fn conic_gradient_starts_at_its_start_angle() {
    let gradient = Gradient::conic()
        .center(0.5, 0.5)
        .start_angle(-135.0)
        .stop(Color::srgb(0.2, 0.8, 0.2), 0.0)
        .stop(Color::srgb(0.9, 0.9, 0.2), 0.5)
        .stop(Color::srgb(0.9, 0.2, 0.2), 1.0)
        .build();
    let frame = draw(&mut harness(400, 400), &[(WHEEL, &gradient)]);
    frame.capture("gradients/conic_gauge");

    // Where the sweep closes the colour jumps from red back to green, and the
    // GPU and the CPU may put a pixel on that ray on either side.
    assert_paints(&frame, &[WHEEL], "a conic gauge", |_, u, v| {
        let t = conic_t(&gradient, u, v);
        (!at_a_seam(t, 1.0)).then(|| sample(&gradient, t))
    });
}

// =============================================================================
// Tile modes
// =============================================================================

/// A repeating gradient tiles its stops' run, which ends at the last stop:
/// 0.2 of a 300 px box is a 60 px dark-to-light ramp that starts over five
/// times.
#[test]
#[ignore = "requires GPU backend"]
fn a_repeating_gradient_tiles_its_stops() {
    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(0.1, 0.1, 0.3), 0.0)
        .stop(Color::srgb(0.9, 0.9, 1.0), 0.2)
        .repeating()
        .build();
    let card = Card::new(50.0, 50.0, 300.0, 200.0, 8.0);
    let frame = draw(&mut harness(400, 300), &[(card, &gradient)]);
    frame.capture("gradients/linear_repeating");

    assert_paints(&frame, &[card], "a repeating gradient", |_, u, _| {
        Some(sample(&gradient, u))
    });
}

/// A mirrored gradient runs its stops' run forward, then backward (SVG
/// `spreadMethod="reflect"`): stops over 0.2 of a 300 px box give 60 px of red
/// to blue, 60 px of blue to red, and so on.
///
/// Fails today: `gradient_apply_tile_mode` (sdf.wgsl) doubles `t` before
/// reflecting, so blue arrives at 30 px and the pattern repeats every 60.
#[test]
#[should_panic(expected = "reflects its stops on alternate periods")]
#[ignore = "requires GPU backend"]
fn a_mirrored_gradient_reflects_its_stops() {
    let gradient = Gradient::linear(0.0)
        .stop(Color::srgb(0.9, 0.2, 0.2), 0.0)
        .stop(Color::srgb(0.2, 0.2, 0.9), 0.2)
        .mirrored()
        .build();
    let card = Card::new(50.0, 50.0, 300.0, 200.0, 8.0);
    let frame = draw(&mut harness(400, 300), &[(card, &gradient)]);
    frame.capture("gradients/linear_mirrored");

    assert_paints(
        &frame,
        &[card],
        "a mirrored gradient reflects its stops on alternate periods",
        |_, u, _| Some(sample(&gradient, u)),
    );
}

// =============================================================================
// Colour spaces
// =============================================================================

/// Red to green mixes to a bright yellow in linear light (top) and to a darker,
/// more even yellow in Oklab (bottom): each strip mixes in its own space.
#[test]
#[ignore = "requires GPU backend"]
fn oklab_and_linear_light_mix_red_to_green_differently() {
    let stops = |g: Gradient| {
        g.stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
            .stop(Color::srgb(0.0, 1.0, 0.0), 1.0)
    };
    let linear = stops(Gradient::linear(0.0)).in_srgb_linear().build();
    let oklab = stops(Gradient::linear(0.0)).in_oklab().build();
    let top = Card::new(50.0, 30.0, 300.0, 100.0, 8.0);
    let bottom = Card::new(50.0, 170.0, 300.0, 100.0, 8.0);
    let frame = draw(&mut harness(400, 300), &[(top, &linear), (bottom, &oklab)]);
    frame.capture("gradients/oklab_vs_srgb");

    assert_paints(
        &frame,
        &[top, bottom],
        "red to green in linear light and in Oklab",
        |i, u, _| Some(sample([&linear, &oklab][i], u)),
    );
}
/// A gradient holds any number of stops: twelve hard-edged bands are 24
/// stops, and every band draws its own color. A second gradient registered
/// after it, with the bands reversed, reads its own run of the stop table —
/// were it to read the first gradient's, its row would repeat the first.
#[test]
#[ignore = "requires GPU backend"]
fn every_stop_of_a_many_stop_gradient_draws() {
    const BAND_PX: u32 = 20;
    const ROW_PX: u32 = 20;
    const HUES: [u32; 12] = [
        0xFF0000, 0xFF8000, 0xFFFF00, 0x80FF00, 0x00FF00, 0x00FF80, 0x00FFFF, 0x0080FF, 0x0000FF,
        0x8000FF, 0xFF00FF, 0xFF0080,
    ];
    let width = BAND_PX * HUES.len() as u32;
    let mut harness = pollster::block_on(GradientTestHarness::new(width, 2 * ROW_PX))
        .expect("Failed to create harness");

    let bands = |hues: &[u32]| {
        let n = hues.len() as f32;
        hues.iter()
            .enumerate()
            .fold(Gradient::linear(0.0), |g, (i, &hue)| {
                g.stop(Color::hex(hue), i as f32 / n)
                    .stop(Color::hex(hue), (i + 1) as f32 / n)
            })
            .build()
    };
    let reversed: Vec<u32> = HUES.iter().rev().copied().collect();
    let forward = bands(&HUES);
    assert_eq!(forward.stops.len(), 24);

    let forward_id = harness.add_gradient(forward);
    let reversed_id = harness.add_gradient(bands(&reversed));
    let forward_mat = harness.add_material(forward_id);
    let reversed_mat = harness.add_material(reversed_id);
    harness.sync().expect("sync failed");

    let row = |y: u32, mat: u32| {
        QuadInstance::new()
            .at(0.0, y as f32)
            .size(width as f32, ROW_PX as f32)
            .material(mat)
    };
    harness
        .context
        .render(
            &[row(0, forward_mat), row(ROW_PX, reversed_mat)],
            wgpu::Color::BLACK,
        )
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    for (y, hues) in [
        (ROW_PX / 2, &HUES[..]),
        (ROW_PX + ROW_PX / 2, &reversed[..]),
    ] {
        for (band, &hue) in hues.iter().enumerate() {
            let x = band as u32 * BAND_PX + BAND_PX / 2;
            let got = crate::common::pixel_at(&pixels, x, y, width).expect("pixel in bounds");
            let want = [(hue >> 16) as u8, (hue >> 8) as u8, hue as u8];
            let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
            assert!(
                off <= 2,
                "band {band} at ({x}, {y}): want {want:?}, got {got:?}"
            );
        }
    }
}

/// Forty two-stop gradients outgrow both tables a `GradientBuffer` starts
/// with (32 records, 64 stops), so the frame reallocates them before it
/// draws; every gradient still draws its own color.
#[test]
#[ignore = "requires GPU backend"]
fn gradients_past_the_tables_first_size_all_draw() {
    const COLUMNS: u32 = 8;
    const ROWS: u32 = 5;
    const CELL_PX: u32 = 16;
    let (width, height) = (COLUMNS * CELL_PX, ROWS * CELL_PX);
    let mut harness = pollster::block_on(GradientTestHarness::new(width, height))
        .expect("Failed to create harness");

    let cells: Vec<(u32, u32, [u8; 3])> = (0..COLUMNS * ROWS)
        .map(|i| {
            let rgb = [(i * 6) as u8, (255 - i * 6) as u8, (i * 37 % 256) as u8];
            (i % COLUMNS * CELL_PX, i / COLUMNS * CELL_PX, rgb)
        })
        .collect();
    let quads: Vec<QuadInstance> = cells
        .iter()
        .map(|&(x, y, [r, g, b])| {
            let color = Color::hex(u32::from_be_bytes([0, r, g, b]));
            let id = harness.add_gradient(
                Gradient::linear(0.0)
                    .stop(color, 0.0)
                    .stop(color, 1.0)
                    .build(),
            );
            QuadInstance::new()
                .at(x as f32, y as f32)
                .size(CELL_PX as f32, CELL_PX as f32)
                .material(harness.add_material(id))
        })
        .collect();

    harness
        .context
        .render(&quads, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    for &(x, y, want) in &cells {
        let (cx, cy) = (x + CELL_PX / 2, y + CELL_PX / 2);
        let got = crate::common::pixel_at(&pixels, cx, cy, width).expect("pixel in bounds");
        let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
        assert!(off <= 2, "cell at ({cx}, {cy}): want {want:?}, got {got:?}");
    }
}

// =============================================================================
// Interpolation Color Space Tests
// =============================================================================

/// Renders a full-quad black→white gradient and returns the midpoint pixel.
fn midpoint_of(harness: &mut GradientTestHarness, gradient: lumina::GradientDefinition) -> [u8; 4] {
    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);
    let quads = [QuadInstance::new()
        .at(0.0, 0.0)
        .size(256.0, 64.0)
        .material(mat_id)];
    harness
        .context
        .render(&quads, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    crate::common::pixel_at(&pixels, 128, 32, 256).expect("midpoint in bounds")
}

/// The contract for `ColorSpace::Srgb`: a black→white gradient's midpoint
/// encodes to ~128 (what every browser renders for CSS `linear-gradient`),
/// while linear-light interpolation encodes the same midpoint to ~188.
#[test]
#[ignore = "requires GPU backend"]
fn srgb_interpolation_midpoint_is_browser_encoded() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(256, 64)).expect("Failed to create harness");

    let stops =
        |g: lumina::backend::gradients::Gradient| g.stop(Color::BLACK, 0.0).stop(Color::WHITE, 1.0);

    let linear = midpoint_of(&mut harness, stops(Gradient::linear(0.0)).build());
    let srgb = midpoint_of(&mut harness, stops(Gradient::linear(0.0)).in_srgb().build());

    assert!(
        (linear[0] as i32 - 188).abs() <= 3,
        "linear-light midpoint should encode to ~188, got {}",
        linear[0]
    );
    assert!(
        (srgb[0] as i32 - 128).abs() <= 3,
        "gamma-sRGB midpoint should encode to ~128 (browser parity), got {}",
        srgb[0]
    );
}

/// End-to-end promotion: a *simple* Style gradient with a non-default color
/// space must route through the multi-stop sampler via `Quad::to_instance`
/// and render the browser-encoded midpoint.
#[test]
#[ignore = "requires GPU backend"]
fn promoted_style_gradient_matches_browser_midpoint() {
    use lumina::api::{Quad, Style};
    use lumina::backend::gradients::ColorSpace;

    let mut harness =
        pollster::block_on(GradientTestHarness::new(256, 64)).expect("Failed to create harness");

    let style = Style::new()
        .background(Color::WHITE)
        .gradient(Color::BLACK, Color::WHITE)
        .gradient_color_space(ColorSpace::Srgb);
    let instance = Quad::new()
        .at(0.0, 0.0)
        .size(256.0, 64.0)
        .with_style(style)
        .to_instance(harness.context.compositor_mut());

    harness
        .context
        .render(&[instance], wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    let mid = crate::common::pixel_at(&pixels, 128, 32, 256).expect("midpoint in bounds");

    assert!(
        (mid[0] as i32 - 128).abs() <= 3,
        "promoted simple gradient should render the gamma-sRGB midpoint ~128, got {}",
        mid[0]
    );
}

/// Gradient stops hold straight alpha, as a flat fill does, so a brightness
/// override lightens a translucent stop toward white exactly as it lightens a
/// translucent background, and the two draw the same pixels.
#[test]
#[ignore = "requires GPU backend"]
fn brightened_translucent_stops_draw_like_a_brightened_flat_fill() {
    use lumina::api::{Quad, Style, StyleOverride};

    let mut harness =
        pollster::block_on(GradientTestHarness::new(128, 64)).expect("Failed to create harness");

    let grey = Color::linear_rgb(0.5, 0.5, 0.5).with_alpha(0.5);
    let lighten = StyleOverride::new().brightness(0.5);
    let flat = Style::new().background(grey);
    let gradient = Style::new().inline_gradient(
        Gradient::linear(0.0)
            .stop(grey, 0.0)
            .stop(grey, 1.0)
            .build(),
    );
    let instances: Vec<_> = [(0.0, flat), (64.0, gradient)]
        .into_iter()
        .map(|(x, style)| {
            Quad::new()
                .at(x, 0.0)
                .size(64.0, 64.0)
                .with_style(style.apply_override(&lighten, 1.0))
                .to_instance(harness.context.compositor_mut())
        })
        .collect();

    harness
        .context
        .render(&instances, wgpu::Color::BLACK)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    let flat = crate::common::pixel_at(&pixels, 32, 32, 128).expect("flat quad in bounds");
    let stops = crate::common::pixel_at(&pixels, 96, 32, 128).expect("gradient quad in bounds");

    let off = (0..3)
        .map(|c| flat[c].abs_diff(stops[c]))
        .max()
        .unwrap_or(0);
    assert!(
        off <= 1,
        "flat fill drew {flat:?}, gradient stops drew {stops:?}"
    );
}

/// The same red to blue strip in each interpolation space, set through the
/// Style API, so the srgb and oklab strips go through the simple gradient's
/// promotion to the multi-stop sampler in real scene generation. Each strip
/// mixes in its own space; the labels are for the eye.
#[test]
#[ignore = "requires GPU backend"]
fn each_interpolation_space_mixes_through_the_style_api() {
    use lumina::api::{TextAlign, TextValign, View};
    use lumina::backend::gradients::ColorSpace;
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 360;
    const H: u32 = 200;
    const SPACES: [ColorSpace; 3] = [ColorSpace::LinearSrgb, ColorSpace::Srgb, ColorSpace::Oklab];
    let (red, blue) = (Color::rgb(255, 0, 0), Color::rgb(0, 0, 255));

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("create harness");

    let strip = |space: ColorSpace, label: &'static str| {
        View::new()
            .with_style(move |s| {
                s.width(320.0)
                    .height(48.0)
                    .gradient(red, blue)
                    .gradient_color_space(space)
                    .corner_radius(Radius::Px(6.0))
            })
            .text(label)
            .text_color(Color::WHITE)
            .text_align(TextAlign::Center)
            .text_valign(TextValign::Center)
    };

    let root = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .column()
                .center()
                .gap(Space::Px(12.0))
        })
        .child(strip(SPACES[0], "in srgb-linear"))
        .child(strip(SPACES[1], "in srgb"))
        .child(strip(SPACES[2], "in oklab"));

    let mut tree = ViewTree::new(root).expect("tree");
    {
        let text_renderer = harness
            .compositor_mut()
            .text_renderer_mut()
            .expect("text renderer");
        tree.compute_layout_with_text(W as f32, H as f32, text_renderer)
            .expect("layout");
    }
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    // The strips as layout placed them: a centred column, 12 px apart.
    let strips: Vec<Card> = scene
        .quad_groups
        .iter()
        .flat_map(|group| &group.quads)
        .map(|quad| {
            let [x, y, _] = quad.position;
            let [width, height] = quad.size;
            Card::new(x, y, width, height, 6.0)
        })
        .collect();
    let placed: Vec<[f32; 4]> = strips
        .iter()
        .map(|card| [card.x, card.y, card.width, card.height])
        .collect();
    assert_eq!(
        placed,
        [16.0, 76.0, 136.0].map(|y| [20.0, y, 320.0, 48.0]),
        "the three strips are laid out as a centred column"
    );

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("render interpolation spaces");
    let frame = Frame::new(pixels, W, H);
    frame.capture("gradients/interpolation_spaces");

    let gradients = SPACES.map(|space| {
        let base = Gradient::linear(0.0).stop(red, 0.0).stop(blue, 1.0);
        match space {
            ColorSpace::LinearSrgb => base.in_srgb_linear(),
            ColorSpace::Srgb => base.in_srgb(),
            ColorSpace::Oklab => base.in_oklab(),
        }
        .build()
    });
    // The label is centred on each strip; its top ten rows hold no text.
    assert_paints(
        &frame,
        &strips,
        "red to blue in srgb-linear, srgb and oklab",
        |i, u, v| (v * 48.0 < 10.0).then(|| sample(&gradients[i], u)),
    );
}

// =============================================================================
// Pixel-Period Tiling Tests
// =============================================================================
// A gradient with `period_px` spans its stops over a fixed number of logical
// pixels along the axis instead of the box's projection. These tests assert
// band placement numerically (a scan of pixel rows, not a golden eyeball —
// thin stripes moiré in image viewers).

use crate::common::{pixel_at, pixel_luminance};

/// Black/white pinstripes: 4px black then 4px white, tiling every 8 logical
/// pixels top-to-bottom regardless of box height.
fn pinstripe_8px(phase_px: f32) -> lumina::GradientDefinition {
    let black = Color::srgb(0.0, 0.0, 0.0);
    let white = Color::srgb(1.0, 1.0, 1.0);
    Gradient::linear(90.0)
        .stop(black, 0.0)
        .stop(black, 0.5)
        .stop(white, 0.5)
        .stop(white, 1.0)
        .repeating()
        .period_px(8.0)
        .phase_px(phase_px)
        .build()
}

/// Scans one pixel column of a pinstriped quad and asserts every row lands in
/// the band the period predicts: band `k = y_local / band_px`, alternating
/// colors. Skips 2 rows at each end of the quad (SDF edge antialiasing).
///
/// Coordinates are physical pixels. The clear color behind the quad must be
/// neither near-black nor near-white so a scan that misses the quad fails.
fn assert_pinstripe_bands(
    pixels: &[u8],
    image_width: u32,
    column_x: u32,
    quad_y: u32,
    quad_h: u32,
    band_px: u32,
    first_band_is_black: bool,
) {
    for y_local in 2..quad_h - 2 {
        let band = y_local / band_px;
        let expect_black = band.is_multiple_of(2) == first_band_is_black;
        let px = pixel_at(pixels, column_x, quad_y + y_local, image_width)
            .expect("scan column inside the image");
        let lum = pixel_luminance(px);
        if expect_black {
            assert!(
                lum < 0.15,
                "row {y_local} (band {band}) should be black, got {px:?} (luminance {lum:.3})"
            );
        } else {
            assert!(
                lum > 0.85,
                "row {y_local} (band {band}) should be white, got {px:?} (luminance {lum:.3})"
            );
        }
    }
}

/// Mid-red clear: luminance ~0.21 fails both the black (<0.15) and white
/// (>0.85) band assertions, so a scan that misses the quad cannot pass.
const STRIPE_TEST_CLEAR: wgpu::Color = wgpu::Color {
    r: 1.0,
    g: 0.0,
    b: 0.0,
    a: 1.0,
};

/// The entire point of `period_px`: the same 8px-period gradient renders
/// identical 4px bands on a 64px-tall and a 256px-tall box.
#[test]
#[ignore = "requires GPU backend"]
fn stripes_are_px_stable_across_box_heights() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(240, 300)).expect("Failed to create harness");

    let grad_id = harness.add_gradient(pinstripe_8px(0.0));
    let mat_id = harness.add_material(grad_id);

    let quads = [
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(60.0, 64.0)
            .material(mat_id),
        QuadInstance::new()
            .at(140.0, 20.0)
            .size(60.0, 256.0)
            .material(mat_id),
    ];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");
    lumina::testing::capture("gradients/px_period_pinstripes", &pixels, 240, 300).expect("capture");

    assert_pinstripe_bands(&pixels, 240, 50, 20, 64, 4, true);
    assert_pinstripe_bands(&pixels, 240, 170, 20, 256, 4, true);
}

/// `period_px` is logical: at scale factor 2 an 8px period covers 16 physical
/// pixels, so each band is 8 physical pixels.
#[test]
#[ignore = "requires GPU backend"]
fn stripes_scale_with_dpr() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(160, 160)).expect("Failed to create harness");
    harness.context.compositor_mut().set_scale_factor(2.0);

    let grad_id = harness.add_gradient(pinstripe_8px(0.0));
    let mat_id = harness.add_material(grad_id);

    // Logical (8, 8) 48x64 → physical (16, 16) 96x128.
    let quads = [QuadInstance::new()
        .at(8.0, 8.0)
        .size(48.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    assert_pinstripe_bands(&pixels, 160, 60, 16, 128, 8, true);
}

/// A half-period phase slides the pattern by one band, inverting which color
/// lands where — without touching the stop list.
#[test]
#[ignore = "requires GPU backend"]
fn phase_shifts_the_pattern() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(120, 120)).expect("Failed to create harness");

    let grad_id = harness.add_gradient(pinstripe_8px(4.0));
    let mat_id = harness.add_material(grad_id);

    let quads = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(60.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    // Same geometry as the unphased tests, but band 0 is now white.
    assert_pinstripe_bands(&pixels, 120, 50, 20, 64, 4, false);
}

/// Clamp + period: the pattern renders once across its first `period_px`
/// pixels, then holds the edge color for the rest of the box.
#[test]
#[ignore = "requires GPU backend"]
fn clamped_period_holds_edge_color() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(120, 120)).expect("Failed to create harness");

    let gradient = Gradient::linear(90.0)
        .stop(Color::srgb(0.0, 0.0, 0.0), 0.0)
        .stop(Color::srgb(1.0, 1.0, 1.0), 1.0)
        .period_px(8.0)
        .build();
    let grad_id = harness.add_gradient(gradient);
    let mat_id = harness.add_material(grad_id);

    let quads = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(60.0, 64.0)
        .material(mat_id)];

    harness
        .context
        .render(&quads, STRIPE_TEST_CLEAR)
        .expect("frame renders");
    let pixels = harness.context.read_pixels().expect("read pixels");

    let luminance_at_row = |y_local: u32| {
        let px = pixel_at(&pixels, 50, 20 + y_local, 120).expect("scan column inside the image");
        pixel_luminance(px)
    };

    // Rows 0..8 ramp black→white; sample two interior rows of the ramp.
    let early = luminance_at_row(2);
    let late = luminance_at_row(5);
    assert!(
        early > 0.15 && early < 0.9,
        "row 2 should be mid-ramp, got luminance {early:.3}"
    );
    assert!(
        early < late,
        "ramp must brighten downward: row 2 = {early:.3}, row 5 = {late:.3}"
    );

    // Past one period the gradient clamps to the last stop: solid white.
    for y_local in 8..62 {
        let lum = luminance_at_row(y_local);
        assert!(
            lum > 0.95,
            "row {y_local} should hold the white edge color, got luminance {lum:.3}"
        );
    }
}
