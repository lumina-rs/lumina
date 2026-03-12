# Masks Implementation Plan

**Status:** Phase 1 (alpha shape masking) COMPLETE via `alpha_mask: Option<Shape>` on Style + RTT compositing. Phase 2 (texture masks, stencil nesting) NOT STARTED. Phase 3 (view-masking-view) NOT STARTED.

**What's done:** Shape-based alpha masking with feathering, inherited by children, golden tests in `tests/visual/alpha_masks.rs`. Consolidated from `MASKING_IMPLEMENTATION_PLAN.md` (arbitrary style masking proposal).

## Overview

This document outlines the implementation plan for texture-based masks in Lumina. Masks allow using a texture's alpha (or luminance) channel to control another element's visibility.

**Scope:** This plan covers texture-based masks only. Geometric clipping (similar to CSS `clip-path`) is a separate feature that would use SDF path rendering.

## Design Decisions

The following decisions were made after reviewing Core Animation, CSS, SwiftUI, and Flutter implementations:

### 1. Mask Coordinate Space: Independent Control

Masks have their own positioning/sizing, independent of the element's texture. This matches CSS behavior and covers use cases where a mask should fill an element regardless of texture tiling.

### 2. Mask Animation: Supported (No Special API)

Masks animate through the existing animation system. Users update `MaskConfig` fields (offset, texture ID) like any other style property. No mask-specific animation API needed.

### 3. Nested Masks: Stencil Reference Values (Limit 8)

Nested stencil masks use incrementing reference values (1-8). Exceeds practical UI needs (typical depth: 3-4 levels). Returns clear error if exceeded.

### 4. Mask Softness: Blur Radius (Core Animation Model)

Soft edges via `blur_radius` on `MaskConfig`, matching how Core Animation applies filters to mask layers. Only pays blur cost when `blur_radius > 0`.

### 5. Mask Modes: Alpha and Luminance

Supports both alpha masks (default) and luminance masks (use brightness as alpha), matching CSS `mask-mode`. Luminance enables grayscale images as masks.

### 6. Effect Interaction Order

- Mask applies to content
- Shadow follows masked shape (not clipped rectangular)
- Border clips inside mask
- Backdrop blur clips to masked region

### 7. API Placement: On Style

Mask is a style property, not a wrapper/modifier. Matches CSS model and our flat-structure API design standards.

### 8. Single Mask Per Element (Future-Compatible)

Initial implementation supports one mask. API is designed so `masks(&[...])` can be added later without breaking changes.

## Current Infrastructure

### Stencil Buffer Support (Already Implemented)

Lumina already has stencil buffer infrastructure:

- **`StencilMode` enum** in `src/backend/pipelines/sdf.rs`:
  - `Disabled` (default)
  - `Write { reference: u8 }` - writes to stencil buffer
  - `Test { reference: u8, compare: StencilCompare }` - tests against stencil

- **`StencilCompare` enum** with full comparison support

- **`SdfStencilPipeline`** - stencil-enabled pipeline variant

- **`DepthStencilBuffer`** in `src/backend/render_targets.rs`

### QuadInstance Structure

Current `QuadInstance` (184 bytes) uses **all 16 vertex attribute locations** (wgpu limit: locations 0-15, with 0-1 reserved for QuadVertex). This means:

- ❌ Cannot add new fields to `QuadInstance` without exceeding the limit
- ❌ Cannot repurpose unused slots (e.g., `texture_params[3]`) for mask data without violating API design standards
- ✅ Must use a separate `MaskedQuadInstance` type with its own pipeline (see Phase 1B)

## API Design

### Core Types

```rust
/// How the mask fits within element bounds.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MaskFit {
    /// Stretch to fill element bounds exactly (may distort aspect ratio).
    #[default]
    Fill,
    /// Scale to cover element, cropping if needed (preserves aspect ratio).
    Cover,
    /// Scale to fit inside element, letterboxing if needed.
    Contain,
    /// Use mask's natural size, no scaling.
    None,
}

/// How to interpret the mask texture.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum MaskMode {
    /// Use the mask texture's alpha channel.
    #[default]
    Alpha,
    /// Use the mask texture's luminance (brightness) as alpha.
    /// Luminance = 0.2126*R + 0.7152*G + 0.0722*B
    Luminance,
}

/// Full mask configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MaskConfig {
    /// The mask texture ID.
    pub texture: TextureId,
    /// How the mask fits within element bounds.
    pub fit: MaskFit,
    /// Offset from element origin, in logical pixels.
    pub offset: (f32, f32),
    /// Whether to invert the mask (render where mask is transparent).
    pub invert: bool,
    /// Blur radius applied to mask before masking. 0.0 = sharp edges.
    /// Matches Core Animation's filter-on-mask behavior.
    pub blur_radius: f32,
    /// How to interpret the mask texture.
    pub mode: MaskMode,
}

impl Default for MaskConfig {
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

impl MaskConfig {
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

    pub const fn blur(mut self, radius: f32) -> Self {
        self.blur_radius = radius;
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
    /// Sets a mask texture with default settings (fill, no blur, alpha mode).
    ///
    /// The mask texture's alpha channel determines element visibility.
    /// Where the mask is opaque, the element is visible; where transparent,
    /// the element is clipped.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::{Style, Color};
    ///
    /// let style = Style::new()
    ///     .background(Color::RED)
    ///     .mask(circular_mask_texture);
    /// ```
    pub const fn mask(mut self, texture: TextureId) -> Self {
        self.mask_config = Some(MaskConfig::new(texture));
        self
    }

    /// Sets a mask with full configuration.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::{Style, MaskConfig, MaskFit, MaskMode};
    ///
    /// let style = Style::new()
    ///     .background(gradient)
    ///     .mask_config(MaskConfig::new(grunge_texture)
    ///         .fit(MaskFit::Cover)
    ///         .blur(4.0)
    ///         .luminance());
    /// ```
    pub const fn mask_config(mut self, config: MaskConfig) -> Self {
        self.mask_config = Some(config);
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
    .mask(circle_texture)

// Soft vignette using luminance mask
View::new()
    .size(800.0, 600.0)
    .background(photo)
    .mask_config(MaskConfig::new(radial_gradient)
        .luminance()
        .blur(20.0))

// Reveal animation (offset animates over time)
View::new()
    .background(content)
    .mask_config(MaskConfig::new(wipe_mask)
        .offset(reveal_offset, 0.0))

// Inverted mask (punch a hole)
View::new()
    .background(frosted_glass)
    .mask_config(MaskConfig::new(circle_texture)
        .invert())
```

## Implementation Phases

### Phase 1: Texture-Based Masks

**Goal:** Basic texture masking with full MaskConfig support.

#### 1A: API Types
- Add `MaskFit`, `MaskMode`, `MaskConfig` to `src/api/`
- Add `mask_config: Option<MaskConfig>` to `Style`
- Add `mask()` and `mask_config()` builder methods
- Re-export from `src/lib.rs`

#### 1B: MaskedQuadInstance Type + Pipeline

**Constraint:** `QuadInstance` uses all 16 vertex attribute locations (wgpu limit). We cannot add fields to it without violating API design standards (no field repurposing hacks).

**Solution:** Create a separate `MaskedQuadInstance` type with its own pipeline.

```rust
/// Instance data for a masked quad.
///
/// This extends QuadInstance with mask-specific fields. Used only when
/// a Style has `mask_config` set. Elements without masks use the standard
/// QuadInstance for zero overhead.
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct MaskedQuadInstance {
    // Core quad fields (subset of QuadInstance - 136 bytes)
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub color: Color,
    pub radii: [f32; 4],
    pub border_shadow_sizes: [f32; 2],
    pub border_color: Color,
    pub shadow_color: Color,
    pub shadow_offset: [f32; 2],
    pub transform_style: [f32; 4],
    pub texture_params: [f32; 4],
    pub transform_origin: [f32; 2],

    // Mask fields (32 bytes)
    /// [mask_texture_id, fit_mode, offset_x, offset_y]
    pub mask_params: [f32; 4],
    /// [invert, mode, blur_radius, _reserved]
    pub mask_config: [f32; 4],
}
```

**Location budget:** Uses 13 of 16 locations (2-14), leaving location 15 free for future use.

**Trade-offs:**
- ✅ Clean API, no packing hacks
- ✅ Non-masked quads pay zero overhead
- ✅ Mask fields have dedicated, documented purpose
- ✅ Full transform support (rotation, skew, custom origin)
- ⚠️ Separate render pass for masked elements
- ⚠️ Gradient fields omitted (masked elements use solid/textured backgrounds)

**Implementation:**
- Add `MaskedQuadInstance` to `src/backend/buffers.rs`
- Create `sdf_masked.wgsl` shader with mask sampling logic
- Add `SdfMaskedPipeline` to `src/backend/pipelines/`
- Compositor sorts quads: non-masked → standard pipeline, masked → masked pipeline
- Both pipelines share texture atlas bindings

#### 1C: Shader Implementation
```wgsl
// In fragment shader, after computing base alpha
if (has_mask) {
    let mask_uv = compute_mask_uv(position, mask_fit, mask_offset, element_bounds);
    let mask_sample = textureSample(mask_atlas, mask_sampler, mask_uv);

    // Select alpha or luminance mode
    let mask_value = select(
        mask_sample.a,
        dot(mask_sample.rgb, vec3(0.2126, 0.7152, 0.0722)),
        mask_mode == LUMINANCE
    );

    // Apply inversion
    let final_mask = select(mask_value, 1.0 - mask_value, mask_invert);

    alpha *= final_mask;
}
```

#### 1D: Mask Blur Support
- When `blur_radius > 0`, render mask to temporary texture and blur
- Use existing blur pipeline infrastructure
- Cache blurred masks when static

#### 1E: Golden Tests
- `mask_circular_clip` - basic alpha masking
- `mask_inverted` - inverted mask
- `mask_luminance` - grayscale image as mask
- `mask_soft_edge` - blur radius effect
- `mask_with_backdrop_blur` - interaction with backdrop effects
- `mask_offset_animation` - animated offset

### Phase 2: Stencil-Based Nested Masks

**Goal:** Support nested masking hierarchies using stencil buffer.

#### 2A: Mask Stack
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

#### 2B: Multi-Pass Rendering
- Create stencil buffer in compositor resources
- Pass 1: Render mask shapes with `StencilMode::Write { reference: depth }`
- Pass 2: Render content with `StencilMode::Test { reference: depth, compare: Equal }`

#### 2C: ViewTree Integration
- Track mask relationships in view hierarchy
- Generate separate mask quad lists per nesting level

### Phase 3: View-Level Masking (Future)

**Goal:** Allow masking one View with another View's shape.

```rust
View::new()
    .id("content")
    .mask_view("mask-shape")  // Use another view as mask
```

This depends on Phase 2 infrastructure and is not required for initial release.

## Effect Interaction Details

### Render Order

```
1. If mask has blur_radius > 0:
   a. Render mask texture to temp buffer
   b. Apply blur to temp buffer
   c. Use blurred result as mask

2. Compute masked content alpha:
   content_alpha * mask_alpha

3. Render backdrop blur (if any):
   - Sample from masked region only
   - Blur clips to mask shape

4. Render content with masked alpha

5. Render shadow:
   - Shadow shape follows masked alpha
   - NOT rectangular shadow clipped to mask

6. Render border:
   - Border clips inside mask bounds
   - Does NOT follow mask edge (would require SDF of mask)
```

### Shadow Behavior

Shadows follow the masked shape because the shadow is computed from the element's alpha, which includes the mask:

```wgsl
// Shadow uses same alpha as content
let shadow_alpha = compute_shadow_sdf(position) * masked_alpha;
```

This matches Core Animation and SwiftUI behavior where a circular mask produces a circular shadow.

## Instance Layout

**Standard quads** continue to use `QuadInstance` (184 bytes, 14 vertex attributes at locations 2-15).

**Masked quads** use `MaskedQuadInstance` (168 bytes, 13 vertex attributes):

```rust
#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MaskedQuadInstance {
    // Locations 2-12: Core quad fields (136 bytes)
    pub position: [f32; 2],           // @location(2)
    pub size: [f32; 2],               // @location(3)
    pub color: Color,                 // @location(4)
    pub radii: [f32; 4],              // @location(5)
    pub border_shadow_sizes: [f32; 2], // @location(6)
    pub border_color: Color,          // @location(7)
    pub shadow_color: Color,          // @location(8)
    pub shadow_offset: [f32; 2],      // @location(9)
    pub transform_style: [f32; 4],    // @location(10)
    pub texture_params: [f32; 4],     // @location(11)
    pub transform_origin: [f32; 2],   // @location(12)

    // Locations 13-14: Mask fields (32 bytes)
    /// [mask_texture_id, fit_mode, offset_x, offset_y]
    pub mask_params: [f32; 4],        // @location(13)
    /// [invert (0/1), mode (0=alpha/1=luminance), blur_radius, _]
    pub mask_config: [f32; 4],        // @location(14)
}
```

**Location budget:** 13 locations used (2-14), leaving location 15 free.

**Omitted from MaskedQuadInstance:**
- `gradient_start`, `gradient_end`, `gradient_params` - Masked elements typically don't need gradients. If gradient+mask is needed, render gradient to texture first.

**Why separate types?**
- `QuadInstance` uses 14 of 16 available vertex attribute locations
- Adding mask fields would exceed the limit
- Packing mask data into unused gradient slots violates API design standards (creates "field X ignored when Y" situations)
- Separate types ensure clean semantics: each field has one purpose

## Testing Strategy

### Golden Tests

```rust
#[test]
#[ignore]
fn mask_circular_clip() {
    // Red square with circular mask
    // Corners should be transparent
    let harness = CompositorTestHarness::new(200, 200);
    // ... render and compare to golden
}

#[test]
#[ignore]
fn mask_luminance_gradient() {
    // Element masked by grayscale gradient
    // Should fade from visible to transparent
}

#[test]
#[ignore]
fn mask_shadow_follows_shape() {
    // Masked element with shadow
    // Shadow should be circular, not clipped rectangle
}

#[test]
#[ignore]
fn mask_with_backdrop_blur() {
    // Masked element with backdrop blur
    // Blur should only appear in masked region
}

#[test]
#[ignore]
fn mask_blur_soft_edge() {
    // Mask with blur_radius > 0
    // Edges should be softened
}

#[test]
#[ignore]
fn mask_nested_stencil() {
    // Two nested masks using stencil buffer
    // Content visible only in intersection
}
```

### Unit Tests

- `MaskConfig` builder methods
- `MaskFit` UV calculation for each mode
- Mask flags packing/unpacking
- Stencil reference value management

## Performance Considerations

1. **Texture masks (no blur):** Single texture sample per fragment - negligible cost

2. **Texture masks (with blur):** One blur pass per unique mask+blur_radius combo. Cache blurred results for static masks.

3. **Stencil masks:** Extra render passes proportional to nesting depth. Typically 1-2 passes for most UIs.

4. **Batching:** Quads with same mask texture can still be batched together.

5. **Atlas packing:** Common mask shapes (circle, rounded rect, soft circle) can be pre-generated in a mask atlas.

## Future Expansion

### Multiple Masks Per Element

API is designed for future expansion:

```rust
// Future: Multiple masks with compositing
impl Style {
    pub fn masks(mut self, masks: &[MaskLayer]) -> Self;
}

pub struct MaskLayer {
    pub config: MaskConfig,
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

### Geometric Clipping (Separate Feature)

Full `clip-path` support would be a separate feature using SDF path rendering:

```rust
// Future: Geometric clipping (not part of mask implementation)
Style::new()
    .clip_path(ClipPath::polygon(&[...]))
    .clip_path(ClipPath::circle(50.0))
```

## Dependencies

- Phase 1 has no external dependencies
- Phase 2 uses existing stencil infrastructure
- Phase 3 depends on Phase 2

## User Story Validation

| Persona | Use Case | Covered By |
|---------|----------|------------|
| Sarah (Web) | Circular avatars, card reveals | Phase 1: texture mask |
| Marcus (Desktop) | Knob glow falloff, artistic shapes | Phase 1: luminance + blur |
| Elias (OS) | Window shapes, panel clipping | Phase 2: stencil nesting |
| Alex (Game) | HUD vignettes, dissolve effects | Phase 1: luminance + animation |
| Ravi (Embedded) | Touch ripple masks, icon shapes | Phase 1: texture mask |
