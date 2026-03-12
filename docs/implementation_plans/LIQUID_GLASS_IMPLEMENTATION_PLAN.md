# Liquid Glass Implementation Plan

**Status: IN PROGRESS (Phases 0-2 complete, additional displacement shapes added)**

**Remaining:** Phase 3 (highlight inertia), Phase 4 (caustic shadows), Phase 5 (v2 preset)

**Physics upgrade (consolidated from liquid_glass_physics_upgrade.md):** Current convex lens uses linear falloff (`1.0 - dist`). Should be replaced with spherical cap profile (`sqrt(1 - r²)`) plus Fresnel-based rim distortion for the "Apple" thick glass look. Same upgrade needed for concave lens (inverse spherical), ripple (geometric decay `1/r`), and heat haze (blue noise turbulence instead of trig noise). Apply during Phase 3-4 work.

## Overview

This plan implements the Liquid Glass design language in Lumina. Liquid Glass differs from traditional frosted glass by emphasizing **optical distortion** (refraction) and **surface fluidity** (responsive highlights) over blur.

### Key Differences from Frosted Glass

| Aspect | Frosted Glass | Liquid Glass |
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
| **Highlight inertia** | ❌ Not implemented | Needs spring-damped cursor |
| **Caustic shadows** | ❌ Not implemented | Needs backdrop sampling |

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
    /// Material::liquid_glass_v2()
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

Liquid Glass needs **center magnification** - the center zooms in slightly while edges compress, like looking through a convex lens. This requires true UV displacement of the backdrop.

### Design Decision

**Add `DisplacementShape` enum** to control displacement behavior:

```rust
pub enum DisplacementShape {
    /// Edge-focused displacement based on surface normal.
    /// Good for: force fields, energy shields, edge refraction.
    SurfaceNormal,

    /// Center magnification, edge compression (convex lens).
    /// Good for: Liquid Glass, thick glass panels, water droplets.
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
    /// - `ConvexLens`: Center magnifies, edges compress (Liquid Glass effect)
    pub fn displacement_shape(mut self, shape: DisplacementShape) -> Self;
}
```

### Architecture: True UV Displacement

True Liquid Glass needs **UV displacement** - sampling the backdrop at offset coordinates. This requires compositor integration:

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

Current `LightingMode::Cursor` tracks the cursor instantly. Liquid Glass highlights should "lag" slightly, giving a sense of fluid mass and surface tension.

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
    /// Enables spring-damped cursor tracking for Liquid Glass effects.
    ///
    /// When enabled, cursor position passed to shaders is smoothed
    /// using spring physics, creating fluid highlight movement.
    ///
    /// # Arguments
    /// * `config` - Spring configuration (use `SpringConfig::smooth()` for Liquid Glass)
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

Standard shadows are solid black/gray. Liquid Glass casts **caustic shadows** - light passes through the glass, picking up color from refraction and focusing on the backdrop.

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
    ///            `ShadowMode::Caustic { .. }` for Liquid Glass caustic shadows
    ///
    /// # Example
    /// ```ignore
    /// Material::liquid_glass_v2()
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

## Phase 5: Liquid Glass v2 Preset

### Complete API

```rust
impl Material {
    /// Full Liquid Glass effect with all optical features.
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
    pub fn liquid_glass_v2() -> Self {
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
| 3 | Highlight Inertia | Spring math (exists) | Small (wiring only) |
| 4 | Caustic Shadows | Backdrop texture access | Medium (shader work) |
| 5 | Preset | Phases 1-4 | Trivial |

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
| `liquid_glass_v2_static.png` | Full effect without animation |
| `corner_smoothing_comparison.png` | Side-by-side 0.0 vs 0.6 vs 1.0 |
| `convex_lens_displacement.png` | Center magnification visible |
| `caustic_shadow_tint.png` | Shadow picks up backdrop color |
| `highlight_inertia_frames.png` | Multiple frames showing lag |

### Performance Benchmarks

- Measure frame time with/without Liquid Glass v2
- Target: <0.5ms overhead at 1080p
- Verify no regression for non-Liquid-Glass materials

---

## Summary

This plan adds four remaining phases to enable full Liquid Glass:

1. **Corner Smoothing** - G3-continuous squircle geometry
2. **Convex Lens Displacement** - True UV offset with center magnification
3. **Highlight Inertia** - Spring-damped cursor tracking
4. **Caustic Shadows** - Backdrop-tinted shadows

Total overhead: ~0.2-0.5ms at 1080p when Liquid Glass features active.
No overhead when features disabled (conditional rendering).
