# Artifact-Free Lens Distortion with Signed Distance Fields

## The Problem

UI compositors that simulate glass or lens effects need to distort the content behind a shape — magnifying at the center, refracting at the edges. Apple's "Liquid Glass" is the most visible example: a rounded rectangle that bends light like a physical lens.

The standard approach uses radial distance from the element center to compute UV displacement. This works for circles but falls apart for anything else: rectangles get circular distortion patterns, corner radii are ignored, and the displacement has no relationship to the actual shape boundary.

Lumina takes a different approach: drive the entire lens displacement from the shape's **signed distance field**. The SDF gives you exact distance to the boundary at every pixel, and its gradient gives you the surface normal direction. That's everything you need for physically-based refraction — Snell's law applied per-fragment using SDF-derived normals.

The problem is that SDFs for rounded rectangles have gradient discontinuities that create visible artifacts in the displacement. We solved this in two steps, and this document describes both the problem and the solution.

## How SDF-Based Lens Displacement Works

The displacement pipeline has two stages that combine into a single lens effect:

### Stage 1: Center Magnification

A parabolic profile based on normalized distance from center. This is conventional — it creates the magnifying-glass "pull" at the center of the lens:

```
lens_height = max(1 - dist², 0)
mag_factor  = 1 + (ior - 1) * strength * lens_height * 0.5
result_uv   = center + (uv - center) / mag_factor
```

Nothing novel here. The interesting part is stage 2.

### Stage 2: Edge Refraction via SDF

This is where Lumina diverges from other implementations. Instead of faking edge distortion with a radial falloff, we compute actual Snell's law refraction using a 3D surface normal derived from the SDF:

```
┌─────────────────────────────────────────────────────────┐
│                                                         │
│  1. Evaluate SDF at fragment position                   │
│     d = sdf(p, half_size, radii, smoothing)             │
│                                                         │
│  2. Compute SDF gradient via central differences        │
│     ∇sdf ≈ (sdf(p+ε,0) - sdf(p-ε,0),                    │
│             sdf(p,0+ε) - sdf(p,0-ε)) / 2ε               │
│                                                         │
│  3. Build 3D normal from gradient + distance            │
│     xy_strength = 1 - smoothstep(-thickness, 0, d)      │
│     z = smoothstep(-thickness, 0, d)                    │
│     normal = normalize(∇sdf * xy_strength, z)           │
│                                                         │
│  4. Apply Snell's law                                   │
│     incident = (0, 0, -1)       // camera looking in    │
│     η = 1/ior                   // air-to-glass ratio   │
│     refracted = η*I + (η*cos_i - cos_t)*N               │
│     uv_offset = refracted.xy * strength                 │
│                                                         │
└─────────────────────────────────────────────────────────┘
```

The 3D normal construction is the key idea. At the center of the shape (large negative SDF), the normal points straight at the camera — `(0, 0, 1)` — so refraction produces no displacement. Near the edge (SDF approaching 0), the normal tilts outward along the SDF gradient, creating strong refraction. This naturally produces a lens profile: flat center, steep edges, with the curvature following the actual shape boundary.

Because the displacement is derived from the SDF, it automatically respects the shape. Rounded rectangles get rectangular distortion. Ellipses get elliptical distortion. Polygons get polygonal distortion. No special-casing.

## The Artifact Problem

This pipeline works beautifully — for circles. For rounded rectangles, there are two distinct sources of gradient discontinuity that create visible artifacts in the displacement.

### Artifact 1: Corner Curvature Discontinuity

The standard rounded rectangle SDF (Inigo Quilez's `sd_rounded_box`) joins flat edges to circular arcs:

```
q = abs(p) - half_size + radius
d = length(max(q, 0)) + min(max(q.x, q.y), 0) - radius
```

At the junction between a flat edge and a circular corner, the curvature jumps from 0 (flat) to 1/r (circular). The first derivative (gradient direction) is continuous — but the second derivative (curvature) is not. This is a **G1-continuous, G2-discontinuous** boundary.

For shape rendering, this is invisible — anti-aliasing hides it. But for lens displacement, the gradient feeds into Snell's law, and the curvature discontinuity creates a visible "pinch" at each corner-to-edge junction. The refraction angle changes abruptly where the curvature changes, producing a diagonal seam in the distorted content.

### Artifact 2: Interior Gradient Kink

The interior region of `sd_rounded_box` uses `max(q.x, q.y)` for the signed distance:

```
         q.y
          │
          │  max = q.y
          │  ∇ = (0, 1)
          │
    ──────┼────── q.x = q.y (diagonal)
          │
          │  max = q.x
          │  ∇ = (1, 0)
          │
```

Along the diagonal `q.x = q.y`, the gradient jumps discontinuously from `(1, 0)` to `(0, 1)`. This is correct behavior for a distance field — it represents the Voronoi boundary between the two closest edges — but it means the displacement gradient has a hard seam along each diagonal. The refracted content shows a visible "pinch line" running from each corner toward the center.

## The Solution

We solved both artifacts with two independent techniques that don't modify the SDF's boundary behavior.

### Fix 1: Lp-Norm Corners (G2+ Continuity)

Instead of replacing the entire shape with a superellipse (which was our first attempt — it broke corner radii, warped flat edges, and wasn't a true SDF), we replaced only the **corner norm**. The standard rounded box uses L2 (Euclidean) norm for corners:

```
corner_dist = length(max(q, 0))     // L2: sqrt(x² + y²) → circular arc
```

We replace `length()` with an Lp norm:

```
n = 2 + 8s²                         // smoothing parameter s ∈ [0, 1]
corner_dist = (qx^n + qy^n)^(1/n)   // Lp norm → superellipse arc
```

At `n = 2`, this is identical to the standard rounded box (circular corners). As `n` increases, corners become squircle-shaped. At `s = 0.6` (Apple/Figma's choice), `n ≈ 4.88`.

The critical property: the Lp norm's curvature at the junction with the flat edge is **zero** when `n > 2`. The curvature increases smoothly from 0 at the junction to a maximum at the 45° diagonal of the corner. This gives true G2+ continuity — the curvature function is continuous across the entire boundary.

```
Curvature along boundary:

Standard (n=2):          Lp norm (n≈5):
   ┌──╮                    ┌───╮
   │  │ ← curvature        │   │ ← curvature
   │  │   jumps here        │   │   is zero here,
   │  │                     │   │   increases smoothly
```

Everything else about the SDF is preserved: per-corner radii work (the `q` vector is offset by the selected radius), flat edges remain flat (`max(q.x, q.y)` still governs the interior and edge regions), and the field is a true distance field with correct gradients.

### Fix 2: Adaptive Gradient Epsilon

The Lp norm fixes the corners but doesn't touch the interior, where the `max(q.x, q.y)` diagonal kink lives. We could have tried smooth-max (`log(exp(a) + exp(b))`) but this distorts the boundary or creates new artifacts at the transition.

Instead, we leave the SDF unchanged and adapt the gradient computation:

```wgsl
fn sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type) -> vec2<f32> {
    var eps = 1.0;
    if smoothing > 0.0 {
        let d = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
        eps = clamp(-d * 0.5, 1.0, 16.0);
    }
    // central differences with adaptive eps
    ...
}
```

Near the edge (`d ≈ 0`): `eps = 1px`. The gradient is precise, giving sharp refraction that follows the boundary exactly.

Deep in the interior (`d ≪ 0`): `eps` grows up to `16px`. The larger sample distance naturally averages across the diagonal kink, producing a smooth gradient that transitions gradually instead of jumping. Since interior displacement is gentle (the normal is nearly flat), this averaging is invisible — you can't perceive the difference between a precise interior gradient and a smoothed one, because both produce near-zero displacement.

```
Gradient sample distance vs. SDF distance:

  eps
  16 ┤                    ╭───────
     │                   ╱
     │                  ╱
     │                 ╱
   1 ┤────────────────╯
     └──────────────────────────── -d
     edge (d≈0)              interior (d≪0)
```

The SDF and all shape rendering are completely unchanged. This fix operates only in the displacement gradient computation — it's invisible to everything else in the pipeline.

## Why Not Just Use a Superellipse?

Our first approach (commit `2d23618`) replaced the entire shape with a pure superellipse when smoothing was high enough. This solved the corner artifacts but introduced three new problems:

1. **Corner radii were ignored.** The superellipse has no per-corner radius parameter — it's defined by its exponent and the box half-size. Setting different radii per corner had no effect.

2. **Not a true SDF.** The superellipse implicit function `(|x/a|^n + |y/b|^n)^(1/n) - 1` is a level-set, not a distance field. Scaling it by `min(a, b)` gives approximate distances near the boundary but diverges elsewhere. This caused non-uniform anti-aliasing and incorrect displacement gradients for non-square shapes.

3. **Flat edges bowed outward.** A superellipse has no flat segments — the entire boundary is curved. Even at high exponents (`n = 10`), the midpoint of each edge visibly bows outward compared to the intended rectangle.

The Lp-norm approach avoids all three problems by modifying only the corner computation within the existing rounded box SDF. The flat-edge logic (`min(max(q.x, q.y), 0)`) is untouched.

## The Complete Pipeline

```
     ┌──────────────────────────────────────────────┐
     │  SDF Evaluation                              │
     │                                              │
     │  sd_rounded_box_smooth(p, half_size, r, s)   │
     │  ├── flat edges: min(max(q.x, q.y), 0)       │
     │  └── corners: Lp norm, n = 2 + 8s²           │ ◄── G2+ continuous
     │                                              │
     │  Returns: signed distance d                  │
     └───────┬─────────────────────────┬────────────┘
             │                         │
             ▼                         ▼
     ┌────────────────┐       ┌───────────────────────┐
     │ Shape Masking  │       │ Gradient              │
     │                │       │                       │
     │ d >= 0 → skip  │       │ central differences   │
     │ d < 0 → inside │       │ with adaptive ε:      │
     └───────┬────────┘       │                       │
             │                │ edge:     ε = 1px     │ ◄── precise refraction
             │                │ interior: ε → 16px    │ ◄── smooth gradient
             │                └──────────┬────────────┘
             │                           │
             ▼                           ▼
     ┌──────────────────────────────────────────────┐
     │  3D Normal Construction                      │
     │                                              │
     │  xy = normalize(gradient) * (1 - edge_prox)  │
     │  z  = edge_proximity                         │
     │  normal = normalize(xy, z)                   │
     │                                              │
     │  center: normal ≈ (0,0,1) → no refraction    │
     │  edge:   normal tilts → strong refraction    │
     └──────────────────────┬───────────────────────┘
                            │
                            ▼
     ┌──────────────────────────────────────────────┐
     │  Snell's Law Refraction                      │
     │                                              │
     │  incident = (0, 0, -1)                       │
     │  η = 1 / ior                                 │
     │  cos_i = dot(-incident, normal)              │
     │  sin²_t = η² (1 - cos²_i)                    │
     │  refracted = η·I + (η·cos_i - cos_t)·N       │
     │                                              │
     │  UV offset = refracted.xy * strength         │
     └──────────────────────┬───────────────────────┘
                            │
                            ▼
     ┌──────────────────────────────────────────────┐
     │  Combined Displacement                       │
     │                                              │
     │  final_uv = magnified_uv + refraction_offset │
     │                                              │
     │  Sampled from render-to-texture backdrop     │
     └──────────────────────────────────────────────┘
```

## Results

The combination of Lp-norm corners and adaptive gradient epsilon eliminates all visible displacement artifacts:

- **Corner junctions**: No pinch lines. The G2+ curvature continuity means the refraction angle varies smoothly around the entire boundary.
- **Interior diagonals**: No pinch lines. The adaptive epsilon smooths the `max()` gradient kink without affecting edge precision.
- **Non-square shapes**: Correct behavior. The SDF remains a true distance field, so gradients scale correctly regardless of aspect ratio.
- **Per-corner radii**: Fully supported. Each corner can have a different radius with independent Lp-norm smoothing.

The fix adds zero overhead to shape rendering — the Lp norm is the same computational cost as `length()`, and the adaptive epsilon only applies during displacement gradient computation (one extra SDF evaluation per displaced fragment).

## Key Insight

The fundamental tension in SDF-based displacement is that SDFs are designed for **boundary queries** (inside/outside, distance-to-edge) but lens effects need **interior field quality** (smooth gradients everywhere inside the shape). The standard rounded box SDF is optimal for its intended purpose — the `max()` interior and the L2 corners are mathematically correct distance fields. The artifacts only appear when you differentiate the field and use those derivatives for displacement.

The solution respects this: don't fix what isn't broken. The Lp norm fixes the boundary where curvature matters for rendering. The adaptive epsilon fixes the gradient computation where smoothness matters for displacement. The SDF itself remains a correct, well-behaved distance field for everything else that uses it.
