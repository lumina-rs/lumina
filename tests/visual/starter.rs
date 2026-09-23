//! Golden image test for the starter example: the lazy call, kept honest.
//!
//! `examples/basics/starter.rs` is the screen a newcomer copies, and it
//! carries no measured value, so it renders whatever the default tokens
//! produce. A change to a default that would leave it looking wrong fails
//! here instead of shipping.

#![cfg(feature = "text")]

use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;

#[allow(dead_code)]
#[path = "../../examples/basics/starter.rs"]
mod example;

const W: u32 = 640;
const H: u32 = 440;

#[test]
#[ignore = "requires GPU backend"]
fn starter_screen() {
    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let mut tree = ViewTree::new(example::screen(W as f32, H as f32)).expect("tree");
    let measurer = harness
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");

    // Behavioural check before the pixel comparison: the primary action is
    // the trailing one, so the row is a confirmation row and not two
    // buttons in source order.
    let bounds = |key: &str| {
        let id = tree.find_view_by_key(key).expect(key);
        tree.get_bounds(id).expect("bounds")
    };
    let (cancel, save) = (bounds("cancel"), bounds("save"));
    assert!(
        save.x > cancel.x + cancel.width,
        "save should sit after cancel: cancel {cancel:?}, save {save:?}"
    );

    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");

    let result = harness
        .compare_golden("starter/screen", &pixels)
        .expect("compare");
    assert!(result.matches, "golden mismatch: {result:?}");
}
