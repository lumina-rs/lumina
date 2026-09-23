//! Golden image tests for CSS over-half corner radii.
//!
//! CSS `border-radius` lets the two arcs sharing an edge consume the whole
//! edge: oversubscribed radii scale by a single factor (the overlap rule,
//! `normalize_corner_radii`), so a corner arc may legally be taller than half
//! the box and cross its midlines. The quadrant rounded-box SDF could not
//! express these shapes; the general path evaluates them exactly. These
//! goldens pin the full View → scene → compositor pipeline for both the fill
//! path (sdf.wgsl) and the overflow:hidden rounded-clip path (the alpha-mask
//! promotion through material.wgsl).

use lumina::Radius;
use lumina::api::{Color, Overflow, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

/// Renders `root` through the real scene generation and compares against the
/// stored golden.
fn render_views(golden_name: &str, width: u32, height: u32, root: View) {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new(width, height)).expect("create harness");

    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let interaction = InteractionContext::new();
    let scene = tree.generate_clipped_scene_uncached(&interaction, 0.0);

    let result = harness
        .render_clipped_groups_and_compare(golden_name, &scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");

    assert!(
        result.matches,
        "{golden_name} regressed: {:.2}% of pixels differ",
        result.diff_percentage()
    );
}

/// Fill shapes whose arcs cross the box midlines, straight from raw CSS-style
/// radii (the engine normalizes at lowering):
/// - the gel-shine band: [96, 96, 24, 24] on 258 × 27.7 → [22.2, 22.2,
///   5.5, 5.5], top arcs taller than half the band, side edges fully consumed;
/// - a tall-narrow column with arcs over half the *width*;
/// - opposite over-half corners ([28, 0, 28, 0] on 40 × 30) — overlapping
///   governing regions, the hardest selection case;
/// - the uniform `border-radius: 1000px` pill idiom as a control (must stay
///   a plain capsule).
#[test]
#[ignore = "requires GPU backend"]
fn golden_over_half_shapes() {
    let band = View::new().with_style(|s| {
        s.absolute()
            .top(24.0)
            .left(24.0)
            .width(258.0)
            .height(27.7)
            .corner_radii([
                Radius::Px(96.0),
                Radius::Px(96.0),
                Radius::Px(24.0),
                Radius::Px(24.0),
            ])
            .background(Color::srgb(0.95, 0.80, 0.30))
    });

    let column = View::new().with_style(|s| {
        s.absolute()
            .top(24.0)
            .left(306.0)
            .width(20.0)
            .height(120.0)
            .corner_radii([
                Radius::Px(18.0),
                Radius::Px(2.0),
                Radius::Px(2.0),
                Radius::Px(18.0),
            ])
            .background(Color::srgb(0.35, 0.75, 0.95))
    });

    let leaf = View::new().with_style(|s| {
        s.absolute()
            .top(76.0)
            .left(24.0)
            .width(40.0)
            .height(30.0)
            .corner_radii([
                Radius::Px(28.0),
                Radius::Px(0.0),
                Radius::Px(28.0),
                Radius::Px(0.0),
            ])
            .background(Color::srgb(0.55, 0.90, 0.45))
    });

    let pill = View::new().with_style(|s| {
        s.absolute()
            .top(76.0)
            .left(88.0)
            .width(120.0)
            .height(40.0)
            .corner_radius(Radius::Px(1000.0))
            .background(Color::srgb(0.90, 0.45, 0.65))
    });

    let root = View::new()
        .with_style(|s| s.width(344.0).height(168.0))
        .child(band)
        .child(column)
        .child(leaf)
        .child(pill);

    render_views("corner_radius/over_half_shapes", 344, 168, root);
}

/// An overflow:hidden container with over-half radii ([96, 96, 24, 24] on
/// 258 × 100 → [80, 80, 20, 20], top arcs taller than half the box) clipping
/// a full-bleed child: the visible silhouette is the normalized CSS shape,
/// cut by the auto-promoted alpha mask rather than the fill SDF.
#[test]
#[ignore = "requires GPU backend"]
fn golden_over_half_clip() {
    let spill = View::new().with_style(|s| {
        s.absolute()
            .top(-20.0)
            .left(-20.0)
            .width(298.0)
            .height(140.0)
            .background(Color::srgb(0.95, 0.55, 0.20))
    });
    // A contrasting stripe across the top arcs, so the clip is visibly doing
    // per-pixel work where the arcs cross the container midline.
    let stripe = View::new().with_style(|s| {
        s.absolute()
            .top(30.0)
            .left(-20.0)
            .width(298.0)
            .height(16.0)
            .background(Color::srgb(0.20, 0.35, 0.85))
    });

    let container = View::new()
        .with_style(|s| {
            s.absolute()
                .top(20.0)
                .left(21.0)
                .width(258.0)
                .height(100.0)
                .corner_radii([
                    Radius::Px(96.0),
                    Radius::Px(96.0),
                    Radius::Px(24.0),
                    Radius::Px(24.0),
                ])
                .overflow(Overflow::Hidden)
        })
        .child(spill)
        .child(stripe);

    let root = View::new()
        .with_style(|s| s.width(300.0).height(140.0))
        .child(container);

    render_views("corner_radius/over_half_clip", 300, 140, root);
}

/// Text inside an over-half-radius clip container must flow through the
/// auto-promoted alpha-mask path and render (sibling of the goldened tests
/// above, so their baselines stay untouched).
///
/// The container sits at x=160 with width 120 — past its own texture-local
/// coordinate range on the x axis, the geometry that masked the window-space
/// vs texture-local clip bug the first time.
#[test]
#[ignore = "requires GPU backend"]
fn over_half_clip_renders_text() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(300, 140)).expect("create harness");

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

    let mut bright = 0usize;
    for y in 20..120usize {
        for x in 160..280usize {
            let o = y * 300 * 4 + x * 4;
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
