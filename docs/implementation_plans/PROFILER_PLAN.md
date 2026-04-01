# Performance Profiler Implementation Plan

## Overview

A two-stage performance profiler for Lumina applications, following the same pattern as the inspector: a base data-collection layer in lumina (Stage 1) and a rich UI in lumina-ui (Stage 2).

## Existing Infrastructure

These components already exist and will be aggregated by the profiler:

| Component | Location | Data |
|-----------|----------|------|
| GPU pass timing | `compositor/gpu_timestamps.rs` | Per-pass nanosecond GPU timing via `TIMESTAMP_QUERY` |
| Frame capture | `compositor/frame_capture.rs` | Phases, draw calls, instances, render targets |
| Buffer diagnostics | `compositor/diagnostics.rs` | Quad/text upload tracing |
| Delta upload stats | `compositor/state.rs` | Partial buffer upload bandwidth savings |
| Text cache stats | `text/instance_cache.rs` | Hit/miss/entry counts |
| Debug overlay | `compositor/debug_overlay.rs` | Shader-based visualization modes |
| Damage tracking | `engine/damage.rs` | Region tracking and merge thresholds |

## Stage 1: lumina (`profiler` feature)

Data collection, storage, and public API. No UI — just structured profiling data that any consumer can read.

### Phase 1: CPU Span Instrumentation

**New file:** `src/compositor/profiler/cpu_spans.rs`

A lightweight, feature-gated CPU timing system:

- `CpuSpan` — a single named timing measurement (label + duration in microseconds)
- `SpanCollector` — thread-local accumulator for the current frame's spans
- `profile_scope!(label)` macro — RAII guard that records start time on creation, computes duration on drop. Compiles to nothing without the `profiler` feature.

Design constraints:
- No heap allocation per span (use a fixed-capacity `ArrayVec` or small pre-allocated `Vec`)
- No nesting tracking in Stage 1 — flat list of named durations. Nesting can be added later if needed.
- Thread-local storage so spans from the render thread don't contend with anything.

### Phase 2: FrameProfile

**New file:** `src/compositor/profiler/frame_profile.rs`

Unified per-frame snapshot aggregating all profiling data:

```rust
pub struct FrameProfile {
    pub frame_number: u64,
    pub timestamp: web_time::Instant,
    pub wall_time_us: f64,           // total frame wall clock
    pub cpu_phases: Vec<CpuSpan>,    // from SpanCollector
    pub gpu_timing: Option<GpuFrameTiming>,
    pub quad_count: u32,
    pub text_region_count: u32,
    pub draw_call_count: u32,
    pub render_target_count: u32,
    pub delta_upload: DeltaUploadStats,
    pub text_cache: TextInstanceCacheStats,
    pub damage_region_count: u32,
    pub damage_area_fraction: f32,   // fraction of viewport damaged
}
```

### Phase 3: ProfileHistory

**New file:** `src/compositor/profiler/history.rs`

Ring buffer of `FrameProfile` with rolling statistics:

- Fixed capacity (default 300 frames = 5s at 60fps)
- `ProfileSummary` computed on demand: min/max/avg/p95 for frame time, GPU time, and each CPU phase
- FPS computed from wall times
- Budget analysis: how much of the target frame time (16.6ms at 60Hz, 8.3ms at 120Hz) is consumed

### Phase 4: Profiler

**New file:** `src/compositor/profiler/mod.rs`

Owns everything, exposed on Compositor:

```rust
pub struct Profiler {
    history: ProfileHistory,
    span_collector: SpanCollector,
    frame_start: web_time::Instant,
}

impl Profiler {
    pub fn begin_frame(&mut self);
    pub fn end_frame(&mut self, capture: &FrameCapture, ...stats);
    pub fn current_frame(&self) -> Option<&FrameProfile>;
    pub fn summary(&self) -> ProfileSummary;
    pub fn history(&self) -> &ProfileHistory;
    pub fn budget_remaining_us(&self, target_fps: f32) -> f64;
}
```

**Compositor integration:**
```rust
// New public API
compositor.profiler() -> Option<&Profiler>
```

### Phase 5: Instrument the Frame Loop

Add `profile_scope!` calls to the compositor's render path:

- `"layout"` — Taffy computation
- `"style"` — spring interpolation, style resolution
- `"scene_diff"` — comparing old vs new render data
- `"buffer_upload"` — CPU-to-GPU data transfer
- `"command_encode"` — render pass recording
- `"present"` — swap chain presentation

### Phase 6: Wire Up Existing Stats

Pull all existing metrics into `FrameProfile` at `end_frame()`:
- `DeltaUploadStats` from compositor state
- `TextInstanceCacheStats` from text instance cache
- Damage region count/area from `DamageTracker`
- GPU timing from `GpuTimestamps`
- Frame capture data (quad count, text regions, draw calls, render targets)

### Feature Gate

```toml
[features]
profiler = ["gpu-profiling"]  # profiler implies GPU profiling
```

The `profiler` feature:
- Enables all data collection
- Allocates the `Profiler` struct and history ring buffer
- Activates `profile_scope!` macro instrumentation
- Without it: `compositor.profiler()` returns `None`, macros compile to nothing

## Stage 2: lumina-ui (future)

Rich visualization layer, built entirely on the Stage 1 API. Not implemented in this PR.

### Planned Components

- **`ProfilerPanel`** widget — the main profiler view
- **Frame timeline** — bar chart of frame times with color-coded budget status (green/yellow/red)
- **CPU breakdown** — horizontal bars for each phase with labels and times
- **GPU breakdown** — stacked bars for each render pass
- **Resource gauges** — text cache hit rate, atlas occupancy, damage fraction, delta upload savings
- **Frame scrubber** — click any bar in the timeline to inspect that frame's details
- **Overlay mode** — translucent in-app overlay, toggled via keyboard shortcut
- **Inspector integration** — profiler tab in the existing inspector panel
