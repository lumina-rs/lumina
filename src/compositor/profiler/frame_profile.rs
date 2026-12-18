//! Unified per-frame profiling snapshot.
//!
//! Aggregates CPU spans, GPU timing, and all existing compositor
//! statistics into a single [`FrameProfile`] for each rendered frame.

use super::cpu_spans::CpuSpan;
#[cfg(feature = "gpu-profiler")]
use crate::compositor::gpu_timestamps::GpuFrameTiming;
use crate::compositor::resources::DeltaUploadStats;

/// Complete profiling data for a single frame.
///
/// Produced by [`Profiler::end_frame`](super::Profiler::end_frame) and
/// stored in the [`ProfileHistory`](super::ProfileHistory) ring buffer.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FrameProfile {
    /// Monotonically increasing frame number.
    pub frame_number: u64,
    /// When this frame started.
    pub timestamp: web_time::Instant,
    /// Total wall-clock time for the frame in microseconds.
    pub wall_time_us: f64,
    /// CPU phase timings collected via `profile_scope!`.
    pub cpu_phases: Vec<CpuSpan>,

    // --- GPU timing (from existing gpu_timestamps infrastructure) ---
    /// GPU timing from the previous frame (one-frame delayed readback).
    ///
    /// `None` when GPU profiling is unavailable or on the first frame.
    #[cfg(feature = "gpu-profiler")]
    pub gpu_timing: Option<GpuFrameTiming>,

    // --- Render workload ---
    /// Total quad instances rendered.
    pub quad_count: u32,
    /// Total text regions rendered.
    pub text_region_count: u32,
    /// Total draw calls across all phases.
    pub draw_call_count: u32,
    /// Number of render targets (including offscreen).
    pub render_target_count: u32,

    // --- Buffer upload stats ---
    /// Delta upload statistics (bandwidth savings from partial uploads).
    pub delta_upload: DeltaUploadStats,

    // --- Text cache ---
    /// Text instance cache hit/miss/entry stats for this frame.
    ///
    /// `None` when the `text` feature is disabled.
    #[cfg(feature = "text")]
    pub text_cache: Option<crate::text::TextInstanceCacheStats>,

    // --- Damage tracking ---
    /// Number of damaged regions this frame.
    pub damage_region_count: u32,
    /// Fraction of the viewport that was damaged (0.0 = nothing, 1.0 = full).
    pub damage_area_fraction: f32,
}

impl FrameProfile {
    /// Total GPU time in microseconds, or `None` if unavailable.
    #[cfg(feature = "gpu-profiler")]
    pub fn gpu_total_us(&self) -> Option<f64> {
        self.gpu_timing.as_ref().map(|t| t.gpu_total_us)
    }

    /// Total CPU time from recorded spans in microseconds.
    ///
    /// This is the sum of all `profile_scope!` durations, not the wall time.
    /// It may be less than `wall_time_us` if not all code paths are instrumented.
    pub fn cpu_total_us(&self) -> f64 {
        self.cpu_phases.iter().map(|s| s.duration_us).sum()
    }

    /// Looks up a CPU phase by label, returning its duration in microseconds.
    ///
    /// Returns `None` if no span with that label was recorded.
    pub fn cpu_phase_us(&self, label: &str) -> Option<f64> {
        self.cpu_phases
            .iter()
            .find(|s| s.label == label)
            .map(|s| s.duration_us)
    }

    /// Returns the frame time budget remaining in microseconds for a target FPS.
    ///
    /// Positive means under budget; negative means over budget.
    pub fn budget_remaining_us(&self, target_fps: f32) -> f64 {
        let budget_us = 1_000_000.0 / target_fps as f64;
        budget_us - self.wall_time_us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_profile() -> FrameProfile {
        FrameProfile {
            frame_number: 42,
            timestamp: web_time::Instant::now(),
            wall_time_us: 8000.0,
            cpu_phases: vec![
                CpuSpan {
                    label: "layout",
                    duration_us: 1200.0,
                },
                CpuSpan {
                    label: "upload",
                    duration_us: 300.0,
                },
                CpuSpan {
                    label: "encode",
                    duration_us: 500.0,
                },
            ],
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
            quad_count: 150,
            text_region_count: 5,
            draw_call_count: 3,
            render_target_count: 2,
            delta_upload: DeltaUploadStats::default(),
            #[cfg(feature = "text")]
            text_cache: None,
            damage_region_count: 2,
            damage_area_fraction: 0.15,
        }
    }

    #[test]
    fn cpu_total() {
        let p = make_profile();
        assert!((p.cpu_total_us() - 2000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn cpu_phase_lookup() {
        let p = make_profile();
        assert!((p.cpu_phase_us("layout").unwrap() - 1200.0).abs() < f64::EPSILON);
        assert!((p.cpu_phase_us("upload").unwrap() - 300.0).abs() < f64::EPSILON);
        assert!(p.cpu_phase_us("nonexistent").is_none());
    }

    #[test]
    fn budget_remaining_60fps() {
        let p = make_profile(); // wall_time_us = 8000
        let remaining = p.budget_remaining_us(60.0);
        // Budget at 60fps = 16666.67us, remaining ≈ 8666.67
        let expected = 1_000_000.0 / 60.0 - 8000.0;
        assert!((remaining - expected).abs() < 0.01);
    }

    #[test]
    fn budget_remaining_over_budget() {
        let mut p = make_profile();
        p.wall_time_us = 20000.0; // 20ms, over 60fps budget
        assert!(p.budget_remaining_us(60.0) < 0.0);
    }

    #[cfg(feature = "gpu-profiler")]
    #[test]
    fn gpu_total_none_when_no_timing() {
        let p = make_profile();
        assert!(p.gpu_total_us().is_none());
    }

    #[cfg(feature = "gpu-profiler")]
    #[test]
    fn gpu_total_with_timing() {
        use crate::compositor::gpu_timestamps::{GpuFrameTiming, GpuPassTiming};
        let mut p = make_profile();
        p.gpu_timing = Some(GpuFrameTiming {
            passes: vec![
                GpuPassTiming {
                    label: "sdf".into(),
                    gpu_us: 800.0,
                },
                GpuPassTiming {
                    label: "blur".into(),
                    gpu_us: 200.0,
                },
            ],
            gpu_total_us: 1000.0,
        });
        assert!((p.gpu_total_us().unwrap() - 1000.0).abs() < f64::EPSILON);
    }
}
