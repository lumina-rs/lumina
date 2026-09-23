//! Golden tests for scroll timelines: styles driven by scroll position,
//! evaluated after layout and rendered through the clipped-scene path the
//! production frame loop uses.
//!
//! Run with:
//! ```bash
//! cargo test --features testing --test visual scroll_timeline -- --ignored
//! UPDATE_GOLDEN=1 cargo test --features testing --test visual scroll_timeline -- --ignored
//! ```

use lumina::api::{
    Color, Overflow, ScrollSource, ScrollTimeline, Style, StyleOverride, Transition, View,
    ViewRange,
};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::ViewTree;
use lumina::testing::GoldenTest;
use lumina::{Radius, Space};

const W: u32 = 240;
const H: u32 = 220;
const CLEAR: wgpu::Color = wgpu::Color {
    r: 0.08,
    g: 0.09,
    b: 0.11,
    a: 1.0,
};
const BOX: f32 = 80.0;
const GAP: f32 = 12.0;

/// A page-sized scroll viewport (`vp`) over a content column (`content`) of
/// six coloured 80-tall boxes (`b0`..`b5`), 12 apart. `decorate` sees every
/// box by key.
fn page(decorate: &dyn Fn(&str, View) -> View) -> ViewTree {
    let boxes: Vec<View> = (0..6)
        .map(|i| {
            let key = format!("b{i}");
            let hue = i as f32 / 6.0;
            let view = View::new().key(key.clone()).style(
                Style::new()
                    .height(BOX)
                    .flex_shrink(0.0)
                    .background(Color::srgb(0.35 + 0.5 * hue, 0.45, 0.85 - 0.5 * hue))
                    .corner_radius(Radius::Px(10.0)),
            );
            decorate(&key, view)
        })
        .collect();
    let content = View::new().key("content").style(
        Style::new()
            .column()
            .gap(Space::Px(GAP))
            .padding(Space::Px(16.0))
            .flex_shrink(0.0)
            .width(W as f32),
    );
    let viewport = View::new()
        .key("vp")
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .overflow(Overflow::Scroll),
        )
        .child(content.children(boxes));
    let mut tree = ViewTree::new(viewport).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    tree
}

fn context() -> HeadlessContext {
    pollster::block_on(HeadlessContext::new(HeadlessConfig::new(W, H)))
        .expect("Failed to create HeadlessContext")
}

/// Renders `tree` with its content translated by `-scroll`, driving the
/// timelines first exactly as the frame loop does.
fn render_scrolled(ctx: &mut HeadlessContext, tree: &mut ViewTree, scroll: f32) -> Vec<u8> {
    assert!(tree.set_scroll_offset_current_by_key("content", 0.0, -scroll));
    ctx.interaction_state_mut().drive_scroll_timelines(tree);
    ctx.render_clipped_view_tree(tree, CLEAR)
        .expect("Render failed")
}

fn compare(ctx: &HeadlessContext, name: &str, pixels: &[u8]) {
    let result = GoldenTest::from_env("tests/golden")
        .with_subdir("scroll_timeline")
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
        .compare(name, pixels, W, H)
        .expect("Golden comparison failed");
    assert!(
        result.matches,
        "{name}: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// `b3` rises 60px and fades in from 0.2 as it enters the viewport; rendered
/// halfway through its entry. The driven frame must be byte-identical to the
/// same tree built with the interpolated style baked in: the timeline styles
/// the frame for the offset it paints, never a stale one.
#[test]
#[ignore = "requires GPU backend"]
fn golden_view_entry_midway() {
    let mut ctx = context();
    let entry = |key: &str, view: View| {
        if key == "b3" {
            view.scroll_timeline(ScrollTimeline::view(ViewRange::Entry))
                .scroll_keyframes([
                    (
                        0.0,
                        StyleOverride::new()
                            .translation(0.0, 60.0)
                            .subtree_opacity(0.2),
                    ),
                    (1.0, StyleOverride::new()),
                ])
        } else {
            view
        }
    };
    let mut tree = page(&entry);

    // b3's top is at 16 + 3 × 92 = 292 in content space; it enters over
    // scroll 72..152. Halfway: 112.
    let scroll = 112.0;
    let driven = render_scrolled(&mut ctx, &mut tree, scroll);
    let progress = ctx
        .interaction_state_mut()
        .scroll_progress("b3")
        .expect("b3 has progress");
    assert!((progress - 0.5).abs() < 1e-4, "progress {progress}");

    let mut baked = page(&|key, view| {
        if key == "b3" {
            view.with_style(|s| s.translation(0.0, 30.0).subtree_opacity(0.6))
        } else {
            view
        }
    });
    let expected = render_scrolled(&mut ctx, &mut baked, scroll);
    let differing = driven.iter().zip(&expected).filter(|(a, b)| a != b).count();
    assert_eq!(
        differing, 0,
        "driven frame differs from its static equivalent in {differing} bytes"
    );

    compare(&ctx, "view_entry_midway", &driven);
}

/// `b0` shrinks to half size and fades to 0.3 over the page's whole range;
/// rendered a quarter of the way down.
#[test]
#[ignore = "requires GPU backend"]
fn golden_scroll_root_quarter() {
    let mut ctx = context();
    let mut tree = page(&|key, view| {
        if key == "b0" {
            view.scroll_timeline(ScrollTimeline::scroll().source(ScrollSource::Root))
                .scroll_style(StyleOverride::new().scale(0.5).subtree_opacity(0.3))
        } else {
            view
        }
    });
    let (_, content_height) = tree.content_size_by_key("vp").expect("content size");
    let scroll = 0.25 * (content_height - H as f32);
    let driven = render_scrolled(&mut ctx, &mut tree, scroll);
    let progress = ctx
        .interaction_state_mut()
        .scroll_progress("b0")
        .expect("b0 has progress");
    assert!((progress - 0.25).abs() < 1e-4, "progress {progress}");
    compare(&ctx, "scroll_root_quarter", &driven);
}

/// A hovered box keeps its hover translation even while its scroll keyframes
/// ask for another: interaction states sit above scroll keyframes.
#[test]
#[ignore = "requires GPU backend"]
fn golden_hover_wins_over_keyframes() {
    let mut ctx = context();
    let mut tree = page(&|key, view| {
        if key == "b1" {
            view.scroll_timeline(ScrollTimeline::view(ViewRange::Cover))
                .scroll_style(StyleOverride::new().translation(60.0, 0.0))
                .hover_style(StyleOverride::new().translation(-40.0, 0.0))
                .transition(Transition::INSTANT)
        } else {
            view
        }
    });
    ctx.interaction_state_mut()
        .init_animations_from_tree(&tree, Transition::INSTANT);
    ctx.interaction_state_mut().set_hovered(Some("b1"));
    ctx.interaction_state_mut().update_animations(1.0);

    let driven = render_scrolled(&mut ctx, &mut tree, 60.0);
    let progress = ctx
        .interaction_state_mut()
        .scroll_progress("b1")
        .expect("b1 has progress");
    assert!(progress > 0.0 && progress < 1.0, "mid-cover: {progress}");
    compare(&ctx, "hover_wins_over_keyframes", &driven);
}
