//! Prepared text a frame draws over its scene (`text_instances`, such as IME
//! preedit) leaves the scene's own text as it was.
//!
//! The scene's glyphs are written to their buffer before the frame's passes
//! run, and so is the prepared text: in one buffer, the later write would
//! hand the scene's pass the prepared glyphs.

use lumina::api::{Color, Style, View};
use lumina::layout::ViewTree;
use lumina::{HeadlessConfig, HeadlessContext};

const W: u32 = 300;
const H: u32 = 120;
/// The row dividing the scene's label (above) from the prepared text (below).
const DIVIDE: u32 = 60;
const CLEAR: wgpu::Color = wgpu::Color::BLACK;

#[test]
#[ignore = "requires GPU backend"]
fn text_instances_leave_the_scenes_text_alone() {
    let mut ctx = pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H).with_text()))
        .expect("headless context");
    let mut tree = ViewTree::new(
        View::new()
            .style(Style::new().width(W as f32).height(H as f32))
            .child(
                View::new()
                    .text("The scene's own text")
                    .font_size(18.0)
                    .text_color(Color::WHITE),
            ),
    )
    .expect("tree");
    let measurer = ctx.compositor_mut().text_renderer_mut().expect("text");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");

    let queue = ctx.queue().clone();
    let preedit = {
        let (renderer, atlas) = ctx.compositor_mut().text_resources_mut().expect("text");
        let buffer = renderer.create_buffer("preedit", 18.0, 22.0);
        renderer.prepare_buffer(&buffer, atlas, &queue, [10.0, 80.0], [1.0; 4])
    };

    let alone = ctx.frame(CLEAR).view_tree(&tree).render().expect("frame");
    let with_preedit = ctx
        .frame(CLEAR)
        .view_tree(&tree)
        .text_instances(&preedit)
        .render()
        .expect("frame with prepared text");

    let split = (DIVIDE * W * 4) as usize;
    assert!(
        alone[..split] == with_preedit[..split],
        "the scene's text changed when prepared text joined the frame"
    );
    assert!(
        alone[split..] != with_preedit[split..],
        "the prepared text did not draw"
    );
}
