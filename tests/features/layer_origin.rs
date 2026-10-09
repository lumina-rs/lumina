//! A layer draws all of its content, wherever its origin sits.
//!
//! A filtered view renders into a layer of its own, through a viewport offset
//! that puts the layer's origin at the target's corner. Content left of or
//! above the window's origin has negative coordinates there and is still the
//! layer's content: a drop shadow casts it on screen, and a cached layer that
//! slides on screen shows it.

use lumina::api::{Color, Filter, Position, Style, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext, Overflow};

const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const SIZE: (u32, u32) = (240, 140);
/// Levels a sampled channel may differ from the colour the view paints.
const TOLERANCE: u8 = 3;
const RED: [u8; 3] = [230, 26, 26];
const GREEN: [u8; 3] = [26, 200, 60];

fn srgb([r, g, b]: [u8; 3]) -> Color {
    Color::srgb(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    )
}

/// A `width`×`height` box at `(left, top)` painted `rgb`, filtered by `filter`.
fn filtered_box(
    (left, top): (f32, f32),
    (width, height): (f32, f32),
    rgb: [u8; 3],
    filter: Filter,
) -> View {
    View::new().style(
        Style::new()
            .position(Position::Absolute)
            .left(left)
            .top(top)
            .width(width)
            .height(height)
            .background(srgb(rgb))
            .filter(filter),
    )
}

/// `child` under a clipping root the size of the window, laid out.
fn laid_out(child: View) -> ViewTree {
    let root = View::new()
        .style(
            Style::new()
                .width(SIZE.0 as f32)
                .height(SIZE.1 as f32)
                .overflow(Overflow::Hidden),
        )
        .child(child);
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(SIZE.0 as f32, SIZE.1 as f32)
        .expect("layout");
    tree
}

/// Asserts every `(x, y)` pixel in `points` reads `rgb`, naming how many do
/// not and the first few.
fn assert_all(pixels: &[u8], points: impl Iterator<Item = (u32, u32)>, rgb: [u8; 3]) {
    let wrong: Vec<((u32, u32), [u8; 3])> = points
        .filter_map(|(x, y)| {
            let i = ((y * SIZE.0 + x) * 4) as usize;
            let got = [pixels[i], pixels[i + 1], pixels[i + 2]];
            let off = got.iter().zip(rgb).any(|(g, w)| g.abs_diff(w) > TOLERANCE);
            off.then_some(((x, y), got))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "{} pixels are not {rgb:?}; the first: {:?}",
        wrong.len(),
        &wrong[..wrong.len().min(4)]
    );
}

fn context() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(SIZE.0, SIZE.1))).expect("context")
}

/// Renders a blurred box at `from`, then at `to`, where it is wholly on
/// screen, and returns the second frame and its layer cache stats.
fn slide(from: (f32, f32), to: (f32, f32)) -> (Vec<u8>, (u32, u32)) {
    let mut ctx = context();
    let blurred = |at| filtered_box(at, (100.0, 60.0), RED, Filter::Blur(2.0));

    ctx.render_clipped_view_tree(&laid_out(blurred(from)), CLEAR)
        .expect("first frame");
    ctx.compositor_mut().take_layer_filter_cache_stats();
    let pixels = ctx
        .render_clipped_view_tree(&laid_out(blurred(to)), CLEAR)
        .expect("second frame");
    (pixels, ctx.compositor_mut().take_layer_filter_cache_stats())
}

/// Half the box starts left of the window. The layer it renders there is the
/// one the cache serves once it slides on screen, so that half has to have
/// been drawn too.
#[test]
#[ignore = "requires GPU backend"]
fn a_blurred_layer_slid_in_from_the_left_draws_whole() {
    let (pixels, stats) = slide((-40.0, 40.0), (60.0, 40.0));

    assert_eq!(stats, (1, 0), "the slide reuses the first frame's layer");
    let row = (70..150).map(|x| (x, 70));
    assert_all(&pixels, row, RED);
}

#[test]
#[ignore = "requires GPU backend"]
fn a_blurred_layer_slid_in_from_the_top_draws_whole() {
    let (pixels, stats) = slide((60.0, -30.0), (60.0, 50.0));

    assert_eq!(stats, (1, 0), "the slide reuses the first frame's layer");
    let column = (60..100).map(|y| (110, y));
    assert_all(&pixels, column, RED);
}

/// Thirty of the box's forty pixels sit left of the window; the shadow they
/// cast falls on screen, at x 70 to 100, on the very first frame.
#[test]
#[ignore = "requires GPU backend"]
fn a_drop_shadow_cast_from_past_the_left_edge_draws() {
    let mut ctx = context();
    let shadowed = filtered_box(
        (-30.0, 40.0),
        (40.0, 40.0),
        RED,
        Filter::DropShadow {
            offset: [100.0, 0.0],
            blur: 0.0,
            color: srgb(GREEN),
        },
    );

    let pixels = ctx
        .render_clipped_view_tree(&laid_out(shadowed), CLEAR)
        .expect("render");
    let cast_from_off_screen = (72..98).flat_map(|x| (46..74).map(move |y| (x, y)));
    assert_all(&pixels, cast_from_off_screen, GREEN);
}
