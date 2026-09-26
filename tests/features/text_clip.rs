//! Pixel tests for where a text run's clip falls when an ancestor clips too.
//!
//! A single-line run narrower than its text is cut to its own content box,
//! and an ancestor clip cuts it further; neither replaces the other.

use lumina::api::{Color, Style, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::{Overflow, Space, TextOverflow};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 120;

const LABEL_X: u32 = 20;
const LABEL_Y: u32 = 20;
const LABEL_WIDTH: u32 = 100;
const LABEL_HEIGHT: u32 = 40;

/// A label `LABEL_WIDTH` wide holding text several times that, placed at
/// (`LABEL_X`, `LABEL_Y`) inside a window-sized root. The leading `j` hangs
/// its hook a pixel left of its origin, so the box's start edge is tested as
/// well as the edge where the text is cut.
fn label_scene(ctx: &mut HeadlessContext, root_overflow: Overflow, mode: TextOverflow) -> ViewTree {
    let label = View::new()
        .text("jiffy WAVY MOVE WAVY MOVE WAVY MOVE")
        .font_size(24.0)
        .text_color(Color::WHITE)
        .text_overflow(mode)
        .style(
            Style::new()
                .width(LABEL_WIDTH as f32)
                .height(LABEL_HEIGHT as f32)
                .min_width(0.0),
        );
    let root = View::new()
        .style(
            Style::new()
                .width(TEST_WIDTH as f32)
                .height(TEST_HEIGHT as f32)
                .padding_left(Space::Px(LABEL_X as f32))
                .padding_top(Space::Px(LABEL_Y as f32))
                .overflow(root_overflow),
        )
        .child(label);
    let mut tree = ViewTree::new(root).expect("tree");
    let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
    tree.compute_layout_with_text(TEST_WIDTH as f32, TEST_HEIGHT as f32, measurer)
        .expect("layout");
    tree
}

/// Pixels with any glyph coverage, split into those inside the label's box
/// and those anywhere else.
fn coverage(pixels: &[u8]) -> (usize, usize) {
    let (mut inside, mut outside) = (0, 0);
    for y in 0..TEST_HEIGHT {
        for x in 0..TEST_WIDTH {
            let idx = ((y * TEST_WIDTH + x) * 4) as usize;
            if pixels[idx..idx + 3].iter().any(|&c| c > 0) {
                if (LABEL_X..LABEL_X + LABEL_WIDTH).contains(&x)
                    && (LABEL_Y..LABEL_Y + LABEL_HEIGHT).contains(&y)
                {
                    inside += 1;
                } else {
                    outside += 1;
                }
            }
        }
    }
    (inside, outside)
}

fn render(root_overflow: Overflow, mode: TextOverflow) -> (usize, usize) {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");
    let tree = label_scene(&mut ctx, root_overflow, mode);
    let pixels = ctx
        .render_clipped_view_tree(&tree, wgpu::Color::BLACK)
        .expect("render");
    coverage(&pixels)
}

/// Every single-line mode keeps its glyphs inside the label's box, whether or
/// not an ancestor also clips.
#[test]
#[ignore = "requires GPU backend"]
fn single_line_text_stays_in_its_box_under_an_ancestor_clip() {
    for mode in [
        TextOverflow::Clip,
        TextOverflow::Ellipsis,
        TextOverflow::MiddleEllipsis,
    ] {
        for root_overflow in [Overflow::Visible, Overflow::Hidden] {
            let (inside, outside) = render(root_overflow, mode);
            assert!(
                inside > 100,
                "{mode:?} under {root_overflow:?}: the label must draw"
            );
            assert_eq!(
                outside, 0,
                "{mode:?} under {root_overflow:?}: {outside} glyph pixels outside the label's box"
            );
        }
    }
}
