use super::*;

// ==========================================================================
// Presence + Layout Animation Lifecycle Tests
//
// Drive the full enter/exit/move/re-enter lifecycle through the public flow
// (set_root → compute_layout → reconcile_presence → update_presence /
// update_presence_ghosts) and assert the NodeTransforms and ghosts the
// renderer consumes. Mirrors the overlay is_closing lifecycle tests.
// ==========================================================================

use crate::api::{ChildAnimation, MotionPreference};

const PRESENCE_DT: f32 = 1.0 / 60.0;

/// A row container with `animate_children` and one keyed, colored 100×50
/// item per key. Children are colored by index (red, blue, green, …) so a
/// specific item's quad — live or ghost — is identifiable in scene output,
/// and scene generation caches a fragment per item.
fn presence_list_with(spec: ChildAnimation, keys: &[&str]) -> View {
    const PALETTE: [Color; 3] = [Color::RED, Color::BLUE, Color::GREEN];
    View::new()
        .key("list")
        .animate_children(spec)
        .style(Style::new().width(600.0).height(100.0).gap(Space::Px(0.0)))
        .children(keys.iter().enumerate().map(|(i, k)| {
            View::new().key(Cow::Owned((*k).to_owned())).style(
                Style::new()
                    .width(100.0)
                    .height(50.0)
                    .background(PALETTE[i % PALETTE.len()]),
            )
        }))
}

fn presence_list(keys: &[&str]) -> View {
    presence_list_with(ChildAnimation::new(), keys)
}

/// Ticks live presence springs until they settle; panics if they never do.
fn settle_presence(state: &mut InteractionContext, tree: &mut ViewTree) {
    for _ in 0..600 {
        if !state.update_presence(tree, PRESENCE_DT) {
            return;
        }
    }
    panic!("presence springs did not settle in 10s");
}

#[test]
fn presence_enter_springs_new_key_to_identity() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    assert!(state.has_animating_presence());
    assert!(tree.has_active_presence(&state));

    // While entering, the child renders faded toward the away-state.
    state.update_presence(&mut tree, PRESENCE_DT);
    let id = tree.find_view_by_key("a").unwrap();
    let nt = tree
        .get_node_transform(id)
        .expect("entering child has a NodeTransform");
    assert!(nt.opacity < 1.0);

    // Settled: transform cleared, nothing owes frames.
    settle_presence(&mut state, &mut tree);
    assert!(!state.has_animating_presence());
    assert!(!tree.has_active_presence(&state));
    assert!(tree.get_node_transform(id).is_none());
}

#[test]
fn presence_exit_captures_ghost_that_outlives_removal() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree); // cache the fragments exits freeze from

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.has_presence_ghost("b"));
    assert!(
        tree.has_active_presence(&state),
        "removal owes at least one more rendered frame"
    );

    let mut frames = 0;
    while tree.update_presence_ghosts(PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "exit ghost did not settle in 10s");
    }
    assert!(frames >= 1);
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state));
}

#[test]
fn presence_exit_without_cached_fragment_snaps() {
    // No scene was ever generated, so there is no fragment to freeze:
    // the exit snaps (graceful degradation) instead of ghosting.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    tree.set_root(presence_list(&["a"])).unwrap();
    assert!(!tree.has_presence_ghost("b"));
}

#[test]
fn presence_move_glides_survivor_from_old_slot() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let old_b = tree
        .get_bounds(tree.find_view_by_key("b").unwrap())
        .unwrap();

    // Removing "a" reflows "b" into the gap.
    tree.set_root(presence_list(&["b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let id_b = tree.find_view_by_key("b").unwrap();
    let new_b = tree.get_bounds(id_b).unwrap();
    assert!(new_b.x < old_b.x, "survivor moved into the gap");

    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    assert!(state.has_animating_presence());

    // The glide starts at the old slot: offset ≈ old − new, no fade/scale.
    state.update_presence(&mut tree, 1e-4);
    let nt = tree
        .get_node_transform(id_b)
        .expect("moving child has a NodeTransform");
    assert!((nt.offset.0 - (old_b.x - new_b.x)).abs() < 1.0);
    assert!((nt.opacity - 1.0).abs() < 1e-3, "a move never fades");
    assert!((nt.scale - 1.0).abs() < 1e-3, "a move never scales");

    // Bounds stay layout-space during the glide (the FLIP invariant).
    assert_eq!(tree.get_bounds(id_b).unwrap().x, new_b.x);

    settle_presence(&mut state, &mut tree);
    assert!(tree.get_node_transform(id_b).is_none());
}

#[test]
fn presence_reenter_reverses_from_ghost_progress() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    // Remove "b" and let its exit run partway out.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.prune_animations(&tree);
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();
    assert!(
        progress > 0.05 && progress < 1.0,
        "exit mid-flight: {progress}"
    );

    // "b" returns: the enter resumes from the ghost's progress and the
    // ghost is dropped as redundant.
    tree.set_root(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    tree.update_presence_ghosts(PRESENCE_DT);
    assert!(!tree.has_presence_ghost("b"));

    state.update_presence(&mut tree, 1e-4);
    let id_b = tree.find_view_by_key("b").unwrap();
    let nt = tree
        .get_node_transform(id_b)
        .expect("re-entering child animates");
    assert!(
        (nt.opacity - progress).abs() < 0.02,
        "enter resumed at ghost progress {progress}, got opacity {}",
        nt.opacity
    );
}

#[test]
fn presence_enter_survives_set_root_by_key() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    for _ in 0..3 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    let id = tree.find_view_by_key("a").unwrap();
    let mid_enter = tree.get_node_transform(id).unwrap().opacity;
    assert!(mid_enter > 0.0 && mid_enter < 1.0);

    // A rebuild with the same keys must continue, not restart, the enter.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.prune_animations(&tree);
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    state.update_presence(&mut tree, PRESENCE_DT);

    let id = tree.find_view_by_key("a").unwrap();
    let after_rebuild = tree.get_node_transform(id).unwrap().opacity;
    assert!(
        after_rebuild >= mid_enter,
        "enter restarted: {mid_enter} → {after_rebuild}"
    );
}

#[test]
fn prune_keeps_presence_state_while_ghost_lives() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    // Exiting key survives the prune while its ghost animates out…
    state.prune_animations(&tree);
    assert!(state.presence.contains_key("b"));

    // …and is collected once the ghost expires.
    while tree.update_presence_ghosts(PRESENCE_DT) {}
    state.prune_animations(&tree);
    assert!(!state.presence.contains_key("b"));
    assert!(state.presence.contains_key("a"));
}

#[test]
fn set_overlay_migrates_presence_ghosts_to_replacement_tree() {
    use crate::layout::OverlayLayer;

    // An overlay tree with an in-flight exit ghost…
    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let state = InteractionContext::new();
    let _ = inner.generate_clipped_scene(&state, 0.0);
    inner.set_root(presence_list(&["a"])).unwrap();
    assert!(inner.has_presence_ghost("b"));

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    // …must keep that ghost when a resolver-style rebuild replaces the layer
    // with a fresh tree.
    let fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(layer.tree.has_presence_ghost("b"));
}

#[test]
fn presence_reduced_motion_suppresses_enter_and_move() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Enter: appears in place, owes nothing.
    state.reconcile_presence(&tree, MotionPreference::Reduce);
    assert!(!state.has_animating_presence());
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id_a).is_none());

    // Move: survivors reflow without a glide.
    tree.set_root(presence_list(&["b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::Reduce);
    assert!(!state.has_animating_presence());
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_b = tree.find_view_by_key("b").unwrap();
    assert!(tree.get_node_transform(id_b).is_none());
}

#[test]
fn presence_stagger_delays_later_siblings() {
    let spec = ChildAnimation::new().stagger(0.1);
    let mut tree = ViewTree::new(presence_list_with(spec.clone(), &["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    // One frame in: "a" is entering, "b" still holds at the away-state.
    state.update_presence(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    let id_b = tree.find_view_by_key("b").unwrap();
    assert!(tree.get_node_transform(id_a).unwrap().opacity > 0.0);
    assert_eq!(tree.get_node_transform(id_b).unwrap().opacity, 0.0);

    // Once its delay elapses, "b" enters too.
    for _ in 0..12 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    assert!(tree.get_node_transform(id_b).unwrap().opacity > 0.0);
}

// ==========================================================================
// Presence Ghost Rendering Tests
//
// Exit ghosts are frozen scene-cache primitives emitted into the clipped
// scene after the live walk, transformed each frame by the interpolated exit
// ViewTransition. These assert the emitted quads/text the compositor
// consumes — position, premultiplied alpha, clip freezing, key stripping —
// and that a pure in-place fade stays fresh through the cached scene path.
// ==========================================================================

/// Finds the first quad in a scene matching a predicate, if any.
fn find_quad(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> Option<crate::api::Quad> {
    scene
        .quad_groups
        .iter()
        .flat_map(|g| &g.quads)
        .find(|q| pred(q))
        .cloned()
}

#[test]
fn presence_ghost_replays_frozen_quad_then_fades_then_expires() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let live_b = find_quad(&scene, is_blue).expect("live b renders");

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    // Freshly captured (progress 1.0): the ghost replays b's last live frame
    // exactly — same position, full alpha.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let ghost = find_quad(&scene, is_blue).expect("ghost renders after removal");
    assert_eq!(ghost.position[0], live_b.position[0]);
    assert_eq!(ghost.position[1], live_b.position[1]);
    assert_eq!(
        ghost.style.background.alpha(),
        live_b.style.background.alpha()
    );

    // Mid-exit: a fade away-state premultiplies the ghost's alpha by the
    // spring's progress.
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();
    assert!(progress < 1.0);
    // Mid-exit the fading ghost renders into a fade region: its content stays
    // at full alpha and the fade rides the layer's opacity.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, ghost) =
        faded_quad(&scene, is_blue).expect("mid-exit ghost renders in a fade region");
    assert!(
        (layer.opacity - progress).abs() < 1e-4,
        "layer opacity {} should track exit progress {progress}",
        layer.opacity
    );
    assert_eq!(ghost.position[0], live_b.position[0]);
    assert_eq!(
        ghost.style.background.alpha(),
        live_b.style.background.alpha(),
        "flattened content keeps full alpha"
    );

    // Expired: the ghost leaves the scene entirely.
    while tree.update_presence_ghosts(PRESENCE_DT) {}
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(find_quad(&scene, is_blue).is_none());
    assert!(scene.quad_groups.iter().all(|g| g.filter.is_none()));
}

#[test]
fn presence_ghost_slides_toward_the_away_state() {
    let spec = ChildAnimation::slide(crate::api::Edge::Right, 40.0);
    let mut tree = ViewTree::new(presence_list_with(spec.clone(), &["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let frozen_x = find_quad(&scene, is_blue).expect("live b renders").position[0];

    tree.set_root(presence_list_with(spec, &["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();

    // slide(Right, 40) away-state offsets +40 px at progress 0; mid-exit the
    // ghost sits at frozen_x + 40·(1 − progress). The slide is baked into the
    // layer's content; the fade rides the layer.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, ghost) =
        faded_quad(&scene, is_blue).expect("sliding+fading ghost renders in a fade region");
    let expected_x = frozen_x + 40.0 * (1.0 - progress);
    assert!(
        (ghost.position[0] - expected_x).abs() < 1e-3,
        "ghost x {} should be {expected_x}",
        ghost.position[0]
    );
    assert!(
        (layer.bounds[0] - expected_x).abs() < 1e-3,
        "layer bounds follow the slid content"
    );
}

/// Asserts two `[x, y, w, h]` rects agree to float noise.
fn assert_rect_near(actual: [f32; 4], expected: [f32; 4], what: &str) {
    assert!(
        actual
            .iter()
            .zip(expected)
            .all(|(a, e)| (a - e).abs() < 1e-3),
        "{what}: {actual:?}, expected {expected:?}"
    );
}

/// Removes `b` from the presence list `list` builds (its children exiting
/// with `slide(Right, 40)`) and ticks the ghost six frames into its exit.
/// Returns the scene before the removal, the scene mid-exit, and how far
/// the ghost has slid.
fn ghost_mid_slide(
    list: impl Fn(&[&str]) -> View,
) -> (crate::layout::SceneOutput, crate::layout::SceneOutput, f32) {
    let mut tree = ViewTree::new(list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let live = tree.generate_clipped_scene(&state, 0.0);

    tree.set_root(list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let slid = 40.0 * (1.0 - tree.presence_ghost_progress("b").unwrap());
    assert!(slid > 1.0, "the ghost is mid-slide, {slid} px out");
    let ghost = tree.generate_clipped_scene(&state, 0.0);
    (live, ghost, slid)
}

/// The group drawing the first quad `pred` matches.
fn group_of(
    scene: &crate::layout::SceneOutput,
    pred: impl Fn(&crate::api::Quad) -> bool,
) -> crate::layout::ClippedQuadGroup {
    scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(&pred))
        .cloned()
        .expect("a group draws the quad")
}

#[test]
fn presence_ghost_slides_within_its_ancestors_clip() {
    // The container clips its children and stays where it is, so it cuts the
    // exiting ghost where it stands rather than sliding with it. The ghost's
    // frozen rect, moved with it, cuts nothing its last frame showed.
    let clipped = |keys: &[&str]| {
        let mut v = presence_list_with(ChildAnimation::slide(crate::api::Edge::Right, 40.0), keys);
        v.style.overflow = Overflow::Hidden;
        v
    };
    let (live, ghost, slid) = ghost_mid_slide(clipped);
    let [x, y, w, h] = group_of(&live, is_blue)
        .clip_rect
        .expect("children are clipped");

    let ghost_group = group_of(&ghost, is_blue);
    assert_rect_near(
        ghost_group.clip_rect.expect("the ghost is clipped"),
        [x + slid, y, w - slid, h],
        "the container's clip where it stands, cut by its copy slid with the ghost",
    );
    let quad = ghost_group.quads.iter().find(|q| is_blue(q)).unwrap();
    assert!(
        (quad.position[0] - (100.0 + slid)).abs() < 1e-3,
        "the quad itself slid right"
    );
}

#[test]
fn presence_ghost_moves_the_clips_its_own_views_add() {
    use crate::api::Shape;

    // A 200-wide container clipping to a rect and an ellipse (stencil) holds
    // cards that clip their content to their rounded box (an alpha mask),
    // each around an ellipse-clipped well holding a blue chip. The chip draws
    // under every kind of clip, half inherited from the container and half
    // its card's own.
    let cards = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(200.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .overflow(Overflow::Hidden)
                    .clip_shape(Shape::Ellipse),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .overflow(Overflow::Hidden)
                            .corner_radius(Radius::Px(8.0)),
                    )
                    .child(
                        View::new()
                            .style(
                                Style::new()
                                    .width(80.0)
                                    .height(40.0)
                                    .clip_shape(Shape::Ellipse),
                            )
                            .child(
                                View::new().style(
                                    Style::new()
                                        .width(60.0)
                                        .height(30.0)
                                        .background(Color::BLUE),
                                ),
                            ),
                    )
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(cards);
    let b_chip = |q: &crate::api::Quad| is_blue(q) && q.position[0] > 50.0;
    let live = group_of(&live, b_chip);
    let ghost = group_of(&ghost, b_chip);

    // The card's box, moved with the ghost, where the container's edge at
    // x = 200 still cuts it.
    let [x, y, w, h] = live.clip_rect.expect("the card clips the chip");
    assert_rect_near(
        ghost.clip_rect.expect("the ghost's chip is clipped"),
        [x + slid, y, w - slid, h],
        "clip rect",
    );

    assert_eq!(ghost.clip_shapes.len(), 2);
    assert_eq!(
        ghost.clip_shapes[0].bounds, live.clip_shapes[0].bounds,
        "the container's ellipse stays where the container is"
    );
    let [x, y, w, h] = live.clip_shapes[1].bounds;
    assert_rect_near(
        ghost.clip_shapes[1].bounds,
        [x + slid, y, w, h],
        "the well's ellipse moves with the ghost",
    );

    let [x, y, w, h] = live.alpha_mask.expect("the card's corners mask").bounds;
    assert_rect_near(
        ghost.alpha_mask.expect("the ghost keeps its mask").bounds,
        [x + slid, y, w, h],
        "the card's rounded mask moves with the ghost",
    );
}

#[test]
fn presence_ghost_moves_its_own_filter_layer() {
    use crate::api::Filter;

    // A greyscale container holds red cards, each with a blurred blue chip:
    // the card draws in the container's layer, the chip in its own.
    let cards = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(600.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .filter(Filter::Grayscale(1.0)),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .style(
                        Style::new()
                            .width(100.0)
                            .height(50.0)
                            .background(Color::RED),
                    )
                    .child(
                        View::new().style(
                            Style::new()
                                .width(60.0)
                                .height(30.0)
                                .background(Color::BLUE)
                                .filter(Filter::Blur(3.0)),
                        ),
                    )
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(cards);
    let b_card = |q: &crate::api::Quad| q.style.background.linear_r() > 0.5 && q.position[0] > 50.0;
    let b_chip = |q: &crate::api::Quad| is_blue(q) && q.position[0] > 50.0;

    assert_eq!(
        group_of(&ghost, b_card).filter,
        group_of(&live, b_card).filter,
        "the card stays in the container's layer, where the container is"
    );

    let live = group_of(&live, b_chip).filter.expect("the chip is blurred");
    let ghost = group_of(&ghost, b_chip)
        .filter
        .expect("the ghost keeps its blur");
    let [x, y, w, h] = live.bounds;
    assert_rect_near(ghost.bounds, [x + slid, y, w, h], "the chip's layer moves");
    let [x, y, w, h] = live.element;
    assert_rect_near(ghost.element, [x + slid, y, w, h], "the chip's box moves");
    assert_eq!(
        ghost.identity(),
        live.identity(),
        "the layer keeps the identity its text routes by"
    );
}

#[cfg(feature = "text")]
#[test]
fn presence_ghost_text_clip_slides_with_its_label() {
    // lumina-ui's dismissed toast: a label cut to its own box (a truncated
    // run) is the exiting view's own clip, so it slides with the text. Left
    // where the label was, it cut the sliding text to its first letter.
    let labels = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::slide(crate::api::Edge::Right, 40.0))
            .style(
                Style::new()
                    .width(600.0)
                    .height(100.0)
                    .gap(Space::Px(0.0))
                    .overflow(Overflow::Hidden),
            )
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .text(format!("Undo {k}"))
                    .text_overflow(crate::api::TextOverflow::Ellipsis)
                    .style(Style::new().width(100.0).height(50.0))
            }))
    };
    let (live, ghost, slid) = ghost_mid_slide(labels);
    let label = |scene: &crate::layout::SceneOutput| {
        scene
            .text
            .iter()
            .find(|t| t.text == "Undo b")
            .cloned()
            .expect("b's label renders")
    };
    let (live, ghost) = (label(&live), label(&ghost));

    assert!((ghost.x - (live.x + slid)).abs() < 1e-3, "the text slid");
    let [x, y, w, h] = live
        .clip_bounds
        .expect("a truncated label is cut to its box");
    assert_rect_near(
        ghost.clip_bounds.expect("the ghost's label is still cut"),
        [x + slid, y, w, h],
        "the label's clip slides with it",
    );
}

#[test]
fn presence_ghost_is_not_hit_testable() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    // The ghost renders at b's old slot (x 100..200), but hit-testing walks
    // the live tree: the deepest view there is the container.
    assert_eq!(tree.node_at(150.0, 25.0), tree.find_view_by_key("list"));
}

#[test]
fn presence_ghost_strips_scroll_and_view_keys() {
    use crate::api::Transition;
    use crate::api::{Quad, ViewTransition};
    use crate::layout::presence::Ghost;
    use crate::layout::scene_cache::{CachedRawQuad, CachedSceneFragment};

    // A frozen fragment whose primitives carry scroll/content-cache routing
    // keys, as content inside a scroll container would.
    let fragment = CachedSceneFragment {
        raw_quads: vec![CachedRawQuad {
            z: 1.0,
            clip: None,
            clip_shapes: vec![],
            alpha_mask: None,
            filter: None,
            quad: Quad::new()
                .at(10.0, 10.0)
                .size(50.0, 20.0)
                .with_style(crate::api::Style::new().background(Color::BLUE)),
            lowered: None,
            scroll_key: Some(std::sync::Arc::from("scroller")),
        }],
        text: vec![],
        scroll_containers: vec![],
        position: (10.0, 10.0),
        size: (50.0, 20.0),
        context_hash: 0,
        interaction_hash: 0,
        generation: 0,
        inherited: Default::default(),
    };

    let mut tree = ViewTree::new(View::new()).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.presence_ghosts.push(Ghost::from_fragment(
        Cow::Borrowed("gone"),
        &fragment,
        ViewTransition::fade(),
        Transition::SMOOTH,
        1.0,
    ));

    // The ghost changes every frame, so it must not be routed into a scroll
    // container's cached content layer.
    let scene = gen_scene(&mut tree);
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(is_blue))
        .expect("ghost group");
    assert_eq!(group.scroll_container_key, None);
}

#[cfg(feature = "text")]
#[test]
fn presence_ghost_text_fades_and_sheds_identity() {
    let list = |keys: &[&str]| {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::new())
            .style(Style::new().width(600.0).height(100.0))
            .children(keys.iter().map(|k| {
                View::new()
                    .key(Cow::Owned((*k).to_owned()))
                    .text(*k)
                    .style(Style::new().width(100.0).height(50.0))
            }))
    };
    let mut tree = ViewTree::new(list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(
        scene.text.iter().any(|t| t.text == "b"),
        "live b text renders"
    );

    tree.set_root(list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    for _ in 0..6 {
        tree.update_presence_ghosts(PRESENCE_DT);
    }
    let progress = tree.presence_ghost_progress("b").unwrap();

    let scene = tree.generate_clipped_scene(&state, 0.0);
    // The ghost's text renders into its fade region at full alpha; the
    // region's opacity is the fade.
    let ghost_text = scene
        .text
        .iter()
        .find(|t| t.text == "b")
        .expect("ghost text renders after removal");
    let ghost_alpha = composited_text_alpha(&scene, ghost_text);
    assert!(
        (ghost_alpha - progress).abs() < 1e-4,
        "ghost text alpha {ghost_alpha} should track exit progress {progress}"
    );
    // Render-only: no identity for text hit-testing, no content-cache routing.
    assert_eq!(ghost_text.view_key, None);
    assert_eq!(ghost_text.scroll_container_key, None);
}

#[test]
fn presence_pure_fade_stays_fresh_through_the_cached_scene_path() {
    // An in-place fade never changes position or size — the classic stale
    // scene-fragment case. The fade rides a fade region whose opacity comes
    // fresh from the springs each frame, so consecutive cached generations
    // must show the fade actually advancing while the layer's content stays
    // at full alpha.
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);

    let layer_opacity = |scene: &crate::layout::SceneOutput| {
        let (layer, quad) = faded_quad(scene, is_red).expect("entering a renders in a fade region");
        assert_eq!(
            quad.style.background.alpha(),
            1.0,
            "the layer's content keeps full alpha"
        );
        layer.opacity
    };

    state.update_presence(&mut tree, PRESENCE_DT);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let o1 = layer_opacity(&scene);

    state.update_presence(&mut tree, PRESENCE_DT);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let o2 = layer_opacity(&scene);

    assert!(o1 < 1.0, "first frame is mid-fade, got {o1}");
    assert!(
        o2 > o1,
        "cached path replayed a stale fade frame: {o1} → {o2}"
    );

    // Settled: the region is gone and a renders inline at full alpha.
    settle_presence(&mut state, &mut tree);
    let scene = tree.generate_clipped_scene(&state, 0.0);
    assert!(faded_quad(&scene, is_red).is_none());
    let quad = find_quad(&scene, is_red).expect("settled a renders inline");
    assert_eq!(quad.style.background.alpha(), 1.0);
}

#[test]
fn presence_fade_under_a_clipping_ancestor_renders_in_a_fade_region() {
    // Every app sits in a clipping viewport. The clip is the layer's: the
    // content renders unclipped into the layer, and the group keeps the clip
    // for the layer's composite.
    let clipped = |keys: &[&str]| {
        let mut v = presence_list(keys);
        v.style.overflow = Overflow::Hidden;
        v
    };
    let mut tree = ViewTree::new(clipped(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    state.update_presence(&mut tree, PRESENCE_DT);

    let id = tree.find_view_by_key("a").unwrap();
    let opacity = tree.get_node_transform(id).unwrap().opacity;
    assert!(opacity < 1.0);

    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (region, quad) = faded_quad(&scene, is_red).expect("fading a renders in a fade region");
    assert!((region.opacity - opacity).abs() < 1e-6);
    assert_eq!(
        quad.style.opacity, 1.0,
        "the layer's content keeps full alpha"
    );
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.quads.iter().any(is_red))
        .expect("a's group");
    let list = tree.view_by_key("list").expect("the clipping list").1;
    assert_eq!(
        group.clip_rect,
        Some([list.x, list.y, list.width, list.height]),
        "the group keeps the ancestor clip for the composite"
    );
}

#[test]
fn presence_nested_fade_premultiplies_inside_the_outer_layer() {
    // One level of layers: the outermost fading node becomes the fade region;
    // a fading descendant premultiplies within the layer's content.
    let child = View::new().key("inner").style(
        Style::new()
            .width(50.0)
            .height(25.0)
            .background(Color::BLUE),
    );
    let root = View::new()
        .key("outer")
        .style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .background(Color::RED),
        )
        .child(child);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.set_node_transform_by_key(
        "outer",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    );
    tree.set_node_transform_by_key(
        "inner",
        NodeTransform {
            opacity: 0.5,
            ..Default::default()
        },
    );

    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (outer, outer_quad) = faded_quad(&scene, is_red).expect("outer renders in a region");
    let (inner, inner_quad) = faded_quad(&scene, is_blue).expect("inner renders in a region");
    assert_eq!(outer, inner, "only the outermost fade becomes a region");
    assert!((outer.opacity - 0.5).abs() < 1e-6);
    assert_eq!(outer_quad.style.opacity, 1.0, "outer opacity is lifted");
    assert!(
        (inner_quad.style.opacity - 0.5).abs() < 1e-6,
        "nested fade lands on the quad opacity inside the layer's content"
    );
}

#[test]
fn presence_ghost_captured_mid_fade_starts_from_captured_opacity() {
    // Scene fragments under a fading key store full-alpha content, so a view
    // removed mid-enter must ghost from the opacity it actually had, not pop
    // to full opacity.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    for _ in 0..3 {
        state.update_presence(&mut tree, PRESENCE_DT);
    }
    let id_b = tree.find_view_by_key("b").unwrap();
    let removed_at = tree.get_node_transform(id_b).unwrap().opacity;
    assert!(
        removed_at > 0.0 && removed_at < 1.0,
        "mid-enter: {removed_at}"
    );
    let _ = tree.generate_clipped_scene(&state, 0.0); // warm the fragment

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    // Freshly captured (exit progress 1.0): the ghost's fade region starts
    // at the captured opacity, seamlessly continuing from the live frame.
    let scene = tree.generate_clipped_scene(&state, 0.0);
    let (layer, _) = faded_quad(&scene, is_blue).expect("mid-fade removal still ghosts");
    assert!(
        (layer.opacity - removed_at).abs() < 1e-4,
        "ghost starts at captured opacity {removed_at}, got {}",
        layer.opacity
    );
}

/// A clipping root the size of a small window.
fn fade_clip_root() -> View {
    View::new().style(
        Style::new()
            .width(200.0)
            .height(100.0)
            .overflow(Overflow::Hidden),
    )
}

/// A red card keyed "card" at (`left`, 20), 100×40.
fn fade_card(left: f32) -> View {
    View::new().key("card").style(
        Style::new()
            .position(crate::api::Position::Absolute)
            .left(left)
            .top(20.0)
            .width(100.0)
            .height(40.0)
            .background(Color::RED),
    )
}

fn fade_card_to(tree: &mut ViewTree, offset: (f32, f32), opacity: f32) {
    assert!(tree.set_node_transform_by_key(
        "card",
        NodeTransform {
            offset,
            opacity,
            ..Default::default()
        },
    ));
}

/// A card crossing its clipping root's edge: the region covers the content
/// within the clip, and the group keeps the clip for the layer's composite.
#[test]
fn a_fade_region_covers_its_content_within_the_clip() {
    let mut tree = ViewTree::new(fade_clip_root().child(fade_card(150.0))).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    let (region, _) = faded_quad(&scene, is_red).expect("the card renders in a fade region");
    assert_eq!(region.bounds, [150.0, 20.0, 50.0, 40.0]);
    let group = scene
        .quad_groups
        .iter()
        .find(|g| g.filter.is_some())
        .expect("the region's group");
    assert_eq!(group.clip_rect, Some([0.0, 0.0, 200.0, 100.0]));
}

/// A card its transform moves wholly outside its clip is culled where it
/// paints, opaque or fading, before any fade is captured.
#[test]
fn a_card_moved_wholly_outside_its_clip_emits_nothing() {
    let mut tree = ViewTree::new(fade_clip_root().child(fade_card(20.0))).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    fade_card_to(&mut tree, (0.0, 0.0), 1.0);
    assert!(find_quad(&gen_scene(&mut tree), is_red).is_some());
    for opacity in [1.0, 0.5] {
        fade_card_to(&mut tree, (300.0, 0.0), opacity);
        assert!(
            find_quad(&gen_scene(&mut tree), is_red).is_none(),
            "at opacity {opacity}"
        );
    }
}

/// Content captured for a fade but wholly outside its clip asks for no
/// layer: the fade's own check, for subtrees the walk cannot cull.
#[test]
fn a_fade_whose_content_is_wholly_outside_its_clip_has_no_region() {
    use crate::layout::view_tree_scene::{RawQuad, fade_region};

    let outside: RawQuad = (
        0.0,
        None,
        Vec::new(),
        None,
        None,
        Quad::new().at(300.0, 20.0).size(100.0, 40.0),
        None,
        None,
    );
    let clip = Some([0.0, 0.0, 200.0, 100.0]);
    assert!(fade_region(std::slice::from_ref(&outside), &[], clip, None, 0.5).is_none());
    assert!(fade_region(&[outside], &[], None, None, 0.5).is_some());
}

/// A truncated label keeps its own box as its clip inside the region, and
/// routes to the region's layer.
#[test]
fn a_truncated_label_keeps_its_clip_inside_a_fade_region() {
    let label = View::new()
        .text("a label much wider than its box")
        .font_size(10.0)
        .truncate()
        .style(Style::new().width(50.0).height(20.0).min_width(0.0));
    let card = fade_card(20.0).child(label);
    let mut tree = ViewTree::new(fade_clip_root().child(card)).unwrap();
    tree.compute_layout_with_text(800.0, 600.0, &mut MockMeasurer)
        .unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    let (region, _) = faded_quad(&scene, is_red).expect("the card renders in a fade region");
    let text = scene.text.first().expect("the label");
    assert_eq!(text.filter_layer, Some(region.identity()));
    assert_eq!(text.clip_bounds, Some([20.0, 20.0, 50.0, 20.0]));
}

/// Under a stencil clip or inside a filtered ancestor a fade can't be a layer
/// of its own: it premultiplies into its quads.
#[test]
fn a_fade_under_a_stencil_clip_or_a_filter_premultiplies() {
    let ancestors = [
        View::new().style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .clip_shape(crate::api::Shape::Ellipse),
        ),
        View::new().style(
            Style::new()
                .width(200.0)
                .height(100.0)
                .filter(crate::api::Filter::Blur(2.0)),
        ),
    ];
    for ancestor in ancestors {
        let mut tree = ViewTree::new(ancestor.child(fade_card(20.0))).unwrap();
        tree.compute_layout(800.0, 600.0).unwrap();
        fade_card_to(&mut tree, (0.0, 0.0), 0.5);

        let scene = gen_scene(&mut tree);
        assert!(faded_quad(&scene, is_red).is_none(), "no fade region");
        let quad = nt_quad(&scene, is_red);
        assert!((quad.style.opacity - 0.5).abs() < 1e-6);
    }
}

/// A child raised by `z_index` sorts after a later sibling, splitting the
/// fading card's content around it: the region would be two layers, so the
/// fade premultiplies instead.
#[test]
fn a_fade_region_split_by_the_z_sort_premultiplies() {
    let raised = View::new().style(
        Style::new()
            .width(20.0)
            .height(20.0)
            .z_index(2.0)
            .background(Color::BLUE),
    );
    let sibling = View::new().style(
        Style::new()
            .position(crate::api::Position::Absolute)
            .width(20.0)
            .height(20.0)
            .z_index(1.0)
            .background(Color::WHITE),
    );
    let root = fade_clip_root()
        .child(fade_card(20.0).child(raised))
        .child(sibling);
    let mut tree = ViewTree::new(root).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    fade_card_to(&mut tree, (0.0, 0.0), 0.5);

    let scene = gen_scene(&mut tree);
    assert!(scene.quad_groups.iter().all(|g| g.filter.is_none()));
    for quad in [nt_quad(&scene, is_red), nt_quad(&scene, is_blue)] {
        assert!((quad.style.opacity - 0.5).abs() < 1e-6);
    }
}

// ==========================================================================
// Presence Frame-Loop Wiring
//
// The per-frame pipeline (`InteractionContext::update_presence_animations`)
// and the tree-owned motion preference: everything an app runner touches is
// one tick call whose return value joins the redraw decision, plus
// `set_motion_preference`. These tests drive whole lifecycles through that
// single entry point and assert the loop reaches idle — the property the
// wiring exists to guarantee.
// ==========================================================================

/// Drives the full presence pipeline until it settles; panics if it never
/// does (the redraw loop would spin forever).
fn settle_pipeline(state: &mut InteractionContext, tree: &mut ViewTree) -> usize {
    let mut frames = 0;
    while state.update_presence_animations(tree, PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "presence pipeline did not settle in 10s");
    }
    frames
}

#[test]
fn presence_pipeline_animates_enter_then_settles_to_idle() {
    let mut tree = ViewTree::new(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // First tick reconciles (seeding the enter) and advances it one frame.
    assert!(state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(tree.has_active_presence(&state));
    let id = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id).unwrap().opacity < 1.0);

    assert!(settle_pipeline(&mut state, &mut tree) >= 1);
    assert!(!tree.has_active_presence(&state), "the loop idles");
    assert!(tree.get_node_transform(id).is_none());
}

#[test]
fn presence_pipeline_drives_exit_ghost_to_expiry() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree); // warm the fragments exits freeze from

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(tree.has_presence_ghost("b"));
    assert!(
        tree.has_active_presence(&state),
        "removal owes more rendered frames"
    );
    assert!(settle_pipeline(&mut state, &mut tree) >= 1);
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state), "the loop idles");
}

#[test]
fn presence_pipeline_releases_key_removed_mid_enter() {
    // A key that exits while its enter spring is mid-flight leaves a live
    // state entry nothing will ever tick again (the key is in no tree). The
    // exit record must release it, or `has_active_presence` — and the redraw
    // loop — would stay open forever.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    for _ in 0..3 {
        state.update_presence_animations(&mut tree, PRESENCE_DT);
    }
    assert!(state.has_animating_presence(), "b is mid-enter");
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    settle_pipeline(&mut state, &mut tree);
    assert!(
        !state.has_animating_presence(),
        "the mid-enter spring of the removed key was released"
    );
    assert!(!tree.has_active_presence(&state), "the loop idles");
}

#[test]
fn presence_pipeline_release_spares_a_restored_key() {
    // Two rebuilds between ticks: the key leaves and returns before the
    // pipeline drains its exit record. The stale record must not clobber the
    // restored key's live state.
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    tree.set_root(presence_list(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let id_b = tree.find_view_by_key("b").unwrap();
    let nt = tree.get_node_transform(id_b);
    assert!(
        nt.is_none() || nt.unwrap().opacity > 0.0,
        "restored key resumed from its ghost, not a from-scratch enter"
    );
    settle_pipeline(&mut state, &mut tree);
    assert!(!tree.has_active_presence(&state));
}

#[test]
fn presence_reduced_motion_end_to_end_through_tree_preference() {
    let mut tree = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    tree.set_motion_preference(MotionPreference::Reduce);
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Enter: in place, owing nothing — the pipeline is idle from frame one.
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    let id_a = tree.find_view_by_key("a").unwrap();
    assert!(tree.get_node_transform(id_a).is_none());
    let _ = gen_scene(&mut tree); // fragments exist, yet exits must not ghost

    // Exit: snaps — no ghost despite a warm fragment cache.
    tree.set_root(presence_list(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state));

    // Move: "a" reflowed into b's slot without a glide.
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(tree.get_node_transform(id_a).is_none());
}

#[test]
fn set_overlay_replace_captures_exit_ghost_from_outgoing_tree() {
    use crate::layout::OverlayLayer;

    // The resolver flow: overlay content is rebuilt into a fresh tree every
    // resolve, so the swap in `set_overlay` is where a dismissed toast's exit
    // must be detected — frozen from the outgoing tree's warm scene cache.
    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let _ = gen_scene(&mut inner);

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    fresh.compute_layout(400.0, 300.0).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let mut state = InteractionContext::new();
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(
        layer.tree.has_presence_ghost("b"),
        "exit captured across the swap"
    );
    assert!(
        host.has_active_presence(&state),
        "an overlay ghost keeps the host's redraw decision live"
    );

    assert!(settle_pipeline(&mut state, &mut host) >= 1);
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(!layer.tree.has_presence_ghost("b"));
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn set_overlay_replace_under_reduced_motion_snaps() {
    use crate::layout::OverlayLayer;

    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_motion_preference(MotionPreference::Reduce);

    let mut inner = ViewTree::new(presence_list(&["a", "b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let _ = gen_scene(&mut inner);
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut fresh = ViewTree::new(presence_list(&["a"])).unwrap();
    fresh.compute_layout(400.0, 300.0).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", fresh));

    let state = InteractionContext::new();
    let layer = host.overlays.iter().find(|o| o.key == "toasts").unwrap();
    assert!(
        !layer.tree.has_presence_ghost("b"),
        "reduced motion: the exit snaps despite a warm fragment cache"
    );
    assert!(!host.has_active_presence(&state));
}

#[test]
fn dropped_overlay_releases_mid_enter_presence_state() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    // One pipeline tick reconciles the overlay tree and starts b's enter.
    let mut state = InteractionContext::new();
    assert!(state.update_presence_animations(&mut host, PRESENCE_DT));
    assert!(state.has_animating_presence(), "b is mid-enter");

    // The overlay is removed wholesale — its tree, and b, die with it.
    assert!(host.remove_overlay("toasts").is_some());
    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(
        !state.has_animating_presence(),
        "the dying overlay's presence state was released"
    );
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn closed_overlay_releases_mid_enter_presence_state() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut state = InteractionContext::new();
    assert!(state.update_presence_animations(&mut host, PRESENCE_DT));
    assert!(state.has_animating_presence(), "b is mid-enter");

    // The animated dismissal path: close, tick the overlay spring until the
    // settled layer is dropped.
    assert!(host.close_overlay("toasts"));
    let mut frames = 0;
    while host.update_overlay_animations(PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "overlay close did not settle in 10s");
    }
    assert_eq!(host.overlay_count(), 0);

    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(
        !state.has_animating_presence(),
        "the dying overlay's presence state was released"
    );
    assert!(!host.has_active_presence(&state), "the loop idles");
}

#[test]
fn motion_preference_propagates_to_overlay_trees() {
    use crate::layout::OverlayLayer;

    let mut host = ViewTree::new(View::new()).unwrap();
    let inner = ViewTree::new(View::new()).unwrap();
    assert_eq!(inner.motion_preference(), MotionPreference::NoPreference);

    // Existing overlays pick up a change…
    host.set_overlay(OverlayLayer::new("a", inner));
    host.set_motion_preference(MotionPreference::Reduce);
    assert_eq!(
        host.overlay("a").unwrap().tree.motion_preference(),
        MotionPreference::Reduce
    );

    // …and overlays added afterward inherit it.
    let late = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("b", late));
    assert_eq!(
        host.overlay("b").unwrap().tree.motion_preference(),
        MotionPreference::Reduce
    );
}

#[test]
fn prune_animations_keeps_overlay_tree_keys() {
    use crate::layout::OverlayLayer;

    let mut inner = ViewTree::new(presence_list(&["b"])).unwrap();
    inner.compute_layout(400.0, 300.0).unwrap();
    let mut host = ViewTree::new(View::new()).unwrap();
    host.set_overlay(OverlayLayer::new("toasts", inner));

    let mut state = InteractionContext::new();
    state.update_presence_animations(&mut host, PRESENCE_DT);
    assert!(state.has_animating_presence(), "b is entering");

    // A prune against the host must see through to the overlay's live view —
    // b's springs belong to a view that still exists.
    state.prune_animations(&host);
    assert!(
        state.has_animating_presence(),
        "prune spared the overlay-resident key"
    );
}

#[test]
fn prune_animations_keeps_active_screen_transition_keys() {
    use crate::api::Transition;
    use crate::layout::{NavDirection, ScreenTransition, ScreenTransitionStyle};

    let mut incoming = ViewTree::new(
        View::new()
            .key("snap-chip")
            .style(Style::new().width(80.0).height(32.0).background(Color::RED))
            .animate_style_changes(),
    )
    .unwrap();
    incoming.compute_layout(400.0, 300.0).unwrap();
    let outgoing = ViewTree::new(View::new()).unwrap();

    let mut host = ViewTree::new(View::new()).unwrap();
    host.begin_screen_transition(ScreenTransition::new(
        outgoing,
        incoming,
        ScreenTransitionStyle::slide(),
        NavDirection::Push,
        Transition::SMOOTH,
    ));

    let mut state = InteractionContext::new();
    if let Some(st) = host.screen_transition() {
        state.init_animations_from_tree(&st.incoming, Transition::SMOOTH);
    }
    state.prune_animations(&host);

    // Re-syncing the same key with a different color must still find the entry
    // that prune_animations kept alive while the transition was active.
    let updated = ViewTree::new(
        View::new()
            .key("snap-chip")
            .style(
                Style::new()
                    .width(80.0)
                    .height(32.0)
                    .background(Color::BLUE),
            )
            .animate_style_changes(),
    )
    .unwrap();
    state.init_animations_from_tree(&updated, Transition::SMOOTH);
    assert!(
        state.is_animating(),
        "prune_animations must preserve keys resident in an active screen transition"
    );
}

#[test]
fn presence_stacked_lifetimes_are_independent() {
    // The middle of three exits: the first sibling never moves, the third
    // FLIPs into the gap while the ghost animates out — three lifecycles in
    // flight without interference, settling to the reflowed layout.
    let mut tree = ViewTree::new(presence_list(&["a", "b", "c"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    settle_pipeline(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.set_root(presence_list(&["a", "c"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(tree.has_presence_ghost("b"));

    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let id_a = tree.find_view_by_key("a").unwrap();
    let id_c = tree.find_view_by_key("c").unwrap();
    assert!(
        tree.get_node_transform(id_a).is_none(),
        "the first sibling is untouched by its neighbor's exit"
    );
    let c_nt = tree.get_node_transform(id_c).unwrap();
    assert!(
        c_nt.offset.0 > 0.0,
        "the third renders toward its old slot, gliding into the gap"
    );
    assert_eq!(c_nt.opacity, 1.0, "a FLIP move never fades");

    settle_pipeline(&mut state, &mut tree);
    assert!(!tree.has_presence_ghost("b"));
    assert!(tree.get_node_transform(id_c).is_none());
    assert_eq!(
        tree.get_bounds(id_c).unwrap().x,
        100.0,
        "c settled exactly into b's old slot"
    );
}

#[test]
fn presence_entering_view_is_hit_at_rendered_position() {
    use crate::api::Edge;

    // An enter sliding in from 80 px to the right: mid-slide, clicks land
    // where the view is drawn, not where layout will put it.
    let spec = ChildAnimation::slide(Edge::Right, 80.0);
    let mut tree = ViewTree::new(presence_list_with(spec, &["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();

    // Seed and advance barely, so the view sits near its away-state.
    state.update_presence_animations(&mut tree, 1e-4);
    let id_a = tree.find_view_by_key("a").unwrap();
    let nt = tree.get_node_transform(id_a).unwrap();
    assert!(nt.offset.0 > 70.0, "still near the away-state");
    assert!(
        nt.opacity < 0.1,
        "a slide enter fades in — and opacity must not gate hits"
    );

    // Layout slot: x 0..100 at y 0..50. Rendered: shifted right by the offset.
    assert_eq!(
        tree.node_at(50.0 + nt.offset.0, 25.0),
        Some(id_a),
        "hit at the rendered position"
    );
    assert_ne!(
        tree.node_at(10.0, 25.0),
        Some(id_a),
        "the vacated layout slot no longer hits the entering view"
    );
}

#[test]
fn presence_flip_ignores_ancestor_scroll_and_ancestor_reflow() {
    use crate::api::{Position, Space, Transition, ViewTransition};
    use crate::layout::TextMeasurer;
    use std::time::Duration;

    struct NoText;
    impl TextMeasurer for NoText {
        fn measure_text(
            &mut self,
            _: &str,
            _: f32,
            _: f32,
            _: Option<f32>,
            _: Option<u16>,
            _: Option<&str>,
        ) -> (f32, f32) {
            (0.0, 0.0)
        }
    }

    const DT: f32 = 1.0 / 60.0;
    let identity = ViewTransition {
        opacity: 1.0,
        scale: 1.0,
        scale_anchor: [0.5, 0.5],
        offset: [0.0, 0.0],
    };
    let build = |drawer_h: f32, pill_left: f32| {
        View::new()
            .key("scroll-viewport")
            .style(
                Style::new()
                    .column()
                    .gap(Space::Px(0.0))
                    .width(300.0)
                    .height(240.0),
            )
            .children(vec![
                View::new()
                    .key("disclosure-drawer")
                    .style(Style::new().width(300.0).height(drawer_h))
                    .height_transition(Transition::spring(Duration::from_millis(240), 0.0)),
                View::new()
                    .key("segmented-bar")
                    .style(Style::new().row().width(240.0).height(32.0))
                    .animate_children(
                        ChildAnimation::new()
                            .enter(identity.clone())
                            .exit(identity.clone())
                            .layout(false)
                            .spring(Transition::spring(Duration::from_millis(240), 0.0)),
                    )
                    .child(
                        View::new()
                            .key("segmented-bar::indicator")
                            .style(
                                Style::new()
                                    .position(Position::Absolute)
                                    .left(pill_left)
                                    .top(2.0)
                                    .width(80.0)
                                    .height(28.0),
                            )
                            .animate_layout(true),
                    ),
            ])
    };

    let mut ctx = InteractionContext::new();
    let mut tree = ViewTree::new(build(400.0, 4.0)).expect("tree");
    ctx.layout_frame(&mut tree, 300.0, 240.0, DT, &mut NoText)
        .expect("layout 0");
    // Settle the initial mount enter spring before testing scroll/reflow.
    while ctx.update_presence_animations(&mut tree, DT) {}

    // 1. Scrolling the ancestor container must never trigger a FLIP on the indicator.
    for step in 1..=6 {
        tree.set_scroll_offset_by_key("scroll-viewport", 0.0, -(step as f32) * 40.0);
        ctx.layout_frame(&mut tree, 300.0, 240.0, DT, &mut NoText)
            .expect("scroll layout");
        assert!(
            !ctx.update_presence_animations(&mut tree, DT),
            "scrolling ancestor must not start a FLIP animation"
        );
        let id = tree.find_view_by_key("segmented-bar::indicator").unwrap();
        assert!(
            tree.get_node_transform(id).is_none(),
            "indicator must stay locked to bar during scrolling"
        );
    }

    // 2. Closing a tall disclosure above the bar while scroll clamps back up
    // must never trigger a vertical FLIP on the indicator.
    tree.set_root(build(0.0, 4.0)).expect("close disclosure");
    let mut frames = 0;
    loop {
        let clamped_y = (-(240.0 - frames as f32 * 30.0)).min(0.0);
        tree.set_scroll_offset_by_key("scroll-viewport", 0.0, clamped_y);
        ctx.layout_frame(&mut tree, 300.0, 240.0, DT, &mut NoText)
            .expect("collapse layout");
        ctx.update_presence_animations(&mut tree, DT);
        let id = tree.find_view_by_key("segmented-bar::indicator").unwrap();
        assert!(
            tree.get_node_transform(id).is_none(),
            "indicator must not detach vertically during disclosure collapse + scroll clamp (frame {frames})"
        );
        frames += 1;
        if !tree.has_animating_sizes() {
            break;
        }
        assert!(frames < 600);
    }

    // 3. Moving the indicator horizontally inside its bar still FLIP-glides normally.
    tree.set_root(build(0.0, 96.0)).expect("switch segment");
    ctx.layout_frame(&mut tree, 300.0, 240.0, DT, &mut NoText)
        .expect("switch layout");
    assert!(
        ctx.update_presence_animations(&mut tree, DT),
        "horizontal move inside bar must still trigger FLIP"
    );
    let id = tree.find_view_by_key("segmented-bar::indicator").unwrap();
    let nt = tree
        .get_node_transform(id)
        .expect("indicator FLIP transform");
    assert!(
        nt.offset.0 < -50.0,
        "glides horizontally from left=4 toward left=96"
    );
    assert!(
        nt.offset.1.abs() < 0.01,
        "no spurious vertical offset, got {}",
        nt.offset.1
    );
}

#[test]
fn patch_subtree_captures_presence_exit_ghost() {
    let wrap = |keys: &[&str]| {
        View::new()
            .key("panel")
            .style(Style::new().width(600.0).height(100.0))
            .child(presence_list(keys))
    };

    let mut tree = ViewTree::new(
        View::new()
            .key("root")
            .style(Style::new().width(800.0).height(600.0))
            .child(wrap(&["a", "b"])),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    tree.patch_subtree("panel", wrap(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    assert!(
        tree.has_presence_ghost("b"),
        "patch_subtree must capture exit ghost for removed presence child"
    );
    assert!(tree.has_active_presence(&state));

    let mut frames = 0;
    while state.update_presence_animations(&mut tree, PRESENCE_DT) {
        frames += 1;
        assert!(frames < 600, "exit ghost did not settle in 10s");
    }
    assert!(frames >= 1);
    assert!(!tree.has_presence_ghost("b"));
    assert!(!tree.has_active_presence(&state));
    assert!(
        !state.presence.contains_key("b"),
        "exited key must be released from InteractionContext::presence"
    );
    assert!(state.presence.contains_key("a"));
}

#[test]
fn patch_subtree_exit_mid_enter_preserves_captured_opacity() {
    let wrap = |keys: &[&str]| {
        View::new()
            .key("panel")
            .style(Style::new().width(600.0).height(100.0))
            .child(presence_list(keys))
    };

    let mut tree = ViewTree::new(
        View::new()
            .key("root")
            .style(Style::new().width(800.0).height(600.0))
            .child(wrap(&["a"])),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    settle_presence(&mut state, &mut tree);
    let _ = gen_scene(&mut tree);

    // Enter "b" via patch_subtree and advance partway through its fade-in.
    tree.patch_subtree("panel", wrap(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.update_presence_animations(&mut tree, PRESENCE_DT);
    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let _ = gen_scene(&mut tree);

    let id_b = tree.find_view_by_key("b").unwrap();
    let mid_opacity = tree.get_node_transform(id_b).unwrap().opacity;
    assert!(
        mid_opacity > 0.05 && mid_opacity < 0.95,
        "expected mid-enter opacity, got {mid_opacity}"
    );

    // Remove "b" mid-enter via patch_subtree: ghost starts from mid_opacity,
    // not a pop back to 1.0.
    tree.patch_subtree("panel", wrap(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();

    let ghost = tree
        .presence_ghosts
        .iter()
        .find(|g| g.key == "b")
        .expect("mid-enter removal should capture ghost");
    let initial_ghost_opacity = ghost.layer_transform().opacity;
    assert!(
        (initial_ghost_opacity - mid_opacity).abs() < 0.02,
        "ghost opacity {initial_ghost_opacity} should start from mid-enter opacity {mid_opacity}"
    );

    while state.update_presence_animations(&mut tree, PRESENCE_DT) {}
    assert!(!tree.has_active_presence(&state));
    assert!(!state.presence.contains_key("b"));
}

#[test]
fn patch_subtree_reduced_motion_snaps_and_survivor_keeps_transform() {
    let wrap = |keys: &[&str]| {
        View::new()
            .key("panel")
            .style(Style::new().width(600.0).height(100.0))
            .child(presence_list(keys))
    };

    // Part 1: surviving child's NodeTransform survives patch_subtree by key.
    let mut tree = ViewTree::new(
        View::new()
            .key("root")
            .style(Style::new().width(800.0).height(600.0))
            .child(wrap(&["a"])),
    )
    .unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    let mut state = InteractionContext::new();
    state.reconcile_presence(&tree, MotionPreference::NoPreference);
    state.update_presence(&mut tree, PRESENCE_DT);
    let before = *tree
        .get_node_transform(tree.find_view_by_key("a").unwrap())
        .expect("a is mid-enter");

    tree.patch_subtree("panel", wrap(&["a"])).unwrap();
    let after = tree
        .get_node_transform(tree.find_view_by_key("a").unwrap())
        .expect("a must retain NodeTransform immediately after patch_subtree");
    assert_eq!(after.opacity, before.opacity);

    // Part 2: under reduced motion, patch_subtree exit snaps without a ghost
    // and releases the exited key's presence state.
    tree.set_motion_preference(MotionPreference::Reduce);
    tree.patch_subtree("panel", wrap(&["a", "b"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let _ = gen_scene(&mut tree);

    tree.patch_subtree("panel", wrap(&["a"])).unwrap();
    tree.compute_layout(800.0, 600.0).unwrap();
    assert!(!tree.has_presence_ghost("b"));
    state.update_presence_animations(&mut tree, PRESENCE_DT);
    assert!(!state.presence.contains_key("b"));
}

#[test]
fn identity_enter_and_exit_snap_across_set_root_patch_subtree_and_overlay() {
    use crate::api::{Position, ViewTransition};

    let build_bar = |pill_left: f32| {
        let identity = ViewTransition::identity();
        View::new()
            .key("seg-bar")
            .style(Style::new().row().width(240.0).height(32.0))
            .animate_children(
                ChildAnimation::new()
                    .enter(identity.clone())
                    .exit(identity)
                    .layout(false),
            )
            .child(
                View::new()
                    .key("seg-bar::indicator")
                    .style(
                        Style::new()
                            .position(Position::Absolute)
                            .left(pill_left)
                            .top(2.0)
                            .width(80.0)
                            .height(28.0)
                            .background(Color::rgb(60, 120, 240)),
                    )
                    .animate_layout(true),
            )
            .child(
                View::new()
                    .key("seg-bar-0")
                    .style(Style::new().width(80.0).height(32.0)),
            )
            .child(
                View::new()
                    .key("seg-bar-1")
                    .style(Style::new().width(80.0).height(32.0)),
            )
    };

    let wrap_panel = |child: View| {
        View::new()
            .key("inspector-body")
            .style(Style::new().width(300.0).height(200.0))
            .child(child)
    };

    // 1. Mount + FLIP + unmount via patch_subtree:
    //    Mount is immediately quiescent (no enter spring), FLIP still glides,
    //    and unmounting captures zero exit ghosts and releases presence state.
    let mut tree = ViewTree::new(
        View::new()
            .key("root")
            .style(Style::new().width(400.0).height(300.0))
            .child(wrap_panel(build_bar(0.0))),
    )
    .unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    let mut state = InteractionContext::new();
    let active_on_mount = state.update_presence_animations(&mut tree, PRESENCE_DT);
    assert!(
        !active_on_mount && !tree.has_active_presence(&state),
        "identity enter must be immediately quiescent on mount"
    );
    let _ = gen_scene(&mut tree);

    // Moving the pill still triggers a FLIP glide.
    tree.patch_subtree("inspector-body", wrap_panel(build_bar(80.0)))
        .unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    assert!(
        state.update_presence_animations(&mut tree, PRESENCE_DT),
        "FLIP-enabled pill must still glide when its layout box moves"
    );
    while state.update_presence_animations(&mut tree, PRESENCE_DT) {}
    let _ = gen_scene(&mut tree);

    // Unmounting the whole segmented control via patch_subtree snaps with zero ghosts.
    tree.patch_subtree(
        "inspector-body",
        wrap_panel(View::new().key("transparent-row")),
    )
    .unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    assert!(
        tree.presence_ghosts.is_empty(),
        "identity exit via patch_subtree must capture no ghosts"
    );
    let active_on_exit = state.update_presence_animations(&mut tree, PRESENCE_DT);
    assert!(
        !active_on_exit && !tree.has_active_presence(&state),
        "identity exit must stay quiescent"
    );
    assert!(!state.presence.contains_key("seg-bar-0"));
    assert!(!state.presence.contains_key("seg-bar::indicator"));

    // 2. Unmount via set_root captures zero ghosts.
    tree.set_root(
        View::new()
            .key("root")
            .style(Style::new().width(400.0).height(300.0))
            .child(wrap_panel(build_bar(0.0))),
    )
    .unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    state.update_presence_animations(&mut tree, PRESENCE_DT);
    let _ = gen_scene(&mut tree);

    tree.set_root(
        View::new()
            .key("root")
            .style(Style::new().width(400.0).height(300.0))
            .child(wrap_panel(View::new().key("empty"))),
    )
    .unwrap();
    tree.compute_layout(400.0, 300.0).unwrap();
    assert!(
        tree.presence_ghosts.is_empty(),
        "identity exit via set_root must capture no ghosts"
    );
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(!state.presence.contains_key("seg-bar-0"));

    // 3. Unmount via set_overlay replacement captures zero ghosts.
    let mut overlay1 = ViewTree::new(build_bar(0.0)).unwrap();
    overlay1.compute_layout(240.0, 32.0).unwrap();
    let _ = gen_scene(&mut overlay1);
    tree.set_overlay(OverlayLayer::new("popover", overlay1));
    state.update_presence_animations(&mut tree, PRESENCE_DT);

    let mut overlay2 = ViewTree::new(View::new().key("popover-empty")).unwrap();
    overlay2.compute_layout(240.0, 32.0).unwrap();
    tree.set_overlay(OverlayLayer::new("popover", overlay2));
    assert!(
        !tree.has_active_presence(&state),
        "identity exit via set_overlay must capture no ghosts"
    );
    assert!(!state.update_presence_animations(&mut tree, PRESENCE_DT));
    assert!(!state.presence.contains_key("seg-bar-0"));
}
