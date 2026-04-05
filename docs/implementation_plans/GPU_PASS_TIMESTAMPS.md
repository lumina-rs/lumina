# Thread pass-level GPU timestamps through render pipeline

## Problem

wgpu-profiler is integrated (`src/compositor/gpu_timestamps.rs`) but per-step GPU timing is disabled. The lifecycle works (begin_frame, resolve, end_frame) but no queries are opened, so no GPU timing data appears in the profiler overlay.

**Root cause**: `encoder.write_timestamp()` (used by `GpuProfiler::begin_query` on a `CommandEncoder`) causes flickering on Metal. Each call inserts a blit command encoder between render passes, disrupting Metal's render target management. Confirmed by bisection:
- `gpu_timestamps = None` → no flicker
- Lifecycle only (no queries) → no flicker  
- 2 write_timestamp calls (plan boundaries) → less flicker but still flickers
- N×2 write_timestamp calls (per-step) → lots of flickering

## Solution

Use `GpuProfiler::begin_pass_query()` instead of `begin_query()`. This returns a `GpuProfilerQuery` with `render_pass_timestamp_writes()` that attaches to the `RenderPassDescriptor`. Timestamps are recorded as part of the render pass begin/end — native Metal functionality, no blit encoder insertion.

### wgpu-profiler API

```rust
// 1. Create query (before creating render pass)
let query = profiler.begin_pass_query("sdf_render", &mut encoder);

// 2. Attach to render pass descriptor
let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
    timestamp_writes: query.render_pass_timestamp_writes().as_ref(),
    // ... other fields unchanged
});

// 3. Render as normal
rpass.set_pipeline(...);
rpass.draw(...);
drop(rpass);

// 4. End query (after render pass is dropped)
profiler.end_query(&mut encoder, query);
```

### Where render passes are created

Every `encoder.begin_render_pass()` call that should be timed. Grep for `begin_render_pass` in `src/compositor/render/`:

| File | Function | Pass label | Notes |
|------|----------|------------|-------|
| `simple.rs:47` | `render_quad_batch` | "Lumina Quad Batch Pass" | Main SDF quad rendering |
| `text.rs:~356` | plain text render | "Lumina Text Pass" | Basic text |
| `text.rs:~582` | styled text render | "Lumina Styled Text Pass" | Inline-styled text |
| `text.rs:~783` | SDF text render | "Lumina SDF Text Pass" | Resolution-independent text |
| `text.rs:~977` | vibrant text render | "Lumina Vibrant Text Pass" | Color-sampled text |
| `executor.rs:~549` | RTT composite | Various | Render-to-texture compositing |
| `executor.rs:~1178` | material composite | "Material Composite" | Backdrop blur final composite |
| `feedback.rs` | feedback passes | Various | Warp/displacement feedback |

### Threading approach

**Option A: Pass `Option<GpuProfilerQuery>` down to each render function.**

Each function that calls `begin_render_pass` gets an optional query parameter. If `Some`, attach `render_pass_timestamp_writes()`. After the pass, the caller calls `end_query`.

Pros: Minimal API change — just add one parameter.
Cons: Many functions to modify.

**Option B: Pass `Option<&GpuTimestamps>` and let each function create its own query.**

Each render function receives the profiler reference, creates its own `begin_pass_query`, attaches timestamp writes, and calls `end_query` after the pass.

Pros: Each function is self-contained.
Cons: Functions need both `&GpuTimestamps` (for begin_pass_query, which takes `&self`) and `&mut encoder`.

**Recommended: Option B.** The `GpuTimestamps` methods (`begin_pass_query`, `end_query`) take `&self` (wgpu-profiler uses internal mutability), so there's no borrow conflict with `&mut encoder`. Add `gpu_timestamps: Option<&GpuTimestamps>` to each render function's parameters.

### Key constraint

`begin_pass_query` takes `&self` on `GpuTimestamps` and `&mut CommandEncoder`. `end_query` takes `&self` and `&mut CommandEncoder`. No `&mut self` needed during the render loop — only `begin_frame`, `resolve`, and `end_frame` need `&mut self` (called in the frame lifecycle, not the render loop).

### Current GpuTimestamps API

```rust
// Already implemented in src/compositor/gpu_timestamps.rs:
pub(crate) fn begin_query(&self, label: &'static str, encoder: &mut CommandEncoder) -> GpuProfilerQuery;
pub(crate) fn end_query(&self, encoder: &mut CommandEncoder, query: GpuProfilerQuery);
```

**Need to add:**
```rust
pub(crate) fn begin_pass_query(&self, label: &'static str, encoder: &mut CommandEncoder) -> GpuProfilerQuery;
```

This wraps `self.profiler.begin_pass_query(label, encoder)`. The returned `GpuProfilerQuery` has `.render_pass_timestamp_writes()` → `Option<wgpu::RenderPassTimestampWrites<'_>>`.

### Additional issue: GPU timing data never arrives

Even with the lifecycle working, `process_finished_frame()` never returns results. This is likely because `device.poll()` is never called explicitly. On Metal, `map_async` completions need a poll to be processed. wgpu polls implicitly during `queue.submit()` and `surface.get_current_texture()`, but the readback buffer's map callback may not be processed until the next submit.

Fix: call `device.poll(wgpu::PollType::Poll)` in `GpuTimestamps::begin_frame()` after `process_finished_frame()`, or before it. The `device` reference needs to be passed to `begin_frame()`. Currently `begin_frame()` takes `&mut self` only — change signature to `begin_frame(&mut self, device: &wgpu::Device)`.

### Files to modify

| File | Change |
|------|--------|
| `src/compositor/gpu_timestamps.rs` | Add `begin_pass_query`, update `begin_frame` to accept `&Device` and call `device.poll()` |
| `src/compositor/render/simple.rs` | Add `gpu_timestamps` param to `render_quad_batch`, attach timestamp writes |
| `src/compositor/render/text.rs` | Same for all text render functions |
| `src/compositor/render/executor.rs` | Thread `self.gpu_timestamps.as_ref()` through `render_content` and `apply_effect` to the render pass functions |
| `src/compositor/render/feedback.rs` | Same for feedback render passes |
| `src/backend/renderer.rs` | Pass `&device` to `begin_frame()` |
| `src/compositor/compositor.rs` | Pass `&device` to `begin_frame()` in secondary render path |

### Verification

```bash
cargo test --features "profiler,gpu-profiling,text,testing" --lib
cargo run --release --features "profiler,gpu-profiling,text" --example liquid_glass_demo
# Press P — should show "CPU X.Xms  GPU X.Xms" with no flickering
```
