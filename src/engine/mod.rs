//! High-refresh rendering engine.
//!
//! This module handles:
//! - Decoupled simulation and render loops
//! - State interpolation for smooth animations
//! - Damage tracking for efficient partial redraws

use std::time::{Duration, Instant};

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
