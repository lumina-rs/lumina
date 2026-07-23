//! Shared-element (hero morph) compositing tests through the headless renderer.
//!
//! Verifies that a [`SharedElementTransition`] composites correctly on both
//! render paths: the flying morph shows the interpolated container while the
//! live destination stays suppressed, the settled morph reproduces the plain
//! destination tree (the seamless hand-off invariant), reduced motion swaps
//! instantly, and a morph riding a screen push flies above both screens.
//! Fixtures carry text so the text lanes are exercised, not just quads.

use lumina::Transition;
use lumina::api::{Color, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{
    NavDirection, ScreenTransition, ScreenTransitionStyle, TransitionState, ViewTree,
};

const W: u32 = 400;
const H: u32 = 300;
const BG: wgpu::Color = wgpu::Color {
    r: 0.05,
    g: 0.05,
    b: 0.08,
    a: 1.0,
};

fn red() -> Color {
    Color::srgb(0.9, 0.15, 0.15)
}
fn blue() -> Color {
    Color::srgb(0.15, 0.25, 0.9)
}

/// The old route: a small red card (with a label) near the top-left.
fn card_route() -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(20.0)
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(120.0)
                        .height(60.0)
                        .background(red())
                        .corner_radius(12.0)
                })
                .child(
                    View::new()
                        .text("Card")
                        .font_size(16.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// The new route: a large blue detail header (with a label) lower and wider.
fn detail_route() -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(0.0)
        })
        .child(View::new().with_style(|s| s.width(10.0).height(120.0)))
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| s.width(360.0).height(140.0).background(blue()))
                .child(
                    View::new()
                        .text("Detail")
                        .font_size(24.0)
                        .text_color(Color::WHITE),
                ),
        )
}

fn ctx() -> HeadlessContext {
    let config = HeadlessConfig::new(W, H).with_text();
    pollster::block_on(HeadlessContext::new(config)).expect("HeadlessContext")
}

fn layout(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let measurer = ctx.compositor_mut().text_renderer_mut().unwrap();
    tree.compute_layout_with_text(W as f32, H as f32, measurer)
        .expect("layout");
}

/// Lays the tree out and generates one cached scene so keyed fragments are
/// warm — the state a live app is in when a route change arms a transition.
fn warm(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    layout(ctx, tree);
    let state = lumina::layout::InteractionContext::new();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());
}

fn px(pixels: &[u8], x: u32, y: u32) -> (u8, u8, u8) {
    let idx = ((y * W + x) * 4) as usize;
    (pixels[idx], pixels[idx + 1], pixels[idx + 2])
}

/// Counts pixels whose max channel difference exceeds `tolerance`.
fn diff_count(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.chunks_exact(4)
        .zip(b.chunks_exact(4))
        .filter(|(pa, pb)| {
            pa.iter()
                .zip(pb.iter())
                .take(3)
                .any(|(ca, cb)| ca.abs_diff(*cb) > tolerance)
        })
        .count()
}

/// Builds the canonical card→detail morph mid-lifecycle: warmed old tree,
/// armed transition, rebuilt to the detail route, laid out (matches
/// resolved, destination suppressed).
fn morphing_tree(ctx: &mut HeadlessContext) -> ViewTree {
    let mut tree = ViewTree::new(card_route()).expect("tree");
    warm(ctx, &mut tree);
    tree.begin_shared_transition(Transition::SNAPPY);
    tree.set_root(detail_route()).expect("rebuild");
    layout(ctx, &mut tree);
    assert_eq!(
        tree.shared_transition()
            .expect("morph installed")
            .morphs
            .len(),
        1
    );
    tree
}

/// Ticks the morph's spring to completion (bounded).
fn settle(tree: &mut ViewTree) {
    let mut frames = 0;
    while tree.update_shared_transition(1.0 / 120.0) && frames < 1000 {
        frames += 1;
    }
    assert_eq!(
        tree.shared_transition().expect("still installed").state,
        TransitionState::Completed
    );
}

// =============================================================================
// Flight start: the morph shows the old geometry, the destination is hidden
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn flight_start_shows_old_geometry_and_hides_destination() {
    let mut ctx = ctx();
    let tree = morphing_tree(&mut ctx);

    for clipped in [false, true] {
        let pixels = if clipped {
            ctx.render_clipped_view_tree(&tree, BG).expect("render")
        } else {
            ctx.render_view_tree_with_screen_transition(&tree, BG)
                .expect("render")
        };
        let path = if clipped { "clipped" } else { "flat" };

        // The morph at progress 0 reproduces the old card: red at its old
        // spot (card at (20,20,120,60) → center ~(80,50)).
        let (r, g, b) = px(&pixels, 80, 50);
        assert!(
            r > 120 && r > g && r > b,
            "[{path}] old card spot should be red, got ({r},{g},{b})"
        );

        // The destination (detail header at y 120..260, outside the card
        // region) is suppressed: near-background where the new header will
        // be, not its strong blue.
        let (r, g, b) = px(&pixels, 300, 200);
        assert!(
            r < 100 && g < 100 && b < 100,
            "[{path}] destination must be hidden at flight start, got ({r},{g},{b})"
        );
    }
}

// =============================================================================
// Seamless hand-off: the settled morph reproduces the plain destination tree
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn settled_morph_matches_plain_destination_tree() {
    let mut ctx = ctx();
    let mut tree = morphing_tree(&mut ctx);

    // Render once so the destination's fragment caches, bind it, settle.
    let _ = ctx
        .render_clipped_view_tree(&tree, BG)
        .expect("warm render");
    let state = lumina::layout::InteractionContext::new();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());
    tree.update_shared_transition(1.0 / 120.0);
    assert!(
        tree.shared_transition().expect("running").morphs[0].to_content_bound(),
        "destination content must be bound before the seamlessness check"
    );
    settle(&mut tree);

    // A plain tree showing the same destination route, no transition at all.
    let mut plain = ViewTree::new(detail_route()).expect("plain tree");
    layout(&mut ctx, &mut plain);

    for clipped in [false, true] {
        let (morphed, reference) = if clipped {
            (
                ctx.render_clipped_view_tree(&tree, BG).expect("render"),
                ctx.render_clipped_view_tree(&plain, BG).expect("render"),
            )
        } else {
            (
                ctx.render_view_tree_with_screen_transition(&tree, BG)
                    .expect("render"),
                ctx.render_view_tree_with_screen_transition(&plain, BG)
                    .expect("render"),
            )
        };
        let path = if clipped { "clipped" } else { "flat" };

        // Interior of the destination header must match exactly.
        for (x, y) in [(200, 190), (60, 150), (340, 240)] {
            assert_eq!(
                px(&morphed, x, y),
                px(&reference, x, y),
                "[{path}] settled morph differs from plain tree at ({x},{y})"
            );
        }
        // Whole-frame: only sub-pixel AA edge differences are tolerable
        // (coincident container/content edges double-blend); anything more
        // is a visible pop at hand-off.
        let diffs = diff_count(&morphed, &reference, 8);
        let total = (W * H) as usize;
        assert!(
            diffs * 100 < total,
            "[{path}] settled morph differs from plain tree on {diffs}/{total} px"
        );
    }
}

// =============================================================================
// Reduced motion: instant swap, no morph rendering, no suppression
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn reduced_motion_renders_the_plain_destination() {
    let mut ctx = ctx();
    let mut tree = ViewTree::new(card_route()).expect("tree");
    tree.set_motion_preference(lumina::api::MotionPreference::Reduce);
    warm(&mut ctx, &mut tree);
    tree.begin_shared_transition(Transition::SNAPPY);
    tree.set_root(detail_route()).expect("rebuild");
    layout(&mut ctx, &mut tree);

    let mut plain = ViewTree::new(detail_route()).expect("plain tree");
    layout(&mut ctx, &mut plain);

    let swapped = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    let reference = ctx.render_clipped_view_tree(&plain, BG).expect("render");
    assert_eq!(
        diff_count(&swapped, &reference, 0),
        0,
        "reduced motion must be a pixel-exact instant swap"
    );
}

// =============================================================================
// Riding a push: the hero flies above both sliding screens
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn hero_rides_above_both_screens_of_a_push() {
    let mut ctx = ctx();

    let mut outgoing = ViewTree::new(card_route()).expect("outgoing");
    layout(&mut ctx, &mut outgoing);
    let mut incoming = ViewTree::new(detail_route()).expect("incoming");
    layout(&mut ctx, &mut incoming);

    let mut main = ViewTree::new(View::new().with_style(|s| {
        s.background(Color::srgb(0.05, 0.05, 0.08))
            .width_percent(100.0)
            .height_percent(100.0)
    }))
    .expect("main tree");
    layout(&mut ctx, &mut main);

    let mut st = ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    );
    st.progress = 0.5;
    main.begin_screen_transition(st);
    // Mirror the (preset) screen progress into the riding morph.
    main.update_shared_transition(0.0);

    let shared = main.shared_transition().expect("auto-matched");
    assert_eq!(shared.progress, 0.5);
    let frame = shared.morphs[0].sample(0.5);
    let cx = (frame.rect.x + frame.rect.width / 2.0) as u32;
    let cy = (frame.rect.y + frame.rect.height / 2.0) as u32;

    for clipped in [false, true] {
        let pixels = if clipped {
            ctx.render_clipped_view_tree(&main, BG).expect("render")
        } else {
            ctx.render_view_tree_with_screen_transition(&main, BG)
                .expect("render")
        };
        let path = if clipped { "clipped" } else { "flat" };

        // The morph container mid-flight blends red→blue: both channels
        // present, and it must win over whatever screen content is beneath.
        let (r, g, b) = px(&pixels, cx, cy);
        assert!(
            r > 60 && b > 60 && g < r.max(b),
            "[{path}] morph center should blend red/blue above the screens, got ({r},{g},{b})"
        );
    }
}
