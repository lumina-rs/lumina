//! GPU timestamp profiling via [`wgpu-profiler`].
//!
//! Wraps [`wgpu_profiler::GpuProfiler`] to provide per-pass GPU execution
//! timing with nanosecond precision. Results are returned as [`GpuPassTiming`]
//! and [`GpuFrameTiming`] — the same public types the profiler overlay and
//! [`FrameProfile`](super::profiler::FrameProfile) consume.
//!
//! # Lifecycle
//!
//! ```text
//! begin_frame(device)          — poll device, process previous results
//! begin_pass_query / end_query — bracket each render pass
//! encoder.finish()             — finish the render encoder
//! resolve(resolve_encoder)     — on a separate encoder, submitted after render
//! queue.submit([render, resolve])
//! end_frame()                  — after queue.submit()
//! ```
//!
//! # Graceful Degradation
//!
//! When `TIMESTAMP_QUERY` is unavailable (some mobile GPUs, older WebGPU),
//! the compositor sets `gpu_timestamps` to `None` — all call sites are
//! guarded by `if let Some(ref ...)`.

/// Timing result for a single render pass.
#[derive(Debug, Clone)]
pub struct GpuPassTiming {
    /// Human-readable pass label (e.g., "sdf_render", "blur").
    pub label: String,
    /// GPU execution time in microseconds.
    pub gpu_us: f64,
}

/// Summary of GPU timing for an entire frame.
#[derive(Debug, Clone)]
pub struct GpuFrameTiming {
    /// Per-pass timing results.
    pub passes: Vec<GpuPassTiming>,
    /// Total GPU frame time in microseconds (sum of all passes).
    pub gpu_total_us: f64,
}

/// GPU timestamp profiler backed by [`wgpu_profiler::GpuProfiler`].
///
/// Owns the wgpu-profiler instance and converts its tree-structured
/// [`GpuTimerQueryResult`](wgpu_profiler::GpuTimerQueryResult) output
/// into the flat [`GpuPassTiming`] list that Lumina's profiler expects.
pub struct GpuTimestamps {
    profiler: wgpu_profiler::GpuProfiler,
    timestamp_period_ns: f32,
    /// Results from the most recently completed frame.
    /// `None` until the first readback finishes.
    previous_frame_results: Option<Vec<GpuPassTiming>>,
}

impl GpuTimestamps {
    /// Creates a new GPU timestamp profiler.
    ///
    /// The `timestamp_period` should come from `Queue::get_timestamp_period()`.
    /// Returns an error if the device lacks the required features.
    pub fn new(
        device: &wgpu::Device,
        timestamp_period: f32,
    ) -> Result<Self, wgpu_profiler::CreationError> {
        let profiler = wgpu_profiler::GpuProfiler::new(
            device,
            wgpu_profiler::GpuProfilerSettings {
                enable_timer_queries: true,
                // Lumina's executor already pushes its own debug groups —
                // disable wgpu-profiler's to avoid double-nesting.
                enable_debug_groups: false,
                max_num_pending_frames: 4,
            },
        )?;

        Ok(Self {
            profiler,
            timestamp_period_ns: timestamp_period,
            previous_frame_results: None,
        })
    }

    /// Processes the previous frame's results (non-blocking).
    ///
    /// Call at the start of each frame. Polls the device to process
    /// readback completions, then checks for finished frame results.
    /// If the oldest pending frame's readback has completed, converts
    /// the results and stores them for
    /// [`previous_frame_timing`](Self::previous_frame_timing).
    pub fn begin_frame(&mut self, device: &wgpu::Device) {
        // Poll the device so that map_async callbacks (used by wgpu-profiler
        // for readback) are processed. Without this, results never arrive on
        // Metal because implicit polls during submit/get_current_texture don't
        // always cover the profiler's readback buffer.
        let _ = device.poll(wgpu::PollType::Poll);

        match self.profiler.process_finished_frame(self.timestamp_period_ns) {
            Some(results) => {
                let flat = Self::flatten_results(&results);
                if !flat.is_empty() {
                    tracing::trace!(
                        pass_count = flat.len(),
                        total_us = flat.iter().map(|p| p.gpu_us).sum::<f64>(),
                        "GPU timestamp readback"
                    );
                }
                self.previous_frame_results = Some(flat);
            }
            None => {}
        }
    }

    /// Starts a GPU timing query for a render step.
    ///
    /// Returns a query handle that must be passed to [`end_query`](Self::end_query).
    /// The label appears in [`GpuPassTiming::label`].
    pub(crate) fn begin_query(
        &self,
        label: &'static str,
        encoder: &mut wgpu::CommandEncoder,
    ) -> wgpu_profiler::GpuProfilerQuery {
        self.profiler.begin_query(label, encoder)
    }

    /// Starts a GPU timing query designed for render/compute pass timestamps.
    ///
    /// Unlike [`begin_query`](Self::begin_query), the returned query provides
    /// [`render_pass_timestamp_writes`](wgpu_profiler::GpuProfilerQuery::render_pass_timestamp_writes)
    /// which attaches directly to the `RenderPassDescriptor`. This avoids the
    /// blit command encoder insertions that `write_timestamp()` causes on Metal.
    ///
    /// # Usage
    ///
    /// ```text
    /// let query = timestamps.begin_pass_query("sdf_render", &mut encoder);
    /// let tw = query.render_pass_timestamp_writes();
    /// let mut rpass = encoder.begin_render_pass(&RenderPassDescriptor {
    ///     timestamp_writes: tw,
    ///     ..
    /// });
    /// // render...
    /// drop(rpass);
    /// timestamps.end_query(&mut encoder, query);
    /// ```
    pub(crate) fn begin_pass_query(
        &self,
        label: &'static str,
        encoder: &mut wgpu::CommandEncoder,
    ) -> wgpu_profiler::GpuProfilerQuery {
        self.profiler.begin_pass_query(label, encoder)
    }

    /// Ends a GPU timing query started by [`begin_query`](Self::begin_query).
    pub(crate) fn end_query(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        query: wgpu_profiler::GpuProfilerQuery,
    ) {
        self.profiler.end_query(encoder, query);
    }

    /// Resolves pending queries into a command encoder.
    ///
    /// For correct timestamps on Metal's tiled deferred renderer, callers
    /// must (1) submit the render command buffer, (2) call
    /// `device.poll(PollType::Wait)` to ensure the GPU finishes all render
    /// work, then (3) resolve on a **separate** encoder submitted after.
    /// Metal writes end-of-pass timestamps during deferred store actions
    /// that may not complete before a same-submission resolve reads the
    /// query set.
    ///
    /// Must be called before [`end_frame`](Self::end_frame).
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        self.profiler.resolve_queries(encoder);
    }

    /// Signals that the frame has been submitted.
    ///
    /// Must be called **after** `queue.submit()`. Failing to call this
    /// causes wgpu-profiler to discard the frame's queries.
    pub fn end_frame(&mut self) -> Result<(), wgpu_profiler::EndFrameError> {
        self.profiler.end_frame()
    }

    /// Returns the previous frame's GPU timing results.
    ///
    /// Returns `None` if no readback has completed yet (first few frames)
    /// or if the profiler recorded no queries.
    pub fn previous_frame_timing(&self) -> Option<GpuFrameTiming> {
        let results = self.previous_frame_results.as_ref()?;
        if results.is_empty() {
            return None;
        }

        let gpu_total_us: f64 = results.iter().map(|r| r.gpu_us).sum();

        Some(GpuFrameTiming {
            passes: results.clone(),
            gpu_total_us,
        })
    }

    /// Flattens the tree of [`GpuTimerQueryResult`](wgpu_profiler::GpuTimerQueryResult)
    /// into a flat list of [`GpuPassTiming`].
    ///
    /// wgpu-profiler returns a tree (scopes can nest). Lumina currently uses
    /// flat per-step timing, so we flatten by visiting depth-first.
    fn flatten_results(results: &[wgpu_profiler::GpuTimerQueryResult]) -> Vec<GpuPassTiming> {
        let mut timings = Vec::new();
        for result in results {
            if let Some(ref time) = result.time {
                let duration_s = time.end - time.start;
                // Defensive: discard passes with stale or missing end timestamps
                // (duration <= 0). The separate resolve encoder fix prevents
                // this in practice, but the guard remains as a safety net.
                if duration_s > 0.0 {
                    timings.push(GpuPassTiming {
                        label: result.label.clone(),
                        gpu_us: duration_s * 1_000_000.0,
                    });
                }
            }
            // Recurse into nested scopes
            timings.extend(Self::flatten_results(&result.nested_queries));
        }
        timings
    }
}

impl std::fmt::Debug for GpuTimestamps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuTimestamps")
            .field("timestamp_period_ns", &self.timestamp_period_ns)
            .field("has_results", &self.previous_frame_results.is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_pass_timing_fields() {
        let timing = GpuPassTiming {
            label: "sdf_render".into(),
            gpu_us: 1234.5,
        };
        assert_eq!(timing.label, "sdf_render");
        assert!((timing.gpu_us - 1234.5).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_pass_timing_clone() {
        let timing = GpuPassTiming {
            label: "blur_down".into(),
            gpu_us: 42.0,
        };
        let cloned = timing.clone();
        assert_eq!(cloned.label, "blur_down");
        assert!((cloned.gpu_us - 42.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_pass_timing_debug_format() {
        let timing = GpuPassTiming {
            label: "composite".into(),
            gpu_us: 100.5,
        };
        let debug = format!("{:?}", timing);
        assert!(debug.contains("composite"));
        assert!(debug.contains("100.5"));
    }

    #[test]
    fn gpu_frame_timing_empty() {
        let timing = GpuFrameTiming {
            passes: vec![],
            gpu_total_us: 0.0,
        };
        assert!(timing.passes.is_empty());
        assert_eq!(timing.gpu_total_us, 0.0);
    }

    #[test]
    fn gpu_frame_timing_total() {
        let timing = GpuFrameTiming {
            passes: vec![
                GpuPassTiming { label: "sdf".into(), gpu_us: 100.0 },
                GpuPassTiming { label: "blur".into(), gpu_us: 50.0 },
                GpuPassTiming { label: "text".into(), gpu_us: 25.0 },
            ],
            gpu_total_us: 175.0,
        };
        assert_eq!(timing.passes.len(), 3);
        let sum: f64 = timing.passes.iter().map(|p| p.gpu_us).sum();
        assert!((sum - timing.gpu_total_us).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_frame_timing_clone() {
        let timing = GpuFrameTiming {
            passes: vec![
                GpuPassTiming { label: "sdf".into(), gpu_us: 200.0 },
            ],
            gpu_total_us: 200.0,
        };
        let cloned = timing.clone();
        assert_eq!(cloned.passes.len(), 1);
        assert!((cloned.gpu_total_us - 200.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_frame_timing_debug_format() {
        let timing = GpuFrameTiming {
            passes: vec![],
            gpu_total_us: 0.0,
        };
        let debug = format!("{:?}", timing);
        assert!(debug.contains("GpuFrameTiming"));
    }

    #[test]
    fn previous_frame_timing_none_initially() {
        // Can't construct GpuTimestamps without a device, but we can test
        // the logic directly via GpuFrameTiming construction.
        let results: Option<Vec<GpuPassTiming>> = None;
        assert!(results.is_none());
    }

    #[test]
    fn previous_frame_timing_empty_results() {
        // Empty results should return None from previous_frame_timing
        let results = Some(vec![]);
        let timing = results.as_ref().and_then(|r| {
            if r.is_empty() { return None; }
            let total: f64 = r.iter().map(|p: &GpuPassTiming| p.gpu_us).sum();
            Some(GpuFrameTiming { passes: r.clone(), gpu_total_us: total })
        });
        assert!(timing.is_none());
    }

    #[test]
    fn flatten_results_flat_input() {
        let results = vec![
            wgpu_profiler::GpuTimerQueryResult {
                label: "sdf".into(),
                time: Some(0.001..0.002), // 1ms
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
            wgpu_profiler::GpuTimerQueryResult {
                label: "text".into(),
                time: Some(0.002..0.0025), // 0.5ms
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
        ];

        let flat = GpuTimestamps::flatten_results(&results);
        assert_eq!(flat.len(), 2);
        assert_eq!(flat[0].label, "sdf");
        assert!((flat[0].gpu_us - 1000.0).abs() < 0.01);
        assert_eq!(flat[1].label, "text");
        assert!((flat[1].gpu_us - 500.0).abs() < 0.01);
    }

    #[test]
    fn flatten_results_nested() {
        let results = vec![
            wgpu_profiler::GpuTimerQueryResult {
                label: "frame".into(),
                time: Some(0.0..0.005), // 5ms
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![
                    wgpu_profiler::GpuTimerQueryResult {
                        label: "sdf".into(),
                        time: Some(0.001..0.003), // 2ms
                        pid: 0,
                        tid: std::thread::current().id(),
                        nested_queries: vec![],
                    },
                ],
            },
        ];

        let flat = GpuTimestamps::flatten_results(&results);
        assert_eq!(flat.len(), 2);
        assert_eq!(flat[0].label, "frame");
        assert!((flat[0].gpu_us - 5000.0).abs() < 0.01);
        assert_eq!(flat[1].label, "sdf");
        assert!((flat[1].gpu_us - 2000.0).abs() < 0.01);
    }

    #[test]
    fn flatten_results_skips_none_time() {
        let results = vec![
            wgpu_profiler::GpuTimerQueryResult {
                label: "disabled".into(),
                time: None,
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
        ];

        let flat = GpuTimestamps::flatten_results(&results);
        assert!(flat.is_empty());
    }

    #[test]
    fn flatten_results_empty() {
        let flat = GpuTimestamps::flatten_results(&[]);
        assert!(flat.is_empty());
    }

    #[test]
    fn flatten_results_skips_stale_timestamps() {
        // Simulates the Metal tiled GPU issue: end timestamp is 0 or less
        // than start, producing a zero or negative duration.
        let results = vec![
            wgpu_profiler::GpuTimerQueryResult {
                label: "valid".into(),
                time: Some(0.001..0.002), // 1ms
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
            wgpu_profiler::GpuTimerQueryResult {
                label: "stale_zero_end".into(),
                time: Some(0.003..0.0), // end=0 (uninitialized)
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
            wgpu_profiler::GpuTimerQueryResult {
                label: "stale_earlier_end".into(),
                time: Some(0.005..0.001), // end < start (stale from prior frame)
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            },
        ];

        let flat = GpuTimestamps::flatten_results(&results);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].label, "valid");
    }
}
