//! Unit tests for the presence controller's building blocks —
//! [`PresenceState`](super::PresenceState) seeding/ticking/sampling,
//! [`Ghost`](super::Ghost) capture and expiry, and presence-child spec
//! resolution. The lifecycle through the public flow (`set_root` →
//! `reconcile_presence` → `update_presence_animations`) lives in
//! `view_tree_tests.rs`.

use super::*;
use crate::api::{ChildAnimation, Edge, Quad};

const DT: f32 = 1.0 / 60.0;

fn spec_with(away: ViewTransition) -> ResolvedChildSpec {
    ResolvedChildSpec {
        key: Cow::Borrowed("k"),
        enter_away: away.clone(),
        exit_away: away,
        spring: Transition::SMOOTH,
        layout: true,
        enter_delay: 0.0,
    }
}

fn item_bounds() -> Rect {
    Rect::new(0.0, 100.0, 50.0, 50.0)
}

/// Drives `state` until both springs settle; panics if they never do.
fn settle(state: &mut PresenceState) -> usize {
    let mut ticks = 0;
    while state.tick(DT) {
        ticks += 1;
        assert!(ticks < 600, "presence springs did not settle in 10s");
    }
    ticks
}

// === PresenceState: seed / tick / sample ===

#[test]
fn seed_starts_at_away_state_and_settles_to_identity() {
    let spec = spec_with(ViewTransition::fade());
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    assert!(state.is_animating());
    let start = state.sample((50.0, 50.0));
    assert_eq!(start.opacity, 0.0, "fade enter starts fully transparent");

    assert!(settle(&mut state) >= 1, "enter must owe at least one frame");
    assert!(!state.is_animating());
    assert!(state.sample((50.0, 50.0)).is_identity());
}

#[test]
fn seed_under_reduced_motion_appears_in_place() {
    let mut spec = spec_with(ViewTransition::fade());
    spec.enter_delay = 0.5;
    let state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::Reduce);

    assert!(!state.is_animating(), "reduced motion owes no frames");
    assert!(state.sample((50.0, 50.0)).is_identity());
    assert!(!state.layout, "reduced motion suppresses FLIP");
}

#[test]
fn seed_reenter_resumes_from_ghost_progress_without_delay() {
    let mut spec = spec_with(ViewTransition::fade());
    spec.enter_delay = 0.5;
    let state = PresenceState::seed(
        &spec,
        item_bounds(),
        Some(0.4),
        MotionPreference::NoPreference,
    );

    assert_eq!(state.delay, 0.0, "a re-enter resumes immediately");
    let nt = state.sample((50.0, 50.0));
    assert!(
        (nt.opacity - 0.4).abs() < 1e-6,
        "fade enter resumed at the ghost's progress, got {}",
        nt.opacity
    );
}

#[test]
fn stagger_holds_at_away_state_then_forwards_leftover_dt() {
    let mut spec = spec_with(ViewTransition::fade());
    spec.enter_delay = 0.025; // between one and two 60 fps frames
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    assert!(state.tick(DT), "delayed enter still owes frames");
    assert_eq!(
        state.sample((50.0, 50.0)).opacity,
        0.0,
        "held at the away-state until its turn"
    );

    assert!(state.tick(DT), "delay expires mid-frame, enter starts");
    assert_eq!(state.delay, 0.0);
    assert!(
        state.sample((50.0, 50.0)).opacity > 0.0,
        "leftover dt after the delay drives the enter spring"
    );
}

#[test]
fn reconcile_accumulates_consecutive_moves() {
    let spec = spec_with(ViewTransition::fade());
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    state.reconcile(
        &spec,
        Rect::new(0.0, 60.0, 50.0, 50.0),
        Rect::new(0.0, 60.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::new(0.0, 40.0));

    // A second layout shift mid-glide adds on, keeping the rendered
    // position continuous across the jump.
    state.reconcile(
        &spec,
        Rect::new(0.0, 30.0, 50.0, 50.0),
        Rect::new(0.0, 30.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::new(0.0, 70.0));
}

#[test]
fn reconcile_detects_against_the_held_box_and_records_the_painted_one() {
    let spec = spec_with(ViewTransition::fade());
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    // A size transition above the child paints it 5px lower than the held
    // pass has it, which is where it was last frame: no move.
    state.reconcile(
        &spec,
        item_bounds(),
        Rect::new(0.0, 105.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::ZERO);

    // Next frame the held pass (the spring at last frame's size) has the
    // child where it was painted: still no move.
    state.reconcile(
        &spec,
        Rect::new(0.0, 105.0, 50.0, 50.0),
        Rect::new(0.0, 110.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::ZERO);

    // A rebuild inserts 20px above it: the held pass moves it by that alone.
    state.reconcile(
        &spec,
        Rect::new(0.0, 130.0, 50.0, 50.0),
        Rect::new(0.0, 135.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::new(0.0, -20.0));
}

#[test]
fn reconcile_ignores_sub_epsilon_layout_jitter() {
    let spec = spec_with(ViewTransition::fade());
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    state.reconcile(
        &spec,
        Rect::new(0.3, 100.2, 50.0, 50.0),
        Rect::new(0.3, 100.2, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::ZERO);
}

#[test]
fn reconcile_without_layout_never_moves() {
    let mut spec = spec_with(ViewTransition::fade());
    spec.layout = false;
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

    state.reconcile(
        &spec,
        Rect::new(0.0, 0.0, 50.0, 50.0),
        Rect::new(0.0, 0.0, 50.0, 50.0),
        MotionPreference::NoPreference,
    );
    assert_eq!(state.mv.position(), Vec2::ZERO);
}

#[test]
fn sample_composes_enter_move_and_anchored_scale() {
    let spec = spec_with(ViewTransition::scale_and_fade(0.5));
    let mut state = PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);
    state.enter.current = 0.5;
    state.mv.current = Vec2::new(10.0, 20.0);

    let nt = state.sample((100.0, 50.0));
    // interpolate(0.5): opacity 0 → 0.5, scale 0.5 → 0.75.
    assert!((nt.opacity - 0.5).abs() < 1e-6);
    assert!((nt.scale - 0.75).abs() < 1e-6);
    // Center-anchored 0.75 scale of a 100×50 box compensates by
    // (12.5, 6.25); the move offset (10, 20) adds on.
    assert!((nt.offset.0 - 22.5).abs() < 1e-4);
    assert!((nt.offset.1 - 26.25).abs() < 1e-4);
}

// === Ghost ===

fn fragment_at(x: f32, y: f32, w: f32, h: f32) -> CachedSceneFragment {
    CachedSceneFragment {
        raw_quads: vec![CachedRawQuad {
            z: 3.0,
            clip: None,
            clip_shapes: vec![],
            alpha_mask: None,
            filter: None,
            quad: Quad::default(),
            lowered: None,
            scroll_key: None,
        }],
        text: vec![],
        scroll_containers: vec![],
        position: (x, y),
        size: (w, h),
        context_hash: 0,
        interaction_hash: 0,
        generation: 0,
        inherited: Default::default(),
    }
}

#[test]
fn ghost_freezes_fragment_and_expires() {
    let fragment = fragment_at(40.0, 20.0, 100.0, 50.0);
    let mut ghost = Ghost::from_fragment(
        Cow::Borrowed("t"),
        &fragment,
        ViewTransition::fade(),
        Transition::SMOOTH,
        1.0,
    );

    assert_eq!(ghost.progress(), 1.0, "exit starts at the last live frame");
    assert_eq!(ghost.quads.len(), 1);
    assert_eq!(ghost.anchor_bounds.x, 40.0);
    assert_eq!(ghost.anchor_bounds.y, 20.0);
    assert_eq!(ghost.anchor_bounds.width, 100.0);
    assert_eq!(ghost.anchor_bounds.height, 50.0);
    assert!(ghost.is_alive());

    let mut ticks = 0;
    while ghost.tick(DT) {
        ticks += 1;
        assert!(ticks < 600, "exit spring did not settle in 10s");
    }
    assert!(ticks >= 1, "exit must owe at least one frame");
    assert!(!ghost.is_alive());
    assert!(ghost.progress() < GHOST_DROP_THRESHOLD);
}

#[test]
fn ghost_layer_transform_interpolates_away_state_about_anchor() {
    let fragment = fragment_at(40.0, 20.0, 100.0, 50.0);
    let mut ghost = Ghost::from_fragment(
        Cow::Borrowed("t"),
        &fragment,
        ViewTransition::scale_and_fade(0.5), // center-anchored by default
        Transition::SMOOTH,
        1.0,
    );

    // At progress 1.0 (last live frame) the transform is identity.
    let xform = ghost.layer_transform();
    assert_eq!(xform.opacity, 1.0);
    assert_eq!(xform.scale, [1.0, 1.0]);
    assert_eq!(xform.offset, [0.0, 0.0]);
    assert_eq!(xform.z_offset, 0.0);
    assert_eq!(
        xform.anchor,
        [90.0, 45.0],
        "anchor at the frozen box center"
    );

    // Mid-exit the transform tracks the interpolated away-state.
    ghost.spring.current = 0.5;
    let xform = ghost.layer_transform();
    assert!((xform.opacity - 0.5).abs() < 1e-6);
    assert!((xform.scale[0] - 0.75).abs() < 1e-6);
    assert!((xform.scale[1] - 0.75).abs() < 1e-6);
}

// === collect_presence_children ===

#[test]
fn collect_resolves_container_spec_overrides_and_stagger() {
    let container = View::new()
        .key("list")
        .animate_children(ChildAnimation::slide(Edge::Right, 24.0).stagger(0.1))
        .child(View::new().key("a"))
        .child(View::new()) // unkeyed — not presence-managed
        .child(View::new().key("__0/2")) // auto-key names a slot, not an identity
        .child(
            View::new()
                .key("b")
                .transition_in(ViewTransition::fade())
                .animate_layout(false),
        );

    let specs = collect_presence_children(&container);
    assert_eq!(specs.len(), 2);

    assert_eq!(specs[0].key, "a");
    assert_eq!(
        specs[0].enter_away,
        ViewTransition::slide(Edge::Right, 24.0)
    );
    assert_eq!(specs[0].enter_delay, 0.0);
    assert!(specs[0].layout);

    assert_eq!(specs[1].key, "b");
    assert_eq!(
        specs[1].enter_away,
        ViewTransition::fade(),
        "per-child override wins"
    );
    assert_eq!(
        specs[1].exit_away,
        ViewTransition::slide(Edge::Right, 24.0),
        "exit still resolved from the container"
    );
    assert!(!specs[1].layout, "per-child FLIP opt-out wins");
    assert!(
        (specs[1].enter_delay - 0.1).abs() < 1e-6,
        "stagger counts keyed children only"
    );
}

#[test]
fn collect_recurses_into_nested_containers() {
    let inner = View::new()
        .animate_children(ChildAnimation::new())
        .child(View::new().key("x"));
    let root = View::new().child(
        View::new()
            .animate_children(ChildAnimation::new())
            .child(View::new().key("y"))
            .child(inner),
    );

    let mut keys: Vec<_> = collect_presence_children(&root)
        .into_iter()
        .map(|s| s.key)
        .collect();
    keys.sort();
    assert_eq!(keys, ["x", "y"]);
}

#[test]
fn identity_enter_seeds_settled_ignoring_stagger_and_still_flips() {
    let mut spec = spec_with(ViewTransition::identity());
    spec.enter_delay = 0.25;
    spec.layout = true;

    let origin = Rect::new(10.0, 20.0, 80.0, 32.0);
    let mut state = PresenceState::seed(&spec, origin, None, MotionPreference::NoPreference);

    assert!(
        !state.is_animating(),
        "identity enter must start settled without spinning a no-op enter spring"
    );
    assert!(state.sample((80.0, 32.0)).is_identity());

    // Subsequent layout move must still trigger a FLIP spring.
    let moved = Rect::new(110.0, 20.0, 80.0, 32.0);
    state.reconcile(&spec, moved, moved, MotionPreference::NoPreference);
    assert!(state.is_animating(), "FLIP move must animate normally");
    let nt = state.sample((80.0, 32.0));
    assert!(
        (nt.offset.0 - (-100.0)).abs() < 1e-3,
        "FLIP offset should start at old - new (-100), got {}",
        nt.offset.0
    );
}
