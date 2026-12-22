//! Keyframe animations for multi-step animation sequences.
//!
//! This module provides CSS-style keyframe animations with support for
//! multiple keyframes, per-segment timing functions, and repeat modes.
//!
//! # Choosing Between Keyframes and Other Animation Types
//!
//! - **Keyframes**: Best for predefined multi-step sequences (loading spinners,
//!   complex transitions, choreographed effects)
//! - **Springs** ([`super::Spring1D`]): Best for interactive, interruptible animations
//! - **TimedAnimation** ([`super::TimedAnimation`]): Best for simple A→B transitions
//!
//! # Example
//!
//! ```
//! use lumina::math::keyframe::{KeyframeAnimation, Keyframe, RepeatMode};
//! use lumina::math::timing::TimingFunction;
//!
//! // Create a bounce animation
//! let mut bounce = KeyframeAnimation::new(1.0) // 1 second duration
//!     .keyframe(0.0, 0.0)      // Start at 0
//!     .keyframe(0.5, 100.0)    // Peak at 50%
//!     .keyframe(1.0, 0.0)      // Return to 0
//!     .timing(TimingFunction::EaseOut)  // Ease out to peak
//!     .timing(TimingFunction::EaseIn)   // Ease in back down
//!     .repeat(RepeatMode::Loop);
//!
//! // In update loop
//! bounce.update(1.0 / 60.0);
//! let value = bounce.value().unwrap_or_default();
//! ```
//!
//! # CSS Compatibility
//!
//! The keyframe system is modeled after CSS `@keyframes`:
//!
//! ```css
//! @keyframes bounce {
//!     0% { transform: translateY(0); }
//!     50% { transform: translateY(-100px); }
//!     100% { transform: translateY(0); }
//! }
//! ```
//!
//! Translates to:
//!
//! ```
//! use lumina::math::keyframe::{KeyframeAnimation, Keyframe};
//!
//! let bounce = KeyframeAnimation::new(1.0)
//!     .keyframe(0.0, 0.0)
//!     .keyframe(0.5, -100.0)
//!     .keyframe(1.0, 0.0);
//! ```

use super::animation_events::{AnimationCallbacks, WithCallbacks};
use super::timing::TimingFunction;
use crate::api::Color;

/// A trait for types that can be linearly interpolated.
///
/// This is implemented for common numeric types and can be implemented
/// for custom types to enable keyframe animation.
///
/// # Example
///
/// ```
/// use lumina::math::keyframe::Interpolate;
///
/// let a = 0.0_f32;
/// let b = 100.0_f32;
/// let mid = a.lerp(&b, 0.5);
/// assert!((mid - 50.0).abs() < 0.001);
/// ```
pub trait Interpolate: Clone {
    /// Linearly interpolates between `self` and `other`.
    ///
    /// # Arguments
    ///
    /// * `other` - The target value
    /// * `t` - Interpolation factor (0.0 = self, 1.0 = other)
    ///
    /// # Returns
    ///
    /// The interpolated value. For `t` outside [0, 1], the result
    /// is extrapolated (useful for bounce/overshoot effects).
    fn lerp(&self, other: &Self, t: f32) -> Self;
}

impl Interpolate for f32 {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        self + (other - self) * t
    }
}

impl Interpolate for f64 {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        self + (other - self) * t as f64
    }
}

impl Interpolate for glam::Vec2 {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        glam::Vec2::lerp(*self, *other, t)
    }
}

impl Interpolate for glam::Vec3 {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        glam::Vec3::lerp(*self, *other, t)
    }
}

impl Interpolate for glam::Vec4 {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        glam::Vec4::lerp(*self, *other, t)
    }
}

impl<const N: usize> Interpolate for [f32; N] {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        let mut result = *self;
        for i in 0..N {
            result[i] = self[i] + (other[i] - self[i]) * t;
        }
        result
    }
}

impl Interpolate for Color {
    #[inline]
    fn lerp(&self, other: &Self, t: f32) -> Self {
        let [sr, sg, sb, sa] = self.to_linear_rgba();
        let [or, og, ob, oa] = other.to_linear_rgba();
        Color::linear(
            sr + (or - sr) * t,
            sg + (og - sg) * t,
            sb + (ob - sb) * t,
            sa + (oa - sa) * t,
        )
    }
}

/// A single keyframe with a time position and value.
///
/// Keyframes define the value of an animated property at specific
/// points in time. The animation system interpolates between keyframes.
///
/// # Example
///
/// ```
/// use lumina::math::keyframe::Keyframe;
///
/// let start = Keyframe::new(0.0, 0.0);   // Value 0 at time 0%
/// let peak = Keyframe::new(0.5, 100.0);  // Value 100 at time 50%
/// let end = Keyframe::new(1.0, 0.0);     // Value 0 at time 100%
/// ```
#[derive(Debug, Clone)]
pub struct Keyframe<T> {
    /// Normalized time position (0.0 to 1.0).
    pub time: f32,
    /// Value at this keyframe.
    pub value: T,
}

impl<T> Keyframe<T> {
    /// Creates a new keyframe.
    ///
    /// # Arguments
    ///
    /// * `time` - Normalized time (0.0 = start, 1.0 = end)
    /// * `value` - The value at this keyframe
    #[inline]
    pub fn new(time: f32, value: T) -> Self {
        Self {
            time: time.clamp(0.0, 1.0),
            value,
        }
    }
}

/// How the animation behaves when it reaches the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RepeatMode {
    /// Play once and stop at the final keyframe.
    #[default]
    Once,
    /// Loop back to the beginning and play again.
    Loop,
    /// Reverse direction at each end (ping-pong).
    PingPong,
}

/// A keyframe animation that interpolates between multiple values over time.
///
/// Supports:
/// - Any number of keyframes at arbitrary time positions
/// - Different timing functions between each pair of keyframes
/// - Loop, ping-pong, and one-shot playback
/// - Start, finish, and repeat callbacks
///
/// # Example
///
/// ```
/// use lumina::math::keyframe::{KeyframeAnimation, RepeatMode};
/// use lumina::math::timing::TimingFunction;
///
/// // Loading spinner: 0° → 360° rotation, looping
/// let mut spinner = KeyframeAnimation::new(1.0)
///     .keyframe(0.0, 0.0_f32)
///     .keyframe(1.0, 360.0)
///     .repeat(RepeatMode::Loop);
///
/// // Pulse effect: scale 1.0 → 1.2 → 1.0
/// let mut pulse = KeyframeAnimation::new(0.5)
///     .keyframe(0.0, 1.0_f32)
///     .keyframe(0.5, 1.2)
///     .keyframe(1.0, 1.0)
///     .timing(TimingFunction::EaseOut)
///     .timing(TimingFunction::EaseIn)
///     .repeat(RepeatMode::Loop);
/// ```
#[derive(Debug, Clone)]
pub struct KeyframeAnimation<T: Interpolate> {
    keyframes: Vec<Keyframe<T>>,
    timing_functions: Vec<TimingFunction>,
    duration: f32,
    elapsed: f32,
    repeat_mode: RepeatMode,
    repeat_count: u32,
    // Playback state
    is_reversed: bool, // For ping-pong
    iteration: u32,    // Current iteration (for callbacks)
    finished: bool,
    started: bool, // Track if start event was emitted
    callbacks: AnimationCallbacks,
}

impl<T: Interpolate> KeyframeAnimation<T> {
    /// Creates a new keyframe animation with the given duration.
    ///
    /// # Arguments
    ///
    /// * `duration` - Total duration in seconds
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::keyframe::KeyframeAnimation;
    ///
    /// let anim = KeyframeAnimation::<f32>::new(2.0); // 2 second animation
    /// ```
    pub fn new(duration: f32) -> Self {
        Self {
            keyframes: Vec::new(),
            timing_functions: Vec::new(),
            duration: duration.max(0.001),
            elapsed: 0.0,
            repeat_mode: RepeatMode::Once,
            repeat_count: 0, // 0 = infinite for Loop/PingPong
            is_reversed: false,
            iteration: 0,
            finished: false,
            started: false,
            callbacks: AnimationCallbacks::new(),
        }
    }

    /// Adds a keyframe at the given time position.
    ///
    /// Keyframes are automatically sorted by time. If you add a keyframe
    /// at a time that already exists, it replaces the existing one.
    ///
    /// # Arguments
    ///
    /// * `time` - Normalized time (0.0 to 1.0)
    /// * `value` - Value at this keyframe
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::keyframe::KeyframeAnimation;
    ///
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(0.5, 50.0)
    ///     .keyframe(1.0, 100.0);
    /// ```
    pub fn keyframe(mut self, time: f32, value: T) -> Self {
        let time = time.clamp(0.0, 1.0);

        // Find insertion position (maintain sorted order)
        let pos = self
            .keyframes
            .iter()
            .position(|k| k.time >= time)
            .unwrap_or(self.keyframes.len());

        // Replace if same time, otherwise insert
        if pos < self.keyframes.len() && (self.keyframes[pos].time - time).abs() < 0.0001 {
            self.keyframes[pos] = Keyframe::new(time, value);
        } else {
            self.keyframes.insert(pos, Keyframe::new(time, value));
        }

        self
    }

    /// Sets the timing function for the next segment.
    ///
    /// Timing functions are applied in order between consecutive keyframes.
    /// If fewer timing functions than segments are provided, the last one
    /// is used for remaining segments. If none are provided, Linear is used.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::keyframe::KeyframeAnimation;
    /// use lumina::math::timing::TimingFunction;
    ///
    /// // Different easing for each segment
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(0.5, 100.0)
    ///     .keyframe(1.0, 0.0)
    ///     .timing(TimingFunction::EaseOut)  // For 0% → 50%
    ///     .timing(TimingFunction::EaseIn);  // For 50% → 100%
    /// ```
    pub fn timing(mut self, timing: TimingFunction) -> Self {
        self.timing_functions.push(timing);
        self
    }

    /// Sets the repeat mode.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::keyframe::{KeyframeAnimation, RepeatMode};
    ///
    /// let anim = KeyframeAnimation::new(1.0)
    ///     .keyframe(0.0, 0.0_f32)
    ///     .keyframe(1.0, 360.0)
    ///     .repeat(RepeatMode::Loop);
    /// ```
    pub fn repeat(mut self, mode: RepeatMode) -> Self {
        self.repeat_mode = mode;
        self
    }

    /// Sets the number of times to repeat (0 = infinite).
    ///
    /// Only applies when repeat mode is Loop or PingPong.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::math::keyframe::{KeyframeAnimation, RepeatMode};
    ///
    /// let anim = KeyframeAnimation::new(0.5)
    ///     .keyframe(0.0, 1.0_f32)
    ///     .keyframe(0.5, 1.2)
    ///     .keyframe(1.0, 1.0)
    ///     .repeat(RepeatMode::Loop)
    ///     .repeat_times(3); // Play 3 times, then stop
    /// ```
    pub fn repeat_times(mut self, count: u32) -> Self {
        self.repeat_count = count;
        self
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

        // Handle repeat modes
        if self.elapsed >= self.duration {
            match self.repeat_mode {
                RepeatMode::Once => {
                    self.elapsed = self.duration;
                    self.finished = true;
                    self.callbacks.emit_completed();
                    return false;
                }
                RepeatMode::Loop => {
                    self.iteration += 1;
                    if self.repeat_count > 0 && self.iteration >= self.repeat_count {
                        self.elapsed = self.duration;
                        self.finished = true;
                        self.callbacks.emit_completed();
                        return false;
                    }
                    self.callbacks.emit_repeated(self.iteration);
                    self.elapsed %= self.duration;
                }
                RepeatMode::PingPong => {
                    self.iteration += 1;
                    if self.repeat_count > 0 && self.iteration >= self.repeat_count * 2 {
                        self.elapsed = self.duration;
                        self.finished = true;
                        self.callbacks.emit_completed();
                        return false;
                    }
                    self.callbacks.emit_repeated(self.iteration);
                    self.is_reversed = !self.is_reversed;
                    self.elapsed %= self.duration;
                }
            }
        }

        true
    }

    /// Returns the current animated value.
    ///
    /// Interpolates between keyframes based on current elapsed time
    /// and applies the appropriate timing function for the segment.
    pub fn value(&self) -> Option<T> {
        if self.keyframes.is_empty() {
            return None;
        }

        if self.keyframes.len() == 1 {
            return Some(self.keyframes[0].value.clone());
        }

        // Calculate normalized progress
        let mut progress = (self.elapsed / self.duration).clamp(0.0, 1.0);

        // Handle ping-pong reversal
        if self.is_reversed {
            progress = 1.0 - progress;
        }

        // Find the two keyframes we're between
        let (start_idx, end_idx) = self.find_segment(progress);
        let start = &self.keyframes[start_idx];
        let end = &self.keyframes[end_idx];

        // If we're exactly at a keyframe, return its value
        if (progress - start.time).abs() < 0.0001 {
            return Some(start.value.clone());
        }
        if (progress - end.time).abs() < 0.0001 {
            return Some(end.value.clone());
        }

        // Calculate segment-local progress (0 to 1 within this segment)
        let segment_duration = end.time - start.time;
        let segment_progress = if segment_duration > 0.0001 {
            (progress - start.time) / segment_duration
        } else {
            1.0
        };

        let timing = self.get_timing_for_segment(start_idx);
        let eased_progress = timing.evaluate(segment_progress);

        Some(start.value.lerp(&end.value, eased_progress))
    }

    /// Returns the normalized progress (0.0 to 1.0).
    #[inline]
    pub fn progress(&self) -> f32 {
        let mut progress = (self.elapsed / self.duration).clamp(0.0, 1.0);
        if self.is_reversed {
            progress = 1.0 - progress;
        }
        progress
    }

    /// Returns whether the animation has finished.
    #[inline]
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Returns the current iteration count (for looping animations).
    #[inline]
    pub fn iteration(&self) -> u32 {
        self.iteration
    }

    /// Resets the animation to the beginning.
    ///
    /// If the animation was in progress (started but not finished),
    /// the cancel callback is invoked.
    pub fn reset(&mut self) {
        // Emit cancel if animation was in progress
        if self.started && !self.finished {
            self.callbacks.emit_cancelled();
        }
        self.elapsed = 0.0;
        self.is_reversed = false;
        self.iteration = 0;
        self.finished = false;
        self.started = false;
    }

    /// Sets a new duration while preserving normalized progress.
    pub fn set_duration(&mut self, duration: f32) {
        let progress = self.elapsed / self.duration;
        self.duration = duration.max(0.001);
        self.elapsed = progress * self.duration;
    }

    /// Finds the segment (pair of keyframes) containing the given progress.
    fn find_segment(&self, progress: f32) -> (usize, usize) {
        // Find the first keyframe after progress
        let end_idx = self
            .keyframes
            .iter()
            .position(|k| k.time > progress)
            .unwrap_or(self.keyframes.len() - 1);

        let start_idx = if end_idx > 0 { end_idx - 1 } else { 0 };
        let end_idx = end_idx.min(self.keyframes.len() - 1);

        (start_idx, end_idx)
    }

    /// Gets the timing function for the given segment index.
    fn get_timing_for_segment(&self, segment_idx: usize) -> TimingFunction {
        if self.timing_functions.is_empty() {
            TimingFunction::Linear
        } else if segment_idx < self.timing_functions.len() {
            self.timing_functions[segment_idx]
        } else {
            // Use the last timing function for remaining segments
            self.timing_functions[self.timing_functions.len() - 1]
        }
    }
}

impl<T: Interpolate> WithCallbacks for KeyframeAnimation<T> {
    fn callbacks_mut(&mut self) -> &mut AnimationCallbacks {
        &mut self.callbacks
    }
}

/// Creates a keyframe animation from a series of (time, value) pairs.
///
/// # Example
///
/// ```
/// use lumina::math::keyframe::keyframes;
///
/// let anim = keyframes(1.0, &[
///     (0.0, 0.0_f32),
///     (0.5, 100.0),
///     (1.0, 0.0),
/// ]);
/// ```
pub fn keyframes<T: Interpolate>(duration: f32, keyframes: &[(f32, T)]) -> KeyframeAnimation<T> {
    let mut anim = KeyframeAnimation::new(duration);
    for (time, value) in keyframes {
        anim = anim.keyframe(*time, value.clone());
    }
    anim
}

#[cfg(test)]
mod tests {
    use super::*;

    // === Interpolate trait tests ===

    #[test]
    fn f32_interpolate() {
        let a = 0.0_f32;
        let b = 100.0_f32;
        assert!((a.lerp(&b, 0.0) - 0.0).abs() < 0.001);
        assert!((a.lerp(&b, 0.5) - 50.0).abs() < 0.001);
        assert!((a.lerp(&b, 1.0) - 100.0).abs() < 0.001);
    }

    #[test]
    fn f32_extrapolate() {
        let a = 0.0_f32;
        let b = 100.0_f32;
        // Extrapolation beyond [0, 1]
        assert!((a.lerp(&b, -0.5) - -50.0).abs() < 0.001);
        assert!((a.lerp(&b, 1.5) - 150.0).abs() < 0.001);
    }

    #[test]
    fn array_interpolate() {
        let a = [0.0_f32, 10.0];
        let b = [100.0, 20.0];
        let mid = a.lerp(&b, 0.5);
        assert!((mid[0] - 50.0).abs() < 0.001);
        assert!((mid[1] - 15.0).abs() < 0.001);
    }

    #[test]
    fn vec2_interpolate() {
        let a = glam::Vec2::new(0.0, 0.0);
        let b = glam::Vec2::new(100.0, 200.0);
        let mid = Interpolate::lerp(&a, &b, 0.5);
        assert!((mid.x - 50.0).abs() < 0.001);
        assert!((mid.y - 100.0).abs() < 0.001);
    }

    #[test]
    fn color_interpolate() {
        let red = Color::linear_rgb(1.0, 0.0, 0.0);
        let blue = Color::linear_rgb(0.0, 0.0, 1.0);
        let purple = Interpolate::lerp(&red, &blue, 0.5);
        assert!((purple.linear_r() - 0.5).abs() < 0.001);
        assert!((purple.linear_g() - 0.0).abs() < 0.001);
        assert!((purple.linear_b() - 0.5).abs() < 0.001);
    }

    // === Keyframe tests ===

    #[test]
    fn keyframe_clamps_time() {
        let kf = Keyframe::new(-0.5, 100.0_f32);
        assert!((kf.time - 0.0).abs() < 0.001);

        let kf = Keyframe::new(1.5, 100.0_f32);
        assert!((kf.time - 1.0).abs() < 0.001);
    }

    // === KeyframeAnimation tests ===

    #[test]
    fn two_keyframe_linear() {
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0);

        // At t=0
        let mut a = anim.clone();
        assert!((a.value().unwrap() - 0.0).abs() < 0.001);

        // At t=0.5
        a.elapsed = 0.5;
        assert!((a.value().unwrap() - 50.0).abs() < 0.001);

        // At t=1.0
        a.elapsed = 1.0;
        assert!((a.value().unwrap() - 100.0).abs() < 0.001);
    }

    #[test]
    fn three_keyframe_bounce() {
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(0.5, 100.0)
            .keyframe(1.0, 0.0);

        // At t=0.25 (quarter way to peak)
        let mut a = anim.clone();
        a.elapsed = 0.25;
        assert!((a.value().unwrap() - 50.0).abs() < 0.001);

        // At t=0.5 (peak)
        a.elapsed = 0.5;
        assert!((a.value().unwrap() - 100.0).abs() < 0.001);

        // At t=0.75 (quarter way down)
        a.elapsed = 0.75;
        assert!((a.value().unwrap() - 50.0).abs() < 0.001);
    }

    #[test]
    fn with_timing_function() {
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .timing(TimingFunction::EaseOut);

        let mut a = anim;
        a.elapsed = 0.5;
        // EaseOut should be ahead of linear at midpoint
        assert!(a.value().unwrap() > 50.0);
    }

    #[test]
    fn per_segment_timing() {
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(0.5, 50.0)
            .keyframe(1.0, 100.0)
            .timing(TimingFunction::EaseOut) // First segment
            .timing(TimingFunction::EaseIn); // Second segment

        // First segment: EaseOut (fast start)
        let mut a = anim.clone();
        a.elapsed = 0.25; // 50% of first segment
        assert!(a.value().unwrap() > 25.0); // Ahead of linear

        // Second segment: EaseIn (slow start)
        a.elapsed = 0.75; // 50% of second segment
        assert!(a.value().unwrap() < 75.0); // Behind linear
    }

    #[test]
    fn repeat_once_finishes() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::Once);

        assert!(anim.update(0.5));
        assert!(!anim.is_finished());

        assert!(!anim.update(0.6)); // Past duration
        assert!(anim.is_finished());
        assert!((anim.value().unwrap() - 100.0).abs() < 0.001);
    }

    #[test]
    fn repeat_loop() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::Loop);

        anim.update(0.5);
        assert!((anim.value().unwrap() - 50.0).abs() < 0.001);

        anim.update(0.75); // t = 1.25 → wraps to 0.25
        assert!(anim.iteration() == 1);
        assert!((anim.value().unwrap() - 25.0).abs() < 0.001);
    }

    #[test]
    fn repeat_loop_limited() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::Loop)
            .repeat_times(2);

        anim.update(0.5); // First iteration, 50%
        assert!(!anim.is_finished());

        anim.update(0.6); // Second iteration starts
        assert!(!anim.is_finished());

        anim.update(1.0); // Second iteration complete
        assert!(anim.is_finished());
    }

    #[test]
    fn repeat_pingpong() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::PingPong);

        anim.update(0.5);
        assert!((anim.value().unwrap() - 50.0).abs() < 0.001);

        anim.update(0.75); // Past end, now reversed
        // Progress wraps to 0.25, but reversed means 1.0 - 0.25 = 0.75
        assert!((anim.value().unwrap() - 75.0).abs() < 0.001);
    }

    #[test]
    fn reset() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::Loop);

        anim.update(1.5);
        assert!(anim.iteration() > 0);

        anim.reset();
        assert!((anim.progress() - 0.0).abs() < 0.001);
        assert!(anim.iteration() == 0);
    }

    #[test]
    fn keyframes_helper() {
        let anim = keyframes(1.0, &[(0.0, 0.0_f32), (0.5, 50.0), (1.0, 100.0)]);

        let mut a = anim;
        a.elapsed = 0.25;
        assert!((a.value().unwrap() - 25.0).abs() < 0.001);
    }

    #[test]
    fn single_keyframe() {
        let anim = KeyframeAnimation::new(1.0).keyframe(0.5, 42.0_f32);

        let mut a = anim;
        a.elapsed = 0.0;
        assert!((a.value().unwrap() - 42.0).abs() < 0.001);

        a.elapsed = 1.0;
        assert!((a.value().unwrap() - 42.0).abs() < 0.001);
    }

    #[test]
    fn keyframes_sorted() {
        // Add keyframes out of order
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(1.0, 100.0_f32)
            .keyframe(0.0, 0.0)
            .keyframe(0.5, 50.0);

        let mut a = anim;
        a.elapsed = 0.25;
        // Should still work correctly
        assert!((a.value().unwrap() - 25.0).abs() < 0.001);
    }

    #[test]
    fn each_segment_eases_over_its_own_span() {
        let anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(0.5, 100.0)
            .keyframe(1.0, 300.0)
            .timing(TimingFunction::EaseInOut);
        let at = |elapsed: f32| {
            let mut anim = anim.clone();
            anim.update(elapsed);
            anim.value().expect("keyframes")
        };
        // Every keyframe is reached, the middle one and the last included.
        assert_eq!(at(0.5), 100.0);
        assert_eq!(at(1.0), 300.0);
        // The symmetric ease passes each segment's middle at its middle value...
        assert!((at(0.25) - 50.0).abs() < 1e-3);
        assert!((at(0.75) - 200.0).abs() < 1e-3);
        // ...and eases out of and into each keyframe, the second segment too.
        let eased = TimingFunction::EaseInOut.evaluate(0.2);
        assert!(eased < 0.2);
        assert!((at(0.6) - (100.0 + 200.0 * eased)).abs() < 1e-3);
        assert!((at(0.9) - (300.0 - 200.0 * eased)).abs() < 1e-3);
    }

    #[test]
    fn progress_during_pingpong() {
        let mut anim = KeyframeAnimation::new(1.0)
            .keyframe(0.0, 0.0_f32)
            .keyframe(1.0, 100.0)
            .repeat(RepeatMode::PingPong);

        anim.update(0.5);
        assert!((anim.progress() - 0.5).abs() < 0.001);

        anim.update(0.75); // Wraps and reverses
        // Elapsed is 0.25 of second pass, reversed
        assert!((anim.progress() - 0.75).abs() < 0.001);
    }
}
