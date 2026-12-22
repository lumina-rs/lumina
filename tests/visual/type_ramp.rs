//! The type ramp: every text tier, stacked.
//!
//! Each row names its tier in that tier, resolved from the default design
//! tokens (the neutral ramp at standard density). The test checks that each
//! row's text reaches the renderer with its tier's size, leading, weight and
//! tracking, and draws inside its row in the column's text colour; the stack
//! goes to review (`lumina::testing::capture`), where a change to the ramp
//! shows before it reaches an app.

#![cfg(feature = "text")]

use crate::common::frame::Frame;
use lumina::api::{Color, FlexDirection, Style, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{DesignTokens, Space, TextTier};

const W: u32 = 360;
const H: u32 = 320;

const PAPER: Color = Color::rgb(250, 250, 247);
const INK: Color = Color::rgb(26, 26, 31);

#[test]
#[ignore = "requires GPU backend"]
fn every_tier_in_the_neutral_ramp() {
    let tokens = DesignTokens::default();
    let mut column = View::new().style(
        Style::new()
            .flex_direction(FlexDirection::Column)
            .width(W as f32)
            .height(H as f32)
            .padding(Space::Px(tokens.space(Space::Lg)))
            .gap(Space::Px(tokens.space(Space::Xs)))
            .background(PAPER)
            .text_color(INK),
    );
    for tier in TextTier::ALL {
        column = column.child(
            View::new()
                .key(tier.name())
                .text(format!("{} — The quick brown fox", tier.name()))
                .text_tier(tier),
        );
    }

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    let mut tree = ViewTree::new(column).expect("tree");
    let measurer = harness
        .compositor_mut()
        .text_renderer_mut()
        .expect("text renderer");
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
    let scene = tree.generate_clipped_scene(&InteractionContext::new(), 0.0);

    let mut rows = Vec::new();
    for tier in TextTier::ALL {
        let id = tree.find_view_by_key(tier.name()).expect("row");
        let text = scene
            .text
            .iter()
            .find(|text| text.view_id == id)
            .expect("the row's text");
        let metrics = tokens.text(tier);
        assert_eq!(
            (
                text.font_size,
                text.line_height,
                text.font_weight,
                text.letter_spacing
            ),
            (
                metrics.size,
                metrics.line_height,
                Some(metrics.weight.to_value()),
                metrics.letter_spacing
            ),
            "{} reaches the renderer as its tier resolves: size, leading, weight, tracking",
            tier.name()
        );
        let bounds = tree.get_bounds(id).expect("bounds");
        // Layout rounds each edge to a whole pixel.
        let lines = (bounds.height / metrics.line_height).round();
        assert!(
            lines >= 1.0 && (bounds.height - lines * metrics.line_height).abs() < 1.0,
            "{}'s row stands a whole number of its {} px lines tall: {} px",
            tier.name(),
            metrics.line_height,
            bounds.height
        );
        rows.push((tier, bounds));
    }

    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let frame = Frame::new(
        harness
            .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
            .expect("render"),
        W,
        H,
    );
    frame.capture("type_ramp/every_tier_neutral");

    // Every pixel is the ink laid over the paper at some coverage, read back
    // as the nearest point on that line in linear light.
    let (paper, ink) = (
        [PAPER.linear_r(), PAPER.linear_g(), PAPER.linear_b()],
        [INK.linear_r(), INK.linear_g(), INK.linear_b()],
    );
    let span: Vec<f32> = (0..3).map(|i| ink[i] - paper[i]).collect();
    let coverage = |x: u32, y: u32| {
        let pixel = frame.linear(x, y);
        let along: f32 = (0..3).map(|i| (pixel[i] - paper[i]) * span[i]).sum();
        (along / span.iter().map(|s| s * s).sum::<f32>()).clamp(0.0, 1.0)
    };
    frame.assert_stores(1, "the column's ink over its paper", |x, y| {
        let c = coverage(x, y);
        Some([0, 1, 2].map(|i| paper[i] + span[i] * c))
    });

    // Glyphs keep within their rows, give or take an overhang, and every row
    // inks some pixel whole.
    let row_of = |x: u32, y: u32| {
        rows.iter().position(|(_, b)| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            x > b.x - 2.0 && x < b.x + b.width + 2.0 && y > b.y - 2.0 && y < b.y + b.height + 2.0
        })
    };
    let mut whole = vec![false; rows.len()];
    for (x, y) in frame.coordinates() {
        let c = coverage(x, y);
        if c > 0.02 {
            let row = row_of(x, y);
            assert!(row.is_some(), "ink at ({x}, {y}) lies in no tier's row");
            if let Some(row) = row.filter(|_| c > 0.95) {
                whole[row] = true;
            }
        }
    }
    for ((tier, _), whole) in rows.iter().zip(whole) {
        assert!(whole, "{} draws its text", tier.name());
    }
}
