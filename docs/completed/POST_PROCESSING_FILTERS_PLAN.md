# Post-Processing Filters Implementation Plan

> **Status**: **COMPLETE for shipped scope** — **Phase 1** (compositor-level color matrix filters) merged (`57c2b25`); **Phase 2** superseded by `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §5; **Phase 3 blend modes** shipped (`8c88c734`, all 16 W3C Compositing & Blending Level 1 modes + `Additive`). Custom convolution kernels remain deferred/unbuilt.
> **Created**: December 2025
> **Estimated effort**: ~1400 lines total across 3 phases

## Overview

Add comprehensive post-processing filters to Lumina, matching the filter capabilities of CSS, Core Animation, Windows.UI.Composition, and Flutter. This is **not optional**—every major platform provides these features, and users expect them.

## Phase 1 — As-Built (2026-06-03)

Phase 1 landed as the colour-matrix foundation the layer-filter plan's Phase B
builds on. What shipped, including deviations from the design below:

- **Public API in `src/api/filter.rs` (as planned):** `Filter` (the colour ops),
  `ColorMatrix`, `FilterChain`, re-exported at the crate root. One correction to
  the design: `ColorMatrix` composition is a single `then(&self, next)` ("apply
  self first, then next"). The draft's `multiply` + `fold` pseudocode composed in
  the wrong order for CSS's left-to-right semantics; the order is now pinned by a
  non-commuting unit test. The luminance basis is unified to Rec.601
  `(0.213, 0.715, 0.072)` across saturate/grayscale/hue-rotate (the draft mixed
  BT.709 into saturate only).
- **Pipeline named `ColorMatrixPipeline` (`backend/pipelines/color_matrix.rs`),
  not `FilterPipeline`/`filter.rs`.** The layer-filter plan (§5) distinguishes the
  *colour-matrix pass* (a chain stage) from the *layer-filter pipeline* (Phase B);
  precise names avoid a later collision. Shader `shaders/color_matrix.wgsl`,
  single folded 4×4+bias pass, REPLACE blend, fresh per-encode bind groups (no
  pointer-keyed cache). Registered as `Pipeline::ColorMatrix` in the registry /
  `PipelineSet` / `CompositorResources`.
- **Whole-output integration is `Compositor::set_output_filter`, not
  `RenderRequest.filter`.** The live compositor has no single `RenderRequest`
  entry — apps render via `render_instances` / `render_with_auto_backdrop` /
  `render_clipped_quads`, each writing directly to the output. So the whole-frame
  filter is persistent compositor state
  (`set_output_filter(impl Into<FilterChain>)` / `clear_output_filter` / `output_filter`)
  applied at the real choke points: a wrapper over `render_with_instances` (covers
  `render_instances` + auto-backdrop) and the `render_clipped_quads` finalize. The
  scene is composited to an offscreen target, then one colour-matrix pass writes
  the graded result to the output. Format-safe (reuses `surface_format`, correct
  under HDR), zero-cost when unset.
- **Tests:** colour-matrix maths is unit-tested in `api/filter.rs`; the whole-frame
  pass has pixel-sampling GPU tests in `tests/visual/output_filter.rs` (grayscale
  neutralise + round-trip, invert per-channel linear-sum-to-1, the clipped path),
  chosen over stored-PNG goldens, which are GPU-environment sensitive here.
- **Not covered:** the low-level `render_to_view` entry (used by
  `OverlayCompositor`) does not yet apply the output filter; HDR is correct by
  construction but untested.
- **Superseded / corrected:** Phase 2 (`filter_cache.rs`, per-element filters) is
  replaced by the layer-filter pipeline (LAYER plan §5). The "Target Filters"
  table's `blur()` / `drop-shadow()` "already implemented" rows were wrong and are
  corrected below.

## Platform Comparison

Every OS compositor supports per-element post-processing:

| Platform | Per-Element Filters | Blend Modes | Animatable |
|----------|-------------------|-------------|------------|
| **CSS** | `filter` property | `mix-blend-mode` | Yes (transitions) |
| **Core Animation** | `CALayer.filters` | `compositingFilter` | Yes (implicit) |
| **Windows.UI.Composition** | Per-visual effects | CompositionBlendMode | Yes (animations) |
| **Flutter** | `ColorFiltered`, `ImageFiltered` | `BlendMode` enum | Yes (AnimatedWidget) |
| **Lumina** | ❌ Missing | ❌ Missing | ❌ Missing |

This plan closes these gaps across three phases.

## Implementation Phases

| Phase | Scope | Effort |
|-------|-------|--------|
| **Phase 1** | Compositor-level color matrix filters | ~760 lines |
| **Phase 2** | Per-element filters in Style API | ~340 lines |
| **Phase 3** | Blend modes + convolution filters | ~300 lines |

All three phases are **required** for platform parity.

---

## Target Filters

### Color Matrix Filters (Phase 1)

| Filter | CSS Syntax | Implementation |
|--------|-----------|----------------|
| `brightness()` | `filter: brightness(1.5)` | Color matrix: scale RGB |
| `contrast()` | `filter: contrast(1.2)` | Color matrix: scale around 0.5 |
| `saturate()` | `filter: saturate(0.5)` | Color matrix: luminance blend |
| `grayscale()` | `filter: grayscale(1.0)` | Color matrix: equal RGB weights |
| `sepia()` | `filter: sepia(1.0)` | Color matrix: warm tones |
| `hue-rotate()` | `filter: hue-rotate(90deg)` | Color matrix: rotation |
| `invert()` | `filter: invert(1.0)` | Color matrix: 1.0 - color |
| `opacity()` | `filter: opacity(0.5)` | Alpha multiply (already have) |
| `blur()` | `filter: blur(5px)` | ❌ Spatial, not a colour matrix — content blur via the layer pipeline (LAYER plan §5 / Phase B) |
| `drop-shadow()` | `filter: drop-shadow(...)` | ❌ Spatial, not the geometric SDF shadow — content drop-shadow via the layer pipeline (LAYER plan §5 / Phase C) |

### Per-Element Filters (Phase 2)

| Feature | CSS Equivalent | Use Cases |
|---------|---------------|-----------|
| `Style::filter()` | `filter: ...` | Disabled buttons, hover effects, card highlights |
| `Style::backdrop_filter()` | `backdrop-filter: ...` | Already have via backdrop blur |
| Filter inheritance | Cascading filters | Subtree-wide disabled state |

### Blend Modes & Convolution (Phase 3)

| Feature | CSS Equivalent | Implementation |
|---------|---------------|----------------|
| `multiply` | `mix-blend-mode: multiply` | Blend equation change |
| `screen` | `mix-blend-mode: screen` | Blend equation change |
| `overlay` | `mix-blend-mode: overlay` | Shader logic |
| `sharpen` | N/A (common in editors) | 3x3 convolution kernel |
| `emboss` | N/A | 3x3 convolution kernel |
| `edge-detect` | N/A | Sobel/Laplacian kernel |

---

## Architecture

### Two-Level Filter System

1. **Compositor-level filters** (Phase 1): Applied to entire rendered output
   - Use case: Disabled UI state, cinematic effects, accessibility
   - Implementation: `FilterPipeline` + `RenderRequest.filter`

2. **Per-element filters** (Phase 2): Applied to individual views
   - Use case: Per-card effects, hover states, disabled buttons
   - Implementation: `Style::filter()` + render graph integration
   - **This is how every OS does it. Not optional.**

## Implementation Strategy

### Core Insight: Color Matrix Covers 7/10 CSS Filters

A 5×4 color transformation matrix can implement brightness, contrast, saturate, grayscale, sepia, hue-rotate, and invert in a **single shader pass**:

```
[R']   [m00 m01 m02 m03] [R]   [b0]
[G'] = [m10 m11 m12 m13] [G] + [b1]
[B']   [m20 m21 m22 m23] [B]   [b2]
[A']   [m30 m31 m32 m33] [A]   [b3]
```

Chained filters = matrix multiplication (computed on CPU, single GPU pass).

---

## File Changes

### New Files

| File | Purpose | ~LOC |
|------|---------|------|
| `src/api/filter.rs` | Public Filter enum + builder | ~200 |
| `src/backend/shaders/filter.wgsl` | Color matrix shader | ~60 |
| `src/backend/pipelines/filter.rs` | FilterPipeline + presets | ~300 |

### Modified Files

| File | Changes |
|------|---------|
| `src/api/mod.rs` | Export filter module |
| `src/lib.rs` | Re-export Filter, FilterChain, ColorMatrix |
| `src/backend/pipelines/mod.rs` | Export FilterPipeline |
| `src/backend/pipelines/registry.rs` | Add Pipeline::Filter variant |
| `src/compositor/request.rs` | Add `filter: Option<&FilterChain>` to RenderRequest |
| `src/compositor/render.rs` | Apply filter as final pass |
| `src/compositor/compositor.rs` | Add FilterPipeline to CompositorResources |

---

## Detailed Implementation

### Step 1: Filter API (`src/api/filter.rs`)

```rust
/// A post-processing filter effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Filter {
    /// Adjusts brightness. 1.0 = unchanged, 0.0 = black, 2.0 = double.
    Brightness(f32),
    /// Adjusts contrast. 1.0 = unchanged, 0.0 = gray, 2.0 = high contrast.
    Contrast(f32),
    /// Adjusts saturation. 1.0 = unchanged, 0.0 = grayscale, 2.0 = vivid.
    Saturate(f32),
    /// Converts to grayscale. 0.0 = color, 1.0 = full grayscale.
    Grayscale(f32),
    /// Applies sepia tone. 0.0 = none, 1.0 = full sepia.
    Sepia(f32),
    /// Rotates hue. Value in degrees (0-360).
    HueRotate(f32),
    /// Inverts colors. 0.0 = normal, 1.0 = fully inverted.
    Invert(f32),
    /// Custom 5x4 color matrix.
    ColorMatrix(ColorMatrix),
}

impl Filter {
    /// Chain another filter after this one.
    /// Filters are combined into a single GPU pass via matrix multiplication.
    pub fn then(self, next: Filter) -> FilterChain {
        FilterChain::new(self).then(next)
    }

    /// Convert this filter to its color matrix representation.
    pub fn to_color_matrix(&self) -> ColorMatrix {
        match self {
            Filter::Brightness(v) => ColorMatrix::brightness(*v),
            Filter::Contrast(v) => ColorMatrix::contrast(*v),
            // ... etc
        }
    }

    // Common presets
    pub fn disabled() -> FilterChain {
        Filter::Grayscale(0.8).then(Filter::Brightness(0.7))
    }

    pub fn cinematic() -> FilterChain {
        Filter::Contrast(1.15)
            .then(Filter::Saturate(1.2))
            .then(Filter::Sepia(0.1))
    }

    pub fn high_contrast() -> FilterChain {
        Filter::Contrast(1.5).then(Filter::Saturate(1.3))
    }
}

/// A chain of filters applied in sequence (internal, usually constructed via Filter::then).
#[derive(Debug, Clone)]
pub struct FilterChain {
    filters: Vec<Filter>,
}

impl FilterChain {
    fn new(first: Filter) -> Self {
        Self { filters: vec![first] }
    }

    /// Chain another filter.
    pub fn then(mut self, next: Filter) -> Self {
        self.filters.push(next);
        self
    }

    /// Computes the combined color matrix for all filters.
    /// Chained filters are multiplied together (single GPU pass).
    pub fn to_color_matrix(&self) -> ColorMatrix {
        self.filters.iter()
            .map(|f| f.to_color_matrix())
            .fold(ColorMatrix::identity(), |acc, m| acc.multiply(&m))
    }
}

/// 5x4 color transformation matrix (4x4 transform + offset).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorMatrix {
    /// Row-major 4x4 matrix coefficients
    pub matrix: [[f32; 4]; 4],
    /// Offset/bias added after matrix multiply
    pub offset: [f32; 4],
}
```

### Step 2: Color Matrix Math (`src/api/filter.rs` continued)

```rust
impl ColorMatrix {
    pub fn identity() -> Self {
        Self {
            matrix: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    pub fn brightness(amount: f32) -> Self {
        Self {
            matrix: [
                [amount, 0.0, 0.0, 0.0],
                [0.0, amount, 0.0, 0.0],
                [0.0, 0.0, amount, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    pub fn contrast(amount: f32) -> Self {
        let t = (1.0 - amount) * 0.5;
        Self {
            matrix: [
                [amount, 0.0, 0.0, 0.0],
                [0.0, amount, 0.0, 0.0],
                [0.0, 0.0, amount, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [t, t, t, 0.0],
        }
    }

    pub fn saturate(amount: f32) -> Self {
        // ITU-R BT.709 luminance weights
        let (lr, lg, lb) = (0.2126, 0.7152, 0.0722);
        let s = amount;
        let is = 1.0 - s;
        Self {
            matrix: [
                [lr * is + s, lg * is, lb * is, 0.0],
                [lr * is, lg * is + s, lb * is, 0.0],
                [lr * is, lg * is, lb * is + s, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    pub fn grayscale(amount: f32) -> Self {
        Self::saturate(1.0 - amount)
    }

    pub fn sepia(amount: f32) -> Self {
        let s = amount;
        let is = 1.0 - s;
        Self {
            matrix: [
                [is + s * 0.393, s * 0.769, s * 0.189, 0.0],
                [s * 0.349, is + s * 0.686, s * 0.168, 0.0],
                [s * 0.272, s * 0.534, is + s * 0.131, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    pub fn hue_rotate(degrees: f32) -> Self {
        let rad = degrees.to_radians();
        let cos = rad.cos();
        let sin = rad.sin();
        Self {
            matrix: [
                [0.213 + cos * 0.787 - sin * 0.213,
                 0.715 - cos * 0.715 - sin * 0.715,
                 0.072 - cos * 0.072 + sin * 0.928, 0.0],
                [0.213 - cos * 0.213 + sin * 0.143,
                 0.715 + cos * 0.285 + sin * 0.140,
                 0.072 - cos * 0.072 - sin * 0.283, 0.0],
                [0.213 - cos * 0.213 - sin * 0.787,
                 0.715 - cos * 0.715 + sin * 0.715,
                 0.072 + cos * 0.928 + sin * 0.072, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [0.0; 4],
        }
    }

    pub fn invert(amount: f32) -> Self {
        let s = 1.0 - 2.0 * amount;
        Self {
            matrix: [
                [s, 0.0, 0.0, 0.0],
                [0.0, s, 0.0, 0.0],
                [0.0, 0.0, s, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
            offset: [amount, amount, amount, 0.0],
        }
    }

    /// Multiplies two matrices (for chaining filters).
    pub fn multiply(&self, other: &Self) -> Self {
        // Standard 4x4 matrix multiplication + offset handling
        // new_offset = self.matrix * other.offset + self.offset
        // ...
    }

    /// Returns true if this is the identity matrix (no transformation).
    pub fn is_identity(&self) -> bool {
        *self == Self::identity()
    }
}
```

### Step 3: Filter Shader (`src/backend/shaders/filter.wgsl`)

```wgsl
struct FilterUniforms {
    // 4x4 color transformation matrix (row-major)
    matrix_row0: vec4<f32>,
    matrix_row1: vec4<f32>,
    matrix_row2: vec4<f32>,
    matrix_row3: vec4<f32>,
    // Offset/bias vector
    offset: vec4<f32>,
    // Reserved for future use
    _padding: vec3<f32>,
    flags: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: FilterUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    // Full-screen triangle
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

@fragment
fn fs_color_matrix(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);

    // Apply 4x4 color matrix transformation
    let matrix = mat4x4<f32>(
        uniforms.matrix_row0,
        uniforms.matrix_row1,
        uniforms.matrix_row2,
        uniforms.matrix_row3,
    );

    var result = matrix * color + uniforms.offset;
    result = clamp(result, vec4<f32>(0.0), vec4<f32>(1.0));

    return result;
}
```

### Step 4: Filter Pipeline (`src/backend/pipelines/filter.rs`)

```rust
use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use bytemuck::{Pod, Zeroable};
use crate::api::filter::ColorMatrix;

/// Uniform data for filter operations.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct FilterUniforms {
    pub matrix_row0: [f32; 4],
    pub matrix_row1: [f32; 4],
    pub matrix_row2: [f32; 4],
    pub matrix_row3: [f32; 4],
    pub offset: [f32; 4],
    pub _padding: [f32; 3],
    pub flags: f32,
}

impl Default for FilterUniforms {
    fn default() -> Self {
        Self::from_color_matrix(&ColorMatrix::identity())
    }
}

impl FilterUniforms {
    pub fn from_color_matrix(matrix: &ColorMatrix) -> Self {
        Self {
            matrix_row0: matrix.matrix[0],
            matrix_row1: matrix.matrix[1],
            matrix_row2: matrix.matrix[2],
            matrix_row3: matrix.matrix[3],
            offset: matrix.offset,
            _padding: [0.0; 3],
            flags: 0.0,
        }
    }
}

/// Parameters for a filter apply operation.
pub struct FilterParams<'a> {
    /// Source texture view to read from.
    pub source: &'a wgpu::TextureView,
    /// Target texture view to write to.
    pub target: &'a wgpu::TextureView,
    /// Color matrix transformation to apply.
    pub matrix: &'a ColorMatrix,
    /// Whether to clear the target before applying filter.
    pub clear: bool,
}

/// Pipeline for applying color matrix filters.
///
/// **WARNING: Do NOT use pointer-based bind group caching.**
///
/// An earlier version of the blur pipelines cached bind groups keyed by
/// `texture_view as *const _ as usize`. This is unsound when callers pass
/// stack-local clones of texture views: consecutive calls for different
/// regions reuse the same stack address, causing the cache to return a
/// stale bind group pointing to the wrong texture array layer. This caused
/// multi-stratum backdrop blur to read stratum 0's data for stratum 1.
///
/// Instead, create fresh bind groups per encode call. Bind group creation
/// is cheap in wgpu (small descriptor struct allocation). Only cache bind
/// groups when the texture views have stable, unique addresses (e.g.,
/// references into a long-lived Vec that doesn't reallocate).
pub struct FilterPipeline {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    texture_bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl FilterPipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        // Create shader module from filter.wgsl
        // Create uniform buffer
        // Create bind group layouts (group 0: uniforms, group 1: texture+sampler)
        // Create pipeline with fs_color_matrix entry point
        // Create sampler (linear filtering)
        // ... (follows BlitPipeline pattern exactly)
    }

    /// Creates a fresh bind group for the source texture view.
    ///
    /// Always creates a new bind group rather than caching by pointer
    /// address — see struct-level doc comment for the rationale.
    fn create_source_bind_group(
        &self,
        device: &wgpu::Device,
        texture_view: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Filter Source Bind Group"),
            layout: &self.texture_bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(texture_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        })
    }

    /// Updates the uniform buffer.
    pub fn update_uniforms(&self, queue: &wgpu::Queue, uniforms: &FilterUniforms) {
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(uniforms));
    }

    /// Encodes a filter apply pass.
    pub fn encode_apply(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        params: &FilterParams<'_>,
    ) {
        let uniforms = FilterUniforms::from_color_matrix(params.matrix);
        self.update_uniforms(queue, &uniforms);

        let bind_group = self.get_or_create_bind_group(device, params.source);

        let load_op = if params.clear {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        };

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Filter Apply Pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: params.target,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: load_op,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.uniform_bind_group, &[]);
        pass.set_bind_group(1, &*bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}
```

### Step 5: Compositor Integration

**In `src/compositor/request.rs`:**

```rust
use crate::api::filter::FilterChain;

pub struct RenderRequest<'a> {
    // ... existing fields ...

    /// Optional post-processing filter chain applied to final output.
    ///
    /// When `Some`, the filter is applied as the final pass after all
    /// other rendering (shapes, text, backdrop blur) is complete.
    /// Chained filters are combined into a single GPU pass.
    pub filter: Option<&'a FilterChain>,
}
```

**In `src/compositor/render.rs`:**

```rust
fn render_impl(&self, ..., request: &RenderRequest) {
    // ... existing render passes (SDF, blur, material, text) ...

    // Final pass: Apply filter if specified
    if let Some(filter_chain) = request.filter {
        let matrix = filter_chain.to_color_matrix();
        if !matrix.is_identity() {
            // Need intermediate texture if rendering directly to swapchain
            self.resources.filter_pipeline.encode_apply(
                encoder,
                queue,
                device,
                &scene_view,      // Source: rendered scene
                request.output,   // Target: final output
                &matrix,
            );
        }
    }
}
```

### Step 6: Pipeline Registration

**In `src/backend/pipelines/registry.rs`:**

```rust
pub enum Pipeline {
    Sdf,
    Text,
    StyledText,
    VibrantText,
    Blur,
    Kawase,
    DualFilter,
    Blit,
    Material,
    Filter,  // NEW
    #[cfg(feature = "text-sdf")]
    SdfText,
}
```

**In `src/compositor/compositor.rs`:**

```rust
pub struct CompositorResources {
    // ... existing fields ...
    pub filter_pipeline: FilterPipeline,
}
```

---

## Usage Examples

### Basic Usage

```rust
use lumina::{Filter, FilterChain, RenderRequest};

// Single filter - use Filter directly
let grayscale = Filter::Grayscale(1.0);

// Multiple filters - chain them
let filter = Filter::Grayscale(1.0)
    .then(Filter::Brightness(0.8));

compositor.render(&device, &queue, RenderRequest {
    encoder: &mut encoder,
    output: &view,
    quads: &quads,
    filter: Some(&filter),
    ..Default::default()
});
```

### Chained Filters (CSS-style)

```rust
// Equivalent to: filter: brightness(1.2) contrast(1.1) saturate(1.3);
let filter = Filter::Brightness(1.2)
    .then(Filter::Contrast(1.1))
    .then(Filter::Saturate(1.3));
```

### Common Presets

```rust
// Built-in presets for common patterns
let disabled = Filter::disabled();      // grayscale(0.8) brightness(0.7)
let cinematic = Filter::cinematic();    // contrast(1.15) saturate(1.2) sepia(0.1)
let high_contrast = Filter::high_contrast();  // For accessibility
```

### Custom Filter Chain

```rust
// For complex custom effects, build explicitly
let custom = Filter::Contrast(1.15)
    .then(Filter::Saturate(1.2))
    .then(Filter::Sepia(0.1));
```

---

## Testing Strategy

### Unit Tests (`src/api/filter.rs`)

1. **Identity matrix** - `ColorMatrix::identity()` produces no change
2. **Matrix multiplication** - Verify associativity and correctness
3. **Preset values** - Each filter preset produces expected matrix coefficients
4. **Chain compilation** - Multiple filters combine correctly

### Golden Image Tests (`tests/`)

1. `filter_brightness_test.rs` - Compare output with known-good reference
2. `filter_grayscale_test.rs` - Verify grayscale conversion
3. `filter_chain_test.rs` - Verify chained filters match CSS output
4. `filter_sepia_test.rs` - Verify warm tone effect

### Performance Tests

1. **Single-pass verification** - Confirm chained filters don't add GPU passes
2. **Matrix compilation benchmark** - Should be <1μs for typical chains
3. **Filter overhead** - Measure GPU time added by filter pass

---

## Phase 2: Per-Element Filters

**This is not optional.** Every major platform supports per-element filters:

### API Design

```rust
// Apply filter to an element (like CSS filter property)
view.style()
    .filter(Filter::disabled())  // Use preset

// Or build inline
view.style()
    .filter(
        Filter::Grayscale(0.8)
            .then(Filter::Brightness(0.7))
    )

// Backdrop filter uses existing blur API (already implemented)
// This is NOT a color matrix filter - it's the backdrop blur system
view.style()
    .backdrop_blur(10.0)  // Existing API, not part of Filter enum
```

### Render Graph Integration

Per-element filters require rendering filtered elements to intermediate textures:

1. **Dirty tracking**: Only re-render elements whose filters changed
2. **Texture caching**: Reuse intermediate textures across frames
3. **Batching**: Group elements with identical filters
4. **Inheritance**: Child elements inherit parent filters (like CSS)

### Implementation Files

| File | Changes | ~LOC |
|------|---------|------|
| `src/api/style.rs` | Add `filter()`, `filters()` methods | ~40 |
| `src/layout/view_tree.rs` | Track filter state per node | ~60 |
| `src/compositor/render.rs` | Per-element filter pass scheduling | ~150 |
| `src/compositor/filter_cache.rs` | Intermediate texture management | ~90 |
| **Total** | | **~340** |

---

## Phase 3: Blend Modes & Convolution

### Blend Modes

CSS `mix-blend-mode` equivalent. These are GPU blend equation changes, not shaders:

```rust
// Each element has exactly ONE blend mode (like CSS)
overlay_image.style()
    .blend_mode(BlendMode::Multiply)

// Common use case: photo overlay effects
photo_filter.style()
    .blend_mode(BlendMode::Overlay)
    .opacity(0.5)
```

| Mode | Blend Equation |
|------|---------------|
| `Multiply` | `src * dst` |
| `Screen` | `1 - (1-src) * (1-dst)` |
| `Overlay` | Conditional multiply/screen based on dst |
| `Darken` | `min(src, dst)` |
| `Lighten` | `max(src, dst)` |

### Convolution Filters

3x3 kernel convolution for sharpen, emboss, edge detection. These are separate from color matrix filters because they sample neighboring pixels:

```rust
// Convolution filters are in a separate enum
view.style()
    .convolution(Convolution::Sharpen(0.5))

// Can combine with color matrix filters
view.style()
    .filter(Filter::Brightness(1.1))
    .convolution(Convolution::Sharpen(0.3))
```

| Filter | Kernel |
|--------|--------|
| Sharpen | `[0,-1,0; -1,5,-1; 0,-1,0]` |
| Emboss | `[-2,-1,0; -1,1,1; 0,1,2]` |
| Edge (Sobel) | Horizontal + vertical gradient |

### Animation Support

Filters integrate with the existing animation system (Phase 10):

```rust
use std::time::Duration;

// Animate filter intensity
let animation = Animation::new()
    .from(Filter::Grayscale(0.0))
    .to(Filter::Grayscale(1.0))
    .duration(Duration::from_millis(300))
    .easing(Easing::EASE_OUT);

view.style()
    .filter(animation.current_value())

// Or use the declarative transition API
view.style()
    .filter(Filter::disabled())
    .transition(Property::Filter, Duration::from_millis(300))
```

### Implementation Files

| File | Changes | ~LOC |
|------|---------|------|
| `src/api/blend.rs` | BlendMode enum | ~60 |
| `src/backend/shaders/convolution.wgsl` | 3x3 kernel shader | ~80 |
| `src/backend/pipelines/convolution.rs` | ConvolutionPipeline | ~100 |
| `src/api/animation.rs` | Filter animation support | ~60 |
| **Total** | | **~300** |

---

## Estimated Effort (All Phases)

| Phase | Component | Lines | Complexity |
|-------|-----------|-------|------------|
| **1** | API (`src/api/filter.rs`) | ~200 | Low |
| **1** | Shader (`filter.wgsl`) | ~60 | Low |
| **1** | Pipeline (`filter.rs`) | ~300 | Medium |
| **1** | Compositor integration | ~50 | Low |
| **1** | Tests | ~150 | Low |
| **2** | Style API + render graph | ~340 | Medium |
| **3** | Blend modes + convolution | ~300 | Medium |
| | **Total** | **~1400** | **Medium** |

---

## Competitive Position

With all three phases complete, Lumina achieves **platform parity**:

| Feature | CSS | Core Animation | WinUI | Flutter | Lumina |
|---------|-----|----------------|-------|---------|--------|
| Color matrix filters | ✅ | ✅ | ✅ | ✅ | ✅ Phase 1 |
| Per-element filters | ✅ | ✅ | ✅ | ✅ | ✅ Phase 2 |
| Blend modes | ✅ | ✅ | ✅ | ✅ | ✅ Phase 3 |
| Backdrop blur | ✅ | ✅ | ✅ | ❌ | ✅ Already |
| Animatable | ✅ | ✅ | ✅ | ✅ | ✅ Phase 3 |

This is **required infrastructure**, not a competitive advantage—it's table stakes for a modern compositor.
