//! Lock-free cursor data channel for late-latching input.
//!
//! This module provides thread-safe cursor position sharing between
//! the input thread and render thread using atomic operations. The
//! cursor position can be updated from any thread and read just before
//! GPU submission for minimal input-to-display latency.
//!
//! # Architecture
//!
//! ```text
//! Input Thread                    Render Thread
//!      |                               |
//!      v                               |
//! [PointerEvent]                       |
//!      |                               |
//!      v                               |
//! cursor.update(x, y) ----atomic---> cursor.read()
//!                                      |
//!                                      v
//!                              [LateUniforms written]
//!                                      |
//!                                      v
//!                                [GPU submission]
//! ```
//!
//! # Example
//!
//! ```
//! use lumina::backend::CursorPosition;
//!
//! // Create shared cursor (usually in app initialization)
//! let cursor = CursorPosition::new();
//!
//! // Clone for input thread
//! let cursor_input = cursor.clone();
//!
//! // Input thread: update cursor position
//! cursor_input.update(100.0, 200.0);
//! cursor_input.update_with_pressure(150.0, 250.0, 0.8);
//!
//! // Render thread: read latest position just before GPU submission
//! let (x, y) = cursor.read();
//! let (x, y, pressure) = cursor.read_with_pressure();
//! ```

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use glam::Vec2;

use crate::api::Transition;
use crate::math::Spring;

/// Thread-safe cursor position using atomic operations.
///
/// Uses `Acquire`/`Release` ordering to ensure proper synchronization
/// between the input thread (writer) and render thread (reader).
///
/// The position is stored as two separate `AtomicU32` values to avoid
/// ABA problems and provide lock-free updates. Pressure is stored
/// separately in an `AtomicU32`.
#[derive(Debug, Clone)]
pub struct CursorPosition {
    inner: Arc<CursorPositionInner>,
}

#[derive(Debug)]
struct CursorPositionInner {
    /// Cursor X position in logical pixels (f32 as bits)
    x: AtomicU32,
    /// Cursor Y position in logical pixels (f32 as bits)
    y: AtomicU32,
    /// Cursor pressure (0.0-1.0, f32 as bits), for stylus/touch
    pressure: AtomicU32,
    /// Sequence number for detecting stale reads (optional advanced use)
    sequence: AtomicU64,
    /// Whether a real pointer position has been written (`false` on untouched `new()`).
    active: AtomicBool,
}

impl Default for CursorPosition {
    fn default() -> Self {
        Self::new()
    }
}

impl CursorPosition {
    /// Creates a new inactive cursor position at (0, 0) with pressure 1.0.
    ///
    /// [`is_active`](Self::is_active) returns `false` until [`update`](Self::update)
    /// or [`update_with_pressure`](Self::update_with_pressure) is called, so
    /// cursor-lit materials do not drift toward `(0, 0)` before the pointer enters
    /// the window.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CursorPositionInner {
                x: AtomicU32::new(0.0_f32.to_bits()),
                y: AtomicU32::new(0.0_f32.to_bits()),
                pressure: AtomicU32::new(1.0_f32.to_bits()),
                sequence: AtomicU64::new(0),
                active: AtomicBool::new(false),
            }),
        }
    }

    /// Creates a new active cursor position at the specified coordinates.
    pub fn at(x: f32, y: f32) -> Self {
        Self {
            inner: Arc::new(CursorPositionInner {
                x: AtomicU32::new(x.to_bits()),
                y: AtomicU32::new(y.to_bits()),
                pressure: AtomicU32::new(1.0_f32.to_bits()),
                sequence: AtomicU64::new(0),
                active: AtomicBool::new(true),
            }),
        }
    }

    /// Updates the cursor position (call from input thread).
    ///
    /// Marks the cursor as active and uses `Release` ordering so the write is
    /// visible to the render thread's `Acquire` read.
    #[inline]
    pub fn update(&self, x: f32, y: f32) {
        // Store x and y first, then mark active and bump sequence
        self.inner.x.store(x.to_bits(), Ordering::Release);
        self.inner.y.store(y.to_bits(), Ordering::Release);
        self.inner.active.store(true, Ordering::Release);
        self.inner.sequence.fetch_add(1, Ordering::Release);
    }

    /// Updates the cursor position with pressure (for stylus/touch).
    #[inline]
    pub fn update_with_pressure(&self, x: f32, y: f32, pressure: f32) {
        self.inner.x.store(x.to_bits(), Ordering::Release);
        self.inner.y.store(y.to_bits(), Ordering::Release);
        self.inner
            .pressure
            .store(pressure.clamp(0.0, 1.0).to_bits(), Ordering::Release);
        self.inner.active.store(true, Ordering::Release);
        self.inner.sequence.fetch_add(1, Ordering::Release);
    }

    /// Marks the cursor inactive (e.g. when the pointer leaves the window).
    #[inline]
    pub fn clear(&self) {
        self.inner.active.store(false, Ordering::Release);
        self.inner.sequence.fetch_add(1, Ordering::Release);
    }

    /// Returns `true` if a real cursor position is present (constructed via
    /// [`at`](Self::at) or updated via [`update`](Self::update) /
    /// [`update_with_pressure`](Self::update_with_pressure), and not cleared).
    #[inline]
    pub fn is_active(&self) -> bool {
        self.inner.active.load(Ordering::Acquire)
    }

    /// Reads the current cursor position (call from render thread).
    ///
    /// Uses `Acquire` ordering to synchronize with the input thread's
    /// `Release` write.
    #[inline]
    pub fn read(&self) -> (f32, f32) {
        let x = f32::from_bits(self.inner.x.load(Ordering::Acquire));
        let y = f32::from_bits(self.inner.y.load(Ordering::Acquire));
        (x, y)
    }

    /// Reads the current cursor position with pressure.
    #[inline]
    pub fn read_with_pressure(&self) -> (f32, f32, f32) {
        let x = f32::from_bits(self.inner.x.load(Ordering::Acquire));
        let y = f32::from_bits(self.inner.y.load(Ordering::Acquire));
        let pressure = f32::from_bits(self.inner.pressure.load(Ordering::Acquire));
        (x, y, pressure)
    }

    /// Returns the current sequence number.
    ///
    /// Can be used to detect if the cursor has moved since the last read.
    #[inline]
    pub fn sequence(&self) -> u64 {
        self.inner.sequence.load(Ordering::Acquire)
    }

    /// Returns true if the cursor has moved since the given sequence number.
    #[inline]
    pub fn has_moved_since(&self, last_sequence: u64) -> bool {
        self.sequence() != last_sequence
    }
}

/// Spring-damped smoothing over the raw cursor position.
///
/// Cursor-driven lighting (`LightingMode::Cursor`) normally tracks the pointer
/// rigidly. For refractive glass surfaces the highlight should trail the pointer
/// slightly, reading as fluid mass and surface tension. `SmoothedCursor` runs
/// the raw position through a spring once per frame; every
/// render pass in that frame sees the same smoothed position.
///
/// Enabled on the compositor via
/// [`Compositor::enable_cursor_smoothing`](crate::Compositor::enable_cursor_smoothing).
#[derive(Debug, Clone)]
pub struct SmoothedCursor {
    spring: Spring,
    /// Timestamp of the last spring step, in seconds. `None` until the first
    /// sample, which snaps to the raw position instead of swooping in from
    /// the spring's default origin.
    last_time: Option<f64>,
}

impl SmoothedCursor {
    /// Maximum time step fed to the spring, in seconds. A paused or hitched
    /// frame glides the highlight toward the pointer instead of teleporting.
    const MAX_STEP: f32 = 0.1;

    /// Creates a smoother that trails the pointer on `transition`. One with
    /// bounce overshoots: the highlight "sloshes" past the pointer.
    pub fn new(transition: Transition) -> Self {
        Self {
            spring: Spring::new(Vec2::ZERO).configure(transition),
            last_time: None,
        }
    }

    /// Advances the spring toward the raw cursor position and returns the
    /// smoothed position.
    ///
    /// `time` is the frame timestamp in seconds. Repeated calls with the same
    /// timestamp (several passes in one frame) re-target the spring but do not
    /// re-step it, so all passes see one consistent position per frame.
    pub fn sample(&mut self, raw_x: f32, raw_y: f32, time: f64) -> (f32, f32) {
        let target = Vec2::new(raw_x, raw_y);
        self.spring.set_target(target);
        match self.last_time {
            None => {
                self.spring.current = target;
                self.spring.velocity = Vec2::ZERO;
                self.last_time = Some(time);
            }
            Some(last) => {
                let dt = (time - last) as f32;
                if dt > 0.0 {
                    self.spring.update(dt.min(Self::MAX_STEP));
                    self.last_time = Some(time);
                }
            }
        }
        let pos = self.spring.position();
        (pos.x, pos.y)
    }
}

/// Late-latching uniforms updated just before GPU submission.
///
/// These uniforms contain data that changes frequently (cursor position)
/// and benefits from being updated as late as possible in the frame.
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
pub struct LateUniforms {
    /// Cursor X position in logical pixels
    pub cursor_x: f32,
    /// Cursor Y position in logical pixels
    pub cursor_y: f32,
    /// Cursor pressure (0.0-1.0), for hover effects
    pub cursor_pressure: f32,
    /// Padding for 16-byte alignment
    pub _padding: f32,
}

impl LateUniforms {
    /// Creates late uniforms from a cursor position.
    #[inline]
    pub fn from_cursor(cursor: &CursorPosition) -> Self {
        let (x, y, pressure) = cursor.read_with_pressure();
        Self {
            cursor_x: x,
            cursor_y: y,
            cursor_pressure: pressure,
            _padding: 0.0,
        }
    }

    /// Creates late uniforms with explicit values.
    #[inline]
    pub fn new(cursor_x: f32, cursor_y: f32, cursor_pressure: f32) -> Self {
        Self {
            cursor_x,
            cursor_y,
            cursor_pressure,
            _padding: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn test_cursor_position_new() {
        let cursor = CursorPosition::new();
        let (x, y) = cursor.read();
        assert_eq!(x, 0.0);
        assert_eq!(y, 0.0);
    }

    #[test]
    fn test_cursor_position_at() {
        let cursor = CursorPosition::at(100.0, 200.0);
        let (x, y) = cursor.read();
        assert_eq!(x, 100.0);
        assert_eq!(y, 200.0);
    }

    #[test]
    fn test_cursor_update_and_read() {
        let cursor = CursorPosition::new();
        cursor.update(50.5, 75.25);
        let (x, y) = cursor.read();
        assert_eq!(x, 50.5);
        assert_eq!(y, 75.25);
    }

    #[test]
    fn test_cursor_pressure() {
        let cursor = CursorPosition::new();
        cursor.update_with_pressure(10.0, 20.0, 0.5);
        let (x, y, pressure) = cursor.read_with_pressure();
        assert_eq!(x, 10.0);
        assert_eq!(y, 20.0);
        assert_eq!(pressure, 0.5);
    }

    #[test]
    fn test_cursor_pressure_clamping() {
        let cursor = CursorPosition::new();
        cursor.update_with_pressure(0.0, 0.0, 2.0); // Over 1.0
        let (_, _, pressure) = cursor.read_with_pressure();
        assert_eq!(pressure, 1.0);

        cursor.update_with_pressure(0.0, 0.0, -0.5); // Under 0.0
        let (_, _, pressure) = cursor.read_with_pressure();
        assert_eq!(pressure, 0.0);
    }

    #[test]
    fn test_cursor_sequence() {
        let cursor = CursorPosition::new();
        let seq1 = cursor.sequence();
        cursor.update(1.0, 1.0);
        let seq2 = cursor.sequence();
        assert!(seq2 > seq1);
        assert!(cursor.has_moved_since(seq1));
        assert!(!cursor.has_moved_since(seq2));
    }

    #[test]
    fn test_cursor_clone_shares_state() {
        let cursor1 = CursorPosition::new();
        let cursor2 = cursor1.clone();

        cursor1.update(123.0, 456.0);
        let (x, y) = cursor2.read();
        assert_eq!(x, 123.0);
        assert_eq!(y, 456.0);
    }

    #[test]
    fn test_cursor_thread_safety() {
        let cursor = CursorPosition::new();
        let cursor_writer = cursor.clone();
        let cursor_reader = cursor.clone();

        // Writer thread - rapidly updates cursor position
        let writer = thread::spawn(move || {
            for i in 0..1000 {
                cursor_writer.update(i as f32, (i * 2) as f32);
            }
        });

        // Reader thread - reads values concurrently
        // Note: Since x and y are separate atomics, we can't guarantee they're
        // from the same update. We verify values are within valid ranges and
        // don't cause crashes (no tearing or memory corruption).
        let reader = thread::spawn(move || {
            let mut reads = 0;
            for _ in 0..1000 {
                let (x, y) = cursor_reader.read();
                // Values should be within the range we're writing
                assert!((0.0..=999.0).contains(&x), "x out of range: {}", x);
                assert!((0.0..=1998.0).contains(&y), "y out of range: {}", y);
                reads += 1;
            }
            reads
        });

        writer.join().unwrap();
        let reads = reader.join().unwrap();
        assert_eq!(reads, 1000);
    }

    #[test]
    fn test_late_uniforms_from_cursor() {
        let cursor = CursorPosition::new();
        cursor.update_with_pressure(100.0, 200.0, 0.75);
        let uniforms = LateUniforms::from_cursor(&cursor);
        assert_eq!(uniforms.cursor_x, 100.0);
        assert_eq!(uniforms.cursor_y, 200.0);
        assert_eq!(uniforms.cursor_pressure, 0.75);
    }

    #[test]
    fn test_late_uniforms_size() {
        // Must be 16 bytes for GPU alignment
        assert_eq!(std::mem::size_of::<LateUniforms>(), 16);
    }

    #[test]
    fn smoothed_cursor_first_sample_snaps_to_raw() {
        let mut smoother = SmoothedCursor::new(Transition::SMOOTH);
        let (x, y) = smoother.sample(300.0, 400.0, 0.0);
        assert_eq!((x, y), (300.0, 400.0));
    }

    #[test]
    fn smoothed_cursor_lags_behind_a_jump() {
        let mut smoother = SmoothedCursor::new(Transition::SMOOTH);
        smoother.sample(0.0, 0.0, 0.0);
        // Cursor jumps 100px; one 60fps frame later the highlight has moved
        // toward it but not caught up.
        let (x, _) = smoother.sample(100.0, 0.0, 1.0 / 60.0);
        assert!(x > 0.0, "should move toward target, got {x}");
        assert!(x < 100.0, "should lag behind target, got {x}");
    }

    #[test]
    fn smoothed_cursor_converges_to_stationary_target() {
        let mut smoother = SmoothedCursor::new(Transition::SMOOTH);
        smoother.sample(0.0, 0.0, 0.0);
        let mut pos = (0.0, 0.0);
        for frame in 1..=120 {
            pos = smoother.sample(100.0, 50.0, f64::from(frame) / 60.0);
        }
        assert!(
            (pos.0 - 100.0).abs() < 0.5 && (pos.1 - 50.0).abs() < 0.5,
            "should converge within 2s, got {pos:?}"
        );
    }

    #[test]
    fn smoothed_cursor_same_timestamp_does_not_restep() {
        let mut smoother = SmoothedCursor::new(Transition::SMOOTH);
        smoother.sample(0.0, 0.0, 0.0);
        let first = smoother.sample(100.0, 0.0, 1.0 / 60.0);
        // Second pass in the same frame: identical position.
        let second = smoother.sample(100.0, 0.0, 1.0 / 60.0);
        assert_eq!(first, second);
    }

    #[test]
    fn smoothed_cursor_clamps_hitched_frames() {
        let mut fast = SmoothedCursor::new(Transition::SMOOTH);
        fast.sample(0.0, 0.0, 0.0);
        // A 5-second stall steps the spring by at most MAX_STEP, so the
        // highlight glides in over subsequent frames instead of teleporting.
        let (x, _) = fast.sample(100.0, 0.0, 5.0);

        let mut reference = SmoothedCursor::new(Transition::SMOOTH);
        reference.sample(0.0, 0.0, 0.0);
        let (rx, _) = reference.sample(100.0, 0.0, f64::from(SmoothedCursor::MAX_STEP));

        assert!(
            (x - rx).abs() < 1e-4,
            "hitched step {x} != clamped step {rx}"
        );
        assert!(x < 100.0, "must not teleport to target, got {x}");
    }
}
