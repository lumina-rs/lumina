//! Per-view presence (enter/exit) and layout (FLIP/reflow) animation.
//!
//! The controller that sits on top of the [`NodeTransform`](super::types::NodeTransform)
//! substrate. A container opts in with
//! [`View::animate_children`](crate::View::animate_children); the engine then
//! reconciles its keyed direct children across each rebuild into four states and
//! drives each toward identity with a spring:
//!
//! | State    | Detected when                          | Renders as                          |
//! |----------|----------------------------------------|-------------------------------------|
//! | enter    | key present now, absent before         | fades/slides/scales in from away    |
//! | exit     | key absent now, present before         | retained ghost animates out, drops  |
//! | move     | key present both, laid-out box moved   | renders at old spot, glides to new  |
//! | re-enter | key reappears while its ghost exits     | enter seeded from the ghost progress |
//!
//! State lives in two homes by lifetime: live enter/move springs + `prev_bounds`
//! in the shared [`InteractionContext`] (so they persist across the resolver's
//! per-frame overlay-tree rebuilds for free), and exit [`Ghost`]s — frozen
//! primitives with no key in the tree — on the [`ViewTree`] (so
//! `prune_animations` can't GC them mid-exit).

use std::borrow::Cow;
use std::collections::hash_map::Entry;

use glam::Vec2;

use crate::api::{MotionPreference, Transition, View, ViewTransition};
use crate::math::{Spring, Spring1D, anchored_scale_offset};

use super::interaction_state::InteractionContext;
use super::layer_transform::LayerTransform;
use super::scene_cache::{CachedRawQuad, CachedSceneFragment};
use super::types::{NodeTransform, PositionedText, Rect};
use super::view_tree::ViewTree;

/// Layout-space move below this (logical px, per axis) is not a FLIP.
const MOVE_EPSILON: f32 = 0.5;

/// A ghost is dropped once its exit spring falls below this progress.
const GHOST_DROP_THRESHOLD: f32 = 0.01;

/// A keyed presence child resolved against its container spec and own overrides.
///
/// Produced by [`collect_presence_children`] for both reconciliation (enter/move,
/// from the live tree) and exit capture (from the old tree, for the away-state).
pub(super) struct ResolvedChildSpec {
    /// Stable key (presence identity).
    pub key: Cow<'static, str>,
    /// Away-state to enter from.
    pub enter_away: ViewTransition,
    /// Away-state to exit to.
    pub exit_away: ViewTransition,
    /// Spring configuration for the enter/exit/move springs.
    pub spring: Transition,
    /// Whether this child participates in FLIP.
    pub layout: bool,
    /// Seconds this child's enter waits before starting (index × stagger).
    pub enter_delay: f32,
}

/// Walks a tree and resolves every keyed direct child of every
/// `animate_children` container into a [`ResolvedChildSpec`].
///
/// Only user-provided keys participate: an auto-key (`__`-prefixed, derived
/// from tree position) names a slot, not an identity — removing one sibling
/// would re-key the rest and misread the whole list as exits and enters.
pub(super) fn collect_presence_children(root: &View) -> Vec<ResolvedChildSpec> {
    let mut out = Vec::new();
    collect_recursive(root, &mut out);
    out
}

fn collect_recursive(view: &View, out: &mut Vec<ResolvedChildSpec>) {
    if let Some(spec) = view.child_animation() {
        let stagger = spec.stagger.max(0.0);
        let mut index = 0usize;
        for child in &view.children {
            if let Some(key) = child.get_key().filter(|k| !k.starts_with("__")) {
                out.push(ResolvedChildSpec {
                    key: Cow::Owned(key.to_owned()),
                    enter_away: child
                        .transition_in_override()
                        .cloned()
                        .unwrap_or_else(|| spec.enter.clone()),
                    exit_away: child
                        .transition_out_override()
                        .cloned()
                        .unwrap_or_else(|| spec.resolved_exit()),
                    spring: spec.spring,
                    layout: child.animate_layout_override().unwrap_or(spec.layout),
                    enter_delay: index as f32 * stagger,
                });
                index += 1;
            }
        }
    }
    for child in &view.children {
        collect_recursive(child, out);
    }
}

/// Collects every key present in a (possibly not-yet-built) view tree.
///
/// Exit capture runs before `build_layout_tree`, so it can't use `key_to_id`;
/// this reads the keys straight off the [`View`]s. Auto-keys aren't assigned
/// yet at that point, but presence ignores them anyway.
fn collect_view_keys<'a>(view: &'a View, out: &mut std::collections::HashSet<&'a str>) {
    if let Some(key) = view.get_key() {
        out.insert(key);
    }
    for child in &view.children {
        collect_view_keys(child, out);
    }
}

/// Live per-key presence state: the enter and move springs plus the previous
/// laid-out box for FLIP detection. Lives in [`InteractionContext::presence`].
#[derive(Debug, Clone)]
pub(crate) struct PresenceState {
    /// Enter progress: `0.0` = at the enter away-state, `1.0` = identity.
    enter: Spring1D,
    /// Away-state the enter spring interpolates from.
    enter_away: ViewTransition,
    /// FLIP/move offset spring: `current` is the residual (old − new) px that
    /// springs to `(0, 0)`. Move adds only a translation — no scale or fade.
    mv: Spring,
    /// Previous frame's laid-out box (layout space) for move detection.
    prev_bounds: Rect,
    /// Whether this child FLIPs (container spec ∧ not reduced-motion).
    layout: bool,
    /// Seconds left before the enter spring starts (stagger); the child holds
    /// at the away-state until this reaches zero.
    delay: f32,
}

impl PresenceState {
    /// Seeds a freshly-tracked key: an enter (from the away-state) or, when a
    /// ghost for this key is still exiting, a re-enter from that ghost's
    /// progress so it reverses seamlessly. Under reduced motion it seeds at
    /// identity (appears in place). The stagger delay applies only to fresh
    /// enters — a re-enter resumes immediately, and reduced motion skips it.
    fn seed(
        spec: &ResolvedChildSpec,
        bounds: Rect,
        ghost_progress: Option<f32>,
        motion: MotionPreference,
    ) -> Self {
        let reduce = motion.prefers_reduced();
        let start = if reduce {
            1.0
        } else {
            ghost_progress.unwrap_or(0.0)
        };
        let mut enter = Spring1D::new(start).configure(spec.spring.stiffness, spec.spring.damping);
        enter.set_target(1.0);
        let mv = Spring::new(Vec2::ZERO).configure(spec.spring.stiffness, spec.spring.damping);
        let delay = if reduce || ghost_progress.is_some() {
            0.0
        } else {
            spec.enter_delay
        };
        Self {
            enter,
            enter_away: spec.enter_away.clone(),
            mv,
            prev_bounds: bounds,
            layout: spec.layout && !reduce,
            delay,
        }
    }

    /// Reconciles an already-tracked key: keep entering toward identity (in case
    /// a re-enter cancelled an exit), refresh the away-state, and detect a FLIP
    /// move from the new laid-out bounds.
    fn reconcile(&mut self, spec: &ResolvedChildSpec, bounds: Rect, motion: MotionPreference) {
        self.enter.set_target(1.0);
        self.enter_away = spec.enter_away.clone();
        self.layout = spec.layout && !motion.prefers_reduced();

        if self.layout {
            let dx = self.prev_bounds.x - bounds.x;
            let dy = self.prev_bounds.y - bounds.y;
            if dx.abs() > MOVE_EPSILON || dy.abs() > MOVE_EPSILON {
                // Accumulate the new layout delta onto any in-flight offset so a
                // second move mid-glide keeps the rendered position continuous:
                // rendered = laid_out(new) + mv, and we want it unchanged across
                // the old→new layout jump, i.e. mv += (old − new).
                self.mv.current += Vec2::new(dx, dy);
                self.mv.set_target(Vec2::ZERO);
            }
        }
        self.prev_bounds = bounds;
    }

    /// Advances both springs. Returns true while either is animating (or the
    /// enter is still stagger-delayed). A delay expiring mid-frame forwards the
    /// leftover dt to the enter spring, so stagger stays framerate-independent.
    fn tick(&mut self, dt: f32) -> bool {
        let move_anim = self.mv.update(dt);
        if self.delay > 0.0 {
            let leftover = dt - self.delay;
            self.delay = (self.delay - dt).max(0.0);
            if leftover <= 0.0 {
                return true; // holding at the away-state until its turn
            }
            return self.enter.update(leftover) || move_anim;
        }
        self.enter.update(dt) || move_anim
    }

    /// Samples the combined enter + move springs into a [`NodeTransform`].
    ///
    /// `size` is the node's current laid-out box, used to convert the enter
    /// away-state's anchored scale into the substrate's origin scale + offset.
    fn sample(&self, size: (f32, f32)) -> NodeTransform {
        let (opacity, scale, eox, eoy) = self.enter_away.interpolate(self.enter.position());
        let (cx, cy) = anchored_scale_offset(scale, self.enter_away.scale_anchor, size);
        let mv = self.mv.position();
        NodeTransform {
            offset: (eox + cx + mv.x, eoy + cy + mv.y),
            scale,
            opacity,
        }
    }

    /// Whether either spring still owes frames (a stagger-delayed enter does).
    pub(crate) fn is_animating(&self) -> bool {
        self.delay > 0.0 || self.enter.is_animating() || self.mv.is_animating()
    }
}

/// A retained, frozen subtree animating out after its key left the tree.
///
/// Holds the primitives from the exiting view's last live frame (taken from the
/// scene-fragment cache) plus the exit spring (`1.0` → `0.0`). Lives on the
/// [`ViewTree`] because it has no key in the tree; rendered by the ghost pass
/// and dropped once settled or once its key re-enters.
pub(crate) struct Ghost {
    /// The exiting view's stable key — matched against re-entries.
    pub(crate) key: Cow<'static, str>,
    /// Frozen quads from the last live frame.
    pub(crate) quads: Vec<CachedRawQuad>,
    /// Frozen text from the last live frame.
    pub(crate) text: Vec<PositionedText>,
    /// The last laid-out box (slide basis + scale anchor for the exit transform).
    pub(crate) anchor_bounds: Rect,
    /// Resolved exit away-state the spring interpolates toward.
    pub(crate) away: ViewTransition,
    /// Exit progress: `1.0` = identity (last live frame), `0.0` = fully away.
    spring: Spring1D,
    /// The view's `NodeTransform` opacity at the moment of removal.
    ///
    /// Scene fragments under a fading key store **full-alpha** content (the
    /// fade is lifted out for group-opacity compositing), so a view removed
    /// mid-fade would otherwise ghost at full opacity — a visible pop. The
    /// exit blend starts from here instead.
    captured_opacity: f32,
}

impl Ghost {
    /// Freezes a scene-cache fragment into a ghost with an exit spring `1 → 0`.
    ///
    /// `captured_opacity` is the view's `NodeTransform` opacity at removal
    /// (`1.0` when it had none) — see [`Ghost::captured_opacity`].
    pub(super) fn from_fragment(
        key: Cow<'static, str>,
        fragment: &CachedSceneFragment,
        away: ViewTransition,
        spring: Transition,
        captured_opacity: f32,
    ) -> Self {
        let mut s = Spring1D::new(1.0).configure(spring.stiffness, spring.damping);
        s.set_target(0.0);
        Self {
            key,
            quads: fragment.raw_quads.clone(),
            text: fragment.text.clone(),
            anchor_bounds: Rect::new(
                fragment.position.0,
                fragment.position.1,
                fragment.size.0,
                fragment.size.1,
            ),
            away,
            spring: s,
            captured_opacity: captured_opacity.clamp(0.0, 1.0),
        }
    }

    /// Realizes the ghost's current exit state as a [`LayerTransform`] over its
    /// frozen primitives: the away-state interpolated at the spring's progress,
    /// scaling about the anchor point of the last laid-out box, dimmed by the
    /// opacity the view had when it was removed. `z_offset` is zero — the
    /// frozen primitives keep the z they had alive, so the ghost composites in
    /// the band it lived in.
    pub(super) fn layer_transform(&self) -> LayerTransform {
        let (opacity, scale, offset_x, offset_y) = self.away.interpolate(self.progress());
        LayerTransform {
            scale,
            anchor: [
                self.anchor_bounds.x + self.anchor_bounds.width * self.away.scale_anchor[0],
                self.anchor_bounds.y + self.anchor_bounds.height * self.away.scale_anchor[1],
            ],
            offset: [offset_x, offset_y],
            opacity: opacity * self.captured_opacity,
            z_offset: 0.0,
        }
    }

    /// Advances the exit spring. Returns true while the ghost is still alive.
    pub(crate) fn tick(&mut self, dt: f32) -> bool {
        self.spring.update(dt);
        self.is_alive()
    }

    /// Current exit progress (`1.0` = last live frame, `0.0` = fully away).
    pub(crate) fn progress(&self) -> f32 {
        self.spring.position()
    }

    /// Whether the ghost still owes frames (progress above the drop threshold).
    pub(crate) fn is_alive(&self) -> bool {
        self.spring.position() >= GHOST_DROP_THRESHOLD
    }
}

impl InteractionContext {
    /// Detects enter / move (and re-enter) for every presence-managed child and
    /// seeds or refreshes its spring. Call once per frame **after layout**.
    ///
    /// Exit detection + ghost capture happen earlier, during the tree rebuild
    /// (see [`ViewTree::set_root`]); this reads the live, laid-out tree to seed
    /// new keys and detect FLIP moves of surviving keys.
    pub fn reconcile_presence(&mut self, tree: &ViewTree, motion: MotionPreference) {
        for spec in collect_presence_children(tree.root()) {
            let Some(id) = tree.find_view_by_key(&spec.key) else {
                continue;
            };
            let Some(bounds) = tree.get_bounds(id) else {
                continue;
            };
            let ghost_progress = tree.presence_ghost_progress(&spec.key);
            match self.presence.entry(spec.key.clone()) {
                // A live ghost for an occupied key means the key re-entered
                // mid-exit (the exit-aware prune keeps the stale, settled
                // entry alive): restart the enter from the ghost's progress
                // so the view reverses from wherever its exit had reached.
                Entry::Occupied(mut e) => match ghost_progress {
                    Some(progress) => {
                        *e.get_mut() = PresenceState::seed(&spec, bounds, Some(progress), motion);
                    }
                    None => e.get_mut().reconcile(&spec, bounds, motion),
                },
                Entry::Vacant(e) => {
                    e.insert(PresenceState::seed(&spec, bounds, ghost_progress, motion));
                }
            }
        }
    }

    /// Advances live presence springs and writes each managed child's
    /// [`NodeTransform`]. Returns true while any live spring animates.
    ///
    /// Writing through the keyed setters invalidates the animating subtree's
    /// scene-cache fragment each frame, so a pure in-place fade (whose position
    /// never changes, and so would otherwise replay stale alpha) regenerates —
    /// the "animating content isn't cached" rule, applied to presence.
    pub fn update_presence(&mut self, tree: &mut ViewTree, dt: f32) -> bool {
        let mut animating = false;
        // Collect keys first to avoid holding a borrow of `self.presence` across
        // the `&mut tree` writes below.
        let keys: Vec<Cow<'static, str>> = self.presence.keys().cloned().collect();
        for key in keys {
            let Some(id) = tree.find_view_by_key(&key) else {
                continue;
            };
            let size = tree
                .get_bounds(id)
                .map(|b| (b.width, b.height))
                .unwrap_or((0.0, 0.0));
            let Some(state) = self.presence.get_mut(&key) else {
                continue;
            };
            if state.tick(dt) {
                animating = true;
            }
            let nt = state.sample(size);
            if nt.is_identity() {
                tree.clear_node_transform_by_key(&key);
            } else {
                tree.set_node_transform_by_key(&key, nt);
            }
        }
        animating
    }

    /// Whether any live presence spring still owes frames.
    pub fn has_animating_presence(&self) -> bool {
        self.presence.values().any(PresenceState::is_animating)
    }
}

impl ViewTree {
    /// Captures exit ghosts for presence-managed children that vanish in the
    /// rebuild from `old_root` to the incoming root (already swapped into
    /// `self.root`, not yet laid out).
    ///
    /// Must run **before** `build_layout_tree`: its cache cleanup evicts the
    /// removed keys' fragments — the very primitives the ghosts freeze. Exits
    /// are therefore detected against the new root [`View`]'s own keys, not
    /// `key_to_id` (which is stale at this point). A key that was a presence
    /// child of `old_root` but is absent from the new root is exiting: its
    /// last-frame primitives are frozen from the scene-fragment cache into a
    /// [`Ghost`]. A key whose fragment was never cached snaps (no ghost) —
    /// logged, never a silent freeze.
    ///
    /// `old_transforms` is the outgoing tree's per-key [`NodeTransform`]s
    /// (already saved by `set_root` for the by-key restore): a view removed
    /// mid-fade seeds its ghost from the opacity it actually had, since scene
    /// fragments under a fading key store full-alpha content.
    pub(super) fn capture_presence_exits(
        &mut self,
        old_root: &View,
        old_transforms: &[(Cow<'static, str>, NodeTransform)],
    ) {
        let candidates = collect_presence_children(old_root);
        if candidates.is_empty() {
            return;
        }
        let mut new_keys = std::collections::HashSet::new();
        collect_view_keys(&self.root, &mut new_keys);
        let exits: Vec<ResolvedChildSpec> = candidates
            .into_iter()
            .filter(|spec| !new_keys.contains(spec.key.as_ref()))
            .collect();
        for spec in exits {
            if self.presence_ghosts.iter().any(|g| g.key == spec.key) {
                continue; // already animating out from an earlier rebuild
            }
            match self.scene_cache_fragment(&spec.key) {
                Some(fragment) => {
                    let captured_opacity = old_transforms
                        .iter()
                        .find(|(key, _)| *key == spec.key)
                        .map(|(_, nt)| nt.opacity)
                        .unwrap_or(1.0);
                    let ghost = Ghost::from_fragment(
                        spec.key.clone(),
                        fragment,
                        spec.exit_away,
                        spec.spring,
                        captured_opacity,
                    );
                    self.presence_ghosts.push(ghost);
                }
                None => {
                    tracing::debug!(
                        "presence: no cached fragment for exiting key {:?}; snapping (no exit animation)",
                        spec.key
                    );
                }
            }
        }
    }

    /// Advances every exit ghost and drops those that settled or whose key
    /// re-entered the tree (now a live view). Returns true while any ghost lives.
    ///
    /// Call after [`reconcile_presence`](InteractionContext::reconcile_presence)
    /// each frame: the re-enter seed reads a returning key's ghost progress, so
    /// the ghost must still be alive when reconciliation runs.
    pub fn update_presence_ghosts(&mut self, dt: f32) -> bool {
        // A re-entered key is live again; its ghost is redundant. Reconcile has
        // already seeded that key's enter spring from the ghost's progress.
        let key_to_id = &self.key_to_id;
        self.presence_ghosts
            .retain(|g| !key_to_id.contains_key(&g.key));

        let mut alive = false;
        for ghost in &mut self.presence_ghosts {
            if ghost.tick(dt) {
                alive = true;
            }
        }
        self.presence_ghosts.retain(Ghost::is_alive);
        alive
    }

    /// Whether any presence animation is in flight — a live spring or a ghost.
    /// Joins the redraw decision alongside `has_continuous_animations`.
    pub fn has_active_presence(&self, state: &InteractionContext) -> bool {
        !self.presence_ghosts.is_empty() || state.has_animating_presence()
    }

    /// The exit progress of a live ghost for `key`, if one exists (the re-enter
    /// signal that lets a returning key resume from where its exit was).
    pub(super) fn presence_ghost_progress(&self, key: &str) -> Option<f32> {
        self.presence_ghosts
            .iter()
            .find(|g| g.key == key)
            .map(Ghost::progress)
    }

    /// Whether a live exit ghost exists for `key` (keeps the exit-aware prune
    /// from GC'ing the key's state while it animates out).
    pub(super) fn has_presence_ghost(&self, key: &str) -> bool {
        self.presence_ghosts.iter().any(|g| g.key == key)
    }
}

#[cfg(test)]
mod tests {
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
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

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
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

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
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

        state.reconcile(
            &spec,
            Rect::new(0.0, 60.0, 50.0, 50.0),
            MotionPreference::NoPreference,
        );
        assert_eq!(state.mv.position(), Vec2::new(0.0, 40.0));

        // A second layout shift mid-glide adds on, keeping the rendered
        // position continuous across the jump.
        state.reconcile(
            &spec,
            Rect::new(0.0, 30.0, 50.0, 50.0),
            MotionPreference::NoPreference,
        );
        assert_eq!(state.mv.position(), Vec2::new(0.0, 70.0));
    }

    #[test]
    fn reconcile_ignores_sub_epsilon_layout_jitter() {
        let spec = spec_with(ViewTransition::fade());
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

        state.reconcile(
            &spec,
            Rect::new(0.3, 100.2, 50.0, 50.0),
            MotionPreference::NoPreference,
        );
        assert_eq!(state.mv.position(), Vec2::ZERO);
    }

    #[test]
    fn reconcile_without_layout_never_moves() {
        let mut spec = spec_with(ViewTransition::fade());
        spec.layout = false;
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);

        state.reconcile(
            &spec,
            Rect::new(0.0, 0.0, 50.0, 50.0),
            MotionPreference::NoPreference,
        );
        assert_eq!(state.mv.position(), Vec2::ZERO);
    }

    #[test]
    fn sample_composes_enter_move_and_anchored_scale() {
        let spec = spec_with(ViewTransition::scale_and_fade(0.5));
        let mut state =
            PresenceState::seed(&spec, item_bounds(), None, MotionPreference::NoPreference);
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
                quad: Quad::default(),
                scroll_key: None,
            }],
            text: vec![],
            scroll_containers: vec![],
            position: (x, y),
            size: (w, h),
            context_hash: 0,
            interaction_hash: 0,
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
        assert_eq!(xform.scale, 1.0);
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
        assert!((xform.scale - 0.75).abs() < 1e-6);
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
}
