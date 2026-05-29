//! Golden coverage for the render-to-texture (RTT) path used by ViewTrees with
//! a non-identity `RenderTransform` (scale/opacity).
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
//! card composited over the clear color.

use lumina::api::{Color, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{RenderTransform, ViewTree};
use lumina::testing::GoldenTest;

const W: u32 = 200;
const H: u32 = 200;
const GOLDEN_DIR: &str = "tests/golden/rtt_transform";

fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

#[test]
#[ignore = "requires GPU backend"]
fn rtt_transform_scaled_view_renders_content() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // A teal card containing a red inner square. Scaling to 0.8 forces the RTT
    // path; a correct render shows both rectangles, not noise.
    let root = View::new()
        .style(Style::new().width(160.0).height(160.0))
        .background(Color::rgb(40, 90, 110))
        .child(
            View::new()
                .style(Style::new().width(80.0).height(80.0))
                .background(Color::rgb(220, 60, 60)),
        );
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(160.0, 160.0).expect("Layout failed");
    tree.set_transform(RenderTransform::with_all((20.0, 20.0), 0.8, 1.0));
    assert!(tree.needs_rtt(), "scale 0.8 must trigger the RTT path");

    let pixels = ctx
        .render_view_tree(
            &tree,
            wgpu::Color {
                r: 0.05,
                g: 0.05,
                b: 0.08,
                a: 1.0,
            },
        )
        .expect("render_view_tree failed");

    let golden = GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(2)
        .with_create_if_missing(should_update_golden());
    let result = golden
        .compare("scaled_card", &pixels, W, H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "RTT-transform golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
