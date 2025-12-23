// Material Composite Shader
//
// Composites blurred backdrop with Apple-style material properties:
// - Vibrancy: Selective saturation boost (muted colors boosted more)
// - Brightness: Pre-blur brightness adjustment
// - Noise: Dithering for anti-banding
// - Linear space: Proper color blending
//
// Reference: Apple Human Interface Guidelines - Materials

struct MaterialUniforms {
    // Tint color multiplied with texture sample
    tint: vec4<f32>,
    // Source UV rect: (x, y, width, height)
    source_rect: vec4<f32>,
    // Material properties
    // x: vibrancy (0.0-2.0, 1.0 = neutral)
    // y: brightness (-1.0 to 1.0, 0.0 = neutral)
    // z: noise_intensity (0.0-0.15)
    // w: flags (bit 0 = linear_space, bit 1 = stable_noise)
    material: vec4<f32>,
    // Screen position for stable noise (updated per-frame if not stable)
    screen_offset: vec2<f32>,
    // Padding for alignment
    _padding: vec2<f32>,
    // Clip rect in pixels: (x, y, width, height). For SDF corner masking.
    // Set to (0, 0, 0, 0) to disable masking.
    clip_rect: vec4<f32>,
    // Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left]
    corner_radii: vec4<f32>,
    // Corner smoothing for squircle geometry (Liquid Glass)
    // x: corner_smoothing (0.0=standard rounded rect, 0.6=squircle, 1.0=superellipse)
    // y, z, w: reserved/padding
    corner_smoothing: vec4<f32>,
    // UV Displacement (Liquid Glass lens effect)
    // x: displacement_shape (0=none, 1=convex_lens, 2=concave_lens, 3=ripple, 4=heat_haze, 5=swirl)
    // y: displacement_strength (0.0-1.0)
    // z: displacement_ior (1.0-3.0, also used as frequency/scale for animated effects)
    // w: raw time for animated displacement effects (Ripple, HeatHaze, Swirl)
    displacement: vec4<f32>,
    // Composite UV rect for displacement calculations
    // x, y: UV offset (where original region starts in blur texture)
    // z, w: UV scale (original region size / expanded region size)
    // This maps local (0-1) coordinates directly to blur texture UV coordinates.
    composite_uv_rect: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: MaterialUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

// Blue noise texture for high-quality dithering (bind group 2)
// 64x64 R8Unorm texture, tiles seamlessly
@group(2) @binding(0)
var blue_noise_texture: texture_2d<f32>;

@group(2) @binding(1)
var blue_noise_sampler: sampler;

// Adaptive vibrancy uniforms (bind group 3, only when using temporal/adaptive path)
struct AdaptiveUniforms {
    // x: sample_radius (1.0 = 3x3, 2.0 = 5x5)
    // y: vibrancy_boost (additive to base vibrancy)
    // z: border_blend (0.0 = soft 2px, 1.0 = hard 0.5px)
    // w: temporal_blend (0.0-0.5, blend with previous frame)
    params: vec4<f32>,
    // x: blend_mode (0=Auto, 1=Lighten, 2=Darken, 3=Overlay, 4=SoftLight)
    // y: enabled (0 = standard path, 1 = adaptive path)
    // z, w: reserved
    flags: vec4<u32>,
}

// Bind group 3: Previous frame and adaptive uniforms (only bound for temporal path)
@group(3) @binding(0)
var previous_texture: texture_2d<f32>;

@group(3) @binding(1)
var previous_sampler: sampler;

@group(3) @binding(2)
var<uniform> adaptive: AdaptiveUniforms;

// Backdrop analysis results from multi-scale sampling
struct BackdropAnalysis {
    center_luma: f32,
    average_luma: f32,
    local_contrast: f32,
    edge_strength: f32,
}

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) screen_pos: vec2<f32>,
}

// Full-screen triangle
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;

    // Generate full-screen triangle vertices
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

    out.position = vec4<f32>(x, y, 0.0, 1.0);

    // UV coordinates with source rect transformation
    let base_uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    out.uv = uniforms.source_rect.xy + base_uv * uniforms.source_rect.zw;

    // Screen position for noise (use position for stable, or add offset for animated)
    out.screen_pos = out.position.xy * 0.5 + 0.5;

    return out;
}

// sRGB to linear color space conversion
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.04045);
    let linear_low = c / 12.92;
    let linear_high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(linear_high, linear_low, c <= cutoff);
}

// Linear to sRGB color space conversion
fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.0031308);
    let srgb_low = c * 12.92;
    let srgb_high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(srgb_high, srgb_low, c <= cutoff);
}

// Vibrancy: Selective saturation boost
// Unlike simple saturation, vibrancy boosts muted colors more than already-saturated ones
fn apply_vibrancy(color: vec3<f32>, amount: f32) -> vec3<f32> {
    // Calculate current saturation
    let max_c = max(max(color.r, color.g), color.b);
    let min_c = min(min(color.r, color.g), color.b);
    let chroma = max_c - min_c;
    let saturation = select(0.0, chroma / max_c, max_c > 0.001);

    // Luminance reference (Rec. 709)
    let luma = dot(color, vec3<f32>(0.2126, 0.7152, 0.0722));
    let gray = vec3<f32>(luma);

    // Adaptive boost: muted colors get boosted MORE
    // This prevents oversaturation of already-saturated colors
    let inverse_sat = 1.0 - saturation;
    let boost = 1.0 + (amount - 1.0) * inverse_sat;

    return mix(gray, color, boost);
}

// Hash function for noise
fn hash12(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Triangular noise distribution (less visible than uniform noise)
fn triangular_noise(p: vec2<f32>) -> f32 {
    let r1 = hash12(p);
    let r2 = hash12(p + vec2<f32>(127.1, 311.7));
    return (r1 + r2) - 1.0;  // Range: -1 to 1, triangular distribution
}

// Sample blue noise from texture
// Blue noise has energy concentrated at high frequencies, producing
// perceptually smoother dithering than white noise.
fn sample_blue_noise(screen_pos: vec2<f32>) -> f32 {
    // Use repeat sampler for seamless tiling
    // Divide by 64 to convert pixel coords to 0-1 UV range for the 64x64 texture
    let uv = screen_pos / 64.0;
    let value = textureSample(blue_noise_texture, blue_noise_sampler, uv).r;
    // Convert from 0-1 to -1 to 1 range, centered at 0
    return value * 2.0 - 1.0;
}

// Apply noise for anti-banding
// Supports both procedural white noise and blue noise texture
fn apply_noise(color: vec3<f32>, screen_pos: vec2<f32>, intensity: f32, stable: bool, use_blue_noise: bool) -> vec3<f32> {
    var noise: f32;

    if use_blue_noise {
        // Blue noise from texture - always stable (no temporal animation)
        noise = sample_blue_noise(screen_pos);
    } else {
        // Procedural white noise (triangular distribution)
        var noise_pos = screen_pos * 1000.0;
        if !stable {
            noise_pos += uniforms.screen_offset * 100.0;
        }
        noise = triangular_noise(noise_pos);
    }

    return color + vec3<f32>(noise * intensity);
}

// ============================================================================
// UV Displacement Functions (Liquid Glass)
// ============================================================================

// Convex lens displacement - center magnifies, edges compress
// This simulates looking through a thick convex glass lens.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range, where 0.5,0.5 is center)
// - strength: Magnification amount (0.0-0.5 typical)
// - ior: Index of refraction (1.0=air, 1.5=glass, 2.0=crystal)
//
// Returns: Displaced UV coordinate for sampling the backdrop
fn displacement_convex_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    // Calculate position relative to center (range -0.5 to 0.5)
    let center = vec2<f32>(0.5);
    let to_center = center - uv;
    let dist = length(to_center);

    // Convex lens formula: magnification decreases from center to edge
    // At center (dist=0): magnification = 1 + strength * (ior - 1)
    // At edge (dist=0.5): magnification approaches 1.0
    // This creates the "looking through glass" effect
    let magnification = 1.0 + strength * (ior - 1.0) * (1.0 - dist * 2.0);

    // Apply magnification by scaling the offset from center
    // Divide (not multiply) to achieve magnification (content appears larger)
    let displaced = center + (uv - center) / max(magnification, 0.1);

    return displaced;
}

// Concave lens displacement - center shrinks, edges expand (fisheye)
// Opposite of convex lens - creates a peephole/security camera effect.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Minification amount (0.0-0.5 typical)
// - ior: Index of refraction (affects edge distortion)
fn displacement_concave_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let to_center = uv - center;
    let dist = length(to_center);

    // Concave lens: minification at center, expansion at edges
    // Opposite of convex lens: shrink content to fit more in (zoom out)
    // Formula decays from max minification at center to 1.0 at edge
    let minification = 1.0 + strength * (ior - 1.0) * (1.0 - dist * 2.0);

    // Multiply (not divide) to achieve minification
    let displaced = center + to_center * minification;

    return displaced;
}

// Ripple displacement - concentric waves from center (animated)
// Creates expanding circular ripples like water after a droplet impact.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Wave amplitude (0.0-0.3 typical)
// - frequency: Wave frequency multiplier (passed via ior parameter)
// - time: Animation time (from screen_offset)
fn displacement_ripple(uv: vec2<f32>, strength: f32, frequency: f32, time: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let to_center = uv - center;
    let dist = length(to_center);

    // Skip if at exact center to avoid division by zero
    if dist < 0.001 {
        return uv;
    }

    // Wave parameters
    let wave_count = frequency * 10.0; // More waves with higher frequency
    let speed = 2.0;

    // Animated concentric waves - sin creates the oscillation
    // Waves expand outward over time
    let wave = sin(dist * wave_count - time * speed) * strength;

    // Attenuate effect toward edges (less distortion at boundaries)
    let edge_falloff = 1.0 - smoothstep(0.3, 0.5, dist);

    // Displace along the radial direction
    let direction = normalize(to_center);
    let offset = direction * wave * edge_falloff;

    return uv + offset;
}

// Heat haze displacement - animated noise (heat shimmer)
// Creates wavy distortion like heat rising from hot surfaces.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Distortion amount (0.0-0.2 typical)
// - scale: Noise scale (passed via ior parameter, higher = finer detail)
// - time: Animation time (from screen_offset)
fn displacement_heat_haze(uv: vec2<f32>, strength: f32, scale: f32, time: f32) -> vec2<f32> {
    // Generate two different noise values for x and y displacement
    // Using simple sine-based noise for GPU efficiency

    // Create undulating wave pattern
    let noise_scale = scale * 5.0;
    let speed = 1.5;

    // Multiple overlapping waves for organic look
    let wave1_x = sin(uv.y * noise_scale + time * speed) * 0.5;
    let wave2_x = sin(uv.y * noise_scale * 1.7 + time * speed * 0.8 + 1.3) * 0.3;
    let wave3_x = sin(uv.y * noise_scale * 2.3 - time * speed * 1.2) * 0.2;

    let wave1_y = cos(uv.x * noise_scale * 0.8 + time * speed * 0.7) * 0.3;
    let wave2_y = cos(uv.x * noise_scale * 1.5 + time * speed * 1.1 + 2.1) * 0.2;

    // Combine waves
    let noise_x = (wave1_x + wave2_x + wave3_x) * strength;
    let noise_y = (wave1_y + wave2_y) * strength * 0.5; // Less vertical distortion

    // Attenuate toward edges for clean boundaries
    let edge_x = smoothstep(0.0, 0.1, uv.x) * smoothstep(1.0, 0.9, uv.x);
    let edge_y = smoothstep(0.0, 0.1, uv.y) * smoothstep(1.0, 0.9, uv.y);
    let edge_mask = edge_x * edge_y;

    return uv + vec2<f32>(noise_x, noise_y) * edge_mask;
}

// Swirl displacement - rotational vortex effect
// Creates a swirling effect that rotates UVs around the center.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Maximum rotation in radians (0.0-2.0 typical)
// - falloff: Falloff exponent (passed via ior parameter, higher = rotation at center)
// - time: Animation time (from screen_offset, optional animation)
fn displacement_swirl(uv: vec2<f32>, strength: f32, falloff: f32, time: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let to_center = uv - center;
    let dist = length(to_center);

    // Skip if at exact center
    if dist < 0.001 {
        return uv;
    }

    // Rotation amount decreases with distance from center
    // Using power function for controllable falloff
    let normalized_dist = dist * 2.0; // 0 at center, 1 at edge
    let rotation_factor = pow(1.0 - normalized_dist, max(falloff, 0.5));

    // Apply rotation (with optional slow animation)
    let angle = strength * rotation_factor + time * 0.2;

    // Rotation matrix
    let cos_a = cos(angle);
    let sin_a = sin(angle);
    let rotated = vec2<f32>(
        to_center.x * cos_a - to_center.y * sin_a,
        to_center.x * sin_a + to_center.y * cos_a
    );

    return center + rotated;
}

// Apply displacement based on shape type
// Returns the displaced UV coordinate for sampling
//
// Shape values:
// 0 = None (no displacement)
// 1 = ConvexLens (center magnifies)
// 2 = ConcaveLens (center shrinks/fisheye)
// 3 = Ripple (animated water waves)
// 4 = HeatHaze (animated heat shimmer)
// 5 = Swirl (rotational vortex)
fn apply_displacement(uv: vec2<f32>, shape: u32, strength: f32, ior: f32, time: f32) -> vec2<f32> {
    // Shape 0 = None (no displacement)
    if shape == 0u || strength < 0.001 {
        return uv;
    }

    // Shape 1 = Convex Lens
    if shape == 1u {
        return displacement_convex_lens(uv, strength, ior);
    }

    // Shape 2 = Concave Lens
    if shape == 2u {
        return displacement_concave_lens(uv, strength, ior);
    }

    // Shape 3 = Ripple (animated)
    if shape == 3u {
        return displacement_ripple(uv, strength, ior, time);
    }

    // Shape 4 = Heat Haze (animated)
    if shape == 4u {
        return displacement_heat_haze(uv, strength, ior, time);
    }

    // Shape 5 = Swirl
    if shape == 5u {
        return displacement_swirl(uv, strength, ior, time);
    }

    // Unknown shape, return unchanged
    return uv;
}

// Signed distance function for rounded rectangle
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    // Select corner radius based on quadrant
    var radii = r;
    if p.x > 0.0 {
        radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z); // swap left/right
    }
    if p.y > 0.0 {
        radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x); // swap top/bottom
    }
    let radius = radii.x;

    let q = abs(p) - b + vec2<f32>(radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
}

// Signed distance function for rounded rectangle with corner smoothing (squircle)
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
// smoothing: 0.0 = standard rounded rect, 0.6 = squircle, 1.0 = superellipse
fn sd_rounded_box_smooth(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>, smoothing: f32) -> f32 {
    // If no smoothing, use standard rounded box
    if smoothing <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    // Get standard rounded box distance
    let standard = sd_rounded_box(p, b, r);

    // Calculate superellipse-based distance for smoothing
    // The exponent n controls the curve: n=2 is circle, higher n approaches rectangle
    // We interpolate between rounded rect (n≈2) and more rectangular (n≈6)
    let n = 2.0 + (1.0 - smoothing) * 4.0;

    // Normalize position relative to box size
    let np = abs(p) / max(b, vec2<f32>(0.001));

    // Superellipse implicit equation: (x/a)^n + (y/b)^n = 1
    // Distance approximation based on superellipse
    let se = pow(pow(np.x, n) + pow(np.y, n), 1.0 / n) - 1.0;
    let se_dist = se * min(b.x, b.y);

    // Blend between standard rounded rect and superellipse based on smoothing
    return mix(standard, se_dist, smoothing);
}

// Calculate alpha for SDF-based masking with anti-aliasing
fn sdf_mask_alpha(frag_pos: vec2<f32>) -> f32 {
    // Check if masking is enabled (clip_rect has non-zero size)
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return 1.0; // No masking
    }

    // Check if any corner radius is non-zero
    let max_radius = max(max(uniforms.corner_radii.x, uniforms.corner_radii.y),
                         max(uniforms.corner_radii.z, uniforms.corner_radii.w));
    if max_radius <= 0.0 {
        return 1.0; // No rounded corners, scissor rect handles clipping
    }

    // Calculate position relative to clip rect center
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    let p = frag_pos - clip_center;

    // Calculate SDF with corner smoothing (squircle support)
    let half_size = clip_size * 0.5;
    let corner_smoothing = uniforms.corner_smoothing.x;
    let dist = sd_rounded_box_smooth(p, half_size, uniforms.corner_radii, corner_smoothing);

    // Anti-aliased edge (1 pixel transition)
    return 1.0 - smoothstep(-1.0, 1.0, dist);
}

// ============================================================================
// Adaptive Vibrancy Functions
// ============================================================================

// Calculate luminance (Rec. 709)
fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// Analyze backdrop neighborhood for adaptive vibrancy.
// Uses a 3x3 kernel (9 samples) at sample_radius = 1.0.
// Returns luminance statistics and edge strength for blend mode selection.
fn analyze_backdrop(uv: vec2<f32>, sample_radius: f32) -> BackdropAnalysis {
    var result: BackdropAnalysis;

    // Get texture dimensions for proper pixel spacing
    let tex_size = vec2<f32>(textureDimensions(source_texture));
    let pixel_size = 1.0 / tex_size;
    let offset = pixel_size * sample_radius;

    // Sample center
    let center = textureSample(source_texture, source_sampler, uv).rgb;
    result.center_luma = luminance(center);

    // 3x3 kernel sampling
    var sum_luma: f32 = result.center_luma;
    var sum_sq_luma: f32 = result.center_luma * result.center_luma;

    // Sobel edge detection accumulators
    var gx: f32 = 0.0;
    var gy: f32 = 0.0;

    // Sample 8 neighbors in a 3x3 pattern
    // Sobel kernels:
    // Gx: [-1 0 +1]    Gy: [+1 +2 +1]
    //     [-2 0 +2]        [ 0  0  0]
    //     [-1 0 +1]        [-1 -2 -1]

    // Top-left (-1, -1)
    let tl = textureSample(source_texture, source_sampler, uv + vec2(-offset.x, -offset.y)).rgb;
    let tl_luma = luminance(tl);
    sum_luma += tl_luma;
    sum_sq_luma += tl_luma * tl_luma;
    gx += tl_luma * -1.0;
    gy += tl_luma * 1.0;

    // Top-center (0, -1)
    let tc = textureSample(source_texture, source_sampler, uv + vec2(0.0, -offset.y)).rgb;
    let tc_luma = luminance(tc);
    sum_luma += tc_luma;
    sum_sq_luma += tc_luma * tc_luma;
    gy += tc_luma * 2.0;

    // Top-right (+1, -1)
    let tr = textureSample(source_texture, source_sampler, uv + vec2(offset.x, -offset.y)).rgb;
    let tr_luma = luminance(tr);
    sum_luma += tr_luma;
    sum_sq_luma += tr_luma * tr_luma;
    gx += tr_luma * 1.0;
    gy += tr_luma * 1.0;

    // Middle-left (-1, 0)
    let ml = textureSample(source_texture, source_sampler, uv + vec2(-offset.x, 0.0)).rgb;
    let ml_luma = luminance(ml);
    sum_luma += ml_luma;
    sum_sq_luma += ml_luma * ml_luma;
    gx += ml_luma * -2.0;

    // Middle-right (+1, 0)
    let mr = textureSample(source_texture, source_sampler, uv + vec2(offset.x, 0.0)).rgb;
    let mr_luma = luminance(mr);
    sum_luma += mr_luma;
    sum_sq_luma += mr_luma * mr_luma;
    gx += mr_luma * 2.0;

    // Bottom-left (-1, +1)
    let bl = textureSample(source_texture, source_sampler, uv + vec2(-offset.x, offset.y)).rgb;
    let bl_luma = luminance(bl);
    sum_luma += bl_luma;
    sum_sq_luma += bl_luma * bl_luma;
    gx += bl_luma * -1.0;
    gy += bl_luma * -1.0;

    // Bottom-center (0, +1)
    let bc = textureSample(source_texture, source_sampler, uv + vec2(0.0, offset.y)).rgb;
    let bc_luma = luminance(bc);
    sum_luma += bc_luma;
    sum_sq_luma += bc_luma * bc_luma;
    gy += bc_luma * -2.0;

    // Bottom-right (+1, +1)
    let br = textureSample(source_texture, source_sampler, uv + vec2(offset.x, offset.y)).rgb;
    let br_luma = luminance(br);
    sum_luma += br_luma;
    sum_sq_luma += br_luma * br_luma;
    gx += br_luma * 1.0;
    gy += br_luma * -1.0;

    // Compute statistics
    let count = 9.0;
    result.average_luma = sum_luma / count;

    // Variance-based local contrast
    let variance = (sum_sq_luma / count) - (result.average_luma * result.average_luma);
    result.local_contrast = sqrt(max(variance, 0.0));

    // Sobel gradient magnitude (edge strength)
    result.edge_strength = sqrt(gx * gx + gy * gy);

    return result;
}

// Photoshop-style overlay blend
// Multiplies dark colors and screens light colors
fn blend_overlay(base: vec3<f32>, blend: vec3<f32>) -> vec3<f32> {
    let threshold = vec3<f32>(0.5);
    let dark = 2.0 * base * blend;
    let light = 1.0 - 2.0 * (1.0 - base) * (1.0 - blend);
    return select(light, dark, base < threshold);
}

// Pegtop soft light blend (continuous, no discontinuity at 0.5)
// More subtle than overlay, preserves more of the base color
fn blend_soft_light(base: vec3<f32>, blend: vec3<f32>) -> vec3<f32> {
    return (1.0 - 2.0 * blend) * base * base + 2.0 * blend * base;
}

// Apply the selected blend mode
// blend_mode: 0=Auto, 1=Lighten, 2=Darken, 3=Overlay, 4=SoftLight
fn apply_blend_mode(
    base: vec3<f32>,
    effect: vec3<f32>,
    blend_mode: u32,
    avg_luma: f32
) -> vec3<f32> {
    switch blend_mode {
        // Auto: Select lighten/darken based on average luminance
        case 0u: {
            if avg_luma < 0.5 {
                return max(base, effect); // Lighten on dark backgrounds
            } else {
                return min(base, effect); // Darken on light backgrounds
            }
        }
        // Lighten: Always use the lighter value
        case 1u: {
            return max(base, effect);
        }
        // Darken: Always use the darker value
        case 2u: {
            return min(base, effect);
        }
        // Overlay: Contrast-enhancing blend
        case 3u: {
            return blend_overlay(base, effect);
        }
        // SoftLight: Subtle blend
        case 4u: {
            return blend_soft_light(base, effect);
        }
        // Default to auto behavior
        default: {
            if avg_luma < 0.5 {
                return max(base, effect);
            } else {
                return min(base, effect);
            }
        }
    }
}

// Apply border blend with adjustable feather width.
// border_blend: 0.0 = soft (2.0px feather), 1.0 = hard (0.5px feather)
fn apply_border_blend(frag_pos: vec2<f32>, border_blend: f32) -> f32 {
    // Check if masking is enabled
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return 1.0;
    }

    // Check for corner radii
    let max_radius = max(max(uniforms.corner_radii.x, uniforms.corner_radii.y),
                         max(uniforms.corner_radii.z, uniforms.corner_radii.w));
    if max_radius <= 0.0 {
        return 1.0;
    }

    // Calculate position relative to clip rect center
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    let p = frag_pos - clip_center;

    // Calculate SDF with corner smoothing (squircle support)
    let half_size = clip_size * 0.5;
    let corner_smoothing = uniforms.corner_smoothing.x;
    let dist = sd_rounded_box_smooth(p, half_size, uniforms.corner_radii, corner_smoothing);

    // Interpolate feather width: 2.0px at border_blend=0, 0.5px at border_blend=1
    let feather = mix(2.0, 0.5, border_blend);
    let half_feather = feather * 0.5;

    // Anti-aliased edge with variable feather
    return 1.0 - smoothstep(-half_feather, half_feather, dist);
}

// Main material composite fragment shader
@fragment
fn fs_material(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    // Unpack material parameters
    let vibrancy = uniforms.material.x;
    let brightness = uniforms.material.y;
    let noise_intensity = uniforms.material.z;
    let flags = u32(uniforms.material.w);
    let use_linear = (flags & 1u) != 0u;
    let stable_noise = (flags & 2u) != 0u;
    let use_blue_noise = (flags & 4u) != 0u;

    // Unpack displacement parameters
    let displacement_shape = u32(uniforms.displacement.x);
    let displacement_strength = uniforms.displacement.y;
    let displacement_ior = uniforms.displacement.z;

    // Apply UV displacement for Liquid Glass lens effect
    // We need to compute local coordinates within the backdrop region.
    // The clip_rect defines the region bounds in screen pixels.
    // in.position.xy is the current fragment position in screen pixels.
    let clip_pos = uniforms.clip_rect.xy;
    let clip_size = uniforms.clip_rect.zw;

    // Calculate local UV within the backdrop region (0-1 range)
    // where 0.5, 0.5 is the center of the region
    var local_uv = vec2<f32>(0.5, 0.5);
    if clip_size.x > 0.0 && clip_size.y > 0.0 {
        local_uv = (in.position.xy - clip_pos) / clip_size;
    }

    // Apply displacement in local space
    // Use displacement.w as raw animation time for animated effects (Ripple, HeatHaze, Swirl)
    let time = uniforms.displacement.w;
    let displaced_local = apply_displacement(local_uv, displacement_shape, displacement_strength, displacement_ior, time);

    // Compute displaced UV directly from displaced local coordinates
    // composite_uv_rect: xy = offset (where original region starts in blur texture)
    //                    zw = scale (original region size / expanded region size)
    // Maps local (0-1) coordinates to blur texture UV: uv = offset + local * scale
    let composite_offset = uniforms.composite_uv_rect.xy;
    let composite_scale = uniforms.composite_uv_rect.zw;
    let displaced_uv = composite_offset + displaced_local * composite_scale;

    // Sample source texture with displaced UV
    var color = textureSample(source_texture, source_sampler, displaced_uv);

    // Convert to linear space if enabled (prevents dark halos)
    if use_linear {
        color = vec4(srgb_to_linear(color.rgb), color.a);
    }

    // Apply brightness adjustment
    if abs(brightness) > 0.001 {
        color = vec4(color.rgb + vec3<f32>(brightness), color.a);
    }

    // Apply vibrancy (selective saturation boost)
    if abs(vibrancy - 1.0) > 0.001 {
        color = vec4(apply_vibrancy(color.rgb, vibrancy), color.a);
    }

    // Convert back to sRGB if we were in linear
    if use_linear {
        color = vec4(linear_to_srgb(color.rgb), color.a);
    }

    // Apply tint
    color = color * uniforms.tint;

    // Apply noise for anti-banding (always in sRGB)
    if noise_intensity > 0.001 {
        color = vec4(apply_noise(color.rgb, in.screen_pos, noise_intensity, stable_noise, use_blue_noise), color.a);
    }

    // Apply mask alpha for anti-aliased edges and clamp to valid range
    color.a *= mask_alpha;
    return clamp(color, vec4<f32>(0.0), vec4<f32>(1.0));
}

// Simple copy variant (no material processing, for performance)
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    var color = textureSample(source_texture, source_sampler, in.uv) * uniforms.tint;
    color.a *= mask_alpha;
    return color;
}

// Temporal material composite with adaptive vibrancy
// Uses multi-scale sampling and temporal blending for flicker-free results
@fragment
fn fs_material_temporal(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply border blend for adaptive edge sharpness
    let border_alpha = apply_border_blend(in.position.xy, adaptive.params.z);
    if border_alpha <= 0.0 {
        discard;
    }

    // Unpack material parameters
    let vibrancy = uniforms.material.x;
    let brightness = uniforms.material.y;
    let noise_intensity = uniforms.material.z;
    let flags = u32(uniforms.material.w);
    let use_linear = (flags & 1u) != 0u;
    let stable_noise = (flags & 2u) != 0u;
    let use_blue_noise = (flags & 4u) != 0u;

    // Unpack adaptive parameters
    let sample_radius = adaptive.params.x;
    let vibrancy_boost = adaptive.params.y;
    let temporal_blend = adaptive.params.w;
    let blend_mode = adaptive.flags.x;

    // Sample current frame
    var color = textureSample(source_texture, source_sampler, in.uv);

    // Convert to linear space if enabled
    if use_linear {
        color = vec4(srgb_to_linear(color.rgb), color.a);
    }

    // Apply brightness adjustment
    if abs(brightness) > 0.001 {
        color = vec4(color.rgb + vec3<f32>(brightness), color.a);
    }

    // Analyze backdrop for adaptive vibrancy
    let analysis = analyze_backdrop(in.uv, sample_radius);

    // Calculate effective vibrancy (base + boost)
    let effective_vibrancy = vibrancy + vibrancy_boost;

    // Apply vibrancy with blend mode
    if abs(effective_vibrancy - 1.0) > 0.001 {
        let vibrant_color = apply_vibrancy(color.rgb, effective_vibrancy);
        // Apply blend mode based on backdrop analysis
        color = vec4(
            apply_blend_mode(color.rgb, vibrant_color, blend_mode, analysis.average_luma),
            color.a
        );
    }

    // Convert back to sRGB if we were in linear
    if use_linear {
        color = vec4(linear_to_srgb(color.rgb), color.a);
    }

    // Temporal blending with previous frame
    if temporal_blend > 0.001 {
        let previous = textureSample(previous_texture, previous_sampler, in.uv);
        color = vec4(mix(color.rgb, previous.rgb, temporal_blend), color.a);
    }

    // Apply tint
    color = color * uniforms.tint;

    // Apply noise for anti-banding
    if noise_intensity > 0.001 {
        color = vec4(apply_noise(color.rgb, in.screen_pos, noise_intensity, stable_noise, use_blue_noise), color.a);
    }

    // Apply border alpha and clamp to valid range
    color.a *= border_alpha;
    return clamp(color, vec4<f32>(0.0), vec4<f32>(1.0));
}
