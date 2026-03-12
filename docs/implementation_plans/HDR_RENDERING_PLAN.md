# HDR Rendering Implementation Plan

> **Status:** Phase 1 COMPLETE (branch `hdr-rendering`). Phases 2-5 NOT STARTED.
>
> **Prerequisite:** None (all work is additive behind feature flag)
>
> **Primary consumer:** lumina-builder canvas (HDR image preview, color authoring)
>
> **What's done:** Rgba16Float intermediate buffer behind `hdr` feature flag. All compositor pipelines and render targets use Rgba16Float internally. Removed 6 redundant fragment output clamps from blit.wgsl and material.wgsl. HDR intermediate + final blit to sRGB swapchain in Renderer. Resize handling. All 2077 unit tests pass with both `hdr` on and off. Zero cost when feature is disabled.

---

## Motivation

Lumina's `Color` type already stores f32 linear sRGB with values > 1.0 representable,
but the rendering pipeline clamps everything to [0,1] at the shader output and presents
through an 8-bit sRGB swapchain. This means HDR content (`.hdr`, `.exr` images, emissive
UI elements) is silently clipped.

A visual UI builder needs HDR support for two reasons:

1. **Canvas preview** — users designing media apps, photo editors, or game HUIs need to
   load HDR assets and see them with proper tone mapping, not washed-out clamps.
2. **OLED/HDR display utilization** — modern OLED panels support extended brightness;
   UI elements like accent highlights or status indicators can use controlled
   super-white values for emphasis without blowing out.

The approach: keep the UI chrome in SDR range (widgets, panels, text), composite HDR
content on the canvas at full range, and tone-map at the final output stage.

---

## Architecture Overview

```
┌─────────────────────────────────────────────────────┐
│  Application                                        │
│  ┌───────────────┐  ┌────────────────────────────┐  │
│  │ UI Chrome      │  │ Canvas (HDR content)       │  │
│  │ [0,1] SDR      │  │ [0,∞) linear sRGB         │  │
│  └───────┬───────┘  └───────────┬────────────────┘  │
│          └──────────┬───────────┘                    │
│                     ▼                                │
│  ┌──────────────────────────────────────────────┐   │
│  │  Compositor (Rgba16Float intermediate)        │   │
│  │  Composites all layers in linear HDR space    │   │
│  └──────────────────────┬───────────────────────┘   │
│                         ▼                            │
│  ┌──────────────────────────────────────────────┐   │
│  │  Tone Mapping Pass                            │   │
│  │  Maps [0,∞) → display range                   │   │
│  │  ● SDR display: ACES/Reinhard → [0,1] sRGB   │   │
│  │  ● HDR display: PQ/scRGB passthrough          │   │
│  └──────────────────────┬───────────────────────┘   │
│                         ▼                            │
│  ┌──────────────────────────────────────────────┐   │
│  │  Swapchain                                    │   │
│  │  ● SDR: Bgra8UnormSrgb (unchanged)           │   │
│  │  ● HDR: Rgba16Float / Bgra8UnormSrgb+scRGB   │   │
│  └──────────────────────────────────────────────┘   │
└─────────────────────────────────────────────────────┘
```

---

## Implementation Phases

### Phase 1: HDR Intermediate Buffer — COMPLETE

**Goal:** Composite in Rgba16Float internally so HDR values survive blending, even
if the final output is still SDR.

**Implementation (commit `eb304de` on `hdr-rendering`):**

| File | Change |
|------|--------|
| `src/backend/render_targets.rs` | Added `compositor_format()` — returns `Rgba16Float` when `hdr` feature is on, surface format otherwise |
| `src/backend/renderer.rs` | Compositor initialized with `compositor_format()`. Added `hdr_intermediate` (Rgba16Float render target) and `hdr_output_blit` (BlitPipeline with surface format). `Frame::present()` routes all rendering to intermediate, then blits to swapchain. Resize recreates intermediate. |
| `src/backend/shaders/blit.wgsl` | Removed 3 redundant output clamps (`fs_copy`, `fs_composite`, `fs_masked_blit`) — unconditional, hardware auto-clamps on 8-bit targets |
| `src/backend/shaders/material.wgsl` | Removed 3 redundant output clamps (`fs_material`, `fs_copy`, `fs_material_temporal`) — same rationale |

**Architecture:** All pipelines render to the Rgba16Float intermediate. A final blit copies
intermediate → sRGB swapchain (hardware applies linear→sRGB gamma and clamps automatically).
This final blit becomes the tone-mapping pass insertion point in Phase 2.

---

### Phase 2: Tone Mapping Pass

**Goal:** Full-screen post-process that maps linear HDR → display output.

**Design decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Default operator | ACES Filmic | Industry standard, good highlight rolloff, preserves saturation. Used by Unreal, Unity, Blender |
| Fallback operator | Reinhard (extended) | Simpler, useful for previewing raw dynamic range |
| API | Per-frame configurable | Builder needs to switch operators for preview; games may want artistic control |
| Exposure | Manual only | Applications drive `exposure_ev` dynamically if needed; auto-exposure is an app-level concern (see Resolved Questions) |

**New shader:** `src/backend/shaders/tonemap.wgsl`

```wgsl
// Inputs: Rgba16Float source texture, exposure uniform, operator selector
// Output: Display-referred color (sRGB or PQ depending on swapchain)

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

struct TonemapUniforms {
    exposure: f32,            // EV adjustment (default 0.0 = no change)
    operator: u32,            // 0 = ACES, 1 = Reinhard, 2 = Passthrough
    max_nits: f32,            // Display peak luminance (SDR: 80, HDR: 400-1000+)
    output_color_space: u32,  // 0 = sRGB (default), 1 = Display-P3, 2 = Rec.2020 (reserved)
}
@group(0) @binding(2) var<uniform> uniforms: TonemapUniforms;

fn aces_filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return saturate((x * (a * x + b)) / (x * (c * x + d) + e));
}

fn reinhard_extended(x: vec3<f32>, max_white: f32) -> vec3<f32> {
    let numerator = x * (1.0 + x / (max_white * max_white));
    return numerator / (1.0 + x);
}
```

**Rust API:**

```rust
/// Tone mapping operator for HDR → display conversion.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ToneMapOperator {
    /// ACES Filmic — cinematic highlight rolloff. Default.
    #[default]
    AcesFilmic,
    /// Reinhard (extended) — softer, preserves more highlight detail.
    Reinhard,
    /// Passthrough — no tone mapping (for HDR displays with PQ/scRGB).
    Passthrough,
}

/// HDR rendering configuration.
pub struct HdrConfig {
    pub operator: ToneMapOperator,
    /// Exposure value adjustment in EV stops. 0.0 = no change.
    pub exposure_ev: f32,
    /// Display peak luminance in nits. SDR = 80.0, typical HDR = 400-1000.
    pub max_nits: f32,
}
```

**Effort:** 6-8 hours

---

### Phase 3: HDR Swapchain Negotiation

**Goal:** Request an HDR-capable surface format when the display supports it.

**Changes to `src/backend/renderer.rs`:**

```rust
// Current (SDR only):
let surface_format = surface_caps.formats.iter()
    .find(|f| f.is_srgb())
    .copied()
    .unwrap_or(surface_caps.formats[0]);

// New (HDR-aware):
#[cfg(feature = "hdr")]
let surface_format = negotiate_surface_format(&surface_caps);

#[cfg(not(feature = "hdr"))]
let surface_format = surface_caps.formats.iter()
    .find(|f| f.is_srgb())
    .copied()
    .unwrap_or(surface_caps.formats[0]);
```

**Format preference order (HDR):**

| Priority | Format | Use case |
|----------|--------|----------|
| 1 | `Rgba16Float` | Full HDR — scRGB extended range, best precision |
| 2 | `Rgb10a2Unorm` | HDR10 — 10-bit, covers most HDR displays |
| 3 | `Bgra8UnormSrgb` | Fallback to SDR if no HDR format available |

**Platform notes:**
- macOS: `Rgba16Float` supported via Metal EDR (Extended Dynamic Range)
- Windows: `Rgba16Float` for scRGB, `Rgb10a2Unorm` for HDR10
- Linux/Wayland: `Rgb10a2Unorm` support varies; Vulkan HDR extensions needed
- Web/WebGPU: `Rgba16Float` canvas support is experimental

**New API on Renderer:**

```rust
impl Renderer {
    /// Returns true if the current surface supports HDR output.
    pub fn supports_hdr(&self) -> bool { ... }

    /// Returns the active surface format.
    pub fn surface_format(&self) -> wgpu::TextureFormat { ... }

    /// Returns the display's estimated peak luminance in nits.
    /// Falls back to 80.0 (SDR) if unknown.
    pub fn peak_luminance_nits(&self) -> f32 { ... }
}
```

**Effort:** 4-6 hours

---

### Phase 4: HDR Image Loading

**Goal:** Load `.hdr` (Radiance RGBE) and `.exr` (OpenEXR) images into Rgba16Float textures.

**Changes:**

| File | Change |
|------|--------|
| `Cargo.toml` | Add `image` features: `"hdr"`, `"openexr"` behind the `hdr` cargo feature |
| `src/backend/textures.rs` | Add `load_hdr()` / `load_exr()` that create `Rgba16Float` textures instead of `Rgba8UnormSrgb` |

**Cargo.toml change:**

```toml
[dependencies]
image = { version = "0.25.9", default-features = false, features = ["png"] }

[features]
hdr = ["image/hdr", "image/openexr"]
```

**API:**

```rust
impl TextureStore {
    /// Loads an HDR image (.hdr Radiance format) into a Rgba16Float texture.
    /// Returns the texture handle and dimensions.
    #[cfg(feature = "hdr")]
    pub fn load_hdr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: &str,
    ) -> Result<TextureHandle, TextureError> { ... }

    /// Loads an OpenEXR image into a Rgba16Float texture.
    #[cfg(feature = "hdr")]
    pub fn load_exr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        bytes: &[u8],
        label: &str,
    ) -> Result<TextureHandle, TextureError> { ... }
}
```

**Texture format:**
- HDR images decode to `Vec<f32>` (4 channels) via the `image` crate
- Written to `Rgba16Float` GPU texture (f16 is sufficient for display, saves VRAM vs f32)
- Mipmaps generated in float space to avoid banding in dark gradients

**Effort:** 4-6 hours

---

### Phase 5: HDR-Aware View API

**Goal:** Let applications mark views as HDR content regions and configure tone mapping.

**New View methods:**

```rust
impl View {
    /// Marks this view as containing HDR content.
    /// The compositor will preserve values > 1.0 and apply tone mapping
    /// at the final output stage rather than clamping.
    pub fn hdr_content(mut self, enabled: bool) -> Self { ... }

    /// Per-view exposure adjustment in EV stops, applied as a pre-multiply
    /// before the global tone-map pass. 0.0 = no change.
    ///
    /// This is a creative offset — the global `HdrConfig::exposure_ev` sets
    /// the baseline, and this shifts relative to it.
    pub fn exposure(mut self, ev: f32) -> Self { ... }
}
```

**Compositor behavior:**
- Views without `hdr_content` render into the Rgba16Float intermediate but their
  values stay in [0,1] (standard UI).
- Views with `hdr_content` render without clamping.
- Per-view `exposure()` is applied as `color *= pow(2.0, ev)` in the fragment shader,
  before compositing into the intermediate buffer. This is a scalar multiply — no
  separate render targets needed.
- The tone-map pass runs once at the end of the frame, operating on the full
  composited intermediate. The operator is controlled globally via `HdrConfig`.

**Why no per-view tone mapping operator?** Per-view operators would require
compositing into separate render targets (one per unique operator), breaking the
single-pass model. The use case is narrow — switching operators between app scenes
is common, but within a single frame is not. Per-view *exposure* covers the real
need (relative brightness control) without architectural cost.

**Effort:** 4-6 hours

---

## Summary

| Phase | Feature | Effort | Depends on |
|-------|---------|--------|------------|
| 1 | Rgba16Float intermediate | 4-6h | — |
| 2 | Tone mapping pass | 6-8h | Phase 1 |
| 3 | HDR swapchain negotiation | 4-6h | Phase 2 |
| 4 | HDR image loading (.hdr, .exr) | 4-6h | Phase 1 |
| 5 | HDR-aware View API | 4-6h | Phase 1, 2 |
| **Total** | | **22-32h** | |

Phases 3 and 4 can be done in parallel after Phase 1. Phase 5 can start after
Phase 2 lands.

---

## What Doesn't Change

- **lumina-ui widgets** — all theme colors stay in [0,1] SDR range. The `Theme` trait
  uses f32 already so it's forward-compatible, but widget chrome never needs values > 1.0.
- **Color type** — already f32 linear sRGB, no changes needed.
- **Non-HDR rendering** — when `hdr` feature is disabled, the pipeline is identical to
  today. Zero runtime cost.

## Resolved Questions

### 1. Auto-Exposure: Application-Level (Not Lumina)

**Decision:** Don't build it. Provide manual `exposure_ev` only.

**Rationale:** Lumina is a compositor, not a post-processing engine. Auto-exposure
is a creative/application-level decision — a photo editor, a game HUD, and an OS
shell all want fundamentally different exposure behavior. No compute shader
infrastructure exists today, and adding one solely for auto-exposure would mean
building compute pipeline management, shader compilation paths, and buffer readback
for a feature most users won't need.

Applications that want auto-exposure can compute luminance averages (via readback,
histogram, or heuristic) and feed the result into `HdrConfig::exposure_ev`. The
boundary stays clean. If demand emerges later, a `lumina-postfx` crate could add
compute-based auto-exposure without any API changes to the core.

### 2. Wide Gamut (P3/Rec.2020): Deferred, Extension Point Reserved

**Decision:** Defer implementation. Reserve `output_color_space` field in
`TonemapUniforms` now (default 0 = sRGB, hardcoded in shader).

**Rationale:** The `Color` type already stores unclamped f32 linear sRGB. Display-P3
values outside the sRGB gamut are representable in this space (e.g., P3 red =
approximately `Color { r: 1.093, g: -0.227, b: -0.150, a: 1.0 }` in sRGB linear
coordinates). The real work for wide gamut is in the output conversion — a 3x3
matrix multiply in the tone-map shader, trivial to add once tone mapping exists.

By adding the reserved `output_color_space` field now, we avoid a breaking shader
uniform change later. When P3/Rec.2020 output support lands, it's a shader-only
change with no API modifications needed.

### 3. Per-View Tone Mapping: Global Only, Per-View Exposure as Pre-Multiply

**Decision:** Single global tone-map pass. Per-view `exposure()` as a pre-multiply
in the fragment shader. No per-view operator selection.

**Rationale:** Per-view tone mapping operators would require compositing into
separate render targets (one per unique operator/exposure combination), breaking
the single-pass compositor model. The use case is narrow — switching operators
between app scenes is common, but within a single frame is not.

Per-view exposure is the real need, and it's solved cheaply: `color *= pow(2.0, ev)`
as a scalar multiply in the fragment shader before compositing. This gives views
relative brightness control without any architectural cost. The global `HdrConfig`
on the Renderer controls the operator and baseline exposure for the frame.
