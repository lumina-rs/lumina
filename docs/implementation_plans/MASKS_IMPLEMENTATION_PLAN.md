# Masks Implementation Plan

**Status:** ALL PHASES COMPLETE — Phase 1 (shape-based alpha masking) COMPLETE. Phase 2 (texture masks) COMPLETE. Phase 3 (nested stencil masks) COMPLETE. Phase 4 (view-masking-view) COMPLETE.

**What's done:**
- Phase 1: Shape-based alpha masking with feathering via `alpha_mask: Option<Shape>` on Style + RTT compositing, inherited by children, golden tests in `tests/visual/alpha_masks.rs`, demos in `examples/effects/alpha_mask_demo.rs` and `examples/effects/clip_shape_demo.rs`.
- Phase 2: Texture-based alpha/luminance masking (`src/api/mask.rs`, `src/backend/shaders/texture_mask.wgsl`, `src/backend/pipelines/texture_mask.rs`, `src/compositor/clipped/filter_layer.rs`) via `Style`/`View::{texture_mask, texture_mask_config}` and declarative `View::{texture_mask_image, texture_mask_image_config}`, masking entire subtrees (backgrounds, images, gradients, backdrop blur, children, and text), supporting `MaskFit::{Fill, Cover, Contain, None}`, `MaskMode::{Alpha, Luminance}`, `offset`, `invert`, soft `blur(0..=64)` via `BlurPipeline`, `Filter::DropShadow` silhouette following, `LayerFilterCache` + `DamageTracker` invalidation via `TextureStamp`, and 8 Metal GPU tests in `tests/features/texture_mask.rs`.
- Phase 3: Nested stencil masks (`MAX_STENCIL_MASK_DEPTH = 255`, `Dropped::StencilMaskDepth`, `ClipRegion::rotation`, `PositionedText::clip_shapes`, `SdfPipeline::create_stencil_increment_variant`, `src/compositor/clipped/stencil.rs`, stencil-tested variants on `TextPipeline`/`ColorTextPipeline`/`StyledTextPipeline`/`SdfTextPipeline`) intersecting arbitrary nested `clip_shape` hierarchies in a single `Equal` + `IncrementClamp` stencil pass across quads, backdrop blurs, and all glyph lanes, cleanly isolating siblings and nested RTTs.
- Phase 4: View-masking-view (`View::mask`, `View::mask_with`, `ViewMaskConfig`, `ViewMaskData`, `ViewTree::mask_trees`, `CompositorResources::view_mask_pool`, premultiplied Rec. 709 luminance mode in `texture_mask.wgsl`, `src/compositor/clipped/filter_layer.rs`) laying out mask subtrees in local `[0..w, 0..h]` coordinates isolated from sibling layout/hit-testing/focus/a11y, rendering gradients/shapes/children/images/text into pooled mask RTTs, composing with `invert`/`blur`/`offset`/`Filter::DropShadow`, and invalidating `SceneCache`, `LayerFilterCache`, and `DamageTracker` cleanly. Verified by unit tests + 8 Metal GPU tests in `tests/features/nested_and_view_masks.rs`.

## Overview

Lumina supports three masking strategies, each suited to different use cases:

| Strategy | API | Mechanism | Edge Quality | Cost |
|----------|-----|-----------|-------------|------|
| **Scissor clip** | `overflow: Hidden` | Hardware scissor rect | Hard, axis-aligned | Free |
| **Shape clip** | `clip_shape(Shape)` | Stencil buffer SDF | Hard, arbitrary shape | Cheap (stencil pass) |
| **Shape alpha mask** | `alpha_mask(Shape)` | RTT + R8 mask compositing | Soft/feathered | Moderate (offscreen) |
| **Texture mask** | `texture_mask(TextureId)` | MaterialBuffer + shader sampling | Texture-defined | Cheap (1 sample/frag) |

This plan covers **Phase 2: texture-based masks** — using a texture's alpha (or luminance) channel to control element visibility. Geometric clipping (CSS `clip-path` style) is handled by the existing `clip_shape` infrastructure.

## Design Decisions

Reviewed against Core Animation, CSS `mask-image`, SwiftUI `.mask()`, and Flutter `ShaderMask`:

### 1. Mask Coordinate Space: Independent Control

Masks have their own positioning/sizing, independent of the element's texture. This matches CSS behavior and covers use cases where a mask should fill an element regardless of texture tiling.

### 2. Mask Animation: Supported (No Special API)

Masks animate through the existing animation system. Users update `TextureMaskConfig` fields (offset, texture ID) like any other style property. No mask-specific animation API needed.

### 3. Mask Softness: Blur Radius (Core Animation Model)

Soft edges via `blur_radius` on `TextureMaskConfig`, matching how Core Animation applies filters to mask layers. Only pays blur cost when `blur_radius > 0`. Blur radius is clamped to `0.0..=64.0` to prevent excessive GPU work.

### 4. Mask Modes: Alpha and Luminance

Supports both alpha masks (default) and luminance masks (use brightness as alpha), matching CSS `mask-mode`. Luminance uses the sRGB Rec. 709 formula: `0.2126*R + 0.7152*G + 0.0722*B`.

### 5. Effect Interaction Order

- Mask applies to content
- Shadow follows masked shape (not clipped rectangular)
- Border clips inside mask
- Backdrop blur clips to masked region

### 6. API Placement: On Style

Mask is a style property, not a wrapper/modifier. Matches CSS model and our flat-structure API design. Named `texture_mask` to distinguish from the existing shape-based `alpha_mask`.

### 7. Single Mask Per Element (Future-Compatible)

Initial implementation supports one mask. API is designed so `texture_masks(&[...])` can be added later without breaking changes.

### 8. Data Lives in MaterialBuffer (Not Vertex Attributes)

Mask configuration is stored in `QuadMaterial` (GPU storage buffer), not as vertex attributes. This follows the established pattern — every other effect (border, shadow, gradient, backdrop blur, optical effects, ripples, reveal) already lives in `QuadMaterial`. No new pipeline or instance type is needed.

**Why not vertex attributes?** QuadInstance uses 8 of 16 locations (2-9). While there's room, the MaterialBuffer pattern is the correct architectural choice:
- All other per-quad effect data already lives there
- No shader/pipeline duplication needed
- All effects compose naturally (texture mask + gradient + shadow = just works)
- Zero overhead for non-masked quads (`mask_texture_id == 0` → skip)

## Current Infrastructure

### Shape-Based Masking (Phase 1 — Complete)

- **`alpha_mask: Option<Shape>`** on `Style` — feathered SDF masking via RTT compositing
- **`clip_shape: Option<Shape>`** on `Style` — hard-edge stencil-based clipping
- **`AlphaMaskRegion`** / **`ClipRegion`** / **`ClippedQuadGroup`** in `src/layout/types.rs`
- **`MaskedBlitPipeline`** in `src/backend/pipelines/blit.rs` — composites RTT through mask
- **`AlphaMaskTargets`** in `src/compositor/resources.rs` — paired RTT + R8 textures
- **`SdfStencilPipeline`** / **`SdfMaskWritePipeline`** — stencil and mask write variants
- **`DepthStencilBuffer`** in `src/backend/render_targets.rs`

### QuadInstance Structure (108 bytes, 8 locations)

```
loc 2: position     [f32; 3]   — x, y, z
loc 3: size         [f32; 2]   — width, height
loc 4: rotation     [f32; 4]   — quaternion
loc 5: scale        [f32; 3]   — sx, sy, sz
loc 6: origin       [f32; 3]   — transform origin
loc 7: color        [f32; 4]   — rgba
loc 8: radii        [f32; 4]   — corner radii
loc 9: material_flags [u32; 4] — material_id, flags, texture_layer, polygon_id
```

**8 locations free (10-15).** No vertex attribute pressure — but mask data belongs in MaterialBuffer regardless.

### QuadMaterial (480 bytes, storage buffer)

Contains: border, shadow, gradient, style transforms, texture, backdrop blur, optical effects (specular, surface, inset, fresnel), dynamic lighting, corner smoothing, UV displacement, glass fill/tint, ripples, reveal highlight.

Mask fields will extend this struct.

## API Design

### Core Types

```rust
/// How the mask texture fits within element bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MaskFit {
    /// Stretch to fill element bounds exactly (may distort aspect ratio).
    #[default]
    Fill,
    /// Scale to cover element, cropping if needed (preserves aspect ratio).
    Cover,
    /// Scale to fit inside element, letterboxing if needed.
    Contain,
    /// Use mask's natural size, no scaling. Excess is clipped to element bounds.
    None,
}

/// How to interpret the mask texture.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MaskMode {
    /// Use the mask texture's alpha channel.
    #[default]
    Alpha,
    /// Use the mask texture's luminance (brightness) as alpha.
    /// Luminance = 0.2126*R + 0.7152*G + 0.0722*B (sRGB Rec. 709)
    Luminance,
}

/// Configuration for texture-based masking.
///
/// Controls how a texture is used to mask (clip) an element's visibility.
/// Where the mask is opaque, the element is visible; where transparent,
/// the element is hidden.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureMaskConfig {
    /// The mask texture ID.
    pub texture: TextureId,
    /// How the mask fits within element bounds.
    pub fit: MaskFit,
    /// Offset from element origin, in logical pixels.
    pub offset: (f32, f32),
    /// Whether to invert the mask (render where mask is transparent).
    pub invert: bool,
    /// Blur radius applied to mask texture before masking. 0.0 = sharp edges.
    /// Clamped to 0.0..=64.0.
    pub blur_radius: f32,
    /// How to interpret the mask texture.
    pub mode: MaskMode,
}

impl Default for TextureMaskConfig {
    fn default() -> Self {
        Self {
            texture: TextureId::NONE,
            fit: MaskFit::Fill,
            offset: (0.0, 0.0),
            invert: false,
            blur_radius: 0.0,
            mode: MaskMode::Alpha,
        }
    }
}

/// Maximum blur radius for mask textures (prevents excessive GPU work).
pub const MAX_MASK_BLUR_RADIUS: f32 = 64.0;

impl TextureMaskConfig {
    pub const fn new(texture: TextureId) -> Self {
        Self {
            texture,
            fit: MaskFit::Fill,
            offset: (0.0, 0.0),
            invert: false,
            blur_radius: 0.0,
            mode: MaskMode::Alpha,
        }
    }

    pub const fn fit(mut self, fit: MaskFit) -> Self {
        self.fit = fit;
        self
    }

    pub const fn offset(mut self, x: f32, y: f32) -> Self {
        self.offset = (x, y);
        self
    }

    pub const fn invert(mut self) -> Self {
        self.invert = true;
        self
    }

    /// Sets blur radius, clamped to 0.0..=64.0.
    pub fn blur(mut self, radius: f32) -> Self {
        self.blur_radius = radius.clamp(0.0, MAX_MASK_BLUR_RADIUS);
        self
    }

    pub const fn luminance(mut self) -> Self {
        self.mode = MaskMode::Luminance;
        self
    }
}
```

### Style Integration

```rust
impl Style {
    /// Sets a texture mask with default settings (fill, no blur, alpha mode).
    ///
    /// The mask texture's alpha channel determines element visibility.
    /// Where the mask is opaque, the element is visible; where transparent,
    /// the element is clipped.
    ///
    /// For shape-based masking with feathered edges, see [`alpha_mask`](Self::alpha_mask).
    /// For hard-edge shape clipping, see [`clip_shape`](Self::clip_shape).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let style = Style::new()
    ///     .background(Color::RED)
    ///     .texture_mask(circular_mask_texture);
    /// ```
    pub const fn texture_mask(mut self, texture: TextureId) -> Self {
        self.texture_mask_config = Some(TextureMaskConfig::new(texture));
        self
    }

    /// Sets a texture mask with full configuration.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let style = Style::new()
    ///     .background(gradient)
    ///     .texture_mask_config(TextureMaskConfig::new(grunge_texture)
    ///         .fit(MaskFit::Cover)
    ///         .blur(4.0)
    ///         .luminance());
    /// ```
    pub const fn texture_mask_config(mut self, config: TextureMaskConfig) -> Self {
        self.texture_mask_config = Some(config);
        self
    }
}
```

### Usage Examples

```rust
// Simple circular avatar mask
View::new()
    .size(100.0, 100.0)
    .background(avatar_image)
    .texture_mask(circle_texture)

// Soft vignette using luminance mask
View::new()
    .size(800.0, 600.0)
    .background(photo)
    .texture_mask_config(TextureMaskConfig::new(radial_gradient)
        .luminance()
        .blur(20.0))

// Reveal animation (offset animates over time)
View::new()
    .background(content)
    .texture_mask_config(TextureMaskConfig::new(wipe_mask)
        .offset(reveal_offset, 0.0))

// Inverted mask (punch a hole)
View::new()
    .background(frosted_glass)
    .texture_mask_config(TextureMaskConfig::new(circle_texture)
        .invert())

// Texture mask + gradient + shadow all compose naturally
View::new()
    .background(Color::RED)
    .gradient(Gradient::linear(Color::BLUE, Color::GREEN))
    .shadow(8.0)
    .texture_mask(star_texture)
```

### Masking Strategy Cheat Sheet

```rust
// Hard circle clip (stencil, no offscreen cost)
Style::new().clip_shape(Shape::Ellipse)

// Soft circle mask with feathered edge (RTT, SDF-based)
Style::new().alpha_mask(Shape::Ellipse).alpha_mask_feather(8.0)

// Texture-defined mask (fragment shader, image-based)
Style::new().texture_mask(grunge_texture_id)
```

## Implementation Phases

### Phase 2: Texture-Based Masks — ✅ IMPLEMENTED

> **Shipped via `FilterRegion` + dedicated `TextureMaskPipeline` (`texture_mask.wgsl`) rather than `QuadMaterial` in `sdf.wgsl`:** Because `sdf.wgsl` binds one texture per draw call (no global `texture_atlas`) and cannot mask child views or text, routing `texture_mask` through `FilterRegion`'s unified subtree RTT + `TextureMaskPipeline` masks the element **and all descendants** (images, gradients, backdrop blur, child views, and text), adds **0 bytes** to `QuadMaterial` and **0 extra samples** to unmasked quads, uses exact `TextureManager::dimensions` for `MaskFit`, applies masks before `Filter::DropShadow` so shadows follow the masked silhouette, blurs soft masks cleanly in linear alpha via `BlurPipeline`, and caches static masked subtrees in `LayerFilterCache` with automatic `TextureStamp` invalidation.

<details>
<summary>Original pre-implementation sketch</summary>

**Goal:** Image-driven masking via MaterialBuffer + SDF shader sampling.

#### 2A: API Types

- Add `MaskFit`, `MaskMode`, `TextureMaskConfig` to `src/api/mask.rs`
- Add `texture_mask_config: Option<TextureMaskConfig>` to `Style`
- Add `texture_mask()` and `texture_mask_config()` builder methods
- Re-export from `src/lib.rs`

#### 2B: MaterialBuffer Extension

Add mask fields to `QuadMaterial` (Rust) and `QuadMaterial` (WGSL):

```rust
// In QuadMaterial — appended after reveal_color
// === Texture Mask (mask_texture_id 0 = disabled) ===
/// Mask texture ID. 0 = no mask.
pub mask_texture_id: u32,
/// Mask mode: 0 = Alpha, 1 = Luminance.
pub mask_mode: u32,
/// Mask fit: 0 = Fill, 1 = Cover, 2 = Contain, 3 = None.
pub mask_fit: u32,
/// Mask invert: 0 = normal, 1 = inverted.
pub mask_invert: u32,
/// Mask offset [x, y] in logical pixels.
pub mask_offset: [f32; 2],
/// Mask blur radius. 0.0 = sharp edges. Max 64.0.
pub mask_blur_radius: f32,
/// Padding for GPU alignment.
pub _pad_mask: f32,
```

```wgsl
// In WGSL QuadMaterial struct — appended after reveal_color
// Texture mask (mask_texture_id 0 = disabled)
mask_texture_id: u32,
mask_mode: u32,       // 0=alpha, 1=luminance
mask_fit: u32,        // 0=fill, 1=cover, 2=contain, 3=none
mask_invert: u32,     // 0=normal, 1=inverted
mask_offset_x: f32,
mask_offset_y: f32,
mask_blur_radius: f32,
_pad_mask: f32,
```

**Size impact:** QuadMaterial grows from 480 → 512 bytes (clean power-of-two). Update `QUAD_MATERIAL_WGSL_SIZE` constant accordingly.

**Why this is correct:**
- Follows the established `material_id → QuadMaterial` storage buffer pattern
- All other effects (border, shadow, gradient, backdrop, optical, ripples, reveal) live here
- No new pipeline, no new instance type, no shader duplication
- All effects compose naturally — masked quads still get gradients, shadows, etc.
- Zero overhead for non-masked quads (`mask_texture_id == 0`)

#### 2C: Shader Implementation

**Critical: WGSL uniform control flow.** `textureSample` cannot appear inside branches that depend on per-fragment data. All samples must be unconditional.

```wgsl
// Mask UV calculation (called for every fragment — branchless)
fn compute_mask_uv(local_uv: vec2<f32>, fit: u32, offset: vec2<f32>,
                   quad_size: vec2<f32>, mask_size: vec2<f32>) -> vec2<f32> {
    // Fill: local_uv maps directly (stretch to fit)
    var uv = local_uv;

    // Cover: scale to fill, crop excess (preserve aspect ratio)
    let aspect_quad = quad_size.x / quad_size.y;
    let aspect_mask = mask_size.x / mask_size.y;
    let cover_scale = select(
        vec2<f32>(1.0, aspect_quad / aspect_mask),
        vec2<f32>(aspect_mask / aspect_quad, 1.0),
        aspect_quad > aspect_mask
    );
    let cover_uv = (local_uv - 0.5) * cover_scale + 0.5;

    // Contain: scale to fit inside, letterbox (preserve aspect ratio)
    let contain_scale = select(
        vec2<f32>(aspect_mask / aspect_quad, 1.0),
        vec2<f32>(1.0, aspect_quad / aspect_mask),
        aspect_quad > aspect_mask
    );
    let contain_uv = (local_uv - 0.5) * contain_scale + 0.5;

    // None: natural size (mask pixels map 1:1 to element pixels)
    let none_uv = local_uv * quad_size / mask_size;

    // Select fit mode branchlessly
    uv = select(uv, cover_uv, fit == 1u);
    uv = select(uv, contain_uv, fit == 2u);
    uv = select(uv, none_uv, fit == 3u);

    // Apply offset (normalized to element bounds)
    uv += offset / quad_size;

    return uv;
}

// In fragment shader main, after computing base SDF alpha:

// --- Texture mask sampling (unconditional for WGSL safety) ---
let mask_offset = vec2<f32>(mat.mask_offset_x, mat.mask_offset_y);
let mask_uv = compute_mask_uv(local_uv, mat.mask_fit, mask_offset, size, size);
let mask_sample = textureSample(texture_atlas, texture_sampler, mask_uv);

// Compute mask value: alpha or luminance (sRGB Rec. 709)
let mask_lum = dot(mask_sample.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
let mask_raw = select(mask_sample.a, mask_lum, mat.mask_mode == 1u);

// Apply inversion
let mask_value = select(mask_raw, 1.0 - mask_raw, mat.mask_invert == 1u);

// Apply only when mask is active (identity = 1.0 when disabled)
let mask_factor = select(1.0, mask_value, mat.mask_texture_id > 0u);
alpha *= mask_factor;
```

**Note on `textureSample` placement:** The sample uses `texture_atlas` which is already bound. The mask texture is loaded into the texture atlas alongside content textures, referenced by `mask_texture_id`. The sample is always executed but its result is discarded when `mask_texture_id == 0`.

#### 2D: Mask Blur Support

When `blur_radius > 0`, the compositor routes through the existing `AlphaMaskTargets`:

1. Render mask texture to temporary R8 texture
2. Apply existing blur pipeline to the R8 texture
3. Use blurred R8 result as the mask source
4. Cache blurred masks when mask texture + blur_radius are unchanged between frames

When `blur_radius == 0`, the mask is sampled directly in the SDF fragment shader — no extra passes.

#### 2E: Style → QuadMaterial Translation

In the layout/compositor path that builds `QuadMaterial` from `Style`:

```rust
// When building QuadMaterial from Style
if let Some(ref mask_config) = style.texture_mask_config {
    material.mask_texture_id = mask_config.texture.0;
    material.mask_mode = mask_config.mode as u32;
    material.mask_fit = mask_config.fit as u32;
    material.mask_invert = if mask_config.invert { 1 } else { 0 };
    material.mask_offset = [mask_config.offset.0, mask_config.offset.1];
    material.mask_blur_radius = mask_config.blur_radius;
}
```

#### 2F: Golden Tests

- `texture_mask_circular` — red square with circular alpha texture → corners transparent
- `texture_mask_inverted` — inverted mask → hole in center
- `texture_mask_luminance` — grayscale gradient as mask → fade effect
- `texture_mask_soft_edge` — mask with `blur_radius > 0` → softened edges
- `texture_mask_with_gradient` — mask + gradient compose correctly
- `texture_mask_with_shadow` — shadow follows masked shape
- `texture_mask_with_backdrop_blur` — blur clips to masked region
- `texture_mask_offset` — offset shifts mask position

</details>

### Phase 3: Nested Stencil Masks

**Goal:** Support nested masking hierarchies using the existing stencil buffer infrastructure.

**Prerequisite:** The stencil buffer infrastructure already exists (`StencilMode`, `SdfStencilPipeline`, `DepthStencilBuffer`). This phase adds the nesting depth management.

#### 3A: Mask Stack

```rust
/// Maximum nesting depth for stencil-based masks.
pub const MAX_MASK_DEPTH: u8 = 8;

struct MaskStack {
    depth: u8,
}

impl MaskStack {
    fn push(&mut self) -> Result<u8, RenderError> {
        if self.depth >= MAX_MASK_DEPTH {
            return Err(RenderError::MaskNestingTooDeep {
                max: MAX_MASK_DEPTH,
                suggestion: "Flatten mask hierarchy or use texture-based masks",
            });
        }
        self.depth += 1;
        Ok(self.depth)
    }

    fn pop(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}
```

#### 3B: Multi-Pass Rendering

- Pass 1: Render mask shapes with `StencilMode::Write { reference: depth }`
- Pass 2: Render content with `StencilMode::Test { reference: depth, compare: Equal }`

#### 3C: ViewTree Integration

- Track mask relationships in view hierarchy
- Generate separate mask quad lists per nesting level

### Phase 4: View-Level Masking (Future)

**Goal:** Allow masking one View with another View's rendered output.

```rust
View::new()
    .id("content")
    .mask_view("mask-shape")  // Use another view as mask
```

This depends on Phase 3 infrastructure and is not required for initial release.

## Effect Interaction Details

### Render Order

```
1. If texture mask has blur_radius > 0:
   a. Render mask texture to temp R8 buffer
   b. Apply blur pipeline to R8 buffer
   c. Use blurred result as mask source in shader

2. Compute masked content alpha:
   content_alpha * mask_factor
   (mask_factor = 1.0 when no mask, allowing branchless composition)

3. Render backdrop blur (if any):
   - Sample from masked region only
   - Blur clips to mask shape

4. Render content with masked alpha

5. Render shadow:
   - Shadow shape follows masked alpha
   - NOT rectangular shadow clipped to mask

6. Render border:
   - Border clips inside mask bounds
   - Does NOT follow mask edge (would require SDF of mask texture)
```

### Shadow Behavior

Shadows follow the masked shape because the shadow is computed from the element's alpha, which includes the mask:

```wgsl
// Shadow uses same alpha as content (mask already applied)
let shadow_alpha = compute_shadow_sdf(position) * masked_alpha;
```

This matches Core Animation and SwiftUI behavior where a circular mask produces a circular shadow.

## Testing Strategy

### Golden Tests

```rust
#[test]
#[ignore]
fn texture_mask_circular() {
    // Red square with circular alpha texture mask
    // Corners should be transparent
    let harness = CompositorTestHarness::new(200, 200);
    // ... render and compare to golden
}

#[test]
#[ignore]
fn texture_mask_luminance_gradient() {
    // Element masked by grayscale gradient in luminance mode
    // Should fade from visible to transparent
}

#[test]
#[ignore]
fn texture_mask_shadow_follows_shape() {
    // Masked element with shadow
    // Shadow should be circular, not clipped rectangle
}

#[test]
#[ignore]
fn texture_mask_with_backdrop_blur() {
    // Masked element with backdrop blur
    // Blur should only appear in masked region
}

#[test]
#[ignore]
fn texture_mask_blur_soft_edge() {
    // Mask with blur_radius > 0
    // Edges should be softened compared to sharp mask
}

#[test]
#[ignore]
fn texture_mask_with_gradient() {
    // Masked element with gradient background
    // Gradient should render fully, then be masked
}

#[test]
#[ignore]
fn mask_nested_stencil() {
    // Two nested masks using stencil buffer
    // Content visible only in intersection
}
```

### Unit Tests

- `TextureMaskConfig` builder methods (all combinator functions)
- `MaskFit` UV calculation for each mode
- `blur_radius` clamping to `0.0..=64.0`
- `MaskMode` luminance coefficient correctness
- Stencil reference value management (Phase 3)

## Performance Considerations

1. **Texture masks (no blur):** Single texture sample per fragment, branchless composition — negligible cost. Non-masked quads pay zero cost (`mask_texture_id == 0` → `mask_factor = 1.0`).

2. **Texture masks (with blur):** One blur pass per unique mask+blur_radius combination. Reuses existing blur pipeline. Cache blurred results for static masks across frames.

3. **Stencil masks:** Extra render passes proportional to nesting depth. Typically 1-2 passes for most UIs.

4. **Batching:** All quads use the same SDF pipeline regardless of masking. No pipeline switches, no batching disruption.

5. **MaterialBuffer growth:** 480 → 512 bytes per material. Power-of-two alignment is cache-friendly. Most elements share materials (default material at index 0).

## Future Expansion

### Multiple Masks Per Element

API is designed for future expansion:

```rust
// Future: Multiple masks with compositing
impl Style {
    pub fn texture_masks(mut self, masks: &[TextureMaskLayer]) -> Self;
}

pub struct TextureMaskLayer {
    pub config: TextureMaskConfig,
    pub composite: MaskComposite,
}

pub enum MaskComposite {
    Replace,    // Use only this mask
    Intersect,  // AND with previous masks
    Add,        // OR with previous masks
    Subtract,   // Subtract from previous masks
    Exclude,    // XOR with previous masks
}
```

### Geometric Clipping (Separate Feature — Partially Done)

Basic geometric clipping already works via `clip_shape(Shape)`. Full CSS `clip-path` with arbitrary path data would extend this:

```rust
// Future: Arbitrary path clipping
Style::new()
    .clip_path(ClipPath::polygon(&[...]))
    .clip_path(ClipPath::circle(50.0))
```

## Dependencies

- Phase 2 has no external dependencies (extends existing MaterialBuffer + shader)
- Phase 3 uses existing stencil infrastructure
- Phase 4 depends on Phase 3

## User Story Validation

| Persona | Use Case | Covered By |
|---------|----------|------------|
| Sarah (Web) | Circular avatars, card reveals | Phase 2: texture mask |
| Marcus (Desktop) | Knob glow falloff, artistic shapes | Phase 2: luminance + blur |
| Elias (OS) | Window shapes, panel clipping | Phase 1 (done): clip_shape/alpha_mask; Phase 3: nested stencil |
| Alex (Game) | HUD vignettes, dissolve effects | Phase 2: luminance + animated offset |
| Ravi (Embedded) | Touch ripple masks, icon shapes | Phase 2: texture mask |

## Safety Checklist

- [ ] `blur_radius` clamped to `0.0..=64.0` in `TextureMaskConfig::blur()`
- [ ] `textureSample` calls are unconditional in WGSL (uniform control flow)
- [ ] `MaskFit::None` documents that excess mask is clipped to element bounds
- [ ] `QUAD_MATERIAL_WGSL_SIZE` constant updated after adding mask fields
- [ ] Compile-time size/alignment assertions added for new fields
- [ ] No `unsafe` code in any mask implementation
- [ ] All `Result` returns for stencil depth overflow (no panics)
