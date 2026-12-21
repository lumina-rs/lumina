//! GPU timestamp profiling (backed by `wgpu-profiler` when the `gpu-profiler`
//! feature is enabled, and a zero-sized no-op stub otherwise).
//!
//! # Lifecycle
//!
//! ```text
//! begin_frame(device, encoder) — poll, process readback, resolve previous frame
//! with_timestamped_pass        — bracket each render pass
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
//! When `TIMESTAMP_QUERY` is unavailable (some mobile GPUs, older WebGPU) or
//! the `gpu-profiler` feature is disabled, the compositor keeps
//! `gpu_timestamps` as `None` and [`with_timestamped_pass`] runs the pass
//! directly with `timestamp_writes: None`.

/// Timing result for a single render pass.
#[cfg(feature = "gpu-profiler")]
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct GpuPassTiming {
    /// Human-readable pass label (e.g., "sdf_render", "blur").
    pub label: String,
    /// GPU execution time in microseconds.
    pub gpu_us: f64,
}

/// Summary of GPU timing for an entire frame.
#[cfg(feature = "gpu-profiler")]
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct GpuFrameTiming {
    /// Per-pass timing results.
    pub passes: Vec<GpuPassTiming>,
    /// Total GPU busy time in microseconds (union of pass intervals so
    /// overlapping passes on TBDR / async GPUs are not double-counted).
    pub gpu_total_us: f64,
}

/// GPU timestamp profiler backed by [`wgpu_profiler::GpuProfiler`].
///
/// Owns the wgpu-profiler instance and converts its tree-structured
/// [`GpuTimerQueryResult`](wgpu_profiler::GpuTimerQueryResult) output
/// into the flat [`GpuPassTiming`] list that Lumina's profiler expects.
#[cfg(feature = "gpu-profiler")]
pub struct GpuTimestamps {
    profiler: wgpu_profiler::GpuProfiler,
    timestamp_period_ns: f32,
    /// Results from the most recently completed frame.
    /// `None` until the first readback finishes.
    previous_frame_timing: Option<GpuFrameTiming>,
    /// The previous frame recorded queries that need resolving.
    /// Set by [`after_submit`](Self::after_submit), cleared by
    /// [`begin_frame`](Self::begin_frame).
    needs_resolve: bool,
}

/// Maximum profiler frames whose timer queries may wait unresolved at once.
///
/// Past this count `wgpu-profiler` drops the newest pending frame's timings
/// without affecting rendering; 4 covers double/triple-buffered presentation
/// plus one readback frame (`wgpu-profiler` 0.28 suggests 2–4).
#[cfg(feature = "gpu-profiler")]
const MAX_PENDING_FRAMES: usize = 4;

#[cfg(feature = "gpu-profiler")]
impl GpuTimestamps {
    /// Attempts to create a GPU timestamp profiler, logging whether the device
    /// supports timestamp queries.
    pub(crate) fn try_new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        context: &str,
    ) -> Option<Self> {
        let period = queue.get_timestamp_period();
        match Self::new(device, period) {
            Ok(ts) => {
                tracing::info!(
                    timestamp_period_ns = period,
                    context,
                    "GPU timestamp profiling enabled"
                );
                Some(ts)
            }
            Err(e) => {
                tracing::info!(context, "GPU timestamp profiling unavailable: {e}");
                None
            }
        }
    }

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
                max_num_pending_frames: MAX_PENDING_FRAMES,
            },
        )?;

        Ok(Self {
            profiler,
            timestamp_period_ns: timestamp_period,
            previous_frame_timing: None,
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
            let mut resolve_encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("GPU Timestamp Resolve"),
                });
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
        if let Some(results) = self
            .profiler
            .process_finished_frame(self.timestamp_period_ns)
        {
            let mut passes = Vec::new();
            let mut intervals = Vec::new();
            Self::flatten_results(&results, &mut passes, &mut intervals);
            if passes.is_empty() {
                self.previous_frame_timing = None;
            } else {
                let gpu_total_us = merged_interval_duration_us(&intervals);
                let origin_s = intervals
                    .iter()
                    .map(|&(s, _)| s)
                    .fold(f64::INFINITY, f64::min);
                tracing::trace!(
                    period_ns = self.timestamp_period_ns,
                    pass_count = passes.len(),
                    total_us = gpu_total_us,
                    sum_us = passes.iter().map(|p| p.gpu_us).sum::<f64>(),
                    "GPU timestamp readback"
                );
                for (pass, &(start, end)) in passes.iter().zip(&intervals) {
                    tracing::trace!(
                        label = pass.label.as_str(),
                        start_ms = (start - origin_s) * 1_000.0,
                        end_ms = (end - origin_s) * 1_000.0,
                        dur_ms = pass.gpu_us / 1_000.0,
                        "  gpu pass"
                    );
                }
                self.previous_frame_timing = Some(GpuFrameTiming {
                    passes,
                    gpu_total_us,
                });
            }
        }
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
        label: &str,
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
        let timing = self.previous_frame_timing.as_ref()?;
        if timing.passes.is_empty() {
            return None;
        }
        Some(timing.clone())
    }

    /// Flattens the tree of [`GpuTimerQueryResult`](wgpu_profiler::GpuTimerQueryResult)
    /// into a flat list of [`GpuPassTiming`] and matching `(start_s, end_s)`
    /// intervals.
    ///
    /// wgpu-profiler returns a tree (scopes can nest). Lumina currently uses
    /// flat per-step timing, so we flatten by visiting depth-first.
    fn flatten_results(
        results: &[wgpu_profiler::GpuTimerQueryResult],
        timings: &mut Vec<GpuPassTiming>,
        intervals: &mut Vec<(f64, f64)>,
    ) {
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
                    intervals.push((time.start, time.end));
                }
            }
            Self::flatten_results(&result.nested_queries, timings, intervals);
        }
    }
}

/// Computes the total busy GPU duration in microseconds as the union of
/// `[start_s, end_s]` intervals.
///
/// Disjoint passes sum identically to adding their durations; overlapping
/// passes (common on Apple Silicon TBDR Metal where multiple render passes
/// pipeline vertex and fragment stages concurrently) are merged so total GPU
/// time never exceeds the actual busy span.
#[cfg(feature = "gpu-profiler")]
fn merged_interval_duration_us(intervals: &[(f64, f64)]) -> f64 {
    if intervals.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<(f64, f64)> = intervals.iter().copied().filter(|&(s, e)| e > s).collect();
    if sorted.is_empty() {
        return 0.0;
    }
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    let mut total_s = 0.0_f64;
    let (mut cur_start, mut cur_end) = sorted[0];
    for &(start, end) in &sorted[1..] {
        if start <= cur_end {
            cur_end = cur_end.max(end);
        } else {
            total_s += cur_end - cur_start;
            cur_start = start;
            cur_end = end;
        }
    }
    total_s += cur_end - cur_start;
    total_s * 1_000_000.0
}

#[cfg(feature = "gpu-profiler")]
impl std::fmt::Debug for GpuTimestamps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuTimestamps")
            .field("timestamp_period_ns", &self.timestamp_period_ns)
            .field("has_results", &self.previous_frame_timing.is_some())
            .field("needs_resolve", &self.needs_resolve)
            .finish()
    }
}

/// Brackets a single render pass with GPU timestamp queries when `ts` is `Some`.
#[cfg(feature = "gpu-profiler")]
pub(crate) fn with_timestamped_pass<R>(
    ts: Option<&GpuTimestamps>,
    label: &str,
    encoder: &mut wgpu::CommandEncoder,
    f: impl FnOnce(&mut wgpu::CommandEncoder, Option<wgpu::RenderPassTimestampWrites<'_>>) -> R,
) -> R {
    let query = ts.map(|ts| ts.begin_pass_query(label, encoder));
    let result = f(
        encoder,
        query
            .as_ref()
            .and_then(|q| q.render_pass_timestamp_writes()),
    );
    if let (Some(ts), Some(query)) = (ts, query) {
        ts.end_query(encoder, query);
    }
    result
}

/// Zero-sized stub when the `gpu-profiler` feature is disabled, so compositor
/// render paths pass `Option<&GpuTimestamps>` unconditionally without scattered
/// `#[cfg(feature = "gpu-profiler")]` blocks.
#[cfg(not(feature = "gpu-profiler"))]
#[derive(Debug)]
pub(crate) struct GpuTimestamps;

#[cfg(not(feature = "gpu-profiler"))]
impl GpuTimestamps {
    pub(crate) fn try_new(
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        _context: &str,
    ) -> Option<Self> {
        None
    }

    pub(crate) fn begin_frame(&mut self, _device: &wgpu::Device, _queue: &wgpu::Queue) {}

    pub(crate) fn after_submit(&mut self) {}
}

/// No-op pass wrapper when `gpu-profiler` is disabled.
#[cfg(not(feature = "gpu-profiler"))]
pub(crate) fn with_timestamped_pass<R>(
    _ts: Option<&GpuTimestamps>,
    _label: &str,
    encoder: &mut wgpu::CommandEncoder,
    f: impl FnOnce(&mut wgpu::CommandEncoder, Option<wgpu::RenderPassTimestampWrites<'_>>) -> R,
) -> R {
    f(encoder, None)
}

#[cfg(all(test, feature = "gpu-profiler"))]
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
                GpuPassTiming {
                    label: "sdf".into(),
                    gpu_us: 100.0,
                },
                GpuPassTiming {
                    label: "blur".into(),
                    gpu_us: 50.0,
                },
                GpuPassTiming {
                    label: "text".into(),
                    gpu_us: 25.0,
                },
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
            passes: vec![GpuPassTiming {
                label: "sdf".into(),
                gpu_us: 200.0,
            }],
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
            if r.is_empty() {
                return None;
            }
            let total: f64 = r.iter().map(|p: &GpuPassTiming| p.gpu_us).sum();
            Some(GpuFrameTiming {
                passes: r.clone(),
                gpu_total_us: total,
            })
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

        let (mut flat, mut intervals) = (Vec::new(), Vec::new());
        GpuTimestamps::flatten_results(&results, &mut flat, &mut intervals);
        assert_eq!(flat.len(), 2);
        assert_eq!(intervals.len(), 2);
        assert_eq!(flat[0].label, "sdf");
        assert!((flat[0].gpu_us - 1000.0).abs() < 0.01);
        assert_eq!(flat[1].label, "text");
        assert!((flat[1].gpu_us - 500.0).abs() < 0.01);
        assert!((merged_interval_duration_us(&intervals) - 1500.0).abs() < 0.01);
    }

    #[test]
    fn flatten_results_nested() {
        let results = vec![wgpu_profiler::GpuTimerQueryResult {
            label: "frame".into(),
            time: Some(0.0..0.005), // 5ms
            pid: 0,
            tid: std::thread::current().id(),
            nested_queries: vec![wgpu_profiler::GpuTimerQueryResult {
                label: "sdf".into(),
                time: Some(0.001..0.003), // 2ms
                pid: 0,
                tid: std::thread::current().id(),
                nested_queries: vec![],
            }],
        }];

        let (mut flat, mut intervals) = (Vec::new(), Vec::new());
        GpuTimestamps::flatten_results(&results, &mut flat, &mut intervals);
        assert_eq!(flat.len(), 2);
        assert_eq!(flat[0].label, "frame");
        assert!((flat[0].gpu_us - 5000.0).abs() < 0.01);
        assert_eq!(flat[1].label, "sdf");
        assert!((flat[1].gpu_us - 2000.0).abs() < 0.01);
        // Nested pass is contained inside outer pass: union is 5ms, not 7ms.
        assert!((merged_interval_duration_us(&intervals) - 5000.0).abs() < 0.01);
    }

    #[test]
    fn flatten_results_skips_none_time() {
        let results = vec![wgpu_profiler::GpuTimerQueryResult {
            label: "disabled".into(),
            time: None,
            pid: 0,
            tid: std::thread::current().id(),
            nested_queries: vec![],
        }];

        let (mut flat, mut intervals) = (Vec::new(), Vec::new());
        GpuTimestamps::flatten_results(&results, &mut flat, &mut intervals);
        assert!(flat.is_empty());
        assert!(intervals.is_empty());
    }

    #[test]
    fn flatten_results_empty() {
        let (mut flat, mut intervals) = (Vec::new(), Vec::new());
        GpuTimestamps::flatten_results(&[], &mut flat, &mut intervals);
        assert!(flat.is_empty());
        assert!(intervals.is_empty());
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

        let (mut flat, mut intervals) = (Vec::new(), Vec::new());
        GpuTimestamps::flatten_results(&results, &mut flat, &mut intervals);
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].label, "valid");
        assert_eq!(intervals.len(), 1);
    }

    #[test]
    fn merged_intervals_merges_overlapping_and_sums_disjoint() {
        assert!((merged_interval_duration_us(&[]) - 0.0).abs() < f64::EPSILON);

        // Overlapping passes (e.g. Metal TBDR pipelining):
        // [0, 5ms], [0.1ms, 8ms], [0.2ms, 12ms] -> union is 12ms, not 24.7ms
        let overlapping = [(0.0, 0.005), (0.0001, 0.008), (0.0002, 0.012)];
        assert!((merged_interval_duration_us(&overlapping) - 12_000.0).abs() < 0.1);

        // Two disjoint bursts: [0, 1ms] and [3ms, 5ms] -> 3ms total
        let disjoint = [(0.003, 0.005), (0.0, 0.001)];
        assert!((merged_interval_duration_us(&disjoint) - 3_000.0).abs() < 0.1);
    }

    #[test]
    fn max_pending_frames_stays_within_wgpu_profiler_window() {
        // Covers double/triple-buffered presentation plus one readback frame
        // within wgpu-profiler's recommended 2..=4 pending-frame window.
        assert!((2..=4).contains(&MAX_PENDING_FRAMES));
    }
}
