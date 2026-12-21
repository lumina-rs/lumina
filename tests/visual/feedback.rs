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
use lumina::compositor::{BackdropConfig, BackdropRegion, FeedbackConfig, WarpMode};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};
use lumina::{ColorScheme, SystemPreferences, TransparencyPreference};

const W: u32 = 400;
const H: u32 = 300;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

fn harness(config: FeedbackConfig) -> CompositorTestHarness {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    harness.enable_feedback(config).expect("feedback");
    harness
}

fn reset_feedback(harness: &mut CompositorTestHarness, config: FeedbackConfig) {
    harness.disable_feedback();
    harness.enable_feedback(config).expect("feedback");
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
fn transformed_marker(
    harness: &mut CompositorTestHarness,
    config: FeedbackConfig,
    cx: f32,
    cy: f32,
) -> ([u32; 4], (f32, f32)) {
    reset_feedback(
        harness,
        FeedbackConfig {
            decay: 1.0,
            ..config
        },
    );
    harness
        .render_feedback_frame(&marker(cx, cy), CLEAR)
        .expect("frame 1");
    let pixels = harness.render_feedback_frame(&[], CLEAR).expect("frame 2");
    bright_box(&pixels)
}

fn within_px(actual: f32, expected: f32) -> bool {
    (actual - expected).abs() <= 1.0
}

/// Lifecycle invariants sharing one harness: a fresh start (and re-enable)
/// draws the plain scene, decay 0 keeps nothing from earlier frames, and
/// disabling feedback returns to plain rendering with no ghost left over.
#[test]
#[ignore = "requires GPU backend"]
fn feedback_lifecycle_start_zero_decay_and_disable() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");
    let plain_scene = harness.render_simple(&scene(), CLEAR).expect("plain scene");
    let plain_marker = harness
        .render_simple(&marker(320.0, 150.0), CLEAR)
        .expect("plain marker");

    // 1. Fresh start and re-enable draw the plain scene.
    harness
        .enable_feedback(FeedbackConfig::default())
        .expect("feedback");
    let first = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("first");
    compare_renders(
        "feedback/first_frame_clean",
        &plain_scene,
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
    reset_feedback(&mut harness, FeedbackConfig::default());
    let restarted = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("restart");
    compare_renders(
        "feedback/first_frame_after_reenable",
        &plain_scene,
        &restarted,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("re-enabled first frame = plain scene");

    // 2. Decay 0 keeps nothing of earlier frames.
    reset_feedback(&mut harness, fade(0.0));
    let mut last = Vec::new();
    for frame in 0..5 {
        last = harness
            .render_feedback_frame(&marker(80.0 + 60.0 * frame as f32, 150.0), CLEAR)
            .expect("frame");
    }
    compare_renders(
        "feedback/zero_decay",
        &plain_marker,
        &last,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("decay 0 = the last frame's content alone");

    // 3. Disabling feedback returns to plain rendering, with no ghost left over.
    reset_feedback(&mut harness, FeedbackConfig::tunnel());
    for _ in 0..5 {
        harness
            .render_feedback_frame(&scene(), CLEAR)
            .expect("frame");
    }
    harness.disable_feedback();
    let after = harness
        .render_feedback_frame(&scene(), CLEAR)
        .expect("after");
    compare_renders(
        "feedback/enable_disable",
        &plain_scene,
        &after,
        W,
        H,
        Fuzz::EXACT,
    )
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

/// Zoom, rotation, and translation each transform the previous frame about
/// the frame's centre (or by a fraction of the frame's size).
#[test]
#[ignore = "requires GPU backend"]
fn feedback_affine_transforms_zoom_rotation_and_translation() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // 1. Zoom scales the previous frame about the frame's centre: above 1 it
    // grows, so things approach.
    let zoom = FeedbackConfig {
        zoom: 1.5,
        ..fade(1.0)
    };
    // 30 px square 60 px right of centre: 45 px square 90 px right.
    let ([x0, y0, x1, y1], (cx, cy)) = transformed_marker(&mut harness, zoom, 260.0, 150.0);
    assert!(
        within_px(cx, 290.0) && within_px(cy, 150.0),
        "centre ({cx}, {cy})"
    );
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    assert!(within_px(w, 45.0) && within_px(h, 45.0), "size {w}×{h}");

    // 2. Rotation turns the previous frame about the centre, counter-clockwise
    // on screen for a positive angle, and keeps its shape on a frame that is
    // not square.
    let rotation = FeedbackConfig {
        rotation: std::f32::consts::FRAC_PI_2,
        ..fade(1.0)
    };
    // 60 px right of centre turns to 60 px above it.
    let ([x0, y0, x1, y1], (cx, cy)) = transformed_marker(&mut harness, rotation, 260.0, 150.0);
    assert!(
        within_px(cx, 200.0) && within_px(cy, 90.0),
        "centre ({cx}, {cy})"
    );
    let (w, h) = ((x1 - x0) as f32, (y1 - y0) as f32);
    assert!(within_px(w, 30.0) && within_px(h, 30.0), "size {w}×{h}");

    // 3. Translation moves the previous frame by a fraction of the frame's
    // size: positive x drifts right, negative y drifts up.
    let translation = FeedbackConfig {
        translation: [0.05, -0.1],
        ..fade(1.0)
    };
    let (_, (cx, cy)) = transformed_marker(&mut harness, translation, 200.0, 150.0);
    assert!(
        within_px(cx, 220.0) && within_px(cy, 120.0),
        "centre ({cx}, {cy})"
    );
}

/// Additive feedback adds the faded previous frame to the content (unlike
/// normal feedback, which draws over it), and starts each frame from the clear
/// colour so ghosts fade by `decay` per frame.
#[test]
#[ignore = "requires GPU backend"]
fn feedback_additive_blend_and_ghost_decay() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // 1. Additive adds the previous frame; normal draws over it.
    const GREY: u8 = 128;
    let square = vec![
        QuadInstance::new()
            .at(170.0, 120.0)
            .size(60.0, 60.0)
            .color(Color::rgb(GREY, GREY, GREY)),
    ];
    let mut second_frame = |additive_blend| {
        reset_feedback(
            &mut harness,
            FeedbackConfig {
                additive_blend,
                ..fade(0.5)
            },
        );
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

    // 2. Ghosts fade by `decay` each frame in additive mode too.
    const GHOST_GREY: u8 = 200;
    const DECAY: f32 = 0.5;
    reset_feedback(
        &mut harness,
        FeedbackConfig {
            additive_blend: true,
            ..fade(DECAY)
        },
    );
    let ghost_square = [QuadInstance::new()
        .at(170.0, 120.0)
        .size(60.0, 60.0)
        .color(Color::rgb(GHOST_GREY, GHOST_GREY, GHOST_GREY))];
    let speck = [QuadInstance::new()
        .at(20.0, 20.0)
        .size(10.0, 10.0)
        .color(Color::WHITE)];
    harness
        .render_feedback_frame(&ghost_square, CLEAR)
        .expect("1");
    harness.render_feedback_frame(&speck, CLEAR).expect("2");
    let third = harness.render_feedback_frame(&speck, CLEAR).expect("3");
    let once = encode(decode(GHOST_GREY) * DECAY);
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
        .map(|(instance, [r, g, b])| {
            Quad::new()
                .at(instance.position[0], instance.position[1])
                .size(80.0, 80.0)
                .with_style(Style::new().background(Color::rgb(r, g, b)))
        })
        .collect();
    let mut harness = harness(FeedbackConfig::tunnel());
    let mut a = Vec::new();
    for _ in 0..15 {
        a = harness
            .render_feedback_frame(&scene(), CLEAR)
            .expect("instances");
    }
    reset_feedback(&mut harness, FeedbackConfig::tunnel());
    let mut b = Vec::new();
    for _ in 0..15 {
        b = harness
            .render_auto_backdrop(&quads, CLEAR, 0.0)
            .expect("quads");
    }
    compare_renders("feedback/high_level_api", &a, &b, W, H, Fuzz::EXACT)
        .expect("quad frames = instance frames");
}

/// Feedback frames blur backdrop regions over the live feedback trails with
/// zero drops, keep foreground content crisp above the glass, and still honor
/// reduced-transparency fallback when requested.
#[test]
#[ignore = "requires GPU backend"]
fn feedback_backdrop_blurs_trails_and_honors_reduced_transparency() {
    let mut harness = harness(FeedbackConfig {
        decay: 0.85,
        zoom: 1.0,
        rotation: 0.0,
        translation: [0.0, 0.0],
        warp: WarpMode::None,
        additive_blend: false,
    });

    // 1. Without reduced transparency, feedback + backdrop blur succeeds with
    // zero drops and blurs the previous frame's decayed feedback ghost!
    // Frame 1 paints a bright white vertical bar in the center (x=180..220);
    // Frame 2 removes the bar (leaving only its 0.85-decayed ghost in the
    // feedback buffer) and places a pure-blur backdrop region across x=140..260.
    // The blurred region must spread light from the ghost bar into x=165 (15 px
    // outside the bar, where an unblurred feedback frame is pure black).
    let bar = [QuadInstance::new()
        .at(180.0, 60.0)
        .size(40.0, 180.0)
        .color(Color::WHITE)];
    let pure_blur = BackdropConfig::default()
        .blur_radius(20.0)
        .vibrancy(1.0)
        .brightness(0.0)
        .noise_intensity(0.0);
    let region = BackdropRegion::new(140.0, 75.0, 120.0, 150.0, pure_blur);
    let fg_dot = [QuadInstance::new()
        .at(195.0, 145.0)
        .size(10.0, 10.0)
        .color(Color::rgb(255, 0, 0))];

    let _frame1 = harness
        .render_with_backdrop(&bar, &[region], &fg_dot, CLEAR)
        .expect("frame 1 feedback + backdrop renders with zero drops");
    let frame2 = harness
        .render_with_backdrop(&[], &[region], &fg_dot, CLEAR)
        .expect("frame 2 feedback + backdrop renders with zero drops");

    // Inside the blur region (x=165, y=150), 15 px left of the decayed bar:
    // the blur must have spread significant light from the feedback ghost.
    let blurred_halo = rgb(&frame2, 165, 150);
    assert!(
        blurred_halo[0] >= 25 && blurred_halo[1] >= 25 && blurred_halo[2] >= 25,
        "backdrop region must blur the feedback trail ghost into (165, 150), got {blurred_halo:?}"
    );
    // Outside the blur region (x=100, y=150) stays dark clear.
    let outside = rgb(&frame2, 100, 150);
    assert!(
        outside[0] <= 2 && outside[1] <= 2 && outside[2] <= 2,
        "pixel outside backdrop region should stay black, got {outside:?}"
    );
    // Foreground quad on top of the glass stays crisp red (not blurred or faded).
    let fg = rgb(&frame2, 200, 150);
    assert!(
        fg[0] >= 250 && fg[1] <= 5 && fg[2] <= 5,
        "foreground over feedback backdrop should stay crisp red, got {fg:?}"
    );

    // 2. Under reduced transparency, the region draws its solid fallback
    // between the scene and the foreground and reports nothing.
    let config = BackdropConfig::frosted_glass();
    let region = BackdropRegion::new(100.0, 75.0, 200.0, 150.0, config).with_corner_radius(16.0);
    reset_feedback(&mut harness, FeedbackConfig::default());
    harness.compositor_mut().set_preferences(SystemPreferences {
        transparency: TransparencyPreference::Reduce,
        ..SystemPreferences::default()
    });
    let frame = harness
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
    reset_feedback(&mut harness, FeedbackConfig::default());
    harness
        .compositor_mut()
        .set_preferences(SystemPreferences::default());
    let reference = harness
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
