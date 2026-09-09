//! Animation state tracking for interactive view styles.
//!
//! This module provides [`ViewAnimationState`], which tracks spring-based
//! animation progress for each interaction state (hover, focus, selected,
//! pressed, disabled).

use crate::api::{StateTransitions, Transition};
use crate::math::Spring1D;

/// Animation state for a single view's interactive styles.
///
/// Each interaction state has its own spring with potentially different
/// parameters, supporting per-state transition configuration. Springs
/// animate between 0.0 (state inactive) and 1.0 (state fully active).
///
/// # Example
///
/// ```ignore
/// use lumina::layout::ViewAnimationState;
/// use lumina::Transition;
///
/// // Create with per-state transitions
/// let mut state = ViewAnimationState::new(StateTransitions {
///     hover: Transition::SMOOTH,
///     focused: Transition::SNAPPY,
///     selected: Transition::SNAPPY,
///     pressed: Transition::INSTANT,
///     disabled: Transition::SMOOTH,
///     value: Transition::SMOOTH,
/// });
///
/// // Update targets based on current interaction state
/// state.set_targets(
///     true,   // hovered
///     false,  // focused
///     false,  // selected
///     false,  // pressed
///     false,  // disabled
/// );
///
/// // Tick the animation
/// let still_animating = state.update(1.0 / 60.0);
///
/// // Get current animation progress (0.0 to 1.0)
/// let hover_progress = state.hover.position();
/// ```
#[derive(Debug, Clone)]
pub struct ViewAnimationState {
    /// Progress toward hovered state (0.0 = not hovered, 1.0 = fully hovered).
    pub hover: Spring1D,
    /// Progress toward focused state.
    pub focused: Spring1D,
    /// Progress toward selected state.
    pub selected: Spring1D,
    /// Progress toward pressed state.
    pub pressed: Spring1D,
    /// Progress toward disabled state.
    pub disabled: Spring1D,
    /// Generic animated value (0.0–1.0) for continuous-range animations.
    ///
    /// Unlike the other springs which target 0.0 or 1.0 based on boolean state,
    /// this spring can target any value in [0, 1]. Used for widgets like
    /// progress bars where the visual state is a continuous range.
    pub value: Spring1D,
}

impl ViewAnimationState {
    /// Creates a new animation state with per-state transitions.
    ///
    /// Each transition configures the spring physics (stiffness, damping)
    /// for that particular state's animation.
    pub fn new(t: StateTransitions) -> Self {
        let spring = |t: Transition| Spring1D::new(0.0).configure(t.stiffness, t.damping);
        Self {
            hover: spring(t.hover),
            focused: spring(t.focused),
            selected: spring(t.selected),
            pressed: spring(t.pressed),
            disabled: spring(t.disabled),
            value: spring(t.value),
        }
    }

    /// Creates animation state with uniform transition for all states.
    pub fn uniform(transition: Transition) -> Self {
        Self::new(StateTransitions::uniform(transition))
    }

    /// Re-configures the springs whose transition changed, keeping position
    /// and velocity so a spring mid-flight continues under the new physics
    /// rather than restarting.
    pub fn retune(&mut self, t: StateTransitions) {
        let retune = |spring: &mut Spring1D, t: Transition| {
            if spring.stiffness != t.stiffness || spring.damping != t.damping {
                spring.stiffness = t.stiffness;
                spring.damping = t.damping;
            }
        };
        retune(&mut self.hover, t.hover);
        retune(&mut self.focused, t.focused);
        retune(&mut self.selected, t.selected);
        retune(&mut self.pressed, t.pressed);
        retune(&mut self.disabled, t.disabled);
        retune(&mut self.value, t.value);
    }

    /// Updates all springs with the given delta time.
    ///
    /// # Returns
    ///
    /// `true` if any spring is still animating, `false` if all are at rest.
    pub fn update(&mut self, dt: f32) -> bool {
        let h = self.hover.update(dt);
        let f = self.focused.update(dt);
        let s = self.selected.update(dt);
        let p = self.pressed.update(dt);
        let d = self.disabled.update(dt);
        let v = self.value.update(dt);
        h || f || s || p || d || v
    }

    /// Sets target values based on current view state.
    ///
    /// Each boolean indicates whether that state is active. The springs
    /// will animate toward 1.0 for active states and 0.0 for inactive states.
    pub fn set_targets(
        &mut self,
        hovered: bool,
        focused: bool,
        selected: bool,
        pressed: bool,
        disabled: bool,
    ) {
        self.hover.set_target(if hovered { 1.0 } else { 0.0 });
        self.focused.set_target(if focused { 1.0 } else { 0.0 });
        self.selected.set_target(if selected { 1.0 } else { 0.0 });
        self.pressed.set_target(if pressed { 1.0 } else { 0.0 });
        self.disabled.set_target(if disabled { 1.0 } else { 0.0 });
    }

    /// Returns whether any animation is in progress.
    pub fn is_animating(&self) -> bool {
        self.hover.is_animating()
            || self.focused.is_animating()
            || self.selected.is_animating()
            || self.pressed.is_animating()
            || self.disabled.is_animating()
            || self.value.is_animating()
    }

    /// Immediately snaps all springs to their targets without animation.
    pub fn snap_to_targets(&mut self) {
        self.hover.snap_to_target();
        self.focused.snap_to_target();
        self.selected.snap_to_target();
        self.pressed.snap_to_target();
        self.disabled.snap_to_target();
        self.value.snap_to_target();
    }
}

impl Default for ViewAnimationState {
    fn default() -> Self {
        Self::uniform(Transition::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_starts_at_zero() {
        let state = ViewAnimationState::default();
        assert_eq!(state.hover.position(), 0.0);
        assert_eq!(state.focused.position(), 0.0);
        assert_eq!(state.selected.position(), 0.0);
        assert_eq!(state.pressed.position(), 0.0);
        assert_eq!(state.disabled.position(), 0.0);
    }

    #[test]
    fn set_targets_updates_spring_targets() {
        let mut state = ViewAnimationState::default();
        state.set_targets(true, false, true, false, false);

        assert_eq!(state.hover.target, 1.0);
        assert_eq!(state.focused.target, 0.0);
        assert_eq!(state.selected.target, 1.0);
        assert_eq!(state.pressed.target, 0.0);
        assert_eq!(state.disabled.target, 0.0);
    }

    #[test]
    fn update_animates_toward_target() {
        let mut state = ViewAnimationState::uniform(Transition::SNAPPY);
        state.set_targets(true, false, false, false, false);

        // Run several updates
        for _ in 0..30 {
            state.update(1.0 / 60.0);
        }

        // Should be close to 1.0
        assert!(state.hover.position() > 0.8, "hover should be near target");
        assert_eq!(state.focused.position(), 0.0, "focused should stay at 0");
    }

    #[test]
    fn is_animating_returns_true_while_moving() {
        let mut state = ViewAnimationState::uniform(Transition::SMOOTH);
        state.set_targets(true, false, false, false, false);

        assert!(state.is_animating());

        // Run until settled
        for _ in 0..1000 {
            if !state.update(1.0 / 60.0) {
                break;
            }
        }

        assert!(!state.is_animating());
    }

    #[test]
    fn snap_to_targets_immediately_settles() {
        let mut state = ViewAnimationState::default();
        state.set_targets(true, true, false, false, false);
        state.snap_to_targets();

        assert_eq!(state.hover.position(), 1.0);
        assert_eq!(state.focused.position(), 1.0);
        assert_eq!(state.selected.position(), 0.0);
        assert!(!state.is_animating());
    }

    #[test]
    fn per_state_transitions_configure_differently() {
        let state = ViewAnimationState::new(StateTransitions {
            hover: Transition::SMOOTH,
            focused: Transition::SNAPPY,
            selected: Transition::BOUNCY,
            pressed: Transition::INSTANT,
            disabled: Transition::GENTLE,
            value: Transition::SMOOTH,
        });

        assert_eq!(state.hover.stiffness, 630.0);
        assert_eq!(state.focused.stiffness, 1750.0);
        assert_eq!(state.selected.stiffness, 440.0);
        assert_eq!(state.pressed.stiffness, 15800.0);
        assert_eq!(state.disabled.stiffness, 250.0);
    }

    #[test]
    fn retune_changes_physics_but_keeps_motion() {
        let mut state = ViewAnimationState::uniform(Transition::SMOOTH);
        state.set_targets(true, false, false, false, false);
        for _ in 0..3 {
            state.update(1.0 / 60.0);
        }
        let position = state.hover.position();
        let velocity = state.hover.velocity;
        assert!(position > 0.0 && position < 1.0, "spring is mid-flight");

        state.retune(StateTransitions {
            hover: Transition::BOUNCY,
            ..StateTransitions::uniform(Transition::SMOOTH)
        });

        assert_eq!(state.hover.stiffness, Transition::BOUNCY.stiffness);
        assert_eq!(state.hover.damping, Transition::BOUNCY.damping);
        assert_eq!(state.hover.position(), position);
        assert_eq!(state.hover.velocity, velocity);
        assert_eq!(state.focused.stiffness, Transition::SMOOTH.stiffness);
    }

    #[test]
    fn update_returns_false_when_all_at_rest() {
        let mut state = ViewAnimationState::default();
        // No targets set, all at 0.0
        assert!(!state.update(1.0 / 60.0));
    }

    #[test]
    fn multiple_states_can_be_active() {
        let mut state = ViewAnimationState::uniform(Transition::SNAPPY);
        state.set_targets(true, true, true, false, false);

        // Run until settled
        for _ in 0..200 {
            if !state.update(1.0 / 60.0) {
                break;
            }
        }

        // Should be at or very near target
        assert!(
            state.hover.position() > 0.95,
            "hover: {}",
            state.hover.position()
        );
        assert!(
            state.focused.position() > 0.95,
            "focused: {}",
            state.focused.position()
        );
        assert!(
            state.selected.position() > 0.95,
            "selected: {}",
            state.selected.position()
        );
    }

    #[test]
    fn snap_works_with_multiple_active_states() {
        let mut state = ViewAnimationState::default();
        state.set_targets(true, true, false, false, false);
        state.snap_to_targets();

        assert_eq!(state.hover.position(), 1.0);
        assert_eq!(state.focused.position(), 1.0);
        assert_eq!(state.selected.position(), 0.0);
    }
}
