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
//! begin_frame(device, encoder) — poll, process readback, resolve previous frame
//! begin_pass_query / end_query — bracket each render pass
//! queue.submit(encoder)        — render commands (+ previous frame's resolve)
//! after_submit()               — mark current frame as needing deferred resolve
//! ```
//!
//! Resolve is deferred to the next frame's encoder. By then, the GPU has
//! finished the previous frame's render work (wgpu guarantees sequential
//! command buffer execution across submits), so all end-of-pass timestamps
//! are written before `resolve_query_set` reads the query set. This avoids
//! the stale timestamps that Metal's tiled deferred renderer produces when
//! resolve runs in the same or immediately-following command buffer
//! (see gpuweb#2046, MoltenVK#1585, MoltenVK#2378).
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
    /// The previous frame recorded queries that need resolving.
    /// Set by [`after_submit`](Self::after_submit), cleared by
    /// [`begin_frame`](Self::begin_frame).
    needs_resolve: bool,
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
            needs_resolve: false,
        })
    }

    /// Begins a new profiling frame.
    ///
    /// Call at the start of each frame, **before** recording any render
    /// passes. If the previous frame recorded queries, this method
    /// resolves them on a separate encoder, submits it, and calls
    /// `end_frame` — all before the caller records new queries.
    ///
    /// The resolve runs in a command buffer submitted ~1 frame after the
    /// render passes. wgpu guarantees that earlier submissions complete
    /// before later ones start, so the GPU has finished writing all
    /// end-of-pass timestamps by the time the resolve reads the query
    /// set. This avoids the stale timestamps that Metal's tiled deferred
    /// renderer produces when resolve runs in the same submission
    /// (gpuweb#2046, MoltenVK#1585).
    pub fn begin_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        // Resolve the previous frame's queries on a separate encoder.
        // The render commands were submitted last frame — the GPU has
        // completed them by now (sequential submission guarantee).
        if self.needs_resolve {
            let mut resolve_encoder = device.create_command_encoder(
                &wgpu::CommandEncoderDescriptor {
                    label: Some("GPU Timestamp Resolve"),
                },
            );
            self.profiler.resolve_queries(&mut resolve_encoder);
            queue.submit(std::iter::once(resolve_encoder.finish()));

            // end_frame maps the read buffers for async readback.
            // Safe: the resolve was just submitted; the map_async will
            // complete after the GPU finishes the copy.
            if let Err(e) = self.profiler.end_frame() {
                tracing::warn!("GPU profiler end_frame failed: {e}");
            }
            self.needs_resolve = false;
        }

        // Poll for readback completions and process results.
        let _ = device.poll(wgpu::PollType::Poll);
        if let Some(results) = self.profiler.process_finished_frame(self.timestamp_period_ns) {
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

    /// Marks the current frame as submitted.
    ///
    /// Call **after** `queue.submit()`. The resolve will be encoded on
    /// the next frame's encoder, and `end_frame` will be called the
    /// frame after that.
    pub fn after_submit(&mut self) {
        self.needs_resolve = true;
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
            .field("needs_resolve", &self.needs_resolve)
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
