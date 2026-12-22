//! GPU timestamp profiling backed directly by [`wgpu::QuerySet`] when the
//! `gpu-profiler` feature is enabled, and a zero-sized no-op stub otherwise.
//!
//! # Lifecycle
//!
//! ```text
//! begin_frame(device, queue)   — resolve prior frame, poll, read back completed slots
//! with_timestamped_pass        — attach RenderPassTimestampWrites to each pass
//! queue.submit(encoder)        — render commands
//! after_submit()               — mark active slot as needing deferred resolve
//! ```
//!
//! Resolve is deferred to the next frame's `begin_frame` on a separate command
//! encoder. By then, the GPU has finished the previous frame's render work
//! (`wgpu` guarantees sequential command buffer execution across submits), so
//! all end-of-pass timestamps are written before `resolve_query_set` reads the
//! query set. This avoids the stale timestamps that Metal's tiled deferred
//! renderer produces when resolve runs in the same or immediately-following
//! command buffer (see gpuweb#2046, MoltenVK#1585, MoltenVK#2378).
//!
//! # Graceful Degradation
//!
//! When [`wgpu::Features::TIMESTAMP_QUERY`] is unavailable (some mobile GPUs,
//! older WebGPU) or the `gpu-profiler` feature is disabled, the compositor
//! keeps `gpu_timestamps` as `None` and [`with_timestamped_pass`] runs passes
//! directly with `timestamp_writes: None`.

#[cfg(feature = "gpu-profiler")]
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU8, Ordering},
};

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

/// Errors returned when constructing [`GpuTimestamps`].
#[cfg(feature = "gpu-profiler")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GpuTimestampsError {
    /// The device was not created with [`wgpu::Features::TIMESTAMP_QUERY`].
    #[error("device does not enable wgpu::Features::TIMESTAMP_QUERY")]
    UnsupportedFeature,
    /// The timestamp period reported by the queue was non-finite or non-positive.
    #[error("invalid GPU timestamp period (must be finite and > 0)")]
    InvalidTimestampPeriod,
    /// Allocating the timestamp resolve/readback buffers exceeded device limits.
    #[error("GPU timestamp buffer allocation failed: {0}")]
    BufferAllocation(String),
}

/// Maximum profiler frames whose timer queries may wait unresolved or mapping
/// at once.
///
/// Past this count the newest frame skips GPU timing without affecting
/// rendering; 4 covers double/triple-buffered presentation plus one in-flight
/// readback frame.
#[cfg(feature = "gpu-profiler")]
const MAX_PENDING_FRAMES: usize = 4;

/// Maximum timestamp query slots per pending frame (2 per render pass = 128
/// timed passes per frame). All [`MAX_PENDING_FRAMES`] slots share one
/// `wgpu::QuerySet` of `4 * 256 = 1024` queries (`<= QUERY_SET_MAX_QUERIES =
/// 4096`), keeping Apple Metal `MTLCounterSampleBuffer` usage to a single
/// hardware buffer per device.
#[cfg(feature = "gpu-profiler")]
const MAX_QUERIES_PER_FRAME: u32 = 256;

/// Atomic map-completion states for a slot's readback buffer.
#[cfg(feature = "gpu-profiler")]
const MAP_PENDING: u8 = 0;
#[cfg(feature = "gpu-profiler")]
const MAP_READY: u8 = 1;
#[cfg(feature = "gpu-profiler")]
const MAP_FAILED: u8 = 2;

/// Immutable per-slot readback buffer owned by one ring-buffer slot.
///
/// All slots share a single `QuerySet` and `resolve_buffer` on
/// [`GpuTimestamps`] (partitioned into disjoint `MAX_QUERIES_PER_FRAME`
/// ranges) so each device allocates only one Metal `MTLCounterSampleBuffer`.
#[cfg(feature = "gpu-profiler")]
struct FrameSlotResources {
    base_query: u32,
    readback_buffer: wgpu::Buffer,
}

#[cfg(feature = "gpu-profiler")]
enum SlotState {
    Idle,
    Recording,
    NeedsResolve,
    Mapping(Arc<AtomicU8>),
}

#[cfg(feature = "gpu-profiler")]
struct RecordedPass {
    label: String,
    begin_index: u32,
    end_index: u32,
}

#[cfg(feature = "gpu-profiler")]
struct SlotMeta {
    state: SlotState,
    next_query: u32,
    passes: Vec<RecordedPass>,
}

#[cfg(feature = "gpu-profiler")]
impl SlotMeta {
    fn new() -> Self {
        Self {
            state: SlotState::Idle,
            next_query: 0,
            passes: Vec::new(),
        }
    }

    fn reset_idle(&mut self) {
        self.state = SlotState::Idle;
        self.next_query = 0;
        self.passes.clear();
    }
}

#[cfg(feature = "gpu-profiler")]
struct RecordingState {
    active_slot: Option<usize>,
    /// Round-robin cursor so slots cycle evenly rather than always picking 0.
    next_slot_cursor: usize,
    slots: Vec<SlotMeta>,
}

/// GPU timestamp profiler backed directly by a single shared [`wgpu::QuerySet`]
/// partitioned into a ring of per-frame slots.
///
/// Records per-render-pass begin/end timestamps via
/// [`wgpu::RenderPassTimestampWrites`], resolves on the subsequent frame's
/// encoder, and reads back asynchronously into [`GpuFrameTiming`].
#[cfg(feature = "gpu-profiler")]
pub struct GpuTimestamps {
    query_set: wgpu::QuerySet,
    resolve_buffer: wgpu::Buffer,
    slots: Box<[FrameSlotResources]>,
    state: Mutex<RecordingState>,
    timestamp_period_ns: f32,
    /// Results from the most recently completed frame.
    /// `None` until the first readback finishes.
    previous_frame_timing: Option<GpuFrameTiming>,
}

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
    /// `timestamp_period` should come from [`wgpu::Queue::get_timestamp_period`].
    /// Returns [`GpuTimestampsError::UnsupportedFeature`] if the device does
    /// not enable [`wgpu::Features::TIMESTAMP_QUERY`].
    pub fn new(device: &wgpu::Device, timestamp_period: f32) -> Result<Self, GpuTimestampsError> {
        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
            return Err(GpuTimestampsError::UnsupportedFeature);
        }
        if !timestamp_period.is_finite() || timestamp_period <= 0.0 {
            return Err(GpuTimestampsError::InvalidTimestampPeriod);
        }

        let total_queries = MAX_QUERIES_PER_FRAME * (MAX_PENDING_FRAMES as u32);
        let slot_buffer_size = u64::from(MAX_QUERIES_PER_FRAME) * u64::from(wgpu::QUERY_SIZE);
        let total_resolve_bytes = u64::from(total_queries) * u64::from(wgpu::QUERY_SIZE);

        let query_set = device.create_query_set(&wgpu::QuerySetDescriptor {
            label: Some("Lumina Timestamp QuerySet"),
            ty: wgpu::QueryType::Timestamp,
            count: total_queries,
        });
        let resolve_buffer = crate::backend::allocate::buffer(
            device,
            &wgpu::BufferDescriptor {
                label: Some("Lumina Timestamp Resolve"),
                size: total_resolve_bytes,
                usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            },
        )
        .map_err(|e| GpuTimestampsError::BufferAllocation(e.to_string()))?;

        let mut slots = Vec::with_capacity(MAX_PENDING_FRAMES);
        let mut metas = Vec::with_capacity(MAX_PENDING_FRAMES);

        for slot_idx in 0..MAX_PENDING_FRAMES {
            let readback_buffer = crate::backend::allocate::buffer(
                device,
                &wgpu::BufferDescriptor {
                    label: Some(&format!("Lumina Timestamp Readback {slot_idx}")),
                    size: slot_buffer_size,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                },
            )
            .map_err(|e| GpuTimestampsError::BufferAllocation(e.to_string()))?;
            slots.push(FrameSlotResources {
                base_query: (slot_idx as u32) * MAX_QUERIES_PER_FRAME,
                readback_buffer,
            });
            metas.push(SlotMeta::new());
        }

        Ok(Self {
            query_set,
            resolve_buffer,
            slots: slots.into_boxed_slice(),
            state: Mutex::new(RecordingState {
                active_slot: None,
                next_slot_cursor: 0,
                slots: metas,
            }),
            timestamp_period_ns: timestamp_period,
            previous_frame_timing: None,
        })
    }

    /// Begins a new profiling frame.
    ///
    /// Call at the start of each frame, **before** recording any render passes.
    /// Any previously submitted frame waiting for resolve is resolved on a
    /// separate command encoder and mapped for async readback; completed
    /// readbacks update [`previous_frame_timing`](Self::previous_frame_timing);
    /// and a free slot is claimed for the upcoming frame.
    pub fn begin_frame(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };

        // If a previous Recording slot was abandoned without `after_submit`,
        // recycle it so it never leaks.
        if let Some(abandoned) = state.active_slot.take()
            && let Some(meta) = state.slots.get_mut(abandoned)
            && matches!(meta.state, SlotState::Recording)
        {
            meta.reset_idle();
        }

        // 1. Resolve any NeedsResolve slots on a separate command encoder so
        //    previous frame's render passes have completed on tiled GPUs.
        let mut resolve_indices: Vec<(usize, u32)> = Vec::new();
        for (idx, meta) in state.slots.iter().enumerate() {
            if matches!(meta.state, SlotState::NeedsResolve) && meta.next_query > 0 {
                resolve_indices.push((idx, meta.next_query));
            }
        }
        if !resolve_indices.is_empty() {
            let mut resolve_encoder =
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("GPU Timestamp Resolve"),
                });
            for &(idx, query_count) in &resolve_indices {
                if let Some(res) = self.slots.get(idx) {
                    let start = res.base_query;
                    let end = start + query_count;
                    let resolve_offset = u64::from(start) * u64::from(wgpu::QUERY_SIZE);
                    let copy_bytes = u64::from(query_count) * u64::from(wgpu::QUERY_SIZE);
                    resolve_encoder.resolve_query_set(
                        &self.query_set,
                        start..end,
                        &self.resolve_buffer,
                        resolve_offset,
                    );
                    resolve_encoder.copy_buffer_to_buffer(
                        &self.resolve_buffer,
                        resolve_offset,
                        &res.readback_buffer,
                        0,
                        copy_bytes,
                    );
                }
            }
            queue.submit(std::iter::once(resolve_encoder.finish()));

            for &(idx, query_count) in &resolve_indices {
                if let (Some(res), Some(meta)) = (self.slots.get(idx), state.slots.get_mut(idx)) {
                    let copy_bytes = u64::from(query_count) * u64::from(wgpu::QUERY_SIZE);
                    let flag = Arc::new(AtomicU8::new(MAP_PENDING));
                    let flag_cb = Arc::clone(&flag);
                    res.readback_buffer.slice(0..copy_bytes).map_async(
                        wgpu::MapMode::Read,
                        move |result| {
                            let status = if result.is_ok() {
                                MAP_READY
                            } else {
                                MAP_FAILED
                            };
                            flag_cb.store(status, Ordering::Release);
                        },
                    );
                    meta.state = SlotState::Mapping(flag);
                }
            }
        }

        // 2. Non-blocking poll and harvest any completed readbacks.
        let _ = device.poll(wgpu::PollType::Poll);
        for idx in 0..state.slots.len() {
            let status = match state.slots.get(idx).map(|m| &m.state) {
                Some(SlotState::Mapping(flag)) => flag.load(Ordering::Acquire),
                _ => continue,
            };
            match status {
                MAP_READY => {
                    if let (Some(res), Some(meta)) = (self.slots.get(idx), state.slots.get_mut(idx))
                    {
                        let copy_bytes = u64::from(meta.next_query) * u64::from(wgpu::QUERY_SIZE);
                        let timing = match res
                            .readback_buffer
                            .slice(0..copy_bytes)
                            .get_mapped_range()
                        {
                            Ok(view) => {
                                let ticks = decode_ticks_le(&view);
                                build_frame_timing(&meta.passes, &ticks, self.timestamp_period_ns)
                            }
                            Err(err) => {
                                tracing::warn!(slot = idx, %err, "GPU timestamp range map failed");
                                None
                            }
                        };
                        res.readback_buffer.unmap();
                        if let Some(timing) = timing {
                            self.previous_frame_timing = Some(timing);
                        }
                        meta.reset_idle();
                    }
                }
                MAP_FAILED => {
                    tracing::warn!(slot = idx, "GPU timestamp readback map failed");
                    if let Some(meta) = state.slots.get_mut(idx) {
                        meta.reset_idle();
                    }
                }
                _ => {}
            }
        }

        // 3. Claim an Idle slot for the upcoming frame (round-robin).
        let slot_count = state.slots.len();
        let start = state.next_slot_cursor;
        for offset in 0..slot_count {
            let idx = (start + offset) % slot_count;
            if let Some(meta) = state.slots.get_mut(idx)
                && matches!(meta.state, SlotState::Idle)
            {
                meta.reset_idle();
                meta.state = SlotState::Recording;
                state.active_slot = Some(idx);
                state.next_slot_cursor = (idx + 1) % slot_count;
                break;
            }
        }
    }

    /// Allocates a begin/end timestamp pair for one render pass in the active
    /// frame slot. Returns `None` when no slot is active or the frame reached
    /// [`MAX_QUERIES_PER_FRAME`].
    pub(crate) fn allocate_pass_writes(
        &self,
        label: &str,
    ) -> Option<wgpu::RenderPassTimestampWrites<'_>> {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let slot_idx = state.active_slot?;
        let meta = state.slots.get_mut(slot_idx)?;
        if !matches!(meta.state, SlotState::Recording) {
            return None;
        }
        let begin_index = meta.next_query;
        let end_index = begin_index.checked_add(1)?;
        if end_index >= MAX_QUERIES_PER_FRAME {
            return None;
        }
        meta.next_query = end_index + 1;
        meta.passes.push(RecordedPass {
            label: label.to_owned(),
            begin_index,
            end_index,
        });
        drop(state);

        let base = self.slots.get(slot_idx)?.base_query;
        Some(wgpu::RenderPassTimestampWrites {
            query_set: &self.query_set,
            beginning_of_pass_write_index: Some(base + begin_index),
            end_of_pass_write_index: Some(base + end_index),
        })
    }

    /// Marks the current frame as submitted.
    ///
    /// Call **after** `queue.submit()`. The resolve will run on the next
    /// frame's [`begin_frame`](Self::begin_frame).
    pub fn after_submit(&mut self) {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some(slot_idx) = state.active_slot.take()
            && let Some(meta) = state.slots.get_mut(slot_idx)
        {
            if meta.next_query > 0 {
                meta.state = SlotState::NeedsResolve;
            } else {
                meta.reset_idle();
            }
        }
    }

    /// Returns the previous frame's GPU timing results.
    ///
    /// Returns `None` if no readback has completed yet (first few frames)
    /// or if the profiler recorded no valid passes.
    pub fn previous_frame_timing(&self) -> Option<GpuFrameTiming> {
        let timing = self.previous_frame_timing.as_ref()?;
        if timing.passes.is_empty() {
            return None;
        }
        Some(timing.clone())
    }
}

/// Decodes raw little-endian `u64` GPU timestamp ticks from a mapped readback
/// slice.
#[cfg(feature = "gpu-profiler")]
fn decode_ticks_le(bytes: &[u8]) -> Vec<u64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&arr| u64::from_le_bytes(arr))
        .collect()
}

/// Converts resolved pass timestamp ticks into a [`GpuFrameTiming`],
/// discarding passes with stale or inverted timestamps (`end <= start`).
#[cfg(feature = "gpu-profiler")]
fn build_frame_timing(
    recorded: &[RecordedPass],
    ticks: &[u64],
    timestamp_period_ns: f32,
) -> Option<GpuFrameTiming> {
    let period_s = f64::from(timestamp_period_ns) * 1e-9;
    let mut passes = Vec::with_capacity(recorded.len());
    let mut intervals = Vec::with_capacity(recorded.len());

    for pass in recorded {
        let Some(&start_tick) = ticks.get(pass.begin_index as usize) else {
            continue;
        };
        let Some(&end_tick) = ticks.get(pass.end_index as usize) else {
            continue;
        };
        // Defensive: discard passes with stale, zero, or inverted end
        // timestamps. The deferred resolve encoder prevents this in practice,
        // but the guard remains as a safety net.
        if end_tick <= start_tick {
            continue;
        }
        let start_s = (start_tick as f64) * period_s;
        let end_s = (end_tick as f64) * period_s;
        let duration_us = ((end_tick - start_tick) as f64) * f64::from(timestamp_period_ns) * 1e-3;
        passes.push(GpuPassTiming {
            label: pass.label.clone(),
            gpu_us: duration_us,
        });
        intervals.push((start_s, end_s));
    }

    if passes.is_empty() {
        return None;
    }

    let gpu_total_us = merged_interval_duration_us(&intervals);
    let origin_s = intervals
        .iter()
        .map(|&(s, _)| s)
        .fold(f64::INFINITY, f64::min);
    tracing::trace!(
        period_ns = timestamp_period_ns,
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

    Some(GpuFrameTiming {
        passes,
        gpu_total_us,
    })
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
        let active_slot = self.state.lock().ok().and_then(|s| s.active_slot);
        f.debug_struct("GpuTimestamps")
            .field("timestamp_period_ns", &self.timestamp_period_ns)
            .field("slot_count", &self.slots.len())
            .field("active_slot", &active_slot)
            .field("has_results", &self.previous_frame_timing.is_some())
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
    let timestamp_writes = ts.and_then(|ts| ts.allocate_pass_writes(label));
    f(encoder, timestamp_writes)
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
    fn decode_ticks_le_reads_u64_pairs() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1000_u64.to_le_bytes());
        bytes.extend_from_slice(&2500_u64.to_le_bytes());
        assert_eq!(decode_ticks_le(&bytes), vec![1000, 2500]);
    }

    #[test]
    fn build_frame_timing_flat_and_disjoint() {
        // 1 tick = 100 ns -> 10_000 ticks = 1 ms = 1000 us.
        let recorded = vec![
            RecordedPass {
                label: "sdf".into(),
                begin_index: 0,
                end_index: 1,
            },
            RecordedPass {
                label: "text".into(),
                begin_index: 2,
                end_index: 3,
            },
        ];
        let ticks = [10_000, 20_000, 20_000, 25_000];
        let timing = build_frame_timing(&recorded, &ticks, 100.0).expect("valid timing");
        assert_eq!(timing.passes.len(), 2);
        assert_eq!(timing.passes[0].label, "sdf");
        assert!((timing.passes[0].gpu_us - 1000.0).abs() < 0.01);
        assert_eq!(timing.passes[1].label, "text");
        assert!((timing.passes[1].gpu_us - 500.0).abs() < 0.01);
        assert!((timing.gpu_total_us - 1500.0).abs() < 0.01);
    }

    #[test]
    fn build_frame_timing_merges_overlapping_intervals() {
        // 1 tick = 1000 ns (1 us). Overlapping passes: [0..5000] and [1000..3000] -> union 5000 us.
        let recorded = vec![
            RecordedPass {
                label: "outer".into(),
                begin_index: 0,
                end_index: 1,
            },
            RecordedPass {
                label: "inner".into(),
                begin_index: 2,
                end_index: 3,
            },
        ];
        let ticks = [100, 5_100, 1_100, 3_100];
        let timing = build_frame_timing(&recorded, &ticks, 1_000.0).expect("valid timing");
        assert_eq!(timing.passes.len(), 2);
        assert!((timing.gpu_total_us - 5000.0).abs() < 0.01);
    }

    #[test]
    fn build_frame_timing_skips_stale_and_out_of_bounds_timestamps() {
        let recorded = vec![
            RecordedPass {
                label: "valid".into(),
                begin_index: 0,
                end_index: 1,
            },
            RecordedPass {
                label: "stale_zero_end".into(),
                begin_index: 2,
                end_index: 3,
            },
            RecordedPass {
                label: "stale_earlier_end".into(),
                begin_index: 4,
                end_index: 5,
            },
            RecordedPass {
                label: "out_of_bounds".into(),
                begin_index: 10,
                end_index: 11,
            },
        ];
        let ticks = [1_000, 2_000, 3_000, 0, 5_000, 1_000];
        let timing = build_frame_timing(&recorded, &ticks, 1_000.0).expect("valid timing");
        assert_eq!(timing.passes.len(), 1);
        assert_eq!(timing.passes[0].label, "valid");
        assert!((timing.passes[0].gpu_us - 1_000.0).abs() < 0.01);
    }

    #[test]
    fn build_frame_timing_returns_none_when_no_valid_passes() {
        assert!(build_frame_timing(&[], &[], 1.0).is_none());
        let stale = vec![RecordedPass {
            label: "stale".into(),
            begin_index: 0,
            end_index: 1,
        }];
        assert!(build_frame_timing(&stale, &[500, 500], 1.0).is_none());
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
    fn max_pending_frames_and_queries_per_frame_stay_within_wgpu_limits() {
        // Covers double/triple-buffered presentation plus one readback frame.
        const {
            assert!(MAX_PENDING_FRAMES >= 2 && MAX_PENDING_FRAMES <= 4);
            // Even query count (2 per pass) and total ring fits in one shared QuerySet.
            assert!(MAX_QUERIES_PER_FRAME.is_multiple_of(2));
            assert!(MAX_QUERIES_PER_FRAME >= 64);
            assert!(
                MAX_QUERIES_PER_FRAME * (MAX_PENDING_FRAMES as u32) <= wgpu::QUERY_SET_MAX_QUERIES
            );
        }
    }
}
