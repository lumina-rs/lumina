//! The text caches keep every run a frame uses, however many there are, and
//! hold what frames have stopped using to a budget in bytes.
//!
//! Two caches sit between a run and the screen: the text renderer's shaped
//! buffers, which layout measures and drawing reads, and the compositor's
//! glyph instances, which a still run draws from. A frame that uses more runs
//! than a count would allow must not evict its own runs and remake them every
//! frame.

use lumina::api::{Style, View};
use lumina::layout::ViewTree;
use lumina::{Color, HeadlessConfig, HeadlessContext, Overflow};

const W: u32 = 1200;
const H: u32 = 800;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

fn context() -> HeadlessContext {
    let config = HeadlessConfig::new(W, H).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

/// A window-sized clipping root holding `children`.
fn window(children: Vec<View>) -> View {
    View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .overflow(Overflow::Hidden),
        )
        .children(children)
}

/// White `text` at 10 px, placed at `(left, top)`.
fn label(text: &str, left: f32, top: f32) -> View {
    View::new()
        .text(text)
        .font_size(10.0)
        .text_color(Color::WHITE)
        .style(Style::new().absolute().left(left).top(top))
}

/// A table of 30 columns and 20 rows, each cell its own run.
fn table() -> View {
    let cells = (0..20)
        .flat_map(|row| {
            (0..30).map(move |column| {
                label(
                    &format!("r{row}c{column}"),
                    column as f32 * 40.0,
                    row as f32 * 40.0,
                )
            })
        })
        .collect();
    window(cells)
}

/// Builds and lays out `root` afresh, measuring its text, as an app that
/// rebuilds its tree does.
fn laid_out(ctx: &mut HeadlessContext, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
    tree
}

fn shaped_misses(ctx: &HeadlessContext) -> u64 {
    let renderer = ctx.compositor().text_renderer().expect("text");
    renderer.buffer_cache_stats().misses
}

/// Draws the table three times on `render`'s path, laying it out each time,
/// and checks that only the first frame shaped or prepared a cell.
fn a_table_is_shaped_and_prepared_once(
    render: fn(&mut HeadlessContext, &ViewTree) -> Result<Vec<u8>, lumina::HeadlessError>,
) {
    let mut ctx = context();
    let tree = laid_out(&mut ctx, table());
    render(&mut ctx, &tree).expect("the first frame draws");
    let shaped = shaped_misses(&ctx);
    assert!(shaped >= 600, "every cell shaped once: {shaped}");

    for frame in 2..=3 {
        let tree = laid_out(&mut ctx, table());
        render(&mut ctx, &tree).expect("the frame draws");
        assert_eq!(
            shaped_misses(&ctx),
            shaped,
            "frame {frame} shaped cells again"
        );
        let prepared = ctx.compositor().text_cache_stats();
        assert_eq!(
            (prepared.hits, prepared.misses),
            (600, 0),
            "frame {frame} prepared cells again"
        );
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn a_table_of_600_cells_is_shaped_and_prepared_once_on_the_flat_path() {
    a_table_is_shaped_and_prepared_once(|ctx, tree| ctx.render_view_tree(tree, CLEAR));
}

#[test]
#[ignore = "requires GPU backend"]
fn a_table_of_600_cells_is_shaped_and_prepared_once_on_the_clipped_path() {
    a_table_is_shaped_and_prepared_once(|ctx, tree| ctx.render_clipped_view_tree(tree, CLEAR));
}

/// A run no frame uses any more is evicted at the end of a render call once
/// the unused budget is spent, so the compositor ends the shaped-buffer
/// cache's frame.
#[test]
#[ignore = "requires GPU backend"]
fn a_run_the_last_frame_did_not_use_is_held_to_the_budget() {
    let mut ctx = context();
    ctx.compositor_mut()
        .text_renderer_mut()
        .expect("text")
        .set_unused_buffer_budget(0);

    let first = laid_out(&mut ctx, window(vec![label("first", 10.0, 10.0)]));
    ctx.render_view_tree(&first, CLEAR)
        .expect("the first frame draws");
    let second = laid_out(&mut ctx, window(vec![label("second", 10.0, 10.0)]));
    ctx.render_view_tree(&second, CLEAR)
        .expect("the second frame draws");

    let stats = ctx
        .compositor()
        .text_renderer()
        .expect("text")
        .buffer_cache_stats();
    assert_eq!((stats.entries, stats.evictions), (1, 1), "{stats:?}");
}

/// A frame whose runs all hit the instance cache in place still draws its
/// own text. Two labels of one glyph count at one spot, drawn in turn, draw
/// themselves, and the first drawn again draws as it did.
///
/// It draws the second instead: the upload of the frame's glyph instances is
/// skipped when every run hit the cache without moving and the counts match
/// the last frame's, so the GPU keeps the last frame's glyphs.
#[test]
#[ignore = "requires GPU backend"]
#[should_panic(expected = "draws the last frame's text")]
fn a_frame_of_cached_runs_draws_its_own_text() {
    let mut ctx = context();
    let main = laid_out(&mut ctx, window(vec![label("Main Content", 10.0, 10.0)]));
    let modal = laid_out(&mut ctx, window(vec![label("Modal Dialog", 10.0, 10.0)]));

    let first = ctx.render_view_tree(&main, CLEAR).expect("render");
    let other = ctx.render_view_tree(&modal, CLEAR).expect("render");
    assert_ne!(first, other, "the two labels draw differently");
    let again = ctx.render_view_tree(&main, CLEAR).expect("render");
    assert!(
        again != other,
        "a frame of cached runs draws the last frame's text"
    );
    assert!(again == first, "a frame of cached runs draws its own text");
}
