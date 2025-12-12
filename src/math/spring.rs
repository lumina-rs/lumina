//! Spring physics for organic animations.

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
}
