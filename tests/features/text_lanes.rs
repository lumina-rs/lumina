//! How the flat path batches and draws a frame's text.
//!
//! Every flat path (render_instances, its auto-backdrop and feedback
//! variants, and render_to_view) accumulates a z-sorted frame's text batch
//! by batch, then draws the batches in order between the quads.

use crate::common::frame::Frame;
use crate::common::zorder::{Fill, label};
use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

const W: u32 = 240;
const H: u32 = 80;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;
const WHITE: [f32; 4] = [1.0; 4];
const CARD: Fill = Fill {
    rect: [10.0, 10.0, 220.0, 60.0],
    radius: 0.0,
    z: 1.0,
    color: Color::rgb(51, 64, 89),
};

fn context() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
        .expect("headless context")
}

/// `texts` over the card through render_to_view.
fn drawn_to_view(ctx: &mut HeadlessContext, texts: Vec<PositionedText>) -> Frame {
    ctx.compositor_mut().queue_positioned_text(texts);
    ctx.render(&[CARD.instance()], CLEAR)
        .expect("the frame renders");
    Frame::new(ctx.read_pixels().expect("read back"), W, H)
}

/// `texts` over the card through render_instances.
fn drawn_by_instances(harness: &mut CompositorTestHarness, texts: Vec<PositionedText>) -> Frame {
    harness.compositor_mut().queue_positioned_text(texts);
    let pixels = harness
        .render_simple(&[CARD.instance()], CLEAR)
        .expect("the frame renders");
    Frame::new(pixels, W, H)
}

fn assert_same(name: &str, reference: &Frame, test: &Frame) {
    compare_renders(name, &reference.pixels, &test.pixels, W, H, Fuzz::EXACT)
        .unwrap_or_else(|mismatch| panic!("{mismatch}"));
}

/// A label of spaces draws no glyph, and alone below the card it is a text
/// batch of its own. It must leave the frame as it was: the label above the
/// card still draws, on both paths. render_to_view read each batch's glyphs
/// by a counter that such a batch threw off, so the label above went
/// undrawn, and render_instances refused the frame for the batch's missing
/// range.
#[test]
#[ignore = "requires GPU backend"]
fn a_label_without_glyphs_leaves_the_frame_drawn() {
    let kept = label("Kept", [20.0, 20.0, 180.0, 40.0], 28.0, 2.0, WHITE);
    let blank = label("   ", [20.0, 20.0, 180.0, 40.0], 28.0, 0.0, WHITE);

    let mut ctx = context();
    let card = drawn_to_view(&mut ctx, vec![]);
    let reference = drawn_to_view(&mut ctx, vec![kept.clone()]);
    let with_blank = drawn_to_view(&mut ctx, vec![blank.clone(), kept.clone()]);
    with_blank.capture("text_lanes/glyphless_label");
    assert!(
        card.pixels != reference.pixels,
        "the label draws over the card, or the comparison below says nothing"
    );
    assert_same("glyphless_label_to_view", &reference, &with_blank);

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let reference = drawn_by_instances(&mut harness, vec![kept.clone()]);
    let with_blank = drawn_by_instances(&mut harness, vec![blank, kept]);
    assert_same("glyphless_label_by_instances", &reference, &with_blank);
}
