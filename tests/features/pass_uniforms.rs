//! Every pass in a frame draws with its own uniforms, however many passes the
//! frame holds.
//!
//! A pass's uniforms — its viewport and offset, a vibrant label's colours —
//! sit in a buffer of their own. Buffer writes land before the submit's
//! passes run, so passes sharing a buffer all read its last write, and the
//! compositor cannot count the passes a submit holds: whoever owns the
//! encoder submits it. Each scene here asks for more passes in one frame than
//! the 64 slots the pipelines once shared.

use lumina::api::{Color, Overflow, Style, View};
use lumina::compositor::VibrantTextConfig;
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{HeadlessConfig, HeadlessContext, Radius};

/// Columns and rows of the grid each scene draws: 72 cells.
const COLUMNS: usize = 9;
const ROWS: usize = 8;
/// One cell's pitch in pixels.
const CELL_W: f32 = 48.0;
const CELL_H: f32 = 36.0;
const W: u32 = COLUMNS as u32 * CELL_W as u32;
const H: u32 = ROWS as u32 * CELL_H as u32;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.02,
    g: 0.02,
    b: 0.05,
    a: 1.0,
};

/// The top-left corner of cell `i`, in pixels.
fn cell(i: usize) -> (f32, f32) {
    ((i % COLUMNS) as f32 * CELL_W, (i / COLUMNS) as f32 * CELL_H)
}

/// Seventy-two cached scroll containers re-rendering in one frame: a text
/// pass and an SDF pass each, besides the rounded clip inside. Each draws at
/// its own place, so the frame matches the uncached render.
#[test]
#[ignore = "requires GPU backend"]
fn every_container_rerendering_in_one_frame_draws_in_place() {
    fn tree_with(cache: bool) -> ViewTree {
        let containers = (0..COLUMNS * ROWS).map(|i| {
            let (left, top) = cell(i);
            let shade = i as f32 / (COLUMNS * ROWS) as f32;
            let rounded = View::new()
                .with_style(|s| {
                    s.width(40.0)
                        .height(20.0)
                        .corner_radius(Radius::Px(8.0))
                        .overflow(Overflow::Hidden)
                })
                .child(View::new().with_style(move |s| {
                    s.width_percent(100.0)
                        .height_percent(100.0)
                        .background(Color::srgb(shade, 0.6, 0.4))
                }));
            let filler = View::new()
                .text(format!("C{i}"))
                .font_size(10.0)
                .with_style(move |s| {
                    s.width(45.0)
                        .height(60.0)
                        .background(Color::srgb(0.8, shade, 0.3))
                        .text_color(Color::WHITE)
                });
            View::new()
                .key(format!("scroller-{i}"))
                .with_style(move |s| {
                    s.absolute()
                        .left(left)
                        .top(top)
                        .width(45.0)
                        .height(30.0)
                        .column()
                        .overflow(Overflow::Scroll)
                        .cache_scroll_content(cache)
                })
                .child(filler)
                .child(rounded)
        });
        let root = View::new()
            .with_style(|s| s.width(W as f32).height(H as f32))
            .children(containers.collect::<Vec<_>>());
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(W as f32, H as f32).expect("layout");
        tree
    }

    let state = InteractionContext::new();
    let empty = std::collections::HashSet::new();
    let render = |cache: bool| -> Vec<u8> {
        let mut harness =
            pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
        let mut tree = tree_with(cache);
        let scene = tree.generate_clipped_scene_with_cache(&state, 1.0, &empty);
        let expected = if cache { COLUMNS * ROWS } else { 0 };
        assert_eq!(scene.scroll_containers.len(), expected);
        harness
            .compositor_mut()
            .queue_positioned_text(scene.text.to_vec());
        harness
            .render_clipped_groups_cached(
                &scene.quad_groups,
                CLEAR,
                1,
                &scene.scroll_containers,
                true,
            )
            .expect("render")
    };

    let cached = render(true);
    let uncached = render(false);
    let differing = cached
        .as_chunks::<4>()
        .0
        .iter()
        .zip(uncached.as_chunks::<4>().0)
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| a.abs_diff(*b) > 1))
        .count();
    assert_eq!(
        differing, 0,
        "pixels differing by more than a level from the uncached render"
    );
}

/// Seventy-two vibrant labels in one frame, each drawn with its own colours:
/// a row's labels are red, green or blue, and a label that read another's
/// uniforms would show another row's colour.
#[test]
#[ignore = "requires GPU backend"]
fn every_vibrant_label_draws_with_its_own_colours() {
    /// The channel a row's labels draw in.
    fn channel(row: usize) -> usize {
        row % 3
    }

    let labels = (0..COLUMNS * ROWS).map(|i| {
        let (left, top) = cell(i);
        let mut rgba = [0.0, 0.0, 0.0, 1.0];
        rgba[channel(i / COLUMNS)] = 1.0;
        View::new()
            .text("Mg")
            .font_size(20.0)
            // One colour on any backdrop: primary and secondary agree.
            .text_vibrant(VibrantTextConfig::with_colors(rgba, rgba))
            .style(
                Style::new()
                    .absolute()
                    .left(left)
                    .top(top)
                    .width(CELL_W)
                    .height(CELL_H),
            )
    });
    let root = View::new()
        .style(Style::new().width(W as f32).height(H as f32))
        .children(labels.collect::<Vec<_>>());

    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
        .expect("headless context");
    let mut tree = ViewTree::new(root).expect("tree");
    let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
    let pixels = ctx
        .render_clipped_view_tree(&tree, CLEAR)
        .expect("every label draws");

    let wrong: Vec<(usize, [u8; 3])> = (0..COLUMNS * ROWS)
        .filter_map(|i| {
            let (left, top) = cell(i);
            // The brightest pixel in the label's cell is glyph ink.
            let brightest = (top as u32..top as u32 + CELL_H as u32)
                .flat_map(|y| (left as u32..left as u32 + CELL_W as u32).map(move |x| (x, y)))
                .map(|(x, y)| {
                    let at = ((y * W + x) * 4) as usize;
                    [pixels[at], pixels[at + 1], pixels[at + 2]]
                })
                .max_by_key(|rgb| rgb.iter().map(|&c| u32::from(c)).sum::<u32>())?;
            let own = channel(i / COLUMNS);
            let drawn = brightest[own] > 128
                && (0..3).all(|c| c == own || brightest[c] < brightest[own] / 2);
            (!drawn).then_some((i, brightest))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "labels without their own colour (index, brightest pixel): {wrong:?}"
    );
}
