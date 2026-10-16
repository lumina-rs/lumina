//! Scroll timelines: styles driven by scroll position, evaluated after
//! layout and rendered through the clipped-scene path the production frame
//! loop uses. Each driven frame must equal the same page with the style the
//! timeline should produce baked in.
//!
//! ```bash
//! cargo test --features testing --test visual scroll_timeline -- --ignored
//! ```

use lumina::api::{
    Color, Overflow, ScrollSource, ScrollTimeline, Style, StyleOverride, Transition, View,
    ViewRange,
};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{InteractionContext, ViewTree};
use lumina::testing::{Fuzz, capture, compare_renders};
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

/// The page with `key`'s base style changed by `bake`, standing in for what
/// a timeline should have made of it.
fn baked(key: &'static str, bake: fn(Style) -> Style) -> ViewTree {
    page(&move |k, view| {
        if k == key {
            view.with_style(bake)
        } else {
            view
        }
    })
}

/// The driven frame equals the baked one exactly, and goes to review.
fn assert_matches_baked(name: &str, driven: &[u8], expected: &[u8]) {
    compare_renders(name, expected, driven, W, H, Fuzz::EXACT)
        .expect("the driven frame equals its static equivalent");
    capture(name, driven, W, H).expect("capture");
}

/// `b3` rises 60px and fades in from 0.2 as it enters the viewport; rendered
/// halfway through its entry. The driven frame must be byte-identical to the
/// same tree built with the interpolated style baked in: the timeline styles
/// the frame for the offset it paints, never a stale one.
#[test]
#[ignore = "requires GPU backend"]
fn view_entry_midway() {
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

    let mut expected = baked("b3", |s| s.translation(0.0, 30.0).subtree_opacity(0.6));
    let expected = render_scrolled(&mut ctx, &mut expected, scroll);
    assert_matches_baked("scroll_timeline/view_entry_midway", &driven, &expected);
}

/// `b2` shrinks to half size and fades to 0.3 over the page's whole range;
/// rendered a quarter of the way down, where it is in full view.
#[test]
#[ignore = "requires GPU backend"]
fn scroll_root_quarter() {
    let mut ctx = context();
    let mut tree = page(&|key, view| {
        if key == "b2" {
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
        .scroll_progress("b2")
        .expect("b2 has progress");
    assert!((progress - 0.25).abs() < 1e-4, "progress {progress}");
    // b2's top is 16 + 2 × 92 = 200 in content space; the subject must be
    // in full view for the frame to show what the timeline did to it.
    let top = 16.0 + 2.0 * (BOX + GAP) - scroll;
    assert!(top >= 0.0 && top + BOX <= H as f32, "b2 in view at {top}");

    // A quarter of the way from 1 to 0.5 and from 1 to 0.3.
    let mut expected = baked("b2", |s| s.scale_uniform(0.875).subtree_opacity(0.825));
    let expected = render_scrolled(&mut ctx, &mut expected, scroll);
    assert_matches_baked("scroll_timeline/scroll_root_quarter", &driven, &expected);
}

/// A hovered box keeps its hover translation even while its scroll keyframes
/// ask for another: interaction states sit above scroll keyframes.
#[test]
#[ignore = "requires GPU backend"]
fn hover_wins_over_keyframes() {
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

    // The hover translation replaces the keyframes' rather than adding to it.
    *ctx.interaction_state_mut() = InteractionContext::new();
    let mut expected = baked("b1", |s| s.translation(-40.0, 0.0));
    let expected = render_scrolled(&mut ctx, &mut expected, 60.0);
    assert_matches_baked(
        "scroll_timeline/hover_wins_over_keyframes",
        &driven,
        &expected,
    );
}
