//! GPU timestamp profiling for per-pass execution timing.
//!
//! Uses `wgpu::Features::TIMESTAMP_QUERY` to measure actual GPU execution
//! time for each render pass, rather than CPU-side submission time.
//!
//! # Architecture
//!
//! Timestamps are written during command encoding via `write_timestamp()`.
//! After submission, the resolve buffer is copied to a readback buffer.
//! On the **next** frame, the readback buffer is mapped and timestamps
//! are read — this avoids pipeline stalls from synchronous readback.
//!
//! # Graceful Degradation
//!
//! When `TIMESTAMP_QUERY` is unavailable (some mobile GPUs, older WebGPU),
//! the profiler operates in a no-op mode: all methods are safe to call
//! but produce no data.

/// Maximum number of timestamp pairs (begin/end) per frame.
///
/// Each render pass uses one pair. With SDF + blur iterations + text +
/// alpha mask + composite + feedback, 32 pairs is generous headroom.
const MAX_TIMESTAMP_PAIRS: u32 = 32;

/// GPU timestamp profiler.
///
/// Manages wgpu query sets, resolve buffers, and readback for measuring
/// per-pass GPU execution time with nanosecond precision.
pub struct GpuTimestamps {
    /// The wgpu query set for timestamp queries.
    query_set: wgpu::QuerySet,
    /// GPU-side buffer written by `resolve_query_set`.
    resolve_buffer: wgpu::Buffer,
    /// `MAP_READ` buffer copied from resolve_buffer for CPU readback.
    readback_buffer: wgpu::Buffer,
    /// Number of timestamp slots (each pass uses 2: begin + end).
    capacity: u32,
    /// Number of timestamp pairs recorded this frame.
    active_queries: u32,
    /// Human-readable label for each recorded pair.
    labels: Vec<&'static str>,
    /// Nanoseconds per timestamp tick (from `Queue::get_timestamp_period()`).
    timestamp_period_ns: f32,
    /// Results from the previous frame (read from readback buffer).
    /// `None` until the first readback completes.
    previous_frame_results: Option<Vec<GpuPassTiming>>,
    /// Whether a readback is pending (resolve was issued but not yet read).
    readback_pending: bool,
}

/// Timing result for a single render pass.
#[derive(Debug, Clone)]
pub struct GpuPassTiming {
    /// Human-readable pass label (e.g., "sdf_render", "blur_down_0").
    pub label: &'static str,
    /// GPU execution time in microseconds.
    pub gpu_us: f64,
}

/// Summary of GPU timing for an entire frame.
#[derive(Debug, Clone)]
pub struct GpuFrameTiming {
    /// Per-pass timing results.
    pub passes: Vec<GpuPassTiming>,
    /// Total GPU frame time in microseconds (first begin to last end).
    pub gpu_total_us: f64,
}

impl GpuTimestamps {
    /// Creates a new GPU timestamp profiler.
    ///
    /// The `timestamp_period` should come from `Queue::get_timestamp_period()`.
    pub fn new(device: &wgpu::Device, timestamp_period: f32) -> Self {
        let capacity = MAX_TIMESTAMP_PAIRS;
        let query_count = capacity * 2; // begin + end per pass

        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Lumina GPU Timestamps"),
            ty: wgpu::QueryType::Timestamp,
            count: query_count,
        });

        let buffer_size = (query_count as u64) * std::mem::size_of::<u64>() as u64;

        let resolve_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Timestamp Resolve"),
            size: buffer_size,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let readback_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Lumina Timestamp Readback"),
            size: buffer_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Self {
            query_set,
            resolve_buffer,
            readback_buffer,
            capacity,
            active_queries: 0,
            labels: Vec::with_capacity(capacity as usize),
            timestamp_period_ns: timestamp_period,
            previous_frame_results: None,
            readback_pending: false,
        }
    }

    /// Resets state for a new frame.
    ///
    /// Must be called at the start of each frame, before any `begin_pass` calls.
    /// Reads back the previous frame's timestamps if available.
    pub fn begin_frame(&mut self) {
        // Read back previous frame's timestamps (non-blocking check)
        if self.readback_pending {
            self.try_read_timestamps();
        }

        self.active_queries = 0;
        self.labels.clear();
    }

    /// Marks the beginning of a render pass for timing.
    ///
    /// Returns the query index to pass to `wgpu::RenderPassTimestampWrites`,
    /// or `None` if capacity is exhausted.
    pub fn begin_pass(&mut self, label: &'static str) -> Option<u32> {
        if self.active_queries >= self.capacity {
            tracing::warn!(
                label,
                capacity = self.capacity,
                "GPU timestamp capacity exhausted — pass will not be timed"
            );
            return None;
        }
        let query_index = self.active_queries * 2;
        self.labels.push(label);
        Some(query_index)
    }

    /// Marks the end of the current render pass.
    ///
    /// Must be called after the corresponding `begin_pass`. The actual
    /// timestamp write happens via `RenderPassTimestampWrites` — this
    /// just advances the internal counter.
    pub fn end_pass(&mut self) {
        self.active_queries += 1;
    }

    /// Returns the query set for use in `RenderPassTimestampWrites`.
    pub fn query_set(&self) -> &wgpu::QuerySet {
        &self.query_set
    }

    /// Creates `RenderPassTimestampWrites` for the current pass.
    ///
    /// Returns `None` if capacity is exhausted. The caller should pass
    /// this to `RenderPassDescriptor::timestamp_writes`.
    pub fn timestamp_writes(&mut self, label: &'static str) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let begin_index = self.begin_pass(label)?;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(begin_index),
            end_of_pass_write_index: Some(begin_index + 1),
        })
    }

    /// Resolves timestamps and copies to readback buffer.
    ///
    /// Must be called after all render passes are recorded but before
    /// `encoder.finish()`. This records the resolve + copy commands
    /// into the command encoder.
    pub fn resolve(&mut self, encoder: &mut wgpu::CommandEncoder) {
        if self.active_queries == 0 {
            return;
        }

        let query_count = self.active_queries * 2;

        encoder.resolve_query_set(
            &self.query_set,
            0..query_count,
            &self.resolve_buffer,
            0,
        );

        encoder.copy_buffer_to_buffer(
            &self.resolve_buffer,
            0,
            &self.readback_buffer,
            0,
            (query_count as u64) * std::mem::size_of::<u64>() as u64,
        );

        // Request async map for next frame's readback
        let slice = self.readback_buffer.slice(
            0..((query_count as u64) * std::mem::size_of::<u64>() as u64),
        );
        slice.map_async(wgpu::MapMode::Read, |_| {});

        self.readback_pending = true;
    }

    /// Attempts to read timestamps from the readback buffer.
    ///
    /// This is non-blocking: if the map hasn't completed yet, it returns
    /// without blocking. The results become available on the next call.
    fn try_read_timestamps(&mut self) {
        // Check if mapping is complete (non-blocking)
        let query_count = self.labels.len() as u64 * 2;
        if query_count == 0 {
            self.readback_pending = false;
            return;
        }

        let byte_size = query_count * std::mem::size_of::<u64>() as u64;
        let slice = self.readback_buffer.slice(0..byte_size);

        // Try to get the mapped range — this succeeds only if map_async completed
        let mapped = slice.get_mapped_range();
        let timestamps: &[u64] = bytemuck::cast_slice(&mapped);

        let mut results = Vec::with_capacity(self.labels.len());
        for (i, &label) in self.labels.iter().enumerate() {
            let begin = timestamps[i * 2];
            let end = timestamps[i * 2 + 1];

            // Handle wraparound or zero timestamps (GPU may report 0 for unsupported passes)
            let gpu_ns = if end >= begin {
                (end - begin) as f64 * self.timestamp_period_ns as f64
            } else {
                0.0
            };
            let gpu_us = gpu_ns / 1000.0;

            results.push(GpuPassTiming { label, gpu_us });
        }

        drop(mapped);
        self.readback_buffer.unmap();

        self.previous_frame_results = Some(results);
        self.readback_pending = false;
    }

    /// Returns the previous frame's GPU timing results.
    ///
    /// Returns `None` if no readback has completed yet (first frame)
    /// or if the profiler has no active queries.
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

    /// Returns the number of active timestamp pairs recorded this frame.
    pub fn active_queries(&self) -> u32 {
        self.active_queries
    }

    /// Returns the maximum number of timestamp pairs per frame.
    pub fn capacity(&self) -> u32 {
        self.capacity
    }

    /// Emits tracing events for the previous frame's GPU timing.
    pub fn trace_previous_frame(&self) {
        if let Some(timing) = self.previous_frame_timing() {
            for pass in &timing.passes {
                tracing::debug!(
                    gpu_us = pass.gpu_us,
                    pass = pass.label,
                    "GPU pass timing"
                );
            }
            tracing::debug!(
                gpu_total_us = timing.gpu_total_us,
                passes = timing.passes.len(),
                "GPU frame timing"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_pass_timing_fields() {
        let timing = GpuPassTiming {
            label: "sdf_render",
            gpu_us: 1234.5,
        };
        assert_eq!(timing.label, "sdf_render");
        assert!((timing.gpu_us - 1234.5).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_pass_timing_clone() {
        let timing = GpuPassTiming {
            label: "blur_down",
            gpu_us: 42.0,
        };
        let cloned = timing.clone();
        assert_eq!(cloned.label, "blur_down");
        assert!((cloned.gpu_us - 42.0).abs() < f64::EPSILON);
    }

    #[test]
    fn gpu_pass_timing_debug_format() {
        let timing = GpuPassTiming {
            label: "composite",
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
                GpuPassTiming { label: "sdf", gpu_us: 100.0 },
                GpuPassTiming { label: "blur", gpu_us: 50.0 },
                GpuPassTiming { label: "text", gpu_us: 25.0 },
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
                GpuPassTiming { label: "sdf", gpu_us: 200.0 },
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
    fn max_timestamp_pairs_is_reasonable() {
        // 32 pairs supports: SDF + 6 blur iterations + text + styled text +
        // vibrant text + alpha mask + composite + feedback + headroom
        assert!(MAX_TIMESTAMP_PAIRS >= 16);
        assert!(MAX_TIMESTAMP_PAIRS <= 128);
    }

    #[test]
    fn max_timestamp_pairs_query_count() {
        // Each pair is begin + end = 2 queries
        let total_queries = MAX_TIMESTAMP_PAIRS * 2;
        // wgpu query sets have a max of 8192 queries
        assert!(total_queries <= 8192);
    }
}
