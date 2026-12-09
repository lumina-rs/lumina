# G2/G3 Continuous Corners Implementation Plan

> **Status:** Phase 1 + Phase 2 (Iquilez cubic) COMPLETE. The shader now uses Iñigo Quilez's cubic smooth-corner SDF with an continuous-curvature edge extension. Remaining phases (per-corner superellipse, cubic-Bézier Bézier) are deferred — not currently needed.

## Status

**Phase 1 + Phase 2 Complete** - Iñigo Quilez cubic smooth-corner SDF with continuous-curvature edge extension.

### Completed (2024-01)
- ✅ Fixed `corner_smoothing` not being copied from BackdropConfig → Material
- ✅ Corrected superellipse formula: `n = 2 + 8s²` (was inverted)
- ✅ Pure superellipse for s≥0.5 (no blending with discontinuous rounded rect)
- ✅ Experimentally verified: blending reintroduces corner artifacts

### Completed (2026-04)
- ✅ Replaced Lp-norm superellipse with Iñigo Quilez's cubic smooth-corner SDF
  (`sdf_corner_cubic` in `src/backend/shaders/sdf.wgsl`, mirrored in
  `src/math/sdf.rs` and `src/backend/shaders/material.wgsl`).
- ✅ Added continuous-curvature edge extension factor `K(s) = 1 + 0.88·s`. At
  `smoothing = 0.6` this gives `K = 1.528`, matching platform empirical iOS
  `.continuous` squircle. The Lp substitution kept tangent points fixed at
  radius `r`, so higher smoothing just pulled the curve *inward* and made
  corners look sharper — visual corner depth dropped from `0.414·r` at `s=0`
  to `0.187·r` at `s=0.6`. The cubic + edge extension moves the tangent
  points further along each edge, spreading the curve and matching the
  iOS perceptual roundness users expect.
- ✅ Corrected the q→uv scale factor to `R / sqrt(2)` (the published Iquilez
  article's `sqrt(2)·R` multiplier would break continuity at the corner-box
  boundary; the corrected factor makes the SDF C¹ across that boundary).
- ✅ All visual goldens updated; `sdf_vs_alpha_mask_aa::corner_pixels_match_between_paths`
  remains the pre-existing failure unrelated to this work.

### Remaining
- ⚠️ Some corner artifacts may still exist in extreme cases
- Root cause likely in `sdf_to_normal()` - how 3D normal is built from 2D gradient

## Problem Statement

The current Refractive Glass lens effect exhibits diagonal "pinch" artifacts near corners. These artifacts occur because:

1. **Standard rounded rectangles are NOT G2 continuous** - they have instantaneous curvature jumps at the junction between straight edges (curvature=0) and circular arcs (curvature=1/r)

2. **SDF gradients inherit this discontinuity** - when computing normals for refraction, the gradient direction changes its rate-of-change discontinuously along diagonal lines from corners

3. ~~**Current blend approach is insufficient**~~ **FIXED** - now using pure superellipse for s≥0.5

4. **Normal computation may have issues** - `sdf_to_normal()` builds a 3D normal from 2D gradient; discontinuities may arise from this transformation

## Geometric Continuity Background

| Level | Name | Description | Rounded Rect | Superellipse |
|-------|------|-------------|--------------|--------------|
| G0 | Positional | Curves connect (no gaps) | ✅ | ✅ |
| G1 | Tangential | Tangent directions match | ✅ | ✅ |
| G2 | Curvature | Curvature values match | ❌ | ✅ |
| G3 | Curvature rate | Rate of curvature change matches | ❌ | ✅ |

A superellipse `|x/a|^n + |y/b|^n = 1` is C∞ (infinitely differentiable), providing G2+ continuity naturally.

## Research Summary

### platform Approach
- Uses **empirically-tuned Bézier control points**, not a mathematical formula
- Constants like `1.52866483 × cornerRadius` reverse-engineered from `UIBezierPath`
- Source: [Liam Rosenfeld's Apple Icon Quest](https://liamrosenfeld.com/posts/apple_icon_quest/)

### Superellipse Approximation
- Formula: `n(s) = 2 + 8s²` where s is smoothing (0-1)
- At s=0.6: n ≈ 5 (quintic superellipse = continuous squircle)
- Source: [Grida Superellipse Reference](https://grida.co/docs/math/superellipse)

### Figma's Approach
- Attempted clothoid (Euler spiral) but truncation made it impractical
- Settled on Bézier approximations with ξ=0.6 matching iOS
- Source: [Figma: Desperately Seeking Squircles](https://www.figma.com/blog/desperately-seeking-squircles/)

### Inigo Quilez's SDF Research
- Analyzed different corner shape SDFs for continuity
- Cosine and Cubic variants have smooth gradients vs Circular/Parabolic
- Source: [iquilezles.org](https://iquilezles.org/articles/roundedboxes/)
- Shadertoy demo: https://www.shadertoy.com/view/4cG3R1

## Proposed Solutions

### Option 1: Pure Superellipse SDF (Recommended for Phase 1)

Replace the blend approach with a pure superellipse SDF when smoothing > 0.

**Pros:**
- Mathematically G2+ continuous (no discontinuities)
- Simple implementation change
- Predictable behavior

**Cons:**
- Superellipse shape differs from standard rounded rect
- At n=5, corners are "softer" than circular arcs
- May not match exact cubic Bézier curves

**Implementation:**

```wgsl
fn sd_squircle(p: vec2<f32>, b: vec2<f32>, n: f32) -> f32 {
    // Pure superellipse SDF: |x/a|^n + |y/b|^n = 1
    let np = abs(p) / max(b, vec2<f32>(0.001));
    let dist = pow(pow(np.x, n) + pow(np.y, n), 1.0 / n) - 1.0;
    return dist * min(b.x, b.y);
}

fn sd_rounded_box_smooth(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>, smoothing: f32) -> f32 {
    if smoothing <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    // For G2+ continuity, use PURE superellipse, no blending
    let n = 2.0 + 8.0 * smoothing * smoothing;
    return sd_squircle(p, b, n);
}
```

**Issue:** This ignores per-corner radii (`r` parameter). Need to either:
- Accept uniform corners for smooth mode
- Implement per-corner superellipse (complex)

### Option 2: Iquilez Cosine/Cubic Corner SDF

Use a different corner primitive that's naturally G2 continuous.

**Reference:** https://iquilezles.org/articles/roundedboxes/

**Cosine corner:**
```wgsl
fn corner_cosine(p: vec2<f32>, r: f32) -> f32 {
    let q = abs(p) - r;
    if q.x < 0.0 && q.y < 0.0 {
        let t = atan2(q.y, q.x) / (PI * 0.5);
        return r * (cos(t * PI * 0.5) - 1.0);
    }
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0)));
}
```

**Pros:**
- G2 continuous
- Respects corner radius parameter
- Looks similar to rounded rect

**Cons:**
- Slightly different shape than superellipse
- May need per-corner adaptation
- Less well-known than superellipse

### Option 3: Bézier-Based SDF (Cubic-Bézier)

Implement SDF evaluation for cubic Bézier curves using cubic Bézier control points.

**Control points (relative to corner radius r):**
```
Start: (1.52866483 * r, 0)
CP1:   (0.66993427 * r, 0.06549600 * r)
CP2:   (0.07491100 * r, 0.63149399 * r)
End:   (0, 1.52866483 * r)
```

**Pros:**
- Exact Apple match
- Proven to work

**Cons:**
- Complex SDF evaluation for Bézier curves
- Performance cost (iterative distance computation)
- Harder to modify/customize

### Option 4: Hybrid Height-Field Approach

Instead of using SDF gradient directly for normals, compute a smooth height field and derive normals from that.

```wgsl
fn height_field(sdf_dist: f32, thickness: f32) -> f32 {
    // Smooth dome profile
    let t = clamp(-sdf_dist / thickness, 0.0, 1.0);
    return sqrt(1.0 - (1.0 - t) * (1.0 - t));  // Quarter-circle profile
}

fn compute_normal_from_height(p: vec2<f32>, ...) -> vec3<f32> {
    // Sample height field at offset points
    let h = height_field(sdf_dist, thickness);
    let hx = height_field(sdf_at(p + vec2(eps, 0)), thickness);
    let hy = height_field(sdf_at(p + vec2(0, eps)), thickness);

    // Normal from height gradient
    return normalize(vec3((h - hx) / eps, (h - hy) / eps, 1.0));
}
```

**Pros:**
- Decouples shape from lens curvature
- Can smooth over discontinuities
- More artistic control

**Cons:**
- Extra computation
- May blur the lens effect
- Doesn't fix underlying shape discontinuity

## Recommended Implementation Path

### Phase 1: Pure Superellipse Mode ✅ COMPLETE

1. ~~Add `CornerStyle` enum~~ (Deferred - using `corner_smoothing: f32` for now)

2. ✅ Modified `sd_rounded_box_smooth` to use pure superellipse when `smoothing >= 0.5`

3. ✅ Updated displacement demo to use `corner_smoothing = 0.6` for lens effects

4. ✅ Fixed bug: `backdrop_blur()` now copies `corner_smoothing` from config

5. Accept limitation: squircle mode uses uniform corner radius

### Phase 2: Iquilez Cubic Corners ✅ COMPLETE (2026-04)

1. ✅ Implemented `sdf_corner_cubic` following the Iquilez rounded-boxes article
   (cubic `c(t) = (t³ − 3t² + 2) / 3`, bisection-refined closest-point distance)
2. ✅ Chose cubic over cosine — cubic avoids transcendentals in the bisection
   inner loop and produces cleaner gradients for `sdf_to_normal`
3. ✅ Paired with continuous-curvature edge extension `K(s) = 1 + 0.88·s` so `s = 0.6`
   matches iOS `.continuous`

### Phase 3: Per-Corner Superellipse (Medium-term)

1. Research per-corner superellipse SDF

2. Implement if mathematically tractable

3. Allow different smoothing per corner (advanced API)

### Phase 4: Cubic-Bézier Bézier (Long-term, Optional)

1. Implement cubic Bézier SDF evaluation

2. Use cubic Bézier control points

3. Offer as `CornerStyle::BezierExact` for users who need pixel-perfect match

## Testing Strategy

### Visual Tests

1. **Gradient field visualization** - render SDF gradient as color to spot discontinuities

2. **Laplacian visualization** - `∂²sdf/∂x² + ∂²sdf/∂y²` reveals G2 discontinuities

3. **Refraction test pattern** - checkerboard background through lens should show no diagonal artifacts

### Golden Tests

1. `corner_smoothing_g2_gradient.png` - gradient field should be smooth everywhere

2. `lens_refraction_no_artifacts.png` - checkerboard refraction with clean corners

3. `squircle_vs_rounded_rect.png` - visual comparison at various smoothing values

### Performance Tests

1. Benchmark superellipse vs rounded rect (expect <5% difference)

2. Benchmark Bézier SDF if implemented (expect 10-20% slower)

## API Design

```rust
// New style enum
pub enum CornerStyle {
    /// Standard rounded corners (circular arcs, G1 continuous)
    Circular,
    /// continuous-curvature squircle (superellipse n≈5, G2+ continuous)
    /// Eliminates diagonal artifacts in lens effects
    Squircle,
    /// Custom superellipse with explicit exponent
    /// n=2: ellipse, n=4: classic squircle, n=5: iOS, n→∞: rectangle
    Superellipse(f32),
}

// BackdropConfig usage
let config = BackdropConfig::default()
    .displacement(DisplacementShape::ConvexLens, 0.3, 1.5)
    .corner_style(CornerStyle::Squircle);

// Or on Quad directly
let quad = Quad::new()
    .corner_style(CornerStyle::Squircle)
    .corner_radius(16.0);
```

## References

- [Squircle Icon Shape Geometry](https://liamrosenfeld.com/posts/apple_icon_quest/)
- [Grida Superellipse Math](https://grida.co/docs/math/superellipse)
- [Figma: Desperately Seeking Squircles](https://www.figma.com/blog/desperately-seeking-squircles/)
- [Iquilez: Rounded Boxes](https://iquilezles.org/articles/roundedboxes/)
- [Raph Levien: Blurred Rounded Rects](https://raphlinus.github.io/graphics/2020/04/21/blurred-rounded-rects.html)
- [Curvature Continuity Explained](https://aliasworkbench.com/theoryBuilders/TB3_continuity1.htm)

## Success Criteria

1. **No diagonal artifacts** in convex/concave lens effects at any smoothing value ≥ 0.5

2. **Visual parity with iOS** when using `CornerStyle::Squircle`

3. **No performance regression** (< 5% frame time increase)

4. **Backward compatible** - existing code using `corner_smoothing: 0.0` unchanged
