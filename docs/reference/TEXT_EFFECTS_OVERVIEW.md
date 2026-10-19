# Text Effects Overview

This document provides a comprehensive overview of all text post-processing effects in Lumina, their implementation status, and how they compose together.

## Effect Categories

| Category | Effects | Status | Plan Document |
|----------|---------|--------|---------------|
| **Core** | Fill, Anti-aliasing | ✅ Implemented | - |
| **Edges** | Outline/Stroke | ✅ Implemented | - |
| **Shadows** | Drop Shadow | ✅ Implemented | - |
| | Inner Shadow | 📋 Planned | `EMBOSSED_TEXT_PLAN.md` (Phase 3) |
| **Lighting** | Emboss/Engrave/Bevel | 📋 Planned | `EMBOSSED_TEXT_PLAN.md` |
| | Specular Highlights | 📋 Planned | `EMISSIVE_TEXT_PLAN.md` (Phase 7) |
| | Environment Reflection | 📋 Planned | `EMISSIVE_TEXT_PLAN.md` (Phase 7) |
| **Glow** | Outer Glow | 📋 Planned | `EMISSIVE_TEXT_PLAN.md` (Phase 2) |
| | Inner Glow | 📋 Planned | `EMISSIVE_TEXT_PLAN.md` (Phase 2) |
| | HDR Bloom | 📋 Future | `EMISSIVE_TEXT_PLAN.md` (Phase 6) |
| **Transform** | Skew/Italic | ✅ Implemented | - |
| | Rotation | ✅ Implemented | - |
| | Scale | ✅ Implemented | - |
| **Fill** | Gradient Fill | ❌ Not planned | - |
| | Texture/Pattern Fill | ❌ Not planned | - |

---

## Effect Rendering Order

Effects are applied in a specific order in the fragment shader to ensure correct compositing:

```
┌─────────────────────────────────────────────────────────────┐
│                    SDF Text Fragment Shader                  │
├─────────────────────────────────────────────────────────────┤
│                                                              │
│  1. MTSDF Sampling                                          │
│     └─ Sample atlas, reconstruct signed distance            │
│                                                              │
│  2. Fill Color                                              │
│     └─ Base text color (solid or gradient future)           │
│                                                              │
│  3. Emboss/Engrave/Bevel  ← NEW                             │
│     └─ Derive normals from SDF, apply lighting              │
│                                                              │
│  4. Inner Shadow  ← NEW                                     │
│     └─ Sample SDF at offset, darken inside edges            │
│                                                              │
│  5. Outline/Stroke                                          │
│     └─ Blend outline color at edge distance                 │
│                                                              │
│  6. Drop Shadow                                             │
│     └─ Sample SDF at offset, render behind                  │
│                                                              │
│  7. Outer Glow  ← NEW                                       │
│     └─ Additive blend based on distance falloff             │
│                                                              │
│  8. Inner Glow  ← NEW                                       │
│     └─ Tint fill based on distance from edge                │
│                                                              │
│  9. Specular Highlights  ← NEW                              │
│     └─ Additive specular from derived normals               │
│                                                              │
│ 10. Environment Reflection  ← NEW (optional)                │
│     └─ Sample env map based on reflected view               │
│                                                              │
│ 11. Final Output                                            │
│     └─ Clamp (SDR) or preserve (HDR) + alpha                │
│                                                              │
└─────────────────────────────────────────────────────────────┘
```

### Why This Order?

1. **Fill first**: Base color that everything modifies
2. **Emboss before outline**: Lighting affects fill, not stroke
3. **Inner shadow early**: Affects interior, should be under other effects
4. **Outline**: Drawn at the edge, between interior and exterior effects
5. **Drop shadow**: Rendered behind everything else
6. **Glows last**: Additive effects layered on top
7. **Specular last**: Highlights are the brightest, most prominent element

---

## Unified TextStyle API

All effects are configured through the `TextStyle` struct:

```rust
/// Complete text styling with all effects.
#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    // === Core ===
    pub fill: [f32; 4],                    // ✅ Implemented
    pub transform: TextTransform,          // ✅ Implemented

    // === Edges ===
    pub outline_color: [f32; 4],           // ✅ Implemented
    pub outline_width: f32,                // ✅ Implemented

    // === Shadows ===
    pub shadow_color: [f32; 4],            // ✅ Implemented
    pub shadow_offset: [f32; 2],           // ✅ Implemented
    pub shadow_blur: f32,                  // ✅ Implemented
    pub inner_shadow: Option<InnerShadow>, // 📋 Planned

    // === Lighting ===
    pub emboss_effect: EmbossEffect,       // 📋 Planned

    // === Glow ===
    pub glow_color: HdrColor,              // 📋 Planned
    pub glow_radius: f32,                  // 📋 Planned
    pub glow_power: f32,                   // 📋 Planned
    pub glow_inner: f32,                   // 📋 Planned

    // === Specular ===
    pub specular_color: HdrColor,          // 📋 Planned
    pub specular_intensity: f32,           // 📋 Planned
    pub shininess: f32,                    // 📋 Planned
    pub light_direction: [f32; 3],         // 📋 Planned
    pub environment_map: Option<TextureId>,// 📋 Planned
    pub environment_intensity: f32,        // 📋 Planned
}
```

### Builder Pattern

All effects use a consistent fluent builder API:

```rust
let style = TextStyle::new()
    // Core
    .fill([0.8, 0.8, 0.8, 1.0])
    .transform(TextTransform::italic(-0.2))

    // Edges
    .outline([0.2, 0.2, 0.3, 1.0], 1.5)

    // Shadows
    .shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0])
    .inner_shadow([0.0, 0.0, 0.0, 0.3], [1.0, 1.0], 2.0)

    // Lighting
    .emboss()  // or .engrave(), .bevel(), .emboss_with(...)

    // Glow
    .glow(HdrColor::srgb(0.0, 1.0, 1.0), 8.0)
    .glow_inner(0.2)

    // Specular
    .specular([1.0, 1.0, 1.0, 1.0], 0.5, 32.0);
```

---

## Instance Data Layout

The `SdfTextInstance` struct contains all per-glyph effect parameters:

```rust
#[repr(C)]
pub struct SdfTextInstance {
    // === Existing (192 bytes) ===
    pub inst_position: [f32; 2],           // 8
    pub inst_size: [f32; 2],               // 8
    pub inst_uv: [f32; 4],                 // 16
    pub inst_color: [f32; 4],              // 16
    pub inst_transform: [f32; 4],          // 16
    pub inst_origin: [f32; 4],             // 16
    pub inst_outline_color: [f32; 4],      // 16
    pub inst_outline_params: [f32; 4],     // 16
    pub inst_shadow_color: [f32; 4],       // 16
    pub inst_shadow_params: [f32; 4],      // 16
    pub inst_glyph_uv_bounds: [f32; 4],    // 16
    // Subtotal: 144 bytes

    // === New: Glow (32 bytes) ===
    pub inst_glow_color: [f32; 4],         // 16 - [r, g, b, a] (HDR)
    pub inst_glow_params: [f32; 4],        // 16 - [radius, power, inner, _]

    // === New: Emboss (48 bytes) ===
    pub inst_emboss_light: [f32; 4],       // 16 - [dir_x, dir_y, depth, width]
    pub inst_emboss_highlight: [f32; 4],   // 16 - [r, g, b, a]
    pub inst_emboss_shadow: [f32; 4],      // 16 - [r, g, b, a]
    pub inst_emboss_params: [f32; 4],      // 16 - [type, softness, _, _]

    // === New: Specular (48 bytes) ===
    pub inst_specular: [f32; 4],           // 16 - [r, g, b, intensity]
    pub inst_specular_params: [f32; 4],    // 16 - [shininess, env_intensity, _, _]
    pub inst_light_dir: [f32; 4],          // 16 - [x, y, z, _]

    // === New: Inner Shadow (32 bytes) ===
    pub inst_inner_shadow_color: [f32; 4], // 16 - [r, g, b, a]
    pub inst_inner_shadow_params: [f32; 4],// 16 - [offset_x, offset_y, blur, spread]

    // Total: 144 + 32 + 48 + 48 + 32 = 304 bytes per glyph
}
```

### Performance Considerations

| Metric | Value | Notes |
|--------|-------|-------|
| Instance size | 304 bytes | Up from ~192 bytes |
| 10K glyphs | ~3 MB | Fits comfortably in GPU memory |
| Bandwidth | ~18 MB/frame @ 60Hz | For 10K animated glyphs |

The increased instance size is acceptable because:
1. Text is typically < 1000 glyphs on screen
2. GPU bandwidth is rarely the bottleneck for UI
3. Effects are per-glyph, not per-pixel (efficient)

---

## Shared Infrastructure

Several effects share underlying techniques:

### Normal Derivation (SDF Gradient)

Used by: **Emboss**, **Specular**, **Environment Reflection**

```wgsl
fn derive_normal(sd: f32) -> vec3<f32> {
    let gradient = vec2<f32>(dFdx(sd), dFdy(sd));
    let bevel_strength = 0.5;
    return normalize(vec3<f32>(
        -gradient.x * bevel_strength,
        -gradient.y * bevel_strength,
        1.0
    ));
}
```

### Distance Falloff

Used by: **Glow**, **Emboss edge mask**, **Inner shadow**

```wgsl
fn distance_falloff(dist: f32, radius: f32, power: f32) -> f32 {
    let normalized = clamp(dist / radius, 0.0, 1.0);
    return 1.0 - pow(normalized, power);
}
```

### HDR Color

Used by: **Glow**, **Specular**, **Bloom**

```rust
pub struct HdrColor {
    pub r: f32,  // Can exceed 1.0
    pub g: f32,
    pub b: f32,
    pub a: f32,  // Always 0.0-1.0
}
```

---

## Implementation Roadmap

### Phase 1: Foundation (Current)
- [x] Fill color
- [x] Outline/stroke
- [x] Drop shadow
- [x] Transform (skew, rotation, scale)

### Phase 2: Emissive Effects
- [ ] HdrColor type
- [ ] Outer glow (shader-based)
- [ ] Inner glow
- [ ] SDF range expansion
- [ ] Glyph quad padding

### Phase 3: Lighting Effects
- [ ] Normal derivation (shared)
- [ ] Emboss/Engrave/Bevel
- [ ] Inner shadow
- [ ] Preset library

### Phase 4: Advanced Lighting
- [ ] Specular highlights
- [ ] Light direction control
- [ ] Matcap support
- [ ] Environment reflection (optional)

### Phase 5: HDR Pipeline (Future)
- [ ] HDR render targets (Rgba16Float)
- [ ] Bloom extraction
- [ ] Bloom blur (mip chain)
- [ ] Tonemapping

---

## Common Effect Combinations

### Neon Sign
```rust
TextStyle::new()
    .fill([0.2, 1.0, 1.0, 1.0])
    .glow(HdrColor::srgb(0.0, 1.0, 1.0).with_intensity(2.0), 12.0)
    .glow_inner(0.3)
```

### Metallic Badge
```rust
TextStyle::new()
    .fill([0.8, 0.8, 0.82, 1.0])
    .emboss_with(EmbossEffect::emboss().depth(0.6))
    .specular([1.0, 1.0, 1.0, 1.0], 0.7, 48.0)
    .outline([0.3, 0.3, 0.35, 1.0], 1.0)
```

### Carved Stone
```rust
TextStyle::new()
    .fill([0.6, 0.58, 0.55, 1.0])
    .engrave()
    .inner_shadow([0.2, 0.18, 0.15, 0.6], [1.5, 1.5], 2.0)
```

### Holographic UI
```rust
TextStyle::new()
    .fill([0.7, 0.85, 1.0, 0.85])
    .glow(HdrColor::srgb(0.4, 0.6, 1.0).with_intensity(1.5), 6.0)
    .outline([0.5, 0.7, 1.0, 0.5], 0.5)
    .specular(HdrColor::srgb(1.0, 1.0, 1.0), 0.4, 64.0)
```

### Letterpress
```rust
TextStyle::new()
    .fill([0.15, 0.12, 0.1, 1.0])
    .emboss_with(
        EmbossEffect::engrave()
            .depth(0.3)
            .colors([0.95, 0.93, 0.9, 0.25], [0.0, 0.0, 0.0, 0.35])
    )
```

---

## Testing Strategy

### Per-Effect Visual Tests

Each effect gets isolated visual tests that store no images. A test asserts
what the effect's geometry lets it state (a glow falls off from the glyph's
edge, an emboss lights the side its light direction names, a specular peak sits
where the normal faces the light), or compares against a simpler route that
draws the same picture (`testing::compare_renders`). Each scene also goes to
review through `testing::capture`, under these names:

```
text_effects/
├── glow/
│   ├── outer_glow_basic
│   ├── outer_glow_hdr
│   ├── inner_glow
│   └── glow_clipping
├── emboss/
│   ├── emboss_basic
│   ├── engrave_basic
│   ├── bevel_basic
│   ├── pillow_emboss
│   └── light_directions
├── specular/
│   ├── specular_basic
│   ├── specular_shininess
│   └── matcap
└── combinations/
    ├── neon_sign
    ├── metallic_badge
    ├── carved_stone
    └── holographic
```

### Visual Demo

Create `examples/text_effects_gallery.rs`:
- Grid showing all effects
- Interactive parameter controls
- Real-time preview
- Export to PNG for documentation

---

## Related Documents

| Document | Purpose |
|----------|---------|
| `EMISSIVE_TEXT_PLAN.md` | Glow, HDR, bloom, specular implementation |
| `EMBOSSED_TEXT_PLAN.md` | Emboss, engrave, bevel, inner shadow |
| `API_DESIGN_STANDARDS.md` | General API patterns |
| `MASTER_IMPLEMENTATION_PLAN.md` | Overall project roadmap |

---

## Future Considerations

Effects **not** currently planned but may be requested:

| Effect | Difficulty | Notes |
|--------|------------|-------|
| Gradient fill | Medium | Would need gradient uniform, direction |
| Texture fill | Medium | Text as mask over texture |
| 3D extrusion | High | Would need separate geometry pass |
| Perspective | Medium | Vertex shader transform |
| Motion blur | High | Multi-sample or post-process |
| Chromatic aberration | Low | RGB channel offset in shader |
| Scanlines | Low | UV-based stripe pattern |
| Glitch/distortion | Medium | Animated UV displacement |

These can be added incrementally without breaking existing API, following the same `TextStyle` builder pattern.
