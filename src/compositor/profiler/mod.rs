//! Performance profiler for Lumina applications.
//!
//! Collects CPU span timings, GPU pass timings, and compositor statistics
//! into per-frame profiles stored in a ring buffer. Provides rolling
//! summary statistics (min/max/avg/p95) and frame budget analysis.
//!
//! # Architecture
//!
//! The profiler is the **data collection layer** (Stage 1). It produces
//! structured profiling data that any consumer can read — lumina-ui's
//! profiler panel (Stage 2), MCP tools, or external tooling.
//!
//! # Feature Gate
//!
//! All types are available unconditionally for downstream consumption,
//! but data collection only happens when the `profiler` feature is enabled.
//! The [`profile_scope!`](crate::profile_scope) macro compiles to nothing without the feature.
//!
//! # Usage
//!
//! ```ignore
//! // Access the profiler from the compositor
//! if let Some(profiler) = compositor.profiler() {
//!     if let Some(summary) = profiler.summary() {
//!         println!("FPS: {:.0}, frame time: {:.1}ms",
//!             summary.fps,
//!             summary.frame_time.avg / 1000.0,
//!         );
//!     }
//! }
//! ```

pub mod cpu_spans;
pub mod frame_profile;
pub mod history;
pub mod overlay;

pub use cpu_spans::{CpuSpan, SpanCollector, SpanGuard};
pub use frame_profile::FrameProfile;
pub use history::{ProfileHistory, ProfileSummary, RollingStat};

use std::cell::RefCell;

use crate::compositor::frame_capture::FrameCapture;
use crate::compositor::resources::DeltaUploadStats;

/// Performance profiler that collects per-frame timing data.
///
/// Owns a [`SpanCollector`] (wrapped in `RefCell` for interior mutability)
/// and a [`ProfileHistory`] ring buffer. Call [`begin_frame`](Self::begin_frame)
/// at the start of each frame and [`end_frame`](Self::end_frame) at the end
/// to capture a [`FrameProfile`].
///
/// Between those calls, use the [`profile_scope!`](crate::profile_scope) macro to instrument
/// individual phases of the render loop.
pub struct Profiler {
    spans: RefCell<SpanCollector>,
    history: ProfileHistory,
    frame_start: Option<web_time::Instant>,
    excluded_wait_us: f64,
    current_frame_number: u64,
}

impl Default for Profiler {
    fn default() -> Self {
        Self::new()
    }
}

impl Profiler {
    /// Creates a new profiler with the default history capacity (300 frames).
    pub fn new() -> Self {
        Self {
            spans: RefCell::new(SpanCollector::new()),
            history: ProfileHistory::new(),
            frame_start: None,
            excluded_wait_us: 0.0,
            current_frame_number: 0,
        }
    }

    /// Creates a new profiler with a custom history capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            spans: RefCell::new(SpanCollector::new()),
            history: ProfileHistory::with_capacity(capacity),
            frame_start: None,
            excluded_wait_us: 0.0,
            current_frame_number: 0,
        }
    }

    /// Marks the beginning of a new frame.
    ///
    /// Must be called before any `profile_scope!` calls for this frame.
    /// Drains any uncollected spans from an aborted previous frame so
    /// stale timings never leak across frames.
    pub fn begin_frame(&mut self, frame_number: u64) {
        let _ = self.spans.borrow_mut().drain();
        self.frame_start = Some(web_time::Instant::now());
        self.excluded_wait_us = 0.0;
        self.current_frame_number = frame_number;
    }

    /// Subtracts passive wait time (such as vsync blocking inside
    /// `Surface::get_current_texture`) from the active frame's wall time so
    /// frame budgets reflect actual CPU work rather than display-scanout sleep.
    #[inline]
    pub fn exclude_wait(&mut self, duration: std::time::Duration) {
        if self.frame_start.is_some() {
            self.excluded_wait_us += duration.as_secs_f64() * 1_000_000.0;
        }
    }

    /// Returns `true` if [`begin_frame`](Self::begin_frame) has been called
    /// and [`end_frame`](Self::end_frame) has not yet completed for it.
    ///
    /// Outer runners (such as `lumina-ui`) begin the frame before rebuild and
    /// layout so `wall_time_us` captures the full frame; `Frame::present`
    /// checks this flag so it only starts a frame when the caller has not.
    #[inline]
    pub fn is_frame_active(&self) -> bool {
        self.frame_start.is_some()
    }

    /// Cancels an in-progress frame without pushing a [`FrameProfile`].
    ///
    /// Clears any spans recorded since [`begin_frame`](Self::begin_frame).
    pub fn cancel_frame(&mut self) {
        self.frame_start = None;
        self.excluded_wait_us = 0.0;
        let _ = self.spans.borrow_mut().drain();
    }

    /// Finalizes the current frame and stores the profile in history.
    ///
    /// Aggregates CPU spans, GPU timing, and compositor statistics into
    /// a single [`FrameProfile`].
    pub fn end_frame(&mut self, snapshot: FrameSnapshot) {
        let raw_wall_us = self
            .frame_start
            .map(|start| start.elapsed().as_secs_f64() * 1_000_000.0)
            .unwrap_or(0.0);
        let wall_time_us = (raw_wall_us - self.excluded_wait_us).max(0.0);

        let cpu_phases = self.spans.borrow_mut().drain();

        let profile = FrameProfile {
            frame_number: self.current_frame_number,
            timestamp: self.frame_start.unwrap_or_else(web_time::Instant::now),
            wall_time_us,
            cpu_phases,
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: snapshot.gpu_timing,
            quad_count: snapshot.quad_count,
            text_region_count: snapshot.text_region_count,
            draw_call_count: snapshot.draw_call_count,
            render_target_count: snapshot.render_target_count,
            delta_upload: snapshot.delta_upload,
            #[cfg(feature = "text")]
            text_cache: snapshot.text_cache,
            damage_region_count: snapshot.damage_region_count,
            damage_area_fraction: snapshot.damage_area_fraction,
        };

        self.history.push(profile);
        self.frame_start = None;
        self.excluded_wait_us = 0.0;
    }

    /// Returns a reference to the span collector for use by [`profile_scope!`](crate::profile_scope).
    ///
    /// The `RefCell` wrapper allows the macro's [`SpanGuard`] to record
    /// spans on drop without requiring mutable access to the profiler.
    #[inline]
    pub fn span_collector(&self) -> &RefCell<SpanCollector> {
        &self.spans
    }

    /// Records a named CPU phase with an explicit duration.
    ///
    /// Use this inside compositor methods where [`profile_scope!`](crate::profile_scope) can't
    /// be used due to borrow conflicts (the macro needs `&self` while
    /// compositor methods take `&mut self`).
    ///
    /// ```ignore
    /// let start = web_time::Instant::now();
    /// // ... do work ...
    /// profiler.record_phase("phase_name", start.elapsed());
    /// ```
    #[inline]
    pub fn record_phase(&self, label: &'static str, duration: std::time::Duration) {
        self.spans
            .borrow_mut()
            .record(label, duration.as_secs_f64() * 1_000_000.0);
    }

    /// Returns the most recent frame profile.
    pub fn latest(&self) -> Option<&FrameProfile> {
        self.history.latest()
    }

    /// Computes summary statistics from the profile history.
    pub fn summary(&self) -> Option<ProfileSummary> {
        self.history.summary()
    }

    /// Returns a reference to the full profile history.
    pub fn history(&self) -> &ProfileHistory {
        &self.history
    }

    /// Returns the frame time budget remaining in microseconds.
    ///
    /// Uses the most recent frame's wall time. Positive = under budget,
    /// negative = over budget.
    pub fn budget_remaining_us(&self, target_fps: f32) -> Option<f64> {
        self.history
            .latest()
            .map(|f| f.budget_remaining_us(target_fps))
    }
}

impl std::fmt::Debug for Profiler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Profiler")
            .field("history_len", &self.history.len())
            .field("history_capacity", &self.history.capacity())
            .field("current_frame", &self.current_frame_number)
            .field("frame_active", &self.frame_start.is_some())
            .finish()
    }
}

/// Data snapshot passed to [`Profiler::end_frame`].
///
/// Aggregates all the statistics that the compositor collects during
/// a frame, so the profiler doesn't need to reach into compositor internals.
#[non_exhaustive]
pub struct FrameSnapshot {
    /// GPU timing from the previous frame.
    #[cfg(feature = "gpu-profiler")]
    pub gpu_timing: Option<crate::compositor::gpu_timestamps::GpuFrameTiming>,
    /// Total quad instances rendered.
    pub quad_count: u32,
    /// Total text regions rendered.
    pub text_region_count: u32,
    /// Total draw calls across all phases.
    pub draw_call_count: u32,
    /// Number of render targets used.
    pub render_target_count: u32,
    /// Delta upload statistics.
    pub delta_upload: DeltaUploadStats,
    /// Text instance cache stats for this frame.
    #[cfg(feature = "text")]
    pub text_cache: Option<crate::text::TextInstanceCacheStats>,
    /// Number of damaged regions.
    pub damage_region_count: u32,
    /// Fraction of viewport damaged.
    pub damage_area_fraction: f32,
}

impl FrameSnapshot {
    /// Creates a snapshot from a [`FrameCapture`] and additional stats.
    pub fn from_capture(
        capture: &FrameCapture,
        delta_upload: DeltaUploadStats,
        #[cfg(feature = "text")] text_cache: Option<crate::text::TextInstanceCacheStats>,
        damage_region_count: u32,
        damage_area_fraction: f32,
    ) -> Self {
        Self {
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: capture.gpu_timing.clone(),
            quad_count: capture.quad_count,
            text_region_count: capture.text_region_count,
            draw_call_count: capture.phases.iter().map(|p| p.draw_calls).sum(),
            render_target_count: capture.render_target_count,
            delta_upload,
            #[cfg(feature = "text")]
            text_cache,
            damage_region_count,
            damage_area_fraction,
        }
    }
}

/// Test utilities for constructing profilers with known data.
///
/// The [`Profiler`] measures wall time internally, so tests that need
/// specific frame times must bypass `begin_frame`/`end_frame`. These
/// helpers build profilers from pre-constructed [`FrameProfile`]s.
#[cfg(test)]
pub(crate) mod test_helpers {
    use super::*;
    use crate::compositor::profiler::cpu_spans::CpuSpan;
    use crate::compositor::resources::DeltaUploadStats;

    /// Creates a [`FrameProfile`] with a specific wall time.
    ///
    /// Populates two CPU phases (`prepare` at 40% and `render` at 50%
    /// of wall time) and reasonable defaults for other fields.
    pub fn test_frame(frame_number: u64, wall_time_us: f64) -> FrameProfile {
        FrameProfile {
            frame_number,
            timestamp: web_time::Instant::now(),
            wall_time_us,
            cpu_phases: vec![
                CpuSpan {
                    label: "prepare",
                    duration_us: wall_time_us * 0.4,
                },
                CpuSpan {
                    label: "render",
                    duration_us: wall_time_us * 0.5,
                },
            ],
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
            quad_count: 100,
            text_region_count: 5,
            draw_call_count: 3,
            render_target_count: 2,
            delta_upload: DeltaUploadStats::default(),
            #[cfg(feature = "text")]
            text_cache: None,
            damage_region_count: 1,
            damage_area_fraction: 0.1,
        }
    }

    /// Creates a [`Profiler`] pre-filled with frames at the given wall times.
    pub fn profiler_with_times(wall_times_us: &[f64]) -> Profiler {
        let mut history = ProfileHistory::with_capacity(300);
        for (i, &time) in wall_times_us.iter().enumerate() {
            history.push(test_frame(i as u64, time));
        }
        Profiler {
            spans: std::cell::RefCell::new(SpanCollector::new()),
            history,
            frame_start: None,
            excluded_wait_us: 0.0,
            current_frame_number: wall_times_us.len() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_snapshot() -> FrameSnapshot {
        FrameSnapshot {
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
            quad_count: 100,
            text_region_count: 5,
            draw_call_count: 3,
            render_target_count: 2,
            delta_upload: DeltaUploadStats::default(),
            #[cfg(feature = "text")]
            text_cache: None,
            damage_region_count: 1,
            damage_area_fraction: 0.1,
        }
    }

    #[test]
    fn profiler_lifecycle() {
        let mut profiler = Profiler::new();
        assert!(profiler.latest().is_none());

        profiler.begin_frame(0);
        profiler.spans.borrow_mut().record("layout", 500.0);
        profiler.spans.borrow_mut().record("upload", 200.0);
        profiler.end_frame(make_snapshot());

        let latest = profiler.latest().unwrap();
        assert_eq!(latest.frame_number, 0);
        assert_eq!(latest.cpu_phases.len(), 2);
        assert_eq!(latest.quad_count, 100);
    }

    #[test]
    fn profiler_multiple_frames() {
        let mut profiler = Profiler::new();
        for i in 0..5 {
            profiler.begin_frame(i);
            profiler.end_frame(make_snapshot());
        }
        assert_eq!(profiler.history().len(), 5);
        assert_eq!(profiler.latest().unwrap().frame_number, 4);
    }

    #[test]
    fn profiler_summary() {
        let mut profiler = Profiler::new();
        for i in 0..10 {
            profiler.begin_frame(i);
            profiler
                .spans
                .borrow_mut()
                .record("layout", 1000.0 + i as f64 * 100.0);
            profiler.end_frame(make_snapshot());
        }

        let summary = profiler.summary().unwrap();
        assert_eq!(summary.frame_count, 10);
        assert_eq!(summary.cpu_phases.len(), 1);
        assert_eq!(summary.cpu_phases[0].0, "layout");
    }

    #[test]
    fn profiler_budget() {
        let mut profiler = Profiler::new();
        profiler.begin_frame(0);
        profiler.end_frame(make_snapshot());

        // Should have some budget remaining (frame was very fast)
        let budget = profiler.budget_remaining_us(60.0);
        assert!(budget.is_some());
        assert!(budget.unwrap() > 0.0);
    }

    #[test]
    fn profiler_debug() {
        let profiler = Profiler::new();
        let debug = format!("{:?}", profiler);
        assert!(debug.contains("Profiler"));
        assert!(debug.contains("history_len"));
    }

    #[test]
    fn span_collector_via_refcell() {
        let profiler = Profiler::new();
        // Simulate what profile_scope! does
        {
            let _guard = SpanGuard::new("test", profiler.span_collector());
        }
        assert_eq!(profiler.spans.borrow().len(), 1);
    }

    #[test]
    fn snapshot_from_capture() {
        let capture = FrameCapture {
            frame_number: 42,
            timestamp: web_time::Instant::now(),
            phases: vec![
                crate::compositor::frame_capture::CapturePhase {
                    name: "sdf".to_string(),
                    draw_calls: 2,
                    instances: 100,
                    render_target_size: (1920, 1080),
                    #[cfg(feature = "gpu-profiler")]
                    gpu_us: None,
                },
                crate::compositor::frame_capture::CapturePhase {
                    name: "text".to_string(),
                    draw_calls: 1,
                    instances: 50,
                    render_target_size: (1920, 1080),
                    #[cfg(feature = "gpu-profiler")]
                    gpu_us: None,
                },
            ],
            quad_count: 100,
            text_region_count: 5,
            render_target_count: 2,
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
        };

        let snapshot = FrameSnapshot::from_capture(
            &capture,
            DeltaUploadStats::default(),
            #[cfg(feature = "text")]
            None,
            3,
            0.25,
        );

        assert_eq!(snapshot.quad_count, 100);
        assert_eq!(snapshot.draw_call_count, 3); // 2 + 1
        assert_eq!(snapshot.damage_region_count, 3);
        assert!((snapshot.damage_area_fraction - 0.25).abs() < f32::EPSILON);
    }

    #[test]
    fn with_capacity() {
        let profiler = Profiler::with_capacity(50);
        assert_eq!(profiler.history().capacity(), 50);
    }

    #[test]
    fn frame_active_and_cancel_clears_stale_spans() {
        let mut profiler = Profiler::new();
        assert!(!profiler.is_frame_active());

        profiler.begin_frame(1);
        assert!(profiler.is_frame_active());
        profiler.record_phase("aborted", std::time::Duration::from_micros(500));
        profiler.cancel_frame();
        assert!(!profiler.is_frame_active());
        assert!(profiler.latest().is_none());

        // Starting a fresh frame after a cancel or an unended frame must not
        // inherit spans from the aborted frame.
        profiler.begin_frame(2);
        profiler.record_phase("stale", std::time::Duration::from_micros(300));
        profiler.begin_frame(3);
        profiler.record_phase("fresh", std::time::Duration::from_micros(100));
        profiler.end_frame(make_snapshot());

        assert!(!profiler.is_frame_active());
        let latest = profiler.latest().unwrap();
        assert_eq!(latest.frame_number, 3);
        assert_eq!(latest.cpu_phases.len(), 1);
        assert_eq!(latest.cpu_phases[0].label, "fresh");
    }
}
