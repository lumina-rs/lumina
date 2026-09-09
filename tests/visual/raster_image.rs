//! Golden coverage for `View::raster_image`: encoded bytes on a view, decoded
//! and uploaded by the headless image resolve pass, rendered through the
//! ViewTree scene path.
//!
//! The fixture is a small synthetic PNG (a red-to-blue gradient with a white
//! disc, a green block, and a dark band along the bottom), shown in a box of
//! its own aspect ratio so every `image_fit` mode agrees on the result.

use lumina::api::{Color, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::testing::GoldenTest;

const W: u32 = 240;
const H: u32 = 160;
const FIXTURE_PNG: &[u8] = include_bytes!("../fixtures/images/gradient_shapes.png");

#[test]
#[ignore = "requires GPU backend"]
fn raster_image_decoded_png() {
    let config = HeadlessConfig::new(W, H).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // 96×64 source in a 192×128 box: a 2× magnification with the fixture's
    // own 3:2 aspect, inset from the edges so the clear color frames it.
    let root = View::new()
        .with_style(|s| {
            s.width(W as f32)
                .height(H as f32)
                .padding(16.0)
                .background(Color::rgb(24, 26, 32))
        })
        .child(
            View::new()
                .raster_image(FIXTURE_PNG)
                .with_style(|s| s.width(192.0).height(128.0).corner_radius(12.0)),
        );
    let mut tree = ViewTree::new(root).expect("Failed to build ViewTree");
    tree.compute_layout(W as f32, H as f32)
        .expect("Layout failed");
    ctx.resolve_images(&mut tree, 1.0);

    let pixels = ctx
        .render_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render_view_tree failed");

    let golden = GoldenTest::from_env("tests/golden")
        .with_subdir("raster_image")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info());
    let result = golden
        .compare("decoded_png", &pixels, W, H)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "raster image golden mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
