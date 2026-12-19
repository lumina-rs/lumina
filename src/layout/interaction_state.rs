//! Ephemeral interaction state that persists across ViewTree rebuilds.
//!
//! This module provides [`InteractionContext`], which tracks hover, focus,
//! pressed, selected, disabled states and animations using stable string keys
//! instead of `ViewId`s. This allows state to persist when the ViewTree is
//! rebuilt in a declarative/reactive pattern.
//!
//! # Usage Pattern
//!
//! ```ignore
//! use lumina::layout::{InteractionContext, ViewTree};
//!
//! struct App {
//!     tree: ViewTree,
//!     state: InteractionContext,  // Persists across rebuilds
//! }
//!
//! impl App {
//!     fn rebuild(&mut self) {
//!         // Rebuild tree - state persists automatically via stable keys
//!         self.tree = ViewTree::new(build_ui()).unwrap();
//!         self.tree.compute_layout(800.0, 600.0).unwrap();
//!         // self.state is still valid!
//!     }
//!
//!     fn on_pointer_move(&mut self, x: f32, y: f32) {
//!         if let Some(key) = self.tree.interactive_key_at(x, y) {
//!             self.state.set_hovered(Some(key));
//!         } else {
//!             self.state.set_hovered(None);
//!         }
//!     }
//! }
//! ```
//!
//! # Migration from ViewTree Internal State
//!
//! This is designed as a non-breaking addition. ViewTree retains its internal
//! state for backward compatibility. New code can opt into external state
//! management for better separation of concerns.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::api::{InteractionState, Transition, ViewId};
use crate::ripple::{RevealState, ViewRipples};

use super::animation::ViewAnimationState;
use super::interaction_group::GroupFollower;
use super::presence::PresenceState;
use super::style_transition::BaseStyleTransition;
use super::timer::{TimerHandle, TimerManager};
use super::view_tree::ViewTree;
use super::view_tree_hit_test::for_each_view_with_group;
use crate::api::VisualStyleSnapshot;

/// Ephemeral interaction state, keyed by stable strings.
///
/// This struct tracks all interaction state that should persist across
/// ViewTree rebuilds. Unlike ViewTree's internal state (keyed by `ViewId`),
/// this uses stable string keys that don't change when the tree is rebuilt.
///
/// # State Categories
///
/// - **Hover**: Which view the pointer is over
/// - **Focus**: Which view has keyboard focus
/// - **Pressed**: Views with pointer currently down
/// - **Selected**: Views in selected state (e.g., list items)
/// - **Disabled**: Views that are non-interactive
/// - **Animations**: Spring-based animation progress for interactive styles
#[derive(Debug, Clone)]
pub struct InteractionContext {
    /// The hovered views (by stable key): every interactive view the pointer
    /// is inside, deepest first. Hovering a button inside a list row hovers
    /// both, as `:hover` does along the DOM's chain.
    hovered: Vec<Cow<'static, str>>,

    /// Currently focused view (by stable key).
    focused: Option<Cow<'static, str>>,

    /// True if focus came from keyboard navigation (show focus ring).
    focus_visible: bool,

    /// Open, focus-reachable overlay keys in open order, paired with the focus
    /// key to restore when each overlay closes while focus sits inside it.
    pub(super) overlay_focus_return: Vec<(String, Option<Cow<'static, str>>)>,

    /// Set by a press on the focused editable view, taken by the next
    /// platform output: the soft keyboard is to be shown again.
    ime_summon: std::cell::Cell<bool>,

    /// Views in pressed state (by stable key).
    pressed: HashSet<Cow<'static, str>>,

    /// Views in selected state (by stable key).
    selected: HashSet<Cow<'static, str>>,

    /// Views in disabled state (by stable key).
    disabled: HashSet<Cow<'static, str>>,

    /// Animation states for views with interactive styles (by stable key).
    animations: HashMap<Cow<'static, str>, ViewAnimationState>,

    /// Cross-rebuild base-style transitions for views opted in via
    /// [`View::animate_style_changes`](crate::View::animate_style_changes)
    /// (by stable key).
    style_transitions: HashMap<Cow<'static, str>, BaseStyleTransition>,

    /// Views that take some of their states from an interaction group (by
    /// stable key).
    pub(super) group_followers: HashMap<Cow<'static, str>, GroupFollower>,

    /// Presence (enter/move) springs for children of `animate_children`
    /// containers (by stable key). Exit ghosts live on the [`ViewTree`].
    pub(super) presence: HashMap<Cow<'static, str>, PresenceState>,

    /// Active ripple instances per view (by stable key).
    ripples: HashMap<Cow<'static, str>, ViewRipples>,

    /// Reveal highlight state per view (by stable key).
    reveals: HashMap<Cow<'static, str>, RevealState>,

    /// Timer manager for deferred callbacks (hover delays, auto-dismiss, etc.).
    timers: TimerManager,

    /// View currently under a valid drag hover (by stable key).
    /// Set when a drag operation is active and the cursor is over a valid drop target.
    drag_over: Option<Cow<'static, str>>,

    /// Cursor override during drag operations.
    /// When set, this takes precedence over the view's cursor style.
    cursor_override: Option<crate::api::CursorStyle>,

    /// Animated value targets for views with value-based animations.
    /// Keyed by stable view key. Values are arbitrary f32 (typically 0.0–1.0).
    values: HashMap<Cow<'static, str>, f32>,

    /// Scroll-timeline progress per driven view (by stable key), 0..1,
    /// written by [`drive_scroll_timelines`](Self::drive_scroll_timelines)
    /// each frame and read back by
    /// [`ViewTree::compute_effective_style`](super::ViewTree) when the view
    /// carries scroll keyframes.
    scroll_progress: HashMap<Cow<'static, str>, f32>,

    /// Current frame time in seconds, set before quad generation.
    /// Used by [`ContinuousAnimation`](crate::api::view::ContinuousAnimation) evaluation.
    time: f64,

    /// True if any style-affecting state (hover, focus, pressed, selected,
    /// disabled, drag-over, animated values) actually changed since the last
    /// [`clear_state_changed`](Self::clear_state_changed).
    ///
    /// Spring-based transitions are observable through
    /// [`is_animating`](Self::is_animating) while in motion, but an
    /// instant transition snaps inside a single tick and is never observed
    /// animating — this edge flag is what lets the renderer re-render cached
    /// scroll content on the frame the state flipped. Setters only raise it on
    /// a real change, so the per-pointer-move `set_hovered` with an unchanged
    /// key does not invalidate caches.
    state_changed: bool,

    /// Keys whose style-affecting state flipped since the last
    /// [`clear_state_changed`](Self::clear_state_changed). Enables per-subtree
    /// content-layer quiescence so interaction flips in one panel do not
    /// invalidate cached scroll containers in untouched panels.
    changed_keys: HashSet<Cow<'static, str>>,

    /// True when a bulk reset (such as [`clear`](Self::clear)) changed state
    /// without a bounded per-key set, requiring a global content-layer bypass.
    global_state_changed: bool,

    /// Unique monotonic epoch minted on [`new`](Self::new) and bumped on
    /// [`clear`](Self::clear) so `ViewTree` layout-frame sync caches can skip
    /// redundant full-tree walks while remaining sound across contexts and resets.
    pub(super) instance_epoch: u64,
}

fn next_interaction_epoch() -> u64 {
    static NEXT_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl Default for InteractionContext {
    fn default() -> Self {
        Self::new()
    }
}

impl InteractionContext {
    // =========================================================================
    // Construction
    // =========================================================================

    /// Creates a new empty interaction context.
    #[must_use]
    pub fn new() -> Self {
        Self {
            hovered: Vec::new(),
            focused: None,
            focus_visible: false,
            overlay_focus_return: Vec::new(),
            ime_summon: std::cell::Cell::new(false),
            pressed: HashSet::new(),
            selected: HashSet::new(),
            disabled: HashSet::new(),
            animations: HashMap::new(),
            style_transitions: HashMap::new(),
            group_followers: HashMap::new(),
            presence: HashMap::new(),
            ripples: HashMap::new(),
            reveals: HashMap::new(),
            timers: TimerManager::new(),
            drag_over: None,
            cursor_override: None,
            values: HashMap::new(),
            scroll_progress: HashMap::new(),
            time: 0.0,
            state_changed: false,
            changed_keys: HashSet::new(),
            global_state_changed: false,
            instance_epoch: next_interaction_epoch(),
        }
    }

    /// Clears all state, returning to initial empty state.
    pub fn clear(&mut self) {
        self.hovered.clear();
        self.focused = None;
        self.focus_visible = false;
        self.overlay_focus_return.clear();
        self.pressed.clear();
        self.selected.clear();
        self.disabled.clear();
        self.animations.clear();
        self.style_transitions.clear();
        self.group_followers.clear();
        self.presence.clear();
        self.ripples.clear();
        self.reveals.clear();
        self.timers.clear();
        self.drag_over = None;
        self.cursor_override = None;
        self.scroll_progress.clear();
        self.state_changed = true;
        self.global_state_changed = true;
        self.changed_keys.clear();
        self.instance_epoch = next_interaction_epoch();
    }

    // =========================================================================
    // Hover State
    // =========================================================================

    /// Hovers exactly one view by stable key, or nothing.
    ///
    /// Pass `None` to clear hover state. Pointer dispatch hovers a whole path
    /// through [`set_hover_path`](Self::set_hover_path).
    pub fn set_hovered(&mut self, key: Option<impl Into<Cow<'static, str>>>) {
        self.set_hover_path(key.map(Into::into));
    }

    /// Sets the hovered views, deepest first.
    pub fn set_hover_path(&mut self, path: impl IntoIterator<Item = Cow<'static, str>>) {
        let path: Vec<_> = path.into_iter().collect();
        if self.hovered != path {
            for k in &self.hovered {
                if !path.iter().any(|p| p == k) {
                    self.changed_keys.insert(k.clone());
                }
            }
            for k in &path {
                if !self.hovered.iter().any(|h| h == k) {
                    self.changed_keys.insert(k.clone());
                }
            }
            self.hovered = path;
            self.state_changed = true;
        }
    }

    /// The hovered views' keys, deepest first.
    #[must_use]
    pub fn hover_path(&self) -> &[Cow<'static, str>] {
        &self.hovered
    }

    /// Returns the stable key of the deepest hovered view, if any.
    #[must_use]
    pub fn hovered(&self) -> Option<&str> {
        self.hovered.first().map(|key| key.as_ref())
    }

    /// Checks if a view is hovered: the pointer is inside it, whether or not a
    /// hovered view sits deeper.
    #[must_use]
    pub fn is_hovered(&self, key: &str) -> bool {
        self.hovered.iter().any(|hovered| hovered == key)
    }

    /// Resolves the deepest hovered key to a `ViewId` in the given tree.
    ///
    /// Returns `None` if no view is hovered or the key doesn't exist in the tree.
    #[must_use]
    pub fn resolve_hovered(&self, tree: &ViewTree) -> Option<ViewId> {
        self.hovered().and_then(|key| tree.find_view_by_key(key))
    }

    // =========================================================================
    // Focus State
    // =========================================================================

    /// Sets the currently focused view by stable key.
    ///
    /// Pass `None` to clear focus.
    pub fn set_focused(&mut self, key: Option<impl Into<Cow<'static, str>>>) {
        let key = key.map(Into::into);
        if self.focused != key {
            if let Some(prev) = self.focused.as_ref() {
                self.changed_keys.insert(prev.clone());
            }
            if let Some(next) = key.as_ref() {
                self.changed_keys.insert(next.clone());
            }
            self.focused = key;
            self.state_changed = true;
        }
    }

    /// Asks the platform to show the soft keyboard for the focused editable
    /// view again, as a press on it does; read once by
    /// [`PlatformOutput::ime_summon`](crate::api::PlatformOutput::ime_summon).
    pub fn request_ime_summon(&self) {
        self.ime_summon.set(true);
    }

    /// Takes a pending keyboard summon, leaving none.
    pub fn take_ime_summon(&self) -> bool {
        self.ime_summon.take()
    }

    /// Returns the stable key of the currently focused view, if any.
    #[must_use]
    pub fn focused(&self) -> Option<&str> {
        self.focused.as_deref()
    }

    /// Checks if a view currently has focus.
    #[must_use]
    pub fn is_focused(&self, key: &str) -> bool {
        self.focused.as_deref() == Some(key)
    }

    /// Resolves the focused key to a `ViewId` in the given tree.
    #[must_use]
    pub fn resolve_focused(&self, tree: &ViewTree) -> Option<ViewId> {
        self.focused
            .as_ref()
            .and_then(|key| tree.find_view_by_key(key))
    }

    /// Returns whether focus is visible (from keyboard navigation).
    #[must_use]
    pub fn is_focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// Sets whether focus is visible.
    pub fn set_focus_visible(&mut self, visible: bool) {
        if self.focus_visible != visible {
            self.focus_visible = visible;
            self.state_changed = true;
            if let Some(focused) = self.focused.as_ref() {
                self.changed_keys.insert(focused.clone());
            }
        }
    }

    // =========================================================================
    // Pressed State
    // =========================================================================

    /// Sets whether a view is in pressed state.
    pub fn set_pressed(&mut self, key: impl Into<Cow<'static, str>>, pressed: bool) {
        let key = key.into();
        let changed = if pressed {
            self.pressed.insert(key.clone())
        } else {
            self.pressed.remove(&key)
        };
        if changed {
            self.state_changed = true;
            self.changed_keys.insert(key);
        }
    }

    /// Checks if a view is in pressed state.
    #[must_use]
    pub fn is_pressed(&self, key: &str) -> bool {
        self.pressed.contains(key)
    }

    /// Clears all pressed states.
    pub fn clear_pressed(&mut self) {
        if !self.pressed.is_empty() {
            self.state_changed = true;
            self.changed_keys.extend(self.pressed.drain());
        }
    }

    /// Returns an iterator over all pressed view keys.
    pub fn pressed_keys(&self) -> impl Iterator<Item = &str> {
        self.pressed.iter().map(AsRef::as_ref)
    }

    /// Resolves all pressed keys to `ViewId`s in the given tree.
    pub fn resolve_pressed<'a>(&'a self, tree: &'a ViewTree) -> impl Iterator<Item = ViewId> + 'a {
        self.pressed
            .iter()
            .filter_map(|key| tree.find_view_by_key(key))
    }

    // =========================================================================
    // Drag Over State
    // =========================================================================

    /// Sets the view currently under a valid drag hover.
    ///
    /// Called by the drag system when the cursor enters/leaves a valid drop target
    /// during an active drag operation. Pass `None` to clear.
    pub fn set_drag_over(&mut self, key: Option<impl Into<Cow<'static, str>>>) {
        let key = key.map(Into::into);
        if self.drag_over != key {
            if let Some(prev) = self.drag_over.as_ref() {
                self.changed_keys.insert(prev.clone());
            }
            if let Some(next) = key.as_ref() {
                self.changed_keys.insert(next.clone());
            }
            self.drag_over = key;
            self.state_changed = true;
        }
    }

    /// Returns the stable key of the view under drag hover, if any.
    #[must_use]
    pub fn drag_over(&self) -> Option<&str> {
        self.drag_over.as_deref()
    }

    /// Checks if a view is currently under drag hover.
    #[must_use]
    pub fn is_drag_over(&self, key: &str) -> bool {
        self.drag_over.as_deref() == Some(key)
    }

    // =========================================================================
    // Cursor Override
    // =========================================================================

    /// Sets a cursor override that takes precedence over the hovered view's cursor.
    ///
    /// Used during drag operations to show `Grabbing`, `NoDrop`, `Copy`, etc.
    /// Pass `None` to clear the override and restore normal cursor behavior.
    pub fn set_cursor(&mut self, cursor: crate::api::CursorStyle) {
        self.cursor_override = Some(cursor);
    }

    /// Clears any cursor override.
    pub fn clear_cursor_override(&mut self) {
        self.cursor_override = None;
    }

    /// Returns the cursor override, if any.
    #[must_use]
    pub fn cursor_override(&self) -> Option<crate::api::CursorStyle> {
        self.cursor_override
    }

    // =========================================================================
    // Frame Time
    // =========================================================================

    /// Sets the current frame time in seconds.
    ///
    /// Called by the renderer before quad generation so that
    /// [`ContinuousAnimation`](crate::api::view::ContinuousAnimation)
    /// can evaluate time-dependent transforms.
    #[inline]
    pub fn set_time(&mut self, time: f64) {
        self.time = time;
    }

    /// Returns the current frame time in seconds.
    #[inline]
    pub fn time(&self) -> f64 {
        self.time
    }

    // =========================================================================
    // Animated Value
    // =========================================================================

    /// Sets an animated value target for a view.
    ///
    /// The value spring will smoothly animate toward `target` using the
    /// transition configured via `View::value_transition()`. Used for
    /// continuous-range widgets like progress bars.
    ///
    /// Typically called from a `register_post_build` callback to sync
    /// a signal value with the animation system each frame.
    pub fn set_value(&mut self, key: impl Into<Cow<'static, str>>, target: f32) {
        let key = key.into();
        let previous = self.values.insert(key.clone(), target);
        // Called every frame by post-build sync callbacks, so only a real
        // target change may count as a state change.
        if previous != Some(target) {
            self.state_changed = true;
            self.changed_keys.insert(key);
        }
    }

    // =========================================================================
    // Scroll Progress
    // =========================================================================

    /// Records a view's scroll-timeline progress. Returns true when it
    /// changed; a change also marks the frame's state as changed, so cached
    /// scroll content re-renders on the frame a driven view moves.
    pub fn set_scroll_progress(&mut self, key: &str, progress: f32) -> bool {
        match self.scroll_progress.get_mut(key) {
            Some(current) if *current == progress => false,
            Some(current) => {
                *current = progress;
                self.state_changed = true;
                self.changed_keys.insert(Cow::Owned(key.to_owned()));
                true
            }
            None => {
                self.scroll_progress
                    .insert(Cow::Owned(key.to_owned()), progress);
                self.state_changed = true;
                self.changed_keys.insert(Cow::Owned(key.to_owned()));
                true
            }
        }
    }

    /// Forgets a view's scroll-timeline progress, returning true if there
    /// was one. Its keyframes stop applying: a timeline whose container is
    /// gone renders the built style, as an inactive CSS timeline does.
    pub fn clear_scroll_progress(&mut self, key: &str) -> bool {
        let removed = self.scroll_progress.remove(key).is_some();
        if removed {
            self.state_changed = true;
            self.changed_keys.insert(Cow::Owned(key.to_owned()));
        }
        removed
    }

    /// The scroll-timeline progress last evaluated for `key`, 0..1. `None`
    /// for a view without a timeline or whose timeline found no scroll
    /// container.
    #[must_use]
    pub fn scroll_progress(&self, key: &str) -> Option<f32> {
        self.scroll_progress.get(key).copied()
    }

    // =========================================================================
    // Selected State
    // =========================================================================

    /// Sets whether a view is in selected state.
    pub fn set_selected(&mut self, key: impl Into<Cow<'static, str>>, selected: bool) {
        let key = key.into();
        let changed = if selected {
            self.selected.insert(key.clone())
        } else {
            self.selected.remove(&key)
        };
        if changed {
            self.state_changed = true;
            self.changed_keys.insert(key);
        }
    }

    /// Checks if a view is in selected state.
    #[must_use]
    pub fn is_selected(&self, key: &str) -> bool {
        self.selected.contains(key)
    }

    /// Toggles a view's selected state.
    pub fn toggle_selected(&mut self, key: impl Into<Cow<'static, str>>) {
        let key = key.into();
        if self.selected.contains(&key) {
            self.selected.remove(&key);
        } else {
            self.selected.insert(key.clone());
        }
        self.state_changed = true;
        self.changed_keys.insert(key);
    }

    /// Clears all selected states.
    pub fn clear_selected(&mut self) {
        if !self.selected.is_empty() {
            self.state_changed = true;
            self.changed_keys.extend(self.selected.drain());
        }
    }

    /// Returns an iterator over all selected view keys.
    pub fn selected_keys(&self) -> impl Iterator<Item = &str> {
        self.selected.iter().map(AsRef::as_ref)
    }

    /// Resolves all selected keys to `ViewId`s in the given tree.
    pub fn resolve_selected<'a>(&'a self, tree: &'a ViewTree) -> impl Iterator<Item = ViewId> + 'a {
        self.selected
            .iter()
            .filter_map(|key| tree.find_view_by_key(key))
    }

    // =========================================================================
    // Disabled State
    // =========================================================================

    /// Sets whether a view is disabled.
    pub fn set_disabled(&mut self, key: impl Into<Cow<'static, str>>, disabled: bool) {
        let key = key.into();
        let changed = if disabled {
            self.disabled.insert(key.clone())
        } else {
            self.disabled.remove(&key)
        };
        if changed {
            self.state_changed = true;
            self.changed_keys.insert(key);
        }
    }

    /// Checks if a view is disabled.
    #[must_use]
    pub fn is_disabled(&self, key: &str) -> bool {
        self.disabled.contains(key)
    }

    /// Returns an iterator over all disabled view keys.
    pub fn disabled_keys(&self) -> impl Iterator<Item = &str> {
        self.disabled.iter().map(AsRef::as_ref)
    }

    /// Resolves all disabled keys to `ViewId`s in the given tree.
    pub fn resolve_disabled<'a>(&'a self, tree: &'a ViewTree) -> impl Iterator<Item = ViewId> + 'a {
        self.disabled
            .iter()
            .filter_map(|key| tree.find_view_by_key(key))
    }

    // =========================================================================
    // Animation State
    // =========================================================================

    /// Gets the animation state for a view, creating one if it doesn't exist.
    ///
    /// The `create_fn` is called to create the initial state if the key doesn't
    /// exist. This allows views to specify their own transition parameters.
    pub fn get_or_create_animation(
        &mut self,
        key: impl Into<Cow<'static, str>>,
        create_fn: impl FnOnce() -> ViewAnimationState,
    ) -> &mut ViewAnimationState {
        self.animations.entry(key.into()).or_insert_with(create_fn)
    }

    /// Gets the animation state for a view, if it exists.
    #[must_use]
    pub fn get_animation(&self, key: &str) -> Option<&ViewAnimationState> {
        self.animations.get(key)
    }

    /// Gets mutable animation state for a view, if it exists.
    pub fn get_animation_mut(&mut self, key: &str) -> Option<&mut ViewAnimationState> {
        self.animations.get_mut(key)
    }

    /// Advances every animation, ripple/reveal, timer, overlay, screen
    /// transition, shared-element morph, and presence animation in canonical
    /// order for a single frame.
    ///
    /// `dt` is clamped to `[0.0, 0.1]` seconds (zero if non-finite) so a stall
    /// or window hide cannot cause springs to jump. Returns `true` if any
    /// subsystem is still active and needs another frame.
    pub fn tick_frame(&mut self, tree: &mut ViewTree, dt: f32) -> bool {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, 0.1)
        } else {
            0.0
        };
        let mut active = self.update_animations(dt);
        active |= self.update_ripples_and_reveals(dt);
        active |= self.tick_timers(dt);
        active |= tree.update_overlay_animations(dt);
        active |= tree.update_screen_transition(dt);
        active |= tree.update_shared_transition(dt);
        active |= self.update_presence_animations(tree, dt);
        active
    }

    /// Updates all animation springs and sets targets based on current state.
    ///
    /// Call this once per frame before rendering. Returns `true` if any
    /// animation is still in progress.
    pub fn update_animations(&mut self, dt: f32) -> bool {
        self.aim_animations();

        let mut any_animating = false;
        for anim in self.animations.values_mut() {
            if anim.update(dt) {
                any_animating = true;
            }
        }
        for st in self.style_transitions.values_mut() {
            if st.update(dt) {
                any_animating = true;
            }
        }
        any_animating
    }

    /// Snaps every spring to the target its interaction state implies.
    ///
    /// A headless render has no frames to animate through: a golden or
    /// smoke test syncs selection and value state, settles, and then
    /// generates its scene at rest.
    pub fn settle_animations(&mut self) {
        self.aim_animations();
        for anim in self.animations.values_mut() {
            anim.snap_to_targets();
        }
        for st in self.style_transitions.values_mut() {
            st.settle();
        }
    }

    /// Points every spring at the target its interaction state implies.
    fn aim_animations(&mut self) {
        // Held outside `self` while aimed, so each target reads `&self`.
        let mut animations = std::mem::take(&mut self.animations);
        for (key, anim) in &mut animations {
            let follower = self.group_followers.get(key);
            let active = |state| self.in_state_as(follower, key, state);
            anim.set_targets(
                active(InteractionState::Hover),
                active(InteractionState::Focused),
                active(InteractionState::Selected),
                active(InteractionState::Pressed),
                active(InteractionState::Disabled),
            );

            // The value spring is driven by `set_value`, not by state flags.
            if let Some(&target) = self.values.get(key) {
                anim.value.set_target(target);
            }
        }
        self.animations = animations;
    }

    /// Returns whether any animation is currently in progress.
    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.animations
            .values()
            .any(ViewAnimationState::is_animating)
            || self
                .style_transitions
                .values()
                .any(BaseStyleTransition::is_animating)
    }

    /// Returns the outgoing visual snapshot and blend progress (`1.0` = `from`,
    /// `0.0` = `target`) for a view currently running a cross-rebuild
    /// base-style transition.
    #[inline]
    pub(crate) fn active_style_transition(&self, key: &str) -> Option<(&VisualStyleSnapshot, f32)> {
        self.style_transitions.get(key)?.active_blend()
    }

    /// Returns true if any view currently in `tree` has an active cross-rebuild
    /// base-style transition. Used to keep screen-transition layer caching from
    /// freezing a screen mid-blend.
    pub(crate) fn has_active_style_transition_in(&self, tree: &ViewTree) -> bool {
        self.style_transitions
            .iter()
            .any(|(key, st)| st.is_animating() && tree.find_view_by_key(key).is_some())
    }

    /// Returns `(generation, position_bits)` for a view tracked by base-style
    /// transitions so scene-cache interaction hashing invalidates while a
    /// transition is in flight.
    #[inline]
    pub(crate) fn style_transition_hash_parts(&self, key: &str) -> Option<(u64, u32)> {
        self.style_transitions
            .get(key)
            .map(BaseStyleTransition::hash_parts)
    }

    /// Returns true if any style-affecting state changed since the last
    /// [`clear_state_changed`](Self::clear_state_changed).
    ///
    /// Complements [`is_animating`](Self::is_animating): a spring is observed
    /// animating on the frames *after* a state flip, while this flag captures
    /// the flip itself — including instant transitions that snap before any
    /// animation is ever observable.
    #[must_use]
    pub fn state_changed(&self) -> bool {
        self.state_changed
    }

    /// Acknowledges the current [`state_changed`](Self::state_changed) edge.
    ///
    /// The renderer calls this once the frame's scene has been generated, so
    /// the change is guaranteed to have been rendered before the flag resets.
    pub fn clear_state_changed(&mut self) {
        self.state_changed = false;
        self.global_state_changed = false;
        self.changed_keys.clear();
    }

    /// Collects every view key whose interaction state changed, is animating,
    /// or has active ripples/reveals this frame (including interaction-group
    /// followers of those keys).
    ///
    /// Returns `false` when a global state reset occurred and every content
    /// layer must bypass its cache.
    pub(crate) fn collect_dirty_content_keys(&self, out: &mut HashSet<String>) -> bool {
        if self.global_state_changed {
            return false;
        }
        for key in &self.changed_keys {
            out.insert(key.as_ref().to_owned());
        }
        for (key, anim) in &self.animations {
            if anim.is_animating() {
                out.insert(key.as_ref().to_owned());
            }
        }
        for (key, st) in &self.style_transitions {
            if st.is_animating() {
                out.insert(key.as_ref().to_owned());
            }
        }
        for key in self.ripples.keys() {
            out.insert(key.as_ref().to_owned());
        }
        for key in self.reveals.keys() {
            out.insert(key.as_ref().to_owned());
        }
        if !out.is_empty() && !self.group_followers.is_empty() {
            let followers: Vec<String> = self
                .group_followers
                .iter()
                .filter_map(|(follower_key, follower)| {
                    follower
                        .group_key()
                        .filter(|g| out.contains(*g))
                        .map(|_| follower_key.as_ref().to_owned())
                })
                .collect();
            out.extend(followers);
        }
        true
    }

    /// Returns true if `key` has tracked interaction animations, base-style
    /// transitions, scroll-timeline progress, or ripple/reveal effects that
    /// could visually cascade to descendant scroll containers.
    #[inline]
    pub(crate) fn key_has_visual_state(&self, key: &str) -> bool {
        self.animations.contains_key(key)
            || self.style_transitions.contains_key(key)
            || self.scroll_progress.contains_key(key)
            || self.ripples.contains_key(key)
            || self.reveals.contains_key(key)
    }

    /// Returns true if any ripple or reveal effect is in flight.
    ///
    /// Ripples and reveals animate by time, not by springs, so
    /// [`is_animating`](Self::is_animating) never reports them; render-time
    /// decisions that must not freeze mid-effect (like serving cached scroll
    /// content) check this alongside it. Finished effects are pruned by
    /// [`update_ripples_and_reveals`](Self::update_ripples_and_reveals), which
    /// returns this same activity signal per tick.
    #[must_use]
    pub fn has_active_ripples_or_reveals(&self) -> bool {
        !self.ripples.is_empty() || !self.reveals.is_empty()
    }

    /// Removes animation state for views that no longer exist in the tree —
    /// or in any of its overlay trees, whose interactive views share this
    /// context (a hovered button inside a modal must not lose its springs to
    /// a main-tree prune).
    ///
    /// Call this periodically (e.g., after tree rebuilds) to clean up stale
    /// animation state for views that have been removed. A key whose exit
    /// ghost is still animating out is kept — dropping it mid-exit would
    /// discard the progress a re-enter resumes from.
    pub fn prune_animations(&mut self, tree: &ViewTree) {
        self.animations
            .retain(|key, _| tree.presence_key_alive(key));
        self.style_transitions
            .retain(|key, _| tree.presence_key_alive(key));
        self.group_followers
            .retain(|key, _| tree.presence_key_alive(key));
        self.presence.retain(|key, _| tree.presence_key_alive(key));
        self.scroll_progress
            .retain(|key, _| tree.presence_key_alive(key));
    }

    /// Removes all per-key interaction state for keys retired by a completed or
    /// replaced screen transition, skipping any key still alive in `live`.
    pub(crate) fn purge_retired_keys(
        &mut self,
        keys: impl IntoIterator<Item = Cow<'static, str>>,
        live: &ViewTree,
    ) {
        for key in keys {
            if live.presence_key_alive(&key) {
                continue;
            }
            self.animations.remove(&key);
            self.style_transitions.remove(&key);
            self.group_followers.remove(&key);
            self.presence.remove(&key);
            self.scroll_progress.remove(&key);
            self.selected.remove(&key);
            self.disabled.remove(&key);
            self.values.remove(&key);
            self.ripples.remove(&key);
            self.reveals.remove(&key);
        }
    }

    /// Initializes animation state for all views with interactive styles.
    ///
    /// Walks the tree and creates animation state for every keyed view with
    /// interactive styles, resolving each spring's transition through
    /// [`InteractiveStyles::state_transitions`](crate::api::InteractiveStyles::state_transitions)
    /// with `default_transition` as the ambient fallback. Views already
    /// tracked are retuned in place when their resolved transitions changed
    /// (a theme switch, or a rebuild that set a different `.transition()`),
    /// keeping any spring mid-flight moving. Each view's interaction group
    /// is recorded on the same walk, for the states the view
    /// [follows](crate::api::View::follow_group).
    pub fn init_animations_from_tree(&mut self, tree: &ViewTree, default_transition: Transition) {
        // Collect new entries first to avoid borrowing conflicts with self.values
        let mut new_entries: Vec<(Cow<'static, str>, ViewAnimationState)> = Vec::new();
        let reduce_motion = tree.motion_preference().prefers_reduced();

        for_each_view_with_group(tree.root(), |view, group| {
            if let (Some(key), Some(interactive)) = (view.get_key(), view.interactive_styles()) {
                self.set_group_follower(key, group, interactive.group_states);
                let transitions = interactive.state_transitions(default_transition);
                match self.animations.get_mut(key) {
                    Some(anim) => anim.retune(transitions),
                    None => new_entries.push((
                        Cow::Owned(key.to_owned()),
                        ViewAnimationState::new(transitions),
                    )),
                }
            }
            if let Some(key) = view.get_key() {
                if let Some(transition) = view.style_transition_spring(default_transition) {
                    let dir = tree.resolved_direction(view.id());
                    let snapshot = BaseStyleTransition::snapshot_for(view, dir);
                    match self.style_transitions.get_mut(key) {
                        Some(entry) => {
                            if entry.sync(snapshot, transition, reduce_motion) {
                                self.state_changed = true;
                                self.changed_keys.insert(Cow::Owned(key.to_owned()));
                            }
                        }
                        None => {
                            self.style_transitions.insert(
                                Cow::Owned(key.to_owned()),
                                BaseStyleTransition::new(snapshot),
                            );
                        }
                    }
                } else if self.style_transitions.remove(key).is_some() {
                    self.state_changed = true;
                    self.changed_keys.insert(Cow::Owned(key.to_owned()));
                }
            }
        });

        // Insert new entries, snapping value and selected springs to pre-set
        // targets so newly mounted controls (initial render, overlays, incoming
        // screen-transition snapshots) start at rest in their initial state
        // rather than flashing unselected before springing on.
        for (key, mut anim) in new_entries {
            if let Some(&target) = self.values.get(&key) {
                anim.value.set_target(target);
                anim.value.snap_to_target();
            }
            if self.selected.contains(&key) {
                let selected = anim.spring_mut(InteractionState::Selected);
                selected.set_target(1.0);
                selected.snap_to_target();
            }
            self.animations.insert(key, anim);
        }
    }

    // =========================================================================
    // Ripple State
    // =========================================================================

    /// Creates a new ripple at the given normalized position on the specified view.
    pub fn add_ripple(
        &mut self,
        key: impl Into<Cow<'static, str>>,
        origin: [f32; 2],
        color: crate::api::Color,
    ) {
        let vr = self.ripples.entry(key.into()).or_default();
        vr.add(origin, color);
    }

    /// Marks all ripples on the specified view as released (triggers fade).
    pub fn release_ripples(&mut self, key: &str) {
        if let Some(vr) = self.ripples.get_mut(key) {
            vr.release_all();
        }
    }

    /// Returns the active ripples for a view, if any.
    #[must_use]
    pub fn get_ripples(&self, key: &str) -> Option<&ViewRipples> {
        self.ripples.get(key)
    }

    /// Returns true if the view has any active ripples.
    #[must_use]
    pub fn has_ripples(&self, key: &str) -> bool {
        self.ripples.get(key).is_some_and(|vr| !vr.is_empty())
    }

    // =========================================================================
    // Reveal Highlight State
    // =========================================================================

    /// Gets or creates the reveal state for a view.
    pub fn get_or_create_reveal(
        &mut self,
        key: impl Into<Cow<'static, str>>,
        color: crate::api::Color,
    ) -> &mut RevealState {
        self.reveals
            .entry(key.into())
            .or_insert_with(|| RevealState::new(color))
    }

    /// Returns the reveal state for a view, if any.
    #[must_use]
    pub fn get_reveal(&self, key: &str) -> Option<&RevealState> {
        self.reveals.get(key)
    }

    /// Returns mutable reveal state for a view, if it exists.
    pub fn get_reveal_mut(&mut self, key: &str) -> Option<&mut RevealState> {
        self.reveals.get_mut(key)
    }

    // =========================================================================
    // Ripple & Reveal Animation Tick
    // =========================================================================

    /// Advances all ripple and reveal animations. Call once per frame.
    ///
    /// Returns `true` if any ripple or reveal is still animating.
    pub fn update_ripples_and_reveals(&mut self, dt: f32) -> bool {
        let mut any_active = false;

        // Tick ripples
        for vr in self.ripples.values_mut() {
            vr.tick(dt);
            if !vr.is_empty() {
                any_active = true;
            }
        }
        // Remove empty entries
        self.ripples.retain(|_, vr| !vr.is_empty());

        // Tick reveals
        for reveal in self.reveals.values_mut() {
            reveal.tick(dt);
            if !reveal.is_idle() {
                any_active = true;
            }
        }
        // Remove idle entries
        self.reveals.retain(|_, r| !r.is_idle());

        any_active
    }

    // =========================================================================
    // Timers
    // =========================================================================

    /// Creates a [`TimerHandle`] for scheduling deferred callbacks.
    ///
    /// The returned handle is cheaply cloneable and can be captured by event
    /// handler closures. Timer requests are buffered and processed during the
    /// next [`tick_timers()`](Self::tick_timers) call.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let timer = state.timer_handle();
    ///
    /// View::new()
    ///     .on_mouse_enter({
    ///         let timer = timer.clone();
    ///         move |_| {
    ///             timer.schedule("open-submenu", Duration::from_millis(200), || {
    ///                 submenu_signal.set(true);
    ///             });
    ///             EventResult::Propagate
    ///         }
    ///     })
    /// ```
    #[must_use]
    pub fn timer_handle(&self) -> TimerHandle {
        self.timers.handle()
    }

    /// Advances all timers by `dt` seconds, firing callbacks for expired timers.
    ///
    /// Call this once per frame alongside [`update_animations()`](Self::update_animations).
    /// Returns `true` if any timers are still pending.
    pub fn tick_timers(&mut self, dt: f32) -> bool {
        self.timers.tick(dt)
    }

    /// How long until the soonest scheduled timer is due, or `None` when none
    /// is scheduled.
    ///
    /// An event loop that sleeps must fold this into its wake deadline.
    /// [`tick_timers()`](Self::tick_timers) only advances time that a frame
    /// actually consumes, so a loop that sleeps without consulting this leaves
    /// a scheduled callback waiting until unrelated input wakes it — a submenu
    /// that opens on hover never opens while the pointer is held still.
    #[must_use]
    pub fn next_timer_deadline(&self) -> Option<Duration> {
        self.timers
            .next_deadline()
            // Already-due timers report zero rather than a negative delay,
            // which `Duration::from_secs_f32` would panic on.
            .map(|secs| Duration::from_secs_f32(secs.max(0.0)))
    }

    /// Returns whether a timer with the given key is currently active.
    #[must_use]
    pub fn has_timer(&self, key: &str) -> bool {
        self.timers.has_timer(key)
    }

    // =========================================================================
    // Bulk State Queries
    // =========================================================================

    /// Gets the complete interaction state a view's styles see, by key:
    /// [`in_state`](Self::in_state) for every state.
    ///
    /// Returns a tuple of (hovered, focused, pressed, selected, disabled).
    #[must_use]
    pub fn state_for_key(&self, key: &str) -> (bool, bool, bool, bool, bool) {
        (
            self.in_state(key, InteractionState::Hover),
            self.in_state(key, InteractionState::Focused),
            self.in_state(key, InteractionState::Pressed),
            self.in_state(key, InteractionState::Selected),
            self.in_state(key, InteractionState::Disabled),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_is_empty() {
        let ctx = InteractionContext::new();
        assert!(ctx.hovered().is_none());
        assert!(ctx.focused().is_none());
        assert!(!ctx.is_focus_visible());
    }

    #[test]
    fn set_and_get_hovered() {
        let mut ctx = InteractionContext::new();
        ctx.set_hovered(Some("button-1"));
        assert_eq!(ctx.hovered(), Some("button-1"));
        assert!(ctx.is_hovered("button-1"));
        assert!(!ctx.is_hovered("button-2"));

        ctx.set_hovered(None::<&str>);
        assert!(ctx.hovered().is_none());
    }

    #[test]
    fn a_hover_path_hovers_every_view_on_it() {
        let mut ctx = InteractionContext::new();
        ctx.set_hover_path(["button".into(), "row".into()]);

        assert_eq!(ctx.hovered(), Some("button"), "the deepest view leads");
        assert!(ctx.is_hovered("button"));
        assert!(ctx.is_hovered("row"));
        assert!(!ctx.is_hovered("list"));

        ctx.clear_state_changed();
        ctx.set_hover_path(["button".into(), "row".into()]);
        assert!(!ctx.state_changed(), "an unchanged path is not a change");
    }

    #[test]
    fn set_and_get_focused() {
        let mut ctx = InteractionContext::new();
        ctx.set_focused(Some("input-1"));
        ctx.set_focus_visible(true);

        assert_eq!(ctx.focused(), Some("input-1"));
        assert!(ctx.is_focused("input-1"));
        assert!(ctx.is_focus_visible());
    }

    #[test]
    fn pressed_state() {
        let mut ctx = InteractionContext::new();
        ctx.set_pressed("btn", true);
        assert!(ctx.is_pressed("btn"));

        ctx.set_pressed("btn", false);
        assert!(!ctx.is_pressed("btn"));
    }

    #[test]
    fn selected_toggle() {
        let mut ctx = InteractionContext::new();
        assert!(!ctx.is_selected("item"));

        ctx.toggle_selected("item");
        assert!(ctx.is_selected("item"));

        ctx.toggle_selected("item");
        assert!(!ctx.is_selected("item"));
    }

    #[test]
    fn settle_snaps_springs_to_their_state_targets() {
        let mut ctx = InteractionContext::new();
        ctx.get_or_create_animation("knob", ViewAnimationState::default);
        ctx.set_selected("knob", true);
        ctx.set_value("knob", 0.75);

        ctx.settle_animations();

        let anim = ctx.get_animation("knob").expect("animation");
        assert_eq!(anim.selected().position(), 1.0);
        assert_eq!(anim.value.position(), 0.75);
        assert!(!anim.is_animating());
    }

    #[test]
    fn init_animations_snaps_preselected_new_views_without_snapping_existing() {
        use crate::api::{StyleOverride, Transition, View};
        use crate::layout::ViewTree;

        let build = || {
            View::new()
                .key("sw")
                .selected_style(StyleOverride::new().opacity(1.0))
        };
        let tree = ViewTree::new(build()).expect("tree");
        let mut ctx = InteractionContext::new();
        ctx.set_selected("sw", true);
        ctx.init_animations_from_tree(&tree, Transition::SMOOTH);
        assert_eq!(
            ctx.get_animation("sw").expect("anim").selected().position(),
            1.0,
            "brand-new pre-selected view must start settled at 1.0"
        );

        // Toggling an already-initialized view must still animate smoothly.
        ctx.set_selected("sw", false);
        ctx.init_animations_from_tree(&tree, Transition::SMOOTH);
        ctx.update_animations(1.0 / 60.0);
        let mid = ctx.get_animation("sw").expect("anim").selected().position();
        assert!(
            mid > 0.0 && mid < 1.0,
            "existing view toggling off must spring mid-flight, got {mid}"
        );
    }

    #[test]
    fn disabled_state() {
        let mut ctx = InteractionContext::new();
        ctx.set_disabled("readonly", true);
        assert!(ctx.is_disabled("readonly"));

        ctx.set_disabled("readonly", false);
        assert!(!ctx.is_disabled("readonly"));
    }

    #[test]
    fn state_for_key_combines_all() {
        let mut ctx = InteractionContext::new();
        ctx.set_hovered(Some("view"));
        ctx.set_focused(Some("view"));
        ctx.set_focus_visible(true);
        ctx.set_pressed("view", true);
        ctx.set_selected("view", true);
        // Not disabled

        let (h, f, p, s, d) = ctx.state_for_key("view");
        assert!(h);
        assert!(f);
        assert!(p);
        assert!(s);
        assert!(!d);
    }

    #[test]
    fn clear_resets_all() {
        let mut ctx = InteractionContext::new();
        ctx.set_hovered(Some("a"));
        ctx.set_focused(Some("b"));
        ctx.set_pressed("c", true);
        ctx.set_selected("d", true);
        ctx.set_disabled("e", true);

        ctx.clear();

        assert!(ctx.hovered().is_none());
        assert!(ctx.focused().is_none());
        assert!(!ctx.is_pressed("c"));
        assert!(!ctx.is_selected("d"));
        assert!(!ctx.is_disabled("e"));
    }

    #[test]
    fn animation_get_or_create() {
        let mut ctx = InteractionContext::new();

        // First call creates
        let anim = ctx.get_or_create_animation("btn", ViewAnimationState::default);
        assert_eq!(anim.hover().position(), 0.0);

        // Second call returns existing
        ctx.set_hovered(Some("btn"));
        let anim = ctx.get_or_create_animation("btn", || panic!("should not create"));
        anim.set_targets(true, false, false, false, false);
    }

    #[test]
    fn update_animations_sets_targets() {
        let mut ctx = InteractionContext::new();
        ctx.get_or_create_animation("btn", ViewAnimationState::default);
        ctx.set_hovered(Some("btn"));

        // Update should set hover target to 1.0
        ctx.update_animations(1.0 / 60.0);

        let anim = ctx.get_animation("btn").unwrap();
        assert_eq!(anim.hover().target, 1.0);
        assert_eq!(anim.focused().target, 0.0);
    }

    #[test]
    fn focus_visible_affects_state() {
        let mut ctx = InteractionContext::new();
        ctx.set_focused(Some("input"));

        // Without focus_visible, focused state is false in state_for_key
        let (_, f, _, _, _) = ctx.state_for_key("input");
        assert!(!f);

        ctx.set_focus_visible(true);
        let (_, f, _, _, _) = ctx.state_for_key("input");
        assert!(f);
    }

    #[test]
    fn owned_string_keys() {
        let mut ctx = InteractionContext::new();

        // Test with String (owned)
        let key = String::from("dynamic-key");
        ctx.set_hovered(Some(key.clone()));
        assert!(ctx.is_hovered(&key));

        // Test with &'static str
        ctx.set_hovered(Some("static-key"));
        assert!(ctx.is_hovered("static-key"));
    }

    #[test]
    fn add_and_get_ripples() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.12);

        assert!(!ctx.has_ripples("btn"));
        assert!(ctx.get_ripples("btn").is_none());

        ctx.add_ripple("btn", [0.5, 0.5], color);

        assert!(ctx.has_ripples("btn"));
        let vr = ctx.get_ripples("btn").unwrap();
        assert_eq!(vr.ripples.len(), 1);
        assert_eq!(vr.ripples[0].origin, [0.5, 0.5]);
    }

    #[test]
    fn release_ripples() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.12);

        ctx.add_ripple("btn", [0.3, 0.7], color);
        ctx.add_ripple("btn", [0.6, 0.2], color);

        // Not yet released
        let vr = ctx.get_ripples("btn").unwrap();
        assert!(vr.ripples.iter().all(|r| !r.released));

        ctx.release_ripples("btn");

        let vr = ctx.get_ripples("btn").unwrap();
        assert!(vr.ripples.iter().all(|r| r.released));
    }

    #[test]
    fn release_ripples_nonexistent_key_is_noop() {
        let mut ctx = InteractionContext::new();
        ctx.release_ripples("nonexistent"); // Should not panic
    }

    #[test]
    fn reveal_get_or_create() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.08);

        assert!(ctx.get_reveal("card").is_none());

        let reveal = ctx.get_or_create_reveal("card", color);
        assert!(!reveal.active);
        assert_eq!(reveal.opacity, 0.0);

        // Activate it
        reveal.active = true;
        reveal.position = [0.3, 0.7];

        // Second call returns existing (doesn't reset)
        let reveal = ctx.get_or_create_reveal("card", color);
        assert!(reveal.active);
        assert_eq!(reveal.position, [0.3, 0.7]);
    }

    #[test]
    fn reveal_get_mut() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.08);

        assert!(ctx.get_reveal_mut("card").is_none());

        ctx.get_or_create_reveal("card", color);

        let reveal = ctx.get_reveal_mut("card").unwrap();
        reveal.active = true;
        reveal.position = [0.5, 0.5];

        // Verify through immutable getter
        let reveal = ctx.get_reveal("card").unwrap();
        assert!(reveal.active);
        assert_eq!(reveal.position, [0.5, 0.5]);
    }

    #[test]
    fn update_ripples_and_reveals_advances_and_cleans() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.12);

        // Add a ripple and immediately release it
        ctx.add_ripple("btn", [0.5, 0.5], color);
        ctx.release_ripples("btn");

        // Should be animating
        assert!(ctx.update_ripples_and_reveals(0.01));
        assert!(ctx.has_ripples("btn"));

        // Tick until complete (expand 0.45s + fade 0.3s + margin)
        ctx.update_ripples_and_reveals(1.0);

        // Should be cleaned up
        assert!(!ctx.has_ripples("btn"));
    }

    #[test]
    fn update_reveals_cleans_idle() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.08);

        // Create and activate a reveal
        let reveal = ctx.get_or_create_reveal("card", color);
        reveal.active = true;

        // Tick to build up opacity
        ctx.update_ripples_and_reveals(0.5);
        assert!(ctx.get_reveal("card").is_some());

        // Deactivate
        if let Some(r) = ctx.get_reveal_mut("card") {
            r.active = false;
        }

        // Tick until faded
        ctx.update_ripples_and_reveals(2.0);

        // Should be cleaned up (idle)
        assert!(ctx.get_reveal("card").is_none());
    }

    #[test]
    fn clear_removes_ripples_and_reveals() {
        let mut ctx = InteractionContext::new();
        let color = crate::api::Color::WHITE.with_alpha(0.12);

        ctx.add_ripple("btn", [0.5, 0.5], color);
        ctx.get_or_create_reveal("card", color);

        ctx.clear();

        assert!(!ctx.has_ripples("btn"));
        assert!(ctx.get_reveal("card").is_none());
    }

    // =========================================================================
    // State-Changed Edge Tests
    // =========================================================================

    #[test]
    fn state_changed_raised_by_real_mutations() {
        let mut ctx = InteractionContext::new();
        assert!(!ctx.state_changed(), "fresh context has no pending edge");

        ctx.set_hovered(Some("a"));
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_pressed("a", true);
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_focused(Some("a"));
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_focus_visible(true);
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_selected("a", true);
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_disabled("a", true);
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_value("a", 0.5);
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.set_drag_over(Some("a"));
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.toggle_selected("b");
        assert!(ctx.state_changed());
        ctx.clear_state_changed();

        ctx.clear();
        assert!(ctx.state_changed(), "clear() flips every state at once");
    }

    #[test]
    fn state_changed_not_raised_by_idempotent_mutations() {
        let mut ctx = InteractionContext::new();
        ctx.set_hovered(Some("a"));
        ctx.set_pressed("a", true);
        ctx.set_value("a", 0.5);
        ctx.clear_state_changed();

        // The per-pointer-move / per-frame re-sets with unchanged values must
        // not invalidate scroll content caches.
        ctx.set_hovered(Some("a"));
        ctx.set_pressed("a", true);
        ctx.set_pressed("other", false);
        ctx.set_focused(None::<&str>);
        ctx.set_focus_visible(false);
        ctx.set_selected("x", false);
        ctx.set_disabled("x", false);
        ctx.set_value("a", 0.5);
        ctx.set_drag_over(None::<&str>);
        ctx.set_time(1.0);
        assert!(
            !ctx.state_changed(),
            "unchanged state must not raise the edge"
        );

        // Empty clears are also idempotent.
        ctx.clear_pressed();
        ctx.clear_selected();
        assert!(ctx.state_changed(), "clear_pressed removed a pressed key");
    }

    #[test]
    fn active_ripples_and_reveals_are_reported() {
        let mut ctx = InteractionContext::new();
        assert!(!ctx.has_active_ripples_or_reveals());

        let color = crate::api::Color::WHITE.with_alpha(0.12);
        ctx.add_ripple("btn", [0.5, 0.5], color);
        ctx.release_ripples("btn");
        assert!(ctx.has_active_ripples_or_reveals());

        // Tick past expand + fade: the ripple is pruned and the signal drops.
        ctx.update_ripples_and_reveals(1.0);
        assert!(!ctx.has_active_ripples_or_reveals());
    }

    // =========================================================================
    // Timer Integration Tests
    // =========================================================================

    #[test]
    fn timer_handle_from_context() {
        let ctx = InteractionContext::new();
        let handle = ctx.timer_handle();

        // Handle should be usable
        handle.schedule("test", std::time::Duration::from_millis(100), || {});
        assert_eq!(handle.pending_request_count(), 1);
    }

    #[test]
    fn next_timer_deadline_reports_a_wake_for_a_freshly_scheduled_timer() {
        // An event loop asks this to decide how long it may sleep. The answer
        // has to be right *before* the first tick, because the schedule
        // request arrives from an event handler and the loop may go straight
        // back to sleep without ticking.
        let mut ctx = InteractionContext::new();
        let handle = ctx.timer_handle();
        assert_eq!(ctx.next_timer_deadline(), None, "nothing scheduled");

        // Delays round-trip through f32 seconds, so compare with tolerance.
        let due = |ctx: &InteractionContext| {
            ctx.next_timer_deadline()
                .expect("a timer is pending")
                .as_secs_f32()
        };

        handle.schedule("open-submenu", Duration::from_millis(200), || {});
        assert!(
            (due(&ctx) - 0.2).abs() < 1e-4,
            "a queued request counts before it is drained: {}",
            due(&ctx)
        );

        ctx.tick_timers(0.05);
        assert!(
            (due(&ctx) - 0.15).abs() < 1e-4,
            "ticking draws the deadline down: {}",
            due(&ctx)
        );

        handle.schedule("sooner", Duration::from_millis(10), || {});
        assert!(
            (due(&ctx) - 0.01).abs() < 1e-4,
            "the soonest of active and queued wins: {}",
            due(&ctx)
        );

        ctx.tick_timers(1.0);
        assert_eq!(ctx.next_timer_deadline(), None, "all fired");
    }

    #[test]
    fn tick_timers_fires_callback() {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut ctx = InteractionContext::new();
        let handle = ctx.timer_handle();

        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);
        handle.schedule("test", std::time::Duration::from_millis(100), move || {
            f.set(true);
        });

        // Not yet
        assert!(ctx.tick_timers(0.05));
        assert!(!fired.get());

        // Now fires
        ctx.tick_timers(0.1);
        assert!(fired.get());
    }

    #[test]
    fn has_timer_query() {
        let mut ctx = InteractionContext::new();
        let handle = ctx.timer_handle();

        handle.schedule("hover-delay", std::time::Duration::from_millis(200), || {});
        ctx.tick_timers(0.0);

        assert!(ctx.has_timer("hover-delay"));
        assert!(!ctx.has_timer("nonexistent"));
    }

    #[test]
    fn clear_removes_timers() {
        let mut ctx = InteractionContext::new();
        let handle = ctx.timer_handle();

        handle.schedule("test", std::time::Duration::from_secs(1), || {});
        ctx.tick_timers(0.0);
        assert!(ctx.has_timer("test"));

        ctx.clear();
        assert!(!ctx.has_timer("test"));
    }

    #[test]
    fn timer_handle_survives_clone() {
        use std::cell::Cell;
        use std::rc::Rc;

        let mut ctx = InteractionContext::new();
        let handle = ctx.timer_handle();

        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);

        // Clone handle and use the clone
        let handle2 = handle.clone();
        handle2.schedule("test", std::time::Duration::from_millis(50), move || {
            f.set(true);
        });

        // Tick via original context
        ctx.tick_timers(0.1);
        assert!(fired.get());
    }

    #[test]
    fn tick_frame_clamps_dt_and_ticks_subsystems() {
        use crate::api::{Color, Style, StyleOverride, Transition, View};
        use std::cell::Cell;
        use std::rc::Rc;
        use std::time::Duration;

        let root = View::new()
            .key("btn")
            .style(Style::new().width(80.0).height(30.0))
            .hover_style(StyleOverride::new().background(Color::RED))
            .transition(Transition::SMOOTH);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 200.0).expect("layout");

        let mut ctx = InteractionContext::new();
        ctx.init_animations_from_tree(&tree, Transition::SMOOTH);
        assert!(!ctx.tick_frame(&mut tree, 0.016), "idle tree returns false");

        // Schedule a 250ms timer and trigger hover; pass a huge dt (10s).
        // Because tick_frame clamps dt to 0.1s, the 250ms timer must NOT fire
        // on the first tick, and must fire on the third tick (0.3s >= 0.25s).
        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);
        ctx.timer_handle()
            .schedule("delay", Duration::from_millis(250), move || f.set(true));
        ctx.set_hovered(Some("btn"));

        assert!(ctx.tick_frame(&mut tree, 10.0));
        assert!(
            !fired.get(),
            "dt must be clamped to 0.1s so a 250ms timer does not fire on one huge spike"
        );
        assert!(ctx.tick_frame(&mut tree, 10.0));
        assert!(!fired.get());
        ctx.tick_frame(&mut tree, 10.0);
        assert!(fired.get());

        // Non-finite dt must be treated as 0.0 without corrupting springs.
        let _ = ctx.tick_frame(&mut tree, f32::NAN);
        let _ = ctx.tick_frame(&mut tree, f32::INFINITY);
    }
}
