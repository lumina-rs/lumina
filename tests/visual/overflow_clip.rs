//! overflow:hidden clips: stencil clips cut whole pixels by their centres,
//! a rounded ViewTree clip promotes to an anti-aliased alpha mask, and a
//! square one is a scissor.
//!
//! Each clip is held to the CPU copy of the shader's distance field
//! (`common::silhouette`), which says which pixels it keeps. Every scene goes
//! to review (`lumina::testing::capture`).

use std::f32::consts::PI;

use crate::common::area::CLEAR_OF_EDGE;
use crate::common::frame::{Frame, linear_rgb, over, srgb_byte};
use crate::common::silhouette::{AREA_BUDGET_PER_EDGE_PIXEL, Placed, assert_clear_pixels, pixels};
use lumina::api::{Color, Overflow, Quad, Shape, View};
use lumina::layout::{ClipRegion, ClippedQuadGroup, InteractionContext, ViewTree};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};
use lumina::{Radius, Space};

const BLACK: [f32; 3] = [0.0; 3];

/// Draws `groups` over black on `harness`.
fn render(harness: &mut CompositorTestHarness, groups: &[ClippedQuadGroup]) -> Frame {
    let pixels = harness
        .render_clipped_groups(groups, wgpu::Color::BLACK)
        .expect("frame renders");
    let (width, height) = harness.dimensions();
    Frame::new(pixels, width, height)
}

/// The quad groups a `width × height` ViewTree of `root` generates.
fn scene(width: u32, height: u32, root: View) -> Vec<ClippedQuadGroup> {
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32).unwrap();
    tree.generate_clipped_scene_uncached(&InteractionContext::new(), 0.0)
        .quad_groups
}

// ==========================================================================
// Direct compositor path: hand-built ClippedQuadGroups with stencil clips
// ==========================================================================

/// Helper to create a stencil-clipped group.
fn stencil_group(
    clip_shape: Shape,
    bounds: [f32; 4],
    corner_radii: [f32; 4],
    quads: Vec<Quad>,
) -> ClippedQuadGroup {
    ClippedQuadGroup {
        filter: None,
        clip_rect: Some(bounds),
        clip_shapes: vec![ClipRegion {
            shape: clip_shape,
            bounds,
            corner_radii,
            depth: 1,
        }],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    }
}

/// Draws a quad filling `bounds` in `color`, stencil-clipped to `shape` in
/// those bounds, and asserts that every pixel whose centre lies inside the
/// shape stores the colour and every other pixel black: a stencil passes or
/// fails a pixel whole, by its centre. Centres within 0.05 px of the edge,
/// where the GPU's distance and the CPU's may round to either side, go
/// unchecked.
fn assert_stencil_cuts(
    harness: &mut CompositorTestHarness,
    clip: Placed,
    color: Color,
    capture: &str,
) {
    let [x, y, w, h] = clip.rect;
    let child = Quad::new().at(x, y).size(w, h).color(color);
    let frame = render(
        harness,
        &[stencil_group(
            clip.shape.clone(),
            clip.rect,
            clip.radii,
            vec![child],
        )],
    );
    frame.capture(capture);

    let fill = linear_rgb(color);
    frame.assert_stores(1, capture, |x, y| {
        let d = clip.at_pixel(x, y);
        if d.abs() < 0.05 {
            None
        } else {
            Some(if d < 0.0 { fill } else { BLACK })
        }
    });
}

/// Stencil clips cut both ellipses and per-corner rounded rects on one shared
/// 300 × 200 harness.
#[test]
#[ignore = "requires GPU backend"]
fn stencil_clip_shapes_cut_to_their_geometry() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(300, 200)).expect("harness");

    assert_stencil_cuts(
        &mut harness,
        Placed::new(Shape::Ellipse, [10.0, 10.0, 180.0, 180.0]),
        Color::rgb(51, 102, 230),
        "overflow_clip/stencil_ellipse",
    );
    assert_stencil_cuts(
        &mut harness,
        Placed::rounded([10.0, 10.0, 280.0, 180.0], [40.0, 8.0, 40.0, 8.0]),
        Color::rgb(51, 204, 102),
        "overflow_clip/stencil_asymmetric_radii",
    );
}

/// Two routes, one picture: a rectangular stencil clip cuts oversized content
/// to the exact same pixels as a scissor clip, at both 1× and 2× scale.
#[test]
#[ignore = "requires GPU backend"]
fn rectangular_stencil_clip_equals_scissor_clip() {
    let bounds = [30.0, 25.0, 140.0, 110.0];
    let quads = vec![
        Quad::new()
            .at(10.0, 10.0)
            .size(180.0, 140.0)
            .color(Color::rgb(220, 70, 60)),
        Quad::new()
            .at(80.0, 50.0)
            .size(110.0, 100.0)
            .color(Color::rgb(50, 140, 230))
            .z_index(1.0),
    ];

    let stencil = stencil_group(Shape::RoundedRect, bounds, [0.0; 4], quads.clone());
    let scissor = ClippedQuadGroup {
        filter: None,
        clip_rect: Some(bounds),
        clip_shapes: vec![],
        alpha_mask: None,
        quads,
        overlay_index: None,
        screen_layer: None,
        shared_element: false,
        isolated_layer: None,
        scroll_container_key: None,
        ..Default::default()
    };

    for scale in [1.0f32, 2.0] {
        let width = (200.0 * scale) as u32;
        let height = (160.0 * scale) as u32;
        let mut harness =
            pollster::block_on(CompositorTestHarness::new(width, height)).expect("harness");
        harness.compositor_mut().set_scale_factor(scale);

        let stencil_px = harness
            .render_clipped_groups(std::slice::from_ref(&stencil), wgpu::Color::BLACK)
            .expect("frame renders");
        let scissor_px = harness
            .render_clipped_groups(std::slice::from_ref(&scissor), wgpu::Color::BLACK)
            .expect("frame renders");
        crate::common::assert_renders_agree(
            &format!("rectangular_stencil_vs_scissor_{scale}x"),
            ("stencil", &stencil_px),
            ("scissor", &scissor_px),
            (width, height),
            0,
            "target/test_output/overflow_clip",
        );
    }
}

// ==========================================================================
// ViewTree path: overflow:hidden + corner_radius auto-promotion
// ==========================================================================

/// ViewTree overflow clipping across anti-aliased rounded clips, first-draw
/// clear preservation, square scissors, and inline cached-scroll clipping on
/// one shared 200 × 200 harness.
#[test]
#[ignore = "requires GPU backend"]
fn viewtree_overflow_clips_content_to_container_bounds() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(200, 200)).expect("harness");

    // 1. A ViewTree container with overflow:hidden and a 24 px radius clips its
    // child to its rounded rect, anti-aliased, through an alpha mask.
    {
        let (red, blue) = (Color::rgb(230, 51, 51), Color::rgb(51, 102, 230));
        let child = View::new()
            .with_style(|s| s.width_percent(100.0).height_percent(100.0).background(red));
        let container = View::new()
            .with_style(|s| {
                s.width(180.0)
                    .height(180.0)
                    .overflow(Overflow::Hidden)
                    .corner_radius(Radius::Px(24.0))
                    .background(blue)
            })
            .child(child);
        let root = View::new()
            .with_style(|s| {
                s.width(200.0)
                    .height(200.0)
                    .center()
                    .background(Color::BLACK)
            })
            .child(container);
        let frame = render(&mut harness, &scene(200, 200, root));
        frame.capture("overflow_clip/viewtree_overflow_rounded");

        let clip = Placed::rounded([10.0, 10.0, 180.0, 180.0], [24.0; 4]);
        let (red, blue) = (linear_rgb(red), linear_rgb(blue));
        let distance = |p| clip.distance(p);
        assert_clear_pixels(&frame, [0, 0, 200, 200], distance, red, BLACK, "the clip");

        // What a pixel the shape covers by `c` stores: the child over the
        // container's background, each drawn at that coverage over black.
        let conflated = |c: f32| over(over(BLACK, blue, c), red, c);
        let coverage_of = |x: u32, y: u32| {
            let pixel = frame.at(x, y);
            let off = |c: f32| -> f32 {
                let blend = conflated(c).map(srgb_byte);
                (0..3)
                    .map(|i| f32::from(blend[i].abs_diff(pixel[i])).powi(2))
                    .sum()
            };
            let coarse = (0..=200)
                .map(|i| i as f32 / 200.0)
                .min_by(|a, b| off(*a).total_cmp(&off(*b)));
            let coarse = coarse.unwrap_or(0.0);
            (-50..=50)
                .map(|i| (coarse + i as f32 / 10_000.0).clamp(0.0, 1.0))
                .min_by(|a, b| off(*a).total_cmp(&off(*b)))
                .unwrap_or(coarse)
        };
        frame.assert_stores(
            2,
            "edge pixels: the child over its container's background",
            |x, y| {
                (clip.at_pixel(x, y).abs() <= CLEAR_OF_EDGE).then(|| conflated(coverage_of(x, y)))
            },
        );
        let edge = pixels([0, 0, 200, 200])
            .filter(|&(x, y)| clip.at_pixel(x, y).abs() <= CLEAR_OF_EDGE)
            .collect::<Vec<_>>();
        let inside = pixels([0, 0, 200, 200])
            .filter(|&(x, y)| clip.at_pixel(x, y) < -CLEAR_OF_EDGE)
            .count();
        let covered = inside as f32 + edge.iter().map(|&(x, y)| coverage_of(x, y)).sum::<f32>();
        let area = 180.0 * 180.0 - (4.0 - PI) * 24.0 * 24.0;
        let budget = AREA_BUDGET_PER_EDGE_PIXEL * edge.len() as f32;
        assert!(
            (covered - area).abs() <= budget,
            "the clip covers {covered:.2} px², where its rounded rect's area is {area:.2} \
             (budget {budget:.2})"
        );
    }

    // 2. A rounded clip whose group is the frame's first draw keeps the clear colour.
    {
        let clear = wgpu::Color {
            r: 0.2,
            g: 0.4,
            b: 0.8,
            a: 1.0,
        };

        let container = View::new()
            .with_style(|s| {
                s.width(120.0)
                    .height(120.0)
                    .overflow(Overflow::Hidden)
                    .corner_radius(Radius::Px(24.0))
            })
            .child(View::new().with_style(|s| {
                s.width_percent(100.0)
                    .height_percent(100.0)
                    .background(Color::srgb(0.9, 0.2, 0.2))
            }));
        let root = View::new()
            .with_style(|s| s.width(200.0).height(200.0).center())
            .child(container);
        let groups = scene(200, 200, root);

        let pixels = harness
            .render_clipped_groups(&groups, clear)
            .expect("Render failed");
        let at = |x, y| crate::common::pixel_at(&pixels, x, y, 200).expect("in bounds");

        let unpainted = at(5, 5);
        assert!(
            unpainted[3] == 255 && unpainted[2] > unpainted[0],
            "outside the container shows the opaque blue clear, got {unpainted:?}"
        );
        assert_eq!(
            at(41, 41),
            unpainted,
            "the masked-out corner shows the clear"
        );
        let inside = at(100, 100);
        assert!(
            inside[0] > 200 && inside[2] < 100,
            "inside is the red child, got {inside:?}"
        );
    }

    // 3. overflow:hidden without a radius clips by scissor, matching a plain view.
    {
        let orange = Color::rgb(230, 153, 26);
        let child = View::new().with_style(|s| s.width(300.0).height(300.0).background(orange));
        let container = View::new()
            .with_style(|s| {
                s.width(140.0)
                    .height(140.0)
                    .overflow(Overflow::Hidden)
                    .background(Color::rgb(51, 51, 77))
            })
            .child(child);
        let root = |content: View| {
            View::new()
                .with_style(|s| {
                    s.width(200.0)
                        .height(200.0)
                        .center()
                        .background(Color::BLACK)
                })
                .child(content)
        };
        let frame = render(&mut harness, &scene(200, 200, root(container)));
        frame.capture("overflow_clip/viewtree_overflow_rect_only");

        let fill = linear_rgb(orange);
        frame.assert_stores(1, "the scissored child", |x, y| {
            let inside = (30..170).contains(&x) && (30..170).contains(&y);
            Some(if inside { fill } else { BLACK })
        });

        let plain = View::new().with_style(|s| s.width(140.0).height(140.0).background(orange));
        let reference = render(&mut harness, &scene(200, 200, root(plain)));
        compare_renders(
            "overflow_clip/viewtree_overflow_rect_only",
            &reference.pixels,
            &frame.pixels,
            200,
            200,
            Fuzz::EXACT,
        )
        .unwrap_or_else(|mismatch| panic!("{mismatch}"));
    }

    // 4. Cached scroll content drawn inline stops at its viewport.
    {
        let orange = Color::rgb(230, 153, 26);
        let rows = (0..5)
            .map(|_| {
                View::new().with_style(move |s| s.width(140.0).height(40.0).background(orange))
            })
            .collect::<Vec<_>>();
        let scroller = View::new()
            .key("scroller")
            .with_style(|s| {
                s.width(140.0)
                    .height(100.0)
                    .column()
                    .gap(Space::Px(0.0))
                    .overflow(Overflow::Scroll)
                    .cache_scroll_content(true)
            })
            .children(rows);
        let root = |content: View| {
            View::new()
                .with_style(|s| s.width(200.0).height(200.0).center())
                .child(content)
        };
        let frame = render(&mut harness, &scene(200, 200, root(scroller)));
        frame.capture("overflow_clip/cached_scroll_content_inline");

        let fill = linear_rgb(orange);
        frame.assert_stores(1, "the scroll content", |x, y| {
            let inside = (30..170).contains(&x) && (50..150).contains(&y);
            Some(if inside { fill } else { BLACK })
        });

        let plain = View::new().with_style(|s| s.width(140.0).height(100.0).background(orange));
        let reference = render(&mut harness, &scene(200, 200, root(plain)));
        compare_renders(
            "overflow_clip/cached_scroll_content_inline",
            &reference.pixels,
            &frame.pixels,
            200,
            200,
            Fuzz::EXACT,
        )
        .unwrap_or_else(|mismatch| panic!("{mismatch}"));
    }
}
