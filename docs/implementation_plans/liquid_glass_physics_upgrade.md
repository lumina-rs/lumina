# Implementation Plan: Physically-Based Liquid Glass Distortion

## 1. Problem Statement
The current implementation of the "Liquid Glass" effect in `lumina` uses a simple linear falloff for UV displacement (`1.0 - dist`). This creates a conical distortion that lacks the physical volume and optical properties of a real thick glass lens. Specifically, it fails to capture:
1.  **Spherical Volume:** Real lenses have a spherical or super-elliptical curvature, creating a broad "sweet spot" of magnification in the center and rapid curvature changes at the edges.
2.  **Internal Reflection/Rim Distortion:** At the edges of thick glass elements, light undergoes Total Internal Reflection (TIR) or extreme refraction, creating a distinct "glass bezel" look where the background is compressed, inverted, or reflected from the inner side.

## 2. Optical Theory & Research
### 2.1 Spherical Lens Profile
Instead of a linear cone, a convex lens is modeled as a spherical cap. The thickness $h$ at a given radius $r$ (normalized 0..1) is:
$$ h(r) = \sqrt{1 - r^2} $$
The refraction amount is proportional to the surface slope (gradient of $h$).
$$ Slope \propto \frac{r}{\sqrt{1 - r^2}} $$
This naturally creates subtle magnification in the center and extreme distortion at the edges.

### 2.2 Edge Internal Reflection (The "Apple" Look)
In Apple's "Liquid" designs and physical glass buttons:
- **Center:** Clear, magnified view (Refraction).
- **Edge:** The "inner side" of the glass reflects the content.
- **Physics:** As the surface normal approaches 90° relative to the view (at the bezel), the Fresnel effect dominates. Light no longer passes through to the background directly behind; instead, we see light reflected from the *interior* of the glass volume or refracted from a steep angle.
- **Approximation:** We can simulate this by blending two distortion modes based on a Fresnel-like term:
    1.  **Core:** Standard spherical refraction.
    2.  **Rim:** A "negative" or "compressed" distortion that simulates the light path bending back into the object or compressing the background image at the boundary.

## 3. Proposed WGSL Implementation

We will replace `displacement_convex_lens` in `src/backend/shaders/material.wgsl`.

### 3.1 Algorithm
1.  **Input:** Standardized UVs (-0.5 to 0.5).
2.  **Profile:** Calculate a specialized profile that blends a sphere (center) with a superellipse (edges) to match the UI element's shape.
3.  **Distortion Vector:**
    - Calculate the gradient of the profile.
    - Apply a non-linear scaling factor to simulate the "thick edge" pinch.
    - **Rim Mask:** Detect the edge region ($r > 0.8$).
    - **Reflection Simulation:** In the rim region, add a secondary distortion vector that opposes the main refraction, simulating the "inner reflection".

### 3.2 Draft Code Structure
```wgsl
fn displacement_convex_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let offset = uv - center;
    let dist = length(offset);
    
    // 1. Spherical Profile (Core)
    // Sqrt provides the physical "lens" curve. 
    // Max(.., 0.001) prevents division by zero.
    let sphere_h = sqrt(max(1.0 - dist * 2.0 * dist * 2.0, 0.001));
    
    // 2. Fresnel / Edge Detection
    // 0.0 at center, 1.0 at edge
    let fresnel = smoothstep(0.0, 1.0, dist * 2.0);
    
    // 3. Dual-Mode Distortion
    // Mode A (Center): Magnification (IOR - 1)
    let refraction = (ior - 1.0) * strength;
    
    // Mode B (Edge): "Inner Reflection" / Compression
    // At the edge, the distortion should spike to simulate the side of the glass.
    // We add a 'rim_kick' that compresses the UVs heavily at the edge.
    let rim_kick = pow(fresnel, 4.0) * strength * 2.0;
    
    // Combine:
    // The divisor models the magnification (1/M). 
    // We subtract rim_kick to "pull" the image at the edges, simulating reflection.
    let mag_factor = 1.0 + refraction * sphere_h - rim_kick;
    
    return center + offset / max(mag_factor, 0.1);
}
```

## 4. Concave Lens Upgrade
Just as the convex lens simulates a "bubble," the concave lens simulates a "divot" or "fisheye" depression. The current linear implementation is equally artificial.

### 4.1 Optical Theory
- **Shape:** A concave lens is thinnest at the center and thickest at the edges. The profile is the inverse of the convex lens.
- **Refraction:** Light bends *outward* from the center.
- **Edges:** Unlike the convex lens (which tapers to a thin edge), a concave lens in a UI element usually implies a "cutout" or "impression" into a surface. The edge is a steep wall.

### 4.2 Proposed Implementation
We will replace `displacement_concave_lens` with a spherical depression model.

```wgsl
fn displacement_concave_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let offset = uv - center;
    let dist = length(offset);
    
    // 1. Inverse Spherical Profile
    // Simulates a spherical depression.
    // The curve gets steeper away from the center.
    let curve = 1.0 - sqrt(max(1.0 - dist * 2.0 * dist * 2.0, 0.001));
    
    // 2. Minification
    // We multiply the offset to shrink the content (zoom out).
    // The amount depends on the depth of the curve and IOR.
    let minification = 1.0 + strength * (ior - 1.0) * (1.0 + curve * 2.0);
    
    // 3. Edge Hardening
    // At the very edge, the "wall" of the divot creates a sharp discontinuity.
    // We clamp or fade the effect slightly at the extreme boundary to avoid texture tearing.
    let edge_fade = smoothstep(1.0, 0.9, dist * 2.0);
    
    return center + offset * minification * edge_fade + offset * (1.0 - edge_fade);
}
```

## 5. Ripple Effect Upgrade (Wave Physics)
The current ripple effect uses constant-amplitude sine waves that only fade at the very edge. Real ripples (capillary waves) lose energy as they expand, with amplitude decaying roughly as $1/r$.

### 5.1 Proposed Implementation
We will add a geometric decay factor.

```wgsl
fn displacement_ripple(uv: vec2<f32>, strength: f32, frequency: f32, time: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let to_center = uv - center;
    let dist = length(to_center);

    if dist < 0.001 { return uv; }

    let wave_count = frequency * 10.0; 
    let speed = 2.0;

    // 1. Geometric Decay
    // Amplitude decreases as the wave expands.
    // We add a small epsilon (0.1) to prevent infinite height at center.
    let decay = 1.0 / (dist * 5.0 + 0.5);

    // 2. Wave Function
    let wave = sin(dist * wave_count - time * speed) * strength * decay;

    // 3. Edge Softening (keep existing to prevent hard clipping)
    let edge_falloff = 1.0 - smoothstep(0.4, 0.5, dist);

    let direction = normalize(to_center);
    return uv + direction * wave * edge_falloff;
}
```

## 6. Heat Haze Upgrade (Turbulence)
The current implementation uses a sum of sine waves ("trigonometric noise"), which creates predictable, geometric banding. Real heat haze is chaotic turbulence. Since we already have a `blue_noise_texture` bound in the shader, we can use it to create a high-quality, non-repeating shimmer.

### 6.1 Proposed Implementation
We will sample the blue noise texture with a scrolling time offset.

```wgsl
fn displacement_heat_haze(uv: vec2<f32>, strength: f32, scale: f32, time: f32) -> vec2<f32> {
    // 1. Scrolling Noise Coordinates
    // We sample the 64x64 blue noise texture.
    // We use two samples moving in different directions to create chaotic interference.
    let noise_uv_1 = uv * scale + vec2<f32>(0.0, time * 0.1); // Rising
    let noise_uv_2 = uv * scale * 1.5 + vec2<f32>(time * 0.05, time * 0.15); // Rising & Drifting

    // 2. Sample Blue Noise
    // sample_blue_noise returns -1.0 to 1.0
    // Note: We need to ensure sample_blue_noise is accessible here or duplicate the logic.
    let n1 = sample_blue_noise_raw(noise_uv_1); // Helper needed to sample at arbitrary UV
    let n2 = sample_blue_noise_raw(noise_uv_2);

    // 3. Turbulent Displacement
    // Combine samples. Heat haze mostly distorts vertically (Y) but has some X jitter.
    let jitter = vec2<f32>(
        (n1 + n2) * 0.5,       // X jitter
        (n1 * 1.2 + n2) * 0.8  // Y rising distortion (stronger)
    );

    // 4. Edge Attenuation
    let edge_x = smoothstep(0.0, 0.1, uv.x) * smoothstep(1.0, 0.9, uv.x);
    let edge_y = smoothstep(0.0, 0.1, uv.y) * smoothstep(1.0, 0.9, uv.y);

    return uv + jitter * strength * 0.1 * edge_x * edge_y;
}
```
*Note: We will need to expose a helper `sample_blue_noise_raw(uv)` or call `textureSample(blue_noise_texture, ...)` directly, as the existing helper might be screen-space aligned.*

## 7. Visual Verification Plan
To verify these improvements:
1.  **Test Case:** `examples/effects/displacement_demo.rs`
2.  **Expected Outcome:**
    - **Convex/Concave:** Physically accurate spherical distortion with rim effects.
    - **Ripple:** Waves that naturally decay in height as they move out, looking like real water.
    - **Heat Haze:** A grainy, chaotic "hot air" shimmer instead of wavy plastic lines.

## 8. Next Steps
1.  Approve this research and plan.
2.  Instruct the agent to apply the shader update for **all 4** functions.
3.  Run demos to tune parameters.
