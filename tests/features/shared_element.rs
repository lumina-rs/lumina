//! Shared-element (hero morph) compositing tests through the headless renderer.
//!
//! Verifies that a [`SharedElementTransition`] composites correctly on both
//! render paths: the flying morph shows the interpolated container while the
//! live destination stays suppressed, the settled morph reproduces the plain
//! destination tree (the seamless hand-off invariant), reduced motion swaps
//! instantly, and a morph riding a screen push flies above both screens.
//! Fixtures carry text so the text lanes are exercised, not just quads.
//!
//! The cross-fade midpoint tests pin the blend arithmetic: a morph between
//! two *identical* trees must render every progress exactly like the tree it
//! interpolates between.

use lumina::api::{Color, TransitionContent, View};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::{
    NavDirection, ScreenTransition, ScreenTransitionStyle, TransitionState, ViewTree,
};
use lumina::{Radius, Space, Transition};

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
                .padding(Space::Px(20.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(120.0)
                        .height(60.0)
                        .background(red())
                        .corner_radius(Radius::Px(12.0))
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
                .padding(Space::Px(0.0))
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

/// Two 8-bit pixels agree up to blend rounding: the plus-lighter sum of two
/// half-alpha layers comes out one level apart across GPUs (231 on NVIDIA
/// where Metal and RADV give 230), while the src-over sag the cross-fade
/// tests guard against is tens of levels.
fn same_pixel(a: (u8, u8, u8), b: (u8, u8, u8)) -> bool {
    a.0.abs_diff(b.0) <= 1 && a.1.abs_diff(b.1) <= 1 && a.2.abs_diff(b.2) <= 1
}

/// Counts pixels whose max channel difference exceeds `tolerance`.
fn diff_count(a: &[u8], b: &[u8], tolerance: u8) -> usize {
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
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
            ctx.frame(BG)
                .animated_view_tree(&tree)
                .render()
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
                ctx.frame(BG)
                    .animated_view_tree(&tree)
                    .render()
                    .expect("render"),
                ctx.frame(BG)
                    .animated_view_tree(&plain)
                    .render()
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
            ctx.frame(BG)
                .animated_view_tree(&main)
                .render()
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

// =============================================================================
// Cross-fade midpoint: identical endpoints must reproduce themselves
// =============================================================================

/// A route whose hero carries content contrasting with its own fill. The
/// cross-fade's midpoint error is invisible wherever content and container
/// agree in colour (any blend of a colour with itself is itself), so the
/// probe needs a white block and white text on the red card.
fn probe_route() -> View {
    probe_route_in(red())
}

/// `probe_route` with the hero's fill chosen by the caller, for the tests that
/// need two endpoints whose *content* differs.
fn probe_route_in(fill: Color) -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(40.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .with_style(|s| {
                    s.width(240.0)
                        .height(160.0)
                        .background(fill)
                        .corner_radius(Radius::Px(16.0))
                        .column()
                        .padding(Space::Px(20.0))
                })
                .child(
                    View::new()
                        .with_style(|s| s.width(120.0).height(60.0).background(Color::WHITE)),
                )
                .child(
                    View::new()
                        .text("Hero")
                        .font_size(20.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Morphs `probe_route` onto itself under direct progress control, with both
/// endpoint fragments bound. Every progress value samples the same geometry,
/// the same container fill, and the same content: the frame is a pure
/// cross-fade of one picture with itself, so it must equal that picture.
fn identical_morph(ctx: &mut HeadlessContext) -> ViewTree {
    held_morph(ctx, red(), red())
}

/// A held morph between two `probe_route`s of the given fills, with both
/// endpoint fragments bound so the blend is measurable at any progress.
fn held_morph(ctx: &mut HeadlessContext, from: Color, to: Color) -> ViewTree {
    let mut tree = ViewTree::new(probe_route_in(from)).expect("tree");
    warm(ctx, &mut tree);
    tree.begin_shared_transition_interactive(Transition::SNAPPY);
    tree.set_root(probe_route_in(to)).expect("rebuild");
    layout(ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, BG)
        .expect("warm render");
    let state = lumina::layout::InteractionContext::new();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());
    tree.update_shared_transition(1.0 / 120.0);
    assert!(
        tree.shared_transition().expect("running").morphs[0].to_content_bound(),
        "both endpoints must carry content before the blend can be measured"
    );
    tree
}

/// The white block's centre and a pixel of plain card fill: the first is
/// where a src-over cross-fade sags toward the container, the second is a
/// control that stays correct under any blend.
const PROBE_SAMPLES: [(u32, u32); 3] = [(120, 90), (200, 170), (60, 190)];

#[test]
#[ignore = "requires GPU backend"]
fn crossfade_midpoint_reproduces_identical_endpoints() {
    let mut ctx = ctx();
    let mut tree = identical_morph(&mut ctx);

    let mut plain = ViewTree::new(probe_route()).expect("plain tree");
    layout(&mut ctx, &mut plain);
    let reference = ctx.render_clipped_view_tree(&plain, BG).expect("render");

    tree.set_shared_transition_progress(0.0);
    let endpoint = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    for (x, y) in PROBE_SAMPLES {
        assert_eq!(
            px(&endpoint, x, y),
            px(&reference, x, y),
            "control: progress 0 must already be the plain tree at ({x},{y})"
        );
    }

    tree.set_shared_transition_progress(0.5);
    let mid = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    for (x, y) in PROBE_SAMPLES {
        let (got, want) = (px(&mid, x, y), px(&reference, x, y));
        assert!(
            same_pixel(got, want),
            "cross-fading a picture with itself must reproduce it at ({x},{y}): got {got:?}, want {want:?}"
        );
    }

    let diffs = diff_count(&mid, &reference, 8);
    let total = (W * H) as usize;
    assert!(
        diffs * 100 < total,
        "midpoint differs from the plain tree on {diffs}/{total} px"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn crossfade_midpoint_is_the_same_frame_in_either_direction() {
    let mut ctx = ctx();

    // The same two endpoints, morphed each way, sampled at the mirrored
    // progress: the container's lerped geometry and fill are symmetric, so a
    // commutative blend of the two contents must produce one identical frame.
    // Source-over is *not* commutative — it draws the outgoing endpoint over
    // the incoming one, and swapping the endpoints swaps that order — which is
    // exactly the hue shift a reversal shows as it straddles the turnaround.
    let mut forward = held_morph(&mut ctx, red(), blue());
    forward.set_shared_transition_progress(0.5);
    let forward_px = ctx.render_clipped_view_tree(&forward, BG).expect("render");

    let mut backward = held_morph(&mut ctx, blue(), red());
    backward.set_shared_transition_progress(0.5);
    let backward_px = ctx.render_clipped_view_tree(&backward, BG).expect("render");

    // One quantisation level of slack, and only that: the sum accumulates in
    // the render format, so the first layer's contribution is rounded to that
    // format's precision before the second is added — and the two directions
    // add the same pair in the opposite order. Addition itself is exact; the
    // rounding between the two adds is not. Any larger gap is order
    // *dependence*, which is the bug this pins.
    for (x, y) in PROBE_SAMPLES {
        let (fr, fg, fb) = px(&forward_px, x, y);
        let (br, bg, bb) = px(&backward_px, x, y);
        assert!(
            fr.abs_diff(br) <= 1 && fg.abs_diff(bg) <= 1 && fb.abs_diff(bb) <= 1,
            "the straddle must be colour-continuous at ({x},{y}): \
             ({fr},{fg},{fb}) vs ({br},{bg},{bb})"
        );
    }
    assert_eq!(
        diff_count(&forward_px, &backward_px, 1),
        0,
        "a commutative blend has no preferred direction"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn summing_two_opaque_white_endpoints_does_not_overshoot() {
    let mut ctx = ctx();
    let white = Color::WHITE;
    let mut tree = held_morph(&mut ctx, white, white);

    // Two fully-lit endpoints are where an unweighted addition shows itself:
    // white + white overshoots, and on a unorm target it clamps flat (or, in a
    // float intermediate, blows past 1 and clamps later). Weights that sum to
    // 1 keep the total at exactly white for the whole flight, so the hero
    // neither blooms in the middle nor wraps.
    for progress in [0.0, 0.25, 0.5, 0.75, 1.0] {
        tree.set_shared_transition_progress(progress);
        let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
        for (x, y) in PROBE_SAMPLES {
            assert_eq!(
                px(&pixels, x, y),
                (255, 255, 255),
                "white-on-white at progress {progress} must stay white at ({x},{y})"
            );
        }
    }
}

#[test]
#[ignore = "requires GPU backend"]
fn flat_path_crossfade_still_sags_at_the_midpoint() {
    let mut ctx = ctx();
    let mut tree = identical_morph(&mut ctx);

    let mut plain = ViewTree::new(probe_route()).expect("plain tree");
    layout(&mut ctx, &mut plain);
    let reference = ctx
        .frame(BG)
        .animated_view_tree(&plain)
        .render()
        .expect("render");

    tree.set_shared_transition_progress(0.5);
    let mid = ctx
        .frame(BG)
        .animated_view_tree(&tree)
        .render()
        .expect("render");

    // A documented divergence, pinned so it cannot drift silently: the flat
    // path is one z-interleaved instanced draw with no offscreen isolation, so
    // its cross-fade stays source-over and its midpoint still sags toward the
    // container. Every lumina-ui runner app renders on the clipped path, which
    // is exact. If the flat path ever gains isolation, this test fails —
    // update it and the divergence list together.
    let (wx, wy) = PROBE_SAMPLES[0];
    let (r, g, b) = px(&mid, wx, wy);
    let (rr, rg, rb) = px(&reference, wx, wy);
    assert_eq!(
        (rr, rg, rb),
        (255, 255, 255),
        "the fixture's probe point is opaque white in the plain tree"
    );
    assert!(
        g < rg && b < rb,
        "flat-path midpoint should still sag toward the red container, \
         got ({r},{g},{b}) against ({rr},{rg},{rb})"
    );
}

// =============================================================================
// Relayout content morphing (§5.5)
// =============================================================================

const PARAGRAPH: &str =
    "A hero paragraph that wraps to several lines in the card and one in the header";

/// A hero of the given width carrying one wrapping paragraph, opted into
/// `content`. Narrow → many lines; wide → few.
fn para_route(hero_width: f32, content: TransitionContent) -> View {
    View::new()
        .with_style(|s| {
            s.width_percent(100.0)
                .height_percent(100.0)
                .column()
                .padding(Space::Px(20.0))
        })
        .child(
            View::new()
                .transition_id("hero")
                .transition_content(content)
                .with_style(|s| {
                    s.width(hero_width)
                        .background(blue())
                        .corner_radius(Radius::Px(10.0))
                        .padding(Space::Px(12.0))
                        .column()
                })
                .child(
                    View::new()
                        .text(PARAGRAPH)
                        .wrap()
                        .font_size(15.0)
                        .line_height(20.0)
                        .text_color(Color::WHITE),
                ),
        )
}

/// Settles a transition to completion, re-laying the tree out each frame — the
/// state a real app runner is in while animating, and the only way a relayout
/// hero's per-frame reflow (which runs at the layout tail) advances.
fn settle_with_layout(ctx: &mut HeadlessContext, tree: &mut ViewTree) {
    let mut frames = 0;
    loop {
        let animating = tree.update_shared_transition(1.0 / 120.0);
        layout(ctx, tree);
        frames += 1;
        if !animating || frames >= 1000 {
            break;
        }
    }
    assert_eq!(
        tree.shared_transition().expect("still installed").state,
        TransitionState::Completed
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn relayout_settled_morph_matches_plain_destination() {
    // Seamlessness (§5.5): a relaid hero at progress 1 must be pixel-identical
    // to the live destination — the reflowed fragment lays out at the exact
    // destination box under a neutral state, so dropping the morph is invisible.
    let mut ctx = ctx();
    let mut tree = ViewTree::new(para_route(120.0, TransitionContent::Relayout)).expect("tree");
    warm(&mut ctx, &mut tree);
    tree.begin_shared_transition(Transition::SNAPPY);
    tree.set_root(para_route(340.0, TransitionContent::Relayout))
        .expect("rebuild");
    layout(&mut ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, BG)
        .expect("warm render");
    settle_with_layout(&mut ctx, &mut tree);

    // The destination, plain — no transition. Cross-fade content mode: the
    // plain tree has no morph, so the mode is irrelevant to its rendering.
    let mut plain = ViewTree::new(para_route(340.0, TransitionContent::CrossFade)).expect("plain");
    layout(&mut ctx, &mut plain);

    let morphed = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    let reference = ctx.render_clipped_view_tree(&plain, BG).expect("render");

    // Whole-frame: only sub-pixel AA edge differences are tolerable, as with
    // the cross-fade seamlessness test.
    let diffs = diff_count(&morphed, &reference, 8);
    let total = (W * H) as usize;
    assert!(
        diffs * 100 < total,
        "settled relayout morph differs from plain tree on {diffs}/{total} px"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn mixed_opt_in_renders_relaid_destination_over_frozen_origin() {
    // Mixed opt-in (§5.5): the destination relays out, the origin cross-fades —
    // one relaid layer plus one frozen layer in the isolated-layer sum. Both
    // must render: at mid-flight the container blends and the hero text is
    // present (not blanked by a broken layer composition).
    let mut ctx = ctx();
    let mut tree = ViewTree::new(para_route(120.0, TransitionContent::CrossFade)).expect("tree");
    warm(&mut ctx, &mut tree);
    tree.begin_shared_transition_interactive(Transition::SNAPPY);
    tree.set_root(para_route(340.0, TransitionContent::Relayout))
        .expect("rebuild");
    layout(&mut ctx, &mut tree);
    let _ = ctx
        .render_clipped_view_tree(&tree, BG)
        .expect("warm render");
    // Bind the frozen origin/destination content, then drive to mid-flight and
    // reflow.
    let state = lumina::layout::InteractionContext::new();
    let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &std::collections::HashSet::new());
    tree.update_shared_transition(1.0 / 120.0);
    tree.set_shared_transition_progress(0.5);
    layout(&mut ctx, &mut tree);

    let m = &tree.shared_transition().expect("running").morphs[0];
    assert_eq!(m.from_content(), TransitionContent::CrossFade);
    assert_eq!(m.to_content(), TransitionContent::Relayout);
    assert!(
        !m.to.fragment.text.is_empty(),
        "the relaid destination fragment carries reflowed text"
    );

    let frame = m.sample(0.5);
    let pixels = ctx.render_clipped_view_tree(&tree, BG).expect("render");
    // Container center blends toward blue and wins over the background.
    let cx = (frame.rect.x + frame.rect.width / 2.0) as u32;
    let cy = (frame.rect.y + frame.rect.height / 2.0) as u32;
    let (r, g, b) = px(&pixels, cx, cy);
    assert!(
        b > r && b > 60,
        "mixed-opt morph center should show the blue hero, got ({r},{g},{b})"
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn relayout_frame_time_stays_within_budget() {
    // A budget probe on the demo hero: one reflow is a layout + scene
    // generation of a single hero subtree. The ceiling is generous (it must
    // survive CI hardware and a debug build); it only trips on a catastrophic
    // regression — an accidental whole-tree relayout, or reflow running every
    // frame for a cross-fade hero.
    let mut ctx = ctx();
    let mut tree = ViewTree::new(para_route(120.0, TransitionContent::Relayout)).expect("tree");
    warm(&mut ctx, &mut tree);
    tree.begin_shared_transition_interactive(Transition::SNAPPY);
    tree.set_root(para_route(340.0, TransitionContent::Relayout))
        .expect("rebuild");
    layout(&mut ctx, &mut tree);

    let mut total = std::time::Duration::ZERO;
    let samples = 30;
    for i in 0..samples {
        let progress = i as f32 / samples as f32;
        tree.set_shared_transition_progress(progress);
        let start = std::time::Instant::now();
        layout(&mut ctx, &mut tree); // includes the reflow at the layout tail
        total += start.elapsed();
    }
    let per_frame_ms = total.as_secs_f64() * 1000.0 / samples as f64;
    println!("relayout reflow: {per_frame_ms:.3} ms/frame (layout tail, one hero)");
    assert!(
        per_frame_ms < 16.0,
        "reflow layout budget blown: {per_frame_ms:.3} ms/frame"
    );
}
