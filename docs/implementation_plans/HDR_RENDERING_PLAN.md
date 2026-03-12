# HDR Rendering Implementation Plan

> **Status:** NOT STARTED — `hdr` feature flag declared in Cargo.toml but ungated. **HIGH PRIORITY.**
>
> **Prerequisite:** None (all work is additive behind feature flag)
>
> **Primary consumer:** lumina-builder canvas (HDR image preview, color authoring)
>
> **Foundations in place:** `Color` type already stores f32 linear sRGB (values > 1.0 representable), sRGB↔linear conversions exist in shaders, `Rgba16Float` textures proven for normals. The pipeline just clamps everything to [0,1] and presents through 8-bit sRGB.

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

### Phase 1: HDR Intermediate Buffer

**Goal:** Composite in Rgba16Float internally so HDR values survive blending, even
if the final output is still SDR.

**Changes:**

| File | Change |
|------|--------|
| `src/backend/renderer.rs` | Gate intermediate texture format on `#[cfg(feature = "hdr")]` — use `Rgba16Float` instead of `Rgba8UnormSrgb` for the compositor's render targets |
| `src/backend/render_targets.rs` | Add `hdr_format()` helper that returns `Rgba16Float` when the feature is enabled |
| `src/backend/shaders/material.wgsl` | Remove the final `clamp(..., 0.0, 1.0)` calls at lines 1331, 1350, 1428 when rendering to float targets — clamp only in the tone-map pass |

**Key decision:** The intermediate buffer is always Rgba16Float when `hdr` is enabled,
regardless of whether the display supports HDR. This preserves precision for
tone mapping.

**Effort:** 4-6 hours

---

### Phase 2: Tone Mapping Pass

**Goal:** Full-screen post-process that maps linear HDR → display output.

**Design decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Default operator | ACES Filmic | Industry standard, good highlight rolloff, preserves saturation. Used by Unreal, Unity, Blender |
| Fallback operator | Reinhard (extended) | Simpler, useful for previewing raw dynamic range |
| API | Per-frame configurable | Builder needs to switch operators for preview; games may want artistic control |
| Exposure | Manual + auto-exposure option | Auto-exposure averages scene luminance; manual lets apps set a fixed EV |

**New shader:** `src/backend/shaders/tonemap.wgsl`

```wgsl
// Inputs: Rgba16Float source texture, exposure uniform, operator selector
// Output: Display-referred color (sRGB or PQ depending on swapchain)

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var source_sampler: sampler;

struct TonemapUniforms {
    exposure: f32,        // EV adjustment (default 0.0 = no change)
    operator: u32,        // 0 = ACES, 1 = Reinhard, 2 = Passthrough
    max_nits: f32,        // Display peak luminance (SDR: 80, HDR: 400-1000+)
    _padding: f32,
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

    /// Sets the tone mapping operator for this view's HDR content.
    /// Only meaningful when `hdr_content(true)` is set.
    pub fn tone_map(mut self, operator: ToneMapOperator) -> Self { ... }

    /// Sets the exposure adjustment in EV stops for this view's content.
    pub fn exposure(mut self, ev: f32) -> Self { ... }
}
```

**Compositor behavior:**
- Views without `hdr_content` render into the Rgba16Float intermediate but their
  values stay in [0,1] (standard UI).
- Views with `hdr_content` render without clamping.
- The tone-map pass runs once at the end of the frame, operating on the full
  composited intermediate.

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

## Open Questions

1. **Auto-exposure** — should Lumina provide a compute shader that averages scene
   luminance for auto-exposure, or leave this to applications?
2. **Wide gamut (P3/Rec.2020)** — the current color space is sRGB/Rec.709. Wide gamut
   is orthogonal to HDR but often requested alongside it. Could be a follow-up.
3. **Per-view tone mapping vs global** — the plan uses a single global tone-map pass.
   Per-view operators would require compositing into separate targets. Probably not
   worth the complexity for v1.
