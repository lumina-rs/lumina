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
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::{KeyframeAnimation, RepeatMode, Spring, Spring1D, TimingFunction};
use lumina::testing::{CompositorTestHarness, Fuzz, capture, compare_renders};

/// Frames rendered per animation.
const FRAME_COUNT: usize = 10;

/// Frame rate of the simulated clock. Low, so each frame moves visibly.
const FPS: f32 = 20.0;

/// How closely an edge measured from its anti-aliased pixels lands on the
/// geometry: 8-bit pixels resolve each edge pixel's coverage to about a
/// hundredth of a pixel.
const EDGE_PRECISION: f32 = 0.02;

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
    [srgb8(color.r), srgb8(color.g), srgb8(color.b)]
}

/// The sRGB bytes of `color` at `alpha` over the opaque `ground`, blended in
/// linear light as an sRGB target blends.
fn over(color: Color, alpha: f32, ground: Color) -> [u8; 3] {
    encode(Color::linear(
        color.r * alpha + ground.r * (1.0 - alpha),
        color.g * alpha + ground.g * (1.0 - alpha),
        color.b * alpha + ground.b * (1.0 - alpha),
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

/// Where a shape's left edge crosses row `y`, to a fraction of a pixel: the
/// length of the row before `inside_x`, a column inside the shape, that the
/// shape leaves uncovered. Exact for any anti-aliasing ramp symmetric about
/// the edge.
fn left_edge(
    pixels: &[u8],
    width: u32,
    y: u32,
    inside_x: u32,
    ground: [u8; 3],
    shape: [u8; 3],
) -> f32 {
    (0..inside_x)
        .map(|x| 1.0 - coverage(rgb(pixels, width, x, y), ground, shape))
        .sum()
}

/// [`left_edge`] down column `x`: where a shape's top edge crosses it.
fn top_edge(
    pixels: &[u8],
    width: u32,
    x: u32,
    inside_y: u32,
    ground: [u8; 3],
    shape: [u8; 3],
) -> f32 {
    (0..inside_y)
        .map(|y| 1.0 - coverage(rgb(pixels, width, x, y), ground, shape))
        .sum()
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
// Springs
// ============================================================================
//
// The spring's motion itself (critical damping never overshoots, an
// under-damped spring rings, a retarget keeps the velocity) is unit-tested in
// `lumina::math::spring`. These draw a quad wherever the spring is.

const SPRING_W: u32 = 400;
const SPRING_H: u32 = 100;

/// Ticks `spring` once a frame and draws a 50×50 quad with corner radius
/// `radius` at its position, checking that the quad's left edge lands on it.
/// `retarget` aims the spring at a new target before the given frame's tick.
fn quad_follows_spring(
    name: &str,
    mut spring: Spring1D,
    retarget: Option<(usize, f32)>,
    color: Color,
    radius: f32,
) {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(SPRING_W, SPRING_H)).expect("harness");
    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
        if let Some((at, target)) = retarget
            && frame == at
        {
            spring.set_target(target);
        }
        spring.update(dt);
        let x = spring.position();

        let quad = Quad::new()
            .at(x, 25.0)
            .size(50.0, 50.0)
            .color(color)
            .corner_radii([radius; 4]);
        let pixels = harness
            .render_quads(&[quad], wgpu::Color::WHITE)
            .expect("render");

        // Row 50 crosses the quad's straight sides, clear of its corners.
        let edge = left_edge(
            &pixels,
            SPRING_W,
            50,
            (x + 25.0) as u32,
            [255; 3],
            encode(color),
        );
        assert!(
            (edge - x).abs() < EDGE_PRECISION,
            "{name} frame {frame}: the quad's left edge is at {edge}, the spring at {x}"
        );
        capture(
            &format!("animations/{name}_{frame:02}"),
            &pixels,
            SPRING_W,
            SPRING_H,
        )
        .expect("capture");
    }
}

/// A critically damped spring carries the quad from x 20 toward 250.
#[test]
#[ignore = "requires GPU backend"]
fn quad_follows_a_critically_damped_spring() {
    let mut spring =
        Spring1D::new(20.0).configure(Transition::spring(Duration::from_millis(470), 0.0));
    spring.set_target(250.0);
    quad_follows_spring(
        "spring_position",
        spring,
        None,
        Color::srgb(0.2, 0.6, 1.0),
        10.0,
    );
}

/// An under-damped spring carries the circle past its target at 200 and back.
#[test]
#[ignore = "requires GPU backend"]
fn quad_follows_an_under_damped_spring() {
    let mut spring =
        Spring1D::new(20.0).configure(Transition::spring(Duration::from_millis(440), 0.5));
    spring.set_target(200.0);
    quad_follows_spring(
        "spring_bouncy",
        spring,
        None,
        Color::srgb(1.0, 0.4, 0.2),
        25.0,
    );
}

/// A spring heading for 350 is turned back to 50 at frame 5, mid-flight.
#[test]
#[ignore = "requires GPU backend"]
fn quad_follows_a_retargeted_spring() {
    let mut spring =
        Spring1D::new(50.0).configure(Transition::spring(Duration::from_millis(470), 0.0));
    spring.set_target(350.0);
    quad_follows_spring(
        "spring_interrupt",
        spring,
        Some((5, 50.0)),
        Color::rgb(77, 204, 102),
        8.0,
    );
}

// ============================================================================
// Hover transition (ViewTree + InteractionContext)
// ============================================================================

/// A 140×44 button of `background` on a 200×80 stage, turning `hover` on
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
    on_stage(200, 80, button)
}

/// Hovering springs the button from its colour to its hover colour: each
/// frame equals the button painted, with no hover involved, in the colour
/// the hover spring has reached, and the spring arrives.
#[test]
#[ignore = "requires GPU backend"]
fn hover_springs_the_button_to_its_hover_colour() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 80)).expect("harness");
    let base = Color::srgb(0.2, 0.4, 0.8);
    let hover = Color::srgb(0.4, 0.6, 1.0);
    let tree = hover_button(base, Some(hover));

    // The interaction state the frame loop keeps for the tree.
    let mut ctx = InteractionContext::new();
    ctx.init_animations_from_tree(&tree, Transition::SMOOTH);
    ctx.set_hovered(Some("btn"));

    let dt = 1.0 / FPS;
    let mut reached = 0.0;
    let mut last = Vec::new();
    for frame in 0..FRAME_COUNT {
        ctx.update_animations(dt);
        let progress = ctx
            .get_animation("btn")
            .expect("the button has animation state")
            .hover
            .position();
        assert!(
            progress >= reached && progress <= 1.0,
            "frame {frame}: hover progress {progress} after {reached}"
        );
        reached = progress;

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
        compare_renders(&name, &painted, &hovered, 200, 80, Fuzz::EXACT)
            .expect("the hovered button is painted in the colour its spring reached");
        capture(&name, &hovered, 200, 80).expect("capture");
        last = hovered;
    }
    let centre = rgb(&last, 200, 100, 40);
    assert!(
        near(centre, encode(hover), 1),
        "the button arrives at its hover colour: {centre:?} at progress {reached}"
    );
}

// ============================================================================
// Keyframes
// ============================================================================
//
// Segment lookup, easing and ping-pong are unit-tested in
// `lumina::math::keyframe`; these draw the value each frame.

/// A 150×150 quad changes colour red → green → blue over half a second,
/// eased in and out per segment: each frame's quad is the animation's colour,
/// inside its rounded corners.
#[test]
#[ignore = "requires GPU backend"]
fn keyframes_colour_the_quad() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200)).expect("harness");
    let (red, green, blue) = (
        Color::srgb(1.0, 0.2, 0.2),
        Color::rgb(51, 230, 77),
        Color::srgb(0.2, 0.4, 1.0),
    );
    // Ten frames at 20 fps cover the whole half second, both segments.
    let mut anim = KeyframeAnimation::new(0.5)
        .keyframe(0.0, red)
        .keyframe(0.5, green)
        .keyframe(1.0, blue)
        .timing(TimingFunction::EaseInOut);

    let dt = 1.0 / FPS;
    let mut colours = Vec::new();
    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let colour = anim.value().expect("the animation has keyframes");
        colours.push(colour);

        let quad = Quad::new()
            .at(25.0, 25.0)
            .size(150.0, 150.0)
            .color(colour)
            .corner_radii([20.0; 4]);
        let pixels = harness
            .render_quads(&[quad], wgpu::Color::WHITE)
            .expect("render");

        let centre = rgb(&pixels, 200, 100, 100);
        assert!(
            near(centre, encode(colour), 1),
            "frame {frame}: the quad is {centre:?}, the animation {:?}",
            encode(colour)
        );
        // The corner pixel of the quad's box lies outside its 20 px rounding.
        assert_eq!(rgb(&pixels, 200, 26, 26), [255; 3], "frame {frame}: corner");
        capture(
            &format!("animations/keyframe_color_{frame:02}"),
            &pixels,
            200,
            200,
        )
        .expect("capture");
    }
    assert_eq!(colours[4], green, "the middle keyframe is reached");
    assert_eq!(colours[9], blue, "the last keyframe is reached");
}

/// A circle eases down 200 px and, ping-ponging, back up: a quarter second
/// each way, so the ten frames hold one round trip. Each frame's circle top
/// is the animation's value.
#[test]
#[ignore = "requires GPU backend"]
fn ping_pong_keyframes_carry_the_circle_down_and_back() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(100, 300)).expect("harness");
    let color = Color::rgb(204, 77, 179);
    let mut anim = KeyframeAnimation::new(0.25)
        .keyframe(0.0, 20.0_f32)
        .keyframe(1.0, 220.0)
        .timing(TimingFunction::EaseInOut)
        .repeat(RepeatMode::PingPong);

    let dt = 1.0 / FPS;
    let mut tops = Vec::new();
    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let y = anim.value().expect("the animation has keyframes");
        tops.push(y);

        let quad = Quad::new()
            .at(25.0, y)
            .size(50.0, 50.0)
            .color(color)
            .corner_radii([25.0; 4]);
        let pixels = harness
            .render_quads(&[quad], wgpu::Color::WHITE)
            .expect("render");

        // Column 50 runs through the circle's centre, so it meets the circle
        // at its top.
        let edge = top_edge(&pixels, 100, 50, (y + 25.0) as u32, [255; 3], encode(color));
        assert!(
            (edge - y).abs() < EDGE_PRECISION,
            "frame {frame}: the circle's top is at {edge}, the animation at {y}"
        );
        capture(
            &format!("animations/keyframe_pingpong_{frame:02}"),
            &pixels,
            100,
            300,
        )
        .expect("capture");
    }
    // The fixture holds one round trip: down to the bottom at frame 4, back
    // up to the top at frame 9.
    assert!(
        tops[..5].windows(2).all(|w| w[0] < w[1]) && tops[4..].windows(2).all(|w| w[0] > w[1]),
        "down then back up: {tops:?}"
    );
    assert!(
        (tops[4] - 220.0).abs() < 1e-3 && (tops[9] - 20.0).abs() < 1e-3,
        "{tops:?}"
    );
}

// ============================================================================
// Timed fade
// ============================================================================

/// A card and its shadow fade in over half a second, eased out: the card's
/// centre is its colour at the animation's alpha over the white ground, and
/// the shadow under it darkens as it fades in.
#[test]
#[ignore = "requires GPU backend"]
fn timed_fade_brings_in_the_card_and_its_shadow() {
    use lumina::math::timing::TimedAnimation;

    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200)).expect("harness");
    let card = Color::srgb(0.15, 0.15, 0.2);
    let mut anim = TimedAnimation::new(0.0, 1.0, 0.5, TimingFunction::EaseOut);

    let dt = 1.0 / FPS;
    let mut shadow = u8::MAX;
    for frame in 0..FRAME_COUNT {
        anim.update(dt);
        let alpha = anim.value();

        let quad = Quad::new()
            .at(25.0, 25.0)
            .size(150.0, 150.0)
            .color(card.with_alpha(alpha))
            .corner_radii([16.0; 4])
            .shadow(12.0, Color::srgba(0.0, 0.0, 0.0, 0.2 * alpha), [0.0, 4.0]);
        let pixels = harness
            .render_quads(&[quad], wgpu::Color::WHITE)
            .expect("render");

        let centre = rgb(&pixels, 200, 100, 100);
        assert!(
            near(centre, over(card, alpha, Color::WHITE), 1),
            "frame {frame}: the card is {centre:?} at alpha {alpha}, expected {:?}",
            over(card, alpha, Color::WHITE)
        );
        // Three pixels below the card, where only its shadow reaches.
        let below = rgb(&pixels, 200, 100, 178)[0];
        assert!(
            below <= shadow,
            "frame {frame}: the shadow lightens to {below}"
        );
        shadow = below;
        capture(
            &format!("animations/timed_fade_in_{frame:02}"),
            &pixels,
            200,
            200,
        )
        .expect("capture");
    }
    assert_eq!(
        anim.value(),
        1.0,
        "the fade completes in {FRAME_COUNT} frames"
    );
    assert!(shadow < u8::MAX, "the shadow shows");
}

// ============================================================================
// Continuous animations
// ============================================================================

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
/// the same square drawn unturned with its corners moved round. The two reach
/// each pixel's coverage through different arithmetic (one through a
/// rotation, the other not), so they agree to a small fraction of a level,
/// not bit for bit, and a partly covered pixel that close to a rounding tie
/// stores one level differently. Measured over corner radii 8 to 38 at each
/// quarter turn: 7 of 2,982 partly covered pixels on lavapipe and 3 of 2,976
/// on Metal, none by more than a level. `SQUARE_CORNERS` partly cover 74
/// pixels, and the square's straight edges lie on pixel boundaries.
const QUARTER_TURN: Fuzz = Fuzz {
    max_difference: 1,
    max_pixels: 74,
};

/// `ContinuousAnimation::Rotate(1.0)` turns the square a full turn a second,
/// clockwise: each frame equals the square drawn still at the angle the clock
/// implies, and a whole number of quarter turns equals the square unturned
/// with its corners moved round clockwise.
#[test]
#[ignore = "requires GPU backend"]
fn continuous_rotation_turns_with_the_clock() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200)).expect("harness");
    let turning = on_stage(
        200,
        200,
        square(SQUARE_CORNERS).animate(ContinuousAnimation::Rotate(1.0)),
    );
    let mut ctx = InteractionContext::new();

    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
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

/// A 40 px dot pulsing its opacity between 0.2 and 1 twice a second.
fn pulsing_dot() -> View {
    View::new().style(
        Style::new()
            .size(40.0, 40.0)
            .background(Color::rgb(51, 204, 77))
            .corner_radius(Radius::Px(20.0)),
    )
}

/// `ContinuousAnimation::Pulse` fades the dot along a sine: each frame equals
/// the dot drawn still at the opacity the clock implies, and the dot's centre
/// is its colour at that opacity over the stage.
#[test]
#[ignore = "requires GPU backend"]
fn continuous_pulse_fades_with_the_clock() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(100, 100)).expect("harness");
    let (frequency, min, max) = (2.0, 0.2, 1.0);
    let pulsing = on_stage(
        100,
        100,
        pulsing_dot().animate(ContinuousAnimation::Pulse {
            frequency,
            min,
            max,
        }),
    );
    let mut ctx = InteractionContext::new();

    let dt = 1.0 / FPS;
    for frame in 0..FRAME_COUNT {
        let time = f64::from((frame + 1) as f32 * dt);
        ctx.set_time(time);
        let name = format!("animations/continuous_pulse_{frame:02}");
        let pulsed = harness
            .render_quads(&pulsing.generate_animated_quads(&ctx), STAGE_CLEAR)
            .expect("render");

        let phase = TAU * (f64::from(frequency) * time).fract() as f32;
        let opacity = min + (max - min) * (phase.sin() * 0.5 + 0.5);
        let still = on_stage(100, 100, pulsing_dot().with_style(|s| s.opacity(opacity)));
        let at_opacity = harness
            .render_quads(&still_quads(&still), STAGE_CLEAR)
            .expect("render");
        compare_renders(&name, &at_opacity, &pulsed, 100, 100, Fuzz::EXACT)
            .expect("the animation fades the dot to the clock's opacity");

        let centre = rgb(&pulsed, 100, 50, 50);
        let expected = over(Color::rgb(51, 204, 77), opacity, stage_grey());
        assert!(
            near(centre, expected, 1),
            "frame {frame}: the dot is {centre:?} at opacity {opacity}, expected {expected:?}"
        );
        capture(&name, &pulsed, 100, 100).expect("capture");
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

/// A fill whose width goes from 20% of its track to 80% springs there,
/// laid out each frame as the app runner lays it out: the laid-out width
/// follows `Transition::SMOOTH`'s spring from 52 px to 208 px, and each frame
/// equals the track drawn with its fill at that width and no transition.
#[test]
#[ignore = "requires GPU backend"]
fn size_transition_springs_the_fill_width() {
    let config = HeadlessConfig::new(300, 60).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("context");
    let dt = 1.0 / FPS;

    let mut tree = ViewTree::new(size_transition_track(
        Style::new().width_percent(20.0),
        true,
    ))
    .expect("tree");
    ctx.layout_view_tree(&mut tree, 300.0, 60.0, dt)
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
        ctx.layout_view_tree(&mut tree, 300.0, 60.0, dt)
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

        let name = format!("animations/size_transition_width_{frame:02}");
        let animated = ctx
            .render_clipped_view_tree(&tree, wgpu::Color::WHITE)
            .expect("render");
        let mut still =
            ViewTree::new(size_transition_track(Style::new().width(width), false)).expect("tree");
        still.compute_layout(300.0, 60.0).expect("layout");
        let at_width = ctx
            .render_clipped_view_tree(&still, wgpu::Color::WHITE)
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
