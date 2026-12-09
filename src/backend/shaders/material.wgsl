// Material Composite Shader
//
// Composites blurred backdrop with translucent material properties:
// - Vibrancy: Selective saturation boost (muted colors boosted more)
// - Brightness: Multiplicative gain applied to the composited backdrop
// - Noise: Dithering for anti-banding
// - Linear space: Proper color blending
//
// Reference: Physically motivated translucent materials and backdrop vibrancy
//
// ──────────────────────────────────────────────────────────────────────
//  Coordinate spaces — read this before touching rotation code
// ──────────────────────────────────────────────────────────────────────
//
// There are three distinct spaces, which is what made rotation tricky:
//
//   SCREEN       Physical pixels. `frag_pos` (in.position.xy) is here.
//                The backdrop texture is sampled with UVs that are
//                ultimately in screen space.
//
//   UN-ROTATED   The quad's local [0,1] space, treated as if the quad
//                were axis-aligned. `clip_rect` (xy=origin, zw=size) is
//                in this frame — used as the SDF half_size and as the
//                reference for the displacement UV space.
//
//   AABB         The axis-aligned bounding box of the rotated quad in
//                screen space. This is the blit source, the scissor
//                rect, and the domain of `composite_uv_rect` (which
//                maps [0,1] AABB-space → blur texture UV).
//
// Rules:
//
//   * SDF shape/gradient — evaluate in UN-ROTATED space. Counter-rotate
//     `p = frag_pos - center` by `-rotation` before calling
//     `sdf_for_shape()` / `sdf_gradient_for_shape()`. The SDF must
//     follow the quad's rotation, so the mask, corner pinches, and
//     edge refraction align with the rotated geometry.
//
//   * Refraction offset — the gradient is in un-rotated space, but
//     the UV it displaces is in screen space. Rotate the gradient
//     back by `+rotation` before building the refraction offset so
//     the two agree on direction.
//
//   * Displacement UV space — `local_uv` is in UN-ROTATED space so
//     magnification and refraction have consistent scale independent
//     of rotation (important: a circle lens is rotationally symmetric
//     and its edge distortion must look identical at any angle).
//     After displacement, convert to AABB space via
//     `0.5 + (uv - 0.5) * (clip_size / aabb_size)` before mapping
//     through `composite_uv_rect`.
//
//   * Backdrop texture sampling — must stay in screen space. The blur
//     target is axis-aligned; only the lens *shape* rotates, not the
//     sampled content behind the glass.

struct MaterialUniforms {
    // x = effect strength: mix of the processed blur over the raw blur.
    effect: vec4<f32>,
    // Source UV rect: (x, y, width, height)
    source_rect: vec4<f32>,
    // Material properties
    // x: vibrancy (0.0-2.0, 1.0 = neutral)
    // y: brightness offset (-1.0 = black, 0.0 = neutral, +1.0 = 2x; applied as color *= 1 + brightness)
    // z: noise_intensity (0.0-0.15)
    // w: flags (bit 0 = linear_space, bit 1 = stable_noise)
    material: vec4<f32>,
    // Screen position for stable noise (updated per-frame if not stable)
    screen_offset: vec2<f32>,
    // Shape type for SDF masking (0=RoundedRect, 1=Ellipse, 2=Polygon, 3=Line)
    shape_type: f32,
    // Polygon ID for polygon SDF masking (index into polygon storage buffer).
    // Only used when shape_type == 2 (Polygon).
    polygon_id: f32,
    // Clip rect in pixels: (x, y, width, height). For SDF corner masking.
    // Set to (0, 0, 0, 0) to disable masking.
    clip_rect: vec4<f32>,
    // Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left]
    corner_radii: vec4<f32>,
    // Corner smoothing for squircle geometry (refractive glass)
    // x: corner_smoothing (0.0=standard rounded rect, 0.6=squircle, 1.0=superellipse)
    // y: displacement_edge_strength (0.0 = use center strength for both)
    // z, w: reserved/padding
    corner_smoothing: vec4<f32>,
    // UV Displacement (refractive lens effect)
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
    // Vertex count for polygon SDF masking.
    // Only used when shape_type == 2 (Polygon).
    vertex_count: f32,
    // Rotation angle in radians (Z-axis, around the region center).
    // See header comment "Coordinate spaces" for how this is applied.
    //   - SDF mask / border: counter-rotate p by -rotation
    //   - Lens displacement: counter-rotate p for SDF/gradient,
    //     rotate gradient back by +rotation for the refraction offset
    rotation: f32,
    // Padding for alignment
    _pad2a: f32,
    _pad2b: f32,
    // EdgeBand displacement in physical px: x = e-fold width, y = pull at the edge.
    edge_band: vec4<f32>,
    // Glass fill color (blended over blurred backdrop before processing).
    // Alpha controls blend strength. Default (0,0,0,0) = no fill.
    glass_fill_color: vec4<f32>,
    // Tint laid over the finished blur; alpha is the overlay's opacity.
    tint: vec4<f32>,
    // Rim band of the colour stage: the fill mixed over the blur inside
    // `rim.x` physical px of the edge, in place of glass_fill_color.
    rim_fill_color: vec4<f32>,
    // x: rim width in physical px (0 = no rim), y: rim brightness offset
    // (replaces material.y inside the band); z, w unused.
    rim: vec4<f32>,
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

// Polygon storage buffer for polygon SDF masking (bind group 2, binding 2)
// Shares the auxiliary bind group with blue noise.
struct PolygonData {
    // Vertices 0-23 as 12 vec4s (pairs of x,y coords)
    verts_01: vec4<f32>,  // [v0.x, v0.y, v1.x, v1.y]
    verts_23: vec4<f32>,  // [v2.x, v2.y, v3.x, v3.y]
    verts_45: vec4<f32>,  // [v4.x, v4.y, v5.x, v5.y]
    verts_67: vec4<f32>,  // [v6.x, v6.y, v7.x, v7.y]
    verts_89: vec4<f32>,  // [v8.x, v8.y, v9.x, v9.y]
    verts_ab: vec4<f32>,  // [v10.x, v10.y, v11.x, v11.y]
    verts_cd: vec4<f32>,  // [v12.x, v12.y, v13.x, v13.y]
    verts_ef: vec4<f32>,  // [v14.x, v14.y, v15.x, v15.y]
    verts_gh: vec4<f32>,  // [v16.x, v16.y, v17.x, v17.y]
    verts_ij: vec4<f32>,  // [v18.x, v18.y, v19.x, v19.y]
    verts_kl: vec4<f32>,  // [v20.x, v20.y, v21.x, v21.y]
    verts_mn: vec4<f32>,  // [v22.x, v22.y, v23.x, v23.y]

    // Per-vertex corner radii as 6 vec4s
    radii_0: vec4<f32>,   // [r0, r1, r2, r3]
    radii_1: vec4<f32>,   // [r4, r5, r6, r7]
    radii_2: vec4<f32>,   // [r8, r9, r10, r11]
    radii_3: vec4<f32>,   // [r12, r13, r14, r15]
    radii_4: vec4<f32>,   // [r16, r17, r18, r19]
    radii_5: vec4<f32>,   // [r20, r21, r22, r23]
}

@group(2) @binding(2)
var<storage, read> polygons: array<PolygonData>;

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

// Brightness: multiplicative gain applied to RGB.
// Multiplying preserves zero, so dark backdrops scale gracefully instead of
// clipping past the 0 floor (an additive offset crushed any sample whose
// value was smaller than |brightness|, which on dark scenes meant the entire
// processed branch went black for moderately negative values).
//   brightness =  0.0 -> x1.0  (neutral)
//   brightness = -0.5 -> x0.5  (half)
//   brightness = -1.0 -> x0.0  (black)
//   brightness = +1.0 -> x2.0  (doubled)
// Applied in sRGB so the factor feels perceptually uniform; clamped against
// brightness < -1 so a user-supplied out-of-range value can't invert sign.
fn apply_brightness(color: vec3<f32>, brightness: f32) -> vec3<f32> {
    return color * max(0.0, 1.0 + brightness);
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

// Sample blue noise from texture (screen-space coordinates)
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

// Sample blue noise at arbitrary UV coordinates (for displacement effects)
// The 64x64 texture tiles seamlessly, so we can use any UV scale.
fn sample_blue_noise_uv(uv: vec2<f32>) -> f32 {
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
// UV Displacement Functions (Refractive Glass)
// ============================================================================
//
// Refractive glass uses SDF-based refraction:
// 1. Compute SDF gradient to get surface normal direction (X, Y)
// 2. Z component of normal based on distance-to-edge (curvature)
// 3. Apply Snell's law refraction using the computed 3D normal
//
// This approach works for ANY shape because it's based on the SDF, not geometry.
// References:
// - https://imadr.me/liquid-glass/
// - https://iquilezles.org/articles/normalsSDF/

// Compute 2D SDF gradient via central differences
// This gives the direction perpendicular to the shape's edge at any point.
// Works for ANY shape - rounded rects, circles, polygons, etc.
fn sdf_gradient(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>, smoothing: f32) -> vec2<f32> {
    let eps = 1.0; // 1 pixel for screen-space gradient
    let h = vec2<f32>(eps, 0.0);

    // Central differences: gradient = (f(p+h) - f(p-h)) / 2h
    // Division by 2h omitted since we normalize anyway
    let gx = sd_rounded_box_smooth(p + h.xy, half_size, radii, smoothing)
           - sd_rounded_box_smooth(p - h.xy, half_size, radii, smoothing);
    let gy = sd_rounded_box_smooth(p + h.yx, half_size, radii, smoothing)
           - sd_rounded_box_smooth(p - h.yx, half_size, radii, smoothing);

    return vec2<f32>(gx, gy);
}

// Build a 3D normal from SDF for glass refraction
// - XY: SDF gradient (direction away from edge)
// - Z: Based on distance to edge (creates the "dome" shape)
fn sdf_to_normal(sdf_dist: f32, gradient: vec2<f32>, thickness: f32) -> vec3<f32> {
    // Normalize the 2D gradient
    let grad_len = length(gradient);
    let grad_normalized = select(vec2<f32>(0.0), gradient / grad_len, grad_len > 0.001);

    // Z component: Creates the lens curvature profile
    // At center (large negative SDF): Z ≈ 1 (flat, looking straight through)
    // At edge (SDF ≈ 0): Z ≈ 0 (steep angle, strong refraction)
    // The thickness parameter controls how "domed" the glass appears
    let edge_proximity = 1.0 - smoothstep(-thickness, 0.0, sdf_dist);
    let z = edge_proximity;

    // Combine into 3D normal (pointing "outward" from the glass surface)
    // XY components are stronger near edges, Z is stronger at center
    let xy_strength = 1.0 - edge_proximity;
    return normalize(vec3<f32>(grad_normalized * xy_strength, z));
}

// Compute UV displacement using Snell's law refraction
// Constructs proper 3D refraction from view direction through tilted surface.
//
// normal: 3D surface normal from SDF (XY = gradient direction, Z = flatness)
// ior: index of refraction (1.5 = glass)
// strength: overall effect strength (scales the UV offset)
fn compute_refraction_offset(normal: vec3<f32>, ior: f32, strength: f32) -> vec2<f32> {
    // View direction: from camera toward surface (looking into the screen)
    // This is the incident ray for refraction
    let incident = vec3<f32>(0.0, 0.0, -1.0);

    // Snell's law: eta = n1/n2 (air to glass)
    let eta = 1.0 / ior;

    // Cosine of incident angle: cos_i = dot(-I, N)
    // With I = (0,0,-1) and N pointing toward viewer, this gives positive values
    let cos_i = dot(-incident, normal);

    // Check for valid refraction (cos_i should be positive)
    if cos_i <= 0.0 {
        return vec2<f32>(0.0);
    }

    // Snell's law: sin²(θt) = η² * sin²(θi) = η² * (1 - cos²(θi))
    let sin_t2 = eta * eta * (1.0 - cos_i * cos_i);

    // Check for total internal reflection
    if sin_t2 > 1.0 {
        return vec2<f32>(0.0);
    }

    let cos_t = sqrt(1.0 - sin_t2);

    // Refracted direction: R = η*I + (η*cos_i - cos_t)*N
    let refracted = eta * incident + (eta * cos_i - cos_t) * normal;

    // The XY components of the refracted vector give the UV offset direction
    // Scale by strength for artistic control
    return refracted.xy * strength;
}

// Convex lens displacement - HYBRID: center magnification + edge refraction
// Combines two effects for refractive glass lens distortion:
//
// 1. CENTER MAGNIFICATION: Parabolic profile pulls UVs inward at center
//    (like a magnifying glass - rays converge)
//
// 2. EDGE REFRACTION: Snell's law at steep edges creates the glass "kick"
//    (the characteristic edge distortion of thick glass)
//
// Uses SDF for shape-aware masking (respects squircle corners for G2+ continuity)
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Overall effect strength (0.0-1.0)
// - ior: Index of refraction (1.5 = glass)
// - frag_pos: Fragment position in pixels
// - clip_pos: Element position in pixels
// - clip_size: Element size in pixels
// - radii: Corner radii in pixels
// - smoothing: Corner smoothing (0 = rounded rect, 0.6 = squircle)
fn displacement_convex_lens_sdf(
    uv: vec2<f32>,
    strength: f32,
    edge_strength: f32,
    ior: f32,
    frag_pos: vec2<f32>,
    clip_pos: vec2<f32>,
    clip_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32
) -> vec2<f32> {
    // Position relative to element center (in pixels)
    let center = clip_pos + clip_size * 0.5;
    var p = frag_pos - center;
    let half_size = clip_size * 0.5;

    // Counter-rotate p into local space for SDF evaluation.
    // The SDF shape must follow the quad's rotation.
    let rot = uniforms.rotation;
    let has_rotation = abs(rot) > 0.001;
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        p = vec2<f32>(
            p.x * cos_r + p.y * sin_r,
           -p.x * sin_r + p.y * cos_r,
        );
    }

    // Use SDF for shape masking (dispatches based on shape type)
    let sdf_dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
    if sdf_dist >= 0.0 {
        return uv;
    }

    // Normalized position within the shape (-1 to 1)
    let normalized_pos = p / half_size;
    let dist_from_center = length(normalized_pos);

    // === EFFECT 1: CENTER MAGNIFICATION ===
    // Parabolic lens profile: strongest at center, zero at edge
    let lens_height = max(1.0 - dist_from_center * dist_from_center, 0.0);
    let mag_factor = 1.0 + (ior - 1.0) * strength * lens_height * 0.5;

    // Apply magnification (pull UVs toward center)
    let local_center = vec2<f32>(0.5, 0.5);
    let offset = uv - local_center;
    var result_uv = local_center + offset / mag_factor;

    // === EFFECT 2: EDGE REFRACTION (Snell's law) ===
    // Compute SDF gradient in local space (where the shape is axis-aligned)
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type);

    // Rotate gradient back to screen space so the refraction offset
    // displaces UVs in the correct direction.
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        gradient = vec2<f32>(
            gradient.x * cos_r - gradient.y * sin_r,
            gradient.x * sin_r + gradient.y * cos_r,
        );
    }

    // Lens thickness controls the "dome" profile for edge refraction
    let thickness = min(half_size.x, half_size.y) * 0.5;

    // Build 3D normal: steep at edges (strong refraction), flat at center
    let normal = sdf_to_normal(sdf_dist, gradient, thickness);

    // Use edge_strength for refraction (independent from center magnification)
    // When edge_strength is 0, fall back to center strength for backwards compat
    let effective_edge = select(strength, edge_strength, edge_strength > 0.0);
    let refraction_offset = compute_refraction_offset(normal, ior, effective_edge);

    // Edge refraction is strongest near edges (where normal tilts)
    // The sdf_to_normal already handles this via xy_strength
    result_uv = result_uv + refraction_offset;

    return result_uv;
}

// Edge-band displacement: a fixed-width inward pull along the element edge.
// The backdrop is drawn toward the interior by `pull` px at the edge, decaying
// as exp(-distance / width); width and pull are in physical px and do not
// depend on the element's size, which is how a measured glass material
// refracts. Inside the band the pull follows the SDF gradient, so corners
// pull diagonally like the straight edges pull inward.
fn displacement_edge_band_sdf(
    uv: vec2<f32>,
    width: f32,
    pull: f32,
    frag_pos: vec2<f32>,
    clip_pos: vec2<f32>,
    clip_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32
) -> vec2<f32> {
    let center = clip_pos + clip_size * 0.5;
    var p = frag_pos - center;
    let half_size = clip_size * 0.5;
    let rot = uniforms.rotation;
    let has_rotation = abs(rot) > 0.001;
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        p = vec2<f32>(p.x * cos_r + p.y * sin_r, -p.x * sin_r + p.y * cos_r);
    }
    let sdf_dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
    if sdf_dist >= 0.0 || width <= 0.0 || pull <= 0.0 {
        return uv;
    }
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type);
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        gradient = vec2<f32>(gradient.x * cos_r - gradient.y * sin_r, gradient.x * sin_r + gradient.y * cos_r);
    }
    let grad_len = length(gradient);
    let inward = select(vec2<f32>(0.0), -gradient / grad_len, grad_len > 0.001);
    let offset_px = inward * pull * exp(sdf_dist / width);
    return uv + offset_px / clip_size;
}

// Concave lens displacement - HYBRID: center minification + edge refraction
// Combines two effects for fisheye/wide-angle style:
//
// 1. CENTER MINIFICATION: Parabolic profile pushes UVs outward at center
//    (like a fisheye lens - rays diverge)
//
// 2. EDGE REFRACTION: Inverted Snell's law at steep edges
//    (the characteristic edge distortion, inverted from convex)
//
// Uses SDF for shape-aware masking (respects squircle corners for G2+ continuity)
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Overall effect strength (0.0-1.0)
// - ior: Index of refraction (1.5 = glass)
// - frag_pos: Fragment position in pixels
// - clip_pos: Element position in pixels
// - clip_size: Element size in pixels
// - radii: Corner radii in pixels
// - smoothing: Corner smoothing (0 = rounded rect, 0.6 = squircle)
fn displacement_concave_lens_sdf(
    uv: vec2<f32>,
    strength: f32,
    edge_strength: f32,
    ior: f32,
    frag_pos: vec2<f32>,
    clip_pos: vec2<f32>,
    clip_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32
) -> vec2<f32> {
    // Position relative to element center (in pixels)
    let center = clip_pos + clip_size * 0.5;
    var p = frag_pos - center;
    let half_size = clip_size * 0.5;

    // Counter-rotate p into local space for SDF evaluation.
    let rot = uniforms.rotation;
    let has_rotation = abs(rot) > 0.001;
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        p = vec2<f32>(
            p.x * cos_r + p.y * sin_r,
           -p.x * sin_r + p.y * cos_r,
        );
    }

    // Use SDF for shape masking (dispatches based on shape type)
    let sdf_dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
    if sdf_dist >= 0.0 {
        return uv;
    }

    // Normalized position within the shape (-1 to 1)
    let normalized_pos = p / half_size;
    let dist_from_center = length(normalized_pos);

    // === EFFECT 1: CENTER MINIFICATION ===
    // Inverse parabolic profile: strongest at center, zero at edge
    let lens_depth = max(1.0 - dist_from_center * dist_from_center, 0.0);
    let min_factor = 1.0 + (ior - 1.0) * strength * lens_depth * 0.3;

    // Apply minification (push UVs away from center)
    let local_center = vec2<f32>(0.5, 0.5);
    let offset = uv - local_center;
    var result_uv = local_center + offset * min_factor;

    // === EFFECT 2: EDGE REFRACTION (inverted Snell's law) ===
    // Compute SDF gradient in local space
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type);

    // Rotate gradient back to screen space
    if has_rotation {
        let cos_r = cos(rot);
        let sin_r = sin(rot);
        gradient = vec2<f32>(
            gradient.x * cos_r - gradient.y * sin_r,
            gradient.x * sin_r + gradient.y * cos_r,
        );
    }

    // Lens thickness controls the "dome" profile for edge refraction
    let thickness = min(half_size.x, half_size.y) * 0.5;

    // Build 3D normal, but INVERT XY for concave effect
    let convex_normal = sdf_to_normal(sdf_dist, gradient, thickness);
    let normal = vec3<f32>(-convex_normal.xy, convex_normal.z);

    // Use edge_strength for refraction (independent from center minification)
    // When edge_strength is 0, fall back to center strength for backwards compat
    let effective_edge = select(strength, edge_strength, edge_strength > 0.0);
    let refraction_offset = compute_refraction_offset(normal, ior, effective_edge);

    // Add edge refraction
    result_uv = result_uv + refraction_offset;

    return result_uv;
}

// Legacy convex lens (simple version for backwards compatibility)
// Uses distance-from-center approximation, not SDF-based
fn displacement_convex_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let offset = uv - center;
    let dist = length(offset);

    // Simple spherical profile
    let normalized_dist = dist * 2.0;
    let sphere_h = sqrt(max(1.0 - normalized_dist * normalized_dist, 0.001));
    let fresnel = smoothstep(0.0, 1.0, normalized_dist);

    let refraction = (ior - 1.0) * strength;
    let rim_kick = pow(fresnel, 4.0) * strength * 2.0;
    let mag_factor = 1.0 + refraction * sphere_h - rim_kick;

    return center + offset / max(mag_factor, 0.1);
}

// Concave lens displacement - physically-based spherical depression
// Simulates a "divot" or "fisheye" depression with proper optical behavior:
// - Inverse spherical profile (thinnest at center, thickest at edges)
// - Edge hardening for the steep "wall" of the depression
// - Uses Chebyshev distance for rectangular UI elements (corners distort properly)
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Minification amount (0.0-0.5 typical)
// - ior: Index of refraction (affects edge distortion)
fn displacement_concave_lens(uv: vec2<f32>, strength: f32, ior: f32) -> vec2<f32> {
    let center = vec2<f32>(0.5);
    let offset = uv - center;

    // Use Chebyshev distance for rectangular elements (same as convex lens)
    let abs_offset = abs(offset);
    let dist = max(abs_offset.x, abs_offset.y);

    // 1. Inverse Spherical Profile
    // A concave lens is thinnest at center, thickest at edges.
    // The curve 1 - sqrt(1 - r²) gets steeper away from the center.
    let normalized_dist = dist * 2.0; // 0 at center, 1 at edge
    let curve = 1.0 - sqrt(max(1.0 - normalized_dist * normalized_dist, 0.001));

    // 2. Minification
    // Multiply the offset to shrink the content (zoom out).
    // The amount depends on depth of curve and IOR.
    // Stronger minification at center, expanding toward edges.
    let minification = 1.0 + strength * (ior - 1.0) * (1.0 + curve * 2.0);

    // 3. Edge Hardening
    // At the very edge, the "wall" of the divot creates a sharp discontinuity.
    // We fade slightly at the extreme boundary to avoid texture tearing.
    let edge_fade = smoothstep(1.0, 0.9, normalized_dist);

    // Blend between minified center and raw edge
    return center + offset * minification * edge_fade + offset * (1.0 - edge_fade);
}

// Ripple displacement - physically-based capillary waves with decay
// Creates expanding circular ripples with realistic amplitude falloff.
// Real ripples (capillary waves) lose energy as they expand, with amplitude ~1/r.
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

    // 1. Geometric Decay
    // Real capillary waves lose amplitude as they expand.
    // Amplitude decreases roughly as 1/r for circular wavefronts.
    // The 0.5 offset prevents infinite height at center.
    let decay = 1.0 / (dist * 5.0 + 0.5);

    // 2. Wave Function with decay
    // Animated concentric waves - sin creates the oscillation
    // Waves expand outward over time, naturally decaying
    let wave = sin(dist * wave_count - time * speed) * strength * decay;

    // 3. Edge Softening (prevent hard clipping at boundary)
    let edge_falloff = 1.0 - smoothstep(0.4, 0.5, dist);

    // Displace along the radial direction
    let direction = normalize(to_center);

    return uv + direction * wave * edge_falloff;
}

// Heat haze displacement - blue noise turbulence
// Creates chaotic, non-repeating distortion like real heat shimmer.
// Uses blue noise texture instead of trigonometric waves for natural turbulence.
//
// Parameters:
// - uv: UV coordinate relative to element (0-1 range)
// - strength: Distortion amount (0.0-0.2 typical)
// - scale: Noise scale (passed via ior parameter, higher = finer detail)
// - time: Animation time (from screen_offset)
fn displacement_heat_haze(uv: vec2<f32>, strength: f32, scale: f32, time: f32) -> vec2<f32> {
    // 1. Scrolling Noise Coordinates
    // Sample the 64x64 blue noise texture at two different scrolling positions.
    // Two samples moving in different directions create chaotic interference.
    let noise_uv_1 = uv * scale + vec2<f32>(0.0, time * 0.1); // Rising
    let noise_uv_2 = uv * scale * 1.5 + vec2<f32>(time * 0.05, time * 0.15); // Rising & drifting

    // 2. Sample Blue Noise
    // Blue noise produces perceptually smooth, non-repeating patterns.
    // Much more natural than sine-wave banding.
    let n1 = sample_blue_noise_uv(noise_uv_1);
    let n2 = sample_blue_noise_uv(noise_uv_2);

    // 3. Turbulent Displacement
    // Heat haze mostly distorts vertically (rising hot air) with some X jitter.
    let jitter = vec2<f32>(
        (n1 + n2) * 0.5,        // X: subtle horizontal wobble
        (n1 * 1.2 + n2) * 0.8   // Y: stronger vertical rising distortion
    );

    // 4. Edge Attenuation
    // Fade toward edges for clean boundaries
    let edge_x = smoothstep(0.0, 0.1, uv.x) * smoothstep(1.0, 0.9, uv.x);
    let edge_y = smoothstep(0.0, 0.1, uv.y) * smoothstep(1.0, 0.9, uv.y);

    return uv + jitter * strength * 0.1 * edge_x * edge_y;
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

    // Rotation amount decreases with distance from center, reaching zero
    // at the inscribed circle. The base is clamped: past that circle (the
    // rect's corners) it would go negative, and pow of a negative base is
    // NaN, which turned the corners into a clamped edge texel on Vulkan.
    let normalized_dist = dist * 2.0; // 0 at center, 1 at the inscribed circle
    let rotation_factor = pow(max(1.0 - normalized_dist, 0.0), max(falloff, 0.5));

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

// Apply displacement based on shape type (SDF-aware version)
// Uses SDF-based refraction for lens effects (works for ANY shape)
//
// Shape values:
// 0 = None (no displacement)
// 1 = ConvexLens (SDF-based refraction)
// 2 = ConcaveLens (SDF-based refraction, inverted)
// 3 = Ripple (animated water waves)
// 4 = HeatHaze (animated heat shimmer)
// 5 = Swirl (rotational vortex)
fn apply_displacement_sdf(
    uv: vec2<f32>,
    shape: u32,
    strength: f32,
    edge_strength: f32,
    ior: f32,
    time: f32,
    frag_pos_in: vec2<f32>,
    clip_pos: vec2<f32>,
    clip_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    geom_shape_type: u32
) -> vec2<f32> {
    // Shape 0 = None (no displacement)
    if shape == 0u {
        return uv;
    }

    let frag_pos = frag_pos_in;

    // Shape 6 = EdgeBand: parameters come from their own uniform, not strength.
    if shape == 6u {
        return displacement_edge_band_sdf(uv, uniforms.edge_band.x, uniforms.edge_band.y, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type);
    }

    if strength < 0.001 {
        return uv;
    }

    // Shape 1 = Convex Lens (SDF-based)
    if shape == 1u {
        return displacement_convex_lens_sdf(uv, strength, edge_strength, ior, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type);
    }

    // Shape 2 = Concave Lens (SDF-based, inverted)
    if shape == 2u {
        return displacement_concave_lens_sdf(uv, strength, edge_strength, ior, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type);
    }

    // Shape 3 = Ripple (animated) - edge_strength not applicable
    if shape == 3u {
        return displacement_ripple(uv, strength, ior, time);
    }

    // Shape 4 = Heat Haze (animated) - edge_strength not applicable
    if shape == 4u {
        return displacement_heat_haze(uv, strength, ior, time);
    }

    // Shape 5 = Swirl - edge_strength not applicable
    if shape == 5u {
        return displacement_swirl(uv, strength, ior, time);
    }

    // Unknown shape, return unchanged
    return uv;
}

// Legacy apply_displacement (without SDF access, for backwards compatibility)
// Legacy functions don't support separate edge_strength — uses strength for both
fn apply_displacement(uv: vec2<f32>, shape: u32, strength: f32, ior: f32, time: f32) -> vec2<f32> {
    if shape == 0u || strength < 0.001 { return uv; }
    if shape == 1u { return displacement_convex_lens(uv, strength, ior); }
    if shape == 2u { return displacement_concave_lens(uv, strength, ior); }
    if shape == 3u { return displacement_ripple(uv, strength, ior, time); }
    if shape == 4u { return displacement_heat_haze(uv, strength, ior, time); }
    if shape == 5u { return displacement_swirl(uv, strength, ior, time); }
    return uv;
}

// Signed distance to one unbounded rounded-corner region (copied from
// sdf.wgsl — see that file for the derivation). corner_sign is the corner's
// outward direction (top-left = (-1, -1)).
fn sd_rounded_corner(p: vec2<f32>, b: vec2<f32>, corner_sign: vec2<f32>, r: f32) -> f32 {
    let q = corner_sign * p - b + vec2<f32>(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

// Signed distance function for rounded rectangle
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
//
// Mirror of `sd_rounded_box` in sdf.wgsl — see that file for the full
// explanation of the over-half general path.
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let max_radius = max(max(r.x, r.y), max(r.z, r.w));
    if max_radius <= min(b.x, b.y) {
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

    // Over-half radii: intersection of the four rounded-corner regions.
    let d_tl = sd_rounded_corner(p, b, vec2<f32>(-1.0, -1.0), r.x);
    let d_tr = sd_rounded_corner(p, b, vec2<f32>(1.0, -1.0), r.y);
    let d_br = sd_rounded_corner(p, b, vec2<f32>(1.0, 1.0), r.z);
    let d_bl = sd_rounded_corner(p, b, vec2<f32>(-1.0, 1.0), r.w);
    return max(max(d_tl, d_tr), max(d_br, d_bl));
}

// Iñigo Quilez's cubic smooth-corner SDF (copied from sdf.wgsl).
// Curve c(t) = (t³ − 3t² + 2) / 3, t ∈ [0, 1], C² at both endpoints.
// Reference: https://iquilezles.org/articles/roundedboxes/
fn sdf_corner_cubic(uv: vec2<f32>) -> f32 {
    var ta: f32 = 0.0;
    var tb: f32 = 1.0;
    for (var i: i32 = 0; i < 12; i = i + 1) {
        let t = 0.5 * (ta + tb);
        let c = (t * t * (t - 3.0) + 2.0) / 3.0;
        let dc = t * (t - 2.0);
        let y = (uv.x - t) + (uv.y - c) * dc;
        if y > 0.0 { ta = t; } else { tb = t; }
    }
    let ca = (ta * ta * (ta - 3.0) + 2.0) / 3.0;
    let cb = (tb * tb * (tb - 3.0) + 2.0) / 3.0;
    let qa = vec2<f32>(ta, ca);
    let qb = vec2<f32>(tb, cb);
    let pa = uv - qa;
    let di = qb - qa;
    let denom = max(dot(di, di), 1e-20);
    let h = clamp(dot(pa, di) / denom, 0.0, 1.0);
    return length(pa - di * h) * sign(pa.y * di.x - pa.x * di.y);
}

// Signed distance function for rounded rectangle with corner smoothing (squircle).
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
// smoothing: 0.0 = circular arc, 0.6 = continuous squircle, 1.0 = max smoothness.
//
// Mirror of `sd_rounded_box_smooth` in sdf.wgsl. See that file for the full
// explanation of the Iquilez cubic + edge-extension approach.
fn sd_rounded_box_smooth(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>, smoothing: f32) -> f32 {
    if smoothing <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    var radii = r;
    if p.x > 0.0 {
        radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z);
    }
    if p.y > 0.0 {
        radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x);
    }
    let radius = radii.x;

    if radius <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    let edge_extension = 1.0 + smoothing * 0.88;
    let half_min = min(b.x, b.y);
    let R = min(radius * edge_extension, max(half_min, 1e-4));

    let q = abs(p) - b + vec2<f32>(R);

    if min(q.x, q.y) < 0.0 {
        return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - R;
    }

    let uv = vec2<f32>(abs(q.x - q.y), q.x + q.y - R) / R;
    let d_uv = sdf_corner_cubic(uv);
    return d_uv * R * 0.70710677;
}

// Signed distance function for an ellipse (copied from sdf.wgsl)
// p: point relative to ellipse center
// ab: half-axes [a, b] where a is horizontal, b is vertical
fn sd_ellipse(p: vec2<f32>, ab: vec2<f32>) -> f32 {
    if ab.x <= 0.0 || ab.y <= 0.0 {
        return length(p);
    }
    if ab.x == ab.y {
        return length(p) - ab.x;
    }
    let q = abs(p);
    let start = ab * (q - ab);
    var cs = normalize(select(vec2<f32>(1.0, 0.01), vec2<f32>(0.01, 1.0), start.x < start.y));
    for (var i = 0; i < 8; i = i + 1) {
        let u = ab * cs;
        let v = ab * vec2<f32>(-cs.y, cs.x);
        let along = dot(q - u, v);
        let reach = dot(q - u, u) + dot(v, v);
        let across = sqrt(max(reach * reach - along * along, 0.0));
        cs = vec2<f32>(cs.x * across - cs.y * along, cs.y * across + cs.x * along) / reach;
    }
    let distance = length(q - ab * cs);
    return select(-distance, distance, dot(q / ab, q / ab) > 1.0);
}

// ============================================================================
// Polygon SDF Functions (adapted from sdf.wgsl for material masking)
// ============================================================================

// General polygon SDF (based on Inigo Quilez winding-number method)
// Works for any convex or concave simple polygon
fn sd_polygon_general(p: vec2<f32>, v: array<vec2<f32>, 24>, n: i32) -> f32 {
    if n < 3 {
        return 1e10;
    }

    // Distance to closest edge
    var d = dot(p - v[0], p - v[0]);

    // Winding number sign
    var s = 1.0;

    var j = n - 1;
    for (var i = 0; i < n; i++) {
        // Edge from v[j] to v[i]
        let e = v[j] - v[i];
        let w = p - v[i];

        // Distance to edge segment
        let b = w - e * clamp(dot(w, e) / dot(e, e), 0.0, 1.0);
        d = min(d, dot(b, b));

        // Winding number contribution
        let c = vec3<bool>(
            (p.y >= v[i].y),
            (p.y < v[j].y),
            (e.x * w.y > e.y * w.x)
        );
        if all(c) || all(!c) {
            s = -s;
        }

        j = i;
    }

    return s * sqrt(d);
}

// Polygon SDF with per-vertex corner rounding.
// Each vertex with r[i] > 0 gets its sharp corner replaced by a circular arc.
// The arc center is at the intersection of the two adjacent edges inset by r[i],
// producing tangent-continuous transitions between straight edges and arcs.
fn sd_polygon_rounded(
    p: vec2<f32>,
    v: array<vec2<f32>, 24>,
    r: array<f32, 24>,
    n: i32
) -> f32 {
    var base_dist = sd_polygon_general(p, v, n);

    for (var i = 0; i < n; i++) {
        if r[i] <= 0.0 {
            continue;
        }

        let prev_idx = (i + n - 1) % n;
        let next_idx = (i + 1) % n;

        // Directions from vertex i toward its neighbors
        let dp = v[prev_idx] - v[i];
        let dn = v[next_idx] - v[i];
        let lp = length(dp);
        let ln = length(dn);
        if lp < 1e-6 || ln < 1e-6 {
            continue;
        }
        let dp_n = dp / lp;
        let dn_n = dn / ln;

        // Interior angle at this vertex
        let cos_theta = dot(dp_n, dn_n);
        let sin_half = sqrt(max((1.0 - cos_theta) * 0.5, 0.0));
        if sin_half < 1e-4 {
            continue;
        }
        let cos_half = sqrt(max((1.0 + cos_theta) * 0.5, 1e-12));

        // Clamp the radius so the tangent points stay on the vertex's share
        // of each adjacent edge: the edge split between its two endpoints
        // in proportion to their radii, so two equal corners take half each
        // and a sharp neighbour (a callout's pointer base) leaves the whole
        // edge to this one.
        let rp = max(r[prev_idx], 0.0);
        let rn = max(r[next_idx], 0.0);
        let share_p = select(lp * 0.5, lp * r[i] / (r[i] + rp), r[i] + rp > 0.0);
        let share_n = select(ln * 0.5, ln * r[i] / (r[i] + rn), r[i] + rn > 0.0);
        let max_tangent = min(share_p, share_n);
        let ri = min(r[i], max_tangent * sin_half / cos_half);

        // Arc center: vertex offset inward along the angle bisector
        let bis = dp_n + dn_n;
        let bis_len = length(bis);
        if bis_len < 1e-6 {
            continue;
        }
        let offset = ri / sin_half;
        let center = v[i] + (bis / bis_len) * offset;

        // Corner region test: p must be closer to the vertex than
        // the tangent point on both adjacent edges.
        let tangent_offset = ri * cos_half / sin_half;

        let w = p - v[i];
        let proj_prev = dot(w, dp_n);
        let proj_next = dot(w, dn_n);

        if proj_prev < tangent_offset && proj_next < tangent_offset {
            let arc_dist = length(p - center) - ri;
            base_dist = max(base_dist, arc_dist);
        }
    }

    return base_dist;
}

// Extract vertices from PolygonData, transforming from normalized (0-1) to element-local coords
fn get_polygon_vertices(polygon_id: u32, size: vec2<f32>, half_size: vec2<f32>) -> array<vec2<f32>, 24> {
    let poly = polygons[polygon_id];
    var v: array<vec2<f32>, 24>;

    v[0] = vec2<f32>(poly.verts_01.x, poly.verts_01.y) * size - half_size;
    v[1] = vec2<f32>(poly.verts_01.z, poly.verts_01.w) * size - half_size;
    v[2] = vec2<f32>(poly.verts_23.x, poly.verts_23.y) * size - half_size;
    v[3] = vec2<f32>(poly.verts_23.z, poly.verts_23.w) * size - half_size;
    v[4] = vec2<f32>(poly.verts_45.x, poly.verts_45.y) * size - half_size;
    v[5] = vec2<f32>(poly.verts_45.z, poly.verts_45.w) * size - half_size;
    v[6] = vec2<f32>(poly.verts_67.x, poly.verts_67.y) * size - half_size;
    v[7] = vec2<f32>(poly.verts_67.z, poly.verts_67.w) * size - half_size;
    v[8] = vec2<f32>(poly.verts_89.x, poly.verts_89.y) * size - half_size;
    v[9] = vec2<f32>(poly.verts_89.z, poly.verts_89.w) * size - half_size;
    v[10] = vec2<f32>(poly.verts_ab.x, poly.verts_ab.y) * size - half_size;
    v[11] = vec2<f32>(poly.verts_ab.z, poly.verts_ab.w) * size - half_size;
    v[12] = vec2<f32>(poly.verts_cd.x, poly.verts_cd.y) * size - half_size;
    v[13] = vec2<f32>(poly.verts_cd.z, poly.verts_cd.w) * size - half_size;
    v[14] = vec2<f32>(poly.verts_ef.x, poly.verts_ef.y) * size - half_size;
    v[15] = vec2<f32>(poly.verts_ef.z, poly.verts_ef.w) * size - half_size;
    v[16] = vec2<f32>(poly.verts_gh.x, poly.verts_gh.y) * size - half_size;
    v[17] = vec2<f32>(poly.verts_gh.z, poly.verts_gh.w) * size - half_size;
    v[18] = vec2<f32>(poly.verts_ij.x, poly.verts_ij.y) * size - half_size;
    v[19] = vec2<f32>(poly.verts_ij.z, poly.verts_ij.w) * size - half_size;
    v[20] = vec2<f32>(poly.verts_kl.x, poly.verts_kl.y) * size - half_size;
    v[21] = vec2<f32>(poly.verts_kl.z, poly.verts_kl.w) * size - half_size;
    v[22] = vec2<f32>(poly.verts_mn.x, poly.verts_mn.y) * size - half_size;
    v[23] = vec2<f32>(poly.verts_mn.z, poly.verts_mn.w) * size - half_size;

    return v;
}

// Extract per-vertex radii, scaled by element size
fn get_polygon_radii(polygon_id: u32, scale: f32) -> array<f32, 24> {
    let poly = polygons[polygon_id];
    var r: array<f32, 24>;

    r[0] = poly.radii_0.x * scale;
    r[1] = poly.radii_0.y * scale;
    r[2] = poly.radii_0.z * scale;
    r[3] = poly.radii_0.w * scale;
    r[4] = poly.radii_1.x * scale;
    r[5] = poly.radii_1.y * scale;
    r[6] = poly.radii_1.z * scale;
    r[7] = poly.radii_1.w * scale;
    r[8] = poly.radii_2.x * scale;
    r[9] = poly.radii_2.y * scale;
    r[10] = poly.radii_2.z * scale;
    r[11] = poly.radii_2.w * scale;
    r[12] = poly.radii_3.x * scale;
    r[13] = poly.radii_3.y * scale;
    r[14] = poly.radii_3.z * scale;
    r[15] = poly.radii_3.w * scale;
    r[16] = poly.radii_4.x * scale;
    r[17] = poly.radii_4.y * scale;
    r[18] = poly.radii_4.z * scale;
    r[19] = poly.radii_4.w * scale;
    r[20] = poly.radii_5.x * scale;
    r[21] = poly.radii_5.y * scale;
    r[22] = poly.radii_5.z * scale;
    r[23] = poly.radii_5.w * scale;

    return r;
}

// Compute SDF distance for a given shape type.
// Dispatches to the correct SDF based on shape_type:
//   0 = RoundedRect (sd_rounded_box_smooth)
//   1 = Ellipse (sd_ellipse)
//   2 = Polygon (sd_polygon_rounded via storage buffer)
//   3+ = RoundedRect fallback
fn sdf_for_shape(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>, smoothing: f32, shape_type: u32) -> f32 {
    if shape_type == 1u {
        return sd_ellipse(p, half_size);
    }
    if shape_type == 2u {
        let polygon_id = u32(uniforms.polygon_id);
        let vertex_count = u32(uniforms.vertex_count);
        let size = half_size * 2.0;
        let v = get_polygon_vertices(polygon_id, size, half_size);
        let scale = min(size.x, size.y);
        let r = get_polygon_radii(polygon_id, scale);
        return sd_polygon_rounded(p, v, r, i32(vertex_count));
    }
    return sd_rounded_box_smooth(p, half_size, radii, smoothing);
}

// Compute SDF gradient via central differences for a given shape type.
// Uses adaptive sample distance: large in the interior to smooth out the
// max(q.x, q.y) gradient kink along the diagonal, small near the edge
// where precision matters for refraction.
fn sdf_gradient_for_shape(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>, smoothing: f32, shape_type: u32) -> vec2<f32> {
    var eps = 1.0;
    if smoothing > 0.0 {
        // Adaptive eps: at the edge (SDF≈0) use 1px for precision.
        // Deep in the interior, use up to 16px to smooth the diagonal kink.
        let d = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
        eps = clamp(-d * 0.5, 1.0, 16.0);
    }
    let h = vec2<f32>(eps, 0.0);
    let gx = sdf_for_shape(p + h.xy, half_size, radii, smoothing, shape_type)
           - sdf_for_shape(p - h.xy, half_size, radii, smoothing, shape_type);
    let gy = sdf_for_shape(p + h.yx, half_size, radii, smoothing, shape_type)
           - sdf_for_shape(p - h.yx, half_size, radii, smoothing, shape_type);
    return vec2<f32>(gx, gy);
}

// Coverage of the clip shape at this fragment, filtered over `width` pixels.
//
// `p` is in device pixels (already counter-rotated into the shape's local
// space), so one pixel is one unit of distance: the prelude's cell offsets apply
// directly and no derivatives are involved, unlike the shape-space path in
// sdf.wgsl. Same estimator either way, so a rounded clip lands on the same edge
// as a border drawn around it.
//
// `width` is the footprint the coverage is measured over. At one pixel that is
// the true area the shape covers — the crispest correct edge. Wider is a
// deliberate feather: the same measurement over a bigger box, so a softened
// edge still follows the shape's curvature instead of ramping on the raw
// distance.
fn clip_coverage(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32,
    width: f32,
) -> f32 {
    let dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
    if !coverage_needs_grid(dist, width) {
        return coverage_single(dist, width);
    }

    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let d = sdf_for_shape(
            p + coverage_cell_offset(i) * width, half_size, radii, smoothing, shape_type
        );
        covered = covered + coverage_cell_area(d, width);
    }
    return covered / f32(COVERAGE_CELL_COUNT);
}

// Alpha of the clip mask at this fragment, over a `width`-pixel footprint.
//
// Every masked path in this shader comes through here. It used to exist twice —
// `sdf_mask_alpha` and a copy inside `apply_border_blend` that differed only in
// its final edge expression — and the copies had drifted: the feathered one
// tested `shape_type != 1u` where the other tests `!= 1u && != 2u`, so a polygon
// clip fell through to the corner-radius check and returned 1.0. Polygons keep
// their vertices in the polygon buffer and leave `corner_radii` zero, so the
// adaptive-vibrancy path masked nothing at all and the material filled its whole
// AABB.
fn clip_mask_alpha(frag_pos: vec2<f32>, width: f32) -> f32 {
    // Check if masking is enabled (clip_rect has non-zero size)
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return 1.0; // No masking
    }

    let shape_type = u32(uniforms.shape_type);
    let has_rotation = abs(uniforms.rotation) > 0.001;

    // Ellipse and polygon shapes always need SDF masking regardless of uniforms.corner_radii.
    // Ellipses define shape purely from half_size; polygons store per-vertex radii in the
    // polygon storage buffer — neither uses the corner_radii uniform field.
    // Rotated regions always need SDF masking (scissor rect is AABB, not rotated).
    if shape_type != 1u && shape_type != 2u && !has_rotation {
        let max_radius = max(max(uniforms.corner_radii.x, uniforms.corner_radii.y),
                             max(uniforms.corner_radii.z, uniforms.corner_radii.w));
        if max_radius <= 0.0 {
            return 1.0; // No rounded corners and no rotation, scissor rect handles clipping
        }
    }

    // Calculate position relative to clip rect center
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    var p = frag_pos - clip_center;

    // Counter-rotate into the quad's local space so the SDF mask
    // aligns with the rotated quad geometry.
    if has_rotation {
        let cos_r = cos(uniforms.rotation);
        let sin_r = sin(uniforms.rotation);
        p = vec2<f32>(
            p.x * cos_r + p.y * sin_r,
           -p.x * sin_r + p.y * cos_r,
        );
    }

    // Coverage of the clip shape (in un-rotated local space)
    return clip_coverage(
        p,
        clip_size * 0.5,
        uniforms.corner_radii,
        uniforms.corner_smoothing.x,
        shape_type,
        width,
    );
}

// The crisp clip mask: coverage over exactly one pixel.
fn sdf_mask_alpha(frag_pos: vec2<f32>) -> f32 {
    return clip_mask_alpha(frag_pos, 1.0);
}

// Signed distance from this fragment's centre to the clip shape's edge in
// device pixels, negative inside. Without a clip rect there is no edge, so
// every fragment is deep inside.
fn clip_sdf_distance(frag_pos: vec2<f32>) -> f32 {
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return -1e6;
    }
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    var p = frag_pos - clip_center;
    if abs(uniforms.rotation) > 0.001 {
        let cos_r = cos(uniforms.rotation);
        let sin_r = sin(uniforms.rotation);
        p = vec2<f32>(p.x * cos_r + p.y * sin_r, -p.x * sin_r + p.y * cos_r);
    }
    return sdf_for_shape(p, clip_size * 0.5, uniforms.corner_radii, uniforms.corner_smoothing.x, u32(uniforms.shape_type));
}

// Fraction of this pixel that lies within `width` device pixels of the
// edge, inside the shape: the pixel box [d - 0.5, d + 0.5] on the inward
// axis against the band [0, width]. A band of 1.6 px therefore covers the
// outermost pixel fully and the next one at 0.6, which is how a measured
// rim two device pixels deep reads.
fn rim_coverage(frag_pos: vec2<f32>, width: f32) -> f32 {
    let inward = -clip_sdf_distance(frag_pos);
    let covered = min(width, inward + 0.5) - max(0.0, inward - 0.5);
    return clamp(covered, 0.0, 1.0) * step(0.001, width);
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

// The clip mask with an adjustable edge softness.
// border_blend: 0.0 = soft (2.0px feather), 1.0 = hard (one pixel).
//
// The requested feather is floored at one pixel because that is already the
// hardest honest edge: below it the ramp is narrower than the sampling grid, so
// asking for 0.5px bought aliasing rather than sharpness. Nothing ships below
// the floor today — the presets run 1.05px to 2.0px — so this only bounds what
// the knob can be pushed to.
fn apply_border_blend(frag_pos: vec2<f32>, border_blend: f32) -> f32 {
    let feather = mix(2.0, 0.5, border_blend);
    return clip_mask_alpha(frag_pos, max(feather, 1.0));
}

// One run of the glass colour stage on a blurred sample: the fill mixed
// in, then vibrancy and brightness, all in the working space (`working` is
// encoded when the stage runs in gamma mode or the samples arrive
// encoded). `raw_blur` is the filled blur before vibrancy and brightness,
// in linear light, which effect strength mixes the processed result over.
struct ColourStage {
    processed: vec3<f32>,
    raw_blur: vec3<f32>,
}

fn glass_colour_stage(
    sample: vec3<f32>,
    fill_color: vec4<f32>,
    vibrancy: f32,
    brightness: f32,
    mix_encoded: bool,
    use_linear: bool,
) -> ColourStage {
    var color = sample;
    if fill_color.a > 0.001 {
        var fill = fill_color.rgb;
        if mix_encoded {
            fill = linear_to_srgb(fill);
        }
        color = mix(color, fill, fill_color.a);
    }
    let raw_blur = color;
    if abs(vibrancy - 1.0) > 0.001 {
        color = apply_vibrancy(color, vibrancy);
    }
    if abs(brightness) > 0.001 {
        color = apply_brightness(color, brightness);
    }
    var out: ColourStage;
    out.processed = color;
    out.raw_blur = raw_blur;
    if !use_linear {
        out.processed = srgb_to_linear(color);
        out.raw_blur = srgb_to_linear(raw_blur);
    }
    return out;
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

    // Apply UV displacement for refractive glass lens effect
    // We need to compute local coordinates within the backdrop region.
    // The clip_rect defines the region bounds in screen pixels.
    // in.position.xy is the current fragment position in screen pixels.
    let clip_pos = uniforms.clip_rect.xy;
    let clip_size = uniforms.clip_rect.zw;

    // Displacement works in un-rotated rect [0,1] space so magnification
    // and refraction have consistent scale regardless of rotation.
    // Afterwards we convert to AABB space for composite_uv_rect mapping.
    var local_uv = vec2<f32>(0.5, 0.5);
    if clip_size.x > 0.0 && clip_size.y > 0.0 {
        local_uv = (in.position.xy - clip_pos) / clip_size;
    }

    // Apply displacement in un-rotated rect space
    let time = uniforms.displacement.w;
    let displacement_edge_strength = uniforms.corner_smoothing.y;
    let geom_shape_type = u32(uniforms.shape_type);
    let displaced_local = apply_displacement_sdf(
        local_uv,
        displacement_shape,
        displacement_strength,
        displacement_edge_strength,
        displacement_ior,
        time,
        in.position.xy,
        clip_pos,
        clip_size,
        uniforms.corner_radii,
        uniforms.corner_smoothing.x,
        geom_shape_type
    );

    // Convert from un-rotated rect space to AABB space for composite_uv_rect.
    // composite_uv_rect was computed from the AABB, so the UV must match.
    // Both spaces share the same center (0.5), only the scale differs.
    var displaced_aabb = displaced_local;
    if abs(uniforms.rotation) > 0.001 {
        let hw = clip_size.x * 0.5;
        let hh = clip_size.y * 0.5;
        let cos_r = abs(cos(uniforms.rotation));
        let sin_r = abs(sin(uniforms.rotation));
        let aabb_hw = hw * cos_r + hh * sin_r;
        let aabb_hh = hw * sin_r + hh * cos_r;
        let scale_ratio = vec2<f32>(hw / aabb_hw, hh / aabb_hh);
        displaced_aabb = 0.5 + (displaced_local - 0.5) * scale_ratio;
    }

    // Map AABB-space [0,1] to blur texture UV via composite_uv_rect
    let composite_offset = uniforms.composite_uv_rect.xy;
    let composite_scale = uniforms.composite_uv_rect.zw;
    let displaced_uv = composite_offset + displaced_aabb * composite_scale;

    // Sample source texture with displaced UV
    var color = textureSample(source_texture, source_sampler, displaced_uv);

    // Flag 8: under gamma compositing the samples are already encoded, so
    // the colour stage runs on them as they are and the colours it mixes in
    // (fill, tint) have to be encoded to match. Otherwise gamma filter mode
    // encodes the linear samples first so fill, vibrancy and brightness form
    // one affine stage in encoded space, which is what a measured glass
    // material's colour transform is.
    let samples_encoded = (flags & 8u) != 0u;
    if !use_linear {
        color = vec4(linear_to_srgb(color.rgb), color.a);
    }
    let mix_encoded = !use_linear || samples_encoded;

    // The rim is the same stage with its own fill and brightness inside a
    // band at the edge; a pixel the band partly covers is the coverage-
    // weighted mean of the two results, as it would be if the band were
    // painted, so both are run and mixed rather than their parameters.
    let interior = glass_colour_stage(color.rgb, uniforms.glass_fill_color, vibrancy, brightness, mix_encoded, use_linear);
    let rim = glass_colour_stage(color.rgb, uniforms.rim_fill_color, vibrancy, uniforms.rim.y, mix_encoded, use_linear);
    let rim_t = rim_coverage(in.position.xy, uniforms.rim.x);
    color = vec4(mix(interior.processed, rim.processed, rim_t), color.a);
    let raw_blur_linear = mix(interior.raw_blur, rim.raw_blur, rim_t);

    // Apply noise for anti-banding (always in sRGB)
    if noise_intensity > 0.001 {
        color = vec4(apply_noise(color.rgb, in.screen_pos, noise_intensity, stable_noise, use_blue_noise), color.a);
    }

    // Effect strength mixes the processed blur over the raw blur — never over
    // the sharp scene, which alpha blending would let bleed through.
    var final_rgb = mix(raw_blur_linear, color.rgb, uniforms.effect.x);

    // The tint lies over the finished surface.
    if uniforms.tint.a > 0.001 {
        var tint = uniforms.tint.rgb;
        if samples_encoded {
            tint = linear_to_srgb(tint);
        }
        final_rgb = mix(final_rgb, tint, uniforms.tint.a);
    }

    return vec4<f32>(final_rgb, mask_alpha);
}

// Simple copy variant (no material processing, for performance)
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    // No processing to weight: the copy is the raw blur under the tint.
    let color = textureSample(source_texture, source_sampler, in.uv);
    var final_rgb = color.rgb;
    if uniforms.tint.a > 0.001 {
        final_rgb = mix(final_rgb, uniforms.tint.rgb, uniforms.tint.a);
    }
    return vec4<f32>(final_rgb, mask_alpha);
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
    let raw_blur = color.rgb;

    // Samples arrive linear (the textures are sRGB-format); gamma mode
    // encodes so the ops below run on encoded values.
    if !use_linear {
        color = vec4(linear_to_srgb(color.rgb), color.a);
    }

    if abs(brightness) > 0.001 {
        color = vec4(apply_brightness(color.rgb, brightness), color.a);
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

    // Return to linear for the sRGB render-target write
    if !use_linear {
        color = vec4(srgb_to_linear(color.rgb), color.a);
    }

    // Temporal blending with previous frame
    if temporal_blend > 0.001 {
        let previous = textureSample(previous_texture, previous_sampler, in.uv);
        color = vec4(mix(color.rgb, previous.rgb, temporal_blend), color.a);
    }

    // Effect strength and tint carry the same meaning as in fs_composite;
    // output alpha is coverage and stays untouched.
    color = vec4(mix(raw_blur, color.rgb, uniforms.effect.x), color.a);
    if uniforms.tint.a > 0.001 {
        color = vec4(mix(color.rgb, uniforms.tint.rgb, uniforms.tint.a), color.a);
    }

    // Apply noise for anti-banding
    if noise_intensity > 0.001 {
        color = vec4(apply_noise(color.rgb, in.screen_pos, noise_intensity, stable_noise, use_blue_noise), color.a);
    }

    // Apply border alpha
    color.a *= border_alpha;
    return color;
}
