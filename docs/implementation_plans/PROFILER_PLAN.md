# Performance Profiler Implementation Plan

## Overview

A two-stage performance profiler for Lumina applications, following the same pattern as the inspector: a base data-collection layer in lumina (Stage 1) and a rich UI in lumina-ui (Stage 2).

## Existing Infrastructure

These components already exist and are aggregated by the profiler:

| Component | Location | Data |
|-----------|----------|------|
| GPU pass timing | `compositor/gpu_timestamps.rs` | Per-pass nanosecond GPU timing via `TIMESTAMP_QUERY` |
| Frame capture | `compositor/frame_capture.rs` | Phases, draw calls, instances, render targets |
| Buffer diagnostics | `compositor/diagnostics.rs` | Quad/text upload tracing |
| Delta upload stats | `compositor/state.rs` | Partial buffer upload bandwidth savings |
| Text cache stats | `text/instance_cache.rs` | Hit/miss/entry counts |
| Debug overlay | `compositor/debug_overlay.rs` | Shader-based visualization modes |
| Damage tracking | `engine/damage.rs` | Region tracking and merge thresholds |

## Stage 1: lumina (`profiler` feature) — COMPLETE

Data collection, storage, and public API. No UI — structured profiling data that any consumer can read.

### Files Added

| File | Purpose |
|------|---------|
| `src/compositor/profiler/mod.rs` | `Profiler` struct: owns history + span collector, `begin_frame`/`end_frame` lifecycle, `FrameSnapshot` aggregation type |
| `src/compositor/profiler/cpu_spans.rs` | `CpuSpan`, `SpanCollector`, `SpanGuard` (RAII timing via `RefCell`), `profile_scope!` macro |
| `src/compositor/profiler/frame_profile.rs` | `FrameProfile`: unified per-frame snapshot with CPU phases, GPU timing, render workload, delta upload, damage |
| `src/compositor/profiler/history.rs` | `ProfileHistory` ring buffer (default 300 frames), `ProfileSummary` with `RollingStat` (min/max/avg/p95) |

### Design Decisions

**RefCell over raw pointers.** The `SpanGuard` needs to record into the `SpanCollector` on drop, but can't hold `&mut` to the profiler while other code runs. Rather than using `unsafe` raw pointers, the `SpanCollector` is wrapped in `RefCell` for safe interior mutability. The `RefCell` borrow is momentary (only during `Drop::drop`), so contention is impossible in practice.

**Explicit timing inside compositor methods.** The `profile_scope!` macro creates an `RAII` guard that borrows `&self.profiler`, which conflicts with `&mut self` methods on the compositor. For internal phase timing, `Profiler::record_phase(label, duration)` accepts an explicit `Duration` instead, avoiding the borrow conflict.

**RenderStats on Compositor.** Rather than deeply instrumenting every render path, a lightweight `RenderStats` struct is updated at the entry of each render method. The profiler reads it at `end_frame()` to populate the `FrameProfile`. This avoids coupling the profiler to render internals.

**Always-on profiler struct.** The `Profiler` struct is always present when the feature is enabled — no `Option<Profiler>`. The public API is `compositor.profiler()` returning `&Profiler`, not `Option<&Profiler>`. This simplifies downstream code.

### Instrumented Phases

| Phase | Location | What It Measures |
|-------|----------|-----------------|
| `prepare` | `Frame::present()` | Quad sorting, occlusion culling, RTT rendering, encoder creation |
| `render` | `Frame::present()` | Compositor render call (all GPU pass recording) |
| `submit` | `Frame::present()` | Encoder finish, queue.submit, surface present |
| `convert_quads` | `render_with_auto_backdrop()` | Quad-to-QuadInstance conversion with material registration |

The same phases are instrumented in `Headless::render_at_time()` (minus `prepare`).

### Feature Gate

```toml
[features]
profiler = ["gpu-profiling"]  # profiler implies GPU profiling
```

- `profiler` enables: `Profiler` struct, `RenderStats`, `profile_scope!` macro, frame loop instrumentation
- Without it: profiler types still exist (for downstream compilation), but no data collection or allocation
- Included in the `full` convenience profile

### Public API

```rust
// On Compositor
compositor.profiler() -> &Profiler         // requires `profiler` feature
compositor.profiler_mut() -> &mut Profiler  // requires `profiler` feature
compositor.render_stats() -> RenderStats    // always available

// On Profiler
profiler.latest() -> Option<&FrameProfile>
profiler.summary() -> Option<ProfileSummary>
profiler.history() -> &ProfileHistory
profiler.budget_remaining_us(target_fps) -> Option<f64>
profiler.span_collector() -> &RefCell<SpanCollector>  // for profile_scope! macro

// On FrameProfile
profile.cpu_total_us() -> f64
profile.cpu_phase_us("layout") -> Option<f64>
profile.budget_remaining_us(60.0) -> f64
profile.gpu_total_us() -> Option<f64>  // requires gpu-profiling

// On ProfileSummary
summary.frame_time -> RollingStat  // min/max/avg/p95 in microseconds
summary.gpu_time -> RollingStat
summary.fps -> f64
summary.cpu_phases -> Vec<(&str, RollingStat)>
```

### Test Coverage

30 unit tests covering:
- `SpanCollector`: empty, record/drain, capacity limit, frame reset
- `SpanGuard`: duration recording, ordering, RefCell interaction
- `FrameProfile`: CPU total, phase lookup, budget calculation, GPU timing
- `ProfileHistory`: push/evict, ring buffer ordering, summary statistics, P95 calculation
- `Profiler`: lifecycle (begin/end frame), multi-frame, summary, budget, `FrameSnapshot::from_capture`

### Profiler Overlay (lumina layer) — COMPLETE

**New file:** `src/compositor/profiler/overlay.rs`

A minimal visual output for profiler data, usable without lumina-ui. Follows the same pattern as the debug overlay: lumina provides raw visualization, lumina-ui wraps it in a panel with better integration.

Compositor-level users (game engines, OS shells, embedded) need a way to see profiler data without a widget system. The overlay generates quads and optionally text from `&Profiler`, positioned at a caller-specified origin. The app renders them like any other content.

#### Components

- **Frame time bar chart** — one thin vertical bar per frame in the history, height proportional to frame time, color-coded: green (under 50% budget), yellow (50–100%), red (over budget). Target FPS is a parameter.
- **FPS + frame time text** — `"60 fps / 8.2ms"` rendered via the compositor's text API when the `text` feature is available. Falls back to bars-only without text.
- **CPU/GPU summary line** — `"CPU 4.1ms  GPU 1.2ms"` below the bar chart (text feature).
- **Budget line** — horizontal line across the bar chart at the target frame time (e.g., 16.6ms for 60fps).

#### API

```rust
/// Generates profiler overlay quads positioned at `origin`.
///
/// Returns quads for the frame time bar chart, budget line, and
/// background. The caller renders these with their existing render
/// call — no special pass needed.
pub fn overlay_quads(
    profiler: &Profiler,
    origin: [f32; 2],      // top-left corner in logical pixels
    target_fps: f32,        // for budget line and bar coloring
    z_index: f32,           // overlay z to render above app content
) -> Vec<QuadInstance>

/// Queues profiler overlay text (FPS, frame time, CPU/GPU summary).
///
/// Call before the render pass. Requires `text` feature.
#[cfg(feature = "text")]
pub fn overlay_text(
    profiler: &Profiler,
    compositor: &mut Compositor,
    origin: [f32; 2],
    target_fps: f32,
    z_index: f32,
)
```

#### Design Constraints

- No layout system, no widget tree — just quads and text at absolute positions
- Caller controls visibility (toggle on/off), placement, and z-index
- Fixed size (e.g., 300x80 logical pixels) — not resizable or draggable at this layer
- Bar chart shows the full history window (default 300 frames, 1px per bar = 300px wide)
- Colors use the profiler's own palette, not the app's theme

## Stage 2: lumina-ui (future)

Rich visualization layer, built entirely on the Stage 1 API and the profiler overlay.

### Planned Components

- **`ProfilerPanel`** widget — the main profiler view, wraps the overlay with layout and interaction
- **Frame timeline** — enhanced bar chart with hover tooltips and click-to-inspect
- **CPU breakdown** — horizontal bars for each phase with labels and times
- **GPU breakdown** — stacked bars for each render pass
- **Resource gauges** — text cache hit rate, atlas occupancy, damage fraction, delta upload savings
- **Frame scrubber** — click any bar in the timeline to inspect that frame's details
- **Overlay mode** — translucent in-app overlay, toggled via keyboard shortcut
- **Inspector integration** — profiler tab in the existing inspector panel

### Stage 1 Follow-Up (before Stage 2)

**Do now — needed for an accurate profiler panel:**

- **Replace `gpu_timestamps.rs` with `wgpu-profiler`** — The custom GPU timestamp implementation has two bugs: (1) `device.poll()` is never called after submit, so the readback mapping never completes, and (2) no render pass actually writes timestamps — every `begin_render_pass` has `timestamp_writes: None`. Rather than fix these by hand, replace with `wgpu-profiler` (0.27.0), the crate Bevy uses. **Zero transitive dependency cost** — its only deps (`wgpu`, `parking_lot`, `thiserror`, `profiling`) are all already in the tree.

  `wgpu-profiler` handles the entire readback lifecycle correctly: double-buffered readback pools, `map_async` after submit, non-blocking completion checks via atomic flags, Metal/Vulkan/WebGPU edge cases. It also handles render pass instrumentation via scope guards — no manual `timestamp_writes` wiring needed.

  Integration:

  1. Add `wgpu-profiler = { version = "0.27", default-features = false, optional = true }` gated on `gpu-profiling`
  2. Replace `GpuTimestamps` with a thin adapter that owns a `wgpu_profiler::GpuProfiler`
  3. In the render executor: replace manual `begin_pass`/`end_pass`/`write_timestamp` with `profiler.scope("label", &mut encoder, &device)` guards around the 5 key render passes (`sdf_render`, `text_render`, `styled_text`, `vibrant_text`, `rtt_quads`)
  4. Call `profiler.resolve_queries(&mut encoder)` before submit (same location as current `resolve()`)
  5. Call `profiler.end_frame()` after `queue.submit()` in `Frame::present()`
  6. In `begin_frame`: call `profiler.process_finished_frame()` — non-blocking, returns `Option<Vec<GpuTimerQueryResult>>`
  7. Map results into existing `GpuFrameTiming` / `GpuPassTiming` structs so the profiler overlay and `FrameProfile` are unchanged
  8. Delete `gpu_timestamps.rs`

  The render executor already has the encoder and device in scope, so the scope-guard pattern is a natural fit. The public API (`GpuFrameTiming`, `GpuPassTiming`, `FrameProfile::gpu_total_us()`) stays the same — only the internal plumbing changes.

- **Decouple `profiler` from `gpu-profiling`** — Change `profiler = []` so the overlay works with CPU-only data immediately. GPU timing becomes opt-in via `profiler = ["gpu-profiling"]` or the `full` feature. The overlay already handles `None` GPU timing gracefully.

- **Frame capture always-on** — Remove the `if self.frame_capture_callback.is_some()` guard so `FrameCaptureTracker` runs every frame. Store the result on the compositor. This gives the profiler accurate draw call counts, instance counts, and per-phase data instead of the current approximations in `RenderStats`. The tracker is cheap (a small Vec of `CapturePhase` structs). This is the highest-value change — it fixes data accuracy for everything the UI will display.

- **Text cache stats in FrameProfile** — Make `TextInstanceCacheStats` `pub`, re-export it, add to `FrameProfile` and `FrameSnapshot`. Tiny change, gives a useful "text cache: 94% hit" gauge in the UI.

**Deferred — not needed for a compelling profiler panel:**

- **Damage region stats** — Data exists on `DamageTracker` but lives on the `Engine`, not accessible from `Frame::present()`. Low value: if damage tracking is working, the number is always low; if it's always 100%, you'd notice the perf hit before checking the profiler. Wire it up later if someone asks.

- **Nested spans** — Flat phase list is what egui shows at the basic level. Puffin's flamechart is its advanced feature. Adding nesting means parent-child tracking in `SpanCollector` plus tree rendering in the UI — too much scope for the initial panel. Add when someone needs "layout > taffy_compute" sub-spans.

- **GPU memory tracking** — Requires `memory_usage() -> usize` on `GlyphAtlas`, `SdfAtlas`, `InstanceBuffer`, `RenderTargetManager`, `MaterialCache`. Useful ("VRAM: 12.4 MB") but mostly static after startup — doesn't change frame-to-frame like timing data. Add as a separate pass after the panel works.
