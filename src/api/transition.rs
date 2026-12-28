//! The spring a value moves on when its state changes.

use std::f32::consts::TAU;
use std::time::Duration;

/// The bounce nearest −1 a [`Transition`] keeps.
///
/// A bounce of −1 is a damping ratio of `1 / (1 + bounce)` = ∞, which has no
/// closed form to evaluate. `f32::EPSILON` above it the ratio is 2²³: finite,
/// and still a spring that all but stands still.
const MOST_DAMPED_BOUNCE: f32 = -1.0 + f32::EPSILON;

/// How a value moves from one state to another: a spring, described by how
/// long it takes and how much it bounces.
///
/// Every animated change in Lumina (hover, focus and press styles, presence,
/// size, screen and shared-element transitions) runs on one of these. The
/// spring is solved exactly, so a transition traces the same curve at any
/// frame rate, and a target that changes mid-flight carries on from the
/// position and velocity the value had.
///
/// # Duration and bounce
///
/// - **Duration** sets the speed: it is the period of the spring with its
///   damping taken away. Without bounce a value has 5% of its way left after
///   three quarters of the duration and 1.4% after all of it.
/// - **Bounce** sets the character. `0.0` arrives as fast as a spring can
///   without passing its target. Above zero the value overshoots and swings
///   back, more the nearer to `1.0`, which never settles. Below zero it
///   arrives more slowly and never overshoots.
///
/// A bounce outside that range clamps rather than fails: see
/// [`spring`](Self::spring).
///
/// # Examples
///
/// ```
/// use std::time::Duration;
///
/// use lumina::Transition;
///
/// // A preset
/// let snappy = Transition::SNAPPY;
///
/// // 200 ms with a slight overshoot
/// let custom = Transition::spring(Duration::from_millis(200), 0.2);
///
/// // The same spring from a physical stiffness and damping
/// let physical = Transition::stiffness_damping(custom.stiffness(), custom.damping());
/// assert!(physical.duration().abs_diff(custom.duration()) < Duration::from_micros(1));
/// assert!((physical.bounce() - 0.2).abs() < 1e-6);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transition {
    duration: Duration,
    bounce: f32,
}

impl Transition {
    /// A spring that takes `duration` and overshoots by `bounce`.
    ///
    /// These are the parameters SwiftUI and Flutter describe a spring with:
    /// its angular frequency is `2π / duration`, and its damping ratio is
    /// `1 − bounce`, or `1 / (1 + bounce)` for a negative bounce.
    ///
    /// A `duration` of zero is an [instant](Self::INSTANT) transition.
    /// `bounce` clamps to −1 (exclusive) through 1, and NaN is no bounce.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use lumina::Transition;
    ///
    /// // 150 ms, no overshoot
    /// let snappy = Transition::spring(Duration::from_millis(150), 0.0);
    /// assert_eq!(snappy, Transition::SNAPPY);
    ///
    /// // 300 ms, playful
    /// let bouncy = Transition::spring(Duration::from_millis(300), 0.3);
    /// assert_eq!(bouncy, Transition::BOUNCY);
    ///
    /// assert!(Transition::spring(Duration::ZERO, 0.0).is_instant());
    /// assert_eq!(Transition::spring(Duration::from_millis(300), 7.0).bounce(), 1.0);
    /// ```
    ///
    /// The time is a [`Duration`] and the bounce a bare number, so the two
    /// cannot change places, and two bare numbers (a stiffness and a damping,
    /// say) are not a spring:
    ///
    /// ```compile_fail,E0308
    /// use lumina::Transition;
    ///
    /// let stiff = Transition::spring(1750.0, 1.0);
    /// ```
    pub const fn spring(duration: Duration, bounce: f32) -> Self {
        Self {
            duration,
            bounce: if bounce.is_nan() {
                0.0
            } else {
                bounce.clamp(MOST_DAMPED_BOUNCE, 1.0)
            },
        }
    }

    /// The spring SwiftUI calls `spring(response:dampingFraction:)`.
    ///
    /// `response` is the [duration](Self::duration), and `damping_fraction`
    /// the [damping ratio](Self::damping_ratio): `1.0` does not overshoot,
    /// less bounces, more arrives slowly.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use lumina::Transition;
    ///
    /// let response = Duration::from_millis(300);
    /// assert_eq!(Transition::response(response, 1.0), Transition::spring(response, 0.0));
    /// assert_eq!(Transition::response(response, 0.75), Transition::spring(response, 0.25));
    /// ```
    pub fn response(response: Duration, damping_fraction: f32) -> Self {
        Self::spring(response, bounce_of(damping_fraction))
    }

    /// The spring of a unit mass on a `stiffness` with a `damping`
    /// coefficient: the force on it is `−stiffness·x − damping·v`. A spring
    /// given with a mass is this one with both numbers divided by the mass.
    ///
    /// A stiffness of zero or less has no period, and takes the longest
    /// duration there is: [`Duration::MAX`], which pulls on nothing a frame
    /// can show.
    ///
    /// ```
    /// use std::f32::consts::TAU;
    /// use std::time::Duration;
    ///
    /// use lumina::Transition;
    ///
    /// // Critical damping is 2·√stiffness.
    /// let spring = Transition::stiffness_damping(400.0, 40.0);
    /// assert_eq!(spring.bounce(), 0.0);
    ///
    /// let period = Duration::from_secs_f32(TAU / 20.0);
    /// assert!(spring.duration().abs_diff(period) < Duration::from_micros(1));
    /// ```
    pub fn stiffness_damping(stiffness: f32, damping: f32) -> Self {
        let angular_frequency = stiffness.max(0.0).sqrt();
        let period = TAU / angular_frequency;
        Self::spring(
            // Only a period past a `Duration`'s range fails: the infinite one
            // of a spring with no frequency.
            Duration::try_from_secs_f32(period).unwrap_or(Duration::MAX),
            bounce_of(damping / (2.0 * angular_frequency)),
        )
    }

    /// The duration; zero for an instant transition.
    pub const fn duration(self) -> Duration {
        self.duration
    }

    /// The bounce: zero for none, up to 1 for more overshoot, down toward −1
    /// for a slower arrival without any.
    pub const fn bounce(self) -> f32 {
        self.bounce
    }

    /// Whether the transition takes no time: its value is at the target the
    /// moment it is asked for.
    pub const fn is_instant(self) -> bool {
        self.duration.is_zero()
    }

    /// The damping ratio: 1 is critical damping, less overshoots, more is
    /// overdamped. SwiftUI's `dampingFraction`.
    pub fn damping_ratio(self) -> f32 {
        if self.bounce < 0.0 {
            1.0 / (1.0 + self.bounce)
        } else {
            1.0 - self.bounce
        }
    }

    /// The stiffness that moves a unit mass this way; infinite for an instant
    /// transition.
    pub fn stiffness(self) -> f32 {
        self.angular_frequency().powi(2)
    }

    /// The damping coefficient that goes with [`stiffness`](Self::stiffness)
    /// on a unit mass.
    pub fn damping(self) -> f32 {
        2.0 * self.damping_ratio() * self.angular_frequency()
    }

    /// The undamped angular frequency in radians per second; infinite for an
    /// instant transition.
    pub(crate) fn angular_frequency(self) -> f32 {
        TAU / self.duration.as_secs_f32()
    }

    /// No animation: the value is at its target at once.
    ///
    /// Good for: Reduced motion, immediate feedback, disabled states.
    pub const INSTANT: Self = Self::spring(Duration::ZERO, 0.0);

    /// Quick, snappy transition with no overshoot.
    ///
    /// Good for: Button presses, hover states, quick feedback.
    /// Duration: 150 ms
    pub const SNAPPY: Self = Self::spring(Duration::from_millis(150), 0.0);

    /// Smooth, relaxed transition with no overshoot.
    ///
    /// Good for: Hover fades, subtle state changes.
    /// Duration: 250 ms
    pub const SMOOTH: Self = Self::spring(Duration::from_millis(250), 0.0);

    /// Bouncy transition that overshoots by about 5%.
    ///
    /// Good for: Playful UI, attention-grabbing elements.
    /// Duration: 300 ms
    pub const BOUNCY: Self = Self::spring(Duration::from_millis(300), 0.3);

    /// Gentle, slow transition.
    ///
    /// Good for: Background color changes, ambient effects.
    /// Duration: 400 ms
    pub const GENTLE: Self = Self::spring(Duration::from_millis(400), 0.0);
}

impl Default for Transition {
    fn default() -> Self {
        Self::SMOOTH
    }
}

/// The bounce of a damping ratio: the inverse of
/// [`Transition::damping_ratio`].
fn bounce_of(damping_ratio: f32) -> f32 {
    if damping_ratio > 1.0 {
        1.0 / damping_ratio - 1.0
    } else {
        1.0 - damping_ratio
    }
}

/// One transition per interaction spring of a view.
///
/// Produced by resolving a view's declared transitions against the ambient
/// default (see `InteractiveStyles::state_transitions`), and consumed by the
/// per-view animation state that drives the springs.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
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

    /// Returns a modified copy of these state transitions by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    #[test]
    fn presets_are_their_durations_and_bounces() {
        let presets = [
            (Transition::INSTANT, Duration::ZERO, 0.0),
            (Transition::SNAPPY, ms(150), 0.0),
            (Transition::SMOOTH, ms(250), 0.0),
            (Transition::BOUNCY, ms(300), 0.3),
            (Transition::GENTLE, ms(400), 0.0),
        ];
        for (preset, duration, bounce) in presets {
            assert_eq!((preset.duration(), preset.bounce()), (duration, bounce));
        }
    }

    #[test]
    fn default_is_smooth() {
        assert_eq!(Transition::default(), Transition::SMOOTH);
    }

    #[test]
    fn only_a_zero_duration_is_instant() {
        assert!(Transition::INSTANT.is_instant());
        assert!(Transition::spring(Duration::ZERO, 0.4).is_instant());
        assert!(!Transition::spring(Duration::from_nanos(1), 0.0).is_instant());
        assert!(!Transition::SNAPPY.is_instant());
    }

    #[test]
    fn the_longest_duration_pulls_on_nothing() {
        let longest = Transition::spring(Duration::MAX, 0.0);
        assert_eq!(longest.duration(), Duration::MAX);
        // Its period is 1.8e19 s. The stiffness is not zero, but times any
        // displacement an f32 holds it is an acceleration no step adds up.
        assert!(longest.stiffness() > 0.0 && longest.stiffness() < 1e-36);
        assert!(longest.damping() > 0.0 && longest.damping() < 1e-18);
    }

    #[test]
    fn bounce_clamps_to_its_range() {
        assert_eq!(Transition::spring(ms(300), 1.5).bounce(), 1.0);
        assert_eq!(Transition::spring(ms(300), f32::INFINITY).bounce(), 1.0);
        assert_eq!(Transition::spring(ms(300), f32::NAN).bounce(), 0.0);
        for bounce in [-1.0, -3.0, f32::NEG_INFINITY] {
            let most_damped = Transition::spring(ms(300), bounce);
            assert_eq!(most_damped.bounce(), MOST_DAMPED_BOUNCE);
            assert!(most_damped.damping_ratio().is_finite());
            assert!(most_damped.damping().is_finite());
        }
    }

    #[test]
    fn bounce_maps_to_the_damping_ratio() {
        assert_eq!(Transition::spring(ms(300), 0.0).damping_ratio(), 1.0);
        assert_eq!(Transition::spring(ms(300), 0.25).damping_ratio(), 0.75);
        assert_eq!(Transition::spring(ms(300), 1.0).damping_ratio(), 0.0);
        assert_eq!(Transition::spring(ms(300), -0.5).damping_ratio(), 2.0);
        assert_eq!(Transition::spring(ms(300), -0.75).damping_ratio(), 4.0);
    }

    #[test]
    fn response_is_duration_and_damping_ratio() {
        for (response, fraction) in [
            (ms(150), 1.0),
            (ms(350), 0.85),
            (ms(500), 0.5),
            (ms(200), 2.0),
            (ms(1000), 4.0),
        ] {
            let transition = Transition::response(response, fraction);
            assert_eq!(transition.duration(), response);
            assert_eq!(transition.damping_ratio(), fraction, "fraction {fraction}");
        }
        // No damping at all is the bounciest spring; more than any spring has
        // is the most damped one.
        assert_eq!(Transition::response(ms(300), 0.0).bounce(), 1.0);
        assert_eq!(Transition::response(ms(300), -2.0).bounce(), 1.0);
        assert_eq!(
            Transition::response(ms(300), f32::INFINITY).bounce(),
            MOST_DAMPED_BOUNCE
        );
        assert_eq!(Transition::response(ms(300), f32::NAN).bounce(), 0.0);
    }

    #[test]
    fn stiffness_and_damping_are_the_unit_mass_spring() {
        // ω = 2π / 0.25 s, critically damped: k = ω², c = 2ω.
        let omega = TAU / 0.25;
        assert!((Transition::SMOOTH.stiffness() - omega * omega).abs() < 1e-3);
        assert!((Transition::SMOOTH.damping() - 2.0 * omega).abs() < 1e-4);
        assert_eq!(Transition::INSTANT.stiffness(), f32::INFINITY);
    }

    #[test]
    fn stiffness_damping_round_trips() {
        for transition in [
            Transition::SNAPPY,
            Transition::BOUNCY,
            Transition::spring(ms(600), 0.8),
            Transition::spring(ms(400), -0.5),
            Transition::spring(ms(1500), -0.9),
        ] {
            let back = Transition::stiffness_damping(transition.stiffness(), transition.damping());
            let (duration, bounce) = (transition.duration(), transition.bounce());
            // A period worked out in f32 comes back within a few parts in
            // ten million of the duration it started as.
            assert!(
                back.duration().abs_diff(duration) < duration / 100_000,
                "{transition:?} came back as {back:?}"
            );
            assert!(
                (back.bounce() - bounce).abs() < 1e-5,
                "{transition:?} came back as {back:?}"
            );
        }
    }

    #[test]
    fn a_stiffness_that_cannot_pull_takes_the_longest_duration() {
        for stiffness in [0.0, -40.0, f32::NAN] {
            let transition = Transition::stiffness_damping(stiffness, 10.0);
            assert_eq!(
                transition.duration(),
                Duration::MAX,
                "stiffness {stiffness}"
            );
            assert!(transition.bounce().is_finite(), "stiffness {stiffness}");
        }
    }

    #[test]
    fn a_stiffness_past_any_period_is_instant() {
        // A period under half a nanosecond is no time at all.
        assert!(Transition::stiffness_damping(1e22, 2e11).is_instant());
    }
}
