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
mod reference {
    use crate::api::Transition;

    /// Where the displacement `x0`, moving at `v0`, is `t` seconds later: the
    /// textbook solution of `x'' = −ω²·x − 2ζω·x'` in each damping regime,
    /// in `f64`, written without anything [`spring_step`](super::spring_step)
    /// is built from.
    pub fn displacement_after(transition: Transition, x0: f64, v0: f64, t: f64) -> (f64, f64) {
        let omega = std::f64::consts::TAU / f64::from(transition.duration());
        let zeta = f64::from(transition.damping_ratio());
        if zeta < 1.0 {
            let ringing = omega * (1.0 - zeta * zeta).sqrt();
            let (a, b) = (x0, (v0 + zeta * omega * x0) / ringing);
            let decay = (-zeta * omega * t).exp();
            let (sin, cos) = (ringing * t).sin_cos();
            (
                decay * (a * cos + b * sin),
                decay
                    * ((b * ringing - zeta * omega * a) * cos
                        - (a * ringing + zeta * omega * b) * sin),
            )
        } else if zeta == 1.0 {
            let b = v0 + omega * x0;
            let decay = (-omega * t).exp();
            (decay * (x0 + b * t), decay * (b - omega * (x0 + b * t)))
        } else {
            let root = (zeta * zeta - 1.0).sqrt();
            let (slow, fast) = (-omega * (zeta - root), -omega * (zeta + root));
            let a = (v0 - fast * x0) / (slow - fast);
            let b = x0 - a;
            let (slow_decay, fast_decay) = ((slow * t).exp(), (fast * t).exp());
            (
                a * slow_decay + b * fast_decay,
                a * slow * slow_decay + b * fast * fast_decay,
            )
        }
    }

    /// The frame rates a spring has to trace one curve at.
    pub const FRAME_RATES: [u32; 5] = [20, 30, 60, 120, 240];
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::reference::{FRAME_RATES, displacement_after};
    use super::*;
    use proptest::prelude::*;

    /// Any spring a caller can describe that moves in a time worth testing:
    /// 50 ms to 2 s, from heavily overdamped to undamped.
    fn transitions() -> impl Strategy<Value = Transition> {
        (0.05_f32..2.0, -0.95_f32..=1.0)
            .prop_map(|(duration, bounce)| Transition::spring(duration, bounce))
    }

    proptest! {
        #[test]
        fn spring_step_is_finite_for_any_spring_and_time(
            current in -1e30_f32..1e30,
            velocity in -1e30_f32..1e30,
            target in -1e30_f32..1e30,
            duration in any::<f32>(),
            bounce in any::<f32>(),
            dt in any::<f32>(),
        ) {
            let transition = Transition::spring(duration, bounce);
            let (position, velocity) = spring_step(current, velocity, target, transition, dt);
            prop_assert!(position.is_finite(), "position {position} from {transition:?} over {dt} s");
            prop_assert!(velocity.is_finite(), "velocity {velocity} from {transition:?} over {dt} s");
        }

        /// The property the closed form exists for: however an interval is
        /// cut into frames, the spring ends it in the same place.
        #[test]
        fn one_step_lands_where_many_do(
            transition in transitions(),
            start in -1000.0_f32..1000.0,
            velocity in -5000.0_f32..5000.0,
            target in -1000.0_f32..1000.0,
            dt in 0.001_f32..0.5,
            frames in 2_u8..=24,
        ) {
            let (whole, whole_velocity) = spring_step(start, velocity, target, transition, dt);
            let (mut position, mut speed) = (start, velocity);
            for _ in 0..frames {
                (position, speed) =
                    spring_step(position, speed, target, transition, dt / f32::from(frames));
            }

            // Each step rounds to f32, a few parts in 10⁷ of the motion's
            // scale; 24 of them stay well inside one part in 10⁴.
            let omega = transition.angular_frequency();
            let scale = (start - target).abs() + velocity.abs() / omega + 1.0;
            prop_assert!(
                (position - whole).abs() < 1e-4 * scale,
                "{frames} frames reach {position}, one step {whole} ({transition:?}, {dt} s)"
            );
            prop_assert!(
                (speed - whole_velocity).abs() < 1e-4 * scale * omega,
                "{frames} frames move at {speed}, one step {whole_velocity} ({transition:?}, {dt} s)"
            );
        }

        #[test]
        fn spring_step_traces_the_closed_form_at_every_frame_rate(
            transition in transitions(),
            start in -1000.0_f32..1000.0,
            velocity in -5000.0_f32..5000.0,
            target in -1000.0_f32..1000.0,
        ) {
            let omega = transition.angular_frequency();
            let scale = (start - target).abs() + velocity.abs() / omega + 1.0;
            for fps in FRAME_RATES {
                let dt = 1.0 / fps as f32;
                let (mut position, mut speed) = (start, velocity);
                for frame in 1..=fps {
                    (position, speed) = spring_step(position, speed, target, transition, dt);
                    let (expected, expected_speed) = displacement_after(
                        transition,
                        f64::from(start - target),
                        f64::from(velocity),
                        f64::from(frame) / f64::from(fps),
                    );
                    // f32 rounding carried through up to 240 steps.
                    prop_assert!(
                        (f64::from(position - target) - expected).abs() < 1e-4 * f64::from(scale),
                        "{fps} fps, frame {frame}: at {position}, the curve is at {}",
                        expected + f64::from(target)
                    );
                    prop_assert!(
                        (f64::from(speed) - expected_speed).abs() < 1e-4 * f64::from(scale * omega),
                        "{fps} fps, frame {frame}: moving at {speed}, the curve at {expected_speed}"
                    );
                }
            }
        }

        #[test]
        fn spring_step_converges_to_target(
            duration in 0.05_f32..1.0,
            bounce in -0.5_f32..0.5,
        ) {
            let target = 100.0;
            let transition = Transition::spring(duration, bounce);
            for fps in FRAME_RATES {
                let dt = 1.0 / fps as f32;
                let (mut pos, mut vel) = (0.0_f32, 0.0_f32);
                for _ in 0..5 * fps {
                    (pos, vel) = spring_step(pos, vel, target, transition, dt);
                }
                prop_assert!(
                    (pos - target).abs() < 1.0,
                    "spring did not converge at {fps}fps: pos={pos}, target={target}, {transition:?}"
                );
            }
        }

        #[test]
        fn spring1d_is_finite_whatever_it_is_configured_with(
            start in -1e6_f32..1e6,
            target in -1e6_f32..1e6,
            duration in any::<f32>(),
            bounce in any::<f32>(),
        ) {
            let mut spring = Spring1D::new(start).configure(Transition::spring(duration, bounce));
            spring.set_target(target);
            for _ in 0..60 {
                spring.update(1.0 / 60.0);
            }
            prop_assert!(spring.position().is_finite(), "Spring1D position is not finite");
            prop_assert!(spring.velocity.is_finite(), "Spring1D velocity is not finite");
        }

        #[test]
        fn critically_damped_spring1d_never_overshoots(
            start in -1000.0_f32..1000.0,
            target in -1000.0_f32..1000.0,
            duration in 0.05_f32..2.0,
            fps in prop::sample::select(FRAME_RATES.to_vec()),
        ) {
            // Critical damping is the fastest approach that never passes the
            // target: from rest, every sample is nearer than the last.
            let mut spring = Spring1D::new(start).configure(Transition::spring(duration, 0.0));
            spring.set_target(target);
            let toward = (target - start).signum();
            let mut previous = start;
            for _ in 0..5 * fps {
                spring.update(1.0 / fps as f32);
                let x = spring.position();
                prop_assert!((x - previous) * toward >= 0.0, "turned back to {x} from {previous}");
                prop_assert!((target - x) * toward >= 0.0, "passed {target}, at {x}");
                previous = x;
            }
        }

        // --- Spring (2D) property tests ---

        #[test]
        fn spring_is_finite_whatever_it_is_configured_with(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target_x in -1000.0_f32..1000.0,
            target_y in -1000.0_f32..1000.0,
            duration in any::<f32>(),
            bounce in any::<f32>(),
            dt in 0.001_f32..0.02,
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y))
                .configure(Transition::spring(duration, bounce));
            spring.set_target(Vec2::new(target_x, target_y));
            for _ in 0..120 {
                spring.update(dt);
                prop_assert!(spring.position().is_finite(), "at {:?}", spring.position());
                prop_assert!(spring.velocity.is_finite(), "moving at {:?}", spring.velocity);
            }
        }

        #[test]
        fn spring_converges_to_target(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target_x in -1000.0_f32..1000.0,
            target_y in -1000.0_f32..1000.0,
            duration in 0.1_f32..1.5,
            bounce in -0.8_f32..0.5,
        ) {
            let start = Vec2::new(start_x, start_y);
            let target = Vec2::new(target_x, target_y);
            let mut spring = Spring::new(start).configure(Transition::spring(duration, bounce));
            spring.set_target(target);
            // 60 seconds at 60fps — very generous for highly overdamped springs
            for _ in 0..3600 {
                spring.update(1.0 / 60.0);
            }
            let distance = (spring.position() - target).length();
            prop_assert!(distance < 1.0,
                "Spring did not converge: distance={}, pos={:?}, target={:?}",
                distance, spring.position(), target);
        }

        #[test]
        fn spring_settled_means_at_target(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target_x in -1000.0_f32..1000.0,
            target_y in -1000.0_f32..1000.0,
            transition in transitions(),
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y)).configure(transition);
            spring.set_target(Vec2::new(target_x, target_y));
            for _ in 0..5000 {
                if !spring.update(1.0 / 60.0) {
                    prop_assert_eq!(spring.position(), spring.target);
                    prop_assert_eq!(spring.velocity, Vec2::ZERO);
                    prop_assert!(!spring.is_animating());
                    break;
                }
            }
        }

        #[test]
        fn spring_retarget_preserves_position(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target1_x in -1000.0_f32..1000.0,
            target1_y in -1000.0_f32..1000.0,
            target2_x in -1000.0_f32..1000.0,
            target2_y in -1000.0_f32..1000.0,
            transition in transitions(),
            steps_before in 1_usize..30,
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y)).configure(transition);
            spring.set_target(Vec2::new(target1_x, target1_y));
            for _ in 0..steps_before {
                spring.update(1.0 / 60.0);
            }
            let before = (spring.position(), spring.velocity);
            spring.set_target(Vec2::new(target2_x, target2_y));
            prop_assert_eq!((spring.position(), spring.velocity), before);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::reference::{FRAME_RATES, displacement_after};
    use super::*;

    /// One spring of each damping regime, the presets among them, and one on
    /// either side of critical damping close enough to tell a regime's
    /// formula from its neighbour's limit.
    const REGIMES: [Transition; 9] = [
        Transition::SNAPPY,
        Transition::SMOOTH,
        Transition::GENTLE,
        Transition::BOUNCY,
        Transition::spring(0.5, 0.8),
        Transition::spring(0.3, 1e-4),
        Transition::spring(0.3, -1e-4),
        Transition::spring(0.4, -0.5),
        Transition::spring(0.6, -0.9),
    ];

    /// `spring`'s state after each frame of `seconds` at `fps`, beside the
    /// closed form's from the same start.
    fn against_the_curve(
        mut spring: Spring1D,
        fps: u32,
        seconds: f64,
        mut check: impl FnMut(u32, (f32, f32), (f64, f64)),
    ) {
        let (transition, target) = (spring.transition, spring.target);
        let start = (
            f64::from(spring.current - target),
            f64::from(spring.velocity),
        );
        for frame in 1..=(seconds * f64::from(fps)).round() as u32 {
            spring.update(1.0 / fps as f32);
            let (displacement, velocity) = displacement_after(
                transition,
                start.0,
                start.1,
                f64::from(frame) / f64::from(fps),
            );
            check(
                frame,
                (spring.position(), spring.velocity),
                (displacement + f64::from(target), velocity),
            );
        }
    }

    #[test]
    fn a_spring_traces_one_curve_at_every_frame_rate() {
        for transition in REGIMES {
            for fps in FRAME_RATES {
                // 300 px of travel over the second most of it happens in.
                let mut spring = Spring1D::new(50.0).configure(transition);
                spring.set_target(350.0);
                against_the_curve(spring, fps, 1.0, |frame, (x, v), (curve_x, curve_v)| {
                    // f32 rounding carried through up to 240 steps: under a
                    // hundredth of a pixel, and the same share of the speed.
                    assert!(
                        (f64::from(x) - curve_x).abs() < 0.01,
                        "{transition:?} at {fps} fps, frame {frame}: {x}, the curve is at {curve_x}"
                    );
                    assert!(
                        (f64::from(v) - curve_v).abs()
                            < 0.01 * f64::from(transition.angular_frequency()),
                        "{transition:?} at {fps} fps, frame {frame}: {v} px/s, the curve {curve_v}"
                    );
                });
            }
        }
    }

    #[test]
    fn snappy_has_0_38_of_its_way_left_50_ms_after_release() {
        // (1 + ωt)·e^(−ωt) at ωt = 2π · 50 ms / 150 ms.
        let phase = std::f64::consts::TAU / 3.0;
        let left = (1.0 + phase) * (-phase).exp();
        assert!((left - 0.381).abs() < 5e-4, "the closed form leaves {left}");

        for (fps, frames) in [(20, 1), (60, 3), (120, 6), (240, 12)] {
            let (mut x, mut v) = (0.0, 0.0);
            for _ in 0..frames {
                (x, v) = spring_step(x, v, 1.0, Transition::SNAPPY, 1.0 / fps as f32);
            }
            assert!(
                (f64::from(1.0 - x) - left).abs() < 1e-5,
                "{fps} fps leaves {}, the spring {left}",
                1.0 - x
            );
        }
    }

    #[test]
    fn a_retargeted_spring_carries_on_from_its_position_and_velocity() {
        for transition in REGIMES {
            // The curve the first 100 ms follow, and where it leaves the
            // spring: the start of the second curve, toward the new target.
            let (x, v) = displacement_after(transition, -300.0, 0.0, 0.1);
            let (turned_at, turned_velocity) = (x + 350.0, v);

            for fps in FRAME_RATES {
                let mut spring = Spring1D::new(50.0).configure(transition);
                spring.set_target(350.0);
                for _ in 0..fps / 10 {
                    spring.update(1.0 / fps as f32);
                }
                assert!(
                    (f64::from(spring.position()) - turned_at).abs() < 0.01,
                    "{transition:?} at {fps} fps turns at {}, the curve at {turned_at}",
                    spring.position()
                );

                let before = (spring.position(), spring.velocity);
                spring.set_target(120.0);
                assert_eq!(
                    (spring.position(), spring.velocity),
                    before,
                    "retargeting moves nothing by itself"
                );

                let mut continued = Spring1D::new(turned_at as f32)
                    .configure(transition)
                    .with_velocity(turned_velocity as f32);
                continued.set_target(120.0);
                against_the_curve(continued, fps, 0.3, |frame, _, (curve_x, _)| {
                    spring.update(1.0 / fps as f32);
                    assert!(
                        (f64::from(spring.position()) - curve_x).abs() < 0.01,
                        "{transition:?} at {fps} fps, frame {frame} after the turn: {}, the curve is at {curve_x}",
                        spring.position()
                    );
                });
            }
        }
    }

    #[test]
    fn an_instant_spring_is_at_its_target_whatever_time_passed() {
        for dt in [1.0 / 60.0, 0.0, -1.0, f32::NAN] {
            assert_eq!(
                spring_step(20.0, 300.0, 80.0, Transition::INSTANT, dt),
                (80.0, 0.0),
                "after {dt} s"
            );

            let mut spring = Spring1D::new(0.0).configure(Transition::INSTANT);
            spring.set_target(1.0);
            assert!(!spring.update(dt), "at rest after {dt} s");
            assert_eq!(spring.position(), 1.0, "after {dt} s");

            let mut spring = Spring::new(Vec2::ZERO).configure(Transition::INSTANT);
            spring.set_target(Vec2::new(40.0, -90.0));
            assert!(!spring.update(dt), "at rest after {dt} s");
            assert_eq!(spring.position(), Vec2::new(40.0, -90.0), "after {dt} s");
        }
    }

    #[test]
    fn no_time_moves_nothing() {
        for dt in [0.0, -0.016, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(
                spring_step(20.3, 300.7, 80.1, Transition::SMOOTH, dt),
                (20.3, 300.7),
                "after {dt} s"
            );
        }
    }

    #[test]
    fn all_the_time_there_is_arrives() {
        for transition in REGIMES {
            assert_eq!(
                spring_step(20.0, 300.0, 80.0, transition, f32::INFINITY),
                (80.0, 0.0),
                "{transition:?}"
            );
        }
    }

    #[test]
    fn a_spring_that_never_pulls_keeps_its_velocity() {
        let never = Transition::spring(f32::INFINITY, 0.3);
        let (x, v) = spring_step(10.0, 4.0, 500.0, never, 0.5);
        assert_eq!((x, v), (12.0, 4.0));
    }

    #[test]
    fn heavy_damping_over_a_long_step_stays_exact() {
        // cosh and sinh of this step overflow f32; the motion itself is a
        // small, ordinary number.
        let heavy = Transition::spring(0.25, -0.5);
        let (x, v) = spring_step(0.0, 0.0, 100.0, heavy, 30.0);
        let (curve_x, curve_v) = displacement_after(heavy, -100.0, 0.0, 30.0);
        assert!((f64::from(x) - (curve_x + 100.0)).abs() < 1e-4, "at {x}");
        assert!((f64::from(v) - curve_v).abs() < 1e-4, "moving at {v}");

        // The most damped spring there is creeps, and says so in finite
        // numbers.
        let most_damped = Transition::spring(0.25, -1.0);
        let (x, v) = spring_step(0.0, 0.0, 100.0, most_damped, 1.0);
        let (curve_x, _) = displacement_after(most_damped, -100.0, 0.0, 1.0);
        assert!(x > 0.0 && x < 0.01, "at {x}");
        assert!((f64::from(x) - (curve_x + 100.0)).abs() < 1e-5, "at {x}");
        assert!(v > 0.0 && v.is_finite(), "moving at {v}");
    }

    #[test]
    fn a_bouncy_spring_overshoots_by_what_its_damping_says() {
        // The first peak of a damped oscillation from rest passes the target
        // by e^(−πζ/√(1 − ζ²)) of the travel.
        for (transition, fps) in [
            (Transition::BOUNCY, 240),
            (Transition::spring(0.4, 0.5), 240),
            (Transition::spring(0.4, 0.5), 20),
        ] {
            let zeta = f64::from(transition.damping_ratio());
            let overshoot = (-std::f64::consts::PI * zeta / (1.0 - zeta * zeta).sqrt()).exp();

            let mut spring = Spring1D::new(20.0).configure(transition);
            spring.set_target(200.0);
            let positions: Vec<f32> = (0..2 * fps)
                .map(|_| {
                    spring.update(1.0 / fps as f32);
                    spring.position()
                })
                .collect();
            let peak = positions.iter().copied().fold(f32::MIN, f32::max);
            let peak_frame = positions.iter().position(|&x| x == peak).unwrap_or(0);

            // A sample lands within half a frame of the true peak, where the
            // curve is flat: at 20 fps that hides up to a fifth of this
            // overshoot, at 240 fps none to speak of.
            let expected = 200.0 + 180.0 * overshoot;
            let hidden = if fps == 20 {
                0.2 * 180.0 * overshoot
            } else {
                0.05
            };
            assert!(
                f64::from(peak) <= expected + 0.01 && f64::from(peak) > expected - hidden,
                "{transition:?} at {fps} fps peaks at {peak}, the curve at {expected}"
            );
            assert!(
                positions[peak_frame..].iter().any(|&x| x < 200.0),
                "{transition:?} at {fps} fps never swings back under the target"
            );
        }
    }

    #[test]
    fn spring1d_set_position_leaves_target_and_velocity() {
        let mut spring = Spring1D::new(0.0);
        spring.set_target(1.0);
        spring.set_velocity(3.0);
        spring.set_position(0.4);
        assert_eq!(spring.current, 0.4);
        assert_eq!(spring.target, 1.0);
        assert_eq!(spring.velocity, 3.0);
    }

    #[test]
    fn spring1d_seeded_velocity_carries_into_update() {
        // At rest exactly on target: only the seeded velocity can move it.
        let mut spring = Spring1D::new(0.5);
        spring.set_velocity(2.0);
        spring.update(1.0 / 60.0);
        assert!(
            spring.current > 0.5,
            "positive seeded velocity must push the spring forward"
        );
    }

    #[test]
    fn spring1d_with_velocity_launches_from_momentum() {
        assert_eq!(Spring1D::new(0.0).with_velocity(30.0).velocity, 30.0);

        // Momentum carries the spring even when it starts already at its
        // target (no spring force yet), where a spring from rest stays put.
        let mut moving = Spring1D::new(0.0).with_velocity(50.0);
        moving.set_target(0.0);
        let mut resting = Spring1D::new(0.0);
        resting.set_target(0.0);
        moving.update(1.0 / 60.0);
        resting.update(1.0 / 60.0);
        assert!(
            moving.position() > resting.position(),
            "initial velocity should launch the spring: moving={}, resting={}",
            moving.position(),
            resting.position()
        );
    }

    #[test]
    fn spring1d_comes_to_rest_on_its_target() {
        for transition in REGIMES {
            let mut spring = Spring1D::new(0.0).configure(transition);
            spring.set_target(10.0);

            let frames = (0..6000).take_while(|_| spring.update(1.0 / 60.0)).count();
            assert!(frames < 6000, "{transition:?} never came to rest");
            assert_eq!(spring.current, spring.target, "{transition:?}");
            assert_eq!(spring.velocity, 0.0, "{transition:?}");
            assert!(!spring.is_animating(), "{transition:?}");
        }
    }

    #[test]
    fn spring1d_lands_once_it_is_within_reach_and_slow() {
        let mut spring = Spring1D::new(99.9995).with_velocity(0.0005);
        spring.set_target(100.0);
        assert!(!spring.update(1.0 / 60.0));
        assert_eq!((spring.position(), spring.velocity), (100.0, 0.0));

        // Passing through the target at speed is not arriving.
        let mut passing = Spring1D::new(99.9995)
            .configure(Transition::BOUNCY)
            .with_velocity(40.0);
        passing.set_target(100.0);
        assert!(passing.update(1.0 / 240.0));
        assert!(passing.position() > 100.0);
    }

    #[test]
    fn a_shorter_spring1d_is_further_along() {
        let mut fast = Spring1D::new(0.0).configure(Transition::SNAPPY);
        let mut slow = Spring1D::new(0.0).configure(Transition::GENTLE);
        fast.set_target(100.0);
        slow.set_target(100.0);

        for _ in 0..6 {
            fast.update(1.0 / 60.0);
            slow.update(1.0 / 60.0);
        }
        assert!(
            fast.position() > slow.position(),
            "fast={}, slow={}",
            fast.position(),
            slow.position()
        );
    }

    #[test]
    fn spring1d_snap_to_target() {
        let mut spring = Spring1D::new(0.0);
        spring.set_target(100.0);
        spring.velocity = 50.0;

        spring.snap_to_target();

        assert_eq!(spring.position(), 100.0);
        assert_eq!(spring.velocity, 0.0);
        assert!(!spring.is_animating());
    }

    #[test]
    fn spring_moves_each_axis_as_its_own_spring() {
        for transition in REGIMES {
            for fps in FRAME_RATES {
                let dt = 1.0 / fps as f32;
                let mut spring = Spring::new(Vec2::new(40.0, 700.0)).configure(transition);
                spring.set_target(Vec2::new(520.0, 90.0));
                let (mut x, mut vx) = (40.0, 0.0);
                let (mut y, mut vy) = (700.0, 0.0);
                // The first 150 ms, before any of these is near enough to land.
                for _ in 0..(0.15 * fps as f32) as u32 {
                    assert!(spring.update(dt));
                    (x, vx) = spring_step(x, vx, 520.0, transition, dt);
                    (y, vy) = spring_step(y, vy, 90.0, transition, dt);
                    assert_eq!(
                        spring.position(),
                        Vec2::new(x, y),
                        "{transition:?}, {fps} fps"
                    );
                    assert_eq!(
                        spring.velocity,
                        Vec2::new(vx, vy),
                        "{transition:?}, {fps} fps"
                    );
                }
            }
        }
    }

    #[test]
    fn spring_comes_to_rest_on_its_target() {
        for transition in REGIMES {
            let mut spring = Spring::new(Vec2::ZERO).configure(transition);
            spring.set_target(Vec2::new(10.0, 10.0));

            let frames = (0..6000).take_while(|_| spring.update(1.0 / 60.0)).count();
            assert!(frames < 6000, "{transition:?} never came to rest");
            assert_eq!(spring.current, spring.target, "{transition:?}");
            assert_eq!(spring.velocity, Vec2::ZERO, "{transition:?}");
        }
    }

    #[test]
    fn spring_lands_within_half_a_pixel_when_slow() {
        let mut near = Spring::new(Vec2::new(99.7, 50.0));
        near.set_target(Vec2::new(100.0, 50.0));
        assert!(near.is_animating(), "0.3 px is still a distance");
        assert!(!near.update(1.0 / 60.0));
        assert_eq!(near.position(), Vec2::new(100.0, 50.0));

        // How slow is a speed, not a distance per frame: the same state
        // lands or keeps going at any frame rate alike.
        for fps in FRAME_RATES {
            let dt = 1.0 / fps as f32;
            let mut crossing = Spring::new(Vec2::new(99.9, 50.0)).configure(Transition::BOUNCY);
            crossing.set_target(Vec2::new(100.0, 50.0));
            crossing.velocity = Vec2::new(200.0, 0.0);
            assert!(
                crossing.update(dt),
                "{fps} fps landed a spring crossing at speed"
            );
            assert!(crossing.position().x > 100.0, "{fps} fps");

            let mut drifting = Spring::new(Vec2::new(99.9, 50.0)).configure(Transition::BOUNCY);
            drifting.set_target(Vec2::new(100.0, 50.0));
            drifting.velocity = Vec2::new(8.0, 0.0);
            assert!(
                !drifting.update(dt),
                "{fps} fps kept a settled spring going"
            );
        }
    }

    #[test]
    fn spring_can_be_interrupted() {
        let mut spring = Spring::new(Vec2::ZERO);
        spring.set_target(Vec2::new(100.0, 0.0));
        for _ in 0..10 {
            spring.update(1.0 / 60.0);
        }

        spring.set_target(Vec2::new(-100.0, 0.0));
        for _ in 0..120 {
            spring.update(1.0 / 60.0);
        }

        assert_eq!(spring.position(), Vec2::new(-100.0, 0.0));
    }
}
