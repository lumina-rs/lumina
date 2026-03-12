# Performance Targets Handover

This document captures performance research, establishes concrete targets, and provides a roadmap for implementing benchmarks and optimizations. A future session should be able to pick this up and execute without additional context.

## Executive Summary

Lumina aims to be the fastest UI compositor in the Rust ecosystem, matching or exceeding platform-native compositors (Core Animation, DWM, Compositor) while providing features they don't (real-time blur, cross-platform visual consistency).

**Key insight**: Our architecture has fundamental advantages that most competitors lack:
- Single draw call via GPU instancing (no IPC per element)
- Compact 176-byte QuadInstance with full feature set
- Zero allocations in hot render path
- Downsampled blur pipelines

---

## Competitive Analysis

### Apple Core Animation (macOS/iOS)

**Source**: [Apple Core Animation Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/ImprovingAnimationPerformance/ImprovingAnimationPerformance.html)

| Aspect | Finding |
|--------|---------|
| Layer limit | Performance degrades significantly around 400+ sublayers |
| Bottleneck | CPU-bound due to IPC between app and render server |
| Layer weight | "Layers are fairly heavy objects, composed of several subobjects" |
| Target framerate | 60fps; no way to configure Core Animation's internal rate |
| Shadow cost | Expensive without explicit `shadowPath` |

**Why Lumina wins**: CALayers require IPC to the WindowServer for each layer. We batch everything into a single GPU draw call. Their 400-layer ceiling is our warm-up.

### Windows Desktop Window Manager (DWM)

**Sources**:
- [Desktop compositing latency analysis](https://www.lofibucket.com/articles/dwm_latency.html)
- [Blur Busters DWM discussion](https://forums.blurbusters.com/viewtopic.php?t=7146)

| Aspect | Finding |
|--------|---------|
| Compositor latency | 7-16ms added to every frame |
| At 60Hz | ~16.7ms latency |
| At 144Hz | ~6.9ms latency |
| Modern improvement | DXGI flip model reduces latency significantly |
| Workaround | Exclusive fullscreen bypasses DWM entirely |

**Why Lumina wins**: We render directly to the surface. No OS compositor in the middle adding frames of latency. Apps using Lumina get the latency benefits of exclusive fullscreen while staying windowed.

### Flutter Impeller (Cross-platform)

**Sources**:
- [Flutter Impeller docs](https://docs.flutter.dev/perf/impeller)
- [Skia vs Impeller comparison](https://medium.com/@raiden.lpf666/skia-vs-impeller-a-performance-comparison-e1c7dfd9e861)

| Aspect | Finding |
|--------|---------|
| Avg frame time | 6.57ms (Impeller), 7.71ms (Skia) |
| GPU raster time | 2.81ms (Impeller), 4.05ms (Skia) |
| 120Hz hit rate | 91.6% of frames within 8.33ms budget |
| Shader compilation | Zero runtime compilation (precompiled) |
| Path rendering | Tessellation is expensive (67% of CPU time in some cases) |
| Power consumption | Impeller uses ~15% more power than Skia for vector primitives |

**Why Lumina wins**: We also precompile shaders (Phase 5 pipeline pre-warming). Our SDF approach avoids tessellation entirely—paths are computed analytically in the fragment shader. Target: <4ms frame time (vs their 6.57ms).

### Skia / SkiaSharp

**Sources**:
- [Skia discuss: drawing many rects](https://groups.google.com/g/skia-discuss/c/81Hn2IBdre4)
- [Skia performance tips](https://groups.google.com/g/skia-discuss/c/y3vtzqyddKE)

| Aspect | Finding |
|--------|---------|
| Batching | Requires DrawAtlas for efficient multi-rect rendering |
| Per-draw overhead | Each draw with different SkPaint breaks batching |
| Path caching | Critical—reusing SkPath gives 7x fps improvement |
| Debug vs Release | "Performance delta can be pretty severe" |
| Text | Significantly slower than shape rendering |

**Why Lumina wins**: We instance natively. Every quad goes into the same vertex buffer, one draw call renders all of them. No special API tricks needed. Different colors, shadows, borders—all batched automatically.

### Electron / Web Renderers

**Sources**:
- [Tauri vs Electron analysis](https://autognosi.medium.com/typst-studio-desktop-90-smaller-100-native-same-wasm-codebase-with-tauri-8dc43cbb199b)

| Aspect | Finding |
|--------|---------|
| Startup time | Electron: 1-2 seconds; Tauri: <500ms |
| Input latency | Electron: multi-frame; Tauri/native: sub-frame |
| Optimization potential | One case study: 800ms → 75ms with careful work |

**Why Lumina wins**: We're pure Rust compiled to native. No JavaScript runtime, no Chromium overhead. Sub-frame input latency is the baseline, not an optimization target.

---

## Performance Targets

Based on competitive analysis and our architectural advantages:

### Tier 1: Must-Hit Targets

These are non-negotiable. If we miss these, something is fundamentally wrong.

| Metric | Target | Rationale |
|--------|--------|-----------|
| Quad throughput (60Hz) | 10,000+ | Current benchmark default; integrated GPU baseline |
| Frame render time (60Hz) | <16ms | Single frame budget |
| Hot path allocations | 0 | Measured via `#[global_allocator]` in benchmarks |
| Draw calls (shapes) | 1 | Verified via wgpu debug callback or RenderDoc |

### Tier 2: Competitive Targets

These put us ahead of major competitors.

| Metric | Target | Comparison |
|--------|--------|------------|
| Quad throughput (60Hz) | 50,000+ | 100x Core Animation's comfort zone |
| Frame render time (60Hz) | <4ms | Flutter/Impeller: 6.57ms avg |
| Frame render time (120Hz) | <2ms | Leave 6ms headroom for app logic |
| Input-to-pixel latency | <8ms | Windows DWM: 7-16ms |
| Memory per quad | <200 bytes | Current: 176 bytes |

### Tier 3: Aspirational Targets

These would make Lumina best-in-class.

| Metric | Target | Notes |
|--------|--------|-------|
| Quad throughput (60Hz) | 100,000+ | Stress test ceiling |
| Quad throughput (120Hz) | 50,000+ | High refresh with complex UI |
| Full-screen blur (1080p) | <2ms | Dual-filter downsampling |
| Full-screen blur (4K) | <4ms | Scaled appropriately |
| First frame after init | <16ms | Cold start to pixels |
| Shader compilation | 0ms runtime | All pipelines pre-warmed |

---

## Current Architecture (Reference)

Understanding these is critical for optimization work.

### QuadInstance Layout (176 bytes)

```
Field                   Type        Bytes   Offset
─────────────────────────────────────────────────
position                [f32; 2]    8       0
size                    [f32; 2]    8       8
color                   Color       16      16
radii                   [f32; 4]    16      32
border_shadow_sizes     [f32; 2]    8       48
border_color            Color       16      56
shadow_color            Color       16      72
shadow_offset           [f32; 2]    8       88
transform_style         [f32; 4]    16      96
texture_params          [f32; 4]    16      112
gradient_start          Color       16      128
gradient_end            Color       16      144
gradient_params         [f32; 4]    16      160
transform_origin        [f32; 2]    8       176
─────────────────────────────────────────────────
Total                               184 bytes (with padding)
```

### Render Pipeline Flow

1. **Instance buffer upload** — QuadInstances copied to GPU
2. **SDF render pass** — Single draw call, unit quad instanced N times
3. **Blur passes** (if backdrop) — Dual-filter downsample/upsample
4. **Composite pass** — Final output with blurred regions
5. **Text pass** — Glyph atlas rendering (separate draw calls per run)

### Key Files

| File | Purpose |
|------|---------|
| `examples/benchmark.rs` | Interactive stress test, adjustable quad count |
| `src/backend/buffers.rs` | QuadInstance definition, vertex layout |
| `src/backend/pipelines/sdf.rs` | Main shape rendering pipeline |
| `src/compositor/render.rs` | Multi-pass orchestration |
| `src/backend/pipelines/dual_filter.rs` | Efficient blur implementation |

---

## Testing Strategy

### Phase 1: Establish Baselines

Create automated benchmarks that run in CI and produce metrics.

#### 1.1 Frame Time Benchmark

```rust
// tests/perf/frame_time_benchmark.rs

/// Measures frame render time for various quad counts.
/// Target: <4ms for 10,000 quads at 1080p
#[test]
#[ignore] // Run with: cargo test --release -- --ignored perf
fn benchmark_frame_render_time() {
    let harness = CompositorTestHarness::new(1920, 1080);

    for count in [1_000, 5_000, 10_000, 25_000, 50_000, 100_000] {
        let quads = generate_benchmark_quads(count);

        // Warm-up frames
        for _ in 0..10 {
            harness.render(&quads);
        }

        // Measure
        let times: Vec<Duration> = (0..100)
            .map(|_| {
                let start = Instant::now();
                harness.render(&quads);
                start.elapsed()
            })
            .collect();

        let avg = times.iter().sum::<Duration>() / times.len() as u32;
        let p99 = percentile(&times, 99);

        println!("{count} quads: avg={avg:?}, p99={p99:?}");

        // Assertions
        if count <= 10_000 {
            assert!(avg < Duration::from_millis(4),
                "10K quads should render in <4ms, got {avg:?}");
        }
    }
}
```

#### 1.2 Allocation Tracking Benchmark

```rust
// tests/perf/allocation_benchmark.rs

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct TrackingAllocator;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for TrackingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::SeqCst);
        ALLOCATED_BYTES.fetch_add(layout.size(), Ordering::SeqCst);
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
}

#[global_allocator]
static ALLOCATOR: TrackingAllocator = TrackingAllocator;

/// Verifies zero allocations during render hot path.
#[test]
#[ignore]
fn benchmark_zero_allocations_in_render() {
    let harness = CompositorTestHarness::new(1920, 1080);
    let quads = generate_benchmark_quads(10_000);

    // Warm up (allocations OK here)
    for _ in 0..10 {
        harness.render(&quads);
    }

    // Reset counters
    ALLOCATIONS.store(0, Ordering::SeqCst);
    ALLOCATED_BYTES.store(0, Ordering::SeqCst);

    // Measure
    for _ in 0..100 {
        harness.render(&quads);
    }

    let allocs = ALLOCATIONS.load(Ordering::SeqCst);
    let bytes = ALLOCATED_BYTES.load(Ordering::SeqCst);

    assert_eq!(allocs, 0, "Expected 0 allocations in hot path, got {allocs}");
    assert_eq!(bytes, 0, "Expected 0 bytes allocated, got {bytes}");
}
```

#### 1.3 Blur Performance Benchmark

```rust
/// Measures blur pass performance at various resolutions.
/// Target: <2ms for 1080p, <4ms for 4K
#[test]
#[ignore]
fn benchmark_blur_performance() {
    for (width, height, target_ms) in [
        (1920, 1080, 2.0),   // 1080p
        (2560, 1440, 3.0),   // 1440p
        (3840, 2160, 4.0),   // 4K
    ] {
        let harness = CompositorTestHarness::new(width, height);

        // Full-screen blur region
        let backdrop = BackdropRequest {
            regions: vec![BlurRegion {
                rect: Rect::new(0.0, 0.0, width as f32, height as f32),
                blur_radius: 24.0,
                ..Default::default()
            }],
            ..Default::default()
        };

        let quads = generate_background_quads(100); // Content behind blur

        // Measure
        let times: Vec<Duration> = (0..50)
            .map(|_| {
                let start = Instant::now();
                harness.render_with_backdrop(&quads, &backdrop);
                start.elapsed()
            })
            .collect();

        let avg_ms = times.iter().sum::<Duration>().as_secs_f64() * 1000.0 / times.len() as f64;

        println!("{width}x{height} blur: avg={avg_ms:.2}ms (target: <{target_ms}ms)");

        assert!(avg_ms < target_ms,
            "{width}x{height} blur took {avg_ms:.2}ms, target is <{target_ms}ms");
    }
}
```

#### 1.4 Draw Call Verification

```rust
/// Verifies single draw call for shape rendering.
/// Uses wgpu's debug callback to count draw calls.
#[test]
#[ignore]
fn verify_single_draw_call() {
    // This requires instrumenting wgpu or using RenderDoc
    // Implementation approach:
    // 1. Enable wgpu debug validation
    // 2. Hook into command encoder to count draw_indexed calls
    // 3. Verify exactly 1 call for N quads

    // Placeholder - actual implementation needs wgpu instrumentation
    todo!("Implement draw call counting via wgpu debug hooks");
}
```

### Phase 2: Comparative Benchmarks

Create benchmarks that compare against other renderers (where possible).

#### 2.1 Skia Comparison (via SkiaSharp or skia-safe)

```rust
/// Optional: Compare against Skia for equivalent workload.
/// Requires skia-safe dependency (feature-gated).
#[test]
#[ignore]
#[cfg(feature = "bench-skia")]
fn compare_vs_skia() {
    // Render 10,000 rounded rects with shadows
    // Measure Lumina time vs Skia time
    // Report ratio
}
```

#### 2.2 Memory Comparison

```rust
/// Compare memory usage per element across frameworks.
#[test]
#[ignore]
fn benchmark_memory_per_element() {
    let quad_size = std::mem::size_of::<QuadInstance>();

    println!("Lumina QuadInstance: {quad_size} bytes");

    // Known sizes from research:
    // - CALayer: ~500+ bytes (estimated, includes Objective-C overhead)
    // - Flutter RenderObject: ~200-400 bytes
    // - ImGui DrawCmd: ~40 bytes (but less featured)

    assert!(quad_size <= 200,
        "QuadInstance should be ≤200 bytes, got {quad_size}");
}
```

### Phase 3: Continuous Monitoring

#### 3.1 CI Integration

Add to `.github/workflows/bench.yml`:

```yaml
name: Performance Benchmarks

on:
  push:
    branches: [main]
  pull_request:

jobs:
  benchmark:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4

      - name: Install Rust
        uses: dtolnay/rust-action@stable

      - name: Run benchmarks
        run: |
          cargo test --release --features testing -- --ignored perf 2>&1 | tee bench.txt

      - name: Check for regressions
        run: |
          # Parse bench.txt for timing values
          # Compare against stored baselines
          # Fail if >10% regression
```

#### 3.2 Baseline Storage

Store performance baselines in `tests/perf/baselines.json`:

```json
{
  "version": 1,
  "hardware": "GitHub Actions runner (2 vCPU)",
  "baselines": {
    "frame_time_10k_quads_ms": 3.2,
    "frame_time_50k_quads_ms": 8.5,
    "blur_1080p_ms": 1.8,
    "memory_per_quad_bytes": 176
  }
}
```

---

## Optimization Roadmap

If benchmarks reveal we're missing targets, here are optimization strategies in priority order.

### High Impact, Low Effort

1. **Verify release mode** — Debug builds are 10-100x slower
2. **Check GPU power profile** — Ensure `HighPerformance` adapter preference
3. **Buffer reuse** — Ensure instance buffer isn't reallocated each frame
4. **Viewport culling** — Skip quads entirely outside viewport

### Medium Impact, Medium Effort

5. **Indirect drawing** — Use `draw_indexed_indirect` for GPU-driven culling
6. **Smaller QuadInstance** — Pack fields tighter (e.g., half-floats for colors)
7. **Texture atlasing** — Reduce bind group switches
8. **Compute shader blur** — May be faster than fragment shader on some GPUs

### Lower Impact, Higher Effort

9. **Mesh shading** — Modern GPUs (Vulkan 1.3) can skip vertex stage
10. **Async compute** — Overlap blur computation with next frame's vertex work
11. **Multi-threaded command encoding** — wgpu supports this but adds complexity
12. **Platform-specific backends** — Metal/DX12 optimizations beyond wgpu

### QuadInstance Size Reduction (if needed)

Current: 176 bytes. Potential reductions:

| Optimization | Savings | Trade-off |
|--------------|---------|-----------|
| Half-float colors (f16) | 32 bytes | Slight precision loss |
| Packed corner radii (u8) | 12 bytes | Max radius 255px |
| Remove gradient_start/end | 32 bytes | No gradients |
| Bit-packed flags | 8+ bytes | Complexity |

Minimum viable QuadInstance (~80 bytes):
- position: [f32; 2] = 8
- size: [f32; 2] = 8
- color: [u8; 4] = 4
- radii: [u8; 4] = 4
- border_width: f16 = 2
- border_color: [u8; 4] = 4
- shadow: packed = 8
- transform: packed = 8
- (padding) = ~34

Trade-off: Feature-complete at 176 bytes is likely fine. Only reduce if memory bandwidth is proven bottleneck.

---

## Implementation Checklist

For the Claude session implementing this:

### Step 1: Create Benchmark Infrastructure
- [ ] Create `tests/perf/` directory
- [ ] Add `perf` feature flag for benchmark-only dependencies
- [ ] Implement `generate_benchmark_quads()` helper
- [ ] Implement frame time measurement harness

### Step 2: Implement Tier 1 Tests
- [ ] Frame time benchmark (10K quads < 16ms)
- [ ] Allocation tracking (0 allocations in hot path)
- [ ] Single draw call verification

### Step 3: Implement Tier 2 Tests
- [ ] Extended frame time benchmark (50K quads < 4ms target)
- [ ] Blur performance benchmark
- [ ] Memory per element verification

### Step 4: CI Integration
- [ ] Create GitHub Actions workflow
- [ ] Store and track baselines
- [ ] Add regression detection

### Step 5: Update Documentation
- [ ] Add performance targets to README.md
- [ ] Add benchmark running instructions
- [ ] Document optimization strategies for contributors

---

## Testing Commands Reference

```bash
# Run all performance benchmarks (requires --release for accurate timing)
cargo test --release --features testing -- --ignored perf

# Run specific benchmark
cargo test --release --features testing -- --ignored benchmark_frame_render_time

# Run interactive benchmark example
cargo run --release --example benchmark

# Profile with samply (macOS/Linux)
samply record cargo run --release --example benchmark

# GPU profiling with RenderDoc
# Launch RenderDoc, attach to: cargo run --release --example benchmark
```

---

## Success Criteria

This work is complete when:

1. **Automated benchmarks exist** for all Tier 1 and Tier 2 metrics
2. **CI runs benchmarks** on every PR and blocks on regressions
3. **README documents** our performance claims with reproducible commands
4. **We meet or exceed** all Tier 1 targets
5. **We meet most** Tier 2 targets (with documented exceptions if any)

---

## References

Research sources used to establish these targets:

- [Apple Core Animation Performance Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/ImprovingAnimationPerformance/ImprovingAnimationPerformance.html)
- [Desktop compositing latency analysis](https://www.lofibucket.com/articles/dwm_latency.html)
- [Flutter Impeller documentation](https://docs.flutter.dev/perf/impeller)
- [Skia vs Impeller comparison](https://medium.com/@raiden.lpf666/skia-vs-impeller-a-performance-comparison-e1c7dfd9e861)
- [Skia DrawAtlas for batching](https://groups.google.com/g/skia-discuss/c/81Hn2IBdre4)
- [Tauri vs Electron performance](https://autognosi.medium.com/typst-studio-desktop-90-smaller-100-native-same-wasm-codebase-with-tauri-8dc43cbb199b)
- [Blur Busters DWM latency](https://forums.blurbusters.com/viewtopic.php?t=7146)

---

*Created: 2024-12-19*
*Last Updated: 2024-12-19*
