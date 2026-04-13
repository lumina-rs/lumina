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
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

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
}

impl Default for CursorPosition {
    fn default() -> Self {
        Self::new()
    }
}

impl CursorPosition {
    /// Creates a new cursor position at (0, 0) with pressure 1.0.
    pub fn new() -> Self {
        Self {
            inner: Arc::new(CursorPositionInner {
                x: AtomicU32::new(0.0_f32.to_bits()),
                y: AtomicU32::new(0.0_f32.to_bits()),
                pressure: AtomicU32::new(1.0_f32.to_bits()),
                sequence: AtomicU64::new(0),
            }),
        }
    }

    /// Creates a new cursor position at the specified coordinates.
    pub fn at(x: f32, y: f32) -> Self {
        Self {
            inner: Arc::new(CursorPositionInner {
                x: AtomicU32::new(x.to_bits()),
                y: AtomicU32::new(y.to_bits()),
                pressure: AtomicU32::new(1.0_f32.to_bits()),
                sequence: AtomicU64::new(0),
            }),
        }
    }

    /// Updates the cursor position (call from input thread).
    ///
    /// Uses `Release` ordering to ensure the write is visible to
    /// the render thread's `Acquire` read.
    #[inline]
    pub fn update(&self, x: f32, y: f32) {
        // Store x first, then y, then bump sequence
        self.inner.x.store(x.to_bits(), Ordering::Release);
        self.inner.y.store(y.to_bits(), Ordering::Release);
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
        self.inner.sequence.fetch_add(1, Ordering::Release);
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
}
