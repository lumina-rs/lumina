//! CSS over-half corner radii.
//!
//! CSS `border-radius` lets the two arcs sharing an edge consume the whole
//! edge: oversubscribed radii scale by a single factor (the overlap rule,
//! `normalize_corner_radii`), so a corner arc may legally be taller than half
//! the box and cross its midlines. The quadrant rounded-box SDF could not
//! express these shapes; the general path evaluates them exactly. These tests
//! run the full View → scene → compositor pipeline for both the fill path
//! (sdf.wgsl) and the overflow:hidden rounded-clip path (the alpha-mask
//! promotion), and hold each silhouette to the CPU copy of the distance field
//! (`common::silhouette`) of the normalized radii. Every scene goes to review.

use std::f32::consts::PI;

use crate::common::frame::{Frame, linear_rgb};
use crate::common::silhouette::{Placed, assert_coverage_is_area, assert_silhouette};
use lumina::Radius;
use lumina::api::{Color, Overflow, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::math::snap_rect_to_device;
use lumina::testing::CompositorTestHarness;

const BLACK: [f32; 3] = [0.0; 3];

/// Draws `root` through the real scene generation over black on `harness`.
fn render_views(
    harness: &mut CompositorTestHarness,
    layout_width: u32,
    layout_height: u32,
    root: View,
) -> Frame {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(layout_width as f32, layout_height as f32)
        .expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");
    let (width, height) = harness.dimensions();
    Frame::new(pixels, width, height)
}

/// An absolutely placed view: `rect` is `[left, top, width, height]`.
fn placed_view(rect: [f32; 4], radii: [f32; 4]) -> View {
    let [left, top, width, height] = rect;
    View::new().with_style(|s| {
        s.absolute()
            .top(top)
            .left(left)
            .width(width)
            .height(height)
            .corner_radii(radii.map(Radius::Px))
    })
}

/// Over-half CSS corner radii across fills, overflow:hidden alpha-mask clips,
/// and text inside an over-half clip container, sharing one text-enabled
/// 344 × 168 harness.
#[test]
#[ignore = "requires GPU backend"]
fn over_half_corner_radii_fill_clip_and_render_text() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(344, 168)).expect("create harness");

    // 1. Fill shapes whose arcs cross the box midlines, straight from raw
    // CSS-style radii (the engine normalizes at lowering, for the box as drawn:
    // a static view's edges snap to whole device pixels, `math::snap_rect_to_device`):
    // - the gel-shine band: [96, 96, 24, 24] on 258 × 27.7, drawn 28 tall →
    //   [22.4, 22.4, 5.6, 5.6], top arcs taller than half the band, side edges
    //   fully consumed;
    // - a tall-narrow column with arcs over half the *width*;
    // - opposite over-half corners ([28, 0, 28, 0] on 40 × 30) — overlapping
    //   governing regions, the hardest selection case;
    // - the uniform `border-radius: 1000px` pill idiom as a control, which
    //   stays a plain capsule of area (120 − 40) × 40 + π·20².
    {
        let shapes = [
            (
                [24.0, 24.0, 258.0, 27.7],
                [96.0, 96.0, 24.0, 24.0],
                Color::rgb(242, 204, 77),
                "band",
            ),
            (
                [306.0, 24.0, 20.0, 120.0],
                [18.0, 2.0, 2.0, 18.0],
                Color::rgb(89, 191, 242),
                "column",
            ),
            (
                [24.0, 76.0, 40.0, 30.0],
                [28.0, 0.0, 28.0, 0.0],
                Color::rgb(140, 230, 115),
                "leaf",
            ),
            (
                [88.0, 76.0, 120.0, 40.0],
                [1000.0; 4],
                Color::rgb(230, 115, 166),
                "pill",
            ),
        ];
        let root = shapes.iter().fold(
            View::new().with_style(|s| s.width(344.0).height(168.0)),
            |root, &(rect, radii, color, _)| {
                root.child(placed_view(rect, radii).with_style(|s| s.background(color)))
            },
        );
        let frame = render_views(&mut harness, 344, 168, root);
        frame.capture("corner_radius/over_half_shapes");

        let drawn = |[x, y, w, h]: [f32; 4]| {
            let (x, y, w, h) = snap_rect_to_device(x, y, w, h, 1.0);
            [x, y, w, h]
        };
        for (rect, radii, color, what) in shapes {
            let shape = Placed::rounded(drawn(rect), radii);
            assert_silhouette(&frame, &shape, linear_rgb(color), BLACK, what);
        }
        let pill = Placed::rounded(drawn(shapes[3].0), shapes[3].1);
        let capsule = (120.0 - 40.0) * 40.0 + PI * 20.0 * 20.0;
        let fill = linear_rgb(shapes[3].2);
        let region = pill.region(&frame);
        assert_coverage_is_area(
            &frame,
            region,
            |p| pill.distance(p),
            (fill, BLACK),
            capsule,
            "pill",
        );
    }

    // 2. An overflow:hidden container with over-half radii ([96, 96, 24, 24] on
    // 258 × 100 → [80, 80, 20, 20], top arcs taller than half the box) clipping
    // a full-bleed child: the visible silhouette is the normalized CSS shape,
    // cut by the auto-promoted alpha mask rather than the fill SDF. A stripe
    // crosses the top arcs where they pass the container's midline.
    {
        let (orange, blue) = (Color::rgb(242, 140, 51), Color::rgb(51, 89, 217));
        let spill = placed_view([-20.0, -20.0, 298.0, 140.0], [0.0; 4])
            .with_style(|s| s.background(orange));
        let stripe =
            placed_view([-20.0, 30.0, 298.0, 16.0], [0.0; 4]).with_style(|s| s.background(blue));
        let rect = [21.0, 20.0, 258.0, 100.0];
        let radii = [96.0, 96.0, 24.0, 24.0];
        let container = placed_view(rect, radii)
            .with_style(|s| s.overflow(Overflow::Hidden))
            .child(spill)
            .child(stripe);
        let root = View::new()
            .with_style(|s| s.width(300.0).height(140.0))
            .child(container);
        let frame = render_views(&mut harness, 300, 140, root);
        frame.capture("corner_radius/over_half_clip");

        // The stripe covers rows 50 to 66: the container's top at 20 plus 30.
        let content =
            |_: u32, y: u32| linear_rgb(if (50..66).contains(&y) { blue } else { orange });
        assert_silhouette(
            &frame,
            &Placed::rounded(rect, radii),
            content,
            BLACK,
            "clipped content",
        );
    }

    // 3. Text inside an over-half-radius clip container must flow through the
    // auto-promoted alpha-mask path and render. The container sits at x=160
    // with width 120 — past its own texture-local coordinate range on the x
    // axis, the geometry that masked the window-space vs texture-local clip bug.
    {
        let label = View::new().text("Mask").font_size(24.0).with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .background(Color::srgb(0.15, 0.1, 0.25))
                .text_color(Color::WHITE)
        });

        let container = View::new()
            .with_style(|s| {
                s.absolute()
                    .top(20.0)
                    .left(160.0)
                    .width(120.0)
                    .height(100.0)
                    .corner_radii([
                        Radius::Px(96.0),
                        Radius::Px(96.0),
                        Radius::Px(24.0),
                        Radius::Px(24.0),
                    ])
                    .overflow(Overflow::Hidden)
            })
            .child(label);

        let root = View::new()
            .with_style(|s| s.width(300.0).height(140.0))
            .child(container);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(300.0, 140.0).expect("layout");
        let interaction = InteractionContext::new();
        let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

        // Fixture self-guard: a quad-only scene here would silently skip the
        // entire text path and this test would prove nothing.
        assert!(
            !scene.text.is_empty(),
            "fixture must produce text through scene generation"
        );

        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        let pixels = harness
            .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
            .expect("render");
        let stride = harness.dimensions().0 as usize;

        let mut bright = 0usize;
        for y in 20..120usize {
            for x in 160..280usize {
                let o = y * stride * 4 + x * 4;
                if pixels[o] > 180 && pixels[o + 1] > 180 && pixels[o + 2] > 180 {
                    bright += 1;
                }
            }
        }
        assert!(
            bright > 20,
            "text inside an over-half alpha-mask clip container must render; \
             found {bright} bright pixels"
        );
    }
}
