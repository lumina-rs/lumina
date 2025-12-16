//! Individual particle definition.

use glam::Vec2;

/// A single particle in the system.
#[derive(Debug, Clone)]
pub struct Particle {
    /// Current position
    pub position: Vec2,
    /// Current velocity
    pub velocity: Vec2,
    /// Acceleration (constant force)
    pub acceleration: Vec2,
    /// Starting color (RGBA)
    pub color_start: [f32; 4],
    /// Ending color (RGBA)
    pub color_end: [f32; 4],
    /// Starting size
    pub size_start: f32,
    /// Ending size
    pub size_end: f32,
    /// Total lifetime in seconds
    pub lifetime: f32,
    /// Current age in seconds
    pub age: f32,
}

impl Particle {
    /// Create a new particle at the given position.
    pub fn new(position: Vec2) -> Self {
        Self {
            position,
            velocity: Vec2::ZERO,
            acceleration: Vec2::ZERO,
            color_start: [1.0, 1.0, 1.0, 1.0],
            color_end: [1.0, 1.0, 1.0, 0.0],
            size_start: 4.0,
            size_end: 0.0,
            lifetime: 1.0,
            age: 0.0,
        }
    }

    /// Get normalized age (0.0 = just born, 1.0 = about to expire).
    pub fn normalized_age(&self) -> f32 {
        (self.age / self.lifetime).clamp(0.0, 1.0)
    }

    /// Check if particle has expired.
    pub fn is_expired(&self) -> bool {
        self.age >= self.lifetime
    }

    /// Get interpolated color at current age.
    pub fn current_color(&self) -> [f32; 4] {
        let t = self.normalized_age();
        [
            self.color_start[0] + (self.color_end[0] - self.color_start[0]) * t,
            self.color_start[1] + (self.color_end[1] - self.color_start[1]) * t,
            self.color_start[2] + (self.color_end[2] - self.color_start[2]) * t,
            self.color_start[3] + (self.color_end[3] - self.color_start[3]) * t,
        ]
    }

    /// Get interpolated size at current age.
    pub fn current_size(&self) -> f32 {
        let t = self.normalized_age();
        self.size_start + (self.size_end - self.size_start) * t
    }
}

impl Default for Particle {
    fn default() -> Self {
        Self::new(Vec2::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn particle_creation() {
        let p = Particle::new(Vec2::new(100.0, 200.0));
        assert_eq!(p.position, Vec2::new(100.0, 200.0));
        assert_eq!(p.age, 0.0);
    }

    #[test]
    fn normalized_age() {
        let mut p = Particle::new(Vec2::ZERO);
        p.lifetime = 2.0;
        p.age = 1.0;
        assert!((p.normalized_age() - 0.5).abs() < 0.01);
    }

    #[test]
    fn is_expired() {
        let mut p = Particle::new(Vec2::ZERO);
        p.lifetime = 1.0;

        p.age = 0.5;
        assert!(!p.is_expired());

        p.age = 1.0;
        assert!(p.is_expired());
    }

    #[test]
    fn color_interpolation() {
        let mut p = Particle::new(Vec2::ZERO);
        p.color_start = [1.0, 0.0, 0.0, 1.0];
        p.color_end = [0.0, 1.0, 0.0, 0.0];
        p.lifetime = 1.0;
        p.age = 0.5;

        let color = p.current_color();
        assert!((color[0] - 0.5).abs() < 0.01);
        assert!((color[1] - 0.5).abs() < 0.01);
    }
}
