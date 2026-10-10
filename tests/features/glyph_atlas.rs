//! Every glyph a frame asks for draws, and draws as itself.
//!
//! The glyph atlas is a cache: it grows to a maximum, then evicts what the
//! frame being drawn does not use. Nothing it does may cost a frame a glyph
//! the atlas could hold — not growth, not a full atlas whose shelves were all
//! used recently — and eviction may never overwrite a glyph the same frame
//! draws, which is what still text served from the text instance cache
//! would otherwise be.
//!
//! Each scene runs on an atlas the builder's smallest, 256 texels a side, so a
//! few lines of text fill it.

use lumina::api::{Style, View};
use lumina::layout::ViewTree;
use lumina::{Color, Dropped, HeadlessConfig, HeadlessContext, Overflow};

const W: u32 = 400;
const H: u32 = 300;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
/// The smallest atlas side `CompositorBuilder` allows.
const SMALL: u32 = 256;

/// A text context whose glyph atlas starts `size` texels a side and grows to
/// `max_size`.
fn context(size: u32, max_size: u32) -> HeadlessContext {
    let config = HeadlessConfig::new(W, H)
        .with_text()
        .glyph_atlas(size, max_size);
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

fn laid_out(ctx: &mut HeadlessContext, root: View) -> ViewTree {
    let mut tree = ViewTree::new(root).expect("tree");
    let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
    tree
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

/// White `text` at `size`, placed at `(left, top)`.
fn label(text: &str, size: f32, left: f32, top: f32) -> View {
    View::new()
        .text(text)
        .font_size(size)
        .text_color(Color::WHITE)
        .style(Style::new().absolute().left(left).top(top))
}

/// One line of `glyphs` at each of `sizes`, every line at `top`.
fn lines(glyphs: &str, sizes: &[f32], top: f32) -> Vec<View> {
    sizes
        .iter()
        .map(|&size| label(glyphs, size, 0.0, top))
        .collect()
}

/// The rows `rows` of an RGBA frame `W` pixels wide.
fn band(frame: &[u8], rows: std::ops::Range<u32>) -> &[u8] {
    let row = W as usize * 4;
    &frame[rows.start as usize * row..rows.end as usize * row]
}

/// The atlas's side, in texels.
fn atlas_side(ctx: &mut HeadlessContext) -> u32 {
    let (_, atlas) = ctx.compositor_mut().text_resources_mut().expect("text");
    atlas.size()
}

/// Still text is the oldest content a least-recently-used atlas sees: it was
/// rasterized once and has been served from the instance cache since. When a
/// full atlas makes room for new glyphs, the frame that still draws it must
/// not lose its glyphs to them.
#[test]
#[ignore = "requires GPU backend"]
fn still_text_draws_as_itself_while_the_atlas_evicts() {
    // Five seconds at 60 Hz.
    const STILL_FRAMES: usize = 301;
    let mut ctx = context(SMALL, SMALL);
    let still = || label("Still here", 32.0, 10.0, 10.0);
    let alone = laid_out(&mut ctx, window(vec![still()]));
    let before = ctx
        .render_clipped_view_tree(&alone, CLEAR)
        .expect("the label alone draws");

    // Sizes beside the label's, in glyphs it does not use: the atlas fills
    // around the label until no gap is wide enough for a capital.
    ctx.allow_dropped(
        Dropped::Glyph,
        "the filler holds more glyph area than the atlas",
    );
    let mut filler = vec![still()];
    filler.extend(lines(
        "abcdfgjkmnopqsuvwxyz0123456789",
        &[28.0, 29.0, 30.0, 31.0, 33.0, 34.0],
        150.0,
    ));
    let filled = laid_out(&mut ctx, window(filler));
    for _ in 0..4 {
        ctx.render_clipped_view_tree(&filled, CLEAR)
            .expect("an allowed drop returns the frame");
    }
    for _ in 0..STILL_FRAMES {
        ctx.render_clipped_view_tree(&alone, CLEAR)
            .expect("the label alone draws");
    }

    // Capitals the atlas has not seen, at the label's size: the label's own
    // shelf would fit them.
    let fresh = laid_out(
        &mut ctx,
        window(vec![still(), label("MNVWXZ", 32.0, 10.0, 200.0)]),
    );
    let after = ctx
        .render_clipped_view_tree(&fresh, CLEAR)
        .expect("the frame draws");
    assert!(
        band(&before, 0..80) == band(&after, 0..80),
        "the still label must draw its own glyphs in the frame that evicts"
    );
    let report = ctx.last_fidelity_report();
    assert_eq!(report.dropped(Dropped::Glyph), 0, "{report}");
}

/// Growing the atlas never costs a glyph: a frame whose glyphs outgrow the
/// starting atlas, but not the largest, draws whole on its first frame.
#[test]
#[ignore = "requires GPU backend"]
fn glyphs_that_outgrow_the_starting_atlas_draw_on_their_first_frame() {
    let mut ctx = context(SMALL, 4 * SMALL);
    let tree = laid_out(
        &mut ctx,
        window(lines(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
            &[48.0, 50.0, 52.0, 54.0, 56.0, 58.0, 60.0, 62.0],
            0.0,
        )),
    );

    ctx.render_clipped_view_tree(&tree, CLEAR)
        .expect("every glyph draws on the first frame");
    assert!(
        atlas_side(&mut ctx) > SMALL,
        "the scene must outgrow the starting atlas to test growth"
    );
}

const FIRST_HALF: &str = "ABCDEFGHIJKLM";
const SECOND_HALF: &str = "NOPQRSTUVWXYZ";

/// Lines of `glyphs` that fill most of the smallest atlas: two such sets do
/// not fit it together.
fn half_atlas(glyphs: &str) -> Vec<View> {
    lines(glyphs, &[30.0, 32.0, 34.0, 36.0, 38.0], 0.0)
}

/// A full atlas makes room by evicting what the frame being drawn does not
/// use, however recently it was used: the glyphs of the previous frame give
/// way to this frame's.
#[test]
#[ignore = "requires GPU backend"]
fn the_previous_frames_glyphs_make_room_for_this_frames() {
    let mut together = context(SMALL, SMALL);
    let mut both = half_atlas(FIRST_HALF);
    both.extend(half_atlas(SECOND_HALF));
    let both = laid_out(&mut together, window(both));
    together.allow_dropped(Dropped::Glyph, "the two sets outgrow the atlas together");
    together
        .render_clipped_view_tree(&both, CLEAR)
        .expect("an allowed drop returns the frame");
    let report = together.last_fidelity_report();
    assert!(
        report.dropped(Dropped::Glyph) > 0,
        "the sets must not fit the atlas together: {report}"
    );

    let mut ctx = context(SMALL, SMALL);
    let first = laid_out(&mut ctx, window(half_atlas(FIRST_HALF)));
    let second = laid_out(&mut ctx, window(half_atlas(SECOND_HALF)));
    ctx.render_clipped_view_tree(&first, CLEAR)
        .expect("the first set draws whole");
    ctx.render_clipped_view_tree(&second, CLEAR)
        .expect("the second set draws whole, in the space the first gives up");
    ctx.render_clipped_view_tree(&first, CLEAR)
        .expect("and the first again, in the space the second gives up");
}
