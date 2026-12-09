# Refractive Glass Implementation Plan

**Status: COMPLETE (2026-07-13, `refractive-glass` branch)**

All five phases are implemented, unit-tested, and goldened. As-built notes below
record where the implementation deviated from this plan — read them before the
per-phase sections, which are kept as originally written.

## As-Built Notes (2026-07-13)

### Phase 3 — Highlight Inertia (spring-damped cursor)

- The plan's `SmoothedInput` became **`SmoothedCursor`** in `src/backend/cursors.rs`,
  wrapping the existing 2D `math::Spring`. The plan's `SpringConfig` type never
  existed; the API takes the existing **`Transition`**
  (`compositor.enable_cursor_smoothing(Transition::GENTLE)`).
- Smoothing is applied at a single choke point: `Compositor::frame_uniforms()`
  in `src/compositor/render/mod.rs`, which replaced four duplicated
  `SdfFrameUniforms::new(...)` call sites. The spring steps at most once per
  frame timestamp (repeat calls in one frame re-target but don't re-step), the
  first sample snaps to the raw position (no swoop-in from origin), and dt is
  clamped to 0.1s so a hitched frame glides instead of teleporting. Pressure
  passes through raw.

### Phase 4 — Caustic Shadows

- `ShadowMode` is per-material (`Material::shadow_mode`), stored as three new
  `QuadMaterial` fields (`shadow_mode`, `shadow_saturation_boost`,
  `shadow_brightness_boost`) — one new 16-byte row after the shadow range,
  total 480 bytes. `ShadowInstance` is untouched.
- The tint source is the **Scene render target** (the full background capture
  that backdrop plans already produce for blur), not a new texture. It is bound
  as part of **bind group 2 (frame data)** alongside the frame uniforms — the
  SDF pipeline's default group carries a 1x1 *transparent* dummy, and the
  compositor owns a scene-view variant (`CompositorResources::scene_frame_bind_group`,
  rebuilt beside its texture on resize). The executor binds the scene variant
  only for steps that run after the scene capture and don't render into it,
  so the render-to-scene pass can never hit a usage conflict.
- The shader samples **per-fragment** (a 5-tap cross via `textureSampleLevel`,
  legal in non-uniform control flow, WebGPU-safe) rather than the plan's
  single averaged tint at the shadow center — the shadow becomes a soft
  projection of the backdrop under it, which reads more like a real caustic
  and works under rotation without extra varyings. Tint weight is the sampled
  alpha, so the transparent dummy degrades caustic to solid automatically —
  no mode flag in the uniforms. Raw-UNORM targets decode via `srgb_to_linear`
  to match the write-side gamma encoding.
- **Known limitation:** the clipped render path (scroll containers) binds the
  dummy scene, so caustic shadows there fall back to solid. Wiring its separate
  `clipped_scene_target` through the same variant mechanism is a scoped
  follow-up (~20 bind sites across the z-banded phases to audit). Simple-path,
  RTT, and feedback passes fall back by design.

### Phase 5 — Preset

- The plan's `.inset(0.12, 16.0)` maps to today's `.bevel(0.12, 16.0)` (the
  inset concept was renamed before this phase). `Material::refractive_glass()`
  otherwise matches the sketch: squircle 0.6, 24px blur, convex-lens
  displacement, cursor specular 0.75/8.0, caustic shadow 1.15/0.05, 1px border.
- Note `refractive_glass()` itself now aliases `glass_regular()` (the frosted glass
  preset family landed between this plan and Phase 5); v2 is the lighter,
  fully-optical variant.

### Physics upgrade (header note)

Already landed **before** Phase 3-4 work began, despite the header note below:
`material.wgsl` has the spherical-cap profile + `pow(fresnel, 4)` rim kick in
`displacement_convex_lens`, inverse-spherical concave, `1/r` capillary ripple
decay, and blue-noise heat haze. No further action was needed.

### Tests

- Unit: `SmoothedCursor` behavior (snap/lag/convergence/re-step/clamp),
  compositor wiring (`cursor_smoothing_*` in `compositor_tests.rs`),
  `ShadowMode` field mapping + content-hash participation, v2 preset
  composition, QuadMaterial 480-byte layout offsets.
- Golden: `backdrop/caustic_shadow_solid` + `backdrop/caustic_shadow_tint`
  (same scene, both modes, plus a behavioral pixel assertion that the caustic
  core is brighter green than the solid one over a green field) and
  `backdrop/refractive_glass_static`. The plan's `highlight_inertia_frames`
  golden was replaced by the deterministic unit tests — spring lag is data,
  not pixels.

---

**Physics upgrade (consolidated from refractive_glass_physics_upgrade.md):** Current convex lens uses linear falloff (`1.0 - dist`). Should be replaced with spherical cap profile (`sqrt(1 - r²)`) plus Fresnel-based rim distortion for a thick optical glass look. Same upgrade needed for concave lens (inverse spherical), ripple (geometric decay `1/r`), and heat haze (blue noise turbulence instead of trig noise). ~~Apply during Phase 3-4 work.~~ *(Already implemented — see as-built notes.)*

## Overview

This plan implements the Refractive Glass design language in Lumina. Refractive Glass differs from traditional frosted glass by emphasizing **optical distortion** (refraction) and **surface fluidity** (responsive highlights) over blur.

### Key Differences from Frosted Glass

| Aspect | Frosted Glass | Refractive Glass |
|--------|---------------|--------------|
| Primary effect | Heavy blur | Subtle blur + refraction |
| Geometry | Standard rounded rect | G3-continuous squircle |
| Displacement | None | Center magnification (convex lens) |
| Highlights | Static or simple cursor | Spring-damped with inertia |
| Shadows | Solid color | Caustic (backdrop-tinted) |

### Current State

| Feature | Status | Location |
|---------|--------|----------|
| Backdrop blur | ✅ Complete | `BackdropConfig`, compositor |
| Specular highlights | ✅ Complete | `Material::specular()` |
| Cursor tracking | ✅ Complete | `LightingMode::Cursor` |
| Surface effects | ✅ Complete | `Material::surface_effect()` |
| **Corner smoothing** | ✅ Complete | `Material::corner_smoothing()` |
| **True UV displacement** | ✅ Complete | `Material::displacement()`, `material.wgsl` |
| **Convex lens shape** | ✅ Complete | `DisplacementShape::ConvexLens` |
| **Highlight inertia** | ✅ Complete | `Compositor::enable_cursor_smoothing`, `SmoothedCursor` |
| **Caustic shadows** | ✅ Complete | `ShadowMode::Caustic`, scene capture in frame data group |

---

## Phase 1: Corner Smoothing (Squircle Geometry)

### Problem

Standard rounded rectangles have discontinuous curvature at the corner-to-edge transition. When light refracts through this geometry, sharp "seams" appear. A squircle uses G3 continuity (continuous curvature rate-of-change) for smooth optical effects.

### Design Decision

**Add `corner_smoothing: f32` to QuadMaterial** (0.0 = standard corners, 0.6 = squircle, 1.0 = full superellipse).

This affects the SDF calculation, not just visual treatment, so it must live in the material/shape layer.

### API

```rust
impl Material {
    /// Sets corner smoothing for squircle geometry.
    ///
    /// Standard rounded rectangles have abrupt curvature changes at corners.
    /// Corner smoothing blends toward a superellipse (squircle) for smoother
    /// optical effects, especially with refraction.
    ///
    /// # Arguments
    /// * `smoothing` - 0.0 = standard corners, 0.6 = squircle (recommended), 1.0 = full superellipse
    ///
    /// # Example
    /// ```ignore
    /// Material::refractive_glass()
    ///     .corner_smoothing(0.6)  // Squircle (recommended for UI)
    /// ```
    pub fn corner_smoothing(mut self, smoothing: f32) -> Self;
}
```

### Implementation

#### QuadMaterial Changes

```rust
// Add to QuadMaterial struct
pub corner_smoothing: f32,  // 0.0 = standard, 0.6 = squircle, 1.0 = superellipse
pub _pad_corner: [f32; 3],  // Alignment padding
```

#### Shader Changes (sdf.wgsl)

```wgsl
// New function: Smoothed rounded box SDF
fn sd_rounded_box_smooth(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32
) -> f32 {
    if smoothing <= 0.0 {
        return sd_rounded_box(p, half_size, radii);
    }

    // Superellipse exponent: 2.0 = ellipse, higher = more rectangular
    // Squircle typically uses ~2.5-3.0
    let n = 2.0 + (1.0 - smoothing) * 4.0;  // smoothing 0->1 maps to n 6->2

    // Normalized coordinates
    let np = abs(p) / half_size;

    // Superellipse distance (approximate)
    let se = pow(pow(np.x, n) + pow(np.y, n), 1.0 / n) - 1.0;
    let se_dist = se * min(half_size.x, half_size.y);

    // Blend between standard rounded box and superellipse
    let standard = sd_rounded_box(p, half_size, radii);
    return mix(standard, se_dist, smoothing);
}
```

### Performance

- **Cost**: ~5 additional ALU ops per fragment when `smoothing > 0`
- **Overhead**: Negligible (<0.01ms for 10K quads)

### Testing

- `corner_smoothing_0.png` - Standard corners (baseline)
- `corner_smoothing_06.png` - Squircle (recommended for UI)
- `corner_smoothing_10.png` - Full superellipse

---

## Phase 2: Convex Lens Displacement

### Problem

Refractive Glass needs **center magnification** - the center zooms in slightly while edges compress, like looking through a convex lens. This requires true UV displacement of the backdrop.

### Design Decision

**Add `DisplacementShape` enum** to control displacement behavior:

```rust
pub enum DisplacementShape {
    /// Edge-focused displacement based on surface normal.
    /// Good for: force fields, energy shields, edge refraction.
    SurfaceNormal,

    /// Center magnification, edge compression (convex lens).
    /// Good for: Refractive Glass, thick glass panels, water droplets.
    ConvexLens,
}
```

### API

```rust
impl Material {
    /// Enables true UV displacement of the backdrop.
    ///
    /// Unlike surface effects (animated overlays), displacement actually
    /// samples the backdrop at offset coordinates for realistic refraction.
    ///
    /// # Arguments
    /// * `strength` - Displacement amount (0.0-1.0, typical: 0.05-0.15)
    /// * `ior` - Index of refraction (1.0-2.0, typical: 1.3-1.5)
    ///
    /// # Example
    /// ```ignore
    /// Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .displacement(0.08, 1.45)
    ///     .displacement_shape(DisplacementShape::ConvexLens)
    /// ```
    pub fn displacement(mut self, strength: f32, ior: f32) -> Self;

    /// Sets the displacement shape/behavior.
    ///
    /// Controls how displacement affects the backdrop:
    /// - `SurfaceNormal`: Edge-focused, based on shape gradient
    /// - `ConvexLens`: Center magnifies, edges compress (Refractive Glass effect)
    pub fn displacement_shape(mut self, shape: DisplacementShape) -> Self;
}
```

### Architecture: True UV Displacement

True Refractive Glass needs **UV displacement** - sampling the backdrop at offset coordinates. This requires compositor integration:

```
┌─────────────────────────────────────────────────────────────┐
│ Scene Render Pass                                            │
│   - Render shapes to color texture                          │
│   - Output displacement vectors to displacement texture     │
│     (RG16F: x/y offset in pixels)                           │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│ Blur Pass (existing)                                         │
│   - Kawase blur on backdrop regions                         │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│ Displacement Composite Pass (NEW - in blit.wgsl)             │
│   1. Sample displacement texture at fragment position       │
│   2. Apply convex lens formula if shape == ConvexLens       │
│   3. Sample blurred backdrop at displaced UV                │
│   4. Composite with shape color                              │
└─────────────────────────────────────────────────────────────┘
```

### Shader: Convex Lens Formula

```wgsl
fn displacement_convex_lens(
    uv: vec2<f32>,           // Current UV [0,1]
    center: vec2<f32>,       // Element center in UV space
    strength: f32,           // Displacement strength
    ior: f32                 // Index of refraction
) -> vec2<f32> {
    let to_center = center - uv;
    let dist = length(to_center);

    // Magnification decreases from center to edge
    // At center (dist=0): magnification = 1 + strength
    // At edge (dist=0.5): magnification = 1
    let magnification = 1.0 + strength * (ior - 1.0) * (1.0 - dist * 2.0);

    // Pull UVs toward center (magnification) or push away (minification)
    return center + (uv - center) / max(magnification, 0.1);
}
```

### QuadMaterial Changes

```rust
// Add to QuadMaterial
pub displacement_strength: f32,  // 0.0 = disabled
pub displacement_ior: f32,       // Index of refraction (1.0-2.0)
pub displacement_shape: u32,     // 0 = SurfaceNormal, 1 = ConvexLens
```

### Implementation Steps

1. Add `DisplacementShape` enum to `materials.rs`
2. Add `displacement_strength`, `displacement_ior`, `displacement_shape` fields to `QuadMaterial`
3. Add `.displacement()` and `.displacement_shape()` builder methods
4. Update WGSL `QuadMaterial` struct
5. Create displacement render target (RG16F)
6. Modify SDF shader to output displacement vectors
7. Create displacement composite entry point in `blit.wgsl`
8. Update compositor to use displacement composite when needed
9. Add golden tests for ConvexLens mode

### Performance

| Component | Cost |
|-----------|------|
| Displacement texture (1080p RG16F) | ~4MB VRAM |
| Dual render target overhead | ~0.1ms |
| Displacement sample in composite | ~0.01ms/region |
| **Total** | **~0.15ms** |

### Conditional Rendering (CRITICAL)

**True UV displacement MUST have zero overhead when not used.** The compositor checks if any quad requires the compositor path before allocating resources:

```rust
impl Compositor {
    fn render(&mut self, request: &RenderRequest, ...) -> Result<(), CompositorError> {
        let needs_uv_displacement = request.quads.iter().any(|q| {
            let mat = &self.materials[q.material_id()];
            mat.displacement_strength > 0.0
                && mat.displacement_shape == DisplacementShape::ConvexLens as u32
        });

        if needs_uv_displacement {
            // Allocate displacement texture, run composite pass
            self.render_with_uv_displacement(request, ...)?;
        } else {
            // Standard path - no displacement texture, no composite pass
            self.render_standard(request, ...)?;
        }

        Ok(())
    }
}
```

**Overhead by configuration:**

| Configuration | Displacement Texture | Composite Pass | Total Overhead |
|---------------|---------------------|----------------|----------------|
| No displacement | ❌ | ❌ | **0** |
| `displacement_shape(ConvexLens)` | ✅ ~4MB | ✅ ~0.1ms | **~0.15ms** |

### Additional Displacement Shapes (Implemented)

The UV displacement infrastructure now includes multiple shapes beyond ConvexLens:

| Shape | Effect | Use Cases | Status |
|-------|--------|-----------|--------|
| **ConcaveLens** | Center shrinks, edges expand (fisheye) | Minimap views, portal effects | ✅ Complete |
| **Ripple** | Animated concentric waves from center | Water drop impact, shock waves | ✅ Complete |
| **HeatHaze** | Animated noise displacement | Hot surfaces, mirages, force fields | ✅ Complete |
| **Swirl** | Rotational displacement | Vortex effects, loading spinners | ✅ Complete |
| **BarrelDistortion** | Camera lens barrel effect | Retro camera filters | ❌ Future |
| **ChromaticAberration** | RGB channel separation | Glitch effects, damaged lens | ❌ Future |

**Implementation pattern** (using Ripple as example):

```wgsl
// In material.wgsl - add to apply_displacement()
fn displacement_ripple(uv: vec2<f32>, strength: f32, time: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let to_center = uv - center;
    let dist = length(to_center);

    // Animated concentric waves
    let wave = sin(dist * 20.0 - time * 3.0) * strength;
    let offset = normalize(to_center) * wave * (1.0 - dist);

    return uv + offset;
}
```

```rust
// In materials.rs
pub enum DisplacementShape {
    None = 0,
    ConvexLens = 1,
    ConcaveLens = 2,  // Future
    Ripple = 3,       // Future
    HeatHaze = 4,     // Future
    // ...
}
```

**Note**: Animated effects (Ripple, HeatHaze) need `time` passed to the shader, which is already available via `uniforms.screen_offset`.

---

## Phase 3: Highlight Inertia (Spring-Damped Cursor)

### Problem

Current `LightingMode::Cursor` tracks the cursor instantly. Refractive Glass highlights should "lag" slightly, giving a sense of fluid mass and surface tension.

### Design Decision

**Add spring-damped cursor tracking at the engine level**, not per-material. This keeps materials stateless and avoids per-element spring state.

### Architecture

```rust
// In engine or compositor
pub struct SmoothedInput {
    cursor: Vec2,
    cursor_velocity: Vec2,
    spring_config: SpringConfig,
}

impl SmoothedInput {
    pub fn update(&mut self, raw_cursor: Vec2, dt: f32) {
        // Use existing spring physics from src/math/
        let (new_pos, new_vel) = spring_step(
            self.cursor,
            self.cursor_velocity,
            raw_cursor,
            self.spring_config,
            dt
        );
        self.cursor = new_pos;
        self.cursor_velocity = new_vel;
    }

    pub fn cursor(&self) -> Vec2 {
        self.cursor
    }
}
```

### API

```rust
impl Compositor {
    /// Enables spring-damped cursor tracking for Refractive Glass effects.
    ///
    /// When enabled, cursor position passed to shaders is smoothed
    /// using spring physics, creating fluid highlight movement.
    ///
    /// # Arguments
    /// * `config` - Spring configuration (use `SpringConfig::smooth()` for Refractive Glass)
    pub fn enable_cursor_smoothing(&mut self, config: SpringConfig);

    /// Disables cursor smoothing (instant tracking).
    pub fn disable_cursor_smoothing(&mut self);
}
```

### Implementation Steps

1. Add `SmoothedInput` struct to compositor or engine
2. Add `cursor_smoothing: Option<SpringConfig>` to compositor state
3. In compositor's per-frame update, apply spring physics to cursor
4. Pass smoothed cursor (not raw) to push constants
5. Add `enable_cursor_smoothing()` / `disable_cursor_smoothing()` methods
6. Document interaction with `LightingMode::Cursor`

### Performance

- **Cost**: One spring calculation per frame (~10 FLOPs)
- **Overhead**: Effectively zero

---

## Phase 4: Caustic Shadows

### Problem

Standard shadows are solid black/gray. Refractive Glass casts **caustic shadows** - light passes through the glass, picking up color from refraction and focusing on the backdrop.

### Design Decision

**Add `ShadowMode` enum** to control shadow behavior:

```rust
pub enum ShadowMode {
    /// Standard solid-color shadow.
    Solid,

    /// Caustic shadow that samples backdrop color.
    /// Shadow color is tinted by the average color behind the glass.
    Caustic {
        /// Saturation boost (1.0 = neutral, 1.2 = vibrant)
        saturation_boost: f32,
        /// Brightness boost (0.0 = neutral, 0.1 = slight brightening)
        brightness_boost: f32,
    },
}
```

### Architecture

Caustic shadows require sampling the backdrop to determine tint color. Options:

1. **CPU-side average** - Sample a few points on CPU, compute average, pass to material
2. **GPU compute pass** - Downsample backdrop region, extract average color
3. **Shader approximation** - Sample backdrop at shadow center in fragment shader

**Recommendation**: Option 3 (shader approximation) for simplicity. Sample backdrop at a few points around the shadow, average them, use as tint.

### Shader Implementation

```wgsl
fn calculate_caustic_shadow_color(
    shadow_center_uv: vec2<f32>,
    backdrop_texture: texture_2d<f32>,
    backdrop_sampler: sampler,
    saturation_boost: f32,
    brightness_boost: f32
) -> vec4<f32> {
    // Sample backdrop at multiple points and average
    let sample_offsets = array<vec2<f32>, 5>(
        vec2(0.0, 0.0),
        vec2(-0.02, 0.0),
        vec2(0.02, 0.0),
        vec2(0.0, -0.02),
        vec2(0.0, 0.02)
    );

    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < 5u; i++) {
        let sample = textureSample(backdrop_texture, backdrop_sampler,
                                   shadow_center_uv + sample_offsets[i]);
        sum += sample.rgb;
    }
    let avg = sum / 5.0;

    // Boost saturation
    let gray = dot(avg, vec3(0.299, 0.587, 0.114));
    let saturated = mix(vec3(gray), avg, saturation_boost);

    // Boost brightness
    let brightened = saturated + vec3(brightness_boost);

    return vec4(brightened, 1.0);
}
```

### API

```rust
impl Material {
    /// Sets the shadow mode.
    ///
    /// # Arguments
    /// * `mode` - `ShadowMode::Solid` for standard shadows,
    ///            `ShadowMode::Caustic { .. }` for Refractive Glass caustic shadows
    ///
    /// # Example
    /// ```ignore
    /// Material::refractive_glass()
    ///     .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 8.0])
    ///     .shadow_mode(ShadowMode::Caustic {
    ///         saturation_boost: 1.2,
    ///         brightness_boost: 0.1,
    ///     })
    /// ```
    pub fn shadow_mode(mut self, mode: ShadowMode) -> Self;
}
```

### Implementation Steps

1. Add `ShadowMode` enum to `materials.rs`
2. Add `shadow_mode: u32`, `shadow_saturation_boost: f32`, `shadow_brightness_boost: f32` to `QuadMaterial`
3. Add `.shadow_mode()` builder method
4. Update WGSL struct
5. Modify shadow rendering in `fs_main` to use caustic calculation when mode == Caustic
6. Add golden tests comparing solid vs caustic shadows

### Performance

| Component | Cost |
|-----------|------|
| 5 extra texture samples per shadow fragment | ~0.05ms for large shadows |
| Saturation/brightness math | Negligible |

**Note**: Only applies to fragments in the shadow region, not all fragments.

---

## Phase 5: Refractive Glass v2 Preset

### Complete API

```rust
impl Material {
    /// Full Refractive Glass effect with all optical features.
    ///
    /// Complete implementation with:
    /// - G3-continuous squircle geometry
    /// - Convex lens refraction (center magnification)
    /// - Spring-damped cursor highlights
    /// - Caustic shadow tinting
    ///
    /// Best for: Premium floating panels, modals, system UI
    ///
    /// # Note
    /// Requires `Compositor::enable_cursor_smoothing()` for full effect.
    pub fn refractive_glass() -> Self {
        use crate::compositor::BackdropConfig;

        Self::new()
            // Geometry: G3-continuous squircle
            .corner_smoothing(0.6)

            // Refraction: Convex lens with subtle magnification
            .backdrop_blur(BackdropConfig::default()
                .blur_radius(24.0)  // Less blur than frosted glass
                .vibrancy(1.05)
                .brightness(-0.05))
            .displacement(0.06, 1.4)
            .displacement_shape(DisplacementShape::ConvexLens)

            // Surface: Sharp wet highlights
            .specular(0.75, 8.0)
            .light_position(0.5, 0.0)
            .dynamic_lighting(LightingMode::Cursor, 0.5)

            // Depth: Subtle inset
            .inset(0.12, 16.0)

            // Shadow: Caustic tinting
            .shadow(20.0, Color::BLACK.with_alpha(0.25), [0.0, 10.0])
            .shadow_mode(ShadowMode::Caustic {
                saturation_boost: 1.15,
                brightness_boost: 0.05,
            })

            // Border: Thin light edge
            .border(1.0, Color::WHITE.with_alpha(0.1))
    }
}
```

---

## Implementation Order

| Phase | Feature | Dependencies | Effort |
|-------|---------|--------------|--------|
| ~~0~~ | ~~Rename displacement → surface_effect~~ | ~~None~~ | ✅ **Complete** |
| ~~1~~ | ~~Corner Smoothing~~ | ~~None~~ | ✅ **Complete** |
| ~~2~~ | ~~Convex Lens Displacement~~ | ~~Compositor changes~~ | ✅ **Complete** |
| ~~3~~ | ~~Highlight Inertia~~ | ~~Spring math (exists)~~ | ✅ **Complete** |
| ~~4~~ | ~~Caustic Shadows~~ | ~~Backdrop texture access~~ | ✅ **Complete** |
| ~~5~~ | ~~Preset~~ | ~~Phases 1-4~~ | ✅ **Complete** |

**Recommended order**: 1 → 3 → 4 → 2 → 5

Rationale:
- Phase 1 (corners) is isolated SDF work
- Phase 3 (inertia) reuses existing spring code
- Phase 4 (caustic) is shader-contained
- Phase 2 (convex lens) is most complex, benefits from other pieces being stable

---

## Deferred Features

### Chromatic Aberration

**Deferred** per user decision. Adds 3x texture sampling cost for subtle visual benefit. If added later, implement as:
- Single post-process pass on final composite
- Global toggle: `Compositor::enable_chromatic_aberration(separation: f32)`
- Not per-material

### Ambient Sheen (Top Gradient)

A soft gradient covering the top ~40% of the element for additional depth. Could be added as:

```rust
.ambient_sheen(intensity: f32, coverage: f32)
```

Low priority - can be approximated with existing gradient overlay.

---

## Testing Strategy

### Golden Tests

| Test | Validates |
|------|-----------|
| `refractive_glass_static.png` | Full effect without animation |
| `corner_smoothing_comparison.png` | Side-by-side 0.0 vs 0.6 vs 1.0 |
| `convex_lens_displacement.png` | Center magnification visible |
| `caustic_shadow_tint.png` | Shadow picks up backdrop color |
| `highlight_inertia_frames.png` | Multiple frames showing lag |

### Performance Benchmarks

- Measure frame time with/without Refractive Glass v2
- Target: <0.5ms overhead at 1080p
- Verify no regression for non-refractive-glass materials

---

## Summary

This plan adds four remaining phases to enable full Refractive Glass:

1. **Corner Smoothing** - G3-continuous squircle geometry
2. **Convex Lens Displacement** - True UV offset with center magnification
3. **Highlight Inertia** - Spring-damped cursor tracking
4. **Caustic Shadows** - Backdrop-tinted shadows

Total overhead: ~0.2-0.5ms at 1080p when Refractive Glass features active.
No overhead when features disabled (conditional rendering).
