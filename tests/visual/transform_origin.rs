//! `transform_origin` pins where a quad turns, and only that.
//!
//! The pivot is a point on the quad's own rect, normalized [0,1]². It must
//! not move the quad when there is no rotation, and it must not drift when
//! an outer shadow grows the instanced geometry — the shadow expansion is a
//! rendering-area concern that the pivot never sees.

use lumina::backend::buffers::QuadInstance;
use lumina::{Color, Material, Rotation3D, Shadow};

use crate::common::{GradientTestHarness, pixel_at};

const RED: Color = Color::linear(1.0, 0.0, 0.0, 1.0);
const W: u32 = 400;
const H: u32 = 400;

fn is_red(p: [u8; 4]) -> bool {
    p[0] > 200 && p[1] < 60 && p[2] < 60
}

fn is_white(p: [u8; 4]) -> bool {
    p[0] > 240 && p[1] > 240 && p[2] > 240
}

/// Inclusive bounding box `(min_x, min_y, max_x, max_y)` of red pixels.
fn red_bbox(pixels: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let mut bbox: Option<(u32, u32, u32, u32)> = None;
    for y in 0..H {
        for x in 0..W {
            if pixel_at(pixels, x, y, W).is_some_and(is_red) {
                bbox = Some(match bbox {
                    None => (x, y, x, y),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                });
            }
        }
    }
    bbox
}

fn render(harness: &mut GradientTestHarness, quads: &[QuadInstance]) -> Vec<u8> {
    harness
        .context
        .render(quads, wgpu::Color::WHITE)
        .expect("frame renders");
    harness.context.read_pixels().expect("read pixels")
}

/// A 200×100 card at (100,100) with a soft, unoffset outer shadow so the
/// instanced quad grows equally on every side.
fn shadowed_material(harness: &mut GradientTestHarness) -> u32 {
    harness.add_custom_material(Material::new().box_shadow(vec![Shadow {
        offset: [0.0, 0.0],
        blur: 12.0,
        spread: 0.0,
        color: Color::BLACK.with_alpha(0.5),
        inset: false,
    }]))
}

fn card() -> QuadInstance {
    QuadInstance::new()
        .at(100.0, 100.0)
        .size(200.0, 100.0)
        .color(RED)
}

/// Unrotated origin invariance, rotation pivoting on the origin, and shadow
/// expansion invariance share one 400×400 harness.
#[test]
#[ignore = "requires GPU backend"]
fn transform_origin_pivoting() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(W, H)).expect("Failed to create harness");
    let mat = shadowed_material(&mut harness);

    // 1. With no rotation the pivot is inert: a corner origin renders exactly
    // like the default center origin, shadow or not.
    let centered = render(&mut harness, &[card()]);
    let cornered = render(&mut harness, &[card().transform_origin(0.0, 0.0)]);
    assert!(
        centered == cornered,
        "corner origin moved an unrotated quad"
    );

    let centered = render(&mut harness, &[card().material(mat)]);
    let cornered = render(
        &mut harness,
        &[card().material(mat).transform_origin(0.0, 0.0)],
    );
    assert!(
        centered == cornered,
        "corner origin moved an unrotated quad with a shadow"
    );

    // 2. A 90° clockwise turn about the top-left corner (100,100) swings the
    // 200×100 card from (100..300, 100..200) to (0..100, 100..300).
    let turned = card()
        .transform_origin(0.0, 0.0)
        .rotation_3d(Rotation3D::rotate_z(90.0));
    let plain_pixels = render(&mut harness, &[turned]);
    let plain = red_bbox(&plain_pixels).expect("red card");
    let (x0, y0, x1, y1) = plain;
    assert!(
        x0 <= 1
            && (99..=100).contains(&x1)
            && (99..=100).contains(&y0)
            && (299..=300).contains(&y1),
        "card should occupy (0..100, 100..300), got ({x0},{y0})..({x1},{y1})"
    );
    assert!(pixel_at(&plain_pixels, 200, 150, W).is_some_and(is_white));

    // 3. An outer shadow grows the instanced geometry, but the pivot stays on
    // the card's own rect: the turned card lands in the same place with or
    // without the shadow.
    let shadowed = red_bbox(&render(&mut harness, &[turned.material(mat)])).expect("red card");
    let drift = |a: u32, b: u32| a.abs_diff(b);
    assert!(
        drift(plain.0, shadowed.0) <= 1
            && drift(plain.1, shadowed.1) <= 1
            && drift(plain.2, shadowed.2) <= 1
            && drift(plain.3, shadowed.3) <= 1,
        "shadow moved the turned card: plain {plain:?}, shadowed {shadowed:?}"
    );
}

/// Planar rotation on a container cascades to its child quads and child text:
/// turning a 240×120 card 90° clockwise about (200, 200) turns its horizontal
/// child label vertical (ink appears in the upper and lower halves of the
/// turned card, and nothing bleeds horizontally past the turned card's edges).
#[cfg(feature = "text")]
#[test]
#[ignore = "requires GPU backend"]
fn rotated_card_cascades_child_quad_and_text() {
    use lumina::{
        AlignItems, HeadlessConfig, HeadlessContext, JustifyContent, Style, TextAlign, View,
        ViewTree,
    };

    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H).with_text().bundled_fonts_only(),
    ))
    .expect("headless context");

    let card_bg = Color::rgb(24, 30, 48);
    let label = View::new()
        .style(Style::new().width(220.0).height(36.0))
        .text("ROTATED CARD")
        .font_size(24.0)
        .text_color(Color::WHITE)
        .text_align(TextAlign::Center);
    let accent = View::new().style(
        Style::new()
            .absolute()
            .left(10.0)
            .top(10.0)
            .size(24.0, 12.0)
            .background(RED),
    );
    let card = View::new()
        .style(
            Style::new()
                .absolute()
                .left(80.0)
                .top(140.0)
                .size(240.0, 120.0)
                .background(card_bg)
                .column()
                .justify(JustifyContent::Center)
                .align(AlignItems::Center)
                .rotate(std::f32::consts::FRAC_PI_2),
        )
        .child(accent)
        .child(label);
    let root = View::new()
        .style(
            Style::new()
                .size(W as f32, H as f32)
                .background(Color::rgb(12, 14, 22)),
        )
        .child(card);

    let mut tree = ViewTree::new(root).expect("tree");
    ctx.layout_view_tree(&mut tree, W as f32, H as f32, 0.0)
        .expect("layout");
    let pixels = ctx
        .frame(wgpu::Color::BLACK)
        .view_tree(&tree)
        .render()
        .expect("frame renders");

    let _ = lumina::testing::capture("transform_origin/rotated_card_child_text", &pixels, W, H);

    // Turned 90° clockwise about (200, 200), the 240×120 card spans x=140..260,
    // y=80..320. Its top-left red accent (local 10..34, 10..22) orbits to the
    // top-right corner of the turned card (x≈238..250, y≈90..114).
    let mut red_in_rotated_corner = 0u32;
    for y in 88..116 {
        for x in 236..252 {
            if pixel_at(&pixels, x, y, W).is_some_and(is_red) {
                red_in_rotated_corner += 1;
            }
        }
    }
    assert!(
        red_in_rotated_corner >= 100,
        "child accent quad should rotate to top-right corner, found {red_in_rotated_corner} red px"
    );

    // Bright text ink must appear in both the upper (y=115..165) and lower
    // (y=235..285) vertical bands inside the turned card's center strip.
    let is_bright_text = |p: [u8; 4]| p[0] > 180 && p[1] > 180 && p[2] > 180;
    let count_bright = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| -> u32 {
        let mut n = 0;
        for y in ys {
            for x in xs.clone() {
                if pixel_at(&pixels, x, y, W).is_some_and(is_bright_text) {
                    n += 1;
                }
            }
        }
        n
    };
    let upper_ink = count_bright(180..220, 115..165);
    let lower_ink = count_bright(180..220, 235..285);
    assert!(
        upper_ink >= 30 && lower_ink >= 30,
        "rotated child text must span vertically (upper={upper_ink}, lower={lower_ink})"
    );

    // No text may remain horizontally outside the turned card (x < 135 or x > 265).
    let stray_left = count_bright(80..135, 175..225);
    let stray_right = count_bright(265..320, 175..225);
    assert_eq!(
        (stray_left, stray_right),
        (0, 0),
        "text leaked horizontally past the rotated card"
    );
}
