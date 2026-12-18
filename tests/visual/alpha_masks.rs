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
#[derive(Debug, Clone)]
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

    fn region(&self) -> AlphaMaskRegion {
        AlphaMaskRegion {
            shape: self.shape.shape.clone(),
            bounds: self.shape.rect,
            corner_radii: self.shape.radii,
            feather: self.feather,
        }
    }

    /// How much of its content the mask lets through at pixel `(x, y)`. A
    /// feather narrower than the distance's step across the pixel (`fwidth`)
    /// widens to it, so the edge never aliases.
    fn alpha(&self, x: u32, y: u32) -> f32 {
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

fn group(alpha_mask: Option<&Mask>, quads: Vec<Quad>) -> ClippedQuadGroup {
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
        ..Default::default()
    }
}

/// A quad filling `[x, y, width, height]` in `color`.
fn fill(rect: [f32; 4], color: Color) -> Quad {
    let [x, y, w, h] = rect;
    Quad::new().at(x, y).size(w, h).color(color)
}

/// Draws `groups` over white on `harness`.
fn render(harness: &mut CompositorTestHarness, groups: &[ClippedQuadGroup]) -> Frame {
    let pixels = harness
        .render_clipped_groups(groups, wgpu::Color::WHITE)
        .expect("frame renders");
    let (width, height) = harness.dimensions();
    Frame::new(pixels, width, height)
}

/// Asserts that every pixel of the frame the mask covers stores `content` at
/// that pixel let through `mask` over white, to within two levels: where a
/// 1 px feather widens to `fwidth`, the GPU differences the distance across
/// the pixel's 2 × 2 quad rather than about its centre, which moves the
/// steepest edge pixels by up to two.
fn assert_masked(frame: &Frame, mask: &Mask, content: impl Fn(u32) -> [f32; 3], what: &str) {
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
        Some(&mask),
        vec![fill(mask.shape.rect, Color::rgb(51, 128, 204))],
    )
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
    group(Some(&mask), vec![fill(mask.shape.rect, color)])
}

/// Feathered rounded-rect masks, multi-child elliptical masks, wide feathers,
/// mixed unmasked/masked groups, and concurrent polygon masks on one shared
/// 400 × 200 harness.
#[test]
#[ignore = "requires GPU backend"]
fn alpha_masks_feather_isolate_and_compose() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 200)).expect("harness");

    // 1. Rounded-rect mask fades in over its 12 px feather and leaves outside clear.
    {
        let mask = Mask::new(
            Shape::RoundedRect,
            [10.0, 10.0, 180.0, 180.0],
            [24.0; 4],
            12.0,
        );
        let color = Color::rgb(204, 77, 77);
        let frame = render(
            &mut harness,
            &[group(Some(&mask), vec![fill(mask.shape.rect, color)])],
        );
        frame.capture("alpha_masks/soft_rounded_rect");

        assert_masked(
            &frame,
            &mask,
            |_| linear_rgb(color),
            "soft rounded-rect mask",
        );
        frame.assert_stores(1, "outside the mask's bounds", |x, y| {
            let inside = (10..190).contains(&x) && (10..190).contains(&y);
            (!inside).then_some(WHITE)
        });
    }

    // 2. Every child inside one mask is cut by it.
    {
        let mask = Mask::new(Shape::Ellipse, [0.0, 0.0, 300.0, 200.0], [0.0; 4], 2.0);
        let (red, blue) = (Color::rgb(230, 51, 51), Color::rgb(51, 51, 230));
        let children = vec![
            fill([0.0, 0.0, 150.0, 200.0], red),
            fill([150.0, 0.0, 150.0, 200.0], blue),
        ];
        let frame = render(&mut harness, &[group(Some(&mask), children)]);
        frame.capture("alpha_masks/multiple_children");

        let content = |x| linear_rgb(if x < 150 { red } else { blue });
        assert_masked(&frame, &mask, content, "mask over two children");
    }

    // 3. A feather wider than a fifth of the mask fades it in like a gradient.
    {
        let mask = Mask::new(Shape::RoundedRect, [0.0, 0.0, 200.0, 200.0], [0.0; 4], 40.0);
        let color = Color::rgb(77, 204, 102);
        let frame = render(
            &mut harness,
            &[group(Some(&mask), vec![fill(mask.shape.rect, color)])],
        );
        frame.capture("alpha_masks/high_feather");

        assert_masked(&frame, &mask, |_| linear_rgb(color), "40 px feather");
    }

    // 4. An unmasked group then a masked one: each draws as it does alone.
    {
        let frame = render(&mut harness, &[mixed_unmasked(), mixed_masked()]);
        frame.capture("alpha_masks/mixed_groups");

        let card = Placed::rounded(MIXED_CARD, [8.0; 4]);
        assert_silhouette(
            &frame,
            &card,
            linear_rgb(Color::rgb(230, 230, 230)),
            WHITE,
            "the card",
        );
        let blue = linear_rgb(Color::rgb(51, 128, 204));
        assert_masked(&frame, &mixed_mask(), |_| blue, "the masked ellipse");

        let left = render(&mut harness, &[mixed_unmasked()]);
        let right = render(&mut harness, &[mixed_masked()]);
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

    // 5. Two masked groups in one frame each mask with their own shape.
    {
        let groups = [
            masked(hexagon_mask(), HEXAGON_GREEN),
            masked(star_mask(), STAR_ORANGE),
        ];
        let frame = render(&mut harness, &groups);
        frame.capture("alpha_masks/concurrent_shapes");

        assert_masked(
            &frame,
            &hexagon_mask(),
            |_| linear_rgb(HEXAGON_GREEN),
            "hexagon mask",
        );
        assert_masked(
            &frame,
            &star_mask(),
            |_| linear_rgb(STAR_ORANGE),
            "star mask",
        );

        let [hexagon, star] = groups.map(|group| render(&mut harness, &[group]));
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
}
