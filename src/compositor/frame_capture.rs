//! Programmatic frame capture with structured metadata.
//!
//! Captures the complete render state at any frame for offline debugging.
//! Integrates with wgpu debug groups (visible in RenderDoc/Xcode GPU Debugger)
//! and emits structured tracing events.
//!
//! # Usage
//!
//! ```ignore
//! compositor.on_frame_capture(|capture| {
//!     println!("Frame {}: {} phases, {} quads",
//!         capture.frame_number,
//!         capture.phases.len(),
//!         capture.quad_count,
//!     );
//! });
//! ```

/// A complete snapshot of one frame's render state.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct FrameCapture {
    /// Monotonically increasing frame number.
    pub frame_number: u64,
    /// Timestamp when the frame was captured.
    pub timestamp: web_time::Instant,
    /// Render phases executed in this frame.
    pub phases: Vec<CapturePhase>,
    /// Total number of quad instances rendered.
    pub quad_count: u32,
    /// Total number of text regions rendered.
    pub text_region_count: u32,
    /// Number of render targets used (including offscreen).
    pub render_target_count: u32,
    /// GPU timing from the previous frame (one frame delayed to avoid stalls).
    ///
    /// `None` when GPU profiling is unavailable or on the first frame.
    /// Requires the `gpu-profiler` feature.
    #[cfg(feature = "gpu-profiler")]
    pub gpu_timing: Option<super::gpu_timestamps::GpuFrameTiming>,
}

/// One phase of the render pipeline.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct CapturePhase {
    /// Human-readable phase name (e.g. "shape_pass", "blur_h", "composite").
    pub name: String,
    /// Number of draw calls in this phase.
    pub draw_calls: u32,
    /// Number of instances rendered in this phase.
    pub instances: u32,
    /// Render target dimensions for this phase.
    pub render_target_size: (u32, u32),
    /// GPU execution time in microseconds (from previous frame's timestamps).
    ///
    /// `None` when GPU profiling is unavailable or for phases without timing data.
    /// Requires the `gpu-profiler` feature.
    #[cfg(feature = "gpu-profiler")]
    pub gpu_us: Option<f64>,
}

/// Callback hook for frame capture — registered on Compositor.
pub type FrameCaptureCallback = Box<dyn Fn(&FrameCapture) + Send>;

/// Tracks render phases within a single frame.
///
/// Created at the start of each frame, accumulates phase data, and
/// produces a [`FrameCapture`] at the end.
#[derive(Debug)]
pub struct FrameCaptureTracker {
    frame_number: u64,
    timestamp: web_time::Instant,
    phases: Vec<CapturePhase>,
    quad_count: u32,
    text_region_count: u32,
    render_target_count: u32,
    /// GPU timing from the previous frame.
    #[cfg(feature = "gpu-profiler")]
    gpu_timing: Option<super::gpu_timestamps::GpuFrameTiming>,
}

impl FrameCaptureTracker {
    /// Starts tracking a new frame.
    pub fn new(frame_number: u64) -> Self {
        Self {
            frame_number,
            timestamp: web_time::Instant::now(),
            phases: Vec::new(),
            quad_count: 0,
            text_region_count: 0,
            render_target_count: 0,
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
        }
    }

    /// Records a render phase.
    pub fn record_phase(
        &mut self,
        name: impl Into<String>,
        draw_calls: u32,
        instances: u32,
        render_target_size: (u32, u32),
    ) {
        self.phases.push(CapturePhase {
            name: name.into(),
            draw_calls,
            instances,
            render_target_size,
            #[cfg(feature = "gpu-profiler")]
            gpu_us: None,
        });
    }

    /// Adds to the quad count.
    pub fn add_quads(&mut self, count: u32) {
        self.quad_count += count;
    }

    /// Adds to the text region count.
    pub fn add_text_regions(&mut self, count: u32) {
        self.text_region_count += count;
    }

    /// Sets the render target count.
    pub fn set_render_target_count(&mut self, count: u32) {
        self.render_target_count = count;
    }

    /// Increments the render target count (e.g. for an offscreen RTT pass).
    pub fn add_render_target(&mut self) {
        self.render_target_count += 1;
    }

    /// Attaches GPU timing data from the previous frame.
    ///
    /// Call this before `finish()` to include GPU timing in the capture.
    /// Requires the `gpu-profiler` feature.
    #[cfg(feature = "gpu-profiler")]
    pub fn set_gpu_timing(&mut self, timing: super::gpu_timestamps::GpuFrameTiming) {
        self.gpu_timing = Some(timing);
    }

    /// Finalizes tracking and produces a [`FrameCapture`].
    pub fn finish(self) -> FrameCapture {
        FrameCapture {
            frame_number: self.frame_number,
            timestamp: self.timestamp,
            phases: self.phases,
            quad_count: self.quad_count,
            text_region_count: self.text_region_count,
            render_target_count: self.render_target_count,
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: self.gpu_timing,
        }
    }
}

impl FrameCapture {
    /// Emits a structured tracing debug event summarizing this capture.
    pub fn trace_summary(&self) {
        #[cfg(feature = "gpu-profiler")]
        let gpu_total_us = self.gpu_timing.as_ref().map(|t| t.gpu_total_us);

        tracing::debug!(
            frame = self.frame_number,
            phases = self.phases.len(),
            quads = self.quad_count,
            text_regions = self.text_region_count,
            render_targets = self.render_target_count,
            total_draw_calls = self.phases.iter().map(|p| p.draw_calls).sum::<u32>(),
            total_instances = self.phases.iter().map(|p| p.instances).sum::<u32>(),
            "frame capture summary"
        );

        // Emit per-pass GPU timing when available (one-frame delayed readback)
        #[cfg(feature = "gpu-profiler")]
        if let Some(ref timing) = self.gpu_timing {
            let gpu_frame = self.frame_number.saturating_sub(1);
            for pass in &timing.passes {
                tracing::debug!(
                    frame = self.frame_number,
                    gpu_frame,
                    gpu_us = pass.gpu_us,
                    pass = pass.label,
                    "GPU pass timing"
                );
            }
            if let Some(total) = gpu_total_us {
                tracing::debug!(
                    frame = self.frame_number,
                    gpu_frame,
                    gpu_total_us = total,
                    passes = timing.passes.len(),
                    "GPU frame timing"
                );
            }
        }
    }

    /// Returns the GPU timing for the previous frame, if available.
    ///
    /// Requires the `gpu-profiler` feature.
    #[cfg(feature = "gpu-profiler")]
    pub fn gpu_timing(&self) -> Option<&super::gpu_timestamps::GpuFrameTiming> {
        self.gpu_timing.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_creates_capture() {
        let mut tracker = FrameCaptureTracker::new(42);
        tracker.record_phase("shape_pass", 3, 100, (1920, 1080));
        tracker.record_phase("blur_h", 1, 1, (960, 540));
        tracker.record_phase("composite", 2, 50, (1920, 1080));
        tracker.add_quads(100);
        tracker.add_text_regions(5);
        tracker.set_render_target_count(3);

        let capture = tracker.finish();
        assert_eq!(capture.frame_number, 42);
        assert_eq!(capture.phases.len(), 3);
        assert_eq!(capture.quad_count, 100);
        assert_eq!(capture.text_region_count, 5);
        assert_eq!(capture.render_target_count, 3);
    }

    #[test]
    fn capture_phase_fields() {
        let phase = CapturePhase {
            name: "shape_pass".to_string(),
            draw_calls: 5,
            instances: 200,
            render_target_size: (800, 600),
            #[cfg(feature = "gpu-profiler")]
            gpu_us: None,
        };
        assert_eq!(phase.name, "shape_pass");
        assert_eq!(phase.draw_calls, 5);
        assert_eq!(phase.instances, 200);
        assert_eq!(phase.render_target_size, (800, 600));
    }

    #[test]
    fn tracker_accumulates_quads_and_text() {
        let mut tracker = FrameCaptureTracker::new(0);
        tracker.add_quads(10);
        tracker.add_quads(20);
        tracker.add_text_regions(3);
        tracker.add_text_regions(7);

        let capture = tracker.finish();
        assert_eq!(capture.quad_count, 30);
        assert_eq!(capture.text_region_count, 10);
    }

    #[test]
    fn empty_tracker() {
        let tracker = FrameCaptureTracker::new(1);
        let capture = tracker.finish();
        assert_eq!(capture.frame_number, 1);
        assert!(capture.phases.is_empty());
        assert_eq!(capture.quad_count, 0);
        assert_eq!(capture.text_region_count, 0);
        assert_eq!(capture.render_target_count, 0);
    }

    #[test]
    fn trace_summary_does_not_panic() {
        let capture = FrameCapture {
            frame_number: 1,
            timestamp: web_time::Instant::now(),
            phases: vec![CapturePhase {
                name: "test".to_string(),
                draw_calls: 1,
                instances: 10,
                render_target_size: (100, 100),
                #[cfg(feature = "gpu-profiler")]
                gpu_us: None,
            }],
            quad_count: 10,
            text_region_count: 2,
            render_target_count: 1,
            #[cfg(feature = "gpu-profiler")]
            gpu_timing: None,
        };
        capture.trace_summary();
    }
}
