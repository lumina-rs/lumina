# Optical Materials Implementation Plan

**Status: Phase 1 & Phase 2 COMPLETE**

Note: Displacement is implemented as animated visual overlays on shapes.
Full backdrop UV displacement (requiring dual render targets) is deferred
to a future enhancement.

## Overview

Optical material primitives in Lumina enable realistic lighting, depth, and interactive surface effects. These primitives can be combined to create specific aesthetics (frosted glass, sci-fi holograms, hardware interfaces).

## Implemented Features (Phase 1)

| Primitive | Description | Builder Method |
|-----------|-------------|----------------|
| **Specular** | Light reflection off curved surfaces | `.specular(intensity, power)` |
| **Inset** | Edge darkening for physical depth | `.inset(intensity, spread)` |
| **Dynamic Lighting** | Cursor/time-responsive highlights | `.dynamic_lighting(mode, strength)` |

### API Reference

See `src/backend/materials.rs` for full implementation:
- `Material::specular(intensity, power)` - Specular highlights
- `Material::light_position(x, y)` - Light source position
- `Material::inset(intensity, spread)` - Edge shadows
- `Material::inset_color(color)` - Colored inset shadows
- `Material::dynamic_lighting(mode, strength)` - Interactive lighting
- `LightingMode::Static | Cursor | Animated` - Lighting modes

### Material Presets

| Preset | Use Case |
|--------|----------|
| `liquid_glass()` | Translucent panels (backdrop blur + subtle edge + thin border) |
| `holographic()` | Sci-fi game HUD elements |
| `machined_metal()` | Premium hardware controls |
| `touch_surface()` | Kiosk/embedded touch buttons |
| `chrome_bar()` | Window title bars, toolbars |
| `energy_field()` | Force fields, shields |
| `modal_panel()` | Dialog overlays |
| `live_data()` | Real-time data indicators |

### Golden Tests

Tests in `tests/visual/optical.rs`. Run with:
```bash
cargo test --features testing --test visual optical -- --ignored
```

---

## Phase 2: Displacement Effect (READY FOR IMPLEMENTATION)

Displacement creates the illusion of light bending through or around surfaces by offsetting UV coordinates when sampling the backdrop texture. This enables glass refraction, heat shimmer, force fields, and portal effects.

### Design Decisions (Resolved)

| Question | Decision | Rationale |
|----------|----------|-----------|
| **Architecture** | Post-blur only (no pre-blur option) | Industry standard (Apple, Unity, Unreal); 100x cheaper than pre-blur; quality difference negligible for UI |
| **Surface normal** | Normal texture for all shapes | Enables displacement on ellipses, polygons, stars—not just rounded rects; unlocks future effects (emboss, fresnel) |
| **Edge handling** | Clamp + Fade | Prevents artifacts without expanding blur regions; ~2 ALU cost |
| **Animation API** | Hybrid (enum presets + speed override) | Discoverability for UI devs; control for creative users |
| **Chromatic aberration** | Deferred | Industry treats as post-process, not per-material; ship displacement first |

### Use Cases

| Effect | Description | Parameters |
|--------|-------------|------------|
| **Glass refraction** | Subtle UV offset simulating thick glass | strength: 0.05-0.1, ior: 1.4-1.5 |
| **Heat shimmer** | Animated distortion above hot surfaces | strength: 0.1-0.2, mode: Shimmer |
| **Force field** | Strong edge distortion for sci-fi shields | strength: 0.15-0.3, ior: 1.6-2.0, mode: Pulse |
| **Portal/rift** | Heavy warping for dimensional effects | strength: 0.3+, mode: Ripple |
| **Water caustics** | Animated ripple distortion | strength: 0.1, mode: Ripple |

### API Design

```rust
/// Animation modes for displacement effect.
pub enum DisplacementMode {
    /// No animation, static refraction
    Static,
    /// Vertical wave pattern (heat shimmer, rising air)
    Shimmer,
    /// Radial pulse from center (force fields, shields)
    Pulse,
    /// Concentric ripples (water, impact waves)
    Ripple,
}

impl Material {
    /// Enables displacement effect (UV offset based on surface normal).
    ///
    /// Creates the illusion of light bending through or around the surface
    /// by displacing backdrop texture sampling. Works with all shape types
    /// (rounded rects, ellipses, polygons, lines).
    ///
    /// # Arguments
    /// * `strength` - Displacement amount (0.0-1.0, typical: 0.1)
    /// * `ior` - Index of refraction approximation (1.0-2.0, typical: 1.5)
    ///
    /// # Example
    /// ```
    /// // Subtle glass refraction
    /// Material::new()
    ///     .backdrop_blur(BackdropConfig::frosted_glass())
    ///     .displacement(0.08, 1.45)
    ///
    /// // Animated force field
    /// Material::new()
    ///     .displacement(0.2, 1.8)
    ///     .displacement_mode(DisplacementMode::Pulse)
    ///
    /// // Fast heat shimmer with custom speed
    /// Material::new()
    ///     .displacement(0.1, 1.3)
    ///     .displacement_mode(DisplacementMode::Shimmer)
    ///     .displacement_speed(3.0)
    /// ```
    pub fn displacement(mut self, strength: f32, ior: f32) -> Self;

    /// Sets the animation mode for displacement.
    /// Default: `DisplacementMode::Static`
    pub fn displacement_mode(mut self, mode: DisplacementMode) -> Self;

    /// Overrides the default animation speed for the displacement mode.
    /// Default speeds: Shimmer=2.0, Pulse=1.5, Ripple=1.0
    pub fn displacement_speed(mut self, speed: f32) -> Self;
}
```

### Architecture: Post-Blur with Normal Texture

```
┌─────────────────────────────────────────────────────────────────┐
│ Scene Render Pass                                                │
│   - Render shapes to color texture                              │
│   - Render surface normals to normal texture (RGBA8)            │
│     (dual render target from sdf.wgsl)                          │
└─────────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────────┐
│ Blur Pass (existing)                                             │
│   - Kawase blur on backdrop regions                             │
└─────────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────────┐
│ Composite Pass (blit.wgsl - modified)                            │
│   1. Sample normal texture at fragment position                  │
│   2. Apply edge fade: strength *= smoothstep(0, 0.1, edge_dist) │
│   3. Calculate displaced UV: uv + normal * strength * (ior-1)   │
│   4. Sample blurred backdrop at displaced UV (clamped)          │
│   5. Composite with shape                                        │
└─────────────────────────────────────────────────────────────────┘
```

### Material Struct Changes

```rust
// Add to QuadMaterial
pub displacement_strength: f32,  // 0.0 = disabled
pub displacement_ior: f32,       // Index of refraction (1.0-2.0)
pub displacement_mode: u32,      // 0=Static, 1=Shimmer, 2=Pulse, 3=Ripple
pub displacement_speed: f32,     // Animation speed multiplier
```

### Shader Changes

#### sdf.wgsl (Dual Render Target)

```wgsl
struct FragmentOutput {
    @location(0) color: vec4<f32>,
    @location(1) normal: vec4<f32>,  // xy = normal, zw = unused
}

@fragment
fn fs_main(in: VertexOutput) -> FragmentOutput {
    var out: FragmentOutput;

    // ... existing color calculation ...
    out.color = result;

    // Output surface normal for displacement
    let surface_normal = calculate_surface_normal(
        skewed_pos, half_size, radii,
        in.shape_type, in.polygon_id, in.vertex_count
    );
    out.normal = vec4<f32>(surface_normal * 0.5 + 0.5, 0.0, 1.0);

    return out;
}
```

#### blit.wgsl (Displacement Composite)

```wgsl
@group(2) @binding(0)
var normal_texture: texture_2d<f32>;

const DISPLACEMENT_STATIC: u32 = 0u;
const DISPLACEMENT_SHIMMER: u32 = 1u;
const DISPLACEMENT_PULSE: u32 = 2u;
const DISPLACEMENT_RIPPLE: u32 = 3u;

fn get_animated_displacement(
    base_strength: f32,
    local_pos: vec2<f32>,
    mode: u32,
    time: f32,
    speed: f32
) -> f32 {
    switch mode {
        case 1u: { // Shimmer - vertical waves
            let wave = sin(local_pos.y * 20.0 + time * speed) * 0.5 + 0.5;
            return base_strength * (0.7 + wave * 0.3);
        }
        case 2u: { // Pulse - radial from center
            let dist = length(local_pos);
            let wave = sin(dist * 10.0 - time * speed) * 0.5 + 0.5;
            return base_strength * (0.8 + wave * 0.2);
        }
        case 3u: { // Ripple - concentric waves
            let dist = length(local_pos);
            let wave = sin(dist * 15.0 - time * speed) * 0.5 + 0.5;
            return base_strength * wave;
        }
        default: { return base_strength; }
    }
}

@fragment
fn fs_displacement_composite(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample surface normal from normal texture
    let normal_sample = textureSample(normal_texture, source_sampler, in.uv);
    let surface_normal = normal_sample.xy * 2.0 - 1.0;

    // Edge fade to prevent artifacts
    let edge_dist = min(min(in.uv.x, 1.0 - in.uv.x), min(in.uv.y, 1.0 - in.uv.y));
    let edge_fade = smoothstep(0.0, 0.1, edge_dist);

    // Animate displacement strength
    let animated_strength = get_animated_displacement(
        uniforms.displacement_strength,
        in.local_pos,
        uniforms.displacement_mode,
        push_constants.time,
        uniforms.displacement_speed
    );

    // Apply displacement with edge fade
    let effective_strength = animated_strength * edge_fade;
    let displacement = surface_normal * effective_strength * (uniforms.displacement_ior - 1.0);
    let displaced_uv = clamp(in.uv + displacement, vec2<f32>(0.0), vec2<f32>(1.0));

    // Sample blurred backdrop at displaced UV
    let backdrop_color = textureSample(source_texture, source_sampler, displaced_uv);

    return backdrop_color * uniforms.tint;
}
```

### Integration with Existing Presets

```rust
pub fn holographic() -> Self {
    Self::new()
        .backdrop_blur(...)
        .specular(0.9, 4.0)
        .displacement(0.15, 1.3)
        .displacement_mode(DisplacementMode::Shimmer)
        .dynamic_lighting(LightingMode::Animated, 0.6)
}

pub fn energy_field() -> Self {
    Self::new()
        .specular(1.0, 6.0)
        .displacement(0.2, 1.8)
        .displacement_mode(DisplacementMode::Pulse)
        .dynamic_lighting(LightingMode::Animated, 0.8)
}
```

### Testing Strategy

1. **Golden tests**:
   - `displacement_static_glass.png` - Subtle static refraction on rounded rect
   - `displacement_static_polygon.png` - Static refraction on star/hexagon shape
   - `displacement_shimmer.png` - Multiple time samples showing vertical wave
   - `displacement_pulse.png` - Force field radial animation
   - `displacement_ripple.png` - Water ripple effect

2. **Edge cases**:
   - Displacement at element edges (verify fade works)
   - Displacement with all shape types (rounded rect, ellipse, polygon, line)
   - Multiple overlapping displaced elements
   - High IOR values (1.8+) stress test

### Performance Considerations

| Component | Cost |
|-----------|------|
| Normal texture (1080p RGBA8) | ~8MB VRAM |
| Dual render target overhead | ~0.1ms |
| Normal texture sample in blit | ~0.01ms per region |
| Displacement calculation | ~0.01ms per region |
| **Total overhead** | **~0.15ms** |

#### Impact on Performance Targets

| Target | Before | After | Status |
|--------|--------|-------|--------|
| <4ms @ 60Hz (10K quads) | 3.2ms | 3.35ms | ✅ Still meets |
| <2ms @ 120Hz | ~1.6ms | ~1.75ms | ✅ Still meets |
| 50K quads @ 60Hz | ✓ | ✓ | ✅ Unaffected |
| 1 draw call | 1 | 1 | ✅ Unchanged |
| 0 hot path allocations | 0 | 0 | ✅ Unchanged |

#### Conditional Rendering Optimization

To avoid overhead when displacement isn't used, the compositor checks if any quad
uses displacement before enabling the normal texture pass:

```rust
impl Compositor {
    fn render(&mut self, request: &RenderRequest, ...) -> Result<(), CompositorError> {
        // Check if any quad uses displacement
        let needs_normal_texture = request.quads.iter().any(|q| {
            let mat = &self.materials[q.material_id()];
            mat.displacement_strength > 0.0
        });

        if needs_normal_texture {
            // Dual render target path: color + normal
            self.render_with_normal_texture(request, ...)?;
        } else {
            // Standard path: color only (no overhead)
            self.render_standard(request, ...)?;
        }

        Ok(())
    }
}
```

**Result:**
- **No displacement used**: Zero performance impact, same as current
- **Any displacement used**: +0.15ms overhead (1080p), +0.4ms (4K)

This ensures existing applications see no regression, and the overhead only
applies when the feature is actively used.

### Implementation Steps

1. Add `displacement_strength`, `displacement_ior`, `displacement_mode`, `displacement_speed` to `QuadMaterial`
2. Add `DisplacementMode` enum to `src/backend/materials.rs`
3. Update WGSL `QuadMaterial` struct to match
4. Add builder methods `.displacement()`, `.displacement_mode()`, `.displacement_speed()`
5. Create normal render target in compositor resources
6. Modify sdf.wgsl for dual render target output (new `FragmentOutput` struct)
7. Create new pipeline variant with 2 color attachments
8. Add `fs_displacement_composite` entry point to blit.wgsl
9. **Add conditional rendering path**: check `needs_normal_texture` before render
10. Update compositor to pass normal texture to blit when displacement is active
11. Add golden tests for all shape types and animation modes
12. Update holographic/energy_field presets
13. Re-export `DisplacementMode` from crate root
14. Add performance benchmark for displacement overhead verification

---

## Future Extensions

- **Anisotropic specular**: Elongated highlights for brushed metal
- **Multiple light sources**: For complex lighting scenarios
- **Chromatic aberration**: RGB channel displacement offset for lens effects (deferred from Phase 2)
