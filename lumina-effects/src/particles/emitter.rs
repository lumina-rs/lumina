//! Particle emitter definition.

use super::Particle;
use glam::Vec2;

/// Emitter that spawns particles.
#[derive(Debug, Clone)]
pub struct ParticleEmitter {
    /// Emitter position
    pub position: Vec2,
    /// Spawn rate (particles per second)
    pub rate: f32,
    /// Velocity range (min, max)
    pub velocity_range: (Vec2, Vec2),
    /// Size range (start_min, start_max, end_min, end_max)
    pub size_range: (f32, f32),
    /// End size range
    pub size_end_range: (f32, f32),
    /// Lifetime range (min, max) in seconds
    pub lifetime_range: (f32, f32),
    /// Starting color
    pub color_start: [f32; 4],
    /// Ending color
    pub color_end: [f32; 4],
    /// Whether emitter is active
    pub active: bool,
    /// Time accumulator for spawning
    pub(crate) accumulator: f32,
    /// Random seed for deterministic spawning
    seed: u32,
}

impl ParticleEmitter {
    /// Create a new emitter at the given position.
    pub fn new(position: Vec2, rate: f32) -> Self {
        Self {
            position,
            rate,
            velocity_range: (Vec2::new(-50.0, -100.0), Vec2::new(50.0, -50.0)),
            size_range: (2.0, 6.0),
            size_end_range: (0.0, 1.0),
            lifetime_range: (0.5, 1.5),
            color_start: [1.0, 1.0, 1.0, 1.0],
            color_end: [1.0, 1.0, 1.0, 0.0],
            active: false,
            accumulator: 0.0,
            seed: 12345,
        }
    }

    /// Create a fire particle emitter preset.
    pub fn fire(position: Vec2, rate: f32) -> Self {
        Self {
            position,
            rate,
            velocity_range: (Vec2::new(-30.0, -150.0), Vec2::new(30.0, -80.0)),
            size_range: (3.0, 8.0),
            size_end_range: (0.0, 2.0),
            lifetime_range: (0.3, 0.8),
            color_start: [1.0, 0.8, 0.2, 1.0],  // Yellow
            color_end: [1.0, 0.2, 0.0, 0.0],    // Red, fading
            active: true,
            accumulator: 0.0,
            seed: 12345,
        }
    }

    /// Create an ember particle emitter preset.
    pub fn ember(position: Vec2, rate: f32) -> Self {
        Self {
            position,
            rate,
            velocity_range: (Vec2::new(-20.0, -40.0), Vec2::new(20.0, -20.0)),
            size_range: (1.0, 3.0),
            size_end_range: (0.0, 0.5),
            lifetime_range: (1.0, 3.0),
            color_start: [1.0, 0.5, 0.1, 1.0],  // Orange
            color_end: [0.5, 0.1, 0.0, 0.0],    // Dark red, fading
            active: true,
            accumulator: 0.0,
            seed: 54321,
        }
    }

    /// Create a debris particle emitter preset.
    pub fn debris(position: Vec2, rate: f32) -> Self {
        Self {
            position,
            rate,
            velocity_range: (Vec2::new(-200.0, -200.0), Vec2::new(200.0, 200.0)),
            size_range: (2.0, 8.0),
            size_end_range: (2.0, 8.0), // Debris doesn't shrink
            lifetime_range: (0.5, 1.5),
            color_start: [0.4, 0.4, 0.4, 1.0],  // Gray
            color_end: [0.2, 0.2, 0.2, 0.0],    // Dark gray, fading
            active: true,
            accumulator: 0.0,
            seed: 98765,
        }
    }

    /// Create a spark particle emitter preset.
    pub fn spark(position: Vec2, rate: f32) -> Self {
        Self {
            position,
            rate,
            velocity_range: (Vec2::new(-100.0, -100.0), Vec2::new(100.0, 100.0)),
            size_range: (1.0, 2.0),
            size_end_range: (0.0, 0.5),
            lifetime_range: (0.1, 0.3),
            color_start: [1.0, 1.0, 0.8, 1.0],  // Bright white-yellow
            color_end: [1.0, 0.8, 0.2, 0.0],    // Yellow, fading
            active: true,
            accumulator: 0.0,
            seed: 11111,
        }
    }

    /// Get spawn interval based on rate.
    pub fn spawn_interval(&self) -> f32 {
        if self.rate <= 0.0 {
            f32::MAX
        } else {
            1.0 / self.rate
        }
    }

    /// Spawn a new particle with randomized properties.
    pub fn spawn(&mut self) -> Particle {
        // Simple pseudo-random using seed
        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        let r1 = (self.seed >> 16) as f32 / 65535.0;

        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        let r2 = (self.seed >> 16) as f32 / 65535.0;

        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        let r3 = (self.seed >> 16) as f32 / 65535.0;

        self.seed = self.seed.wrapping_mul(1103515245).wrapping_add(12345);
        let r4 = (self.seed >> 16) as f32 / 65535.0;

        let velocity = Vec2::new(
            self.velocity_range.0.x + (self.velocity_range.1.x - self.velocity_range.0.x) * r1,
            self.velocity_range.0.y + (self.velocity_range.1.y - self.velocity_range.0.y) * r2,
        );

        let size_start = self.size_range.0 + (self.size_range.1 - self.size_range.0) * r3;
        let size_end = self.size_end_range.0 + (self.size_end_range.1 - self.size_end_range.0) * r3;
        let lifetime = self.lifetime_range.0 + (self.lifetime_range.1 - self.lifetime_range.0) * r4;

        Particle {
            position: self.position,
            velocity,
            acceleration: Vec2::ZERO,
            color_start: self.color_start,
            color_end: self.color_end,
            size_start,
            size_end,
            lifetime,
            age: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emitter_creation() {
        let emitter = ParticleEmitter::new(Vec2::new(100.0, 100.0), 50.0);
        assert_eq!(emitter.position, Vec2::new(100.0, 100.0));
        assert_eq!(emitter.rate, 50.0);
        assert!(!emitter.active);
    }

    #[test]
    fn spawn_interval() {
        let emitter = ParticleEmitter::new(Vec2::ZERO, 100.0);
        assert!((emitter.spawn_interval() - 0.01).abs() < 0.001);
    }

    #[test]
    fn spawn_particle() {
        let mut emitter = ParticleEmitter::new(Vec2::new(50.0, 50.0), 10.0);
        let particle = emitter.spawn();

        assert_eq!(particle.position, Vec2::new(50.0, 50.0));
        assert_eq!(particle.age, 0.0);
        assert!(particle.lifetime >= emitter.lifetime_range.0);
        assert!(particle.lifetime <= emitter.lifetime_range.1);
    }

    #[test]
    fn fire_preset() {
        let emitter = ParticleEmitter::fire(Vec2::ZERO, 100.0);
        assert!(emitter.active);
        assert!(emitter.color_start[0] > 0.9); // Bright
    }

    #[test]
    fn debris_preset() {
        let emitter = ParticleEmitter::debris(Vec2::ZERO, 50.0);
        assert!(emitter.active);
        // Debris should have equal start/end sizes
        assert_eq!(emitter.size_range, emitter.size_end_range);
    }
}
