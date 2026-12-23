//! Visual tests for [`Style::content_fit`]:
//! - Same-run `compare_renders` equivalence reftests comparing `Contain`,
//!   `Cover`, `ScaleDown`, and `Scale(z)` against explicit manual
//!   `absolute + left/top + subtree_scale` layouts.
//! - Pixel assertions verifying padding-box centering, letterbox margins, and
//!   `Overflow::Hidden` clipping under `Cover`.

use crate::common::frame::Frame;
use lumina::Space;
use lumina::api::{Color, ContentFit, Overflow, Style, View};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::{CompositorTestHarness, Fuzz, compare_renders};

const BG_RGB: [u8; 3] = [24, 28, 36];
const CARD_RGB: [u8; 3] = [44, 62, 92];
const RED_RGB: [u8; 3] = [224, 72, 72];
const GREEN_RGB: [u8; 3] = [64, 196, 112];
const BG: Color = Color::rgb(BG_RGB[0], BG_RGB[1], BG_RGB[2]);
const CARD: Color = Color::rgb(CARD_RGB[0], CARD_RGB[1], CARD_RGB[2]);
const RED: Color = Color::rgb(RED_RGB[0], RED_RGB[1], RED_RGB[2]);
const GREEN: Color = Color::rgb(GREEN_RGB[0], GREEN_RGB[1], GREEN_RGB[2]);

fn scene_card() -> View {
    View::new()
        .style(Style::new().size(200.0, 100.0).background(CARD))
        .child(
            View::new().style(
                Style::new()
                    .absolute()
                    .left(10.0)
                    .top(10.0)
                    .size(40.0, 30.0)
                    .background(RED),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .absolute()
                    .left(150.0)
                    .top(60.0)
                    .size(40.0, 30.0)
                    .background(GREEN),
            ),
        )
}

fn render_tree(
    harness: &mut CompositorTestHarness,
    width: u32,
    height: u32,
    root: View,
) -> Vec<u8> {
    let mut tree = ViewTree::new(root).expect("view tree");
    tree.compute_layout(width as f32, height as f32)
        .expect("layout");
    let scene = tree.generate_clipped_scene_uncached(&InteractionContext::new(), 1.0);
    harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render")
}

fn assert_rgb(frame: &Frame, x: u32, y: u32, exp: [u8; 3], label: &str) {
    let actual = frame.at(x, y);
    for c in 0..3 {
        let diff = actual[c].abs_diff(exp[c]);
        assert!(
            diff <= 2,
            "{label} at ({x}, {y}): expected {exp:?}, got {:?} (channel {c} diff {diff})",
            &actual[..3]
        );
    }
}

/// Same-run equivalence reftest: `ContentFit::Contain` with asymmetric padding
/// renders byte-identically to the equivalent manual `absolute + subtree_scale`
/// positioning, and places the card inside the padded content box.
#[test]
#[ignore = "requires GPU backend"]
fn content_fit_contain_and_cover_equivalence() {
    const W: u32 = 440;
    const H: u32 = 300;
    let mut harness = pollster::block_on(CompositorTestHarness::new(W, H)).expect("harness");

    // 1. Contain inside 440×300 with padding (top=20, right=20, bottom=80, left=20):
    //    content box = (20, 20, 400, 200). 200×100 card scales 2.0× to (20, 20, 400, 200).
    let fitted = View::new()
        .style(
            Style::new()
                .size(W as f32, H as f32)
                .background(BG)
                .padding_edges(
                    Space::Px(20.0),
                    Space::Px(20.0),
                    Space::Px(80.0),
                    Space::Px(20.0),
                )
                .overflow(Overflow::Hidden)
                .content_fit(ContentFit::Contain),
        )
        .child(scene_card());

    let manual = View::new()
        .style(
            Style::new()
                .size(W as f32, H as f32)
                .background(BG)
                .overflow(Overflow::Hidden),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(20.0)
                        .top(20.0)
                        .size(200.0, 100.0)
                        .subtree_scale(2.0),
                )
                .child(scene_card()),
        );

    let actual = render_tree(&mut harness, W, H, fitted);
    let expected = render_tree(&mut harness, W, H, manual);
    let frame = Frame::new(actual.clone(), W, H);
    frame.capture("content_fit/contain_padded");
    compare_renders(
        "content_fit_contain_padded",
        &expected,
        &actual,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("ContentFit::Contain should match manual absolute + subtree_scale");

    // Verify padding margins stay BG, and scaled red/green corners land where expected:
    // red: scene (10..50, 10..40) * 2 + (20, 20) = (40..120, 40..100)
    // green: scene (150..190, 60..90) * 2 + (20, 20) = (320..400, 140..200)
    assert_rgb(&frame, 10, 10, BG_RGB, "top-left padding margin");
    assert_rgb(&frame, 220, 260, BG_RGB, "bottom padding margin");
    assert_rgb(&frame, 80, 70, RED_RGB, "scaled red corner");
    assert_rgb(&frame, 360, 170, GREEN_RGB, "scaled green corner");

    // 2. Cover inside 240×240 centered at (100, 30) with Overflow::Hidden:
    //    200×100 covers 240×240 at scale = 2.4 -> 480×240, x = -120 in container = -20 in window,
    //    clipped to [100..340, 30..270].
    let cover_fitted = View::new()
        .style(Style::new().size(W as f32, H as f32).background(BG))
        .child(
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(100.0)
                        .top(30.0)
                        .size(240.0, 240.0)
                        .overflow(Overflow::Hidden)
                        .content_fit(ContentFit::Cover),
                )
                .child(scene_card()),
        );

    let cover_manual = View::new()
        .style(Style::new().size(W as f32, H as f32).background(BG))
        .child(
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(100.0)
                        .top(30.0)
                        .size(240.0, 240.0)
                        .overflow(Overflow::Hidden),
                )
                .child(
                    View::new()
                        .style(
                            Style::new()
                                .absolute()
                                .left(-120.0)
                                .top(0.0)
                                .size(200.0, 100.0)
                                .subtree_scale(2.4),
                        )
                        .child(scene_card()),
                ),
        );

    let cover_actual = render_tree(&mut harness, W, H, cover_fitted);
    let cover_expected = render_tree(&mut harness, W, H, cover_manual);
    let cover_frame = Frame::new(cover_actual.clone(), W, H);
    cover_frame.capture("content_fit/cover_clipped");
    compare_renders(
        "content_fit_cover_clipped",
        &cover_expected,
        &cover_actual,
        W,
        H,
        Fuzz::EXACT,
    )
    .expect("ContentFit::Cover should match manual absolute + subtree_scale");

    // Outside the clipped container must stay BG; inside center is CARD.
    assert_rgb(&cover_frame, 50, 150, BG_RGB, "outside cover clip left");
    assert_rgb(&cover_frame, 390, 150, BG_RGB, "outside cover clip right");
    assert_rgb(&cover_frame, 220, 150, CARD_RGB, "inside cover center");
}
