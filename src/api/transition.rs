//! Configuration for style transitions between interaction states.

use std::f32::consts::PI;

/// Configuration for style transitions between states.
///
/// Transitions define how visual properties animate when interaction state changes
/// (hover, focus, press, etc.). Lumina uses spring physics for natural-feeling
/// animations rather than fixed-duration easing curves.
///
/// # Spring Physics
///
/// - **Stiffness** controls how quickly the spring reaches its target. Higher values
///   mean faster transitions. Derived from response time: `stiffness = (2π / response)²`
/// - **Damping** controls overshoot. A value of 1.0 is "critically damped" (no overshoot),
///   values below 1.0 allow bounce, values above 1.0 are overdamped (sluggish).
///
/// # Examples
///
/// ```ignore
/// use lumina::Transition;
///
/// // Use a preset
/// let snappy = Transition::SNAPPY;  // ~150ms response
///
/// // Specify response time in seconds (recommended)
/// let custom = Transition::response(0.2, 0.8);  // 200ms with slight bounce
///
/// // Or use raw spring parameters if you know what you're doing
/// let raw = Transition::spring(1750.0, 1.0);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    /// Spring stiffness (higher = faster). Derived from response time.
    pub stiffness: f32,
    /// Spring damping ratio. 1.0 = critically damped (no overshoot),
    /// <1.0 = underdamped (bouncy), >1.0 = overdamped (sluggish).
    pub damping: f32,
}

impl Transition {
    /// Creates a spring-based transition with raw spring parameters.
    ///
    /// Prefer [`Transition::response`] for more intuitive control.
    ///
    /// # Arguments
    ///
    /// * `stiffness` - Spring stiffness (higher = faster).
    /// * `damping` - Damping ratio. 1.0 = no overshoot, <1.0 = bouncy.
    #[inline]
    pub const fn spring(stiffness: f32, damping: f32) -> Self {
        Self { stiffness, damping }
    }

    /// Creates a spring transition with a target response time.
    ///
    /// This is the recommended way to create custom transitions. The response
    /// time is how long it takes for the spring to reach ~63% of its target
    /// (one time constant). The actual settling time is roughly 3-4x this value.
    ///
    /// Uses Apple's formula: `stiffness = (2π / response_seconds)²`
    ///
    /// # Arguments
    ///
    /// * `response_seconds` - Target response time in seconds (e.g., 0.15 for 150ms)
    /// * `damping` - Damping ratio. 1.0 = no overshoot, <1.0 = bouncy.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// // A snappy 150ms animation with no bounce
    /// let snappy = Transition::response(0.15, 1.0);
    ///
    /// // A playful 300ms animation with bounce
    /// let bouncy = Transition::response(0.3, 0.7);
    /// ```
    #[inline]
    pub fn response(response_seconds: f32, damping: f32) -> Self {
        let omega = 2.0 * PI / response_seconds;
        Self {
            stiffness: omega * omega,
            damping,
        }
    }

    /// Instant transition (effectively no animation).
    ///
    /// Good for: Immediate feedback, disabled states.
    /// Response time: ~50ms
    pub const INSTANT: Self = Self::spring(15800.0, 1.0);

    /// Quick, snappy transition with no overshoot.
    ///
    /// Good for: Button presses, hover states, quick feedback.
    /// Response time: ~150ms
    pub const SNAPPY: Self = Self::spring(1750.0, 1.0);

    /// Smooth, relaxed transition with no overshoot.
    ///
    /// Good for: Hover fades, subtle state changes.
    /// Response time: ~250ms
    pub const SMOOTH: Self = Self::spring(630.0, 1.0);

    /// Bouncy transition with slight overshoot.
    ///
    /// Good for: Playful UI, attention-grabbing elements.
    /// Response time: ~300ms
    pub const BOUNCY: Self = Self::spring(440.0, 0.7);

    /// Gentle, slow transition.
    ///
    /// Good for: Background color changes, ambient effects.
    /// Response time: ~400ms
    pub const GENTLE: Self = Self::spring(250.0, 1.0);
}

impl Default for Transition {
    fn default() -> Self {
        Self::SMOOTH
    }
}

/// One transition per interaction spring of a view.
///
/// Produced by resolving a view's declared transitions against the ambient
/// default (see `InteractiveStyles::state_transitions`), and consumed by the
/// per-view animation state that drives the springs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StateTransitions {
    /// Spring toward the hovered state.
    pub hover: Transition,
    /// Spring toward the focused state.
    pub focused: Transition,
    /// Spring toward the selected state.
    pub selected: Transition,
    /// Spring toward the pressed state.
    pub pressed: Transition,
    /// Spring toward the disabled state.
    pub disabled: Transition,
    /// Spring for the generic 0–1 `value` channel.
    pub value: Transition,
}

impl StateTransitions {
    /// The same transition for every spring.
    pub const fn uniform(transition: Transition) -> Self {
        Self {
            hover: transition,
            focused: transition,
            selected: transition,
            pressed: transition,
            disabled: transition,
            value: transition,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_have_expected_values() {
        // INSTANT: ~50ms response
        assert_eq!(Transition::INSTANT.stiffness, 15800.0);
        assert_eq!(Transition::INSTANT.damping, 1.0);

        // SNAPPY: ~150ms response
        assert_eq!(Transition::SNAPPY.stiffness, 1750.0);
        assert_eq!(Transition::SNAPPY.damping, 1.0);

        // SMOOTH: ~250ms response
        assert_eq!(Transition::SMOOTH.stiffness, 630.0);
        assert_eq!(Transition::SMOOTH.damping, 1.0);

        // BOUNCY: ~300ms response
        assert_eq!(Transition::BOUNCY.stiffness, 440.0);
        assert_eq!(Transition::BOUNCY.damping, 0.7);

        // GENTLE: ~400ms response
        assert_eq!(Transition::GENTLE.stiffness, 250.0);
        assert_eq!(Transition::GENTLE.damping, 1.0);
    }

    #[test]
    fn default_is_smooth() {
        assert_eq!(Transition::default(), Transition::SMOOTH);
    }

    #[test]
    fn spring_constructor_works() {
        let t = Transition::spring(250.0, 0.8);
        assert_eq!(t.stiffness, 250.0);
        assert_eq!(t.damping, 0.8);
    }

    #[test]
    fn response_constructor_calculates_stiffness() {
        // response(0.15, 1.0) should give stiffness ≈ 1754
        let t = Transition::response(0.15, 1.0);
        assert!((t.stiffness - 1754.0).abs() < 1.0);
        assert_eq!(t.damping, 1.0);

        // response(0.25, 0.8) should give stiffness ≈ 631
        let t = Transition::response(0.25, 0.8);
        assert!((t.stiffness - 631.0).abs() < 1.0);
        assert_eq!(t.damping, 0.8);
    }

    #[test]
    fn response_matches_presets() {
        // Verify the formula matches what we expect for each preset
        // INSTANT has larger rounding due to high stiffness (15791 vs 15800)
        let epsilon = 10.0;

        let instant = Transition::response(0.05, 1.0);
        assert!((instant.stiffness - Transition::INSTANT.stiffness).abs() < epsilon);

        let snappy = Transition::response(0.15, 1.0);
        assert!((snappy.stiffness - Transition::SNAPPY.stiffness).abs() < epsilon);

        let smooth = Transition::response(0.25, 1.0);
        assert!((smooth.stiffness - Transition::SMOOTH.stiffness).abs() < epsilon);

        let bouncy = Transition::response(0.30, 0.7);
        assert!((bouncy.stiffness - Transition::BOUNCY.stiffness).abs() < epsilon);

        let gentle = Transition::response(0.40, 1.0);
        assert!((gentle.stiffness - Transition::GENTLE.stiffness).abs() < epsilon);
    }
}
