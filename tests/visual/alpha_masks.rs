//! Alpha masks: a group of quads drawn offscreen, then composited through a
//! mask that the shape's distance field writes.
//!
//! A feathered mask lets nothing through outside its shape and fades its
//! content in over `feather` px inside the edge, along a smoothstep
//! (`fs_mask_write`). With the CPU copy of the distance field
//! (`common::silhouette`) that says what every pixel stores, so each test
//! predicts its whole frame; the scenes with several groups also check that
//! each group draws as it does alone. Every scene goes to review
//! (`lumina::testing::capture`).

use crate::common::frame::{Frame, linear_rgb, over};
use crate::common::silhouette::{Placed, assert_silhouette};
use lumina::api::{Color, Quad, Shape};
use lumina::layout::{AlphaMaskRegion, ClippedQuadGroup};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

const WHITE: [f32; 3] = [1.0; 3];

/// An alpha mask: `shape`, its edge faded over `feather` px.
#[derive(Debug, Clone, Copy)]
struct Mask {
    shape: Placed,
    feather: f32,
}

impl Mask {
    fn new(shape: Shape, bounds: [f32; 4], radii: [f32; 4], feather: f32) -> Self {
        Self {
            shape: Placed {
                shape,
                rect: bounds,
                radii,
            },
            feather,
        }
    }

    fn region(self) -> AlphaMaskRegion {
        AlphaMaskRegion {
            shape: self.shape.shape,
            bounds: self.shape.rect,
            corner_radii: self.shape.radii,
            feather: self.feather,
        }
    }

    /// How much of its content the mask lets through at pixel `(x, y)`. A
    /// feather narrower than the distance's step across the pixel (`fwidth`)
    /// widens to it, so the edge never aliases.
    fn alpha(self, x: u32, y: u32) -> f32 {
        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
        let d = self.shape.distance([cx, cy]);
        if d >= 0.0 {
            return 0.0;
        }
        let across = |dx: f32, dy: f32| {
            (self.shape.distance([cx + dx, cy + dy]) - self.shape.distance([cx - dx, cy - dy]))
                .abs()
        };
        let ramp = self.feather.max(across(0.5, 0.0) + across(0.0, 0.5));
        1.0 - smoothstep(-ramp, 0.0, d)
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn group(alpha_mask: Option<Mask>, quads: Vec<Quad>) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: None,
        clip_shapes: vec![],
        alpha_mask: alpha_mask.map(Mask::region),
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
    }
}

/// A quad filling `[x, y, width, height]` in `color`.
fn fill(rect: [f32; 4], color: Color) -> Quad {
    let [x, y, w, h] = rect;
    Quad::new().at(x, y).size(w, h).color(color)
}

/// Draws `groups` over white in a fresh `width × height` frame.
fn render(width: u32, height: u32, groups: &[ClippedQuadGroup]) -> Frame {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness");
    let pixels = harness
        .render_clipped_groups(groups, wgpu::Color::WHITE)
        .expect("frame renders");
    Frame::new(pixels, width, height)
}

/// Asserts that every pixel of the frame the mask covers stores `content` at
/// that pixel let through `mask` over white, to within two levels: where a
/// 1 px feather widens to `fwidth`, the GPU differences the distance across
/// the pixel's 2 × 2 quad rather than about its centre, which moves the
/// steepest edge pixels by up to two.
fn assert_masked(frame: &Frame, mask: Mask, content: impl Fn(u32) -> [f32; 3], what: &str) {
    let [x, y, w, h] = mask.shape.rect;
    let (x0, y0, x1, y1) = (x as u32, y as u32, (x + w) as u32, (y + h) as u32);
    frame.assert_stores(2, what, |px, py| {
        ((x0..x1).contains(&px) && (y0..y1).contains(&py))
            .then(|| over(WHITE, content(px), mask.alpha(px, py)))
    });
}

/// The RGBA bytes of `frame` within `[x0, x1)` × `[y0, y1)`.
fn crop(frame: &Frame, [x0, y0, x1, y1]: [u32; 4]) -> Vec<u8> {
    (y0..y1)
        .flat_map(|y| (x0..x1).flat_map(move |x| frame.at(x, y)))
        .collect()
}

/// Asserts that `region` of `together` is byte-identical to the same region
/// of `alone`, a render of one of its groups by itself.
fn assert_draws_as_alone(name: &str, together: &Frame, alone: &Frame, region: [u32; 4]) {
    let [x0, y0, x1, y1] = region;
    compare_renders(
        name,
        &crop(alone, region),
        &crop(together, region),
        x1 - x0,
        y1 - y0,
        Fuzz::EXACT,
    )
    .unwrap_or_else(|mismatch| panic!("{mismatch}"));
}

#[test]
#[ignore = "requires GPU backend"]
fn elliptical_mask_fades_in_over_its_feather() {
    let mask = Mask::new(Shape::Ellipse, [0.0, 0.0, 200.0, 200.0], [0.0; 4], 1.0);
    let color = Color::rgb(51, 128, 204);
    let frame = render(
        200,
        200,
        &[group(Some(mask), vec![fill(mask.shape.rect, color)])],
    );
    frame.capture("alpha_masks/ellipse");

    assert_masked(&frame, mask, |_| linear_rgb(color), "elliptical mask");
}

#[test]
#[ignore = "requires GPU backend"]
fn rounded_rect_mask_fades_in_over_its_feather() {
    let mask = Mask::new(
        Shape::RoundedRect,
        [10.0, 10.0, 180.0, 180.0],
        [24.0; 4],
        12.0,
    );
    let color = Color::rgb(204, 77, 77);
    let frame = render(
        200,
        200,
        &[group(Some(mask), vec![fill(mask.shape.rect, color)])],
    );
    frame.capture("alpha_masks/soft_rounded_rect");

    assert_masked(
        &frame,
        mask,
        |_| linear_rgb(color),
        "soft rounded-rect mask",
    );
    frame.assert_stores(1, "outside the mask's bounds", |x, y| {
        let inside = (10..190).contains(&x) && (10..190).contains(&y);
        (!inside).then_some(WHITE)
    });
}

/// Every child inside one mask is cut by it.
#[test]
#[ignore = "requires GPU backend"]
fn one_mask_cuts_every_child() {
    let mask = Mask::new(Shape::Ellipse, [0.0, 0.0, 300.0, 200.0], [0.0; 4], 2.0);
    let (red, blue) = (Color::rgb(230, 51, 51), Color::rgb(51, 51, 230));
    let children = vec![
        fill([0.0, 0.0, 150.0, 200.0], red),
        fill([150.0, 0.0, 150.0, 200.0], blue),
    ];
    let frame = render(300, 200, &[group(Some(mask), children)]);
    frame.capture("alpha_masks/multiple_children");

    let content = |x| linear_rgb(if x < 150 { red } else { blue });
    assert_masked(&frame, mask, content, "mask over two children");
}

/// A feather wider than a fifth of the mask fades it in like a gradient.
#[test]
#[ignore = "requires GPU backend"]
fn wide_feather_fades_like_a_gradient() {
    let mask = Mask::new(Shape::RoundedRect, [0.0, 0.0, 200.0, 200.0], [0.0; 4], 40.0);
    let color = Color::rgb(77, 204, 102);
    let frame = render(
        200,
        200,
        &[group(Some(mask), vec![fill(mask.shape.rect, color)])],
    );
    frame.capture("alpha_masks/high_feather");

    assert_masked(&frame, mask, |_| linear_rgb(color), "40 px feather");
}

const MIXED_CARD: [f32; 4] = [10.0, 10.0, 180.0, 180.0];

fn mixed_unmasked() -> ClippedQuadGroup {
    let card = fill(MIXED_CARD, Color::rgb(230, 230, 230)).corner_radius(8.0);
    group(None, vec![card])
}

fn mixed_mask() -> Mask {
    Mask::new(Shape::Ellipse, [200.0, 0.0, 200.0, 200.0], [0.0; 4], 1.0)
}

fn mixed_masked() -> ClippedQuadGroup {
    let mask = mixed_mask();
    group(
        Some(mask),
        vec![fill(mask.shape.rect, Color::rgb(51, 128, 204))],
    )
}

/// An unmasked group then a masked one: the mask touches neither the group
/// before it nor anything outside itself, and each draws as it does alone.
#[test]
#[ignore = "requires GPU backend"]
fn a_mask_leaves_the_groups_beside_it_alone() {
    let frame = render(400, 200, &[mixed_unmasked(), mixed_masked()]);
    frame.capture("alpha_masks/mixed_groups");

    let card = Placed::rounded(MIXED_CARD, [8.0; 4]);
    assert_silhouette(
        &frame,
        card,
        linear_rgb(Color::rgb(230, 230, 230)),
        WHITE,
        "the card",
    );
    let blue = linear_rgb(Color::rgb(51, 128, 204));
    assert_masked(&frame, mixed_mask(), |_| blue, "the masked ellipse");

    let left = render(400, 200, &[mixed_unmasked()]);
    let right = render(400, 200, &[mixed_masked()]);
    assert_draws_as_alone(
        "alpha_masks/mixed_groups_left",
        &frame,
        &left,
        [0, 0, 200, 200],
    );
    assert_draws_as_alone(
        "alpha_masks/mixed_groups_right",
        &frame,
        &right,
        [200, 0, 400, 200],
    );
}

fn hexagon_mask() -> Mask {
    Mask::new(Shape::hexagon(), [0.0, 0.0, 200.0, 200.0], [0.0; 4], 2.0)
}

fn star_mask() -> Mask {
    let star = Shape::star(5, lumina::CLASSIC_STAR_RATIO);
    Mask::new(star, [200.0, 0.0, 200.0, 200.0], [0.0; 4], 2.0)
}

const HEXAGON_GREEN: Color = Color::rgb(51, 204, 102);
const STAR_ORANGE: Color = Color::rgb(204, 102, 51);

fn masked(mask: Mask, color: Color) -> ClippedQuadGroup {
    group(Some(mask), vec![fill(mask.shape.rect, color)])
}

/// Two masked groups in one frame each mask with their own shape: the masks'
/// shapes were once written to one buffer offset, so only the last survived.
#[test]
#[ignore = "requires GPU backend"]
fn concurrent_masks_keep_their_own_shapes() {
    let groups = [
        masked(hexagon_mask(), HEXAGON_GREEN),
        masked(star_mask(), STAR_ORANGE),
    ];
    let frame = render(400, 200, &groups);
    frame.capture("alpha_masks/concurrent_shapes");

    assert_masked(
        &frame,
        hexagon_mask(),
        |_| linear_rgb(HEXAGON_GREEN),
        "hexagon mask",
    );
    assert_masked(
        &frame,
        star_mask(),
        |_| linear_rgb(STAR_ORANGE),
        "star mask",
    );

    let [hexagon, star] = groups.map(|group| render(400, 200, &[group]));
    assert_draws_as_alone(
        "alpha_masks/concurrent_hexagon",
        &frame,
        &hexagon,
        [0, 0, 200, 200],
    );
    assert_draws_as_alone(
        "alpha_masks/concurrent_star",
        &frame,
        &star,
        [200, 0, 400, 200],
    );
}
