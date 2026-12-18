//! Timing functions for animations.
//!
//! This module provides industry-standard easing curves for time-based animations.
//! Use these alongside or instead of spring physics when you need predictable,
//! designer-friendly animation curves.
//!
//! # Choosing Between Springs and Timing Functions
//!
//! - **Springs** ([`Spring1D`](super::Spring1D)): Best for interactive animations
//!   that may be interrupted (hover, drag). Natural feel with velocity preservation.
//!
//! - **Timing Functions**: Best for triggered animations with fixed duration
//!   (page transitions, loading indicators). Predictable timing for synchronization.
//!
//! # Example
//!
//! ```
//! use lumina::math::timing::{TimingFunction, CubicBezier};
//!
//! // Use a preset easing
//! let ease_out = TimingFunction::EaseOut;
//! let value = ease_out.evaluate(0.5); // Get value at 50% progress
//!
//! // Create a custom bezier curve
//! let custom = TimingFunction::CubicBezier(CubicBezier::new(0.68, -0.55, 0.27, 1.55));
//! let bouncy_value = custom.evaluate(0.75);
//!
//! // Animate a property
//! let start = 0.0;
//! let end = 100.0;
//! let t = 0.5; // 50% through animation
//! let current = start + (end - start) * ease_out.evaluate(t);
//! ```
//!
//! # CSS Compatibility
//!
//! The timing functions match CSS `transition-timing-function` values:
//!
//! | Lumina | CSS |
//! |--------|-----|
//! | `TimingFunction::Linear` | `linear` |
//! | `TimingFunction::Ease` | `ease` |
//! | `TimingFunction::EaseIn` | `ease-in` |
//! | `TimingFunction::EaseOut` | `ease-out` |
//! | `TimingFunction::EaseInOut` | `ease-in-out` |
//! | `TimingFunction::CubicBezier(...)` | `cubic-bezier(...)` |

/// A timing function that maps animation progress (0.0 to 1.0) to an output value.
///
/// The input `t` represents normalized time (0 = start, 1 = end).
/// The output is the eased value, which may overshoot [0, 1] for bounce effects.
///
/// # Example
///
/// ```
/// use lumina::math::timing::TimingFunction;
///
/// let ease = TimingFunction::EaseInOut;
///
/// // Slow start
/// assert!(ease.evaluate(0.25) < 0.25);
/// // Slow end
/// assert!(ease.evaluate(0.75) > 0.75);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum TimingFunction {
    /// Linear interpolation (no easing).
    ///
    /// Output equals input: `f(t) = t`
    Linear,

    /// Standard ease curve (slow start and end).
    ///
    /// Equivalent to CSS `ease` or `cubic-bezier(0.25, 0.1, 0.25, 1.0)`.
    /// This is the default timing function.
    #[default]
    Ease,

    /// Ease-in curve (slow start, fast end).
    ///
    /// Equivalent to CSS `ease-in` or `cubic-bezier(0.42, 0, 1.0, 1.0)`.
    EaseIn,

    /// Ease-out curve (fast start, slow end).
    ///
    /// Equivalent to CSS `ease-out` or `cubic-bezier(0, 0, 0.58, 1.0)`.
    EaseOut,

    /// Ease-in-out curve (slow start and end, fast middle).
    ///
    /// Equivalent to CSS `ease-in-out` or `cubic-bezier(0.42, 0, 0.58, 1.0)`.
    EaseInOut,

    /// Custom cubic bezier curve.
    ///
    /// Allows any curve definable by CSS `cubic-bezier(x1, y1, x2, y2)`.
    CubicBezier(CubicBezier),
}

impl TimingFunction {
    /// Evaluates the timing function at the given progress.
    ///
    /// # Arguments
    ///
    /// * `t` - Animation progress from 0.0 (start) to 1.0 (end).
    ///   Values outside [0, 1] are clamped.
    ///
    /// # Returns
    ///
    /// The eased value. For most curves this is in [0, 1], but bounce
    /// curves may overshoot.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::timing::TimingFunction;
    ///
    /// let ease_out = TimingFunction::EaseOut;
    ///
    /// // At t=0, output is 0
    /// assert!((ease_out.evaluate(0.0) - 0.0).abs() < 0.001);
    ///
    /// // At t=1, output is 1
    /// assert!((ease_out.evaluate(1.0) - 1.0).abs() < 0.001);
    ///
    /// // Ease-out is ahead of linear at midpoint
    /// assert!(ease_out.evaluate(0.5) > 0.5);
    /// ```
    #[inline]
    pub fn evaluate(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);

        match self {
            Self::Linear => t,
            Self::Ease => CubicBezier::EASE.evaluate(t),
            Self::EaseIn => CubicBezier::EASE_IN.evaluate(t),
            Self::EaseOut => CubicBezier::EASE_OUT.evaluate(t),
            Self::EaseInOut => CubicBezier::EASE_IN_OUT.evaluate(t),
            Self::CubicBezier(bezier) => bezier.evaluate(t),
        }
    }

    /// Creates a custom cubic bezier timing function.
    ///
    /// # Arguments
    ///
    /// * `x1`, `y1` - First control point (P1)
    /// * `x2`, `y2` - Second control point (P2)
    ///
    /// The curve starts at (0, 0) and ends at (1, 1).
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::timing::TimingFunction;
    ///
    /// // Create a bouncy ease-out
    /// let bouncy = TimingFunction::cubic_bezier(0.34, 1.56, 0.64, 1.0);
    /// assert!(bouncy.evaluate(0.5) > 1.0); // Overshoots
    /// ```
    #[inline]
    pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self::CubicBezier(CubicBezier::new(x1, y1, x2, y2))
    }

    /// Returns the inverse of this timing function.
    ///
    /// The inverse runs the animation in reverse: `inverse.evaluate(t) = 1 - self.evaluate(1 - t)`.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::timing::TimingFunction;
    ///
    /// let ease_in = TimingFunction::EaseIn;
    /// let ease_out_equivalent = ease_in.inverse();
    ///
    /// // Inverse of ease-in behaves like ease-out
    /// assert!(ease_out_equivalent.evaluate(0.5) > 0.5);
    /// ```
    pub fn inverse(&self) -> Self {
        match self {
            Self::Linear => Self::Linear,
            Self::Ease => Self::CubicBezier(CubicBezier::EASE.inverse()),
            Self::EaseIn => Self::EaseOut,
            Self::EaseOut => Self::EaseIn,
            Self::EaseInOut => Self::EaseInOut, // Symmetric
            Self::CubicBezier(bezier) => Self::CubicBezier(bezier.inverse()),
        }
    }
}

/// A cubic bezier curve for custom timing functions.
///
/// Represents the curve from (0, 0) to (1, 1) with two control points
/// P1 = (x1, y1) and P2 = (x2, y2).
///
/// # Example
///
/// ```
/// use lumina::math::timing::CubicBezier;
///
/// // Material Design standard easing
/// let material_ease = CubicBezier::new(0.4, 0.0, 0.2, 1.0);
/// let value = material_ease.evaluate(0.5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CubicBezier {
    /// X coordinate of first control point (P1).
    pub x1: f32,
    /// Y coordinate of first control point (P1).
    pub y1: f32,
    /// X coordinate of second control point (P2).
    pub x2: f32,
    /// Y coordinate of second control point (P2).
    pub y2: f32,
}

impl CubicBezier {
    /// CSS `ease` - standard ease curve.
    pub const EASE: Self = Self::new(0.25, 0.1, 0.25, 1.0);

    /// CSS `ease-in` - slow start.
    pub const EASE_IN: Self = Self::new(0.42, 0.0, 1.0, 1.0);

    /// CSS `ease-out` - slow end.
    pub const EASE_OUT: Self = Self::new(0.0, 0.0, 0.58, 1.0);

    /// CSS `ease-in-out` - slow start and end.
    pub const EASE_IN_OUT: Self = Self::new(0.42, 0.0, 0.58, 1.0);

    /// Material Design standard easing.
    pub const MATERIAL_STANDARD: Self = Self::new(0.4, 0.0, 0.2, 1.0);

    /// Material Design decelerate easing.
    pub const MATERIAL_DECELERATE: Self = Self::new(0.0, 0.0, 0.2, 1.0);

    /// Material Design accelerate easing.
    pub const MATERIAL_ACCELERATE: Self = Self::new(0.4, 0.0, 1.0, 1.0);

    /// Smooth ease curve (same control points as standard `EASE`).
    pub const SMOOTH_EASE: Self = Self::new(0.25, 0.1, 0.25, 1.0);

    /// Creates a new cubic bezier curve.
    ///
    /// # Arguments
    ///
    /// * `x1`, `y1` - First control point coordinates
    /// * `x2`, `y2` - Second control point coordinates
    ///
    /// X values should typically be in [0, 1] for valid timing curves.
    /// Y values can be outside [0, 1] for overshoot/bounce effects.
    #[inline]
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    /// Evaluates the bezier curve at parameter `t`.
    ///
    /// Uses Newton-Raphson iteration to solve for the x parameter,
    /// then evaluates the y coordinate at that point.
    ///
    /// # Arguments
    ///
    /// * `t` - Input time from 0.0 to 1.0
    ///
    /// # Returns
    ///
    /// The y value of the curve at the given x position.
    pub fn evaluate(&self, t: f32) -> f32 {
        if t <= 0.0 {
            return 0.0;
        }
        if t >= 1.0 {
            return 1.0;
        }

        // Solve for the bezier parameter that gives us x = t
        let bezier_t = self.solve_for_x(t);

        self.sample_y(bezier_t)
    }

    /// Returns the inverse of this bezier curve.
    ///
    /// Flips the curve so that `inverse.evaluate(t) = 1 - self.evaluate(1 - t)`.
    #[inline]
    pub fn inverse(&self) -> Self {
        Self::new(1.0 - self.x2, 1.0 - self.y2, 1.0 - self.x1, 1.0 - self.y1)
    }

    /// Solves for the bezier parameter t where x(t) = target_x.
    ///
    /// Uses Newton-Raphson iteration with subdivision fallback.
    fn solve_for_x(&self, target_x: f32) -> f32 {
        // Initial guess using linear approximation
        let mut t = target_x;

        // Newton-Raphson iteration (usually converges in 4-8 iterations)
        for _ in 0..8 {
            let x = self.sample_x(t) - target_x;
            if x.abs() < 1e-6 {
                return t;
            }

            let dx = self.sample_x_derivative(t);
            if dx.abs() < 1e-6 {
                break; // Derivative too small, fall back to subdivision
            }

            t -= x / dx;
            t = t.clamp(0.0, 1.0);
        }

        // Fallback: binary search subdivision
        self.subdivide_for_x(target_x)
    }

    /// Binary search fallback for solving x.
    fn subdivide_for_x(&self, target_x: f32) -> f32 {
        let mut low = 0.0_f32;
        let mut high = 1.0_f32;

        for _ in 0..20 {
            let mid = (low + high) / 2.0;
            let x = self.sample_x(mid);

            if (x - target_x).abs() < 1e-6 {
                return mid;
            }

            if x < target_x {
                low = mid;
            } else {
                high = mid;
            }
        }

        (low + high) / 2.0
    }

    /// Samples the x coordinate of the bezier curve at parameter t.
    #[inline]
    fn sample_x(&self, t: f32) -> f32 {
        // B(t) = 3(1-t)²t·P1 + 3(1-t)t²·P2 + t³
        let t2 = t * t;
        let t3 = t2 * t;
        let mt = 1.0 - t;
        let mt2 = mt * mt;

        3.0 * mt2 * t * self.x1 + 3.0 * mt * t2 * self.x2 + t3
    }

    /// Samples the y coordinate of the bezier curve at parameter t.
    #[inline]
    fn sample_y(&self, t: f32) -> f32 {
        let t2 = t * t;
        let t3 = t2 * t;
        let mt = 1.0 - t;
        let mt2 = mt * mt;

        3.0 * mt2 * t * self.y1 + 3.0 * mt * t2 * self.y2 + t3
    }

    /// Derivative of x with respect to t.
    #[inline]
    fn sample_x_derivative(&self, t: f32) -> f32 {
        // d/dt[3(1-t)²t·x1 + 3(1-t)t²·x2 + t³]
        let t2 = t * t;
        let mt = 1.0 - t;

        3.0 * mt * mt * self.x1 + 6.0 * mt * t * (self.x2 - self.x1) + 3.0 * t2 * (1.0 - self.x2)
    }
}

impl Default for CubicBezier {
    fn default() -> Self {
        Self::EASE
    }
}

/// Interpolates between two values using a timing function.
///
/// # Arguments
///
/// * `start` - Starting value
/// * `end` - Ending value
/// * `t` - Progress from 0.0 to 1.0
/// * `timing` - Timing function to apply
///
/// # Example
///
/// ```
/// use lumina::math::timing::{lerp_with_timing, TimingFunction};
///
/// let position = lerp_with_timing(0.0, 100.0, 0.5, TimingFunction::EaseOut);
/// assert!(position > 50.0); // Ease-out is ahead at midpoint
/// ```
#[inline]
pub fn lerp_with_timing(start: f32, end: f32, t: f32, timing: TimingFunction) -> f32 {
    start + (end - start) * timing.evaluate(t)
}

use super::animation_events::{AnimationCallbacks, WithCallbacks};

/// A timed animation that tracks elapsed time and applies easing.
///
/// Use this for fire-and-forget animations with known duration.
///
/// # Example
///
/// ```
/// use lumina::math::timing::{TimedAnimation, TimingFunction};
///
/// let mut anim = TimedAnimation::new(0.0, 100.0, 0.5, TimingFunction::EaseOut);
///
/// // In update loop
/// anim.update(1.0 / 60.0);
/// let current_value = anim.value();
/// let is_done = anim.is_finished();
/// ```
#[derive(Debug, Clone)]
pub struct TimedAnimation {
    start: f32,
    end: f32,
    duration: f32,
    elapsed: f32,
    timing: TimingFunction,
    started: bool,
    finished: bool,
    callbacks: AnimationCallbacks,
}

impl TimedAnimation {
    /// Creates a new timed animation.
    ///
    /// # Arguments
    ///
    /// * `start` - Starting value
    /// * `end` - Ending value
    /// * `duration` - Duration in seconds
    /// * `timing` - Timing function to apply
    pub fn new(start: f32, end: f32, duration: f32, timing: TimingFunction) -> Self {
        Self {
            start,
            end,
            duration: duration.max(0.001), // Prevent division by zero
            elapsed: 0.0,
            timing,
            started: false,
            finished: false,
            callbacks: AnimationCallbacks::new(),
        }
    }

    /// Updates the animation by the given time delta.
    ///
    /// # Arguments
    ///
    /// * `dt` - Time delta in seconds
    ///
    /// # Returns
    ///
    /// `true` if the animation is still running, `false` if finished.
    pub fn update(&mut self, dt: f32) -> bool {
        if self.finished {
            return false;
        }

        // Emit start event on first update
        if !self.started {
            self.started = true;
            self.callbacks.emit_started();
        }

        self.elapsed += dt;

        // Emit update event
        let progress = (self.elapsed / self.duration).clamp(0.0, 1.0);
        self.callbacks.emit_updated(progress);

        if self.elapsed >= self.duration {
            self.finished = true;
            self.callbacks.emit_completed();
            return false;
        }

        true
    }

    /// Returns the current animated value.
    #[inline]
    pub fn value(&self) -> f32 {
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        lerp_with_timing(self.start, self.end, t, self.timing)
    }

    /// Returns the normalized progress (0.0 to 1.0).
    #[inline]
    pub fn progress(&self) -> f32 {
        (self.elapsed / self.duration).clamp(0.0, 1.0)
    }

    /// Returns whether the animation has finished.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Resets the animation to the beginning.
    ///
    /// If the animation was in progress (started but not finished),
    /// the cancel callback is invoked.
    pub fn reset(&mut self) {
        if self.started && !self.finished {
            self.callbacks.emit_cancelled();
        }
        self.elapsed = 0.0;
        self.started = false;
        self.finished = false;
    }

    /// Reverses the animation (swaps start and end).
    pub fn reverse(&mut self) {
        std::mem::swap(&mut self.start, &mut self.end);
        self.elapsed = self.duration - self.elapsed;
    }

    /// Sets a new target while preserving current progress.
    ///
    /// The animation continues from current value to new end.
    pub fn retarget(&mut self, new_end: f32) {
        self.start = self.value();
        self.end = new_end;
        self.elapsed = 0.0;
        self.started = false;
        self.finished = false;
    }
}

impl WithCallbacks for TimedAnimation {
    fn callbacks_mut(&mut self) -> &mut AnimationCallbacks {
        &mut self.callbacks
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn evaluate_never_nan(t in -1.0_f32..2.0) {
            for timing in &[
                TimingFunction::Linear,
                TimingFunction::Ease,
                TimingFunction::EaseIn,
                TimingFunction::EaseOut,
                TimingFunction::EaseInOut,
            ] {
                let val = timing.evaluate(t);
                prop_assert!(!val.is_nan(), "{timing:?}.evaluate({t}) is NaN");
            }
        }

        #[test]
        fn evaluate_endpoints(
            x1 in 0.0_f32..1.0,
            y1 in -2.0_f32..2.0,
            x2 in 0.0_f32..1.0,
            y2 in -2.0_f32..2.0,
        ) {
            let bezier = CubicBezier::new(x1, y1, x2, y2);
            let at_zero = bezier.evaluate(0.0);
            let at_one = bezier.evaluate(1.0);
            prop_assert!((at_zero - 0.0).abs() < 0.01, "evaluate(0) = {at_zero}, expected 0");
            prop_assert!((at_one - 1.0).abs() < 0.01, "evaluate(1) = {at_one}, expected 1");
        }

        #[test]
        fn standard_curves_in_bounds(t in 0.0_f32..1.0) {
            // Standard CSS curves (no overshoot) should stay within [0, 1]
            for timing in &[
                TimingFunction::Linear,
                TimingFunction::EaseIn,
                TimingFunction::EaseOut,
                TimingFunction::EaseInOut,
            ] {
                let val = timing.evaluate(t);
                prop_assert!((-0.01..=1.01).contains(&val),
                    "{timing:?}.evaluate({t}) = {val} out of bounds");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // === TimingFunction Tests ===

    #[test]
    fn linear_is_identity() {
        let linear = TimingFunction::Linear;
        assert!((linear.evaluate(0.0) - 0.0).abs() < 0.001);
        assert!((linear.evaluate(0.25) - 0.25).abs() < 0.001);
        assert!((linear.evaluate(0.5) - 0.5).abs() < 0.001);
        assert!((linear.evaluate(0.75) - 0.75).abs() < 0.001);
        assert!((linear.evaluate(1.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn ease_endpoints() {
        let ease = TimingFunction::Ease;
        assert!((ease.evaluate(0.0) - 0.0).abs() < 0.001);
        assert!((ease.evaluate(1.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn ease_in_is_slow_at_start() {
        let ease_in = TimingFunction::EaseIn;
        // At 25% time, ease-in should be behind linear
        assert!(ease_in.evaluate(0.25) < 0.25);
        // At 75% time, ease-in should be accelerating (catching up)
        assert!(ease_in.evaluate(0.75) < 0.75);
    }

    #[test]
    fn ease_out_is_fast_at_start() {
        let ease_out = TimingFunction::EaseOut;
        // At 25% time, ease-out should be ahead of linear
        assert!(ease_out.evaluate(0.25) > 0.25);
        // At 75% time, ease-out should be slowing (but still ahead)
        assert!(ease_out.evaluate(0.75) > 0.75);
    }

    #[test]
    fn ease_in_out_is_symmetric() {
        let ease = TimingFunction::EaseInOut;
        // Slow at start
        assert!(ease.evaluate(0.25) < 0.25);
        // Midpoint should be at or near 0.5
        assert!((ease.evaluate(0.5) - 0.5).abs() < 0.05);
        // Fast in middle, slowing at end
        assert!(ease.evaluate(0.75) > 0.75);
    }

    #[test]
    fn clamps_input() {
        let ease = TimingFunction::Ease;
        assert!((ease.evaluate(-1.0) - 0.0).abs() < 0.001);
        assert!((ease.evaluate(2.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn custom_bezier() {
        let bouncy = TimingFunction::cubic_bezier(0.68, -0.55, 0.27, 1.55);
        // Should overshoot at some point
        let max_value = (0..=100)
            .map(|i| bouncy.evaluate(i as f32 / 100.0))
            .fold(0.0_f32, |a, b| a.max(b));
        assert!(max_value > 1.0, "Bouncy curve should overshoot");
    }

    #[test]
    fn inverse_ease_in_is_ease_out() {
        let ease_in = TimingFunction::EaseIn;
        let inverted = ease_in.inverse();

        // Inverted ease-in should behave like ease-out
        assert!(inverted.evaluate(0.25) > 0.25);
    }

    #[test]
    fn default_is_ease() {
        let default = TimingFunction::default();
        assert_eq!(default, TimingFunction::Ease);
    }

    // === CubicBezier Tests ===

    #[test]
    fn bezier_endpoints() {
        let bezier = CubicBezier::new(0.5, 0.0, 0.5, 1.0);
        assert!((bezier.evaluate(0.0) - 0.0).abs() < 0.001);
        assert!((bezier.evaluate(1.0) - 1.0).abs() < 0.001);
    }

    #[test]
    fn bezier_constants_match_css() {
        // Verify our constants match CSS definitions
        assert_eq!(CubicBezier::EASE, CubicBezier::new(0.25, 0.1, 0.25, 1.0));
        assert_eq!(CubicBezier::EASE_IN, CubicBezier::new(0.42, 0.0, 1.0, 1.0));
        assert_eq!(CubicBezier::EASE_OUT, CubicBezier::new(0.0, 0.0, 0.58, 1.0));
        assert_eq!(
            CubicBezier::EASE_IN_OUT,
            CubicBezier::new(0.42, 0.0, 0.58, 1.0)
        );
    }

    #[test]
    fn bezier_inverse() {
        let ease_in = CubicBezier::EASE_IN;
        let inverse = ease_in.inverse();

        // At t=0.25, inverse should give similar result to ease_out at same point
        let ease_out_val = CubicBezier::EASE_OUT.evaluate(0.25);
        let inverse_val = inverse.evaluate(0.25);
        // They won't be exactly equal but should both be > 0.25
        assert!(inverse_val > 0.25);
        assert!(ease_out_val > 0.25);
    }

    // === lerp_with_timing Tests ===

    #[test]
    fn lerp_with_timing_linear() {
        let result = lerp_with_timing(0.0, 100.0, 0.5, TimingFunction::Linear);
        assert!((result - 50.0).abs() < 0.001);
    }

    #[test]
    fn lerp_with_timing_ease_out() {
        let result = lerp_with_timing(0.0, 100.0, 0.5, TimingFunction::EaseOut);
        assert!(result > 50.0); // Ease-out is ahead at midpoint
    }

    #[test]
    fn lerp_with_timing_range() {
        let result = lerp_with_timing(50.0, 150.0, 1.0, TimingFunction::Ease);
        assert!((result - 150.0).abs() < 0.001);
    }

    // === TimedAnimation Tests ===

    #[test]
    fn timed_animation_starts_at_start() {
        let anim = TimedAnimation::new(10.0, 90.0, 1.0, TimingFunction::Linear);
        assert!((anim.value() - 10.0).abs() < 0.001);
        assert!(!anim.is_finished());
    }

    #[test]
    fn timed_animation_ends_at_end() {
        let mut anim = TimedAnimation::new(10.0, 90.0, 1.0, TimingFunction::Linear);
        anim.update(2.0); // Past duration
        assert!((anim.value() - 90.0).abs() < 0.001);
        assert!(anim.is_finished());
    }

    #[test]
    fn timed_animation_midpoint() {
        let mut anim = TimedAnimation::new(0.0, 100.0, 1.0, TimingFunction::Linear);
        anim.update(0.5);
        assert!((anim.value() - 50.0).abs() < 0.001);
        assert!((anim.progress() - 0.5).abs() < 0.001);
    }

    #[test]
    fn timed_animation_reset() {
        let mut anim = TimedAnimation::new(0.0, 100.0, 1.0, TimingFunction::Linear);
        anim.update(0.5);
        anim.reset();
        assert!((anim.value() - 0.0).abs() < 0.001);
        assert!((anim.progress() - 0.0).abs() < 0.001);
    }

    #[test]
    fn timed_animation_reverse() {
        let mut anim = TimedAnimation::new(0.0, 100.0, 1.0, TimingFunction::Linear);
        anim.update(0.25);
        let value_before = anim.value();
        anim.reverse();
        // After reverse, value should remain the same (continuous)
        // We're now at t=0.75 going from 100 to 0
        // value = 100 + (0 - 100) * 0.75 = 25
        assert!(
            (anim.value() - value_before).abs() < 1.0,
            "Value should be continuous after reverse: before={}, after={}",
            value_before,
            anim.value()
        );
        // Continue animating and check we reach new target
        anim.update(0.8); // Past duration
        assert!((anim.value() - 0.0).abs() < 0.001);
    }

    #[test]
    fn timed_animation_retarget() {
        let mut anim = TimedAnimation::new(0.0, 100.0, 1.0, TimingFunction::Linear);
        anim.update(0.5);
        let current = anim.value();
        anim.retarget(200.0);
        // Should start from current value
        assert!((anim.value() - current).abs() < 0.001);
        // Progress should reset
        assert!((anim.progress() - 0.0).abs() < 0.001);
    }

    #[test]
    fn timed_animation_with_easing() {
        let mut anim = TimedAnimation::new(0.0, 100.0, 1.0, TimingFunction::EaseOut);
        anim.update(0.5);
        // Ease-out should be ahead of linear (> 50)
        assert!(anim.value() > 50.0);
    }

    // === Numerical Stability Tests ===

    #[test]
    fn bezier_solver_handles_edge_cases() {
        // Very slow curve (endpoints still work)
        let slow = CubicBezier::new(0.99, 0.01, 0.99, 0.01);
        assert!((slow.evaluate(0.0) - 0.0).abs() < 0.001);
        assert!((slow.evaluate(1.0) - 1.0).abs() < 0.001);
        // Midpoint won't be 0.5 for extreme curves - that's expected
        let _mid = slow.evaluate(0.5);

        // Nearly linear should be close to identity
        let linear_ish = CubicBezier::new(0.33, 0.33, 0.67, 0.67);
        assert!((linear_ish.evaluate(0.5) - 0.5).abs() < 0.15);
    }

    #[test]
    fn bezier_monotonic_x() {
        // Ensure x is monotonically increasing for standard curves
        let ease = CubicBezier::EASE;
        let mut prev = 0.0;
        for i in 1..=100 {
            let t = i as f32 / 100.0;
            let x = ease.sample_x(t);
            assert!(x >= prev, "x should be monotonically increasing");
            prev = x;
        }
    }
}
