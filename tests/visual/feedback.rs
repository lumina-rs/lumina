//! Feedback: each frame draws its content over the frame before it,
//! transformed (zoom, rotation, translation, warp) and faded by `decay`. In
//! additive mode the faded frame is added to the content instead.
//!
//! The contract is checked frame by frame: what a single transform does to a
//! known shape, how a ghost fades over many frames (against the same fade
//! computed here), and that decay 0, a disabled effect and a fresh start
//! all draw the plain scene. The warp showcases go to review.

use lumina::api::{Color, Quad, Style};
use lumina::backend::buffers::{QuadInstance, RenderLayer};
use lumina::compositor::{BackdropConfig, BackdropRegion, Dropped, FeedbackConfig, WarpMode};
use lumina::testing::{
    CompositorHarnessError, CompositorTestHarness, Fuzz, capture, compare_renders,
};
use lumina::{ColorScheme, SystemPreferences, TransparencyPreference};

const W: u32 = 400;
const H: u32 = 300;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

/// What the scene draws with no feedback at all, from a compositor that
/// never had it: on a feedback harness every render is a feedback frame.
fn plain(quads: &[QuadInstance]) -> Vec<u8> {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    harness.render_simple(quads, CLEAR).expect("plain")
}

fn harness(config: FeedbackConfig) -> CompositorTestHarness {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    harness.enable_feedback(config).expect("feedback");
    harness
}

/// No transform, no warp, normal blending: only `decay`.
fn fade(decay: f32) -> FeedbackConfig {
    FeedbackConfig {
        decay,
        zoom: 1.0,
        rotation: 0.0,
        translation: [0.0, 0.0],
        warp: WarpMode::None,
        additive_blend: false,
    }
}

/// Five squares: one per quadrant and a white one in the centre.
fn squares() -> Vec<(QuadInstance, [u8; 3])> {
    [
        ((50.0, 50.0), [255, 51, 51]),
        ((270.0, 50.0), [51, 255, 51]),
        ((50.0, 170.0), [51, 51, 255]),
        ((270.0, 170.0), [255, 255, 51]),
        ((160.0, 110.0), [255, 255, 255]),
    ]
    .map(|((x, y), [r, g, b])| {
        let quad = QuadInstance::new()
            .at(x, y)
            .size(80.0, 80.0)
            .color(Color::rgb(r, g, b));
        (quad, [r, g, b])
    })
    .to_vec()
}

fn scene() -> Vec<QuadInstance> {
    squares().into_iter().map(|(quad, _)| quad).collect()
}

/// A 30×30 white square centred on `(cx, cy)`.
fn marker(cx: f32, cy: f32) -> Vec<QuadInstance> {
    vec![
        QuadInstance::new()
            .at(cx - 15.0, cy - 15.0)
            .size(30.0, 30.0)
            .color(Color::WHITE),
    ]
}

fn rgb(pixels: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * W + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

fn near(actual: [u8; 3], expected: [u8; 3], levels: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= levels)
}

fn decode(srgb: u8) -> f32 {
    let c = f32::from(srgb) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn encode(linear: f32) -> u8 {
    let c = if linear <= 0.003_130_8 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    };
    (c.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The bounding box `[x0, y0, x1, y1]` (exclusive ends, in px) of the pixels
/// brighter than half white, and their centroid.
fn bright_box(pixels: &[u8]) -> ([u32; 4], (f32, f32)) {
    let mut bounds = [u32::MAX, u32::MAX, 0, 0];
    let (mut sx, mut sy, mut n) = (0.0, 0.0, 0.0);
    for y in 0..H {
        for x in 0..W {
            let [r, g, b] = rgb(pixels, x, y);
            if (u32::from(r) + u32::from(g) + u32::from(b)) / 3 > 128 {
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x + 1),
                    bounds[3].max(y + 1),
                ];
                sx += x as f32 + 0.5;
                sy += y as f32 + 0.5;
                n += 1.0;
            }
        }
    }
    (bounds, (sx / n, sy / n))
}

/// Renders `marker` for one frame and nothing the next, so the second frame
/// is the first transformed once, and returns the white square's box and
/// centroid in it.
fn transformed_marker(config: FeedbackConfig, cx: f32, cy: f32) -> ([u32; 4], (f32, f32)) {
    let mut harness = harness(FeedbackConfig {
        decay: 1.0,
        ..config
    });
    harness
        .render_feedback_frame(&marker(cx, cy), CLEAR)
        .expect("frame 1");
    let pixels = harness.render_feedback_frame(&[], CLEAR).expect("frame 2");
    bright_box(&pixels)
}

fn within_px(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= 1.0
}

/// The first frame after enabling shows the scene on the clear colour, with
/// no ghost of whatever the buffers held before: also after a disable and
/// re-enable that left a different scene in them.
#[test]
#[ignore = "requires GPU backend"]
fn a_fresh_start_draws_the_plain_scene() {
    let mut harness = harness(FeedbackConfig::default());
    let plain = plain(&scene());

    let first = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("first");
    compare_renders(
        "feedback/first_frame_clean",
        &plain,
        &first,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("first frame = plain scene");

    for _ in 0..4 {
        harness
            .render_feedback_frame(&marker(200.0, 150.0), CLEAR)
            .expect("frame");
    }
    harness.disable_feedback();
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("re-enable");
    let restarted = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("restart");
    compare_renders(
        "feedback/first_frame_after_reenable",
        &plain,
        &restarted,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("re-enabled first frame = plain scene");
}

/// Decay 0 keeps nothing of earlier frames.
#[test]
#[ignore = "requires GPU backend"]
fn zero_decay_keeps_nothing() {
    let mut harness = harness(fade(0.0));
    let mut last = Vec::new();
    for frame in 0..5 {
        last = harness
            .render_feedback_frame(&marker(80.0 + 60.0 * frame as f32, 150.0), CLEAR)
            .expect("frame");
    }
    let plain = plain(&marker(320.0, 150.0));
    compare_renders("feedback/zero_decay", &plain, &last, W, H, Fuzz::EXACT)
        .expect("decay 0 = the last frame's content alone");
}

/// Disabling feedback returns to plain rendering, with no ghost left over.
#[test]
#[ignore = "requires GPU backend"]
fn disabling_feedback_draws_the_plain_scene() {
    let mut harness = harness(FeedbackConfig::tunnel());
    for _ in 0..5 {
        harness
            .render_feedback_frame(&scene(), CLEAR)
            .expect("frame");
    }
    harness.disable_feedback();
    let after = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("after");
    let plain = plain(&scene());
    compare_renders("feedback/enable_disable", &plain, &after, W, H, Fuzz::EXACT)
        .expect("disabled = plain");
}

/// A particle moving 20 px a frame leaves a trail whose every ghost has
/// faded by `decay` once per frame since it was drawn: the newest is the
/// particle's own colour, and each older one is the ghost drawn a frame
/// after it, faded once more in linear light and stored in the buffer's
/// 8 bits.
#[test]
#[ignore = "requires GPU backend"]
fn a_ghost_fades_by_decay_each_frame() {
    const DECAY: f32 = 0.85;
    const FRAMES: u32 = 15;
    const PARTICLE: [u8; 3] = [255, 204, 51];
    let mut harness = harness(fade(DECAY));
    let mut pixels = Vec::new();
    for frame in 0..FRAMES {
        let particle = QuadInstance::new()
            .at(50.0 + 20.0 * frame as f32, 135.0)
            .size(30.0, 30.0)
            .color(Color::rgb(PARTICLE[0], PARTICLE[1], PARTICLE[2]))
            .corner_radii([15.0; 4]);
        pixels = harness
            .render_feedback_frame(&[particle], CLEAR)
            .expect("frame");
    }

    // Each particle's left part, 7 px from its centre, is never covered by
    // a later one (they step 20 px; the next starts 5 px further right).
    let ghost = |age: u32| rgb(&pixels, 58 + 20 * (FRAMES - 1 - age), 150);
    assert_eq!(ghost(0), PARTICLE, "the particle just drawn");
    // A ghost has been through every frame the next younger one has, and one
    // more, so it is that ghost's stored colour faded once. The fade is
    // predicted from the stored byte, not from the particle's colour through
    // every frame since: a GPU reads a byte back to within half a level
    // (`common::filter::srgb_read_error`), not exactly, and a prediction
    // carried through fourteen reads would let those add up. lavapipe, which
    // decodes with a fitted cubic, is 4 levels under the exact chain by the
    // fifth ghost back. Half a level read is a little under half a level
    // stored at this decay, and storing rounds once more: a level.
    for age in 1..FRAMES {
        let younger = ghost(age - 1);
        let expected = younger.map(|channel| encode(decode(channel) * DECAY));
        let actual = ghost(age);
        assert!(
            near(actual, expected, 1),
            "the ghost drawn {age} frames ago is {actual:?}, where the one drawn a frame \
             later, {younger:?}, fades to {expected:?}"
        );
    }
    capture("feedback/trails", &pixels, W, H).expect("capture");
}

/// Zoom scales the previous frame about the frame's centre: above 1 it
/// grows, so things approach.
#[test]
#[ignore = "requires GPU backend"]
fn zoom_scales_the_previous_frame_about_the_centre() {
    let config = FeedbackConfig {
        zoom: 1.5,
        ..fade(1.0)
    };
    // 30 px square 60 px right of centre: 45 px square 90 px right.
    let ([x0, y0, x1, y1], (cx, cy)) = transformed_marker(config, 260.0, 150.0);
    assert!(
        within_px(cx, 290.0) && within_px(cy, 150.0),
        "centre ({cx}, {cy})"
    );
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    assert!(within_px(w, 45.0) && within_px(h, 45.0), "size {w}×{h}");
}

/// Rotation turns the previous frame about the centre, counter-clockwise
/// on screen for a positive angle, and keeps its shape on a frame that is
/// not square.
#[test]
#[ignore = "requires GPU backend"]
fn rotation_turns_the_previous_frame_counter_clockwise() {
    let config = FeedbackConfig {
        rotation: std::f32::consts::FRAC_PI_2,
        ..fade(1.0)
    };
    // 60 px right of centre turns to 60 px above it.
    let ([x0, y0, x1, y1], (cx, cy)) = transformed_marker(config, 260.0, 150.0);
    assert!(
        within_px(cx, 200.0) && within_px(cy, 90.0),
        "centre ({cx}, {cy})"
    );
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    assert!(within_px(w, 30.0) && within_px(h, 30.0), "size {w}×{h}");
}

/// Translation moves the previous frame by a fraction of the frame's size:
/// positive x drifts right, negative y drifts up.
#[test]
#[ignore = "requires GPU backend"]
fn translation_drifts_the_previous_frame() {
    let config = FeedbackConfig {
        translation: [0.05, -0.1],
        ..fade(1.0)
    };
    let (_, (cx, cy)) = transformed_marker(config, 200.0, 150.0);
    assert!(
        within_px(cx, 220.0) && within_px(cy, 120.0),
        "centre ({cx}, {cy})"
    );
}

/// Additive feedback adds the faded previous frame to the content, so a
/// square drawn where its own ghost lies comes out brighter than either,
/// where normal feedback draws the square over its ghost.
#[test]
#[ignore = "requires GPU backend"]
fn additive_feedback_adds_the_previous_frame() {
    const GREY: u8 = 128;
    let square = vec![
        QuadInstance::new()
            .at(170.0, 120.0)
            .size(60.0, 60.0)
            .color(Color::rgb(GREY, GREY, GREY)),
    ];
    let second_frame = |additive_blend| {
        let mut harness = harness(FeedbackConfig {
            additive_blend,
            ..fade(0.5)
        });
        harness.render_feedback_frame(&square, CLEAR).expect("1");
        harness.render_feedback_frame(&square, CLEAR).expect("2")
    };
    let sum = encode(decode(GREY) * 1.5);
    let added = rgb(&second_frame(true), 200, 150);
    assert!(
        near(added, [sum; 3], 1),
        "additive: {added:?}, expected {sum}"
    );
    let over = rgb(&second_frame(false), 200, 150);
    assert!(near(over, [GREY; 3], 0), "normal: {over:?}");
}

/// A frame starts from the clear colour in additive mode too: a square
/// drawn once fades by `decay` a frame, rather than adding to what the
/// buffer held two frames before. Later frames draw a speck elsewhere, so
/// they have content of their own to start from.
#[test]
#[ignore = "requires GPU backend"]
fn additive_ghosts_fade_each_frame() {
    const GREY: u8 = 200;
    const DECAY: f32 = 0.5;
    let mut harness = harness(FeedbackConfig {
        additive_blend: true,
        ..fade(DECAY)
    });
    let square = [QuadInstance::new()
        .at(170.0, 120.0)
        .size(60.0, 60.0)
        .color(Color::rgb(GREY, GREY, GREY))];
    let speck = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(10.0, 10.0)
        .color(Color::WHITE)];
    harness.render_feedback_frame(&square, CLEAR).expect("1");
    harness.render_feedback_frame(&speck, CLEAR).expect("2");
    let third = harness.render_feedback_frame(&speck, CLEAR).expect("3");
    let once = encode(decode(GREY) * DECAY);
    let twice = encode(decode(once) * DECAY);
    let actual = rgb(&third, 200, 150);
    assert!(near(actual, [twice; 3], 1), "{actual:?}, expected {twice}");
}

/// The Quad API and hand-built instances reach the same feedback frames.
#[test]
#[ignore = "requires GPU backend"]
fn quads_and_instances_feed_back_alike() {
    let quads: Vec<Quad> = squares()
        .into_iter()
        .map(|(instance, [r, g, b])| Quad {
            position: [instance.position[0], instance.position[1], 0.0],
            size: [80.0, 80.0],
            style: Style::new().background(Color::rgb(r, g, b)),
            ..Quad::new()
        })
        .collect();
    let mut by_instance = harness(FeedbackConfig::tunnel());
    let mut by_quad = harness(FeedbackConfig::tunnel());
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for _ in 0..15 {
        a = by_instance
            .render_feedback_frame(&scene(), CLEAR)
            .expect("instances");
        b = by_quad
            .render_auto_backdrop(&quads, CLEAR, 0.0)
            .expect("quads");
    }
    compare_renders("feedback/high_level_api", &a, &b, W, H, Fuzz::EXACT)
        .expect("quad frames = instance frames");
}

/// Feedback frames draw no backdrop blur, and say so: the frame reports
/// the regions it left out instead of dropping them silently.
#[test]
#[ignore = "requires GPU backend"]
fn feedback_reports_the_backdrop_it_cannot_draw() {
    let mut harness = harness(FeedbackConfig::default());
    let region = BackdropRegion::new(100.0, 75.0, 200.0, 150.0, BackdropConfig::frosted_glass());
    let refused = harness.render_with_backdrop(&scene(), &[region], &[], CLEAR);
    match refused {
        Err(CompositorHarnessError::ContentDropped(report)) => {
            assert_eq!(report.dropped(Dropped::FeedbackBackdrop), 1, "{report}");
        }
        Ok(_) => panic!("the frame left the region out without reporting it"),
        Err(other) => panic!("{other}"),
    }
}

/// Under the user's reduced-transparency preference a region needs no blur,
/// so a feedback frame draws its solid fallback, between the scene and the
/// foreground as the backdrop path does, and reports nothing.
#[test]
#[ignore = "requires GPU backend"]
fn under_reduced_transparency_a_feedback_frame_draws_the_fallback() {
    let config = BackdropConfig::frosted_glass();
    let region = BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(16.0);
    let mut by_region = harness(FeedbackConfig::default());
    by_region
        .compositor_mut()
        .set_preferences(SystemPreferences {
            transparency: TransparencyPreference::Reduce,
            ..SystemPreferences::default()
        });
    let frame = by_region
        .render_with_backdrop(&scene(), &[region], &[], CLEAR)
        .expect("nothing is dropped under the preference");

    let (x, y, width, height) = region.bounds();
    let mut quads = scene();
    quads.push(
        QuadInstance::new()
            .at(x, y)
            .size(width, height)
            .color(config.solid_fallback(ColorScheme::Light))
            .corner_radii(region.corner_radii)
            .layer(RenderLayer::Foreground),
    );
    let reference = harness(FeedbackConfig::default())
        .render_feedback_frame(&quads, CLEAR)
        .expect("reference");
    compare_renders(
        "feedback/reduced_transparency_fallback",
        &reference,
        &frame,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("the region draws as its plain fallback quad");
}

/// The showcase transforms, many frames deep, go to review. Each frame still
/// draws the current scene on top of its ghosts.
#[test]
#[ignore = "requires GPU backend"]
fn showcase_frames_draw_the_scene_over_its_ghosts() {
    let showcases = [
        (
            "zoom",
            10,
            FeedbackConfig {
                decay: 0.95,
                zoom: 1.05,
                ..fade(0.95)
            },
        ),
        (
            "rotation",
            15,
            FeedbackConfig {
                rotation: 0.05,
                ..fade(0.95)
            },
        ),
        (
            "tunnel",
            20,
            FeedbackConfig {
                zoom: 1.03,
                rotation: 0.02,
                ..fade(0.92)
            },
        ),
        (
            "swirl",
            15,
            FeedbackConfig {
                warp: WarpMode::Swirl {
                    strength: 0.3,
                    center: [0.5, 0.5],
                },
                ..fade(0.92)
            },
        ),
        (
            "wave",
            15,
            FeedbackConfig {
                warp: WarpMode::Wave {
                    amplitude: 0.02,
                    frequency: 8.0,
                    phase: 0.0,
                },
                ..fade(0.92)
            },
        ),
        (
            "radial",
            15,
            FeedbackConfig {
                warp: WarpMode::Radial { strength: 0.2 },
                ..fade(0.92)
            },
        ),
        (
            "additive",
            12,
            FeedbackConfig {
                zoom: 1.02,
                rotation: 0.01,
                additive_blend: true,
                ..fade(0.7)
            },
        ),
    ];
    for (name, frames, config) in showcases {
        let mut harness = harness(config);
        let mut pixels = Vec::new();
        for _ in 0..frames {
            pixels = harness
                .render_feedback_frame(&scene(), CLEAR)
                .expect("frame");
        }
        for (quad, colour) in squares() {
            // A few pixels inside each square's edge.
            let (x, y) = (quad.position[0] as u32 + 4, quad.position[1] as u32 + 4);
            let actual = rgb(&pixels, x, y);
            let shows = if config.additive_blend {
                actual
                    .iter()
                    .zip(colour)
                    .all(|(a, c)| u16::from(*a) + 1 >= u16::from(c))
            } else {
                near(actual, colour, 1)
            };
            assert!(
                shows,
                "{name}: square at ({x}, {y}) reads {actual:?}, drew {colour:?}"
            );
        }
        capture(&format!("feedback/{name}"), &pixels, W, H).expect("capture");
    }
}
