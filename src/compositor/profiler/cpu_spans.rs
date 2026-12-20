//! Lightweight CPU timing spans for frame profiling.
//!
//! Records named duration measurements during a frame. Each span is a
//! flat (label, duration) pair — no nesting, no heap allocation per span.
//!
//! All types and the [`profile_scope!`](crate::profile_scope) macro compile to nothing when
//! the `profiler` feature is disabled.

use std::cell::RefCell;

/// A single CPU timing measurement.
#[derive(Debug, Clone, Copy, Default)]
#[non_exhaustive]
pub struct CpuSpan {
    /// Human-readable label (e.g., "layout", "buffer_upload").
    pub label: &'static str,
    /// Duration in microseconds.
    pub duration_us: f64,
}

/// Maximum number of spans per frame.
///
/// Covers the compositor's major phases with headroom for user-added spans.
const MAX_SPANS: usize = 32;

/// Accumulates [`CpuSpan`]s for the current frame.
///
/// Pre-allocates storage for `MAX_SPANS` entries to avoid per-frame
/// heap allocation. Spans beyond the capacity are silently dropped.
///
/// Wrapped in `RefCell` by the [`Profiler`](super::Profiler) so that
/// [`SpanGuard`] can record on drop without requiring mutable access
/// to the profiler.
#[derive(Debug)]
pub struct SpanCollector {
    spans: Vec<CpuSpan>,
}

impl Default for SpanCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl SpanCollector {
    /// Creates a new collector with pre-allocated capacity.
    pub fn new() -> Self {
        Self {
            spans: Vec::with_capacity(MAX_SPANS),
        }
    }

    /// Records a completed span.
    ///
    /// Silently drops the span if capacity is exhausted.
    #[inline]
    pub fn record(&mut self, label: &'static str, duration_us: f64) {
        if self.spans.len() < MAX_SPANS {
            self.spans.push(CpuSpan { label, duration_us });
        }
    }

    /// Drains all recorded spans, returning them as a `Vec`.
    ///
    /// The collector is ready for the next frame after this call.
    pub fn drain(&mut self) -> Vec<CpuSpan> {
        let mut result = Vec::with_capacity(self.spans.len());
        result.append(&mut self.spans);
        result
    }

    /// Returns the number of spans recorded this frame.
    pub fn len(&self) -> usize {
        self.spans.len()
    }

    /// Returns `true` if no spans have been recorded this frame.
    pub fn is_empty(&self) -> bool {
        self.spans.is_empty()
    }
}

/// RAII guard that records a [`CpuSpan`] on drop.
///
/// Created by the [`profile_scope!`](crate::profile_scope) macro. Measures elapsed time
/// between creation and drop, then records it into the [`SpanCollector`]
/// via interior mutability (`RefCell`).
pub struct SpanGuard<'a> {
    label: &'static str,
    start: web_time::Instant,
    collector: &'a RefCell<SpanCollector>,
}

impl<'a> SpanGuard<'a> {
    /// Creates a new span guard that will record into `collector` on drop.
    #[inline]
    pub fn new(label: &'static str, collector: &'a RefCell<SpanCollector>) -> Self {
        Self {
            label,
            start: web_time::Instant::now(),
            collector,
        }
    }
}

impl Drop for SpanGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        let duration_us = self.start.elapsed().as_secs_f64() * 1_000_000.0;
        self.collector.borrow_mut().record(self.label, duration_us);
    }
}

/// Records the duration of the enclosing scope as a CPU span.
///
/// # Usage
///
/// ```ignore
/// use lumina::profile_scope;
///
/// fn render_frame(profiler: &Profiler) {
///     let _guard = profile_scope!(profiler, "layout");
///     // ... layout work ...
///     // span recorded automatically when _guard drops
/// }
/// ```
///
/// When the `profiler` feature is disabled, this macro expands to nothing.
#[cfg(feature = "profiler")]
#[macro_export]
macro_rules! profile_scope {
    ($profiler:expr, $label:expr) => {
        let _span_guard = $crate::compositor::profiler::cpu_spans::SpanGuard::new(
            $label,
            $profiler.span_collector(),
        );
    };
}

/// No-op version when the `profiler` feature is disabled.
#[cfg(not(feature = "profiler"))]
#[macro_export]
macro_rules! profile_scope {
    ($profiler:expr, $label:expr) => {
        // Compiled out — zero cost
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn span_collector_starts_empty() {
        let collector = SpanCollector::new();
        assert!(collector.is_empty());
        assert_eq!(collector.len(), 0);
    }

    #[test]
    fn record_and_drain() {
        let mut collector = SpanCollector::new();
        collector.record("layout", 150.0);
        collector.record("upload", 50.0);

        assert_eq!(collector.len(), 2);
        assert!(!collector.is_empty());

        let spans = collector.drain();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].label, "layout");
        assert!((spans[0].duration_us - 150.0).abs() < f64::EPSILON);
        assert_eq!(spans[1].label, "upload");
        assert!((spans[1].duration_us - 50.0).abs() < f64::EPSILON);

        // Collector is empty after drain
        assert!(collector.is_empty());
    }

    #[test]
    fn drain_resets_for_next_frame() {
        let mut collector = SpanCollector::new();
        collector.record("a", 1.0);
        let _ = collector.drain();

        collector.record("b", 2.0);
        let spans = collector.drain();
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].label, "b");
    }

    #[test]
    fn capacity_limit() {
        let mut collector = SpanCollector::new();
        for i in 0..MAX_SPANS + 5 {
            collector.record("overflow", i as f64);
        }
        assert_eq!(collector.len(), MAX_SPANS);
    }

    #[test]
    fn span_guard_records_duration() {
        let collector = RefCell::new(SpanCollector::new());
        {
            let _guard = SpanGuard::new("test_scope", &collector);
            std::hint::black_box(0u64.wrapping_add(1));
        }
        let inner = collector.borrow();
        assert_eq!(inner.len(), 1);
        assert_eq!(inner.spans[0].label, "test_scope");
        assert!(inner.spans[0].duration_us >= 0.0);
    }

    #[test]
    fn multiple_guards_record_in_order() {
        let collector = RefCell::new(SpanCollector::new());
        {
            let _a = SpanGuard::new("first", &collector);
        }
        {
            let _b = SpanGuard::new("second", &collector);
        }
        let spans = collector.borrow_mut().drain();
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].label, "first");
        assert_eq!(spans[1].label, "second");
    }

    #[test]
    fn cpu_span_is_copy() {
        let span = CpuSpan {
            label: "test",
            duration_us: 42.0,
        };
        let copy = span;
        assert_eq!(copy.label, "test");
        assert!((copy.duration_us - 42.0).abs() < f64::EPSILON);
    }
}
