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

/// With no rotation the pivot is inert: a corner origin renders exactly
/// like the default center origin, shadow or not.
#[test]
#[ignore = "requires GPU backend"]
fn transform_origin_does_not_move_an_unrotated_quad() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(W, H)).expect("Failed to create harness");
    let mat = shadowed_material(&mut harness);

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
}

/// A 90° clockwise turn about the top-left corner (100,100) swings the
/// 200×100 card from (100..300, 100..200) to (0..100, 100..300).
#[test]
#[ignore = "requires GPU backend"]
fn rotation_pivots_on_transform_origin() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(W, H)).expect("Failed to create harness");

    let pixels = render(
        &mut harness,
        &[card()
            .transform_origin(0.0, 0.0)
            .rotation_3d(Rotation3D::rotate_z(90.0))],
    );

    let (x0, y0, x1, y1) = red_bbox(&pixels).expect("red card");
    assert!(
        x0 <= 1
            && (99..=100).contains(&x1)
            && (99..=100).contains(&y0)
            && (299..=300).contains(&y1),
        "card should occupy (0..100, 100..300), got ({x0},{y0})..({x1},{y1})"
    );
    assert!(pixel_at(&pixels, 200, 150, W).is_some_and(is_white));
}

/// An outer shadow grows the instanced geometry, but the pivot stays on the
/// card's own rect: the turned card lands in the same place with or without
/// the shadow.
#[test]
#[ignore = "requires GPU backend"]
fn shadow_expansion_does_not_move_the_pivot() {
    let mut harness =
        pollster::block_on(GradientTestHarness::new(W, H)).expect("Failed to create harness");
    let mat = shadowed_material(&mut harness);

    let turned = card()
        .transform_origin(0.0, 0.0)
        .rotation_3d(Rotation3D::rotate_z(90.0));
    let plain = red_bbox(&render(&mut harness, &[turned])).expect("red card");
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
