//! Golden image test for the type ramp: every text tier, stacked.
//!
//! Each row names its tier in that tier, resolved from the default design
//! tokens (the neutral ramp at standard density), so a change to the ramp's
//! size, leading, weight or tracking shows up here before it reaches an app.

#![cfg(feature = "text")]

use lumina::api::{Color, FlexDirection, Style, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::CompositorTestHarness;
use lumina::{DesignTokens, Space, TextTier};

const W: u32 = 360;
const H: u32 = 320;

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
            .background(Color::srgb(0.98, 0.98, 0.97))
            .text_color(Color::srgb(0.1, 0.1, 0.12)),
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

    // Behavioral check before the pixel comparison: rows descend in height
    // with the ramp, largest first, so the stack is the ramp and not ten
    // copies of one size.
    let heights: Vec<f32> = TextTier::ALL
        .iter()
        .map(|t| {
            let id = tree.find_view_by_key(t.name()).expect("row");
            tree.get_bounds(id).expect("bounds").height
        })
        .collect();
    assert!(
        heights.first() > heights.last(),
        "display should stand taller than footnote: {heights:?}"
    );

    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::WHITE)
        .expect("render");

    let result = harness
        .compare_golden("type_ramp/every_tier_neutral", &pixels)
        .expect("compare");
    assert!(result.matches, "golden mismatch: {result:?}");
}
