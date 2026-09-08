# Emissive Text Implementation Plan

> **Status:** NOT STARTED. Revised 2026-09-08 after HDR (`hdr` feature:
> `Rgba16Float` intermediate + tone mapping, `src/api/hdr.rs`) and bloom
> (`Renderer::set_bloom_config`, `docs/completed/HDR_BLOOM_PLAN.md`) shipped.
> Phases 5 and 6 below are therefore done — by that work, in a different
> shape than first sketched here — and the `HdrColor` type this plan once
> proposed is unnecessary: `Color` was never clamped, and a fill of
> `Color::linear(0.0, 3.0, 3.0, 1.0)` already reaches the HDR intermediate
> and blooms (proved by `tests/visual/bloom.rs::text_over_a_glowing_element`).
> What remains is the shader glow itself (Phases 2–4) and specular (Phase 7).

This document outlines the implementation of emissive (glowing) text for Lumina. The shader-based glow is the SDR path and defines the glow's radius on every target; under the `hdr` feature, bright text and bright glow additionally bloom with no text-specific code.

## Goals

1. **Shader-based glow** using the existing SDF infrastructure — works on SDR targets, where bloom cannot help
2. **Compose with the shipped HDR path**: an emissive fill or glow above 1.0 blooms through `HdrResolve`; the text pipeline must never clamp colour
3. **One colour type**: emissive colours are ordinary `Color` values, no parallel HDR type

## Current State

| Component | Status | HDR-Ready? |
|-----------|--------|------------|
| MTSDF format | ✅ Alpha channel = true SDF | ✅ Perfect for glow |
| `TextStyle` | ✅ Has outline/shadow | ⚠️ Needs glow fields |
| `sdf_text.wgsl` | ✅ Uses true SDF for effects | ⚠️ Needs glow code |
| SDF range | ⚠️ 4.0px default | ⚠️ Limits glow radius |
| Glyph quad sizing | ⚠️ Tight to glyph | ⚠️ Clips large glows |
| Render targets | ✅ `Rgba16Float` intermediate under `hdr`, sRGB8 otherwise | ✅ Shipped |
| Color types | ✅ `Color` and `[f32; 4]` are unclamped linear floats | ✅ Nothing clamps in the text path |
| Bloom | ✅ `BloomConfig` on the `Renderer` (`hdr` feature) | ✅ Shipped — any pixel above threshold blooms |

---

## Phase 1: API Design

**Goal**: Design color and glow types that work for both shader-based glow (now) and HDR bloom (future).

### 1.1 Emissive colours are plain `Color`

**File:** `src/api/color.rs` (extend existing)

`Color` stores unclamped linear `f32` channels and converts to the `[f32; 4]`
the text pipelines take, so a glow or fill above 1.0 needs no new type. Two
small additions make emissive intent legible:

```rust
impl Color {
    /// Multiplies the colour channels by `intensity`, leaving alpha alone —
    /// the way to say "this emits `intensity` times SDR white".
    ///
    /// ```
    /// let neon = Color::srgb(0.0, 1.0, 1.0).with_intensity(3.0);
    /// assert!(neon.is_hdr());
    /// ```
    pub const fn with_intensity(self, intensity: f32) -> Self { /* r, g, b * intensity */ }

    /// Whether any channel exceeds 1.0 — brighter than SDR white, so it
    /// blooms under the `hdr` feature and clips to white without it.
    pub fn is_hdr(self) -> bool { self.r > 1.0 || self.g > 1.0 || self.b > 1.0 }
}
```

`is_hdr` uses the largest channel, matching the bloom bright pass (a saturated
3x red is HDR even though its luminance is 0.64).

### 1.2 Create `GlowBlendMode` Enum

**File:** `src/api/effects.rs` (new) or `src/text/style.rs`

```rust
/// How the glow effect is composited with the background.
///
/// This matches the blend mode options in Photoshop/Unity for glow effects.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum GlowBlendMode {
    /// Additive (emissive) - glow brightens the scene.
    /// Best for dark backgrounds, neon signs, sci-fi UI.
    /// This is what Unity TextMeshPro and Unreal use by default.
    #[default]
    Additive,

    /// Alpha-blended (occluding) - glow paints over background.
    /// Visible on any background color, similar to CSS text-shadow.
    /// Use when glow must be readable on bright backgrounds.
    Normal,
}
```

### 1.3 Extend `TextStyle` with Glow Parameters

**File:** `src/text/style.rs`

```rust
/// Text styling options for stylized UI rendering.
#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    // ... existing fields ...

    /// Glow color and intensity.
    /// Use HDR values (> 1.0) for brighter glows: under the `hdr` feature
    /// they bloom; on SDR targets they clip to white.
    pub glow_color: Color,

    /// Glow radius in logical pixels.
    /// Determines how far the glow extends from the text edge.
    /// Larger values require increased SDF range in the atlas.
    ///
    /// **SDF Range Limit:** Maximum effective glow is constrained by:
    /// `max_glow_px = sdf_range × (font_size / atlas_glyph_size)`
    ///
    /// With defaults (range=8, glyph_size=48): 48px text → 8px max glow.
    /// Increase `SdfGeneratorConfig::range` for larger glows.
    pub glow_radius: f32,

    /// Glow falloff curve.
    /// - 1.0 = linear falloff
    /// - 2.0 = quadratic (more concentrated near edge)
    /// - 0.5 = square root (more spread out)
    pub glow_power: f32,

    /// Inner glow amount (0.0-1.0).
    /// Blends glow color inside the glyph for a "hot core" effect.
    pub glow_inner: f32,

    /// How the glow is composited with the background.
    /// Default is `Additive` (emissive, like neon lights).
    pub glow_blend_mode: GlowBlendMode,
}

impl TextStyle {
    /// Sets glow effect with color, radius, and optional power.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Neon cyan glow
    /// let style = TextStyle::new()
    ///     .fill([0.5, 1.0, 1.0, 1.0])
    ///     .glow(Color::srgb(0.0, 1.0, 1.0).with_intensity(2.0), 8.0);
    ///
    /// // Subtle warm glow with custom falloff
    /// let style = TextStyle::new()
    ///     .fill([1.0, 0.9, 0.8, 1.0])
    ///     .glow_with_power(Color::srgb(1.0, 0.6, 0.2), 12.0, 0.5);
    /// ```
    pub fn glow(mut self, color: impl Into<Color>, radius: f32) -> Self {
        self.glow_color = color.into();
        self.glow_radius = radius;
        self.glow_power = 1.0;
        self
    }

    /// Sets glow with custom falloff power.
    pub fn glow_with_power(
        mut self,
        color: impl Into<Color>,
        radius: f32,
        power: f32,
    ) -> Self {
        self.glow_color = color.into();
        self.glow_radius = radius;
        self.glow_power = power;
        self
    }

    /// Sets inner glow amount (0.0-1.0).
    pub fn glow_inner(mut self, amount: f32) -> Self {
        self.glow_inner = amount.clamp(0.0, 1.0);
        self
    }

    /// Sets the glow blend mode.
    ///
    /// - `Additive`: Emissive glow that brightens (default, best for dark backgrounds)
    /// - `Normal`: Occluding glow that paints over (visible on any background)
    pub fn glow_blend_mode(mut self, mode: GlowBlendMode) -> Self {
        self.glow_blend_mode = mode;
        self
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            // ... existing defaults ...
            glow_color: Color::TRANSPARENT,
            glow_radius: 0.0,
            glow_power: 1.0,
            glow_inner: 0.0,
            glow_blend_mode: GlowBlendMode::default(),  // Additive
        }
    }
}
```

### 1.4 Update Instance Data

**File:** `src/backend/pipelines/sdf_text.rs`

Add glow parameters to `SdfTextInstance`:

```rust
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SdfTextInstance {
    // ... existing fields ...

    /// Glow color [r, g, b, a] - can be HDR (> 1.0)
    pub inst_glow_color: [f32; 4],
    /// Glow params [radius, power, inner, _reserved]
    pub inst_glow_params: [f32; 4],
}
```

---

## Phase 2: Shader-Based Glow

**Goal**: Implement glow in the SDF fragment shader using the true SDF (alpha channel).

### 2.1 Update Shader Inputs

**File:** `src/backend/shaders/sdf_text.wgsl`

Add to `InstanceInput`:

```wgsl
struct InstanceInput {
    // ... existing fields ...
    @location(13) inst_glow_color: vec4<f32>,
    @location(14) inst_glow_params: vec4<f32>,  // [radius, power, inner, _]
}
```

Add to `VertexOutput`:

```wgsl
struct VertexOutput {
    // ... existing fields ...
    @location(8) glow_color: vec4<f32>,
    @location(9) glow_params: vec4<f32>,
}
```

### 2.2 Implement Glow in Fragment Shader

**File:** `src/backend/shaders/sdf_text.wgsl`

Add after shadow calculation, before final output:

```wgsl
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // ... existing MTSDF sampling and fill/outline/shadow code ...

    // Apply glow if enabled
    let glow_radius = in.glow_params.x;
    let glow_power = in.glow_params.y;
    let glow_inner = in.glow_params.z;

    if in.glow_color.a > 0.0 && glow_radius > 0.0 {
        // Use true SDF (smoother) for glow
        // true_sd is positive inside, negative outside
        // For outer glow, we want falloff as we go more negative (further outside)

        // Outer glow: starts at edge (true_sd = 0) and fades outward
        let outer_dist = -true_sd;  // Positive outside glyph
        let outer_normalized = outer_dist / (glow_radius / px_range);
        let outer_falloff = 1.0 - pow(clamp(outer_normalized, 0.0, 1.0), glow_power);
        let outer_glow = outer_falloff * in.glow_color.a;

        // Inner glow: fades inward from edge
        let inner_dist = true_sd;  // Positive inside glyph
        let inner_normalized = inner_dist / (glow_radius / px_range);
        let inner_falloff = 1.0 - pow(clamp(inner_normalized, 0.0, 1.0), glow_power);
        let inner_glow = inner_falloff * glow_inner * in.glow_color.a * fill_alpha;

        // Combine: outer glow is additive (emissive), inner glow tints fill
        let glow_rgb = in.glow_color.rgb;

        // Outer glow: additive blend behind text (like shadow but additive)
        let outer_visible = outer_glow * (1.0 - final_alpha);
        final_color = final_color + glow_rgb * outer_visible;
        // Don't add to alpha - glow is emissive/additive, not occluding

        // Inner glow: blend with fill color
        final_color = mix(final_color, glow_rgb, inner_glow);
    }

    // Never clamp: the target format decides. An 8-bit sRGB target saturates
    // on store; the hdr feature's Rgba16Float intermediate keeps values above
    // 1.0 so the bloom bright pass can see them.
    return vec4<f32>(final_color, final_alpha);
}
```

### 2.3 Alternative: Separate Glow Render Pass

For larger glows that exceed SDF range, a two-pass approach:

1. **Pass 1**: Render text to intermediate texture (just the glyph shapes)
2. **Pass 2**: Apply blur to create glow, composite with original

This approach is more expensive but allows unlimited glow size. Consider implementing as an optional `TextRenderMode::GlowPass` for demanding effects.

---

## Phase 3: SDF Range Expansion

**Goal**: Increase default SDF range to support larger glows without artifacts.

This phase matches Unity TextMeshPro's approach with their SP/PD (Sampling Point / Padding) ratio system.

### 3.1 The Core Formula

**Maximum Effective Glow Radius:**

```
max_glow_px = sdf_range × (font_size / atlas_glyph_size)
```

| Font Size | SDF Range | Atlas Glyph Size | Max Glow |
|-----------|-----------|------------------|----------|
| 16px      | 8         | 48               | 2.7px    |
| 24px      | 8         | 48               | 4px      |
| 48px      | 8         | 48               | 8px      |
| 72px      | 8         | 48               | 12px     |
| 96px      | 8         | 48               | 16px     |

**Key insight**: Larger rendered font sizes get more glow headroom because the SDF is scaled up.

### 3.2 SDF Range Tradeoffs

Like TextMeshPro's padding system, there's a tradeoff between effect size and quality:

| Range | Max Glow (48px text) | Anti-aliasing Quality | Atlas Memory | Use Case |
|-------|---------------------|----------------------|--------------|----------|
| 4     | 4px                 | Sharpest             | Baseline     | Body text, no effects |
| 8     | 8px (default)       | Good                 | ~1.5x        | Titles, moderate glow |
| 16    | 16px                | Softer               | ~2x          | Large neon effects |
| 32    | 32px                | Soft                 | ~3x          | Extreme effects only |

**Recommendation**: Default to 8, document how to increase for demanding use cases.

### 3.3 Update Default Configuration

**File:** `src/text/sdf_generator.rs`

```rust
impl Default for SdfGeneratorConfig {
    fn default() -> Self {
        Self {
            glyph_size: 48,
            range: 8.0,  // Increased from 4.0 for glow effects
        }
    }
}
```

### 3.4 Document Range/Glow Relationship

Add comprehensive docs to `SdfGeneratorConfig`:

```rust
/// Distance field range (spread) in pixels.
///
/// This determines how far outside the glyph shape distance information
/// is stored. Larger values enable thicker outlines and larger glows,
/// but reduce precision for anti-aliasing.
///
/// # Maximum Glow Radius Formula
///
/// The maximum effective glow radius is:
/// ```text
/// max_glow_px = range × (font_size / glyph_size)
/// ```
///
/// Examples with default settings (range=8, glyph_size=48):
/// - 16px font: max glow = 8 × (16/48) = 2.7px
/// - 48px font: max glow = 8 × (48/48) = 8px
/// - 96px font: max glow = 8 × (96/48) = 16px
///
/// # Guidelines
///
/// | Range | Use Case | Tradeoff |
/// |-------|----------|----------|
/// | 4.0   | Body text, thin outlines | Sharpest AA |
/// | 8.0   | Titles with glow (default) | Balanced |
/// | 16.0  | Large neon effects | Softer AA |
///
/// # Artifacts
///
/// If glow exceeds the range limit, you'll see:
/// - Hard clipping at glyph quad boundaries
/// - Bleeding from adjacent glyphs in the atlas
///
/// To fix: increase `range` and regenerate the atlas, or use
/// `TextRenderMode::GlowPass` for unlimited glow (more expensive).
pub range: f32,
```

### 3.5 Runtime Validation (Matching TextMeshPro's SP/PD Warning)

TextMeshPro warns when effects approach limits. We do the same:

**File:** `src/text/renderer.rs`

```rust
/// Validates glow parameters against SDF range limits.
///
/// Returns the effective (possibly clamped) glow radius and logs a warning
/// if the requested radius exceeds what the SDF can represent.
fn validate_glow_radius(
    &self,
    style: &TextStyle,
    font_size: f32,
    atlas: &SdfAtlas,
) -> f32 {
    if style.glow_radius <= 0.0 {
        return 0.0;
    }

    let max_glow = atlas.range() * (font_size / atlas.glyph_size() as f32);

    // Warn at 90% of limit (like TMP's SP/PD ratio warning)
    if style.glow_radius > max_glow * 0.9 {
        log::warn!(
            "Glow radius {:.1}px approaches SDF limit ({:.1}px). \
             Effects may clip. Solutions:\n\
             - Increase SdfGeneratorConfig.range (currently {:.1})\n\
             - Use smaller glow radius\n\
             - Use TextRenderMode::GlowPass for unlimited glow",
            style.glow_radius,
            max_glow,
            atlas.range()
        );
    }

    // Return clamped value to prevent artifacts
    style.glow_radius.min(max_glow)
}
```

### 3.6 Query Method for Users

Let users check limits programmatically:

```rust
impl SdfAtlas {
    /// Returns the maximum glow radius (in logical pixels) for the given font size.
    ///
    /// Glow effects exceeding this radius will be clipped or show artifacts.
    /// To increase the limit, create the atlas with a larger `range` value.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let max_glow = atlas.max_glow_radius(48.0);  // e.g., 8.0px
    /// if desired_glow > max_glow {
    ///     // Either reduce glow or regenerate atlas with higher range
    /// }
    /// ```
    pub fn max_glow_radius(&self, font_size: f32) -> f32 {
        self.range * (font_size / self.glyph_size as f32)
    }
}
```

---

## Phase 4: Glyph Quad Expansion

**Goal**: Prevent glow clipping by expanding glyph quads beyond tight glyph bounds.

This matches TextMeshPro's `UpdateMeshPadding()` behavior, but is **automatic** rather than requiring explicit calls.

### 4.1 The Problem

By default, glyph quads are sized tightly to the visible glyph bounds. This causes glow to be clipped at the quad edges:

```
┌─────────┐
│  A      │ ← Tight quad bounds
│         │
└─────────┘
   ~~~      ← Glow extends beyond bounds (CLIPPED!)
```

### 4.2 The Solution: Automatic Padding

Expand quads automatically based on glow radius:

```
┌───────────────┐
│               │
│    ┌─────┐    │
│    │  A  │    │ ← Original glyph
│    └─────┘    │
│     ~~~~~     │ ← Glow fits within expanded quad
│               │
└───────────────┘
```

### 4.3 Calculate Required Padding

**File:** `src/text/renderer.rs`

```rust
/// Calculates the quad expansion needed for glow effects.
///
/// This is called automatically during `prepare_buffer_styled` - users
/// don't need to call anything (unlike TextMeshPro's UpdateMeshPadding).
fn calculate_glow_padding(
    style: &TextStyle,
    font_size: f32,
    atlas: &SdfAtlas,
) -> f32 {
    if style.glow_radius <= 0.0 {
        return 0.0;
    }

    // Clamp glow to what SDF can represent
    let max_glow = atlas.max_glow_radius(font_size);
    let effective_glow = style.glow_radius.min(max_glow);

    // Add small margin to prevent edge artifacts
    effective_glow * 1.1
}

pub fn prepare_buffer_styled(
    &mut self,
    buffer: &TextBuffer,
    atlas: &mut SdfAtlas,
    queue: &wgpu::Queue,
    position: [f32; 2],
    style: TextStyle,
) -> Vec<SdfTextInstance> {
    // Validate and get effective glow radius
    let effective_glow = self.validate_glow_radius(&style, font_size, atlas);
    let padding = calculate_glow_padding(&style, font_size, atlas);

    for glyph in glyphs {
        // Original glyph bounds (tight)
        let base_size = glyph.size;
        let base_pos = glyph.position;

        // Expanded bounds for glow
        let expanded_size = [
            base_size[0] + padding * 2.0,
            base_size[1] + padding * 2.0,
        ];
        let expanded_pos = [
            base_pos[0] - padding,
            base_pos[1] - padding,
        ];

        // UV bounds expand proportionally
        let uv_padding = padding / font_size * (1.0 / atlas.glyph_size() as f32);
        let expanded_uv_min = [
            glyph.uv_min[0] - uv_padding,
            glyph.uv_min[1] - uv_padding,
        ];
        let expanded_uv_max = [
            glyph.uv_max[0] + uv_padding,
            glyph.uv_max[1] + uv_padding,
        ];

        instances.push(SdfTextInstance {
            inst_position: expanded_pos,
            inst_size: expanded_size,
            inst_uv_min: expanded_uv_min,
            inst_uv_max: expanded_uv_max,
            inst_glow_color: style.glow_color.to_array(),
            inst_glow_params: [effective_glow, style.glow_power, style.glow_inner, 0.0],
            // ... other fields
        });
    }
}
```

### 4.4 Ensure Atlas Has Padding Data

The SDF atlas already stores distance information outside glyph bounds (that's what `range` controls). We need to ensure:

1. **Atlas stores padded bounds**: The `plane_bounds` from fontdf already includes the range padding
2. **UV coordinates can address it**: Expanded UVs must stay within the glyph's atlas region

**File:** `src/text/atlas.rs`

```rust
/// Glyph location in the atlas, including SDF padding region.
#[derive(Debug, Clone, Copy)]
pub struct SdfGlyphLocation {
    /// UV coordinates of the tight glyph bounds
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],

    /// UV coordinates including the full SDF range padding.
    /// Effects (glow, outline) can extend into this region.
    pub padded_uv_min: [f32; 2],
    pub padded_uv_max: [f32; 2],

    /// How much padding is available (in UV units)
    pub available_padding: f32,
}
```

### 4.5 Performance Consideration: Overdraw

Expanded quads mean more fragments to shade. Mitigate with early discard:

**File:** `src/backend/shaders/sdf_text.wgsl`

```wgsl
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Early out for fully transparent regions
    // (outside both glyph and glow radius)
    let true_sd = /* sample alpha channel */;
    let max_effect_dist = in.glow_params.x;  // glow_radius in SDF units

    if true_sd < -max_effect_dist * 1.2 {
        discard;  // Way outside any visible effect
    }

    // ... rest of shader
}
```

### 4.6 Comparison with TextMeshPro

| Aspect | TextMeshPro | Lumina |
|--------|-------------|--------|
| **Trigger** | Manual `UpdateMeshPadding()` call | Automatic in `prepare_buffer_styled()` |
| **When needed** | After changing material properties | Never - handled automatically |
| **Padding source** | Font asset padding setting | `SdfGeneratorConfig::range` |
| **Overdraw mitigation** | None documented | Early discard in shader |

---

## Phases 5–6: HDR and Bloom (shipped)

Both landed independently of this plan; nothing text-specific remains.

- **HDR target** — under the `hdr` feature the whole frame composes into an
  `Rgba16Float` intermediate and `backend::HdrResolve` resolves it to the
  swapchain: `HdrConfig { operator: AcesFilmic | Reinhard | Passthrough,
  exposure_ev, max_nits }` via `Renderer::set_hdr_config`.
- **Bloom** — `Renderer::set_bloom_config(BloomConfig { threshold, knee,
  intensity, max_mip_levels })`; a 13-tap bright pass over a half-resolution
  mip chain, added back in the tonemap pass. Any pixel whose largest channel
  exceeds the (exposure-scaled) threshold blooms, text included.
- **Testing** — `HeadlessConfig::new(w, h).hdr()` gives a golden harness whose
  readback runs the exact present path; `tests/visual/bloom.rs` shows the
  shape, including text over a glowing element.

### 5.1 The one interaction to design: shader glow under bloom

With bloom on, an additive glow ring whose colour exceeds 1.0 is itself HDR
energy, so the ring blooms too: the shader glow sets the sharp core radius
and bloom extends it softly. Phase 2 should therefore treat `glow_radius` as
the SDR-visible radius and not try to emulate bloom's reach; the
`emissive_text_demo` should show the same style on an SDR and an HDR
surface so the difference is the compositor's, not the style's.

---

## Phase 7: Specular/Reflective Text (Future)

**Goal**: Add metallic/shiny text effects using SDF-derived normals.

### 7.1 Extend TextStyle with Specular Properties

**File:** `src/text/style.rs`

```rust
/// Text styling options for stylized UI rendering.
#[derive(Debug, Clone, Copy)]
pub struct TextStyle {
    // ... existing fields ...

    /// Specular highlight color.
    /// Use HDR values for intense highlights that bloom.
    pub specular_color: Color,

    /// Specular intensity (0.0 = none, 1.0 = full).
    pub specular_intensity: f32,

    /// Shininess/glossiness (1.0 = rough/diffuse, 128.0 = mirror-like).
    /// Controls the tightness of specular highlights.
    pub shininess: f32,

    /// Light direction for specular calculation [x, y, z].
    /// Normalized direction TO the light. Default: [0.5, -0.5, 1.0] (top-right-front).
    pub light_direction: [f32; 3],

    /// Optional environment map for reflections.
    /// If set, text will reflect the environment based on surface normal.
    pub environment_map: Option<TextureId>,

    /// Environment reflection intensity (0.0-1.0).
    pub environment_intensity: f32,
}

impl TextStyle {
    /// Adds specular highlights to text.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Chrome-like text
    /// let style = TextStyle::new()
    ///     .fill([0.8, 0.8, 0.8, 1.0])
    ///     .specular([1.0, 1.0, 1.0, 1.0], 0.8, 64.0);
    ///
    /// // Gold metallic
    /// let style = TextStyle::new()
    ///     .fill([0.83, 0.69, 0.22, 1.0])
    ///     .specular(Color::srgb(1.0, 0.95, 0.7).with_intensity(1.5), 1.0, 32.0);
    /// ```
    pub fn specular(
        mut self,
        color: impl Into<Color>,
        intensity: f32,
        shininess: f32,
    ) -> Self {
        self.specular_color = color.into();
        self.specular_intensity = intensity;
        self.shininess = shininess;
        self
    }

    /// Sets the light direction for specular highlights.
    ///
    /// Direction should be normalized and points TO the light source.
    pub fn light_direction(mut self, direction: [f32; 3]) -> Self {
        self.light_direction = direction;
        self
    }

    /// Adds environment map reflection.
    ///
    /// The environment map should be a cubemap or equirectangular texture.
    pub fn environment(mut self, map: TextureId, intensity: f32) -> Self {
        self.environment_map = Some(map);
        self.environment_intensity = intensity;
        self
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            // ... existing defaults ...
            specular_color: Color::WHITE.with_alpha(0.0),
            specular_intensity: 0.0,
            shininess: 32.0,
            light_direction: [0.5, -0.5, 1.0],  // Top-right-front
            environment_map: None,
            environment_intensity: 0.0,
        }
    }
}
```

### 7.2 Shader Normal Derivation

**File:** `src/backend/shaders/sdf_text.wgsl`

Add normal calculation and specular lighting:

```wgsl
// Derive pseudo-3D normal from SDF gradient
fn derive_normal(sd: f32, uv: vec2<f32>) -> vec3<f32> {
    // Use screen-space derivatives to get SDF gradient
    let gradient = vec2<f32>(dFdx(sd), dFdy(sd));

    // If gradient is too small, return flat normal
    let gradient_length = length(gradient);
    if gradient_length < 0.001 {
        return vec3<f32>(0.0, 0.0, 1.0);
    }

    // Create pseudo-3D normal: XY from gradient, Z pointing out
    // Negative gradient because we want normal pointing away from edge
    let bevel_strength = 0.5;  // Could be a uniform
    return normalize(vec3<f32>(
        -gradient.x * bevel_strength,
        -gradient.y * bevel_strength,
        1.0
    ));
}

// Blinn-Phong specular calculation
fn blinn_phong_specular(
    normal: vec3<f32>,
    light_dir: vec3<f32>,
    view_dir: vec3<f32>,
    shininess: f32,
) -> f32 {
    let half_vec = normalize(light_dir + view_dir);
    let n_dot_h = max(dot(normal, half_vec), 0.0);
    return pow(n_dot_h, shininess);
}

// In fragment shader, after glow calculation:
if in.specular_intensity > 0.0 {
    // Derive normal from true SDF
    let normal = derive_normal(true_sd, in.uv);

    // Light and view directions (view is always straight-on for 2D UI)
    let light_dir = normalize(in.light_direction);
    let view_dir = vec3<f32>(0.0, 0.0, 1.0);

    // Calculate specular
    let spec = blinn_phong_specular(normal, light_dir, view_dir, in.shininess);
    let specular_contrib = in.specular_color.rgb * spec * in.specular_intensity;

    // Add specular (additive for highlights)
    final_color = final_color + specular_contrib * fill_alpha;
}
```

### 7.3 Environment Map Support (Optional)

For true reflections, add environment map sampling:

```wgsl
// Reflect view direction around normal for environment lookup
fn sample_environment(normal: vec3<f32>, view_dir: vec3<f32>) -> vec3<f32> {
    let reflect_dir = reflect(-view_dir, normal);

    // Convert reflection direction to equirectangular UV
    // (Alternatively, use cubemap if available)
    let phi = atan2(reflect_dir.z, reflect_dir.x);
    let theta = asin(reflect_dir.y);
    let env_uv = vec2<f32>(
        phi / (2.0 * 3.14159) + 0.5,
        theta / 3.14159 + 0.5
    );

    return textureSample(environment_map, env_sampler, env_uv).rgb;
}
```

### 7.4 Matcap Alternative (Simpler)

For stylized metallic looks without environment maps, matcap is simpler:

```wgsl
// Matcap lookup - uses normal directly as UV into 2D texture
fn sample_matcap(normal: vec3<f32>) -> vec3<f32> {
    // Transform normal to view space (for 2D UI, normal is already in view space)
    // Map normal XY from [-1,1] to [0,1] for texture lookup
    let matcap_uv = normal.xy * 0.5 + 0.5;
    return textureSample(matcap_texture, matcap_sampler, matcap_uv).rgb;
}
```

### 7.5 Instance Data Extension

**File:** `src/backend/pipelines/sdf_text.rs`

```rust
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SdfTextInstance {
    // ... existing fields ...

    /// Specular color [r, g, b, intensity]
    pub inst_specular: [f32; 4],
    /// Specular params [shininess, env_intensity, _, _]
    pub inst_specular_params: [f32; 4],
    /// Light direction [x, y, z, _]
    pub inst_light_dir: [f32; 4],
}
```

---

## Implementation Order

| Phase | Priority | Complexity | Dependencies |
|-------|----------|------------|--------------|
| 1: HDR-Ready API | High | Low | None |
| 2: Shader Glow | High | Medium | Phase 1 |
| 3: SDF Range | Medium | Low | None |
| 4: Quad Expansion | Medium | Medium | Phase 2 |
| 5: HDR Infrastructure | — | — | Shipped (`hdr` feature) |
| 6: Bloom Post-Process | — | — | Shipped (`BloomConfig`) |
| 7: Specular/Reflective | Low (future) | Medium | Phase 1 |

**Recommended order**: 1 → 2 → 3 → 4 → 7

Phases 1-4 deliver usable emissive text on every target. Specular highlights above 1.0 bloom for free under `hdr` and clip to white on SDR.

---

## Testing Strategy

### Unit Tests

```rust
#[test]
fn color_with_intensity_scales_rgb_only() {
    let c = Color::linear(1.0, 0.5, 0.0, 0.8).with_intensity(2.0);
    assert_eq!((c.r, c.g, c.b, c.a), (2.0, 1.0, 0.0, 0.8));
    assert!(c.is_hdr());
    assert!(!Color::linear(1.0, 1.0, 1.0, 1.0).is_hdr());
}

#[test]
fn test_text_style_glow() {
    let style = TextStyle::new()
        .glow(Color::srgb(0.0, 1.0, 1.0), 8.0);
    assert_eq!(style.glow_radius, 8.0);
    assert_eq!(style.glow_power, 1.0);
}
```

### Golden Image Tests

```rust
#[test]
#[ignore]
fn golden_emissive_text_neon() {
    let mut harness = CompositorTestHarness::new(400, 200);

    let style = TextStyle::new()
        .fill([0.5, 1.0, 1.0, 1.0])
        .glow(Color::srgb(0.0, 1.0, 1.0).with_intensity(1.5), 12.0);

    // Render "NEON" with glow
    harness.render_text("NEON", 48.0, [50.0, 100.0], style);

    harness.assert_golden("tests/golden/emissive_text/neon.png");
}

#[test]
#[ignore]
fn golden_emissive_text_inner_glow() {
    // Test inner glow "hot core" effect
}

#[test]
#[ignore]
fn golden_emissive_text_glow_clipping() {
    // Verify glow doesn't clip at glyph bounds
}
```

### Visual Demo

Create `examples/emissive_text_demo.rs`:

```rust
// Demonstrates various glow effects:
// - Neon signs (cyan, magenta, yellow)
// - Sci-fi UI text
// - Warm ambient glow
// - Animated pulse effect
// - The same styles on an SDR surface and, under `--features hdr`, blooming
```

---

## API Ergonomics

### Simple Usage (Phase 2)

```rust
// Basic neon glow
let style = TextStyle::new()
    .fill([0.0, 1.0, 1.0, 1.0])
    .glow([0.0, 1.0, 1.0, 1.0], 8.0);
```

### Advanced Usage (Phase 2)

```rust
// Sci-fi hologram with inner glow
let style = TextStyle::new()
    .fill([0.8, 0.9, 1.0, 0.9])
    .outline([0.4, 0.6, 1.0, 1.0], 1.0)
    .glow_with_power(Color::srgb(0.3, 0.5, 1.0).with_intensity(2.0), 16.0, 0.7)
    .glow_inner(0.3);
```

### HDR Usage (shipped path)

```rust
// Build with `--features hdr`; bloom is a renderer setting, not a text one.
renderer.set_bloom_config(BloomConfig {
    intensity: 0.3,
    ..Default::default()
});

// The same style now blooms: the 3x magenta ring is HDR energy.
let style = TextStyle::new()
    .glow(Color::srgb(1.0, 0.0, 0.5).with_intensity(3.0), 20.0);
```

---

## Competitive Parity

After Phase 4, Lumina will match Unity TextMeshPro's glow features:

| Feature | TextMeshPro | Lumina (Phase 4) |
|---------|-------------|------------------|
| Outer glow | ✅ | ✅ |
| Inner glow | ✅ | ✅ |
| Glow color | ✅ | ✅ |
| Glow power/falloff | ✅ | ✅ |
| HDR/bloom | ✅ (with URP) | ✅ (`hdr` feature + `BloomConfig`, shipped) |

Bloom parity with TextMeshPro + Unity URP already holds; Phase 4 completes the glow parity.

---

## Resolved Design Decisions

These questions were resolved by analyzing user stories, API design standards, and competitive implementations (Unity TextMeshPro, CSS, Photoshop, Core Animation).

### 1. Glow Compositing Mode

**Decision: Additive by default, with `GlowBlendMode` enum for flexibility.**

| Mode | Use Case | Behavior |
|------|----------|----------|
| `Additive` (default) | Neon signs, sci-fi UI, emissive effects | Brightens scene, best on dark backgrounds |
| `Normal` | Readable on any background | Paints over like CSS text-shadow |

**Rationale:**
- User stories (Marcus's synth UI, Alex's game HUD) prioritize emissive aesthetics
- Unity TextMeshPro and Unreal default to additive
- Photoshop offers both via blend mode selector
- Users wanting occluding can use existing `shadow` API or set `GlowBlendMode::Normal`

### 2. Multiple Glow Layers

**Decision: Single glow initially. API designed for future extension.**

**Rationale:**
- GPU vertex attribute budget is tight (16 locations, all used)
- TextMeshPro only offers single glow - sufficient for AAA games
- `glow_inner` parameter handles "hot core" effect within single glow
- Future: When attribute budget is refactored, can add `.glow_layer()` method

```rust
// Current (Phase 4)
.glow(cyan, 8.0).glow_inner(0.3)

// Future (post attribute refactor)
.glow(cyan, 8.0).glow_layer(white, 24.0)
```

### 3. Animated Glow

**Decision: Inherently animatable. No API changes needed.**

Glow parameters are per-instance data rebuilt each frame. Users simply pass different values:

```rust
fn render(&mut self, time: f32) {
    let pulse = (time * 3.0).sin() * 0.5 + 1.5;
    let style = TextStyle::new()
        .glow(cyan.with_intensity(pulse), 12.0);
    self.draw_text("PULSE", style);
}
```

**Documentation added** to `TextStyle::glow()` noting animation capability.

### 4. Performance Budget

**Decision: <0.5ms for 1000 glowing glyphs at 1080p.**

**Rationale:**
- TextMeshPro achieves ~0.1-0.3ms with same SDF approach
- Glow adds only ~10-15 ALU ops per fragment (no extra texture samples)
- Single draw call preserved
- Early discard optimization reduces overdraw from expanded quads

---

## Performance Documentation

Add to `TextStyle` or module-level docs:

```rust
/// # Performance Characteristics
///
/// Glow effects are implemented entirely in the fragment shader using the
/// existing SDF data. No additional render passes or texture samples.
///
/// ## Cost Breakdown
///
/// | Operation | Cost |
/// |-----------|------|
/// | Sample true SDF | Already done (alpha channel) |
/// | Calculate falloff | ~2-3 ALU ops |
/// | Blend glow color | ~3-4 ALU ops |
/// | Branch on enabled | ~1 cycle |
///
/// **Total: ~10-15 ALU ops** when glow is enabled.
///
/// ## Benchmarks
///
/// Target: <0.5ms for 1000 glowing glyphs at 1080p on modern GPUs.
///
/// ## Optimization Tips
///
/// - Set `glow_radius = 0.0` to completely disable (no shader cost)
/// - Keep glow radius ≤ SDF range limit to avoid quad expansion
/// - Large glows (50+ px) increase overdraw from expanded quads
/// - Use `TextRenderMode::GlowPass` only when SDF limits are insufficient
///
/// ## Early Discard
///
/// Fragments outside all visible effects are discarded early:
/// ```wgsl
/// if true_sd < -max_effect_dist * 1.2 {
///     discard;
/// }
/// ```
/// This mitigates overdraw from expanded glyph quads.
```

### Performance Benchmark Test

```rust
#[test]
#[ignore]
fn benchmark_glow_1000_glyphs() {
    let mut harness = CompositorTestHarness::new(1920, 1080);

    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0])
        .glow(Color::srgb(0.0, 1.0, 1.0).with_intensity(1.5), 12.0);

    // 1000 glyphs
    let text = "ABCDEFGHIJ".repeat(100);

    // Warm up
    for _ in 0..10 {
        harness.render_text(&text, 16.0, [0.0, 0.0], style);
    }

    // Measure
    let start = std::time::Instant::now();
    for _ in 0..100 {
        harness.render_text(&text, 16.0, [0.0, 0.0], style);
    }
    let elapsed = start.elapsed() / 100;

    println!("Glow render time: {:?}", elapsed);
    assert!(
        elapsed < std::time::Duration::from_micros(500),
        "Glow render took {:?}, expected <500µs",
        elapsed
    );
}

#[test]
#[ignore]
fn benchmark_glow_vs_no_glow() {
    // Compare overhead of glow vs plain text
    let mut harness = CompositorTestHarness::new(1920, 1080);
    let text = "ABCDEFGHIJ".repeat(100);

    let plain = TextStyle::new().fill([1.0, 1.0, 1.0, 1.0]);
    let glowing = plain.glow(Color::srgb(0.0, 1.0, 1.0), 8.0);

    let plain_time = measure_render_time(&mut harness, &text, plain, 100);
    let glow_time = measure_render_time(&mut harness, &text, glowing, 100);

    let overhead = glow_time.as_micros() - plain_time.as_micros();
    println!(
        "Plain: {:?}, Glow: {:?}, Overhead: {}µs",
        plain_time, glow_time, overhead
    );

    // Glow should add <50% overhead
    assert!(glow_time < plain_time * 3 / 2);
}
```
