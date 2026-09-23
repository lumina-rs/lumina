//! Silhouette coverage: a shape's own edge must be filtered the same way its
//! border is, so that adding or removing a stroke never moves the outline.
//!
//! The border stroke recovers true area coverage by supersampling the SDF, but
//! the fill silhouette used to run a two-pixel `smoothstep` of the distance with
//! the L1 (`fwidth`) footprint. That is both wider than a pixel and anisotropic,
//! so a borderless shape rendered a softer, half-pixel fatter outline than the
//! same shape with a stroke — a grid-aligned edge never reached full opacity
//! (byte 237 on white over black) and a 45-degree corner bled a pixel further
//! out. Both now go through `shape_coverage`.

use lumina::Radius;
use lumina::api::{Color, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

const W: u32 = 200;
const H: u32 = 200;

/// A white rounded rect on black at integer coordinates, optionally stroked with
/// a border of its own colour — which must leave the silhouette unchanged.
fn white_rect(border_width: f32) -> Vec<u8> {
    let rect = View::new().with_style(move |s| {
        let s = s
            .absolute()
            .top(30.0)
            .left(30.0)
            .width(140.0)
            .height(140.0)
            .corner_radius(Radius::Px(40.0))
            .background(Color::WHITE);
        if border_width > 0.0 {
            s.border(border_width, Color::WHITE)
        } else {
            s
        }
    });
    let root = View::new()
        .with_style(|s| s.width(W as f32).height(H as f32))
        .child(rect);

    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("create harness");
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

/// An edge that lands exactly on the pixel grid covers whole pixels, so the
/// first covered row must be the fill's true colour. The two-pixel smoothstep
/// put this at 0.84 coverage — byte 237 — leaving every unstroked edge in the
/// engine slightly transparent and slightly soft.
#[test]
#[ignore = "requires GPU backend"]
fn borderless_silhouette_saturates_on_the_pixel_grid() {
    let px = white_rect(0.0);
    let at = |x: u32, y: u32| px[((y * W + x) * 4) as usize];
    // Mid top edge, well inside the straight run: the shape's top lies on the
    // boundary between rows 29 and 30, so row 30 is the first fully covered one
    // and row 29 is entirely outside. Saturating must not come from the shape
    // growing outward, so both sides are pinned.
    assert_eq!(
        at(100, 30),
        255,
        "a grid-aligned unstroked edge must reach full opacity; got {} \
         (a two-pixel smoothstep gives 237)",
        at(100, 30)
    );
    assert_eq!(
        at(100, 29),
        0,
        "the row outside a grid-aligned edge must stay empty; got {} \
         (the edge has moved outward)",
        at(100, 29)
    );
}

/// Stroking a shape with its own fill colour is a no-op on the rendered result.
///
/// This is the property that makes the two filters interchangeable: the annulus
/// is `shape_alpha - fill_cov` and the fill is `fill_cov`, so when both carry
/// the same colour they must sum back to the plain silhouette at every pixel,
/// corner arcs included. With the silhouette on a wider, anisotropic filter the
/// 45-degree corner differed by ~60 bytes.
#[test]
#[ignore = "requires GPU backend"]
fn stroking_with_the_fill_colour_leaves_the_silhouette_unchanged() {
    let plain = white_rect(0.0);
    let stroked = white_rect(1.0);

    let mut worst = 0i32;
    let mut worst_at = (0u32, 0u32);
    for y in 0..H {
        for x in 0..W {
            let o = ((y * W + x) * 4) as usize;
            let d = (plain[o] as i32 - stroked[o] as i32).abs();
            if d > worst {
                worst = d;
                worst_at = (x, y);
            }
        }
    }
    assert!(
        worst <= 2,
        "a border in the fill's own colour must not move the silhouette; \
         worst difference {worst} bytes at {worst_at:?}"
    );
}
