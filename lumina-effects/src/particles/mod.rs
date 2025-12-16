//! Minimal particle system for effect enhancement.
//!
//! Provides fire, ember, debris, and spark particles to enhance
//! dissolution effects.

mod emitter;
mod particle;

pub use emitter::ParticleEmitter;
pub use particle::Particle;

use glam::Vec2;
use lumina::QuadInstance;

/// Particle system with object pooling.
///
/// Manages a fixed pool of particles, recycling them as they expire.
pub struct ParticleSystem {
    /// Particle pool
    particles: Vec<Particle>,
    /// Maximum particles (pool size)
    max_particles: usize,
    /// Active emitters
    emitters: Vec<ParticleEmitter>,
    /// Gravity acceleration
    gravity: Vec2,
}

impl ParticleSystem {
    /// Create a new particle system with the given capacity.
    pub fn new(max_particles: usize) -> Self {
        Self {
            particles: Vec::with_capacity(max_particles),
            max_particles,
            emitters: Vec::new(),
            gravity: Vec2::new(0.0, 98.0), // Pixels per second squared
        }
    }

    /// Set the gravity vector.
    pub fn set_gravity(&mut self, gravity: Vec2) {
        self.gravity = gravity;
    }

    /// Add an emitter and return its index.
    pub fn add_emitter(&mut self, emitter: ParticleEmitter) -> usize {
        let index = self.emitters.len();
        self.emitters.push(emitter);
        index
    }

    /// Remove an emitter by index.
    pub fn remove_emitter(&mut self, index: usize) {
        if index < self.emitters.len() {
            self.emitters.remove(index);
        }
    }

    /// Clear all emitters.
    pub fn clear_emitters(&mut self) {
        self.emitters.clear();
    }

    /// Update all particles and emitters.
    pub fn update(&mut self, dt: f32) {
        // Spawn new particles from emitters
        for emitter in &mut self.emitters {
            if !emitter.active {
                continue;
            }

            emitter.accumulator += dt;

            while emitter.accumulator >= emitter.spawn_interval()
                && self.particles.len() < self.max_particles
            {
                emitter.accumulator -= emitter.spawn_interval();
                let particle = emitter.spawn();
                self.particles.push(particle);
            }
        }

        // Update existing particles
        let gravity = self.gravity;
        self.particles.retain_mut(|p| {
            p.age += dt;
            if p.age >= p.lifetime {
                return false; // Remove expired
            }

            // Apply gravity
            p.velocity += gravity * dt;

            // Apply acceleration
            p.velocity += p.acceleration * dt;

            // Update position
            p.position += p.velocity * dt;

            true
        });
    }

    /// Get the number of active particles.
    pub fn active_count(&self) -> usize {
        self.particles.len()
    }

    /// Get the maximum particle count.
    pub fn max_count(&self) -> usize {
        self.max_particles
    }

    /// Get all active particles.
    pub fn particles(&self) -> &[Particle] {
        &self.particles
    }

    /// Generate quad instances for rendering.
    pub fn to_instances(&self, output: &mut Vec<QuadInstance>) {
        for p in &self.particles {
            let t = p.age / p.lifetime;

            // Interpolate color
            let color = [
                p.color_start[0] + (p.color_end[0] - p.color_start[0]) * t,
                p.color_start[1] + (p.color_end[1] - p.color_start[1]) * t,
                p.color_start[2] + (p.color_end[2] - p.color_start[2]) * t,
                p.color_start[3] + (p.color_end[3] - p.color_start[3]) * t,
            ];

            // Interpolate size
            let size = p.size_start + (p.size_end - p.size_start) * t;

            let quad = QuadInstance::default()
                .at(p.position.x - size * 0.5, p.position.y - size * 0.5)
                .size(size, size)
                .color(color[0], color[1], color[2], color[3]);

            output.push(quad);
        }
    }

    /// Clear all particles.
    pub fn clear(&mut self) {
        self.particles.clear();
    }

    /// Reset the system (clear particles and emitters).
    pub fn reset(&mut self) {
        self.particles.clear();
        self.emitters.clear();
    }
}

impl Default for ParticleSystem {
    fn default() -> Self {
        Self::new(1000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_creation() {
        let system = ParticleSystem::new(500);
        assert_eq!(system.max_count(), 500);
        assert_eq!(system.active_count(), 0);
    }

    #[test]
    fn add_remove_emitter() {
        let mut system = ParticleSystem::new(100);

        let emitter = ParticleEmitter::new(Vec2::ZERO, 10.0);
        let idx = system.add_emitter(emitter);

        assert_eq!(system.emitters.len(), 1);

        system.remove_emitter(idx);
        assert_eq!(system.emitters.len(), 0);
    }

    #[test]
    fn particles_spawn() {
        let mut system = ParticleSystem::new(100);

        let mut emitter = ParticleEmitter::new(Vec2::new(100.0, 100.0), 100.0);
        emitter.active = true;
        system.add_emitter(emitter);

        // Run for a bit
        for _ in 0..10 {
            system.update(1.0 / 60.0);
        }

        assert!(system.active_count() > 0);
    }

    #[test]
    fn particles_expire() {
        let mut system = ParticleSystem::new(100);

        let mut emitter = ParticleEmitter::new(Vec2::ZERO, 1000.0);
        emitter.active = true;
        emitter.lifetime_range = (0.1, 0.1); // Very short life
        system.add_emitter(emitter);

        // Spawn some
        system.update(0.05);
        let count = system.active_count();
        assert!(count > 0);

        // Let them expire
        system.update(0.2);
        assert!(system.active_count() < count);
    }
}
