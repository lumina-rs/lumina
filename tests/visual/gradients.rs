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
use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{Frame, over};
use crate::common::gradient::{conic_t, linear_t, radial_t, sample};
use crate::common::rounded_rect::RoundedRect;
use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::gradients::{Gradient, GradientDefinition};
use lumina::{Radius, Space};

/// One level of rounding when the GPU's float result and the prediction
/// straddle a byte boundary.
const ROUNDING: u8 = 1;

/// Asserts that every pixel clear of every card's edge stores what the scene
/// predicts: inside card `i`, `paint(i, u, v)` (straight alpha in linear light,
/// at the box-normalised position `(u, v)`) over the card's white fill; outside
/// them all, the white clear. Where `paint` gives `None` nothing is checked.
fn assert_paints(
    frame: &Frame,
    cards: &[RoundedRect],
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
fn draw(harness: &mut GradientTestHarness, cards: &[(RoundedRect, &GradientDefinition)]) -> Frame {
    let quads: Vec<QuadInstance> = cards
        .iter()
        .map(|(card, gradient)| {
            let id = harness.add_gradient((*gradient).clone());
            card.quad().material(harness.add_material(id))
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
const STANDARD: RoundedRect = RoundedRect::uniform([50.0, 50.0, 300.0, 200.0], 16.0);

/// The 300 × 250 card at (50, 25) the radial scenes draw.
const RADIAL: RoundedRect = RoundedRect::uniform([50.0, 25.0, 300.0, 250.0], 16.0);

/// The 300 px circle at (50, 50) in a 400 × 400 frame the conic scenes draw.
const WHEEL: RoundedRect = RoundedRect::uniform([50.0, 50.0, 300.0, 300.0], 150.0);

// =============================================================================
// Core gradient math & tile modes (shared 400 × 400 harness)
// =============================================================================

/// Linear, radial, conic, repeating, and mirrored gradients all match their
/// analytical colour predictions on one shared 400 × 400 harness.
#[test]
#[ignore = "requires GPU backend"]
fn core_gradients_and_tile_modes() {
    let mut harness = harness(400, 400);

    // 1. At 0° `t` runs left to right across the box.
    {
        let gradient = Gradient::linear(0.0)
            .stop(Color::srgb(1.0, 0.2, 0.2), 0.0)
            .stop(Color::srgb(0.2, 0.2, 1.0), 1.0)
            .build();
        let frame = draw(&mut harness, &[(STANDARD, &gradient)]);
        frame.capture("gradients/linear_horizontal");

        assert_paints(&frame, &[STANDARD], "a 0° gradient", |_, u, _| {
            Some(sample(&gradient, u))
        });
    }

    // 2. At 45° the ramp runs along CSS's screen-space gradient line across
    // the non-square 300 × 200 card, corner to corner.
    {
        let gradient = Gradient::linear(45.0)
            .stop(Color::srgb(1.0, 0.6, 0.2), 0.0)
            .stop(Color::srgb(0.6, 0.2, 1.0), 1.0)
            .build();
        let frame = draw(&mut harness, &[(STANDARD, &gradient)]);
        frame.capture("gradients/linear_diagonal");

        assert_paints(&frame, &[STANDARD], "a 45° gradient", |_, u, v| {
            Some(sample(&gradient, linear_t(&gradient, u, v, [300.0, 200.0])))
        });
    }

    // 3. Five stops at 90°: each span mixes its two stops over its own quarter.
    {
        let gradient = Gradient::linear(90.0)
            .stop(Color::srgb(1.0, 0.4, 0.4), 0.0)
            .stop(Color::srgb(1.0, 0.7, 0.3), 0.25)
            .stop(Color::srgb(1.0, 0.9, 0.4), 0.5)
            .stop(Color::srgb(0.5, 0.3, 0.8), 0.75)
            .stop(Color::srgb(0.2, 0.1, 0.4), 1.0)
            .build();
        let frame = draw(&mut harness, &[(STANDARD, &gradient)]);
        frame.capture("gradients/linear_multi_stop");

        assert_paints(&frame, &[STANDARD], "a five-stop gradient", |_, _, v| {
            Some(sample(&gradient, v))
        });
    }

    // 4. Radial gradient radii of different lengths draw an ellipse.
    {
        let gradient = Gradient::radial()
            .center(0.5, 0.5)
            .radius(0.6, 0.3)
            .stop(Color::srgb(0.3, 0.7, 1.0), 0.0)
            .stop(Color::srgb(0.1, 0.2, 0.5), 1.0)
            .build();
        let frame = draw(&mut harness, &[(RADIAL, &gradient)]);
        frame.capture("gradients/radial_ellipse");

        assert_paints(
            &frame,
            &[RADIAL],
            "an elliptical radial gradient",
            |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
        );
    }

    // 5. An off-centre radial gradient ending in translucent black fades over fill.
    {
        let gradient = Gradient::radial()
            .center(0.3, 0.3)
            .radius(0.7, 0.7)
            .stop(Color::srgb(1.0, 1.0, 1.0), 0.0)
            .stop(Color::srgba(0.0, 0.0, 0.0, 0.8), 1.0)
            .build();
        let frame = draw(&mut harness, &[(RADIAL, &gradient)]);
        frame.capture("gradients/radial_spotlight");

        assert_paints(
            &frame,
            &[RADIAL],
            "an off-centre radial gradient",
            |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
        );
    }

    // 6. A repeating radial gradient tiles its stops outward in rings.
    {
        let gradient = Gradient::radial()
            .center(0.5, 0.5)
            .radius(0.5, 0.5)
            .stop(Color::srgb(0.2, 0.4, 0.8), 0.0)
            .stop(Color::srgb(0.9, 0.9, 0.3), 0.25)
            .repeating()
            .build();
        let card = RoundedRect::uniform([50.0, 50.0, 300.0, 300.0], 8.0);
        let frame = draw(&mut harness, &[(card, &gradient)]);
        frame.capture("gradients/radial_repeating");

        assert_paints(&frame, &[card], "a repeating radial gradient", |_, u, v| {
            let t = radial_t(&gradient, u, v);
            (!at_a_seam(t, 0.25)).then(|| sample(&gradient, t))
        });
    }

    // 7. A mirrored radial gradient reflects its stops on alternate rings.
    {
        let gradient = Gradient::radial()
            .center(0.5, 0.5)
            .radius(0.5, 0.5)
            .stop(Color::srgb(0.9, 0.2, 0.2), 0.0)
            .stop(Color::srgb(0.2, 0.2, 0.9), 0.25)
            .mirrored()
            .build();
        let card = RoundedRect::uniform([50.0, 50.0, 300.0, 300.0], 8.0);
        let frame = draw(&mut harness, &[(card, &gradient)]);
        frame.capture("gradients/radial_mirrored");

        assert_paints(
            &frame,
            &[card],
            "a mirrored radial gradient reflects its stops on alternate rings",
            |_, u, v| Some(sample(&gradient, radial_t(&gradient, u, v))),
        );
    }

    // 7b. A radial gradient with an off-centre focal point emanates from the
    // focal point while staying bounded by the circle around its centre.
    {
        let gradient = Gradient::radial()
            .center(0.5, 0.5)
            .radius(0.5, 0.5)
            .focal(0.3, 0.35)
            .stop(Color::srgb(1.0, 0.95, 0.4), 0.0)
            .stop(Color::srgb(0.15, 0.25, 0.65), 1.0)
            .build();
        let frame = draw(&mut harness, &[(RADIAL, &gradient)]);
        frame.capture("gradients/radial_focal");

        assert_paints(&frame, &[RADIAL], "a focal radial gradient", |_, u, v| {
            Some(sample(&gradient, radial_t(&gradient, u, v)))
        });
    }

    // 8. A conic gradient sweeps clockwise from 3 o'clock.
    {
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
        let frame = draw(&mut harness, &[(WHEEL, &gradient)]);
        frame.capture("gradients/conic_color_wheel");

        assert_paints(&frame, &[WHEEL], "a conic colour wheel", |_, u, v| {
            Some(sample(&gradient, conic_t(&gradient, u, v, [300.0, 300.0])))
        });
    }

    // 9. A conic start angle turns where the sweep begins, and exact ties on
    // the reset ray resolve consistently to t = 0 (no 1-ULP seam flipping).
    {
        let gradient = Gradient::conic()
            .center(0.5, 0.5)
            .start_angle(-135.0)
            .stop(Color::srgb(0.2, 0.8, 0.2), 0.0)
            .stop(Color::srgb(0.9, 0.9, 0.2), 0.5)
            .stop(Color::srgb(0.9, 0.2, 0.2), 1.0)
            .build();
        let frame = draw(&mut harness, &[(WHEEL, &gradient)]);
        frame.capture("gradients/conic_gauge");

        assert_paints(&frame, &[WHEEL], "a conic gauge", |_, u, v| {
            let t = conic_t(&gradient, u, v, [300.0, 300.0]);
            (!at_a_seam(t, 1.0)).then(|| sample(&gradient, t))
        });

        // Every pixel dead on the -135° diagonal (`x == y`, `100..198`) lies
        // squarely on the start ray and must resolve consistently to stop 0.
        let green = sample(&gradient, 0.0);
        for k in 100..198u32 {
            let got = frame.linear(k, k);
            for c in 0..3 {
                assert!(
                    (got[c] - green[c]).abs() < 0.02,
                    "conic_gauge seam pixel ({k}, {k}) must resolve consistently to stop 0 \
                     along the -135° reset ray: channel {c} stores {:.4}, expected ~{:.4}",
                    got[c],
                    green[c]
                );
            }
        }
    }

    // 10. A repeating linear gradient tiles its stops' run.
    {
        let gradient = Gradient::linear(0.0)
            .stop(Color::srgb(0.1, 0.1, 0.3), 0.0)
            .stop(Color::srgb(0.9, 0.9, 1.0), 0.2)
            .repeating()
            .build();
        let card = RoundedRect::uniform([50.0, 50.0, 300.0, 200.0], 8.0);
        let frame = draw(&mut harness, &[(card, &gradient)]);
        frame.capture("gradients/linear_repeating");

        assert_paints(&frame, &[card], "a repeating gradient", |_, u, _| {
            Some(sample(&gradient, u))
        });
    }

    // 11. A mirrored linear gradient reflects its stops on alternate periods.
    {
        let gradient = Gradient::linear(0.0)
            .stop(Color::srgb(0.9, 0.2, 0.2), 0.0)
            .stop(Color::srgb(0.2, 0.2, 0.9), 0.2)
            .mirrored()
            .build();
        let card = RoundedRect::uniform([50.0, 50.0, 300.0, 200.0], 8.0);
        let frame = draw(&mut harness, &[(card, &gradient)]);
        frame.capture("gradients/linear_mirrored");

        assert_paints(
            &frame,
            &[card],
            "a mirrored gradient reflects its stops on alternate periods",
            |_, u, _| Some(sample(&gradient, u)),
        );
    }
}

/// Whether `t` lies within a hair of a repeating gradient's period boundary,
/// where the colour jumps from the last stop back to the first and the GPU and
/// the CPU may round to either side.
fn at_a_seam(t: f32, period: f32) -> bool {
    let cycles = t / period;
    (cycles - cycles.round()).abs() < 1e-3
}

/// A linear gradient runs along CSS's screen-space gradient line through the
/// box's centre at `t = 0.5`, scaled so opposite corners land on `0` and `1`
/// at every angle — on square boxes, on non-square boxes, and identically
/// through the simple 2-colour `Style::gradient` path. Conic gradients also
/// measure angles in screen space and wrap start angles past ±180°.
#[test]
#[ignore = "requires GPU backend"]
fn linear_gradients_run_corner_to_corner_at_every_angle() {
    use lumina::api::{Quad, Style};

    // 1. Square boxes at all eight 45° compass bearings.
    {
        const SIDE: f32 = 64.0;
        const PITCH: f32 = 72.0;
        let angles = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
        let cards: Vec<RoundedRect> = (0..angles.len())
            .map(|i| {
                let (column, row) = ((i % 4) as f32, (i / 4) as f32);
                RoundedRect::uniform([8.0 + column * PITCH, 8.0 + row * PITCH, SIDE, SIDE], 0.0)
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
        let scene: Vec<(RoundedRect, &GradientDefinition)> =
            cards.iter().copied().zip(&gradients).collect();
        let frame = draw(&mut harness(296, 152), &scene);
        frame.capture("gradients/linear_angles");

        assert_paints(
            &frame,
            &cards,
            "linear gradients at every angle run corner to corner across their box",
            |i, u, v| {
                Some(sample(
                    &gradients[i],
                    linear_t(&gradients[i], u, v, [SIDE, SIDE]),
                ))
            },
        );
    }

    // 2. Non-square 80 × 36 boxes across all eight angles, verifying true
    // screen-space orientation on both the multi-stop and simple 2-colour paths.
    {
        const BOX_W: f32 = 80.0;
        const BOX_H: f32 = 36.0;
        let angles = [0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0];
        let cards: Vec<RoundedRect> = (0..angles.len())
            .map(|i| {
                let (column, row) = ((i % 4) as f32, (i / 4) as f32);
                RoundedRect::uniform([8.0 + column * 88.0, 8.0 + row * 44.0, BOX_W, BOX_H], 0.0)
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
        let mut h = harness(360, 100);
        let scene: Vec<(RoundedRect, &GradientDefinition)> =
            cards.iter().copied().zip(&gradients).collect();
        let multi = draw(&mut h, &scene);
        assert_paints(
            &multi,
            &cards,
            "non-square multi-stop linear gradients follow CSS's screen-space gradient line",
            |i, u, v| {
                Some(sample(
                    &gradients[i],
                    linear_t(&gradients[i], u, v, [BOX_W, BOX_H]),
                ))
            },
        );

        // Simple 2-colour Style::gradient path must match the multi-stop path.
        let simple_quads: Vec<QuadInstance> = cards
            .iter()
            .zip(&angles)
            .map(|(card, &angle)| {
                let [x, y, w, h_px] = card.rect;
                Quad::new()
                    .at(x, y)
                    .size(w, h_px)
                    .with_style(
                        Style::new()
                            .gradient(Color::rgb(255, 0, 0), Color::rgb(0, 0, 255))
                            .gradient_angle_degrees(angle),
                    )
                    .to_instance(h.context.compositor_mut())
            })
            .collect();
        h.context
            .render(&simple_quads, wgpu::Color::WHITE)
            .expect("simple linear frame renders");
        let simple = Frame::new(h.context.read_pixels().expect("read pixels"), 360, 100);
        assert_paints(
            &simple,
            &cards,
            "simple 2-colour linear gradients match CSS's screen-space gradient line",
            |i, u, v| {
                Some(sample(
                    &gradients[i],
                    linear_t(&gradients[i], u, v, [BOX_W, BOX_H]),
                ))
            },
        );
    }

    // 3. Conic gradients on a non-square 240 × 100 box use screen-space angles
    // and wrap start angles past ±180° (270° and -270°), on both the
    // multi-stop and simple 2-colour conic paths.
    {
        const CARD: RoundedRect = RoundedRect::uniform([20.0, 20.0, 240.0, 100.0], 0.0);
        let mut h = harness(280, 140);
        for start_deg in [270.0f32, -270.0] {
            let gradient = Gradient::conic()
                .center(0.5, 0.5)
                .start_angle(start_deg)
                .stop(Color::rgb(255, 0, 0), 0.0)
                .stop(Color::rgb(0, 255, 0), 0.5)
                .stop(Color::rgb(0, 0, 255), 1.0)
                .build();
            let frame = draw(&mut h, &[(CARD, &gradient)]);
            assert_paints(
                &frame,
                &[CARD],
                "non-square conic gradient uses screen-space angles and wraps start_angle",
                |_, u, v| {
                    let t = conic_t(&gradient, u, v, [240.0, 100.0]);
                    (!at_a_seam(t, 1.0)).then(|| sample(&gradient, t))
                },
            );
        }

        // Simple 2-colour conic path (starts at 12 o'clock when angle = 0)
        // matches its promoted multi-stop equivalent on a non-square box.
        let promoted = Gradient::conic()
            .center(0.5, 0.5)
            .start_angle(-90.0 + 30.0)
            .stop(Color::rgb(255, 0, 0), 0.0)
            .stop(Color::rgb(0, 0, 255), 1.0)
            .build();
        let [x, y, w, h_px] = CARD.rect;
        let simple_quad = Quad::new()
            .at(x, y)
            .size(w, h_px)
            .with_style(
                Style::new()
                    .conic_gradient(Color::rgb(255, 0, 0), Color::rgb(0, 0, 255))
                    .gradient_angle_degrees(30.0),
            )
            .to_instance(h.context.compositor_mut());
        h.context
            .render(&[simple_quad], wgpu::Color::WHITE)
            .expect("simple conic frame renders");
        let simple = Frame::new(h.context.read_pixels().expect("read pixels"), 280, 140);
        assert_paints(
            &simple,
            &[CARD],
            "simple 2-colour conic gradient uses screen-space angles",
            |_, u, v| {
                let t = conic_t(&promoted, u, v, [240.0, 100.0]);
                (!at_a_seam(t, 1.0)).then(|| sample(&promoted, t))
            },
        );
    }
}

// =============================================================================
// Stop table growth & brightness parity (shared 240 × 80 harness)
// =============================================================================

/// Many-stop gradients (24 stops each), reallocating both gradient tables past
/// their initial 32-record / 64-stop capacities, and brightness-override parity
/// between flat fills and translucent stops on one shared 240 × 80 harness.
#[test]
#[ignore = "requires GPU backend"]
fn gradient_tables_and_brightness_parity() {
    use lumina::api::{Quad, Style, StyleOverride};

    const FRAME_W: u32 = 240;
    const FRAME_H: u32 = 80;
    let mut harness = pollster::block_on(GradientTestHarness::new(FRAME_W, FRAME_H))
        .expect("Failed to create harness");

    // 1. Twelve hard-edged bands (24 stops) forward and reversed, reading their
    // own runs of the stop table before reallocation.
    {
        const BAND_PX: u32 = 20;
        const ROW_PX: u32 = 20;
        const HUES: [u32; 12] = [
            0xFF0000, 0xFF8000, 0xFFFF00, 0x80FF00, 0x00FF00, 0x00FF80, 0x00FFFF, 0x0080FF,
            0x0000FF, 0x8000FF, 0xFF00FF, 0xFF0080,
        ];
        let width = BAND_PX * HUES.len() as u32;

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
                let got = crate::common::pixel_at(&pixels, x, y, FRAME_W).expect("pixel in bounds");
                let want = [(hue >> 16) as u8, (hue >> 8) as u8, hue as u8];
                let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
                assert!(
                    off <= 2,
                    "band {band} at ({x}, {y}): want {want:?}, got {got:?}"
                );
            }
        }
    }

    // 2. Forty two-stop gradients outgrow both tables a `GradientBuffer` starts
    // with (32 records, 64 stops), triggering reallocation; every cell draws
    // its own colour.
    {
        const COLUMNS: u32 = 8;
        const ROWS: u32 = 5;
        const CELL_PX: u32 = 16;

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
            let got = crate::common::pixel_at(&pixels, cx, cy, FRAME_W).expect("pixel in bounds");
            let off = (0..3).map(|c| got[c].abs_diff(want[c])).max().unwrap_or(0);
            assert!(off <= 2, "cell at ({cx}, {cy}): want {want:?}, got {got:?}");
        }
    }

    // 3. Brightened translucent gradient stops draw like a brightened flat fill.
    {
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
        let flat = crate::common::pixel_at(&pixels, 32, 32, FRAME_W).expect("flat quad in bounds");
        let stops =
            crate::common::pixel_at(&pixels, 96, 32, FRAME_W).expect("gradient quad in bounds");

        let off = (0..3)
            .map(|c| flat[c].abs_diff(stops[c]))
            .max()
            .unwrap_or(0);
        assert!(
            off <= 1,
            "flat fill drew {flat:?}, gradient stops drew {stops:?}"
        );
    }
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
    let strips: Vec<RoundedRect> = scene
        .quad_groups
        .iter()
        .flat_map(|group| &group.quads)
        .map(|quad| {
            let [x, y, _] = quad.position;
            let [width, height] = quad.size;
            RoundedRect::uniform([x, y, width, height], 6.0)
        })
        .collect();
    let placed: Vec<[f32; 4]> = strips.iter().map(|card| card.rect).collect();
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
            other => unreachable!("unsupported ColorSpace: {other:?}"),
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

/// Pixel-period tiling: stability across box heights, phase shifting, edge
/// clamping, and DPR scaling on one shared 240 × 300 harness.
#[test]
#[ignore = "requires GPU backend"]
fn pixel_period_tiling() {
    const W: u32 = 240;
    const H: u32 = 300;
    let mut harness =
        pollster::block_on(GradientTestHarness::new(W, H)).expect("Failed to create harness");

    // 1. Same 8 px-period gradient renders identical 4 px bands on a 64 px-tall
    // and a 256 px-tall box.
    {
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
        lumina::testing::capture("gradients/px_period_pinstripes", &pixels, W, H).expect("capture");

        assert_pinstripe_bands(&pixels, W, 50, 20, 64, 4, true);
        assert_pinstripe_bands(&pixels, W, 170, 20, 256, 4, true);
    }

    // 2. A half-period phase slides the pattern by one band, inverting which
    // colour lands where without touching the stop list.
    {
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

        assert_pinstripe_bands(&pixels, W, 50, 20, 64, 4, false);
    }

    // 3. Clamp + period: renders once across its first `period_px` pixels, then
    // holds the edge colour for the rest of the box.
    {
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
            let px = pixel_at(&pixels, 50, 20 + y_local, W).expect("scan column inside the image");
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

    // 4. `period_px` is logical: at scale factor 2 an 8 px period covers 16
    // physical pixels, so each band is 8 physical pixels.
    {
        harness.context.compositor_mut().set_scale_factor(2.0);

        let grad_id = harness.add_gradient(pinstripe_8px(0.0));
        let mat_id = harness.add_material(grad_id);

        // Logical (8, 8) 48×64 → physical (16, 16) 96×128 inside the 240×300 target.
        let quads = [QuadInstance::new()
            .at(8.0, 8.0)
            .size(48.0, 64.0)
            .material(mat_id)];

        harness
            .context
            .render(&quads, STRIPE_TEST_CLEAR)
            .expect("frame renders");
        let pixels = harness.context.read_pixels().expect("read pixels");

        assert_pinstripe_bands(&pixels, W, 60, 16, 128, 8, true);
    }

    // 5. `period_px` at 180° (right to left) starts at the right edge instead
    // of clamping the whole box to the first stop.
    {
        harness.context.compositor_mut().set_scale_factor(1.0);
        let gradient = Gradient::linear(180.0)
            .stop(Color::srgb(0.0, 0.0, 0.0), 0.0)
            .stop(Color::srgb(1.0, 1.0, 1.0), 1.0)
            .period_px(16.0)
            .build();
        let grad_id = harness.add_gradient(gradient);
        let mat_id = harness.add_material(grad_id);

        let quads = [QuadInstance::new()
            .at(20.0, 20.0)
            .size(64.0, 40.0)
            .material(mat_id)];

        harness
            .context
            .render(&quads, STRIPE_TEST_CLEAR)
            .expect("frame renders");
        let pixels = harness.context.read_pixels().expect("read pixels");

        let lum_at = |x_local: u32| {
            let px = pixel_at(&pixels, 20 + x_local, 40, W).expect("pixel in bounds");
            pixel_luminance(px)
        };
        // Near the right edge (within the first 16 px from x_local=64): ramps black→white leftward.
        let near_right = lum_at(61);
        let mid_ramp = lum_at(55);
        assert!(
            near_right < mid_ramp && mid_ramp < 0.9,
            "180° period_px ramp must brighten leftward from the right edge: \
             near_right={near_right:.3}, mid_ramp={mid_ramp:.3}"
        );
        // Past one 16 px period from the right edge (x_local < 48): clamped to white.
        for x_local in 2..46 {
            let lum = lum_at(x_local);
            assert!(
                lum > 0.95,
                "180° period_px column {x_local} past one period should hold white, got {lum:.3}"
            );
        }
    }

    // 6. Radial `period_px` + `phase_px`: concentric 16 px logical rings on a
    // non-square box stay circular (equal horizontal and vertical radii), shift
    // outward with positive `phase_px`, and scale cleanly at 2× HiDPI.
    {
        harness.context.compositor_mut().set_scale_factor(1.0);
        let radial_rings = |phase_px: f32| {
            Gradient::radial()
                .center(0.5, 0.5)
                .stop(Color::srgb(0.0, 0.0, 0.0), 0.0)
                .stop(Color::srgb(0.0, 0.0, 0.0), 0.5)
                .stop(Color::srgb(1.0, 1.0, 1.0), 0.5)
                .stop(Color::srgb(1.0, 1.0, 1.0), 1.0)
                .repeating()
                .period_px(16.0)
                .phase_px(phase_px)
                .build()
        };
        let g0 = harness.add_gradient(radial_rings(0.0));
        let m0 = harness.add_material(g0);
        let g_shift = harness.add_gradient(radial_rings(8.0));
        let m_shift = harness.add_material(g_shift);

        // Non-square 160×96 box centered at (100, 68), and a phase-shifted twin below it.
        let quads = [
            QuadInstance::new()
                .at(20.0, 20.0)
                .size(160.0, 96.0)
                .material(m0),
            QuadInstance::new()
                .at(20.0, 140.0)
                .size(160.0, 96.0)
                .material(m_shift),
        ];
        harness
            .context
            .render(&quads, STRIPE_TEST_CLEAR)
            .expect("radial period_px renders");
        let pixels = harness.context.read_pixels().expect("read pixels");

        let lum = |x: u32, y: u32| pixel_luminance(pixel_at(&pixels, x, y, W).expect("in bounds"));
        // Center of box 1 is (100, 68): r in [0, 8) is black, [8, 16) is white, [16, 24) is black, [24, 32) is white.
        // Check BOTH horizontal (+x) and vertical (+y) axes at identical radii to verify circularity.
        for (r, expect_white) in [(4u32, false), (12, true), (20, false), (28, true)] {
            let lh = lum(100 + r, 68);
            let lv = lum(100, 68 + r);
            if expect_white {
                assert!(
                    lh > 0.9 && lv > 0.9,
                    "radial r={r} should be white: h={lh:.3} v={lv:.3}"
                );
            } else {
                assert!(
                    lh < 0.1 && lv < 0.1,
                    "radial r={r} should be black: h={lh:.3} v={lv:.3}"
                );
            }
        }

        // Phase-shifted box 2 centered at (100, 188) shifts by +8 px (half period), inverting each ring.
        for (r, expect_white) in [(4u32, true), (12, false), (20, true), (28, false)] {
            let lh = lum(100 + r, 188);
            if expect_white {
                assert!(
                    lh > 0.9,
                    "radial phase+8 r={r} should be white, got {lh:.3}"
                );
            } else {
                assert!(
                    lh < 0.1,
                    "radial phase+8 r={r} should be black, got {lh:.3}"
                );
            }
        }
    }

    // 7. Conic `period_px` + `phase_px`: on a 100×100 box, inscribed rim circumference
    // is 100π, so `period_px = 25π` yields 4 repeating quadrants (alternating 45° black/white
    // wedges), and `phase_px = 12.5π` rotates them by 45° (inverting each wedge).
    {
        harness.context.compositor_mut().set_scale_factor(1.0);
        let quarter_rim = std::f32::consts::PI * 25.0;
        let conic_wedges = |phase_px: f32| {
            Gradient::conic()
                .center(0.5, 0.5)
                .start_angle(0.0)
                .stop(Color::srgb(0.0, 0.0, 0.0), 0.0)
                .stop(Color::srgb(0.0, 0.0, 0.0), 0.5)
                .stop(Color::srgb(1.0, 1.0, 1.0), 0.5)
                .stop(Color::srgb(1.0, 1.0, 1.0), 1.0)
                .repeating()
                .period_px(quarter_rim)
                .phase_px(phase_px)
                .build()
        };
        let c0 = harness.add_gradient(conic_wedges(0.0));
        let cm0 = harness.add_material(c0);
        let c_shift = harness.add_gradient(conic_wedges(quarter_rim * 0.5));
        let cm_shift = harness.add_material(c_shift);

        let quads = [
            QuadInstance::new()
                .at(20.0, 20.0)
                .size(100.0, 100.0)
                .material(cm0),
            QuadInstance::new()
                .at(130.0, 20.0)
                .size(100.0, 100.0)
                .material(cm_shift),
        ];
        harness
            .context
            .render(&quads, STRIPE_TEST_CLEAR)
            .expect("conic period_px renders");
        let pixels = harness.context.read_pixels().expect("read pixels");

        let lum = |x: u32, y: u32| pixel_luminance(pixel_at(&pixels, x, y, W).expect("in bounds"));
        // Box 1 center (70, 70): start_angle=0° (+x ray).
        // 22.5° (+28, +12) is in first half of quadrant 0 → black;
        // 67.5° (+12, +28) is in second half of quadrant 0 → white;
        // 112.5° (-12, +28) is in first half of quadrant 1 → black;
        // 157.5° (-28, +12) is in second half of quadrant 1 → white.
        assert!(lum(70 + 28, 70 + 12) < 0.1, "conic 22.5° should be black");
        assert!(lum(70 + 12, 70 + 28) > 0.9, "conic 67.5° should be white");
        assert!(lum(70 - 12, 70 + 28) < 0.1, "conic 112.5° should be black");
        assert!(lum(70 - 28, 70 + 12) > 0.9, "conic 157.5° should be white");

        // Box 2 center (180, 70): phase +half-period inverts every wedge.
        assert!(
            lum(180 + 28, 70 + 12) > 0.9,
            "conic shifted 22.5° should be white"
        );
        assert!(
            lum(180 + 12, 70 + 28) < 0.1,
            "conic shifted 67.5° should be black"
        );
    }
}
