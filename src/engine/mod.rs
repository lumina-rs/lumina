//! High-refresh rendering engine.
//!
//! This module handles:
//! - Decoupled simulation and render loops
//! - State interpolation for smooth animations
//! - Damage tracking for efficient partial redraws

use std::time::{Duration, Instant};

mod damage;
mod interpolation;

pub use damage::{DamageRegion, DamageTracker};
pub use interpolation::{InterpolatedQuad, InterpolatedState, QuadState};

/// The main engine that drives the simulation and render loops.
pub struct Engine {
    /// Last simulation tick time
    last_tick: Instant,
    /// Simulation tick rate (e.g., 240Hz)
    tick_rate: Duration,
    /// Accumulated time since last tick
    accumulator: Duration,
}

impl Engine {
    /// Creates a new engine with the specified tick rate.
    pub fn new(tick_rate_hz: u32) -> Self {
        Self {
            last_tick: Instant::now(),
            tick_rate: Duration::from_secs_f64(1.0 / tick_rate_hz as f64),
            accumulator: Duration::ZERO,
        }
    }

    /// Updates the engine, returning the interpolation factor for rendering.
    ///
    /// Call this at the start of each frame. The returned alpha value (0.0-1.0)
    /// should be used to interpolate between the previous and current simulation state.
    pub fn update(&mut self) -> (u32, f32) {
        let now = Instant::now();
        let frame_time = now - self.last_tick;
        self.last_tick = now;
        self.accumulator += frame_time;

        // Count how many simulation ticks to run
        let mut ticks = 0u32;
        while self.accumulator >= self.tick_rate {
            self.accumulator -= self.tick_rate;
            ticks += 1;
        }

        // Calculate interpolation factor
        let alpha = self.accumulator.as_secs_f32() / self.tick_rate.as_secs_f32();

        (ticks, alpha)
    }

    /// Returns the configured tick rate.
    pub fn tick_rate(&self) -> Duration {
        self.tick_rate
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new(240) // 240Hz default tick rate
    }
}

impl Engine {
    /// Creates an interpolated state collection with the engine's tick rate context.
    ///
    /// This is a convenience method to create a properly configured InterpolatedState.
    pub fn create_interpolated_state(&self) -> InterpolatedState {
        InterpolatedState::new()
    }

    /// Creates an interpolated state collection with pre-allocated capacity.
    pub fn create_interpolated_state_with_capacity(&self, capacity: usize) -> InterpolatedState {
        InterpolatedState::with_capacity(capacity)
    }

    /// Returns the simulation tick rate in Hz.
    #[inline]
    pub fn tick_rate_hz(&self) -> u32 {
        (1.0 / self.tick_rate.as_secs_f64()).round() as u32
    }

    /// Returns true if a simulation tick should be run this frame.
    ///
    /// Use this for a simpler update pattern where you don't need
    /// the exact tick count.
    #[inline]
    pub fn should_tick(&self) -> bool {
        self.accumulator >= self.tick_rate
    }

    /// Runs a single simulation tick if enough time has accumulated.
    ///
    /// Returns true if a tick was consumed, false otherwise.
    /// Call this in a loop to consume all pending ticks.
    pub fn consume_tick(&mut self) -> bool {
        if self.accumulator >= self.tick_rate {
            self.accumulator -= self.tick_rate;
            true
        } else {
            false
        }
    }

    /// Updates timing and returns the interpolation alpha without consuming ticks.
    ///
    /// Use this when you want manual control over tick consumption.
    pub fn update_timing(&mut self) -> f32 {
        let now = Instant::now();
        let frame_time = now - self.last_tick;
        self.last_tick = now;
        self.accumulator += frame_time;

        self.accumulator.as_secs_f32() / self.tick_rate.as_secs_f32()
    }

    /// Returns the current interpolation alpha (0.0-1.0).
    ///
    /// This represents how far we are between the previous tick and the next.
    #[inline]
    pub fn interpolation_alpha(&self) -> f32 {
        (self.accumulator.as_secs_f32() / self.tick_rate.as_secs_f32()).min(1.0)
    }

    /// Resets the engine timing state.
    ///
    /// Call this when resuming from a pause or after loading.
    pub fn reset(&mut self) {
        self.last_tick = Instant::now();
        self.accumulator = Duration::ZERO;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn test_engine_tick_rate() {
        let engine = Engine::new(120);
        assert_eq!(engine.tick_rate_hz(), 120);
    }

    #[test]
    fn test_engine_update() {
        let mut engine = Engine::new(60);

        // Sleep a bit to accumulate time
        thread::sleep(Duration::from_millis(20));

        let (ticks, alpha) = engine.update();

        // Should have at least 1 tick after 20ms at 60Hz (16.67ms/tick)
        assert!(ticks >= 1);
        assert!(alpha >= 0.0 && alpha <= 1.0);
    }

    #[test]
    fn test_engine_interpolation_alpha() {
        let engine = Engine::new(240);
        let alpha = engine.interpolation_alpha();
        assert!(alpha >= 0.0 && alpha <= 1.0);
    }

    #[test]
    fn test_engine_reset() {
        let mut engine = Engine::new(240);
        thread::sleep(Duration::from_millis(10));
        engine.reset();
        assert!(engine.accumulator == Duration::ZERO);
    }
}
