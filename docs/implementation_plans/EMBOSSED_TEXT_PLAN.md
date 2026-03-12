# Embossed & Engraved Text Implementation Plan

> **Status:** NOT STARTED — Low priority. Niche visual effect. Consider dropping unless roadmapped.

This document outlines the implementation of embossed (raised) and engraved (recessed) text effects for Lumina, using SDF-derived normals and lighting calculations.

## Overview

Embossed and engraved text creates the illusion of 3D depth on 2D text:

| Effect | Appearance | Technique |
|--------|------------|-----------|
| **Emboss** | Text appears raised above surface | Highlight on top-left, shadow on bottom-right |
| **Engrave** | Text appears cut into surface | Shadow on top-left, highlight on bottom-right |
| **Bevel** | Text has angled edges | Gradient lighting across edge width |
| **Pillow Emboss** | Soft raised center with recessed edges | Combined inner/outer lighting |

All effects use the same underlying technique: derive surface normals from the SDF, then apply directional lighting.

## Current State

| Component | Status | Notes |
|-----------|--------|-------|
| MTSDF alpha (true SDF) | ✅ Have | Perfect for normal derivation |
| SDF gradient via dFdx/dFdy | ✅ Available | WGSL built-in functions |
| Light direction uniform | ❌ Need | For directional lighting |
| Bevel width parameter | ❌ Need | Controls effect depth |
| Normal map option | ❌ Optional | For custom surface detail |

---

## Phase 1: Core Bevel/Emboss API

**Goal**: Add emboss parameters to TextStyle with ergonomic presets.

### 1.1 Emboss Types

**File:** `src/text/style.rs`

```rust
/// Type of emboss/engrave effect.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum EmbossType {
    /// No emboss effect.
    #[default]
    None,
    /// Text appears raised above the surface (highlight top-left, shadow bottom-right).
    Emboss,
    /// Text appears cut into the surface (shadow top-left, highlight bottom-right).
    Engrave,
    /// Text has visible beveled edges with directional lighting.
    Bevel,
    /// Soft raised center that slopes down at edges.
    PillowEmboss,
}

/// Emboss/bevel effect configuration.
#[derive(Debug, Clone, Copy)]
pub struct EmbossEffect {
    /// Type of emboss effect.
    pub effect_type: EmbossType,

    /// Light direction for the effect [x, y].
    /// Default: [-0.707, -0.707] (top-left, 45 degrees).
    /// Normalized 2D direction pointing TO the light.
    pub light_direction: [f32; 2],

    /// Highlight color (lit side of bevel).
    pub highlight_color: [f32; 4],

    /// Shadow color (dark side of bevel).
    pub shadow_color: [f32; 4],

    /// Effect depth/intensity (0.0-1.0).
    /// Higher values = more pronounced 3D effect.
    pub depth: f32,

    /// Bevel width in pixels.
    /// How wide the beveled edge appears.
    pub width: f32,

    /// Softness of the effect (0.0 = hard, 1.0 = soft).
    /// Controls the falloff of highlight/shadow.
    pub softness: f32,
}

impl Default for EmbossEffect {
    fn default() -> Self {
        Self {
            effect_type: EmbossType::None,
            light_direction: [-0.707, -0.707], // Top-left at 45°
            highlight_color: [1.0, 1.0, 1.0, 0.5],
            shadow_color: [0.0, 0.0, 0.0, 0.5],
            depth: 0.5,
            width: 2.0,
            softness: 0.3,
        }
    }
}

impl EmbossEffect {
    /// Creates a standard emboss effect (raised text).
    pub fn emboss() -> Self {
        Self {
            effect_type: EmbossType::Emboss,
            ..Default::default()
        }
    }

    /// Creates an engrave effect (recessed text).
    pub fn engrave() -> Self {
        Self {
            effect_type: EmbossType::Engrave,
            ..Default::default()
        }
    }

    /// Creates a bevel effect with visible edge lighting.
    pub fn bevel() -> Self {
        Self {
            effect_type: EmbossType::Bevel,
            width: 3.0,
            ..Default::default()
        }
    }

    /// Creates a pillow emboss (soft raised center).
    pub fn pillow() -> Self {
        Self {
            effect_type: EmbossType::PillowEmboss,
            softness: 0.6,
            ..Default::default()
        }
    }

    /// Sets the light direction (angle in radians, 0 = right, PI/2 = down).
    pub fn light_angle(mut self, angle: f32) -> Self {
        self.light_direction = [angle.cos(), angle.sin()];
        self
    }

    /// Sets custom highlight and shadow colors.
    pub fn colors(mut self, highlight: [f32; 4], shadow: [f32; 4]) -> Self {
        self.highlight_color = highlight;
        self.shadow_color = shadow;
        self
    }

    /// Sets the effect depth (0.0-1.0).
    pub fn depth(mut self, depth: f32) -> Self {
        self.depth = depth.clamp(0.0, 1.0);
        self
    }

    /// Sets the bevel width in pixels.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width.max(0.0);
        self
    }

    /// Sets the softness (0.0 = hard, 1.0 = soft).
    pub fn softness(mut self, softness: f32) -> Self {
        self.softness = softness.clamp(0.0, 1.0);
        self
    }
}
```

### 1.2 Extend TextStyle

```rust
impl TextStyle {
    // ... existing methods ...

    /// Applies an emboss effect (text appears raised).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Standard emboss
    /// let style = TextStyle::new()
    ///     .fill([0.7, 0.7, 0.7, 1.0])
    ///     .emboss();
    ///
    /// // Custom emboss with deeper effect
    /// let style = TextStyle::new()
    ///     .fill([0.8, 0.8, 0.8, 1.0])
    ///     .emboss_with(EmbossEffect::emboss().depth(0.8).width(3.0));
    /// ```
    pub fn emboss(mut self) -> Self {
        self.emboss_effect = EmbossEffect::emboss();
        self
    }

    /// Applies an engrave effect (text appears recessed).
    pub fn engrave(mut self) -> Self {
        self.emboss_effect = EmbossEffect::engrave();
        self
    }

    /// Applies a bevel effect (visible lit edges).
    pub fn bevel(mut self) -> Self {
        self.emboss_effect = EmbossEffect::bevel();
        self
    }

    /// Applies a custom emboss effect.
    pub fn emboss_with(mut self, effect: EmbossEffect) -> Self {
        self.emboss_effect = effect;
        self
    }
}
```

---

## Phase 2: Shader Implementation

**Goal**: Implement emboss/engrave in the SDF text fragment shader.

### 2.1 Instance Data Extension

**File:** `src/backend/pipelines/sdf_text.rs`

```rust
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SdfTextInstance {
    // ... existing fields ...

    /// Emboss light direction [x, y] and params [depth, width]
    pub inst_emboss_light: [f32; 4],
    /// Emboss colors: highlight [r, g, b, a]
    pub inst_emboss_highlight: [f32; 4],
    /// Emboss colors: shadow [r, g, b, a]
    pub inst_emboss_shadow: [f32; 4],
    /// Emboss params: [type, softness, _, _]
    /// type: 0=none, 1=emboss, 2=engrave, 3=bevel, 4=pillow
    pub inst_emboss_params: [f32; 4],
}
```

### 2.2 Shader Code

**File:** `src/backend/shaders/sdf_text.wgsl`

```wgsl
// Emboss type constants
const EMBOSS_NONE: u32 = 0u;
const EMBOSS_EMBOSS: u32 = 1u;
const EMBOSS_ENGRAVE: u32 = 2u;
const EMBOSS_BEVEL: u32 = 3u;
const EMBOSS_PILLOW: u32 = 4u;

// Calculate emboss lighting contribution
fn calculate_emboss(
    sd: f32,                    // Signed distance (positive inside)
    light_dir: vec2<f32>,       // Normalized light direction
    depth: f32,                 // Effect intensity
    bevel_width: f32,           // Width of bevel in SDF units
    softness: f32,              // Edge softness
    px_range: f32,              // Screen pixel range for scaling
) -> vec2<f32> {
    // Derive normal from SDF gradient
    let gradient = vec2<f32>(dFdx(sd), dFdy(sd));
    let gradient_len = length(gradient);

    // Flat areas (gradient near zero) get no emboss
    if gradient_len < 0.001 {
        return vec2<f32>(0.0, 0.0);
    }

    // Normal points perpendicular to the edge, into the glyph
    let normal = normalize(gradient);

    // Calculate lighting factor: how much this pixel faces the light
    // Positive = facing light (highlight), negative = facing away (shadow)
    let n_dot_l = dot(normal, light_dir);

    // Apply depth and create separate highlight/shadow factors
    let highlight = max(n_dot_l, 0.0) * depth;
    let shadow = max(-n_dot_l, 0.0) * depth;

    // Modulate by distance from edge (bevel width)
    // Effect is strongest at the edge and falls off inside
    let edge_dist = abs(sd) * px_range;
    let bevel_factor = 1.0 - smoothstep(0.0, bevel_width, edge_dist);

    // Apply softness
    let soft_factor = mix(1.0, bevel_factor, 1.0 - softness);

    return vec2<f32>(highlight * soft_factor, shadow * soft_factor);
}

// In fragment shader, after fill color calculation:
fn apply_emboss(
    base_color: vec3<f32>,
    fill_alpha: f32,
    true_sd: f32,
    emboss_type: u32,
    light_dir: vec2<f32>,
    highlight_color: vec4<f32>,
    shadow_color: vec4<f32>,
    depth: f32,
    width: f32,
    softness: f32,
    px_range: f32,
) -> vec3<f32> {
    if emboss_type == EMBOSS_NONE {
        return base_color;
    }

    var effective_light = light_dir;
    var effective_depth = depth;

    // Engrave inverts the light direction
    if emboss_type == EMBOSS_ENGRAVE {
        effective_light = -light_dir;
    }

    // Pillow emboss: stronger at edges, inverted in center
    if emboss_type == EMBOSS_PILLOW {
        let center_dist = true_sd * px_range;
        let pillow_factor = smoothstep(0.0, width * 2.0, center_dist);
        // Invert effect in center
        effective_light = mix(-light_dir, light_dir, pillow_factor);
        effective_depth = depth * (1.0 - pillow_factor * 0.5);
    }

    let emboss = calculate_emboss(
        true_sd,
        effective_light,
        effective_depth,
        width,
        softness,
        px_range
    );

    // Apply highlight (additive) and shadow (multiply-ish blend)
    var result = base_color;

    // Highlight: add light color
    result = result + highlight_color.rgb * emboss.x * highlight_color.a * fill_alpha;

    // Shadow: darken with shadow color
    result = mix(result, shadow_color.rgb, emboss.y * shadow_color.a * fill_alpha);

    return result;
}
```

### 2.3 Integration in Main Fragment Shader

```wgsl
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // ... existing MTSDF sampling, fill, outline code ...

    // Apply emboss effect (after fill, before glow)
    let emboss_type = u32(in.emboss_params.x);
    if emboss_type != EMBOSS_NONE {
        final_color = apply_emboss(
            final_color,
            fill_alpha,
            true_sd,
            emboss_type,
            in.emboss_light.xy,
            in.emboss_highlight,
            in.emboss_shadow,
            in.emboss_light.z,  // depth
            in.emboss_light.w,  // width
            in.emboss_params.y, // softness
            in.screen_px_range,
        );
    }

    // ... continue with glow, specular, etc ...
}
```

---

## Phase 3: Inner Shadow (Bonus)

**Goal**: Add inner shadow as a related effect (text appears recessed without full emboss lighting).

### 3.1 Inner Shadow API

```rust
/// Inner shadow effect (makes text appear recessed/cut out).
#[derive(Debug, Clone, Copy)]
pub struct InnerShadow {
    /// Shadow color.
    pub color: [f32; 4],
    /// Shadow offset [x, y] in pixels.
    pub offset: [f32; 2],
    /// Shadow blur/softness in pixels.
    pub blur: f32,
    /// How far inside the glyph the shadow extends.
    pub spread: f32,
}

impl TextStyle {
    /// Adds an inner shadow (recessed appearance).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let style = TextStyle::new()
    ///     .fill([0.9, 0.9, 0.9, 1.0])
    ///     .inner_shadow([0.0, 0.0, 0.0, 0.5], [2.0, 2.0], 3.0);
    /// ```
    pub fn inner_shadow(
        mut self,
        color: [f32; 4],
        offset: [f32; 2],
        blur: f32,
    ) -> Self {
        self.inner_shadow = Some(InnerShadow {
            color,
            offset,
            blur,
            spread: blur,
        });
        self
    }
}
```

### 3.2 Shader Implementation

```wgsl
// Inner shadow: sample SDF at offset, shadow where offset is outside glyph
fn calculate_inner_shadow(
    uv: vec2<f32>,
    offset_uv: vec2<f32>,
    blur: f32,
    spread: f32,
    px_range: f32,
    bounds: vec4<f32>,
) -> f32 {
    // Sample SDF at offset position
    let offset_sample = sample_atlas_safe(uv - offset_uv, bounds);
    let offset_sd = median3(offset_sample.r, offset_sample.g, offset_sample.b) - 0.5;

    // Shadow appears where offset sample is outside the glyph
    // (negative SD at offset means that point would be outside)
    let shadow_dist = -offset_sd;
    let shadow = smoothstep(0.0, (blur + spread) / px_range, shadow_dist);

    return shadow;
}
```

---

## Phase 4: Preset Library

**Goal**: Provide common emboss presets for quick styling.

### 4.1 Common Presets

**File:** `src/text/presets.rs` (new)

```rust
//! Pre-configured text styles for common effects.

use super::{EmbossEffect, EmbossType, TextStyle};

/// Preset text styles for common visual effects.
pub struct TextPresets;

impl TextPresets {
    // === Emboss Presets ===

    /// Subtle raised text, good for headings on light backgrounds.
    pub fn subtle_emboss() -> TextStyle {
        TextStyle::new()
            .fill([0.5, 0.5, 0.5, 1.0])
            .emboss_with(
                EmbossEffect::emboss()
                    .depth(0.3)
                    .width(1.5)
                    .colors([1.0, 1.0, 1.0, 0.4], [0.0, 0.0, 0.0, 0.3])
            )
    }

    /// Strong emboss effect, like stamped metal.
    pub fn stamped_metal() -> TextStyle {
        TextStyle::new()
            .fill([0.7, 0.7, 0.75, 1.0])
            .emboss_with(
                EmbossEffect::emboss()
                    .depth(0.7)
                    .width(2.5)
                    .softness(0.2)
                    .colors([1.0, 1.0, 1.0, 0.8], [0.2, 0.2, 0.25, 0.8])
            )
    }

    /// Chiseled stone effect.
    pub fn chiseled() -> TextStyle {
        TextStyle::new()
            .fill([0.6, 0.58, 0.55, 1.0])
            .emboss_with(
                EmbossEffect::bevel()
                    .depth(0.8)
                    .width(3.0)
                    .softness(0.1)
                    .colors([0.9, 0.88, 0.85, 0.9], [0.3, 0.28, 0.25, 0.9])
            )
    }

    // === Engrave Presets ===

    /// Subtle engraved text, like etched glass.
    pub fn etched() -> TextStyle {
        TextStyle::new()
            .fill([0.9, 0.9, 0.92, 0.8])
            .emboss_with(
                EmbossEffect::engrave()
                    .depth(0.4)
                    .width(1.5)
                    .softness(0.4)
            )
    }

    /// Deep engraved text, like carved wood.
    pub fn carved() -> TextStyle {
        TextStyle::new()
            .fill([0.55, 0.45, 0.35, 1.0])
            .emboss_with(
                EmbossEffect::engrave()
                    .depth(0.6)
                    .width(2.0)
                    .softness(0.2)
                    .colors([0.8, 0.7, 0.6, 0.7], [0.2, 0.15, 0.1, 0.8])
            )
    }

    /// Letterpress style (slightly recessed with ink).
    pub fn letterpress() -> TextStyle {
        TextStyle::new()
            .fill([0.15, 0.12, 0.1, 1.0])
            .emboss_with(
                EmbossEffect::engrave()
                    .depth(0.35)
                    .width(1.0)
                    .softness(0.5)
                    .colors([0.95, 0.93, 0.9, 0.3], [0.0, 0.0, 0.0, 0.4])
            )
    }

    // === Bevel Presets ===

    /// Soft pillow effect, like inflated plastic.
    pub fn pillow() -> TextStyle {
        TextStyle::new()
            .fill([0.8, 0.82, 0.85, 1.0])
            .emboss_with(EmbossEffect::pillow().depth(0.5).width(4.0))
    }

    /// Sharp beveled edges, like cut gem.
    pub fn gem_cut() -> TextStyle {
        TextStyle::new()
            .fill([0.4, 0.6, 0.9, 1.0])
            .emboss_with(
                EmbossEffect::bevel()
                    .depth(0.9)
                    .width(2.0)
                    .softness(0.0)
                    .colors([1.0, 1.0, 1.0, 0.9], [0.1, 0.2, 0.4, 0.9])
            )
    }
}
```

---

## Implementation Order

| Phase | Priority | Complexity | Dependencies |
|-------|----------|------------|--------------|
| 1: Emboss API | High | Low | None |
| 2: Shader Implementation | High | Medium | Phase 1 |
| 3: Inner Shadow | Medium | Low | Phase 2 |
| 4: Preset Library | Low | Low | Phase 1-2 |

**Recommended order**: 1 → 2 → 3 → 4

---

## Testing Strategy

### Unit Tests

```rust
#[test]
fn test_emboss_effect_presets() {
    let emboss = EmbossEffect::emboss();
    assert_eq!(emboss.effect_type, EmbossType::Emboss);
    assert!(emboss.depth > 0.0);

    let engrave = EmbossEffect::engrave();
    assert_eq!(engrave.effect_type, EmbossType::Engrave);
}

#[test]
fn test_emboss_light_angle() {
    use std::f32::consts::PI;

    let effect = EmbossEffect::emboss().light_angle(0.0);
    assert!((effect.light_direction[0] - 1.0).abs() < 0.001);
    assert!(effect.light_direction[1].abs() < 0.001);

    let effect = EmbossEffect::emboss().light_angle(PI / 2.0);
    assert!(effect.light_direction[0].abs() < 0.001);
    assert!((effect.light_direction[1] - 1.0).abs() < 0.001);
}

#[test]
fn test_text_style_emboss() {
    let style = TextStyle::new().emboss().fill([0.5, 0.5, 0.5, 1.0]);
    assert_eq!(style.emboss_effect.effect_type, EmbossType::Emboss);
}
```

### Golden Image Tests

```rust
#[test]
#[ignore]
fn golden_embossed_text() {
    let mut harness = CompositorTestHarness::new(400, 200);

    let style = TextStyle::new()
        .fill([0.7, 0.7, 0.7, 1.0])
        .emboss_with(EmbossEffect::emboss().depth(0.6));

    harness.render_text("EMBOSS", 48.0, [50.0, 100.0], style);
    harness.assert_golden("tests/golden/embossed_text/emboss.png");
}

#[test]
#[ignore]
fn golden_engraved_text() {
    let mut harness = CompositorTestHarness::new(400, 200);

    let style = TextStyle::new()
        .fill([0.6, 0.6, 0.6, 1.0])
        .engrave();

    harness.render_text("ENGRAVE", 48.0, [50.0, 100.0], style);
    harness.assert_golden("tests/golden/embossed_text/engrave.png");
}

#[test]
#[ignore]
fn golden_beveled_text() {
    let mut harness = CompositorTestHarness::new(400, 200);

    let style = TextStyle::new()
        .fill([0.5, 0.6, 0.8, 1.0])
        .bevel();

    harness.render_text("BEVEL", 48.0, [50.0, 100.0], style);
    harness.assert_golden("tests/golden/embossed_text/bevel.png");
}

#[test]
#[ignore]
fn golden_preset_comparison() {
    // Render all presets side by side for visual comparison
    let mut harness = CompositorTestHarness::new(800, 600);

    let presets = [
        ("Subtle", TextPresets::subtle_emboss()),
        ("Stamped", TextPresets::stamped_metal()),
        ("Chiseled", TextPresets::chiseled()),
        ("Etched", TextPresets::etched()),
        ("Carved", TextPresets::carved()),
        ("Pillow", TextPresets::pillow()),
    ];

    for (i, (name, style)) in presets.iter().enumerate() {
        let y = 50.0 + (i as f32) * 80.0;
        harness.render_text(name, 36.0, [50.0, y], style.clone());
    }

    harness.assert_golden("tests/golden/embossed_text/presets.png");
}
```

### Visual Demo

Create `examples/embossed_text_demo.rs`:

```rust
// Demonstrates emboss/engrave effects:
// - Side-by-side comparison of emboss vs engrave
// - Interactive light direction (mouse position)
// - Depth/width/softness sliders
// - Preset gallery
// - Animated rotating light source
```

---

## API Ergonomics

### Simple Usage

```rust
// Quick emboss
let style = TextStyle::new().fill([0.7, 0.7, 0.7, 1.0]).emboss();

// Quick engrave
let style = TextStyle::new().fill([0.8, 0.8, 0.8, 1.0]).engrave();

// Quick bevel
let style = TextStyle::new().fill([0.6, 0.7, 0.8, 1.0]).bevel();
```

### Advanced Usage

```rust
// Custom emboss with all parameters
let style = TextStyle::new()
    .fill([0.75, 0.75, 0.78, 1.0])
    .emboss_with(
        EmbossEffect::emboss()
            .light_angle(-std::f32::consts::FRAC_PI_4)  // 45° from top-left
            .colors(
                [1.0, 0.98, 0.95, 0.7],  // Warm highlight
                [0.1, 0.12, 0.15, 0.6],  // Cool shadow
            )
            .depth(0.65)
            .width(2.5)
            .softness(0.25)
    );
```

### Using Presets

```rust
// Use a preset directly
let style = TextPresets::stamped_metal();

// Customize a preset
let style = TextPresets::chiseled()
    .fill([0.8, 0.75, 0.7, 1.0]);  // Warmer stone color
```

---

## Competitive Analysis

| Feature | Photoshop | CSS | TextMeshPro | Lumina (This Plan) |
|---------|-----------|-----|-------------|-------------------|
| Basic emboss | ✅ | ❌ | ✅ | ✅ |
| Engrave | ✅ | ❌ | ✅ | ✅ |
| Bevel | ✅ | ❌ | ✅ | ✅ |
| Pillow emboss | ✅ | ❌ | ❌ | ✅ |
| Light direction | ✅ | ❌ | ✅ | ✅ |
| Depth control | ✅ | ❌ | ✅ | ✅ |
| Custom colors | ✅ | ❌ | ✅ | ✅ |
| Inner shadow | ✅ | ❌ | ✅ | ✅ (Phase 3) |
| Real-time | ❌ | N/A | ✅ | ✅ |
| GPU accelerated | ❌ | Browser | ✅ | ✅ |

Note: CSS has no native emboss/bevel support. It's typically faked with multiple `text-shadow` layers, which is limited and expensive.

---

## Open Questions

1. **Normal map support**: Should we support custom normal maps for detailed surface texture?
   - Recommendation: Optional future enhancement, not in initial implementation

2. **Per-glyph variation**: Should emboss parameters be animatable per-glyph?
   - Recommendation: Yes, light direction animation is a common effect

3. **Interaction with outline**: How should emboss interact with text outlines?
   - Recommendation: Emboss applies to fill only; outline rendered separately

4. **Interaction with glow**: Order of effects?
   - Recommendation: Fill → Emboss → Outline → Shadow → Glow

5. **Performance**: Impact of dFdx/dFdy on mobile/web?
   - Note: These are standard WGSL operations, should be well-supported

---

## Relationship to Other Plans

This plan shares infrastructure with:

- **Emissive Text Plan (Phase 7)**: Specular highlights use the same normal derivation
- **Both use**: `dFdx(sd)`, `dFdy(sd)` for normal calculation
- **Consider**: Shared `derive_normal()` function used by both emboss and specular

Implementation synergy: If implementing both, do emboss first—it validates the normal derivation approach that specular will also use.
