# Emissive Text Implementation Plan

> **Status:** NOT STARTED — HDR rendering has since landed (`hdr` feature: `Rgba16Float` intermediate + tonemap, `src/api/hdr.rs`). Bloom has landed too (`Renderer::set_bloom_config`, `docs/completed/HDR_BLOOM_PLAN.md`, 2026-09-08); nothing blocks this plan now.

This document outlines the implementation of emissive (glowing) text for Lumina, designed to be HDR-ready from the start even though HDR/bloom is a future enhancement.

## Goals

1. **Immediate**: Shader-based glow using existing SDF infrastructure
2. **Future**: HDR color support with bloom post-processing for larger/realistic glows
3. **Design constraint**: API should be HDR-compatible from day one

## Current State

| Component | Status | HDR-Ready? |
|-----------|--------|------------|
| MTSDF format | ✅ Alpha channel = true SDF | ✅ Perfect for glow |
| `TextStyle` | ✅ Has outline/shadow | ⚠️ Needs glow fields |
| `sdf_text.wgsl` | ✅ Uses true SDF for effects | ⚠️ Needs glow code |
| SDF range | ⚠️ 4.0px default | ⚠️ Limits glow radius |
| Glyph quad sizing | ⚠️ Tight to glyph | ⚠️ Clips large glows |
| Render targets | ✅ Rgba8UnormSrgb | ❌ Need Rgba16Float for HDR |
| Color types | ⚠️ `[f32; 4]` clamped 0-1 | ⚠️ Need explicit HDR type |

---

## Phase 1: HDR-Ready API Design

**Goal**: Design color and glow types that work for both shader-based glow (now) and HDR bloom (future).

### 1.1 Create `HdrColor` Type

**File:** `src/api/color.rs` (extend existing)

```rust
/// A color that can represent HDR values (intensity > 1.0).
///
/// For emissive/glowing effects, use values greater than 1.0 to indicate
/// light emission intensity. When HDR rendering is enabled, these values
/// will contribute to the bloom post-process.
///
/// # Examples
///
/// ```
/// // Standard white (SDR)
/// let white = HdrColor::new(1.0, 1.0, 1.0, 1.0);
///
/// // Bright neon cyan (emissive)
/// let neon = HdrColor::new(0.0, 3.0, 3.0, 1.0);  // 3x intensity
///
/// // Subtle warm glow
/// let warm = HdrColor::srgb(1.0, 0.8, 0.5).with_intensity(1.5);
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HdrColor {
    /// Red channel (can exceed 1.0 for HDR)
    pub r: f32,
    /// Green channel (can exceed 1.0 for HDR)
    pub g: f32,
    /// Blue channel (can exceed 1.0 for HDR)
    pub b: f32,
    /// Alpha channel (always 0.0-1.0)
    pub a: f32,
}

impl HdrColor {
    /// Creates a new HDR color.
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Creates an HDR color from sRGB values (0.0-1.0).
    pub const fn srgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    /// Multiplies RGB by intensity factor (for emissive effects).
    pub fn with_intensity(self, intensity: f32) -> Self {
        Self {
            r: self.r * intensity,
            g: self.g * intensity,
            b: self.b * intensity,
            a: self.a,
        }
    }

    /// Returns true if any channel exceeds 1.0 (requires HDR rendering).
    pub fn is_hdr(&self) -> bool {
        self.r > 1.0 || self.g > 1.0 || self.b > 1.0
    }

    /// Returns the maximum channel value (luminance approximation).
    pub fn max_component(&self) -> f32 {
        self.r.max(self.g).max(self.b)
    }

    /// Converts to array format for shaders.
    pub fn to_array(&self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }
}

impl From<[f32; 4]> for HdrColor {
    fn from(arr: [f32; 4]) -> Self {
        Self::new(arr[0], arr[1], arr[2], arr[3])
    }
}

impl From<HdrColor> for [f32; 4] {
    fn from(c: HdrColor) -> Self {
        c.to_array()
    }
}
```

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
    /// Use HDR values (> 1.0) for brighter glows.
    /// When HDR rendering is enabled, this contributes to bloom.
    pub glow_color: HdrColor,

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
    ///     .glow(HdrColor::srgb(0.0, 1.0, 1.0).with_intensity(2.0), 8.0);
    ///
    /// // Subtle warm glow with custom falloff
    /// let style = TextStyle::new()
    ///     .fill([1.0, 0.9, 0.8, 1.0])
    ///     .glow_with_power(HdrColor::srgb(1.0, 0.6, 0.2), 12.0, 0.5);
    /// ```
    pub fn glow(mut self, color: impl Into<HdrColor>, radius: f32) -> Self {
        self.glow_color = color.into();
        self.glow_radius = radius;
        self.glow_power = 1.0;
        self
    }

    /// Sets glow with custom falloff power.
    pub fn glow_with_power(
        mut self,
        color: impl Into<HdrColor>,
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
            glow_color: HdrColor::new(0.0, 0.0, 0.0, 0.0),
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

    // Clamp for SDR output (HDR version won't clamp)
    return vec4<f32>(clamp(final_color, vec3(0.0), vec3(1.0)), final_alpha);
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

## Phase 5: HDR Infrastructure (Future)

**Goal**: Add HDR render target support for true emissive effects with bloom.

### 5.1 HDR Render Target Format

**File:** `src/compositor/config.rs`

```rust
/// Color space and precision for rendering.
#[derive(Debug, Clone, Copy, Default)]
pub enum ColorMode {
    /// Standard dynamic range (8-bit per channel, sRGB).
    /// Emissive colors are clamped to 1.0.
    #[default]
    Sdr,

    /// High dynamic range (16-bit float per channel).
    /// Emissive colors can exceed 1.0 and contribute to bloom.
    Hdr {
        /// Bloom threshold - pixels brighter than this contribute to bloom.
        bloom_threshold: f32,
        /// Bloom intensity multiplier.
        bloom_intensity: f32,
    },
}
```

### 5.2 Conditional Render Target Creation

**File:** `src/compositor/resources.rs`

```rust
fn create_render_targets(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    color_mode: ColorMode,
) -> RenderTargets {
    let format = match color_mode {
        ColorMode::Sdr => wgpu::TextureFormat::Rgba8UnormSrgb,
        ColorMode::Hdr { .. } => wgpu::TextureFormat::Rgba16Float,
    };

    // ... create textures with format ...
}
```

### 5.3 Remove Clamping in HDR Mode

**File:** `src/backend/shaders/sdf_text.wgsl`

```wgsl
// In fragment shader
#ifdef HDR_OUTPUT
    // HDR: preserve full range for bloom extraction
    return vec4<f32>(final_color, final_alpha);
#else
    // SDR: clamp to [0, 1]
    return vec4<f32>(clamp(final_color, vec3(0.0), vec3(1.0)), final_alpha);
#endif
```

Note: WGSL doesn't have preprocessor. Use either:
- Separate shader variants
- Uniform flag checked at runtime
- Pipeline specialization constants (when wgpu supports them)

---

## Phase 6: Bloom Post-Process (Future)

**Goal**: Extract bright pixels and blur them for realistic glow.

### 6.1 Bloom Pipeline

**File:** `src/backend/pipelines/bloom.rs` (new)

```rust
/// Bloom post-processing pipeline.
///
/// Workflow:
/// 1. Threshold pass: Extract pixels where luminance > threshold
/// 2. Downsample passes: Progressive blur at reduced resolution
/// 3. Upsample passes: Blend back up to full resolution
/// 4. Composite pass: Add bloom to original image
pub struct BloomPipeline {
    threshold_pipeline: wgpu::RenderPipeline,
    downsample_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    composite_pipeline: wgpu::RenderPipeline,
    mip_chain: Vec<wgpu::TextureView>,
}

impl BloomPipeline {
    pub fn new(device: &wgpu::Device, width: u32, height: u32, mip_levels: u32) -> Self;

    pub fn encode(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        hdr_scene: &wgpu::TextureView,
        output: &wgpu::TextureView,
        config: &BloomConfig,
    );
}

pub struct BloomConfig {
    pub threshold: f32,      // 1.0 = only HDR pixels bloom
    pub intensity: f32,      // Bloom brightness multiplier
    pub radius: f32,         // Blur radius (affects mip level count)
    pub soft_threshold: f32, // Smoothness of threshold transition
}
```

### 6.2 Integration with Compositor

**File:** `src/compositor/compositor.rs`

```rust
impl Compositor {
    /// Renders with HDR and bloom post-processing.
    pub fn render_hdr(
        &mut self,
        request: RenderRequest,
        bloom_config: Option<BloomConfig>,
    ) -> Result<(), CompositorError> {
        // 1. Render scene to HDR target (Rgba16Float)
        self.render_to_hdr_target(&request)?;

        // 2. Apply bloom if configured
        if let Some(bloom) = bloom_config {
            self.bloom_pipeline.encode(
                &mut encoder,
                &device,
                &queue,
                &self.hdr_scene_view,
                &self.hdr_bloom_view,
                &bloom,
            );
        }

        // 3. Tonemap HDR to SDR output
        self.tonemap_pipeline.encode(
            &mut encoder,
            &self.hdr_scene_view,
            &self.hdr_bloom_view,
            request.output,
            tonemapping_mode,
        );

        Ok(())
    }
}
```

### 6.3 Tonemapping

**File:** `src/backend/pipelines/tonemap.rs` (new)

```rust
/// Tonemapping operators for HDR to SDR conversion.
#[derive(Debug, Clone, Copy, Default)]
pub enum TonemapOperator {
    /// Simple Reinhard (x / (1 + x))
    Reinhard,
    /// ACES filmic curve (default, matches film look)
    #[default]
    Aces,
    /// Uncharted 2 filmic
    Uncharted2,
    /// No tonemapping (clamp only) - for testing
    None,
}
```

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
    pub specular_color: HdrColor,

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
    ///     .specular(HdrColor::srgb(1.0, 0.95, 0.7).with_intensity(1.5), 1.0, 32.0);
    /// ```
    pub fn specular(
        mut self,
        color: impl Into<HdrColor>,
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
            specular_color: HdrColor::new(1.0, 1.0, 1.0, 0.0),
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
| 5: HDR Infrastructure | Low (future) | Medium | Phase 1-4 |
| 6: Bloom Post-Process | Low (future) | High | Phase 5 |
| 7: Specular/Reflective | Low (future) | Medium | Phase 1, benefits from 5 |

**Recommended order**: 1 → 2 → 3 → 4 → (pause) → 5 → 6 → 7

Phases 1-4 deliver usable emissive text. Phases 5-7 can be added later without API changes.

Note: Phase 7 can be implemented before Phase 5-6 if specular highlights are needed without HDR bloom. The specular calculation works in SDR mode (highlights just clamp to 1.0).

---

## Testing Strategy

### Unit Tests

```rust
#[test]
fn test_hdr_color_intensity() {
    let c = HdrColor::srgb(1.0, 0.5, 0.0).with_intensity(2.0);
    assert_eq!(c.r, 2.0);
    assert_eq!(c.g, 1.0);
    assert!(c.is_hdr());
}

#[test]
fn test_text_style_glow() {
    let style = TextStyle::new()
        .glow(HdrColor::srgb(0.0, 1.0, 1.0), 8.0);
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
        .glow(HdrColor::srgb(0.0, 1.0, 1.0).with_intensity(1.5), 12.0);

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
// - Comparison: SDR clamped vs HDR bloom (when available)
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
    .glow_with_power(HdrColor::srgb(0.3, 0.5, 1.0).with_intensity(2.0), 16.0, 0.7)
    .glow_inner(0.3);
```

### Future HDR Usage (Phase 5+)

```rust
// Same API, but intensity values actually bloom
let compositor = CompositorBuilder::new()
    .color_mode(ColorMode::Hdr {
        bloom_threshold: 1.0,
        bloom_intensity: 0.5,
    })
    .build(&device, &queue)?;

// Existing glow code works unchanged, but now blooms!
let style = TextStyle::new()
    .glow(HdrColor::srgb(1.0, 0.0, 0.5).with_intensity(3.0), 20.0);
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
| HDR/bloom | ✅ (with URP) | ❌ (Phase 6) |

After Phase 6, Lumina will have parity with TextMeshPro + Unity URP bloom.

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
        .glow(HdrColor::srgb(0.0, 1.0, 1.0).with_intensity(1.5), 12.0);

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
    let glowing = plain.glow(HdrColor::srgb(0.0, 1.0, 1.0), 8.0);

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
