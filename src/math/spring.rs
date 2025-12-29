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

        // Spring force: F = -kx - cv
        let spring_force = delta * self.stiffness;
        let damping = self.velocity * damping_force;
        let acceleration = spring_force - damping;

        // Semi-implicit Euler integration
        self.velocity += acceleration * dt;
        self.current += self.velocity * dt;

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

    // Spring force: F = kx - cv
    let spring_force = delta * stiffness;
    let damping_term = velocity * damping_force;
    let acceleration = spring_force - damping_term;

    // Semi-implicit Euler integration
    let new_velocity = velocity + acceleration * dt;
    let new_position = current + new_velocity * dt;

    (new_position, new_velocity)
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

        // Check if at rest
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_reaches_target() {
        let mut spring = Spring::new(Vec2::ZERO);
        spring.set_target(Vec2::new(100.0, 50.0));

        // Simulate for 1 second at 60fps
        for _ in 0..60 {
            spring.update(1.0 / 60.0);
        }

        let distance = (spring.current - spring.target).length();
        assert!(distance < 1.0, "Spring should be near target after 1 second");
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
        assert!(distance < 1.0, "Spring should reach new target after interruption");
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
