# Lumina Performance Optimization Master Plan

This plan implements the high-performance rendering strategies from the optimization document, organized into independent phases. Each phase is self-contained and can be implemented/tested in isolation.

## Overview

| Phase | Feature | Impact | Complexity | Est. Files |
|-------|---------|--------|------------|------------|
| P1 | Bind Group & Buffer Pooling | High | Low | 4 |
| P2 | Damage-Aware Rendering | High | Medium | 3 |
| P3 | Late-Latching Input System | High | Medium-High | 5 |
| P4 | Render Target Texture Pool | Medium | Medium | 2 |
| P5 | Async Pipeline Compilation | Low-Medium | Medium | 3 |
| P6 | Render Graph Culling & Stencil | Medium | High | 4 |

---

## User Story Impact Matrix

How each performance feature benefits the five primary user personas from `docs/user_stories.md`:

| Feature | Sarah (Web/WASM) | Marcus (Desktop) | Elias (OS Shell) | Alex (Game UI) | Ravi (Embedded) |
|---------|------------------|------------------|------------------|----------------|-----------------|
| **P1: Bind Group Pooling** | ⭐⭐ | ⭐⭐⭐ | ⭐⭐⭐ | ⭐⭐⭐ | ⭐⭐⭐ |
| **P2: Damage-Aware Rendering** | ⭐⭐⭐ | ⭐⭐ | ⭐⭐⭐ | ⭐ | ⭐⭐⭐ |
| **P3: Late-Latching Input** | ⭐ | ⭐⭐⭐ | ⭐⭐⭐ | ⭐⭐ | ⭐⭐⭐ |
| **P4: Texture Pooling** | ⭐ | ⭐⭐ | ⭐⭐⭐ | ⭐⭐ | ⭐ |
| **P5: Async Pipelines** | ⭐⭐⭐ | ⭐⭐ | ⭐ | ⭐⭐⭐ | ⭐ |
| **P6: Culling & Stencil** | ⭐ | ⭐⭐ | ⭐⭐⭐ | ⭐⭐ | ⭐⭐ |

### Detailed Impact Analysis

#### Sarah (Web/WASM - Fintech Dashboard)
- **P1 (Pooling):** ⭐⭐ - WebGL has different allocation patterns; moderate benefit
- **P2 (Damage):** ⭐⭐⭐ - **Critical** - 5,000 updating numbers but only small regions change per tick
- **P3 (Late-Latch):** ⭐ - Browser controls input timing; limited benefit in WASM context
- **P4 (Textures):** ⭐ - Browser windows rarely resize during trading
- **P5 (Async):** ⭐⭐⭐ - **Critical** - Prevents initial shader compilation stutter on page load
- **P6 (Culling):** ⭐ - Single-layer dashboard; no window occlusion

#### Marcus (Indie Desktop - Audio Synth)
- **P1 (Pooling):** ⭐⭐⭐ - **Critical** - High-refresh (144Hz) means 2.5x more frames, 2.5x more allocations
- **P2 (Damage):** ⭐⭐ - Knobs/sliders often animate; moderate static regions
- **P3 (Late-Latch):** ⭐⭐⭐ - **Critical** - Knob responsiveness is paramount; users drag continuously
- **P4 (Textures):** ⭐⭐ - Window resizing during audio work is common
- **P5 (Async):** ⭐⭐ - First-frame stutter matters for professional polish
- **P6 (Culling):** ⭐⭐ - Floating panels may occlude; moderate benefit

#### Elias (OS Shell - System Compositor)
- **P1 (Pooling):** ⭐⭐⭐ - **Critical** - Shell runs 24/7; allocation overhead compounds
- **P2 (Damage):** ⭐⭐⭐ - **Critical** - Blinking cursor shouldn't re-blur entire desktop
- **P3 (Late-Latch):** ⭐⭐⭐ - **Critical** - Window dragging must feel "stuck" to cursor
- **P4 (Textures):** ⭐⭐⭐ - **Critical** - Hot-plug monitors, resolution changes frequent
- **P5 (Async):** ⭐ - Shell compiles at boot; user waits anyway
- **P6 (Culling):** ⭐⭐⭐ - **Critical** - Full-screen windows shouldn't render wallpaper beneath

#### Alex (Game UI - HUD/Inventory)
- **P1 (Pooling):** ⭐⭐⭐ - **Critical** - Every microsecond counts in game render budgets
- **P2 (Damage):** ⭐ - Health bars update frequently; HUD is usually small
- **P3 (Late-Latch):** ⭐⭐ - Inventory drag feels better, but game camera dominates
- **P4 (Textures):** ⭐⭐ - Pause menus may resize UI layer
- **P5 (Async):** ⭐⭐⭐ - **Critical** - In-game menu first open can't stutter
- **P6 (Culling):** ⭐⭐ - Inventory panels may stack; moderate benefit

#### Ravi (Embedded Kiosk - Smart Oven)
- **P1 (Pooling):** ⭐⭐⭐ - **Critical** - Limited RAM; allocation spikes cause OOM on constrained hardware
- **P2 (Damage):** ⭐⭐⭐ - **Critical** - Temperature display updates; rest of UI static
- **P3 (Late-Latch):** ⭐⭐⭐ - **Critical** - "iPhone-level" touch responsiveness is the goal
- **P4 (Textures):** ⭐ - Fixed resolution; no resize events
- **P5 (Async):** ⭐ - Boot time acceptable; no runtime variant loading
- **P6 (Culling):** ⭐⭐ - Modal dialogs may overlay; power savings matter

### Priority Recommendations by User Type

| User Type | Top Priority | Secondary | Can Skip |
|-----------|--------------|-----------|----------|
| **Sarah (Web)** | P2, P5 | P1 | P3, P4, P6 |
| **Marcus (Desktop)** | P1, P3 | P2, P4, P5 | P6 |
| **Elias (OS Shell)** | P1, P2, P3, P4, P6 | P5 | - |
| **Alex (Game)** | P1, P5 | P3, P6 | P2, P4 |
| **Ravi (Embedded)** | P1, P2, P3 | P6 | P4, P5 |

---

## Phase P1: Bind Group & Buffer Pooling

**Goal:** Eliminate per-frame GPU allocations by caching bind groups and reusing instance buffers.

**Problem:** Currently allocating 3-4 bind groups per frame in blur/blit/text pipelines, plus Vec allocations for HiDPI scaling.

### P1.1: Blur Pipeline Bind Group Cache

**File:** `src/backend/pipelines/blur.rs`

Changes:
- Add `cached_bind_groups: HashMap<usize, wgpu::BindGroup>` field to `BlurPipeline`
- Key by texture view pointer address (`Arc::as_ptr()` or raw pointer cast)
- Modify `encode_horizontal_pass()` and `encode_vertical_pass()` to check cache before creating
- Add `clear_bind_group_cache()` method for resize/cleanup

```rust
// New field in BlurPipeline struct (around line 37):
cached_bind_groups: std::collections::HashMap<usize, wgpu::BindGroup>,

// Modified create_texture_bind_group (line 172):
fn get_or_create_bind_group(&mut self, device: &wgpu::Device, view: &wgpu::TextureView) -> &wgpu::BindGroup {
    let key = view as *const _ as usize;
    self.cached_bind_groups.entry(key).or_insert_with(|| {
        // existing create_bind_group logic
    })
}
```

### P1.2: Blit Pipeline Bind Group Cache

**File:** `src/backend/pipelines/blit.rs`

Same pattern as P1.1:
- Add `cached_bind_groups` HashMap
- Modify `encode_copy()` (line 218) to use cache
- The blit pipeline is called 2x per backdrop frame (downsample + composite)

### P1.3: Text Pipeline Bind Group Cache

**File:** `src/backend/pipelines/text.rs`

- Add atlas bind group cache (keyed by atlas texture view)
- Modify `create_atlas_bind_group()` to check cache first
- Atlas changes infrequently, so cache hit rate will be very high

### P1.4: Compositor Instance Scaling Buffer Pool

**File:** `src/compositor/mod.rs`

Add reusable buffers to avoid per-frame Vec allocations on HiDPI:

```rust
// New fields in Compositor struct (around line 108):
scaled_quad_buffer: Vec<QuadInstance>,
scaled_text_buffer: Vec<TextInstance>,

// In render methods, replace:
//   let scaled: Vec<QuadInstance> = instances.iter().map(...).collect();
// With:
//   self.scaled_quad_buffer.clear();
//   self.scaled_quad_buffer.extend(instances.iter().map(...));
```

Affects 5 render paths:
- `render_with_backdrop()` lines 358-362, 447-451
- `render()` lines 543-551
- `render_overlay()` lines 643-651
- `render_text()` lines 733-741

### P1.5: Tests

**File:** `tests/performance_pooling.rs` (new)

- Test bind group cache hit rate
- Test buffer reuse across frames
- Benchmark allocation count before/after

---

## Phase P2: Damage-Aware Rendering

**Goal:** Use existing damage tracking to apply GPU scissor rects, reducing pixel shader work.

**Problem:** Damage system exists (`src/engine/damage.rs`) but isn't wired to rendering.

### P2.1: Compositor Damage Integration

**File:** `src/compositor/mod.rs`

Add optional damage parameter to all render methods:

```rust
pub fn render(
    &self,
    // ... existing params ...
    damage: Option<&DamageRegion>,  // NEW
) -> Result<(), CompositorError>
```

Inside render pass, after `set_pipeline()`:
```rust
if let Some(damage) = damage {
    if !damage.is_full_viewport(width, height) {
        let (x, y, w, h) = damage.as_scissor_rect();
        render_pass.set_scissor_rect(x, y, w, h);
    }
}
```

Methods to modify:
- `render()` (line 512)
- `render_overlay()` (line 610)
- `render_text()` (line 703)
- `render_with_backdrop()` (line 322) - more complex, see P2.2

### P2.2: Backdrop Blur Damage Optimization

**File:** `src/compositor/mod.rs`

The backdrop blur is tricky because blur kernels need neighboring pixels. Strategy:

1. **Background pass (Pass 1):** Apply scissor to background rendering
2. **Blur passes (Pass 3-4):** Expand damage region by blur radius before scissor
3. **Composite pass (Pass 5):** Apply original scissor
4. **Foreground pass (Pass 6):** Apply original scissor

```rust
// In render_with_backdrop(), compute expanded damage for blur:
let blur_expanded_damage = damage.map(|d| {
    let blur_radius = (self.backdrop_config.blur_sigma * 3.0).ceil() as u32;
    d.expand(blur_radius).clamp(width, height)
});
```

### P2.3: DamageRegion HiDPI Support

**File:** `src/engine/damage.rs`

Add coordinate conversion for HiDPI:

```rust
impl DamageRegion {
    /// Convert logical damage region to physical pixels
    pub fn to_physical(&self, scale: f32) -> Self {
        Self {
            x: (self.x as f32 * scale) as u32,
            y: (self.y as f32 * scale) as u32,
            width: (self.width as f32 * scale).ceil() as u32,
            height: (self.height as f32 * scale).ceil() as u32,
        }
    }

    /// Check if this region covers the full viewport
    pub fn is_full_viewport(&self, vp_width: u32, vp_height: u32) -> bool {
        self.x == 0 && self.y == 0 &&
        self.width >= vp_width && self.height >= vp_height
    }
}
```

### P2.4: Example Integration

**File:** `examples/backdrop_demo.rs`

Add damage tracking to demonstrate the optimization:
- Track which quads moved since last frame
- Compute damage region from changed quad bounds
- Pass damage to compositor render methods
- Add FPS comparison with/without damage optimization

### P2.5: Tests

**File:** `tests/damage_rendering.rs` (new)

- Verify scissor rect is set correctly
- Test damage expansion for blur
- Test HiDPI coordinate conversion
- Golden test: partial damage produces correct output

---

## Phase P3: Late-Latching Input System

**Goal:** Reduce input-to-display latency by updating cursor/input uniforms just before GPU submission.

**Problem:** Uniforms are updated at frame start, making cursor position 16ms stale.

### P3.1: Two-Tier Uniform System

**File:** `src/backend/pipelines/sdf.rs`

Split uniforms into early (stable) and late (per-frame) categories:

```rust
#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct EarlyUniforms {
    pub viewport_size: [f32; 2],
    pub scale_factor: f32,
    pub _padding: f32,
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct LateUniforms {
    pub time: f32,
    pub cursor_x: f32,
    pub cursor_y: f32,
    pub cursor_pressure: f32,
}
```

Create two uniform buffers and bind groups in SdfPipeline.

### P3.2: Cursor Data Channel

**File:** `src/api/input.rs` (new)

Create thread-safe cursor state:

```rust
use std::sync::atomic::{AtomicU32, Ordering};

pub struct CursorState {
    // Atomic for lock-free reads from render thread
    x: AtomicU32,  // f32 bits
    y: AtomicU32,
    pressure: AtomicU32,
}

impl CursorState {
    pub fn update(&self, x: f32, y: f32, pressure: f32) {
        self.x.store(x.to_bits(), Ordering::Release);
        self.y.store(y.to_bits(), Ordering::Release);
        self.pressure.store(pressure.to_bits(), Ordering::Release);
    }

    pub fn read(&self) -> (f32, f32, f32) {
        (
            f32::from_bits(self.x.load(Ordering::Acquire)),
            f32::from_bits(self.y.load(Ordering::Acquire)),
            f32::from_bits(self.pressure.load(Ordering::Acquire)),
        )
    }
}
```

### P3.3: Compositor Late-Latch Integration

**File:** `src/compositor/mod.rs`

Add late-latch support:

```rust
impl Compositor {
    /// Updates late-latched uniforms just before command submission.
    /// Call this AFTER building command encoder but BEFORE queue.submit().
    pub fn latch_input(
        &self,
        queue: &wgpu::Queue,
        sdf_pipeline: &SdfPipeline,
        cursor: &CursorState,
        time: f32,
    ) {
        let (cx, cy, pressure) = cursor.read();
        let uniforms = LateUniforms {
            time,
            cursor_x: cx,
            cursor_y: cy,
            cursor_pressure: pressure,
        };
        sdf_pipeline.update_late_uniforms(queue, &uniforms);
    }
}
```

### P3.4: Renderer Late-Latch Flow

**File:** `src/backend/renderer.rs`

Restructure render flow:

```rust
pub fn render_with_late_latch<F>(
    &mut self,
    instances: &[QuadInstance],
    cursor: &CursorState,
    prepare_fn: F,
) -> Result<(), RenderError>
where
    F: FnOnce(&mut wgpu::CommandEncoder),
{
    // 1. Get surface texture
    let output = self.surface.get_current_texture()?;

    // 2. Create encoder and record commands (CPU work)
    let mut encoder = self.device.create_command_encoder(...);
    prepare_fn(&mut encoder);

    // 3. LATE LATCH: Read cursor position NOW (just before submit)
    let (cx, cy, pressure) = cursor.read();
    let late_uniforms = LateUniforms { ... };
    self.sdf_pipeline.update_late_uniforms(&self.queue, &late_uniforms);

    // 4. Submit (GPU work begins)
    self.queue.submit(std::iter::once(encoder.finish()));
    output.present();
}
```

### P3.5: Shader Updates

**File:** `src/backend/shaders/sdf.wgsl`

Add late uniform binding:

```wgsl
struct LateUniforms {
    time: f32,
    cursor_x: f32,
    cursor_y: f32,
    cursor_pressure: f32,
}

@group(2) @binding(0)
var<uniform> late: LateUniforms;

// Use late.time instead of uniforms.time in animations
// Use late.cursor_* for cursor-reactive effects
```

### P3.6: Example & Benchmarks

**File:** `examples/late_latch_demo.rs` (new)

- Visual demo showing cursor-following elements
- Side-by-side comparison: early vs late latch
- Latency measurement using high-precision timing

---

## Phase P4: Render Target Texture Pool

**Goal:** Avoid texture destruction/recreation on window resize.

**Problem:** `RenderTargetManager::resize()` destroys all textures and recreates them.

### P4.1: Texture Pool Implementation

**File:** `src/backend/render_targets.rs`

```rust
pub struct TexturePool {
    /// Available textures keyed by (width, height, format)
    available: HashMap<(u32, u32, wgpu::TextureFormat), Vec<wgpu::Texture>>,
    /// Maximum textures to keep per size
    max_per_size: usize,
}

impl TexturePool {
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        label: Option<&str>,
    ) -> wgpu::Texture {
        let key = (width, height, format);
        if let Some(textures) = self.available.get_mut(&key) {
            if let Some(tex) = textures.pop() {
                return tex;
            }
        }
        // Create new if none available
        device.create_texture(...)
    }

    pub fn release(&mut self, texture: wgpu::Texture, width: u32, height: u32, format: wgpu::TextureFormat) {
        let key = (width, height, format);
        let textures = self.available.entry(key).or_default();
        if textures.len() < self.max_per_size {
            textures.push(texture);
        }
        // else: drop texture (exceeds pool limit)
    }
}
```

### P4.2: RenderTargetManager Integration

**File:** `src/backend/render_targets.rs`

Modify `RenderTargetManager` to use pool:

```rust
pub struct RenderTargetManager {
    // ... existing fields ...
    pool: TexturePool,
}

impl RenderTargetManager {
    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        // Release old textures to pool
        let old_scene = std::mem::replace(&mut self.scene, ...);
        self.pool.release(old_scene.texture, self.width, self.height, self.format);
        // ... same for blur_a, blur_b ...

        // Acquire new textures (may reuse from pool)
        self.scene = RenderTarget::from_pooled_texture(
            self.pool.acquire(device, width, height, self.format, Some("Scene")),
            width, height, self.format,
        );
        // ...
    }
}
```

### P4.3: Tests

- Test texture reuse on resize
- Test pool cleanup when size limit exceeded
- Benchmark resize performance

---

## Phase P5: Async Pipeline Compilation

**Goal:** Prevent shader compilation stutter by pre-warming pipelines.

**Problem:** First use of a pipeline variant causes a stall.

### P5.1: Pipeline Registry

**File:** `src/backend/pipelines/registry.rs` (new)

```rust
pub struct PipelineRegistry {
    sdf: Option<SdfPipeline>,
    blur: Option<BlurPipeline>,
    blit: Option<BlitPipeline>,
    text: Option<TextPipeline>,
    compilation_status: CompilationStatus,
}

pub enum CompilationStatus {
    NotStarted,
    InProgress(Vec<std::thread::JoinHandle<()>>),
    Complete,
}

impl PipelineRegistry {
    /// Start async compilation of all pipelines
    pub fn compile_async(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let handles = vec![
            std::thread::spawn(move || { /* compile SDF */ }),
            std::thread::spawn(move || { /* compile Blur */ }),
            // ...
        ];
        Self {
            compilation_status: CompilationStatus::InProgress(handles),
            ..Default::default()
        }
    }

    /// Check if pipelines are ready, returns placeholder if not
    pub fn get_sdf(&self) -> Option<&SdfPipeline> {
        self.sdf.as_ref()
    }
}
```

### P5.2: Compositor Integration

**File:** `src/compositor/mod.rs`

- Store `PipelineRegistry` instead of individual pipelines
- Check compilation status before rendering
- Render placeholder (solid color quad) if pipeline not ready

### P5.3: Startup Pre-Warming

**File:** `src/lib.rs` or new `src/init.rs`

```rust
/// Pre-compile all standard pipelines during app startup.
/// Call this early (e.g., while showing splash screen).
pub fn prewarm_pipelines(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) {
    // Compile each pipeline variant
    // This happens once at startup, blocking is acceptable here
}
```

---

## Phase P6: Render Graph Culling & Stencil Optimization

**Goal:** Skip rendering occluded content; optimize glass/blur with stencil buffer.

**Problem:** Desktop wallpaper renders even when covered by opaque window.

### P6.1: Occlusion Tracking

**File:** `src/compositor/occlusion.rs` (new)

```rust
pub struct OcclusionTracker {
    /// Opaque regions in front-to-back order
    opaque_regions: Vec<Rect>,
}

impl OcclusionTracker {
    /// Returns true if the given rect is fully occluded
    pub fn is_occluded(&self, rect: &Rect) -> bool {
        // Check if rect is completely covered by opaque regions
    }

    /// Add an opaque region (call in front-to-back order)
    pub fn add_opaque(&mut self, rect: Rect) {
        self.opaque_regions.push(rect);
    }

    /// Get visible portion of a rect (for partial occlusion)
    pub fn visible_portion(&self, rect: &Rect) -> Option<Rect> {
        // Return None if fully occluded, Some(visible_rect) otherwise
    }
}
```

### P6.2: Stencil Buffer for Glass Effects

**File:** `src/backend/pipelines/sdf.rs`

Add stencil support to SDF pipeline:

```rust
// In pipeline creation, add depth_stencil:
depth_stencil: Some(wgpu::DepthStencilState {
    format: wgpu::TextureFormat::Stencil8,
    depth_write_enabled: false,
    depth_compare: wgpu::CompareFunction::Always,
    stencil: wgpu::StencilState {
        front: wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::Always,
            pass_op: wgpu::StencilOperation::Replace,
            // ...
        },
        // ...
    },
    // ...
}),
```

### P6.3: Glass Rendering Optimization

**File:** `src/compositor/mod.rs`

New method for optimized glass rendering:

```rust
pub fn render_with_glass_optimization(
    &self,
    encoder: &mut wgpu::CommandEncoder,
    // ...
    glass_regions: &[Rect],
) {
    // Pass 1: Draw glass regions to stencil buffer
    // Pass 2: Draw background ONLY where stencil is set
    // Pass 3: Blur the masked background
    // Pass 4: Composite glass overlay
}
```

### P6.4: Compositor Culling Integration

**File:** `src/compositor/mod.rs`

Add occlusion-aware rendering:

```rust
pub fn render_scene(
    &self,
    layers: &[Layer],  // Front-to-back ordered
    // ...
) {
    let mut occlusion = OcclusionTracker::new();

    for layer in layers {
        if layer.is_opaque && occlusion.is_occluded(&layer.bounds) {
            continue;  // Skip fully occluded opaque layer
        }

        // Render layer
        self.render_layer(layer, ...);

        if layer.is_opaque {
            occlusion.add_opaque(layer.bounds);
        }
    }
}
```

---

## Implementation Order Recommendation

1. **P1 (Bind Group Pooling)** - Lowest risk, immediate measurable benefit
2. **P2 (Damage-Aware Rendering)** - Builds on existing code, high impact for static UIs
3. **P4 (Texture Pool)** - Simple improvement, helps resize performance
4. **P3 (Late-Latching)** - More complex but critical for cursor responsiveness
5. **P5 (Async Pipelines)** - Nice-to-have, prevents edge-case stutter
6. **P6 (Culling/Stencil)** - Most complex, highest reward for OS shell use case

---

## Success Metrics

| Metric | Current | Target |
|--------|---------|--------|
| Blur enabled FPS (4K 240Hz) | ~170 | 200+ |
| Per-frame allocations | 4-6 | 0-1 |
| Input-to-display latency | ~16ms | <8ms |
| Resize stutter | Visible | None |
| Partial damage FPS gain | N/A | 2-3x for small changes |

---

## Files Modified Summary

| Phase | New Files | Modified Files |
|-------|-----------|----------------|
| P1 | `tests/performance_pooling.rs` | `blur.rs`, `blit.rs`, `text.rs`, `compositor/mod.rs` |
| P2 | `tests/damage_rendering.rs` | `compositor/mod.rs`, `damage.rs`, `backdrop_demo.rs` |
| P3 | `src/api/input.rs`, `examples/late_latch_demo.rs` | `sdf.rs`, `sdf.wgsl`, `renderer.rs`, `compositor/mod.rs` |
| P4 | - | `render_targets.rs` |
| P5 | `src/backend/pipelines/registry.rs` | `compositor/mod.rs`, `lib.rs` |
| P6 | `src/compositor/occlusion.rs` | `sdf.rs`, `compositor/mod.rs` |
