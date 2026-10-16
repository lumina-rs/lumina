//! Spring physics for organic animations.
//!
//! This module provides both 2D springs ([`Spring`]) and 1D springs ([`Spring1D`],
//! [`spring_step`]) for smooth, interruptible animations.
//!
//! # Choosing Between 1D and 2D Springs
//!
//! - Use [`Spring`] (2D) for position animations where X and Y should move together
//! - Use [`Spring1D`] or [`spring_step`] for independent scalar animations:
//!   - Opacity/alpha fades
//!   - Scale animations
//!   - Single-axis movement
//!   - Rotation angles
//!
//! # Example: Menu Item Animation
//!
//! ```ignore
//! use lumina::math::{Spring1D, spring_step};
//!
//! // Struct-based approach for persistent animations
//! let mut scale_spring = Spring1D::new(1.0).configure(200.0, 1.0);
//! scale_spring.set_target(1.2); // Grow on hover
//!
//! // In update loop
//! scale_spring.update(dt);
//! let scale = scale_spring.position();
//!
//! // Function-based approach for inline calculations
//! let (new_opacity, new_velocity) = spring_step(
//!     current_opacity, velocity, target_opacity,
//!     180.0, 1.0, dt
//! );
//! ```

use glam::Vec2;

/// A damped spring for smooth, interruptible animations.
///
/// Based on the critically damped spring model for natural motion.
#[derive(Debug, Clone)]
pub struct Spring {
    /// Current position
    pub current: Vec2,
    /// Target position
    pub target: Vec2,
    /// Current velocity
    pub velocity: Vec2,
    /// Stiffness coefficient (higher = faster)
    pub stiffness: f32,
    /// Damping coefficient (1.0 = critically damped)
    pub damping: f32,
}

impl Spring {
    /// Creates a new spring at the given position.
    pub fn new(position: Vec2) -> Self {
        Self {
            current: position,
            target: position,
            velocity: Vec2::ZERO,
            stiffness: 180.0,
            damping: 1.0,
        }
    }

    /// Sets the spring configuration.
    pub fn configure(mut self, stiffness: f32, damping: f32) -> Self {
        self.stiffness = stiffness;
        self.damping = damping;
        self
    }

    /// Sets the target position, interrupting any ongoing animation.
    pub fn set_target(&mut self, target: Vec2) {
        self.target = target;
    }

    /// Updates the spring physics.
    ///
    /// # Arguments
    /// * `dt` - Time delta in seconds
    ///
    /// # Returns
    /// `true` if the spring is still animating, `false` if at rest
    pub fn update(&mut self, dt: f32) -> bool {
        let delta = self.target - self.current;
        let distance = delta.length();

        // Check if at rest (within threshold and low velocity)
        if distance < 0.01 && self.velocity.length() < 0.01 {
            self.current = self.target;
            self.velocity = Vec2::ZERO;
            return false;
        }

        // Critical damping coefficient
        let critical_damping = 2.0 * self.stiffness.sqrt();
        let damping_force = critical_damping * self.damping;

        // Sub-step to maintain stability with large dt or high stiffness
        let max_dt = 1.0 / (self.stiffness.sqrt() + damping_force * 0.5).max(1.0);
        let steps = ((dt / max_dt).ceil() as usize).max(1);
        let sub_dt = dt / steps as f32;

        for _ in 0..steps {
            let d = self.target - self.current;
            if d.length() < 0.01 && self.velocity.length() < 0.01 {
                self.current = self.target;
                self.velocity = Vec2::ZERO;
                return false;
            }
            let a = d * self.stiffness - self.velocity * damping_force;
            self.velocity += a * sub_dt;
            self.current += self.velocity * sub_dt;
        }

        // Guard against numerical instability (NaN/infinity from extreme inputs)
        if !self.current.x.is_finite()
            || !self.current.y.is_finite()
            || !self.velocity.x.is_finite()
            || !self.velocity.y.is_finite()
        {
            self.current = self.target;
            self.velocity = Vec2::ZERO;
            return false;
        }

        // Sub-pixel convergence snap: when within half a pixel and per-frame
        // movement is imperceptible, snap to target to eliminate the tail.
        let distance = (self.target - self.current).length();
        let per_frame_movement = (self.velocity * dt).length();
        if distance < 0.5 && per_frame_movement < 0.25 {
            self.current = self.target;
            self.velocity = Vec2::ZERO;
            return false;
        }

        true
    }

    /// Returns the current interpolated position.
    pub fn position(&self) -> Vec2 {
        self.current
    }

    /// Returns whether the spring is currently animating.
    pub fn is_animating(&self) -> bool {
        let delta = self.target - self.current;
        delta.length() >= 0.01 || self.velocity.length() >= 0.01
    }
}

impl Default for Spring {
    fn default() -> Self {
        Self::new(Vec2::ZERO)
    }
}

/// Steps a 1D spring simulation forward.
///
/// This is a stateless function for cases where you manage spring state externally
/// or need a quick one-off calculation. For persistent animations, consider using
/// [`Spring1D`] instead.
///
/// # Arguments
/// * `current` - Current position
/// * `velocity` - Current velocity
/// * `target` - Target position
/// * `stiffness` - Spring stiffness (higher = faster, typical: 100-300)
/// * `damping` - Damping ratio (1.0 = critically damped, no overshoot)
/// * `dt` - Time delta in seconds
///
/// # Returns
/// A tuple of `(new_position, new_velocity)`.
///
/// # Example
///
/// ```
/// use lumina::math::spring_step;
///
/// let mut position = 0.0;
/// let mut velocity = 0.0;
/// let target = 100.0;
///
/// // Simulate at 60fps for ~0.5 seconds
/// for _ in 0..30 {
///     (position, velocity) = spring_step(position, velocity, target, 180.0, 1.0, 1.0/60.0);
/// }
///
/// assert!((position - target).abs() < 5.0, "Should be near target");
/// ```
pub fn spring_step(
    current: f32,
    velocity: f32,
    target: f32,
    stiffness: f32,
    damping: f32,
    dt: f32,
) -> (f32, f32) {
    let delta = target - current;

    // Check if at rest
    if delta.abs() < 0.001 && velocity.abs() < 0.001 {
        return (target, 0.0);
    }

    // Critical damping coefficient
    let critical_damping = 2.0 * stiffness.sqrt();
    let damping_force = critical_damping * damping;

    // Sub-step to maintain stability with large dt or high stiffness.
    // Semi-implicit Euler is stable when dt < 2/sqrt(stiffness). We use
    // a conservative limit and subdivide into smaller steps as needed.
    let max_dt = 1.0 / (stiffness.sqrt() + damping_force * 0.5).max(1.0);
    let steps = ((dt / max_dt).ceil() as usize).max(1);
    let sub_dt = dt / steps as f32;

    let mut pos = current;
    let mut vel = velocity;

    for _ in 0..steps {
        let d = target - pos;
        if d.abs() < 0.001 && vel.abs() < 0.001 {
            return (target, 0.0);
        }
        let a = d * stiffness - vel * damping_force;
        vel += a * sub_dt;
        pos += vel * sub_dt;
    }

    // Guard against numerical instability (NaN/infinity from extreme inputs)
    if !pos.is_finite() || !vel.is_finite() {
        return (target, 0.0);
    }

    (pos, vel)
}

/// A 1D damped spring for smooth, interruptible scalar animations.
///
/// Use this for animating single values like opacity, scale, rotation, or
/// single-axis position. For 2D position animations, use [`Spring`] instead.
///
/// # Example
///
/// ```
/// use lumina::math::Spring1D;
///
/// // Create a spring for opacity animation
/// let mut opacity = Spring1D::new(0.0);
/// opacity.set_target(1.0); // Fade in
///
/// // Configure for snappier response
/// opacity = opacity.configure(200.0, 0.8);
///
/// // In update loop
/// while opacity.update(1.0 / 60.0) {
///     // opacity.position() smoothly approaches 1.0
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Spring1D {
    /// Current position
    pub current: f32,
    /// Target position
    pub target: f32,
    /// Current velocity
    pub velocity: f32,
    /// Stiffness coefficient (higher = faster)
    pub stiffness: f32,
    /// Damping coefficient (1.0 = critically damped)
    pub damping: f32,
}

impl Spring1D {
    /// Creates a new 1D spring at the given position.
    pub fn new(position: f32) -> Self {
        Self {
            current: position,
            target: position,
            velocity: 0.0,
            stiffness: 180.0,
            damping: 1.0,
        }
    }

    /// Sets the spring configuration.
    ///
    /// # Arguments
    /// * `stiffness` - Higher values = faster animation (typical: 100-300)
    /// * `damping` - 1.0 = critically damped (no overshoot), <1.0 = bouncy
    pub fn configure(mut self, stiffness: f32, damping: f32) -> Self {
        self.stiffness = stiffness;
        self.damping = damping;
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

    /// Updates the spring physics.
    ///
    /// # Arguments
    /// * `dt` - Time delta in seconds
    ///
    /// # Returns
    /// `true` if the spring is still animating, `false` if at rest
    pub fn update(&mut self, dt: f32) -> bool {
        // For very high stiffness (like Transition::INSTANT), snap directly to avoid
        // numerical instability in the spring simulation. Semi-implicit Euler becomes
        // unstable when stiffness * dt^2 > 1.
        if self.stiffness > 5000.0 {
            self.current = self.target;
            self.velocity = 0.0;
            return false;
        }

        let (new_position, new_velocity) = spring_step(
            self.current,
            self.velocity,
            self.target,
            self.stiffness,
            self.damping,
            dt,
        );

        // Check if at rest (tight threshold for exact convergence)
        if (new_position - self.target).abs() < 0.001 && new_velocity.abs() < 0.001 {
            self.current = self.target;
            self.velocity = 0.0;
            return false;
        }

        self.current = new_position;
        self.velocity = new_velocity;
        true
    }

    /// Returns the current position.
    #[inline]
    pub fn position(&self) -> f32 {
        self.current
    }

    /// Returns whether the spring is currently animating.
    pub fn is_animating(&self) -> bool {
        (self.current - self.target).abs() >= 0.001 || self.velocity.abs() >= 0.001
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn spring_step_never_nan(
            current in -1e6_f32..1e6,
            velocity in -1e6_f32..1e6,
            target in -1e6_f32..1e6,
            stiffness in 0.1_f32..1000.0,
            damping in 0.01_f32..100.0,
            dt in 0.0001_f32..0.1,
        ) {
            let (pos, vel) = spring_step(current, velocity, target, stiffness, damping, dt);
            prop_assert!(!pos.is_nan(), "position is NaN for inputs: current={}, vel={}, target={}, stiffness={}, damping={}, dt={}", current, velocity, target, stiffness, damping, dt);
            prop_assert!(!vel.is_nan(), "velocity is NaN");
        }

        #[test]
        fn spring_step_converges_to_target(
            stiffness in 50.0_f32..1000.0,
            damping in 0.5_f32..2.0,
        ) {
            let target = 100.0;
            // Must converge at multiple framerates (5 seconds simulated)
            for fps in [20.0_f32, 30.0, 60.0, 120.0, 240.0] {
                let dt = 1.0 / fps;
                let frames = (5.0 * fps) as usize;
                let mut pos = 0.0_f32;
                let mut vel = 0.0_f32;
                for _ in 0..frames {
                    (pos, vel) = spring_step(pos, vel, target, stiffness, damping, dt);
                }
                prop_assert!(
                    (pos - target).abs() < 1.0,
                    "spring did not converge at {fps}fps: pos={pos}, target={target}, stiffness={stiffness}, damping={damping}"
                );
            }
        }

        #[test]
        fn spring1d_never_nan(
            start in -1e6_f32..1e6,
            target in -1e6_f32..1e6,
            stiffness in 0.1_f32..1000.0,
            damping in 0.01_f32..100.0,
        ) {
            let mut spring = Spring1D::new(start).configure(stiffness, damping);
            spring.set_target(target);
            for _ in 0..60 {
                spring.update(1.0 / 60.0);
            }
            prop_assert!(!spring.position().is_nan(), "Spring1D position is NaN");
            prop_assert!(!spring.velocity.is_nan(), "Spring1D velocity is NaN");
        }

        #[test]
        fn critically_damped_spring1d_never_overshoots(
            start in -1000.0_f32..1000.0,
            target in -1000.0_f32..1000.0,
            stiffness in 10.0_f32..1000.0,
            fps in prop::sample::select(vec![20.0_f32, 30.0, 60.0, 120.0, 240.0]),
        ) {
            // Critical damping is the fastest approach that never passes the
            // target, and the sub-stepped integrator keeps that at every
            // frame rate: each step moves toward the target, never past it.
            let mut spring = Spring1D::new(start).configure(stiffness, 1.0);
            spring.set_target(target);
            let toward = (target - start).signum();
            let mut previous = start;
            for _ in 0..(5.0 * fps) as usize {
                spring.update(1.0 / fps);
                let x = spring.position();
                prop_assert!((x - previous) * toward >= 0.0, "turned back to {x} from {previous}");
                prop_assert!((target - x) * toward >= 0.0, "passed {target}, at {x}");
                previous = x;
            }
        }

        // --- Spring (2D) property tests ---

        #[test]
        fn spring_never_nan(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target_x in -1000.0_f32..1000.0,
            target_y in -1000.0_f32..1000.0,
            stiffness in 10.0_f32..500.0,
            damping in 1.0_f32..50.0,
            dt in 0.001_f32..0.02,
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y))
                .configure(stiffness, damping);
            spring.set_target(Vec2::new(target_x, target_y));
            for _ in 0..120 {
                spring.update(dt);
                let pos = spring.position();
                prop_assert!(pos.x.is_finite(), "Spring x is not finite: {}", pos.x);
                prop_assert!(pos.y.is_finite(), "Spring y is not finite: {}", pos.y);
                prop_assert!(spring.velocity.x.is_finite(), "Spring vel.x not finite");
                prop_assert!(spring.velocity.y.is_finite(), "Spring vel.y not finite");
            }
        }

        #[test]
        fn spring_converges_to_target(
            start_x in -1000.0_f32..1000.0,
            start_y in -1000.0_f32..1000.0,
            target_x in -1000.0_f32..1000.0,
            target_y in -1000.0_f32..1000.0,
            stiffness in 50.0_f32..500.0,
            damping in 0.5_f32..5.0,
        ) {
            let start = Vec2::new(start_x, start_y);
            let target = Vec2::new(target_x, target_y);
            let mut spring = Spring::new(start).configure(stiffness, damping);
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
            stiffness in 10.0_f32..500.0,
            damping in 1.0_f32..50.0,
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y))
                .configure(stiffness, damping);
            spring.set_target(Vec2::new(target_x, target_y));
            for _ in 0..5000 {
                let animating = spring.update(1.0 / 60.0);
                if !animating {
                    let pos = spring.position();
                    let tgt = spring.target;
                    prop_assert!(
                        (pos - tgt).length() < 1e-4,
                        "Settled spring position != target: pos={:?}, tgt={:?}", pos, tgt
                    );
                    prop_assert!(
                        spring.velocity.length() < 1e-4,
                        "Settled spring velocity != zero: {:?}", spring.velocity
                    );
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
            stiffness in 10.0_f32..500.0,
            damping in 1.0_f32..50.0,
            steps_before in 1_usize..30,
        ) {
            let mut spring = Spring::new(Vec2::new(start_x, start_y))
                .configure(stiffness, damping);
            spring.set_target(Vec2::new(target1_x, target1_y));
            for _ in 0..steps_before {
                spring.update(1.0 / 60.0);
            }
            let pos_before = spring.position();
            spring.set_target(Vec2::new(target2_x, target2_y));
            let pos_after = spring.position();
            // Position must not change on retarget (use is_finite check since
            // NaN != NaN would fail equality, but NaN is now prevented by the
            // instability guard in update())
            prop_assert!(
                pos_before == pos_after,
                "Retarget teleported position: before={:?}, after={:?}", pos_before, pos_after
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn spring_reaches_target() {
        let mut spring = Spring::new(Vec2::ZERO);
        spring.set_target(Vec2::new(100.0, 50.0));

        // Simulate for 1 second at 60fps
        for _ in 0..60 {
            spring.update(1.0 / 60.0);
        }

        let distance = (spring.current - spring.target).length();
        assert!(
            distance < 1.0,
            "Spring should be near target after 1 second"
        );
    }

    #[test]
    fn spring_comes_to_rest() {
        let mut spring = Spring::new(Vec2::ZERO);
        spring.set_target(Vec2::new(10.0, 10.0));

        // Simulate until at rest or timeout
        let mut animating = true;
        for _ in 0..1000 {
            animating = spring.update(1.0 / 60.0);
            if !animating {
                break;
            }
        }

        assert!(!animating, "Spring should come to rest");
        assert_eq!(spring.current, spring.target);
    }

    #[test]
    fn spring_can_be_interrupted() {
        let mut spring = Spring::new(Vec2::ZERO);
        spring.set_target(Vec2::new(100.0, 0.0));

        // Simulate for a bit
        for _ in 0..10 {
            spring.update(1.0 / 60.0);
        }

        // Interrupt with new target
        spring.set_target(Vec2::new(-100.0, 0.0));

        // Continue simulation
        for _ in 0..120 {
            spring.update(1.0 / 60.0);
        }

        let distance = (spring.current - spring.target).length();
        assert!(
            distance < 1.0,
            "Spring should reach new target after interruption"
        );
    }

    // 1D spring tests

    #[test]
    fn spring_step_reaches_target() {
        let mut position = 0.0;
        let mut velocity = 0.0;
        let target = 100.0;

        // Simulate for 1 second at 60fps
        for _ in 0..60 {
            (position, velocity) = spring_step(position, velocity, target, 180.0, 1.0, 1.0 / 60.0);
        }

        assert!(
            (position - target).abs() < 1.0,
            "spring_step should reach near target: got {}, expected {}",
            position,
            target
        );
    }

    #[test]
    fn spring_step_snaps_when_close() {
        let (position, velocity) = spring_step(99.9999, 0.0001, 100.0, 180.0, 1.0, 1.0 / 60.0);
        assert_eq!(position, 100.0, "Should snap to target when very close");
        assert_eq!(velocity, 0.0, "Velocity should be zero when snapped");
    }

    #[test]
    fn spring1d_reaches_target() {
        let mut spring = Spring1D::new(0.0);
        spring.set_target(100.0);

        // Simulate for 1 second at 60fps
        for _ in 0..60 {
            spring.update(1.0 / 60.0);
        }

        assert!(
            (spring.position() - 100.0).abs() < 1.0,
            "Spring1D should be near target: got {}",
            spring.position()
        );
    }

    #[test]
    fn spring1d_comes_to_rest() {
        let mut spring = Spring1D::new(0.0);
        spring.set_target(10.0);

        let mut animating = true;
        for _ in 0..1000 {
            animating = spring.update(1.0 / 60.0);
            if !animating {
                break;
            }
        }

        assert!(!animating, "Spring1D should come to rest");
        assert_eq!(spring.current, spring.target);
    }

    #[test]
    fn spring1d_configure_affects_behavior() {
        // High stiffness spring should reach target faster
        let mut fast = Spring1D::new(0.0).configure(300.0, 1.0);
        let mut slow = Spring1D::new(0.0).configure(50.0, 1.0);

        fast.set_target(100.0);
        slow.set_target(100.0);

        // Simulate for 0.25 seconds
        for _ in 0..15 {
            fast.update(1.0 / 60.0);
            slow.update(1.0 / 60.0);
        }

        assert!(
            fast.position() > slow.position(),
            "Higher stiffness should move faster: fast={}, slow={}",
            fast.position(),
            slow.position()
        );
    }

    #[test]
    fn spring1d_with_velocity_launches_from_momentum() {
        // The builder records the initial velocity...
        assert_eq!(Spring1D::new(0.0).with_velocity(30.0).velocity, 30.0);

        // ...and that momentum carries the spring even when it starts already
        // at its target (no spring force yet), where a spring from rest stays put.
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
    fn under_damped_spring1d_rings_past_its_target_and_back() {
        for fps in [20.0, 60.0, 240.0] {
            let mut spring = Spring1D::new(20.0).configure(200.0, 0.5);
            spring.set_target(200.0);
            let positions: Vec<f32> = (0..(2.0 * fps) as usize)
                .map(|_| {
                    spring.update(1.0 / fps);
                    spring.position()
                })
                .collect();
            let (peak, &highest) = positions
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .expect("positions");
            // Damping 0.5 overshoots by 16% of the 180 px travel in closed
            // form; the integrator keeps most of it even at 20 fps.
            assert!(highest > 218.0, "{fps} fps: peaks at {highest}");
            assert!(
                positions[peak..].iter().any(|&x| x < 200.0),
                "{fps} fps: never swings back under the target"
            );
        }
    }

    #[test]
    fn spring1d_retarget_carries_its_velocity() {
        let mut moving = Spring1D::new(50.0).configure(180.0, 1.0);
        moving.set_target(350.0);
        for _ in 0..5 {
            moving.update(1.0 / 20.0);
        }
        let (position, velocity) = (moving.position(), moving.velocity);
        assert!(velocity > 0.0, "heading for 350");

        moving.set_target(50.0);
        assert_eq!(
            (moving.position(), moving.velocity),
            (position, velocity),
            "retargeting moves nothing by itself"
        );
        // Turned back, the moving spring's momentum still carries it right,
        // so after a step it is right of a spring set off from rest there.
        let mut restarted = Spring1D::new(position).configure(180.0, 1.0);
        restarted.set_target(50.0);
        moving.update(1.0 / 20.0);
        restarted.update(1.0 / 20.0);
        assert!(
            moving.position() > restarted.position(),
            "momentum lost: {} vs {} from rest",
            moving.position(),
            restarted.position()
        );
    }

    #[test]
    fn spring1d_snap_to_target() {
        let mut spring = Spring1D::new(0.0);
        spring.set_target(100.0);
        spring.velocity = 50.0; // Give it some velocity

        spring.snap_to_target();

        assert_eq!(spring.position(), 100.0);
        assert_eq!(spring.velocity, 0.0);
        assert!(!spring.is_animating());
    }
}
