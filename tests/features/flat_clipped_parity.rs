//! Invariants for the unified view-tree render path.
//!
//! [`HeadlessFrame::view_tree`] and [`HeadlessFrame::animated_view_tree`] both
//! route through the clipped compositor pipeline:
//! - With idle interaction state, both verbs draw identical pixels at every
//!   display scale (including backdrops, transforms, filters, and clips).
//! - Multiple `.view_tree(...)` calls on one frame compose in `(z, call_order)`
//!   order so a later tree at equal z occludes an earlier tree's text.

use lumina::api::design::{Radius, Space};
use lumina::api::{Color, Filter, Overflow, Style, View};
use lumina::layout::{NodeTransform, ViewTree};
use lumina::{HeadlessConfig, HeadlessContext};

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 240.0;
const DEBUG_DIR: &str = "target/golden-debug/flat_clipped_parity";

const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.05,
    b: 0.08,
    a: 1.0,
};

fn boxed(width: f32, height: f32) -> Style {
    Style::new().width(width).height(height)
}

fn label(text: &str) -> View {
    View::new().text(text).font_size(14.0)
}

fn row(children: Vec<View>) -> View {
    View::new()
        .style(Style::new().row().gap(Space::Px(6.0)))
        .children(children)
}

/// A rich tree exercising shapes, gradients, borders, transforms, clips, and
/// filters through the unified view-tree path.
fn painted() -> View {
    let red = Color::srgb(0.9, 0.2, 0.2);
    let blue = Color::srgb(0.2, 0.3, 0.9);
    View::new()
        .style(
            boxed(WIDTH, HEIGHT)
                .column()
                .gap(Space::Px(8.0))
                .background(Color::srgb(0.1, 0.1, 0.12))
                .text_color(Color::WHITE),
        )
        .child(row(vec![
            View::new()
                .key("card")
                .style(
                    boxed(120.0, 40.0)
                        .background(blue)
                        .corner_radius(Radius::Px(8.0))
                        .border(2.0, Color::WHITE)
                        .shadow(6.0, Color::BLACK.with_alpha(0.4), [0.0, 2.0])
                        .translation(5.0, 3.0)
                        .z_index(1.0),
                )
                .child(label("Card")),
            View::new().style(
                boxed(60.0, 30.0)
                    .background(red)
                    .border(1.0, blue)
                    .border_left(4.0, Color::WHITE),
            ),
            View::new().style(
                boxed(40.0, 30.0)
                    .background(blue)
                    .outline(2.0, Color::srgb(1.0, 0.9, 0.2)),
            ),
            View::new().style(boxed(60.0, 30.0).gradient(red, blue)),
        ]))
        .child(row(vec![
            View::new()
                .style(Style::new().subtree_scale(1.5))
                .child(View::new().style(boxed(20.0, 20.0).background(red)))
                .child(label("Scaled")),
            View::new()
                .style(Style::new().subtree_opacity(0.5))
                .child(View::new().style(boxed(30.0, 20.0).background(blue)))
                .child(label("Faded")),
            View::new().style(boxed(30.0, 20.0).background(red).opacity(0.5)),
            View::new()
                .style(
                    boxed(60.0, 30.0)
                        .background(blue)
                        .corner_radius(Radius::Px(10.0))
                        .overflow(Overflow::Hidden),
                )
                .child(View::new().style(boxed(100.0, 40.0).background(red))),
            View::new().style(boxed(40.0, 30.0).background(red).filter(Filter::Blur(3.0))),
        ]))
        .child(row(vec![
            View::new()
                .key("moved")
                .style(boxed(50.0, 24.0).background(red))
                .child(label("Moved")),
        ]))
}

/// Frosted glass over stripes.
fn glass() -> View {
    let stripes = (0..8).map(|i| {
        let shade = if i % 2 == 0 { 0.85 } else { 0.25 };
        View::new().style(boxed(50.0, HEIGHT).background(Color::srgb(shade, 0.4, 1.0 - shade)))
    });
    View::new()
        .style(boxed(WIDTH, HEIGHT).row().gap(Space::Px(0.0)))
        .children(stripes.collect::<Vec<_>>())
        .child(
            View::new()
                .style(
                    boxed(200.0, 100.0)
                        .absolute()
                        .left(100.0)
                        .top(70.0)
                        .corner_radius(Radius::Px(16.0))
                        .background(Color::WHITE.with_alpha(0.2))
                        .backdrop(12.0)
                        .text_color(Color::BLACK),
                )
                .child(label("Glass")),
        )
}

/// A context at `scale` with `root` laid out in it and idle interaction state.
fn laid_out(scale: f32, root: View) -> (HeadlessContext, ViewTree) {
    let physical = |logical: f32| (logical * scale).ceil() as u32;
    let config = HeadlessConfig::new(physical(WIDTH), physical(HEIGHT)).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");
    ctx.compositor_mut().set_scale_factor(scale);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.set_scale_factor(scale);
    ctx.layout_view_tree(&mut tree, WIDTH, HEIGHT, 0.0)
        .expect("layout");
    tree.set_node_transform_by_key(
        "moved",
        NodeTransform {
            offset: (10.0, 5.0),
            scale: 1.25,
            opacity: 1.0,
        },
    );
    (ctx, tree)
}

/// Renders `tree` through both `view_tree` and `animated_view_tree` (with idle
/// interaction state) and asserts pixel equality and zero drops.
fn assert_verbs_agree(name: &str, ctx: &mut HeadlessContext, tree: &ViewTree) {
    let static_px = ctx
        .frame(CLEAR)
        .view_tree(tree)
        .render()
        .expect("view_tree render");
    assert!(
        ctx.last_fidelity_report().is_complete(),
        "{name} view_tree drops: {}",
        ctx.last_fidelity_report()
    );
    let animated_px = ctx
        .frame(CLEAR)
        .animated_view_tree(tree)
        .render()
        .expect("animated_view_tree render");
    assert!(
        ctx.last_fidelity_report().is_complete(),
        "{name} animated_view_tree drops: {}",
        ctx.last_fidelity_report()
    );
    crate::common::assert_renders_agree(
        name,
        ("view_tree", &static_px),
        ("animated_view_tree", &animated_px),
        ctx.dimensions(),
        0,
        DEBUG_DIR,
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn view_tree_and_animated_view_tree_agree_when_idle() {
    for scale in [1.0, 2.0] {
        let (mut ctx, tree) = laid_out(scale, painted());
        assert_verbs_agree(&format!("painted_{scale}x"), &mut ctx, &tree);
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn backdrop_renders_identically_across_view_tree_verbs() {
    for scale in [1.0, 2.0] {
        let (mut ctx, tree) = laid_out(scale, glass());
        assert_verbs_agree(&format!("glass_{scale}x"), &mut ctx, &tree);
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn later_view_tree_at_equal_z_occludes_earlier_trees_text() {
    let config = HeadlessConfig::new(200, 100).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config)).expect("headless context");

    let mut base = ViewTree::new(
        View::new()
            .style(boxed(200.0, 100.0).background(Color::BLACK))
            .child(
                View::new()
                    .style(Style::new().absolute().left(20.0).top(20.0))
                    .text("HIDDEN")
                    .font_size(32.0)
                    .text_color(Color::WHITE),
            ),
    )
    .expect("base tree");
    ctx.layout_view_tree(&mut base, 200.0, 100.0, 0.0)
        .expect("base layout");

    let cover_color = Color::srgb(0.1, 0.7, 0.2);
    let mut cover = ViewTree::new(
        View::new()
            .style(boxed(200.0, 100.0))
            .child(View::new().style(boxed(200.0, 100.0).background(cover_color))),
    )
    .expect("cover tree");
    ctx.layout_view_tree(&mut cover, 200.0, 100.0, 0.0)
        .expect("cover layout");

    let pixels = ctx
        .frame(CLEAR)
        .view_tree(&base)
        .view_tree(&cover)
        .render()
        .expect("multi-tree render");
    assert!(
        ctx.last_fidelity_report().is_complete(),
        "{}",
        ctx.last_fidelity_report()
    );

    // Every pixel over the text region (20..180, 20..60) must be the green
    // cover — no white glyph pixel from `base` may bleed through.
    let leaked_white = (20u32..60)
        .flat_map(|y| (20u32..180).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = ((y * 200 + x) * 4) as usize;
            pixels[at] > 180 && pixels[at + 1] > 180 && pixels[at + 2] > 180
        })
        .count();
    assert_eq!(
        leaked_white, 0,
        "later view_tree at equal z must occlude earlier tree's text"
    );
}
