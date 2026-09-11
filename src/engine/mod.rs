//! High-refresh rendering engine.
//!
//! This module handles:
//! - Decoupled simulation and render loops
//! - State interpolation for smooth animations
//! - Damage tracking for efficient partial redraws
//! - Late-latching cursor input for low-latency rendering
//! - HiDPI scale factor management for coordinate conversion

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;
use web_time::Instant;

pub mod activity;
mod damage;
mod interpolation;
pub mod pacer;

pub use activity::ActivityState;
pub use damage::{DamageRegion, DamageTracker};
pub use interpolation::{InterpolatedQuad, InterpolatedState, QuadState};
pub use pacer::{DecideInputs, FramePacer, Pace};

pub use crate::backend::cursors::{CursorPosition, LateUniforms};

/// The main engine that drives the simulation and render loops.
///
/// The Engine provides:
/// - Simulation timing with configurable tick rate (default 240Hz)
/// - Interpolation between simulation ticks for smooth rendering
/// - Late-latching cursor input for minimal input-to-display latency
/// - HiDPI scale factor management for automatic coordinate conversion
///
/// # Cursor Coordinate Handling
///
/// The Engine manages HiDPI scale factor for cursor coordinate conversion.
/// Use [`update_cursor_physical`](Self::update_cursor_physical) to pass raw
/// physical pixel coordinates from window events - the Engine will automatically
/// convert them to logical coordinates.
///
/// ```no_run
/// use lumina::Engine;
///
/// let mut engine = Engine::new(240);
///
/// // Set scale factor once after window creation
/// engine.set_scale_factor(2.0); // For a 2x Retina display
///
/// // In CursorMoved event handler, pass physical coordinates directly
/// // (from winit: position.x, position.y are physical pixels)
/// engine.update_cursor_physical(200.0, 400.0);
///
/// // Read logical coordinates (100.0, 200.0)
/// let (x, y) = engine.cursor().read();
/// ```
pub struct Engine {
    /// Last simulation tick time
    last_tick: Instant,
    /// Simulation tick rate (e.g., 240Hz)
    tick_rate: Duration,
    /// Accumulated time since last tick
    accumulator: Duration,
    /// Late-latching cursor position (thread-safe)
    cursor: CursorPosition,
    /// HiDPI scale factor for coordinate conversion (stored as f32 bits)
    scale_factor: AtomicU32,
}

impl Engine {
    /// Creates a new engine with the specified tick rate.
    ///
    /// The engine starts with a scale factor of 1.0. Call [`set_scale_factor`](Self::set_scale_factor)
    /// after window creation to set the correct HiDPI scale.
    pub fn new(tick_rate_hz: u32) -> Self {
        Self {
            last_tick: Instant::now(),
            tick_rate: Duration::from_secs_f64(1.0 / tick_rate_hz as f64),
            accumulator: Duration::ZERO,
            cursor: CursorPosition::new(),
            scale_factor: AtomicU32::new(1.0_f32.to_bits()),
        }
    }

    /// Updates the engine, returning the interpolation factor for rendering.
    ///
    /// Call this at the start of each frame. The returned alpha value (0.0-1.0)
    /// should be used to interpolate between the previous and current simulation state.
    ///
    /// # Timing Behavior
    ///
    /// When display and simulation rates are similar (e.g., both 240Hz), timing jitter
    /// can cause inconsistent tick counts (0, 1, or 2 ticks per frame). To prevent
    /// visual discontinuities:
    /// - The accumulator is capped to prevent runaway values
    /// - Alpha is clamped to [0, 1] for consistent interpolation
    pub fn update(&mut self) -> (u32, f32) {
        let _span = tracing::trace_span!("Engine::update").entered();
        let now = Instant::now();
        let frame_time = now - self.last_tick;
        self.last_tick = now;
        self.accumulator += frame_time;

        // Cap accumulator to prevent spiral when frames are slow.
        // Allow at most 4 ticks per frame to handle brief hitches gracefully
        // while preventing unbounded accumulation.
        let max_accumulator = self.tick_rate * 4;
        if self.accumulator > max_accumulator {
            self.accumulator = max_accumulator;
        }

        let mut ticks = 0u32;
        while self.accumulator >= self.tick_rate {
            self.accumulator -= self.tick_rate;
            ticks += 1;
        }

        // Calculate interpolation factor, clamped to [0, 1]
        // Due to timing precision, alpha can occasionally exceed 1.0
        let alpha = (self.accumulator.as_secs_f32() / self.tick_rate.as_secs_f32()).clamp(0.0, 1.0);

        tracing::trace!(
            ticks,
            alpha,
            frame_time_ms = frame_time.as_secs_f32() * 1000.0
        );
        (ticks, alpha)
    }

    /// Returns the configured tick rate.
    pub fn tick_rate(&self) -> Duration {
        self.tick_rate
    }
}

impl Default for Engine {
    /// Creates an engine with 240Hz tick rate and 1.0 scale factor.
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
    /// The accumulator is capped to prevent death spirals after long pauses.
    pub fn update_timing(&mut self) -> f32 {
        let now = Instant::now();
        let frame_time = now - self.last_tick;
        self.last_tick = now;
        self.accumulator += frame_time;

        // Cap accumulator to prevent spiral when frames are slow (same as update())
        let max_accumulator = self.tick_rate * 4;
        if self.accumulator > max_accumulator {
            self.accumulator = max_accumulator;
        }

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

    // ========================================================================
    // HiDPI Scale Factor
    // ========================================================================

    /// Sets the HiDPI scale factor for cursor coordinate conversion.
    ///
    /// Call this once after window creation and whenever receiving
    /// `WindowEvent::ScaleFactorChanged` events.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use lumina::Engine;
    ///
    /// let mut engine = Engine::new(240);
    ///
    /// // After window creation
    /// // engine.set_scale_factor(window.scale_factor() as f32);
    ///
    /// // On scale factor change event
    /// // engine.set_scale_factor(new_scale_factor as f32);
    /// ```
    #[inline]
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor.store(scale.to_bits(), Ordering::Release);
    }

    /// Returns the current HiDPI scale factor.
    ///
    /// This is used internally by [`update_cursor_physical`](Self::update_cursor_physical)
    /// to convert physical pixel coordinates to logical coordinates.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        f32::from_bits(self.scale_factor.load(Ordering::Acquire))
    }

    // ========================================================================
    // Late-Latching Cursor Input
    // ========================================================================

    /// Returns a reference to the cursor position for late-latching.
    ///
    /// Clone this to pass to a render thread for lock-free cursor updates.
    #[inline]
    pub fn cursor(&self) -> &CursorPosition {
        &self.cursor
    }

    /// Returns a clone of the cursor position (thread-safe handle).
    ///
    /// Use this to get a handle that can be shared across threads.
    #[inline]
    pub fn cursor_handle(&self) -> CursorPosition {
        self.cursor.clone()
    }

    /// Updates the cursor position from physical pixel coordinates.
    ///
    /// Automatically converts to logical coordinates using the stored scale factor.
    /// Call this from `WindowEvent::CursorMoved` handlers with the raw position values.
    ///
    /// This is the recommended way to update cursor position from window events.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use lumina::Engine;
    ///
    /// let engine = Engine::new(240);
    ///
    /// // In WindowEvent::CursorMoved handler:
    /// // engine.update_cursor_physical(position.x as f32, position.y as f32);
    /// ```
    #[inline]
    pub fn update_cursor_physical(&self, physical_x: f32, physical_y: f32) {
        let scale = self.scale_factor();
        self.cursor.update(physical_x / scale, physical_y / scale);
    }

    /// Updates the cursor position from logical coordinates directly.
    ///
    /// Use this if you've already converted coordinates or are working
    /// in logical coordinate space.
    ///
    /// For raw window event coordinates, prefer [`update_cursor_physical`](Self::update_cursor_physical).
    #[inline]
    pub fn update_cursor(&self, logical_x: f32, logical_y: f32) {
        self.cursor.update(logical_x, logical_y);
    }

    /// Updates the cursor position with pressure (for stylus/touch).
    ///
    /// Coordinates should be in logical pixels. For physical coordinates,
    /// divide by scale factor first.
    #[inline]
    pub fn update_cursor_with_pressure(&self, logical_x: f32, logical_y: f32, pressure: f32) {
        self.cursor
            .update_with_pressure(logical_x, logical_y, pressure);
    }

    /// Creates late uniforms from the current cursor position.
    ///
    /// Call this just before GPU submission for minimal input latency.
    #[inline]
    pub fn late_uniforms(&self) -> LateUniforms {
        LateUniforms::from_cursor(&self.cursor)
    }

    // ========================================================================
    // ViewTree Animation Integration
    // ========================================================================

    /// Updates interaction state animations using the engine's tick rate.
    ///
    /// This is a convenience method that calls [`InteractionContext::update_animations`]
    /// with the correct delta time based on the engine's configured tick rate.
    ///
    /// # Returns
    ///
    /// `true` if any animations are still in progress, `false` if all are at rest.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::{Engine, InteractionContext, ViewTree};
    ///
    /// let mut engine = Engine::new(240);
    /// let mut view_tree = ViewTree::new(root_view)?;
    /// let mut state = InteractionContext::new();
    ///
    /// // Initialize animation states for interactive views
    /// state.init_animations_from_tree(&view_tree, Transition::SMOOTH);
    ///
    /// // In your simulation loop
    /// engine.update_timing();
    /// while engine.consume_tick() {
    ///     engine.tick_animations(&mut state);
    /// }
    ///
    /// // Then render with animated styles
    /// let quads = view_tree.generate_animated_quads(&state);
    /// ```
    /// Timers are deliberately not advanced here. They are wall-clock
    /// deadlines, not simulation: this loop's time is reset after an idle
    /// period to avoid a burst of catch-up ticks, and a timer that lost its
    /// elapsed seconds to that reset would never come due. Drive them with
    /// [`InteractionContext::tick_timers`] once per frame using real elapsed
    /// time instead.
    #[inline]
    pub fn tick_animations(&self, state: &mut crate::layout::InteractionContext) -> bool {
        state.update_animations(self.tick_rate.as_secs_f32())
    }

    // ========================================================================
    // Idle Frame Suppression
    // ========================================================================

    /// Resets timing state after an idle period.
    ///
    /// When the app has been idle (no frames rendered), the accumulator may
    /// contain a large backlog of time. Call this when resuming from idle to
    /// prevent a burst of catch-up ticks.
    ///
    /// Typically called when [`ActivityState::was_idle()`] returns `true`
    /// at the start of a new frame.
    pub fn reset_after_idle(&mut self) {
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
        assert!((0.0..=1.0).contains(&alpha));
    }

    #[test]
    fn test_engine_interpolation_alpha() {
        let engine = Engine::new(240);
        let alpha = engine.interpolation_alpha();
        assert!((0.0..=1.0).contains(&alpha));
    }

    #[test]
    fn test_engine_reset() {
        let mut engine = Engine::new(240);
        thread::sleep(Duration::from_millis(10));
        engine.reset();
        assert!(engine.accumulator == Duration::ZERO);
    }

    #[test]
    fn test_engine_scale_factor_default() {
        let engine = Engine::new(240);
        assert_eq!(engine.scale_factor(), 1.0);
    }

    #[test]
    fn test_engine_set_scale_factor() {
        let mut engine = Engine::new(240);
        engine.set_scale_factor(2.0);
        assert_eq!(engine.scale_factor(), 2.0);

        engine.set_scale_factor(1.5);
        assert_eq!(engine.scale_factor(), 1.5);
    }

    #[test]
    fn test_engine_update_cursor_physical() {
        let mut engine = Engine::new(240);
        engine.set_scale_factor(2.0);

        // Physical coordinates (200, 400) should become logical (100, 200)
        engine.update_cursor_physical(200.0, 400.0);
        let (x, y) = engine.cursor().read();

        assert_eq!(x, 100.0);
        assert_eq!(y, 200.0);
    }

    #[test]
    fn test_engine_update_cursor_physical_scale_1() {
        let engine = Engine::new(240);
        // Default scale factor is 1.0

        // Physical and logical should be the same
        engine.update_cursor_physical(150.0, 250.0);
        let (x, y) = engine.cursor().read();

        assert_eq!(x, 150.0);
        assert_eq!(y, 250.0);
    }

    #[test]
    fn test_engine_update_cursor_logical() {
        let mut engine = Engine::new(240);
        engine.set_scale_factor(2.0);

        // Logical coordinates bypass scale factor conversion
        engine.update_cursor(100.0, 200.0);
        let (x, y) = engine.cursor().read();

        assert_eq!(x, 100.0);
        assert_eq!(y, 200.0);
    }

    #[test]
    fn tick_animations_leaves_timers_alone() {
        // Timers are wall-clock deadlines, so they must not ride this loop:
        // its clock is reset after an idle period, which would swallow exactly
        // the seconds a timer is waiting on. An embedder drives them with
        // `InteractionContext::tick_timers` and real elapsed time instead.
        use crate::layout::InteractionContext;
        use std::cell::Cell;
        use std::rc::Rc;

        let engine = Engine::new(240);
        let mut state = InteractionContext::new();
        let handle = state.timer_handle();

        let fired = Rc::new(Cell::new(false));
        let f = Rc::clone(&fired);
        handle.schedule("submenu", Duration::from_millis(1), move || f.set(true));

        // Far more simulated time than the delay.
        for _ in 0..1000 {
            engine.tick_animations(&mut state);
        }
        assert!(!fired.get(), "the animation loop must not advance a timer");

        state.tick_timers(0.002);
        assert!(fired.get(), "the wall-clock tick does");
    }

    #[test]
    fn test_tick_animations_no_state() {
        use crate::layout::InteractionContext;

        let engine = Engine::new(240);
        let mut state = InteractionContext::new();

        // No animations registered, should return false
        let animating = engine.tick_animations(&mut state);
        assert!(!animating);
    }

    #[test]
    fn test_tick_animations_with_hover() {
        use crate::api::{Color, StyleOverride, Transition, View};
        use crate::layout::{InteractionContext, ViewTree};

        let engine = Engine::new(240);

        // Create a view with interactive styles
        let view = View::new()
            .key("interactive")
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.background = Color::linear(0.2, 0.4, 0.8, 1.0);
                s
            })
            .hover_style(StyleOverride::new().background(Color::linear(0.3, 0.5, 0.9, 1.0)))
            .transition(Transition::SNAPPY);

        let tree = ViewTree::new(view).expect("failed to create view tree");
        let mut state = InteractionContext::new();

        // Initialize animation states from tree
        state.init_animations_from_tree(&tree, Transition::SNAPPY);

        // Set hover state to trigger animation
        state.set_hovered(Some("interactive"));

        // Tick should return true (animation in progress)
        let animating = engine.tick_animations(&mut state);
        assert!(animating);
    }

    #[test]
    fn test_tick_animations_uses_tick_rate() {
        use crate::layout::InteractionContext;

        // Create engines with different tick rates
        let engine_60hz = Engine::new(60);
        let engine_240hz = Engine::new(240);

        // Verify tick rates are correct
        assert!((engine_60hz.tick_rate().as_secs_f32() - 1.0 / 60.0).abs() < 0.0001);
        assert!((engine_240hz.tick_rate().as_secs_f32() - 1.0 / 240.0).abs() < 0.0001);

        let mut state_60 = InteractionContext::new();
        let mut state_240 = InteractionContext::new();

        // Both should work without error
        engine_60hz.tick_animations(&mut state_60);
        engine_240hz.tick_animations(&mut state_240);
    }
}
