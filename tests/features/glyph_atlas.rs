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

use lumina::api::{SpanStyle, Style, StyledSpan, View};
use lumina::layout::ViewTree;
use lumina::testing::{Fuzz, compare_renders};
use lumina::{Color, Dropped, HeadlessConfig, HeadlessContext, Overflow};

const W: u32 = 400;
const H: u32 = 300;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
/// The smallest atlas side `CompositorBuilder` allows.
const SMALL: u32 = 256;

/// A text context whose glyph atlas starts `size` texels a side and grows to
/// `max_size` with the default page cap.
fn context(size: u32, max_size: u32) -> HeadlessContext {
    let config = HeadlessConfig::new(W, H)
        .with_text()
        .glyph_atlas(size, max_size);
    pollster::block_on(HeadlessContext::new(config)).expect("headless context")
}

/// A single-page text context (`max_pages = 1`) for testing single-page LRU
/// eviction under capacity pressure.
fn single_page_context(size: u32, max_size: u32) -> HeadlessContext {
    let config = HeadlessConfig::new(W, H)
        .with_text()
        .glyph_atlas(size, max_size)
        .glyph_atlas_max_pages(1);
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
    let mut ctx = single_page_context(SMALL, SMALL);
    let still = || label("Still here", 32.0, 10.0, 10.0);
    let alone = laid_out(&mut ctx, window(vec![still()]));
    let before = ctx
        .render_view_tree(&alone, CLEAR)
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
        ctx.render_view_tree(&filled, CLEAR)
            .expect("an allowed drop returns the frame");
    }
    for _ in 0..STILL_FRAMES {
        ctx.render_view_tree(&alone, CLEAR)
            .expect("the label alone draws");
    }

    // Capitals the atlas has not seen, at the label's size: the label's own
    // shelf would fit them.
    let fresh = laid_out(
        &mut ctx,
        window(vec![still(), label("MNVWXZ", 32.0, 10.0, 200.0)]),
    );
    let after = ctx
        .render_view_tree(&fresh, CLEAR)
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

    ctx.render_view_tree(&tree, CLEAR)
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
    let mut together = single_page_context(SMALL, SMALL);
    let mut both = half_atlas(FIRST_HALF);
    both.extend(half_atlas(SECOND_HALF));
    let both = laid_out(&mut together, window(both));
    together.allow_dropped(Dropped::Glyph, "the two sets outgrow the atlas together");
    together
        .render_view_tree(&both, CLEAR)
        .expect("an allowed drop returns the frame");
    let report = together.last_fidelity_report();
    assert!(
        report.dropped(Dropped::Glyph) > 0,
        "the sets must not fit the atlas together: {report}"
    );

    let mut ctx = single_page_context(SMALL, SMALL);
    let first = laid_out(&mut ctx, window(half_atlas(FIRST_HALF)));
    let second = laid_out(&mut ctx, window(half_atlas(SECOND_HALF)));
    ctx.render_view_tree(&first, CLEAR)
        .expect("the first set draws whole");
    ctx.render_view_tree(&second, CLEAR)
        .expect("the second set draws whole, in the space the first gives up");
    ctx.render_view_tree(&first, CLEAR)
        .expect("and the first again, in the space the second gives up");
}

// =========================================================================
// Multi-page texture_2d_array<f32> glyph atlas GPU tests
// =========================================================================

/// A single string spanning page 0 and page 1 renders pixel-identically to a
/// single-page atlas in a single plain-text draw call.
#[test]
#[ignore = "requires GPU backend"]
fn multi_page_plain_text_matches_single_page_in_one_draw_call() {
    let mut paged = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(SMALL, SMALL)
            .glyph_atlas_max_pages(4),
    ))
    .expect("paged context");
    let mut reference = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(1024, 1024)
            .glyph_atlas_max_pages(1),
    ))
    .expect("reference context");

    let build_scene = || {
        window(vec![
            View::new()
                .text("ABCDEFGH\nIJKLMNOP\nQRSTUVWX")
                .font_size(84.0)
                .text_color(Color::WHITE)
                .style(Style::new().absolute().left(4.0).top(4.0)),
        ])
    };
    let paged_tree = laid_out(&mut paged, build_scene());
    let ref_tree = laid_out(&mut reference, build_scene());

    let paged_px = paged
        .render_view_tree(&paged_tree, CLEAR)
        .expect("paged render");
    let ref_px = reference
        .render_view_tree(&ref_tree, CLEAR)
        .expect("reference render");

    let atlas = paged.compositor().glyph_atlas().expect("glyph atlas");
    assert!(
        atlas.page_count() >= 2,
        "expected plain text to spill to >= 2 pages, got {}",
        atlas.page_count()
    );
    assert_eq!(atlas.gpu_page_count(), atlas.page_count());
    assert_eq!(paged.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders(
        "multi_page/plain_text",
        &ref_px,
        &paged_px,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("multi-page plain text must match single-page render pixel-for-pixel");
}

/// Styled raster text (outline + shadow) spanning page 0 and page 1 renders
/// pixel-identically to a single-page atlas.
#[test]
#[ignore = "requires GPU backend"]
fn multi_page_styled_text_matches_single_page() {
    let mut paged = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(SMALL, SMALL)
            .glyph_atlas_max_pages(4),
    ))
    .expect("paged context");
    let mut reference = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(1024, 1024)
            .glyph_atlas_max_pages(1),
    ))
    .expect("reference context");

    let build_scene = || {
        window(vec![
            View::new()
                .text("ABCDEFGH\nIJKLMNOP\nQRSTUVWX")
                .font_size(84.0)
                .text_color(Color::WHITE)
                .text_outline(Color::srgb(0.95, 0.25, 0.2), 2.0)
                .text_shadow(Color::srgba(0.1, 0.5, 0.9, 0.8), [3.0, 3.0])
                .style(Style::new().absolute().left(4.0).top(4.0)),
        ])
    };
    let paged_tree = laid_out(&mut paged, build_scene());
    let ref_tree = laid_out(&mut reference, build_scene());

    let paged_px = paged
        .render_view_tree(&paged_tree, CLEAR)
        .expect("paged styled render");
    let ref_px = reference
        .render_view_tree(&ref_tree, CLEAR)
        .expect("reference styled render");

    let atlas = paged.compositor().glyph_atlas().expect("glyph atlas");
    assert!(
        atlas.page_count() >= 2,
        "expected styled text to spill to >= 2 pages, got {}",
        atlas.page_count()
    );
    assert_eq!(paged.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders(
        "multi_page/styled_text",
        &ref_px,
        &paged_px,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("multi-page styled text must match single-page render pixel-for-pixel");
}

/// Vibrant text (`vibrant_text.wgsl`) spanning page 0 and page 1 renders
/// pixel-identically to a single-page atlas.
#[test]
#[ignore = "requires GPU backend"]
fn multi_page_vibrant_text_matches_single_page() {
    let mut paged = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_vibrant_text()
            .glyph_atlas(SMALL, SMALL)
            .glyph_atlas_max_pages(4),
    ))
    .expect("paged vibrant context");
    let mut reference = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_vibrant_text()
            .glyph_atlas(1024, 1024)
            .glyph_atlas_max_pages(1),
    ))
    .expect("reference vibrant context");

    let build_scene = || {
        View::new()
            .style(
                Style::new()
                    .width(W as f32)
                    .height(H as f32)
                    .overflow(Overflow::Hidden),
            )
            .background(Color::srgb(0.12, 0.22, 0.35))
            .children(vec![
                View::new()
                    .text("ABCDEFGH\nIJKLMNOP\nQRSTUVWX")
                    .font_size(84.0)
                    .text_vibrant_auto()
                    .style(Style::new().absolute().left(4.0).top(4.0)),
            ])
    };
    let paged_tree = laid_out(&mut paged, build_scene());
    let ref_tree = laid_out(&mut reference, build_scene());

    let paged_px = paged
        .render_view_tree(&paged_tree, CLEAR)
        .expect("paged vibrant render");
    let ref_px = reference
        .render_view_tree(&ref_tree, CLEAR)
        .expect("reference vibrant render");

    let atlas = paged.compositor().glyph_atlas().expect("glyph atlas");
    assert!(
        atlas.page_count() >= 2,
        "expected vibrant text to spill to >= 2 pages, got {}",
        atlas.page_count()
    );
    assert_eq!(paged.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders(
        "multi_page/vibrant_text",
        &ref_px,
        &paged_px,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("multi-page vibrant text must match single-page render pixel-for-pixel");
}

/// Color emoji (`ColorGlyphAtlas` + `color_text.wgsl`) spanning page 0 and
/// page 1 in a single rich-text string renders pixel-identically to a
/// single-page color atlas.
#[test]
#[ignore = "requires GPU backend"]
fn multi_page_color_emoji_matches_single_page() {
    let font_bytes = crate::common::colr_fixture::build_colrv0_test_font();
    let mut paged = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .color_glyph_atlas(SMALL, SMALL)
            .color_glyph_atlas_max_pages(4),
    ))
    .expect("paged color context");
    let mut reference = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .color_glyph_atlas(1024, 1024)
            .color_glyph_atlas_max_pages(1),
    ))
    .expect("reference color context");

    assert!(paged.compositor_mut().load_font(&font_bytes).expect("text"));
    assert!(
        reference
            .compositor_mut()
            .load_font(&font_bytes)
            .expect("text")
    );

    // Single string with 6 color emoji at distinct sizes (> 256×256 total texels),
    // forcing page 0 + page 1 in one draw call.
    let emoji_line = "😀🔥😀🔥😀🔥";
    let sizes = [118.0_f32, 114.0, 110.0, 106.0, 102.0, 98.0];
    let build_scene = || {
        let mut spans = Vec::new();
        let mut byte = 0usize;
        for (ch, &sz) in emoji_line.chars().zip(&sizes) {
            let end = byte + ch.len_utf8();
            spans.push(StyledSpan::new(byte..end, SpanStyle::new().font_size(sz)));
            byte = end;
        }
        window(vec![
            View::new()
                .text(emoji_line)
                .font_size(98.0)
                .text_spans(spans)
                .style(
                    Style::new()
                        .absolute()
                        .left(4.0)
                        .top(4.0)
                        .width((W - 8) as f32),
                ),
        ])
    };

    let paged_tree = laid_out(&mut paged, build_scene());
    let ref_tree = laid_out(&mut reference, build_scene());

    let paged_px = paged
        .render_view_tree(&paged_tree, CLEAR)
        .expect("paged color emoji render");
    let ref_px = reference
        .render_view_tree(&ref_tree, CLEAR)
        .expect("reference color emoji render");

    let color_atlas = paged
        .compositor()
        .color_glyph_atlas()
        .expect("color glyph atlas");
    assert!(
        color_atlas.page_count() >= 2,
        "expected color emoji to spill to >= 2 pages, got {}",
        color_atlas.page_count()
    );
    assert_eq!(color_atlas.gpu_page_count(), color_atlas.page_count());
    assert_eq!(paged.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders(
        "multi_page/color_emoji",
        &ref_px,
        &paged_px,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("multi-page color emoji must match single-page render pixel-for-pixel");
}

/// Scalable SDF text (`SdfAtlas` + `sdf_text.wgsl`) spanning page 0 and page 1
/// in a single string renders pixel-identically to a single-page SDF atlas.
#[cfg(feature = "text-sdf")]
#[test]
#[ignore = "requires GPU backend"]
fn multi_page_sdf_text_matches_single_page() {
    let mut paged = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .sdf_atlas_max_size(SMALL)
            .sdf_atlas_max_pages(2),
    ))
    .expect("paged sdf context");
    let mut reference = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .sdf_atlas_max_size(1024)
            .sdf_atlas_max_pages(1),
    ))
    .expect("reference sdf context");

    let build_scene = || {
        window(vec![
            View::new()
                .text("ABCDEFGHIJKLMNOPQRST\nUVWXYZ0123456789")
                .font_size(24.0)
                .text_color(Color::WHITE)
                .text_scalable()
                .style(Style::new().absolute().left(10.0).top(20.0)),
        ])
    };
    let paged_tree = laid_out(&mut paged, build_scene());
    let ref_tree = laid_out(&mut reference, build_scene());

    let paged_px = paged
        .render_view_tree(&paged_tree, CLEAR)
        .expect("paged sdf render");
    let ref_px = reference
        .render_view_tree(&ref_tree, CLEAR)
        .expect("reference sdf render");

    let sdf_atlas = paged.compositor().sdf_atlas().expect("sdf atlas");
    assert!(
        sdf_atlas.page_count() >= 2,
        "expected SDF text to spill to >= 2 pages, got {}",
        sdf_atlas.page_count()
    );
    assert_eq!(sdf_atlas.gpu_page_count(), sdf_atlas.page_count());
    assert_eq!(paged.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders("multi_page/sdf_text", &ref_px, &paged_px, W, H, Fuzz::EXACT)
        .expect("multi-page SDF text must match single-page render pixel-for-pixel");
}

/// Trailing idle spill pages release after `IDLE_ATLAS_PAGE_FRAMES` frames and
/// compact the GPU `texture_2d_array` back down while preserving page 0 glyphs.
#[test]
#[ignore = "requires GPU backend"]
fn idle_spill_page_compacts_gpu_texture_and_preserves_page_zero() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(SMALL, SMALL)
            .glyph_atlas_max_pages(4),
    ))
    .expect("paged context");

    let page_zero_tree = laid_out(&mut ctx, window(vec![label("Hi", 32.0, 12.0, 12.0)]));
    let before = ctx
        .render_view_tree(&page_zero_tree, CLEAR)
        .expect("page 0 label");
    assert_eq!(ctx.compositor().glyph_atlas().unwrap().page_count(), 1);

    // Burst onto page 1+ in one frame.
    let burst_tree = laid_out(
        &mut ctx,
        window(vec![
            label("Hi", 32.0, 12.0, 12.0),
            label("ABCDEFGH\nIJKLMNOP\nQRSTUVWX", 84.0, 4.0, 50.0),
        ]),
    );
    ctx.render_view_tree(&burst_tree, CLEAR)
        .expect("burst render");
    let atlas = ctx.compositor().glyph_atlas().unwrap();
    assert!(
        atlas.page_count() >= 2 && atlas.gpu_page_count() >= 2,
        "burst must spill to >= 2 pages (pages={}, gpu={})",
        atlas.page_count(),
        atlas.gpu_page_count()
    );

    // Render only the page-0 label for 302 frames (> IDLE_ATLAS_PAGE_FRAMES = 300).
    let mut after = Vec::new();
    for _ in 0..302 {
        after = ctx
            .render_view_tree(&page_zero_tree, CLEAR)
            .expect("idle frame");
    }
    let atlas = ctx.compositor().glyph_atlas().unwrap();
    assert_eq!(atlas.page_count(), 1, "idle spill pages must release");
    assert_eq!(
        atlas.gpu_page_count(),
        1,
        "GPU texture_2d_array must compact back to 1 layer"
    );
    assert_eq!(ctx.last_fidelity_report().dropped(Dropped::Glyph), 0);

    compare_renders(
        "multi_page/after_compaction",
        &before,
        &after,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("page 0 glyphs must render identically after spill-page compaction");
}

/// Exceeding the page cap in a single frame degrades gracefully via
/// `FidelityReport` (`Dropped::Glyph`) without panicking.
#[test]
#[ignore = "requires GPU backend"]
fn page_cap_degradation_reports_dropped_glyph_without_panicking() {
    let mut ctx = pollster::block_on(HeadlessContext::new(
        HeadlessConfig::new(W, H)
            .with_text()
            .glyph_atlas(SMALL, SMALL)
            .glyph_atlas_max_pages(2),
    ))
    .expect("capped paged context");
    ctx.allow_dropped(
        Dropped::Glyph,
        "single frame intentionally exceeds 2×256×256 capacity",
    );

    let crowd = laid_out(
        &mut ctx,
        window(lines(
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789",
            &[80.0, 84.0],
            0.0,
        )),
    );
    ctx.render_view_tree(&crowd, CLEAR)
        .expect("page-capped render must not panic");

    let atlas = ctx.compositor().glyph_atlas().unwrap();
    assert_eq!(atlas.page_count(), 2);
    assert_eq!(atlas.max_pages(), 2);
    let report = ctx.last_fidelity_report();
    assert!(
        report.dropped(Dropped::Glyph) > 0,
        "exceeding 2-page cap must report Dropped::Glyph: {report}"
    );
}
