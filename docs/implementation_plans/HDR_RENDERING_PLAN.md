# HDR Rendering Implementation Plan

> **Status:** ALL PHASES COMPLETE (branch `hdr-rendering`).
>
> **Prerequisite:** None (all work is additive behind feature flag)
>
> **Primary consumer:** lumina-builder canvas (HDR image preview, color authoring)
>
> **What's done:** Phase 1: Rgba16Float intermediate buffer. Phase 2: Tone mapping pass (ACES/Reinhard/Passthrough). Phase 3: HDR swapchain negotiation — auto-selects Rgba16Float > Rgb10a2Unorm > sRGB fallback. Phase 4: HDR image loading — `load_hdr()`/`load_exr()` decode via `image` crate, convert f32→f16, upload to Rgba16Float textures with float-space mipmaps. Phase 5: HDR-aware View API — `hdr_content(bool)` and `exposure(f32)` on Style/View, per-instance exposure via `exp2(ev)` in fragment shader at vertex attribute location 10, QuadInstance expanded to 112 bytes. All 2133 tests pass with `hdr` on.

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

### Phase 2: Tone Mapping Pass — COMPLETE

**Goal:** Full-screen post-process that maps linear HDR → display output.

**Design decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Default operator | ACES Filmic | Industry standard, good highlight rolloff, preserves saturation. Used by Unreal, Unity, Blender |
| Fallback operator | Reinhard (extended) | Simpler, useful for previewing raw dynamic range |
| API | Per-frame configurable | Builder needs to switch operators for preview; games may want artistic control |
| Exposure | Manual only | Applications drive `exposure_ev` dynamically if needed; auto-exposure is an app-level concern (see Resolved Questions) |

**Implementation:**

| File | Change |
|------|--------|
| `src/backend/shaders/tonemap.wgsl` | New shader: fullscreen tone mapping with ACES Filmic, Reinhard extended, and Passthrough operators. Exposure as `2^ev` multiply. `output_color_space` field reserved for future wide-gamut. |
| `src/backend/pipelines/tonemap.rs` | New `TonemapPipeline`: single bind group (texture + sampler + uniforms), isolated uniform buffer per frame, fullscreen triangle draw. `TonemapUniforms` (16 bytes, Pod/Zeroable). |
| `src/api/hdr.rs` | Public types: `ToneMapOperator` enum (AcesFilmic/Reinhard/Passthrough), `HdrConfig` struct (operator, exposure_ev, max_nits). |
| `src/backend/renderer.rs` | Replaced `hdr_output_blit: BlitPipeline` with `hdr_tonemap: TonemapPipeline` + `hdr_config: HdrConfig`. `Frame::present()` encodes tone mapping pass instead of plain blit. Added `set_hdr_config()`/`hdr_config()` methods. |

**Effort:** 6-8 hours

---

### Phase 3: HDR Swapchain Negotiation — COMPLETE

**Goal:** Request an HDR-capable surface format when the display supports it.

**Implementation:**

| File | Change |
|------|--------|
| `src/backend/render_targets.rs` | `negotiate_hdr_surface_format()`: prefers Rgba16Float > Rgb10a2Unorm > sRGB fallback. Returns `(surface_format, render_format, is_hdr)`. 5 unit tests covering all negotiation paths. |
| `src/backend/renderer.rs` | Surface format selection uses `negotiate_hdr_surface_format()` when `hdr` enabled. Added `hdr_surface: bool` field. Auto-configures `HdrConfig` to Passthrough on HDR surfaces. Added `supports_hdr()`, `surface_format()`, `peak_luminance_nits()` methods. Logs HDR detection at init. |

**Format preference order (HDR):**

| Priority | Format | Use case |
|----------|--------|----------|
| 1 | `Rgba16Float` | Full HDR — scRGB extended range, best precision |
| 2 | `Rgb10a2Unorm` | HDR10 — 10-bit, covers most HDR displays |
| 3 | `Bgra8UnormSrgb` | Fallback to SDR if no HDR format available |

**Effort:** 4-6 hours

---

### Phase 4: HDR Image Loading — COMPLETE

**Goal:** Load `.hdr` (Radiance RGBE) and `.exr` (OpenEXR) images into Rgba16Float textures.

**Implementation:**

| File | Change |
|------|--------|
| `Cargo.toml` | Added `half` dependency (optional). `hdr` feature now enables `image/hdr`, `image/exr`, and `dep:half`. |
| `src/backend/textures.rs` | Added `load_hdr()` / `load_exr()` (with `_with_options` variants) that decode via `image` crate, convert f32→f16 via `half` crate, and create `Rgba16Float` GPU textures. Added `generate_mipmaps_f16()` for float-space mipmap generation. Added `format` field to `ManagedTexture` so `update()`/`update_region()`/`resize()` handle both SDR and HDR textures correctly. 9 new unit tests covering f16 conversion, precision, HDR values, and error handling. |

**Key design decisions:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| f32→f16 conversion | `half` crate | Already a transitive dep (via naga). Pure Rust, WASM-compatible, correct IEEE 754 half-float. |
| Internal storage | `ManagedTexture.format` field | Allows `update()`, `update_region()`, and `resize()` to handle both SDR (4 bpp) and HDR (8 bpp) textures transparently. |
| Mipmap regeneration on update | SDR only | `update()` can't regenerate HDR mipmaps from raw f16 bytes without converting back to f32. HDR textures are typically static assets; mipmap regeneration on update is unnecessary. |
| API consistency | Same pattern as `load_png`/`load_png_with_options` | Simple version (no options) and version with `TextureOptions` for mipmaps. |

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

| Phase | Feature | Effort | Depends on | Status |
|-------|---------|--------|------------|--------|
| 1 | Rgba16Float intermediate | 4-6h | — | COMPLETE |
| 2 | Tone mapping pass | 6-8h | Phase 1 | COMPLETE |
| 3 | HDR swapchain negotiation | 4-6h | Phase 2 | COMPLETE |
| 4 | HDR image loading (.hdr, .exr) | 4-6h | Phase 1 | COMPLETE |
| 5 | HDR-aware View API | 4-6h | Phase 1, 2 | COMPLETE |
| **Total** | | **22-32h** | | |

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
