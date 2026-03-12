# Adaptive Vibrancy System

**Status:** Complete (15.1-15.6)
**Prerequisites:** Phases 1-6, 8-10, 14 (all complete)
**Estimated effort:** ~16 hours (~2 days focused work)
**Target users:** Game developers (HUD), AR/VR apps, data visualization over user content

---

## Overview

Extends the existing vibrancy system with adaptive features for dynamic backdrops. The key additions are:

1. **Multi-scale sampling** - Neighborhood analysis instead of single-pixel decisions
2. **Temporal coherence** - Blend with previous frame to eliminate flicker
3. **Multiple blend modes** - Auto, Lighten, Darken, Overlay, SoftLight
4. **Border blend control** - Adjustable edge sharpness

**Design principle:** All new features are additive. Users who don't need adaptive vibrancy pay nothing—just `adaptive: None` (the default).

---

## Implementation Phases

### Phase 15.1: API Types & Configuration ✓
**Status:** Complete (commit 47195d4)
**Effort:** ~2 hours
**Files:** `src/compositor/config.rs`, `src/compositor/mod.rs`, `src/lib.rs`

#### Implemented

- `VibrancyBlendMode` enum (Auto, Lighten, Darken, Overlay, SoftLight)
- `AdaptiveVibrancyConfig` struct with defaults
- `BackdropConfig::adaptive` field
- Presets: `game_hud()`, `augmented_reality()`, `virtual_reality()`
- Builders: `with_temporal()`, `with_adaptive()`, `with_adaptive_config()`
- `scaled_for_quality()` method (clamps sample_radius, never touches temporal_blend)
- 22 unit tests

#### API Summary

```rust
// Use a preset
let hud = BackdropConfig::game_hud();

// Add temporal to any config
let custom = BackdropConfig::frosted_glass().with_temporal(0.3);

// Full customization
let custom = BackdropConfig::vibrant_dark()
    .with_adaptive_config(AdaptiveVibrancyConfig {
        sample_radius: 2.0,
        temporal_blend: 0.35,
        blend_mode: VibrancyBlendMode::Overlay,
        ..Default::default()
    });
```

---

### Phase 15.2: Shader - Multi-Scale Sampling & Blend Modes ✓
**Status:** Complete (commit a8e69ff)
**Effort:** ~1 hour
**Files:** `src/backend/shaders/material.wgsl`

#### Implemented

- `AdaptiveUniforms` struct with packed params/flags
- `BackdropAnalysis` struct for luminance statistics
- `analyze_backdrop()`: 3x3 Sobel kernel neighborhood analysis
- `blend_overlay()`: Photoshop-style contrast blend
- `blend_soft_light()`: Pegtop soft light (continuous, no discontinuity)
- `apply_blend_mode()`: Auto/Lighten/Darken/Overlay/SoftLight dispatcher
- `apply_border_blend()`: Adjustable feather (2px soft → 0.5px hard)

#### Shader Summary

```wgsl
// Uniforms (bind group 2, when adaptive path enabled)
struct AdaptiveUniforms {
    params: vec4<f32>,  // sample_radius, vibrancy_boost, border_blend, temporal_blend
    flags: vec4<u32>,   // blend_mode, enabled, reserved...
}

// Analysis result from 3x3 neighborhood sampling
struct BackdropAnalysis {
    center_luma: f32,
    average_luma: f32,
    local_contrast: f32,
    edge_strength: f32,
}
```

Note: Functions are defined but not yet wired into fragment shader.
Pipeline integration comes in Phase 15.4.

---

### Phase 15.3: Temporal History Management ✓
**Status:** Complete (commit 1a49772)
**Effort:** ~1 hour
**Files:** `src/compositor/region_blur_pool.rs`

#### Implemented

New fields in `RegionBlurPool`:
- `history_textures: Vec<Option<wgpu::Texture>>` - per-region, on-demand
- `history_views: Vec<Option<wgpu::TextureView>>` - corresponding views
- `history_valid: Vec<bool>` - tracks which regions have valid history

New methods:
- `ensure_history_texture(device, index) -> bool` - creates on-demand
- `history_view(index) -> Option<&TextureView>` - get valid history
- `history_view_unchecked(index) -> Option<&TextureView>` - get even if invalid
- `store_history(encoder, index, source, origin, size) -> bool` - copy to history
- `invalidate_history(index)` / `invalidate_all_history()` - mark invalid
- `is_history_valid(index)` / `has_history_texture(index)` - query state

Design: Returns `bool` instead of panicking on invalid indices (no-panics rule).

#### Verification
```bash
cargo test --features testing --lib region_blur
```

---

### Phase 15.4: Pipeline - Temporal Encode Method ✓
**Status:** Complete
**Effort:** ~2 hours
**Files:** `src/backend/pipelines/material.rs`, `src/backend/shaders/material.wgsl`

#### Implemented

1. **Bind group 2 layout for previous frame**
   ```rust
   // Bind group 2: Previous frame (temporal blending)
   let temporal_bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
       label: Some("material_temporal_bind_group_layout"),
       entries: &[
           // Previous frame texture
           wgpu::BindGroupLayoutEntry {
               binding: 0,
               visibility: wgpu::ShaderStages::FRAGMENT,
               ty: wgpu::BindingType::Texture { ... },
               count: None,
           },
           // Sampler
           wgpu::BindGroupLayoutEntry {
               binding: 1,
               visibility: wgpu::ShaderStages::FRAGMENT,
               ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
               count: None,
           },
       ],
   });
   ```

2. **Temporal pipeline variant**
   - Same vertex shader (`vs_main`)
   - New fragment shader entry point (`fs_material_temporal`)
   - Uses 3 bind groups: uniforms, source texture, temporal/adaptive

3. **`encode_composite_temporal()` method**
   ```rust
   impl MaterialPipeline {
       pub fn encode_composite_temporal(
           &self,
           encoder: &mut wgpu::CommandEncoder,
           queue: &wgpu::Queue,
           device: &wgpu::Device,
           params: &TemporalCompositeParams<'_>,
       ) { ... }
   }
   ```

4. **New types**
   - `AdaptiveUniforms`: GPU uniform struct matching shader layout
   - `TemporalCompositeParams`: Parameter struct with base + previous frame + config

5. **Shader entry point (`fs_material_temporal`)**
   - Unpacks adaptive uniforms from bind group 2
   - Uses `analyze_backdrop()` for multi-scale sampling
   - Applies blend mode based on backdrop luminance
   - Blends with previous frame for temporal coherence

#### Deliverables
- [x] Bind group 2 layout for temporal texture + adaptive uniforms
- [x] Temporal pipeline variant with `fs_material_temporal`
- [x] `encode_composite_temporal()` and `encode_composite_temporal_with_source_rect()` methods
- [x] `AdaptiveUniforms` and `TemporalCompositeParams` types
- [x] Unit tests for new types

Note: Pre-warming integration deferred to Phase 15.5 (when compositor integration is done, we'll know which presets need the temporal pipeline).

#### Verification
```bash
cargo test --lib material
# Result: 8 passed (including 4 new AdaptiveUniforms tests)
```

---

### Phase 15.5: Compositor Integration ✓
**Status:** Complete
**Effort:** ~2.5 hours
**Files:** `src/compositor/render.rs`, `src/compositor/region_blur_pool.rs`

#### Implemented

1. **Path selection based on `config.adaptive`**
   ```rust
   // In render_with_backdrop_impl, Phase 3:
   if let Some(ref adaptive_config) = config.adaptive {
       self.composite_region_adaptive(...)?;
   } else {
       self.composite_region_standard(...)?;
   }
   ```

2. **Standard path (`composite_region_standard`)**
   - Existing material composite behavior
   - Uses `encode_composite_with_source_rect` or blit

3. **Adaptive path (`composite_region_adaptive`)**
   - Ensures history texture exists via `ensure_history_texture`
   - Gets history view (unchecked, for first-frame binding)
   - Sets temporal_blend to 0 on first frame (no valid history)
   - Uses `encode_composite_temporal_with_source_rect`
   - Blits blur result to history for next frame
   - Marks history valid

4. **History management helper**
   - Added `mark_history_valid(region_index)` to RegionBlurPool
   - Used when copying via blit instead of texture copy

#### Deliverables
- [x] Path selection based on `config.adaptive`
- [x] Adaptive render implementation with temporal pipeline
- [x] First-frame handling (temporal_blend = 0)
- [x] History copy after compositing via blit
- [x] `mark_history_valid()` helper method

#### Verification
```bash
cargo test --lib
# Result: 829 passed

cargo clippy --lib
# No new warnings
```

---

### Phase 15.6: Demo & Testing ✓
**Status:** Complete
**Effort:** ~3 hours
**Files:** `examples/game_hud_demo.rs`, `tests/adaptive_vibrancy.rs`

#### Implemented

1. **`game_hud_demo.rs`**
   - Animated "game scene" background:
     - Moving gradient strips (camera pan simulation)
     - Flashing explosion effects
     - Color cycling (lighting changes)
     - Floating game elements
   - HUD elements with backdrop blur:
     - Health bar (top-left)
     - Minimap (top-right)
     - Notification panel (slides in/out)
     - Crosshair
   - Controls:
     - A: Toggle adaptive vs standard
     - 1-4: Quality presets (scaled_for_quality)
     - Up/Down: Temporal blend
     - Left/Right: Sample radius
     - Space: Pause
     - S: Print status

2. **Integration tests (`tests/adaptive_vibrancy.rs`)**
   - `adaptive_config_defaults` - verify default values
   - `preset_game_hud_has_temporal` - game HUD has temporal
   - `preset_augmented_reality_has_high_temporal` - AR has higher temporal
   - `quality_scaling_clamps_sample_radius` - Performance clamps to 1.0
   - `temporal_blend_preserved_across_quality` - temporal never scaled
   - `blend_mode_preserved_across_quality` - blend mode preserved
   - `all_blend_modes_exist` - all 5 modes available
   - `sample_radius_valid_range` - 1.0-3.0 range
   - `temporal_blend_valid_range` - 0.0-0.5 range

#### Deliverables
- [x] `game_hud_demo.rs` with A/B comparison
- [x] Runtime quality switching (1-4 keys)
- [x] 9 integration tests for config/scaling
- [x] All tests passing

#### Verification
```bash
cargo test --test adaptive_vibrancy --features testing
# Result: 9 passed

cargo run --example game_hud_demo
# Interactive demo with A key toggle
```

---

## File Change Summary

| File | Type | Changes |
|------|------|---------|
| `src/compositor/config.rs` | Modify | Add `AdaptiveVibrancyConfig`, `BlendMode`, presets, builders |
| `src/compositor/region_blur_pool.rs` | Modify | Add history texture management |
| `src/compositor/render.rs` | Modify | Add temporal path, always-render logic |
| `src/compositor/compositor.rs` | Modify | Wire up history management |
| `src/backend/shaders/material.wgsl` | Modify | Multi-scale sampling, blend modes, temporal |
| `src/backend/pipelines/material.rs` | Modify | Add `encode_composite_temporal()`, bind group 2 |
| `src/lib.rs` | Modify | Re-export new types |
| `examples/game_hud_demo.rs` | New | Demo with B/C comparison |
| `tests/adaptive_vibrancy.rs` | New | Integration tests |

---

## Dependencies Between Phases

```
15.1 (API Types)
    │
    ├──────────────────┐
    ▼                  ▼
15.2 (Shader)     15.3 (History)
    │                  │
    └────────┬─────────┘
             ▼
        15.4 (Pipeline)
             │
             ▼
        15.5 (Compositor)
             │
             ▼
        15.6 (Demo/Test)
```

- **15.1** must be done first (types needed everywhere)
- **15.2** and **15.3** can be done in parallel
- **15.4** needs both 15.2 (shader) and 15.3 (history textures)
- **15.5** needs 15.4 (pipeline methods)
- **15.6** needs everything

---

## Risk Mitigation

### Risk: Temporal ghosting on fast motion
**Mitigation:** Default `temporal_blend: 0.2` is conservative. Document that higher values (0.4+) may ghost. AR preset uses 0.4 intentionally (camera feed is noisy anyway).

### Risk: Memory pressure from history textures
**Mitigation:** History textures are region-sized, not viewport-sized. Typical HUD is 5-20% of viewport. Only allocate for regions with `adaptive.is_some()`.

### Risk: Performance regression on standard path
**Mitigation:** Standard path is unchanged—`adaptive: None` skips all new code. Verify with benchmark after implementation.

### Risk: Shader complexity explosion
**Mitigation:** Keep adaptive path in separate functions. Use `enabled` uniform to early-out when not needed. Profile on Steam Deck.

---

## Success Criteria

1. **Functional:** `game_hud_demo` shows visible flicker reduction when enabling adaptive mode
2. **Performance:** Standard path unchanged (<1% regression in benchmark)
3. **Memory:** History textures only allocated for adaptive regions
4. **API:** Existing code using `BackdropConfig::frosted_glass()` works unchanged
5. **Quality:** `MaterialQuality::Performance` works on Steam Deck at 60fps

---

## Future Extensions

The following phases extend the adaptive vibrancy system with advanced features.
They are ordered by complexity and user demand likelihood.

---

### Phase 15.7: Blue Noise Dithering (Future)
**Status:** Planned
**Effort:** ~4 hours
**Prerequisites:** Phase 15 complete
**Priority:** Medium - Improves visual quality on gradients

#### Problem
Current white noise dithering is perceptually "grainy" at higher intensities.
Blue noise has better frequency distribution, appearing smoother to the human eye.

#### Implementation

1. **Embed blue noise texture** (~4KB, 64x64 R8)
   ```rust
   // src/backend/textures/blue_noise.rs
   pub const BLUE_NOISE_64X64: &[u8] = include_bytes!("blue_noise_64x64.raw");

   pub fn create_blue_noise_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::Texture {
       // Create R8Unorm texture from embedded data
   }
   ```

2. **Add to material pipeline bind group**
   ```rust
   // Bind group 3: Blue noise texture (optional)
   @group(3) @binding(0)
   var blue_noise_texture: texture_2d<f32>;
   ```

3. **Shader integration**
   ```wgsl
   fn apply_blue_noise(color: vec3<f32>, screen_pos: vec2<f32>, intensity: f32) -> vec3<f32> {
       let noise_uv = fract(screen_pos / 64.0); // Tile the 64x64 texture
       let noise = textureSample(blue_noise_texture, noise_sampler, noise_uv).r;
       let dither = (noise - 0.5) * intensity;
       return color + vec3(dither);
   }
   ```

4. **API addition**
   ```rust
   pub struct BackdropConfig {
       // ...existing fields...

       /// Use blue noise instead of white noise for dithering.
       /// Blue noise appears smoother but requires an extra texture sample.
       /// Default: false
       pub blue_noise: bool,
   }
   ```

#### Usage Example
```rust
let config = BackdropConfig {
    noise_intensity: 0.03,
    blue_noise: true, // Enable blue noise dithering
    ..Default::default()
};
```

#### Files Changed
- `src/backend/textures/mod.rs` - Add blue_noise submodule
- `src/backend/textures/blue_noise.rs` - New file with embedded texture
- `src/backend/shaders/material.wgsl` - Add blue noise sampling
- `src/backend/pipelines/material.rs` - Add bind group 3
- `src/compositor/config.rs` - Add `blue_noise` field

---

### Phase 15.8: Extended Kernel Sampling (Future)
**Status:** Planned
**Effort:** ~3 hours
**Prerequisites:** Phase 15 complete
**Priority:** Low - Current 3x3 is sufficient for most use cases

#### Problem
Current `analyze_backdrop()` uses a fixed 3x3 kernel (9 samples).
The `sample_radius` parameter only scales the offset, not the sample count.
For very high quality or large blur regions, users may want 5x5 (25 samples).

#### Implementation

1. **Add kernel size parameter**
   ```rust
   pub struct AdaptiveVibrancyConfig {
       // ...existing fields...

       /// Kernel size for backdrop analysis.
       /// - 3: 3x3 kernel (9 samples) - default, good for most cases
       /// - 5: 5x5 kernel (25 samples) - higher quality, ~2.5x slower
       /// Default: 3
       pub kernel_size: u8,
   }
   ```

2. **Shader with dynamic kernel**
   ```wgsl
   fn analyze_backdrop_5x5(uv: vec2<f32>, sample_radius: f32) -> BackdropAnalysis {
       let offset = pixel_size * sample_radius;

       // 5x5 kernel weights (Gaussian approximation)
       let weights = array<f32, 25>(
           1.0, 4.0, 6.0, 4.0, 1.0,
           4.0, 16.0, 24.0, 16.0, 4.0,
           6.0, 24.0, 36.0, 24.0, 6.0,
           4.0, 16.0, 24.0, 16.0, 4.0,
           1.0, 4.0, 6.0, 4.0, 1.0
       );
       // ... weighted sampling ...
   }
   ```

3. **Uniform flag for kernel selection**
   ```wgsl
   // In AdaptiveUniforms.flags:
   // z: kernel_size (3 or 5)
   let use_5x5 = adaptive.flags.z == 5u;
   let analysis = select(
       analyze_backdrop(uv, sample_radius),
       analyze_backdrop_5x5(uv, sample_radius),
       use_5x5
   );
   ```

#### Usage Example
```rust
let config = AdaptiveVibrancyConfig {
    kernel_size: 5, // Use 5x5 for maximum quality
    sample_radius: 2.0,
    ..Default::default()
};
```

#### Performance Impact
| Kernel | Samples | Relative Cost |
|--------|---------|---------------|
| 3x3    | 9       | 1.0x          |
| 5x5    | 25      | ~2.5x         |

Recommendation: Only enable 5x5 for `MaterialQuality::Ultra`.

---

### Phase 15.9: Soft Blend Mode Transitions (Future)
**Status:** Planned
**Effort:** ~2 hours
**Prerequisites:** Phase 15 complete
**Priority:** Low - Refinement for edge cases

#### Problem
Current `VibrancyBlendMode::Auto` switches abruptly between lighten/darken
at `luminance = 0.5`. This can cause visible "seams" when backdrop luminance
varies around the threshold.

#### Implementation

1. **Add transition zone**
   ```wgsl
   fn apply_blend_mode_soft(
       original: vec3<f32>,
       vibrant: vec3<f32>,
       mode: u32,
       luminance: f32,
       transition_width: f32, // New parameter
   ) -> vec3<f32> {
       if mode == 0u { // Auto with soft transition
           let low = 0.5 - transition_width;
           let high = 0.5 + transition_width;
           let t = smoothstep(low, high, luminance);

           let lightened = blend_lighten(original, vibrant);
           let darkened = blend_darken(original, vibrant);
           return mix(darkened, lightened, t);
       }
       // ... other modes unchanged ...
   }
   ```

2. **API addition**
   ```rust
   pub struct AdaptiveVibrancyConfig {
       // ...existing fields...

       /// Transition width for Auto blend mode.
       /// Controls the smoothstep range around luminance 0.5.
       /// - 0.0: Hard switch (current behavior)
       /// - 0.1: Soft transition (0.4-0.6 range)
       /// Default: 0.1
       pub blend_transition: f32,
   }
   ```

#### Usage Example
```rust
// Smooth transitions for content with varying brightness
let config = AdaptiveVibrancyConfig {
    blend_mode: VibrancyBlendMode::Auto,
    blend_transition: 0.15, // Wide transition zone
    ..Default::default()
};
```

#### Visual Comparison
```
Luminance:  0.0 -------- 0.5 -------- 1.0

Hard (0.0):        [darken]|[lighten]
                           ^
                     abrupt switch

Soft (0.1):   [darken]~~blend~~[lighten]
                    [0.4    0.6]
                     smooth zone
```

---

### Phase 15.10: Motion Vector Integration (Future)
**Status:** Research Required
**Effort:** ~16+ hours
**Prerequisites:** Phase 15 complete, engine integration point
**Priority:** Low - Complex, requires velocity buffer from game engine

#### Problem
Current temporal blending assumes static or slow-moving backdrops.
Fast camera motion or object movement causes ghosting because we blend
with the previous frame at the same UV coordinates.

Motion vectors (velocity buffer) would allow reprojecting the previous
frame to account for movement, dramatically reducing ghosting.

#### Why This Is Complex

1. **Lumina doesn't have velocity data** - We're a compositor, not a game engine.
   The game/app must provide per-pixel motion vectors.

2. **Multiple integration patterns needed:**
   - Game engines (Bevy, custom) - Need to export velocity buffer
   - Video playback - Need optical flow estimation
   - Static UIs - Don't need motion vectors at all

3. **Shader complexity** - Reprojection requires:
   - Previous frame texture (already have)
   - Motion vector texture (new)
   - Neighborhood clamping to avoid disocclusion artifacts
   - Fallback for invalid motion vectors

#### Proposed Architecture

```
┌─────────────────────────────────────────────────────────────┐
│                        Game Engine                           │
│  ┌──────────┐  ┌──────────┐  ┌──────────────┐              │
│  │ G-Buffer │  │ Velocity │  │ Color Output │              │
│  └────┬─────┘  └────┬─────┘  └──────┬───────┘              │
│       │             │               │                       │
└───────│─────────────│───────────────│───────────────────────┘
        │             │               │
        ▼             ▼               ▼
┌─────────────────────────────────────────────────────────────┐
│                        Lumina                                │
│  ┌──────────────────────────────────────────────────────┐  │
│  │              Adaptive Vibrancy Pipeline               │  │
│  │  ┌──────────┐  ┌──────────┐  ┌──────────────────┐   │  │
│  │  │ Current  │  │ Previous │  │ Motion Vectors   │   │  │
│  │  │  Frame   │  │  Frame   │  │ (optional)       │   │  │
│  │  └────┬─────┘  └────┬─────┘  └────────┬─────────┘   │  │
│  │       │             │                  │             │  │
│  │       ▼             ▼                  ▼             │  │
│  │  ┌──────────────────────────────────────────────┐   │  │
│  │  │            Temporal Reprojection              │   │  │
│  │  │  if (has_motion_vectors) {                    │   │  │
│  │  │      prev_uv = uv + motion_vector;            │   │  │
│  │  │      prev_color = sample(prev, prev_uv);      │   │  │
│  │  │  } else {                                     │   │  │
│  │  │      prev_color = sample(prev, uv); // basic  │   │  │
│  │  │  }                                            │   │  │
│  │  └──────────────────────────────────────────────┘   │  │
│  └──────────────────────────────────────────────────────┘  │
└─────────────────────────────────────────────────────────────┘
```

#### API Design (Tentative)

```rust
/// Motion vector source for temporal reprojection.
pub enum MotionVectorSource {
    /// No motion vectors - use basic UV-aligned temporal blend.
    /// Best for: Static UIs, slow-moving content.
    None,

    /// External motion vectors from game engine.
    /// Texture format: RG16Float (x, y velocity in NDC per frame)
    External {
        texture: wgpu::TextureView,
        scale: f32, // Velocity scale factor
    },

    /// Estimated motion vectors from optical flow.
    /// Computed internally from frame differences.
    /// Best for: Video playback without engine integration.
    Estimated {
        quality: OpticalFlowQuality,
    },
}

pub struct BackdropRequest<'a> {
    // ...existing fields...

    /// Optional motion vectors for temporal reprojection.
    /// Only used when regions have adaptive vibrancy enabled.
    pub motion_vectors: Option<MotionVectorSource>,
}
```

#### Usage Example (External)
```rust
// Game engine provides velocity buffer
let motion_vectors = MotionVectorSource::External {
    texture: velocity_buffer_view,
    scale: 1.0,
};

compositor.render(&device, &queue, RenderRequest {
    // ...
    backdrop: Some(BackdropRequest {
        regions: &hud_regions,
        foreground: &hud_quads,
        motion_vectors: Some(motion_vectors),
    }),
})?;
```

#### Implementation Phases (If Pursued)

1. **15.10.1: API & Plumbing** (~4 hours)
   - Add `MotionVectorSource` enum
   - Add bind group slot for motion vector texture
   - Pass through compositor to shader

2. **15.10.2: Basic Reprojection** (~4 hours)
   - Shader reads motion vectors
   - Offset UV for previous frame sample
   - No clamping or validation yet

3. **15.10.3: Robust Reprojection** (~4 hours)
   - Neighborhood clamping to avoid disocclusion artifacts
   - Fallback for invalid/zero motion vectors
   - Confidence-weighted blending

4. **15.10.4: Optical Flow Estimation** (~8+ hours)
   - Internal motion estimation from frame differences
   - Lucas-Kanade or similar algorithm
   - Compute shader implementation
   - This is a significant undertaking

#### Recommendation

**Start with 15.7-15.9** (Blue Noise, Extended Kernel, Soft Transitions).
These are self-contained improvements that don't require engine integration.

**Motion vectors (15.10)** should be demand-driven:
- Wait for a game engine integration (Phase 12: Bevy) to provide velocity buffer
- Or wait for explicit user request with a concrete use case

The current temporal blending with `temporal_blend: 0.2-0.3` handles most
HUD scenarios well enough. Motion vectors are primarily needed for:
- Fast camera rotation (FPS games)
- Fast-moving particles behind HUD
- Video playback overlays

---

## Phase Summary Table

| Phase | Feature | Effort | Priority | Status |
|-------|---------|--------|----------|--------|
| 15.1-15.6 | Core Adaptive Vibrancy | ~16h | - | Complete |
| 15.7 | Blue Noise Dithering | ~4h | Medium | Planned |
| 15.8 | Extended Kernel (5x5) | ~3h | Low | Planned |
| 15.9 | Soft Blend Transitions | ~2h | Low | Planned |
| 15.10 | Motion Vector Integration | ~16h+ | Low | Research |
