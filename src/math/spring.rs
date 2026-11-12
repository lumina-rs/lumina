//! Springs, solved exactly.
//!
//! A damped spring's motion has a closed form, so nothing here integrates:
//! [`spring_step`] evaluates where a spring is `dt` later from where it is
//! now. Two steps of `dt` land where one step of `2·dt` does, so a spring
//! traces one curve at any frame rate, and a target that changes mid-flight
//! carries on from the position and velocity the spring had.
//!
//! A spring is described by a [`Transition`]: how long it takes and how much
//! it bounces.
//!
//! # Choosing Between 1D and 2D Springs
//!
//! - Use [`Spring`] (2D) for positions and sizes in pixels, where X and Y
//!   move together
//! - Use [`Spring1D`] or [`spring_step`] for independent scalar animations:
//!   - Opacity/alpha fades
//!   - Scale animations
//!   - Single-axis movement
//!   - Rotation angles
//!
//! # Example: Menu Item Animation
//!
//! ```
//! use lumina::Transition;
//! use lumina::math::{Spring1D, spring_step};
//!
//! let dt = 1.0 / 60.0;
//!
//! // Struct-based approach for persistent animations
//! let mut scale_spring = Spring1D::new(1.0).configure(Transition::SNAPPY);
//! scale_spring.set_target(1.2); // Grow on hover
//!
//! // In update loop
//! scale_spring.update(dt);
//! let scale = scale_spring.position();
//! assert!(scale > 1.0 && scale < 1.2);
//!
//! // Function-based approach for state kept elsewhere
//! let (opacity, velocity) = spring_step(0.0, 0.0, 1.0, Transition::SMOOTH, dt);
//! assert!(opacity > 0.0 && velocity > 0.0);
//! ```

use glam::Vec2;

use crate::api::Transition;

/// A [`Spring`] nearer its target than this, in pixels, and slower than
/// [`SETTLE_SPEED`] has no motion left to see, and lands.
const SETTLE_DISTANCE: f32 = 0.5;

/// The speed, in pixels per second, under which a [`Spring`] within
/// [`SETTLE_DISTANCE`] lands: a quarter of a pixel per frame at 60 Hz.
const SETTLE_SPEED: f32 = 15.0;

/// A [`Spring1D`] this near its target, and moving this slowly per second,
/// is at rest. A thousandth of a progress value or of a pixel is past what
/// either can show.
const REST_1D: f32 = 0.001;

/// What a [`Spring`] within this of its target, in pixels and in pixels per
/// second, reports as at rest.
const REST_2D: f32 = 0.01;

/// Where a spring is `dt` seconds later.
///
/// The exact solution of the damped spring `x'' = −ω²·x − 2ζω·x'` about
/// `target`, evaluated `dt` after the state `(current, velocity)`. Because it
/// is exact, stepping by any split of an interval lands where one step over
/// the whole interval does: the result depends on how much time passed, never
/// on how many frames it was cut into. For a spring that also knows when it
/// has come to rest, use [`Spring1D`].
///
/// # Arguments
/// * `current` - Current position
/// * `velocity` - Current velocity, per second
/// * `target` - Position the spring pulls toward
/// * `transition` - The spring's duration and bounce
/// * `dt` - Time to advance, in seconds
///
/// # Returns
/// A tuple of `(new_position, new_velocity)`.
///
/// An [instant](Transition::INSTANT) transition is at its target whatever
/// `dt` is. Otherwise a `dt` of zero, below zero or NaN moves nothing. State
/// too large to evolve in `f32` lands on the target at rest.
///
/// # Example
///
/// ```
/// use lumina::Transition;
/// use lumina::math::spring_step;
///
/// let target = 100.0;
///
/// // Half a second in thirty frames...
/// let (mut position, mut velocity) = (0.0, 0.0);
/// for _ in 0..30 {
///     (position, velocity) =
///         spring_step(position, velocity, target, Transition::SMOOTH, 1.0 / 60.0);
/// }
/// assert!((position - target).abs() < 0.01, "arrived");
///
/// // ...is half a second in one step.
/// let (in_one_step, _) = spring_step(0.0, 0.0, target, Transition::SMOOTH, 0.5);
/// assert!((position - in_one_step).abs() < 0.01);
/// ```
pub fn spring_step(
    current: f32,
    velocity: f32,
    target: f32,
    transition: Transition,
    dt: f32,
) -> (f32, f32) {
    if transition.is_instant() {
        return (target, 0.0);
    }
    if dt.is_nan() || dt <= 0.0 {
        return (current, velocity);
    }

    let omega = transition.angular_frequency();
    let zeta = transition.damping_ratio();
    let (c, s) = decayed_cos_sin(omega, zeta, dt);

    // The state-transition matrix of the spring, applied to the displacement
    // from the target and its velocity.
    let displacement = current - target;
    let damping = zeta * omega * s;
    let position = target + (c + damping) * displacement + s * velocity;
    let velocity = -omega * omega * s * displacement + (c - damping) * velocity;

    if position.is_finite() && velocity.is_finite() {
        (position, velocity)
    } else {
        // Only a frequency or a state past f32's range gets here, and what a
        // spring that fast does in any time at all is arrive.
        (target, 0.0)
    }
}

/// The two functions every damped spring is built from, at time `t`:
/// `e^(−ζωt)·cos(ω_d·t)` and `e^(−ζωt)·sin(ω_d·t) / ω_d`, where
/// `ω_d = ω·√(1 − ζ²)` is the frequency the damped spring rings at.
///
/// Past critical damping `ω_d` is imaginary and the pair turns into
/// `cosh` and `sinh`, written here as decaying exponentials because the
/// hyperbolic functions overflow long before their product with the decay
/// stops being a small number.
fn decayed_cos_sin(omega: f32, zeta: f32, t: f32) -> (f32, f32) {
    let detuning = 1.0 - zeta * zeta;
    let rate = omega * detuning.abs().sqrt();

    if rate == 0.0 {
        // Critical damping, where sin(ω_d·t) / ω_d is at its limit `t`; a
        // spring with no frequency at all has the same limit.
        let decay = (-zeta * omega * t).exp();
        (decay, decay * t)
    } else if detuning > 0.0 {
        let decay = (-zeta * omega * t).exp();
        let (sin, cos) = (rate * t).sin_cos();
        (decay * cos, decay * sin / rate)
    } else {
        // The slow root is −ω·(ζ − √(ζ² − 1)), a difference that cancels for
        // heavy damping; its conjugate form does not. The fast root sits
        // 2·rate below it, and `exp_m1` keeps what the two have in common
        // when they nearly coincide.
        let slow = (-omega / (zeta + (-detuning).sqrt()) * t).exp();
        let fast_over_slow = (-2.0 * rate * t).exp_m1();
        (
            slow * (2.0 + fast_over_slow) / 2.0,
            slow * -fast_over_slow / (2.0 * rate),
        )
    }
}

/// A damped 2D spring for positions and sizes in pixels.
///
/// Each axis is its own exact spring ([`spring_step`]); within half a pixel
/// of the target and slow enough, the spring lands.
#[derive(Debug, Clone)]
pub struct Spring {
    /// Current position
    pub current: Vec2,
    /// Target position
    pub target: Vec2,
    /// Current velocity, per second
    pub velocity: Vec2,
    /// The spring's duration and bounce
    pub transition: Transition,
}

impl Spring {
    /// Creates a new spring at rest at the given position, moving as
    /// [`Transition::default`] does.
    pub fn new(position: Vec2) -> Self {
        Self {
            current: position,
            target: position,
            velocity: Vec2::ZERO,
            transition: Transition::default(),
        }
    }

    /// Sets the spring's duration and bounce.
    pub fn configure(mut self, transition: Transition) -> Self {
        self.transition = transition;
        self
    }

    /// Sets the target position, interrupting any ongoing animation.
    pub fn set_target(&mut self, target: Vec2) {
        self.target = target;
    }

    /// Advances the spring by `dt` seconds.
    ///
    /// # Returns
    /// `true` if the spring is still animating, `false` if at rest
    pub fn update(&mut self, dt: f32) -> bool {
        if self.is_animating() {
            let step = |current, velocity, target| {
                spring_step(current, velocity, target, self.transition, dt)
            };
            let (x, vx) = step(self.current.x, self.velocity.x, self.target.x);
            let (y, vy) = step(self.current.y, self.velocity.y, self.target.y);
            self.current = Vec2::new(x, y);
            self.velocity = Vec2::new(vx, vy);
        }

        let settled = (self.target - self.current).length() < SETTLE_DISTANCE
            && self.velocity.length() < SETTLE_SPEED;
        if settled {
            self.current = self.target;
            self.velocity = Vec2::ZERO;
        }
        !settled
    }

    /// Returns the current interpolated position.
    pub fn position(&self) -> Vec2 {
        self.current
    }

    /// Returns whether the spring is currently animating.
    pub fn is_animating(&self) -> bool {
        (self.target - self.current).length() >= REST_2D || self.velocity.length() >= REST_2D
    }
}

impl Default for Spring {
    fn default() -> Self {
        Self::new(Vec2::ZERO)
    }
}

/// A damped 1D spring for smooth, interruptible scalar animations.
///
/// Use this for animating single values like opacity, scale, rotation, or
/// single-axis position. For 2D position animations, use [`Spring`] instead.
///
/// # Example
///
/// ```
/// use lumina::Transition;
/// use lumina::math::Spring1D;
///
/// // A spring for an opacity, with a snappier response than the default
/// let mut opacity = Spring1D::new(0.0).configure(Transition::SNAPPY);
/// opacity.set_target(1.0); // Fade in
///
/// // In update loop
/// while opacity.update(1.0 / 60.0) {
///     // opacity.position() smoothly approaches 1.0
/// }
/// assert_eq!(opacity.position(), 1.0);
/// ```
#[derive(Debug, Clone)]
pub struct Spring1D {
    /// Current position
    pub current: f32,
    /// Target position
    pub target: f32,
    /// Current velocity, per second
    pub velocity: f32,
    /// The spring's duration and bounce
    pub transition: Transition,
}

impl Spring1D {
    /// Creates a new 1D spring at rest at the given position, moving as
    /// [`Transition::default`] does.
    pub fn new(position: f32) -> Self {
        Self {
            current: position,
            target: position,
            velocity: 0.0,
            transition: Transition::default(),
        }
    }

    /// Sets the spring's duration and bounce.
    pub fn configure(mut self, transition: Transition) -> Self {
        self.transition = transition;
        self
    }

    /// Sets the initial velocity.
    ///
    /// This is useful to give the spring momentum at the start of an animation,
    /// avoiding the slow acceleration phase of a spring starting from rest.
    ///
    /// # Arguments
    /// * `velocity` - Initial velocity (positive = toward target if target > current)
    pub fn with_velocity(mut self, velocity: f32) -> Self {
        self.velocity = velocity;
        self
    }

    /// Sets the target position, interrupting any ongoing animation.
    pub fn set_target(&mut self, target: f32) {
        self.target = target;
    }

    /// Jams the current position — e.g. driven directly by a drag — leaving
    /// target and velocity untouched. The next [`update`](Self::update) springs
    /// from here toward the target.
    pub fn set_position(&mut self, position: f32) {
        self.current = position;
    }

    /// Seeds the velocity mid-flight — e.g. the fling velocity at the end of a
    /// drag, so a fast flick carries its momentum into the release animation.
    /// The builder-time equivalent is [`with_velocity`](Self::with_velocity).
    pub fn set_velocity(&mut self, velocity: f32) {
        self.velocity = velocity;
    }

    /// Advances the spring by `dt` seconds.
    ///
    /// # Returns
    /// `true` if the spring is still animating, `false` if at rest
    pub fn update(&mut self, dt: f32) -> bool {
        if self.is_animating() {
            (self.current, self.velocity) = spring_step(
                self.current,
                self.velocity,
                self.target,
                self.transition,
                dt,
            );
        }

        let animating = self.is_animating();
        if !animating {
            self.snap_to_target();
        }
        animating
    }

    /// Returns the current position.
    #[inline]
    pub fn position(&self) -> f32 {
        self.current
    }

    /// Returns whether the spring is currently animating.
    pub fn is_animating(&self) -> bool {
        (self.current - self.target).abs() >= REST_1D || self.velocity.abs() >= REST_1D
    }

    /// Immediately snaps to the target position without animation.
    pub fn snap_to_target(&mut self) {
        self.current = self.target;
        self.velocity = 0.0;
    }
}

impl Default for Spring1D {
    fn default() -> Self {
        Self::new(0.0)
    }
}

#[cfg(test)]
mod reference;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests;

#[cfg(test)]
mod tests;
