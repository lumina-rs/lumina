//! Animations, frame by frame: springs, keyframes, interaction transitions,
//! continuous animations, size transitions, presence and shared elements.
//!
//! Each frame is checked where the motion should have put it (an edge, a
//! colour, a laid-out size), or against a still scene that bakes in the
//! style the animation should have produced at that moment, rendered in the
//! same run. The maths the frames sample is unit-tested beside it in
//! `lumina::math`; these tests check that it reaches the pixels. Every frame
//! goes to review.
//!
//! ```bash
//! cargo test --features testing --test visual animations -- --ignored
//! ```

use std::f32::consts::TAU;
use std::time::Duration;

use glam::Vec2;
use lumina::Radius;
use lumina::api::{
    Color, ContinuousAnimation, Quad, Style, StyleOverride, Transition, View, srgb_u8_to_linear,
};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, TextMeasurer, ViewTree};
use lumina::math::Spring;
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};

/// Frames rendered per animation.
const FRAME_COUNT: usize = 10;

/// Frame rate of the simulated clock. Low, so each frame moves visibly.
const FPS: f32 = 20.0;

/// The sRGB byte an sRGB target stores for the linear value `linear`.
fn srgb8(linear: f32) -> u8 {
    (0..=u8::MAX)
        .min_by(|&a, &b| {
            let off = |v: u8| (srgb_u8_to_linear(v) - linear).abs();
            off(a).total_cmp(&off(b))
        })
        .unwrap_or(u8::MAX)
}

/// The sRGB bytes an sRGB target stores for the opaque `color`.
fn encode(color: Color) -> [u8; 3] {
    [
        srgb8(color.linear_r()),
        srgb8(color.linear_g()),
        srgb8(color.linear_b()),
    ]
}

/// The sRGB bytes of `color` at `alpha` over the opaque `ground`, blended in
/// linear light as an sRGB target blends.
fn over(color: Color, alpha: f32, ground: Color) -> [u8; 3] {
    encode(Color::linear(
        color.linear_r() * alpha + ground.linear_r() * (1.0 - alpha),
        color.linear_g() * alpha + ground.linear_g() * (1.0 - alpha),
        color.linear_b() * alpha + ground.linear_b() * (1.0 - alpha),
        1.0,
    ))
}

/// The RGB bytes of the pixel at `(x, y)` of a row-major RGBA8 frame.
fn rgb(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * width + x) * 4) as usize;
    [pixels[i], pixels[i + 1], pixels[i + 2]]
}

/// Whether every channel of `actual` is within `levels` of `expected`.
fn near(actual: [u8; 3], expected: [u8; 3], levels: u8) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= levels)
}

/// How much of a pixel a flat `shape` covers over a flat `ground`, read in
/// linear light from the channel where the two differ most.
fn coverage(pixel: [u8; 3], ground: [u8; 3], shape: [u8; 3]) -> f32 {
    let lin = |v: u8| srgb_u8_to_linear(v);
    let channel = (0..3)
        .max_by(|&a, &b| {
            let span = |c: usize| (lin(shape[c]) - lin(ground[c])).abs();
            span(a).total_cmp(&span(b))
        })
        .unwrap_or(0);
    (lin(pixel[channel]) - lin(ground[channel])) / (lin(shape[channel]) - lin(ground[channel]))
}

/// A `width × height` stage in a pale grey, its one child centred.
fn on_stage(width: u32, height: u32, child: View) -> ViewTree {
    let stage = View::new()
        .style(
            Style::new()
                .width(width as f32)
                .height(height as f32)
                .background(stage_grey())
                .center(),
        )
        .child(child);
    let mut tree = ViewTree::new(stage).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    tree
}

fn stage_grey() -> Color {
    Color::srgb(0.95, 0.95, 0.97)
}

/// Clear colour of the stage-backed scenes; the stage covers it.
const STAGE_CLEAR: wgpu::Color = wgpu::Color::WHITE;

/// What `tree` draws with no interaction state: its own styles, at rest.
fn still_quads(tree: &ViewTree) -> Vec<Quad> {
    tree.generate_animated_quads(&InteractionContext::new())
}

// ============================================================================
// Hover & Continuous Animations (shared 200×200 harness)
// ============================================================================

/// A 140×44 button of `background` on a 200×200 stage, turning `hover` on
/// hover along `Transition::SMOOTH`.
fn hover_button(background: Color, hover: Option<Color>) -> ViewTree {
    let button = View::new().key("btn").style(
        Style::new()
            .width(140.0)
            .height(44.0)
            .background(background)
            .corner_radius(Radius::Px(10.0)),
    );
    let button = match hover {
        Some(hover) => button
            .hover_style(StyleOverride::new().background(hover))
            .transition(Transition::SMOOTH),
        None => button,
    };
    on_stage(200, 200, button)
}

/// An 80×80 square with one rounded corner, the bottom-left.
fn square(corners: [f32; 4]) -> View {
    View::new().style(
        Style::new()
            .size(80.0, 80.0)
            .background(Color::rgb(51, 128, 255))
            .corner_radii(corners.map(Radius::Px)),
    )
}

/// Corner radii `[top-left, top-right, bottom-right, bottom-left]`.
const SQUARE_CORNERS: [f32; 4] = [4.0, 4.0, 4.0, 30.0];

/// How far a square turned a whole number of quarter turns may differ from
/// the same square drawn unturned with its corners moved round.
const QUARTER_TURN: Fuzz = Fuzz {
    max_difference: 1,
    max_pixels: 74,
};

/// A 40 px dot pulsing its opacity between 0.2 and 1 twice a second.
fn pulsing_dot() -> View {
    View::new().style(
        Style::new()
            .size(40.0, 40.0)
            .background(Color::rgb(51, 204, 77))
            .corner_radius(Radius::Px(20.0)),
    )
}

/// Hover spring transition, continuous rotation, and continuous pulse share
/// one 200×200 harness, ticking CPU state every frame and rendering key
/// timestamps.
#[test]
#[ignore = "requires GPU backend"]
fn hover_and_continuous_animations() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200)).expect("harness");
    let dt = 1.0 / FPS;

    // 1. Hovering springs the button from its colour to its hover colour.
    {
        const HOVER_KEY_FRAMES: [usize; 4] = [0, 2, 5, 9];
        let base = Color::srgb(0.2, 0.4, 0.8);
        let hover = Color::srgb(0.4, 0.6, 1.0);
        let tree = hover_button(base, Some(hover));

        let mut ctx = InteractionContext::new();
        ctx.init_animations_from_tree(&tree, Transition::SMOOTH);
        ctx.set_hovered(Some("btn"));

        let mut reached = 0.0;
        let mut last = Vec::new();
        for frame in 0..FRAME_COUNT {
            ctx.update_animations(dt);
            let progress = ctx
                .get_animation("btn")
                .expect("the button has animation state")
                .hover()
                .position();
            assert!(
                progress >= reached && progress <= 1.0,
                "frame {frame}: hover progress {progress} after {reached}"
            );
            reached = progress;

            if !HOVER_KEY_FRAMES.contains(&frame) {
                continue;
            }
            let name = format!("animations/hover_transition_{frame:02}");
            let hovered = harness
                .render_quads(&tree.generate_animated_quads(&ctx), STAGE_CLEAR)
                .expect("render");
            let painted = harness
                .render_quads(
                    &still_quads(&hover_button(base.lerp(hover, progress), None)),
                    STAGE_CLEAR,
                )
                .expect("render");
            compare_renders(&name, &painted, &hovered, 200, 200, Fuzz::EXACT)
                .expect("the hovered button is painted in the colour its spring reached");
            capture(&name, &hovered, 200, 200).expect("capture");
            last = hovered;
        }
        let centre = rgb(&last, 200, 100, 100);
        assert!(
            near(centre, encode(hover), 1),
            "the button arrives at its hover colour: {centre:?} at progress {reached}"
        );
    }

    // 2. `ContinuousAnimation::Rotate(1.0)` turns the square a full turn a
    // second, clockwise (frames 4 and 9 land on whole quarter turns).
    {
        const ROTATE_KEY_FRAMES: [usize; 5] = [0, 2, 4, 7, 9];
        let turning = on_stage(
            200,
            200,
            square(SQUARE_CORNERS).animate(ContinuousAnimation::Rotate(1.0)),
        );
        let mut ctx = InteractionContext::new();

        for frame in ROTATE_KEY_FRAMES {
            let time = f64::from((frame + 1) as f32 * dt);
            ctx.set_time(time);
            let name = format!("animations/continuous_rotate_{frame:02}");
            let turned = harness
                .render_quads(&turning.generate_animated_quads(&ctx), STAGE_CLEAR)
                .expect("render");

            let turns = time.fract() as f32;
            let still = on_stage(
                200,
                200,
                square(SQUARE_CORNERS).with_style(|s| s.rotate(TAU * turns)),
            );
            let at_angle = harness
                .render_quads(&still_quads(&still), STAGE_CLEAR)
                .expect("render");
            compare_renders(&name, &at_angle, &turned, 200, 200, Fuzz::EXACT)
                .expect("the animation turns the square to the clock's angle");

            let quarter_turns = turns * 4.0;
            if quarter_turns.fract() == 0.0 {
                let mut corners = SQUARE_CORNERS;
                corners.rotate_right(quarter_turns as usize);
                let moved = harness
                    .render_quads(
                        &still_quads(&on_stage(200, 200, square(corners))),
                        STAGE_CLEAR,
                    )
                    .expect("render");
                compare_renders(
                    &format!("{name}_corners"),
                    &moved,
                    &turned,
                    200,
                    200,
                    QUARTER_TURN,
                )
                .expect("a whole number of quarter turns moves the corners round");
            }
            capture(&name, &turned, 200, 200).expect("capture");
        }
    }

    // 3. `ContinuousAnimation::Pulse` fades the dot along a sine.
    {
        const PULSE_KEY_FRAMES: [usize; 5] = [0, 2, 4, 7, 9];
        let (frequency, min, max) = (2.0, 0.2, 1.0);
        let pulsing = on_stage(
            200,
            200,
            pulsing_dot().animate(ContinuousAnimation::Pulse {
                frequency,
                min,
                max,
            }),
        );
        let mut ctx = InteractionContext::new();

        for frame in PULSE_KEY_FRAMES {
            let time = f64::from((frame + 1) as f32 * dt);
            ctx.set_time(time);
            let name = format!("animations/continuous_pulse_{frame:02}");
            let pulsed = harness
                .render_quads(&pulsing.generate_animated_quads(&ctx), STAGE_CLEAR)
                .expect("render");

            let phase = TAU * (f64::from(frequency) * time).fract() as f32;
            let opacity = min + (max - min) * (phase.sin() * 0.5 + 0.5);
            let still = on_stage(200, 200, pulsing_dot().with_style(|s| s.opacity(opacity)));
            let at_opacity = harness
                .render_quads(&still_quads(&still), STAGE_CLEAR)
                .expect("render");
            compare_renders(&name, &at_opacity, &pulsed, 200, 200, Fuzz::EXACT)
                .expect("the animation fades the dot to the clock's opacity");

            let centre = rgb(&pulsed, 200, 100, 100);
            let expected = over(Color::rgb(51, 204, 77), opacity, stage_grey());
            assert!(
                near(centre, expected, 1),
                "frame {frame}: the dot is {centre:?} at opacity {opacity}, expected {expected:?}"
            );
            capture(&name, &pulsed, 200, 200).expect("capture");
        }
    }
}

// ============================================================================
// Size transition (animate_size)
// ============================================================================

/// A 260px track whose fill is `width` of it wide, springing to a new width
/// on `Transition::SMOOTH` when `animated`.
fn size_transition_track(width: Style, animated: bool) -> View {
    let fill = View::new().key("fill").style(
        width
            .height_percent(100.0)
            .background(Color::srgb(0.2, 0.6, 1.0))
            .corner_radius(Radius::Px(4.0)),
    );
    let fill = if animated {
        fill.size_transition(Transition::SMOOTH)
    } else {
        fill
    };

    let track = View::new()
        .style(
            Style::new()
                .width(260.0)
                .height(12.0)
                .background(Color::rgb(230, 230, 230))
                .corner_radius(Radius::Px(4.0)),
        )
        .child(fill);

    View::new()
        .style(
            Style::new()
                .width(300.0)
                .height(60.0)
                .background(Color::WHITE)
                .center(),
        )
        .child(track)
}

/// Dummy measurer for text-free size-transition trees so the context needs no
/// text pipeline or font database.
struct NoTextMeasurer;

impl TextMeasurer for NoTextMeasurer {
    fn measure_text(
        &mut self,
        _text: &str,
        _font_size: f32,
        _line_height: f32,
        _max_width: Option<f32>,
        _font_weight: Option<u16>,
        _font_family: Option<&str>,
    ) -> (f32, f32) {
        (0.0, 0.0)
    }
}

/// A fill whose width goes from 20% of its track to 80% springs there,
/// laid out each frame as the app runner lays it out: the laid-out width
/// follows `Transition::SMOOTH`'s spring from 52 px to 208 px, and key frames
/// equal the track drawn with its fill at that width and no transition.
#[test]
#[ignore = "requires GPU backend"]
fn size_transition_springs_the_fill_width() {
    const KEY_FRAMES: [usize; 4] = [0, 2, 5, 9];
    let config = HeadlessConfig::new(300, 60);
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("context");
    let dt = 1.0 / FPS;

    let mut tree = ViewTree::new(size_transition_track(
        Style::new().width_percent(20.0),
        true,
    ))
    .expect("tree");
    ctx.interaction_state_mut()
        .layout_frame(&mut tree, 300.0, 60.0, dt, &mut NoTextMeasurer)
        .expect("layout");
    tree.set_root(size_transition_track(
        Style::new().width_percent(80.0),
        true,
    ))
    .expect("set_root");

    // 20% and 80% of the 260 px track, 12 px tall.
    let mut spring = Spring::new(Vec2::new(52.0, 12.0)).configure(Transition::SMOOTH);
    spring.set_target(Vec2::new(208.0, 12.0));
    let fill = tree.find_view_by_key("fill").expect("fill");

    for frame in 0..FRAME_COUNT {
        ctx.interaction_state_mut()
            .layout_frame(&mut tree, 300.0, 60.0, dt, &mut NoTextMeasurer)
            .expect("layout");
        spring.update(dt);
        // Layout rounds the fill's edges to whole pixels; the track starts
        // on one.
        let width = tree.get_bounds(fill).expect("fill bounds").width;
        assert_eq!(
            width,
            spring.position().x.round(),
            "frame {frame}: the fill is {width} px wide, the spring at {}",
            spring.position().x
        );

        if !KEY_FRAMES.contains(&frame) {
            continue;
        }
        let name = format!("animations/size_transition_width_{frame:02}");
        let animated = ctx
            .frame(wgpu::Color::WHITE)
            .animated_view_tree(&tree)
            .render()
            .expect("render");
        let mut still =
            ViewTree::new(size_transition_track(Style::new().width(width), false)).expect("tree");
        still.compute_layout(300.0, 60.0).expect("layout");
        let at_width = ctx
            .frame(wgpu::Color::WHITE)
            .animated_view_tree(&still)
            .render()
            .expect("render");
        compare_renders(&name, &at_width, &animated, 300, 60, Fuzz::EXACT)
            .expect("the fill is drawn at its laid-out width");
        capture(&name, &animated, 300, 60).expect("capture");
    }
    assert_eq!(
        tree.get_bounds(fill).expect("fill bounds").width,
        208.0,
        "the fill settles at 80%"
    );
}

#[path = "animations/presence.rs"]
mod presence;

#[path = "animations/shared_element.rs"]
mod shared_element;
