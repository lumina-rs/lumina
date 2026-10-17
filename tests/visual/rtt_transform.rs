//! Coverage for the render-to-texture (RTT) path used by ViewTrees with a
//! non-identity `RenderTransform` (scale/opacity).
//!
//! The headless renderer invokes `Compositor::render_quads_and_text_to_texture`
//! whenever `tree.needs_rtt()` is true. That path converts quads into the
//! `CompactInstance` vertex format the SDF pipeline expects and syncs the
//! material/style caches before compositing the offscreen target back with the
//! transform applied.
//!
//! Regression coverage for the Phase 15 (`a0099b7`) format mismatch: the RTT
//! path wrote 128-byte `QuadInstance` data into a 68-byte
//! `CompactInstance`-layout buffer and never synced the style buffer, so a
//! transformed ViewTree rendered garbage. A correct render shows the scaled
//! card composited over the clear color, every pixel where the transform puts
//! it.

use crate::common::frame::{Frame, linear_rgb};
use lumina::api::{Color, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{RenderTransform, ViewTree};

const W: u32 = 200;
const H: u32 = 200;

#[test]
#[ignore = "requires GPU backend"]
fn rtt_transform_scaled_view_renders_content() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // A teal card containing a red inner square. Scaling to 0.8 forces the RTT
    // path; a correct render shows both rectangles, not noise.
    let teal = Color::rgb(40, 90, 110);
    let red = Color::rgb(220, 60, 60);
    let root = View::new()
        .style(Style::new().width(160.0).height(160.0))
        .background(teal)
        .child(
            View::new()
                .style(Style::new().width(80.0).height(80.0))
                .background(red),
        );
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(160.0, 160.0).expect("Layout failed");
    tree.set_transform(RenderTransform::with_all((20.0, 20.0), 0.8, 1.0));
    assert!(tree.needs_rtt(), "scale 0.8 must trigger the RTT path");

    let clear = [0.05, 0.05, 0.08];
    let pixels = ctx
        .render_view_tree(
            &tree,
            wgpu::Color {
                r: clear[0].into(),
                g: clear[1].into(),
                b: clear[2].into(),
                a: 1.0,
            },
        )
        .expect("render_view_tree failed");
    let frame = Frame::new(pixels, W, H);
    frame.capture("rtt_transform/scaled_card");

    // Scaled 0.8 about the card's centre (80, 80), then moved by (20, 20): the
    // card spans 36..164 and the square 36..100, on whole pixels, where
    // bilinear sampling reads only texels of one colour.
    frame.assert_stores(1, "the scaled card", |x, y| {
        let card = (36..164).contains(&x) && (36..164).contains(&y);
        let square = (36..100).contains(&x) && (36..100).contains(&y);
        Some(match (card, square) {
            (_, true) => linear_rgb(red),
            (true, false) => linear_rgb(teal),
            (false, false) => clear,
        })
    });
}
