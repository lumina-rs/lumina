//! A tree with nothing to clip draws the same picture on the flat path and
//! the clipped path.
//!
//! Two routes, one picture: [`HeadlessFrame::animated_view_tree`] sorts the
//! frame into one list and composites it with automatic backdrop extraction;
//! [`HeadlessFrame::animated_clipped_view_tree`] draws clip groups in phases.
//! Where nothing is clipped, the phases have nothing to separate, so every
//! pixel must agree — on any GPU, which is what makes this an invariant
//! rather than a golden.
//!
//! [`HeadlessFrame::animated_view_tree`]: lumina::HeadlessFrame::animated_view_tree
//! [`HeadlessFrame::animated_clipped_view_tree`]: lumina::HeadlessFrame::animated_clipped_view_tree

use lumina::api::design::{Radius, Space};
use lumina::api::{Color, ContinuousAnimation, Style, StyleOverride, View};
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

/// Every kind of thing a view paints, none of it clipped.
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
            View::new().style(boxed(33.3, 20.4).background(blue)),
        ]))
        .child(row(vec![
            View::new()
                .key("spinner")
                .style(boxed(20.0, 20.0).background(blue))
                .animate(ContinuousAnimation::Rotate(0.5)),
            View::new()
                .key("shaker")
                .style(boxed(70.0, 24.0).background(red))
                .animate(ContinuousAnimation::Shake {
                    frequency: 3.0,
                    amplitude: 6.0,
                    angle: 0.0,
                    phase: 0.1,
                })
                .child(label("Shake")),
            View::new()
                .key("hover")
                .style(boxed(70.0, 24.0).background(blue))
                .hover_style(StyleOverride::new().background(red))
                .child(label("Hover")),
            View::new()
                .key("moved")
                .style(boxed(50.0, 24.0).background(red))
                .child(label("Moved")),
        ]))
}

/// Frosted glass over stripes: the backdrop both routes must blur alike.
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

/// A context at `scale` with `root` laid out in it, mid-hover and a fraction
/// of a second into its animations.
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
    let state = ctx.interaction_state_mut();
    state.set_hovered(Some("hover"));
    state.update_animations(0.05);
    state.set_time(0.25);
    (ctx, tree)
}

/// Renders `tree` on both paths and asserts every pixel agrees, saving both
/// renders under `DEBUG_DIR` when they do not.
fn assert_paths_agree(name: &str, ctx: &mut HeadlessContext, tree: &ViewTree) {
    let flat = ctx
        .frame(CLEAR)
        .animated_view_tree(tree)
        .render()
        .expect("flat render");
    let clipped = ctx
        .frame(CLEAR)
        .animated_clipped_view_tree(tree, 1.0)
        .render()
        .expect("clipped render");

    let (width, height) = ctx.dimensions();
    let differing: Vec<u32> = flat
        .as_chunks::<4>()
        .0
        .iter()
        .zip(clipped.as_chunks::<4>().0)
        .enumerate()
        .filter(|(_, (a, b))| a != b)
        .map(|(pixel, _)| pixel as u32)
        .collect();
    if differing.is_empty() {
        return;
    }

    let largest = flat
        .iter()
        .zip(&clipped)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0);
    let (min_x, min_y, max_x, max_y) =
        differing
            .iter()
            .fold((u32::MAX, u32::MAX, 0, 0), |(x0, y0, x1, y1), pixel| {
                let (x, y) = (pixel % width, pixel / width);
                (x0.min(x), y0.min(y), x1.max(x), y1.max(y))
            });
    let save = |path: &str, pixels: &[u8]| {
        let _ = std::fs::create_dir_all(DEBUG_DIR);
        let _ = image::save_buffer(path, pixels, width, height, image::ColorType::Rgba8);
    };
    save(&format!("{DEBUG_DIR}/{name}_flat.png"), &flat);
    save(&format!("{DEBUG_DIR}/{name}_clipped.png"), &clipped);
    panic!(
        "{name}: {} pixels differ, by up to {largest} levels, within \
         ({min_x}, {min_y})–({max_x}, {max_y}); renders saved under {DEBUG_DIR}",
        differing.len()
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn an_unclipped_tree_draws_alike_on_both_paths() {
    for scale in [1.0, 2.0] {
        let (mut ctx, tree) = laid_out(scale, painted());
        assert_paths_agree(&format!("painted_{scale}x"), &mut ctx, &tree);
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn an_unclipped_backdrop_draws_alike_on_both_paths() {
    for scale in [1.0, 2.0] {
        let (mut ctx, tree) = laid_out(scale, glass());
        assert_paths_agree(&format!("glass_{scale}x"), &mut ctx, &tree);
    }
}
