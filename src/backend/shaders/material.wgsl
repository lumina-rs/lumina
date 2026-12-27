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
    // y = composite opacity (0..1), scaling output alpha alongside the SDF mask.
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
    // Display scale factor (physical pixels per logical pixel).
    scale_factor: f32,
    // Padding for alignment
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

struct MaterialPlane3D {
    // Columns of inverse centered homography H^-1 (mapping screen pixel -> centered local plane).
    // inv_col2.w > 0.5 activates 3D unprojection; 0.0 selects the standard 2D path.
    inv_col0: vec4<f32>,
    inv_col1: vec4<f32>,
    inv_col2: vec4<f32>,
    // Target-space physical AABB [x, y, width, height] matching composite_uv_rect's [0, 1] domain.
    aabb_rect: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: MaterialUniforms;

@group(0) @binding(1)
var<uniform> plane_3d: MaterialPlane3D;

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

// Polygon record & flat vertex buffers for polygon/polyline SDF masking (bind group 2)
// PolygonRecord lives in common.wgsl; shares the auxiliary bind group with blue noise.
@group(2) @binding(2)
var<storage, read> polygons: array<PolygonRecord>;

@group(2) @binding(3)
var<storage, read> polygon_vertices: array<vec4<f32>>;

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
    let tri = fullscreen_triangle_pos_uv(vertex_index);
    out.position = vec4<f32>(tri.xy, 0.0, 1.0);
    out.uv = uniforms.source_rect.xy + tri.zw * uniforms.source_rect.zw;
    out.screen_pos = out.position.xy * 0.5 + 0.5;
    return out;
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
    shape_type: u32,
    sdf_dist: f32,
) -> vec2<f32> {
    if sdf_dist >= 0.0 {
        return uv;
    }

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
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type, sdf_dist);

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
    shape_type: u32,
    sdf_dist: f32,
) -> vec2<f32> {
    if sdf_dist >= 0.0 || width <= 0.0 || pull <= 0.0 {
        return uv;
    }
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
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type, sdf_dist);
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
    shape_type: u32,
    sdf_dist: f32,
) -> vec2<f32> {
    if sdf_dist >= 0.0 {
        return uv;
    }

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
    var gradient = sdf_gradient_for_shape(p, half_size, radii, smoothing, shape_type, sdf_dist);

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
    geom_shape_type: u32,
    sdf_dist: f32,
) -> vec2<f32> {
    // Shape 0 = None (no displacement)
    if shape == 0u {
        return uv;
    }

    let frag_pos = frag_pos_in;

    // Shape 6 = EdgeBand: parameters come from their own uniform, not strength.
    if shape == 6u {
        return displacement_edge_band_sdf(uv, uniforms.edge_band.x, uniforms.edge_band.y, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type, sdf_dist);
    }

    if strength < 0.001 {
        return uv;
    }

    // Shape 1 = Convex Lens (SDF-based)
    if shape == 1u {
        return displacement_convex_lens_sdf(uv, strength, edge_strength, ior, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type, sdf_dist);
    }

    // Shape 2 = Concave Lens (SDF-based, inverted)
    if shape == 2u {
        return displacement_concave_lens_sdf(uv, strength, edge_strength, ior, frag_pos, clip_pos, clip_size, radii, smoothing, geom_shape_type, sdf_dist);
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

fn sd_polygon_general_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if n < 3u {
        return 1e10;
    }

    let v0 = polygon_vertices[first].xy * size - half_size;
    var d = dot(p - v0, p - v0);
    var s = 1.0;

    var vj = polygon_vertices[first + n - 1u].xy * size - half_size;
    for (var i = 0u; i < n; i++) {
        let vi = polygon_vertices[first + i].xy * size - half_size;
        let e = vj - vi;
        let w = p - vi;

        let ee = dot(e, e);
        let t = select(0.0, clamp(dot(w, e) / ee, 0.0, 1.0), ee > 1e-12);
        let b = w - e * t;
        d = min(d, dot(b, b));

        let c = vec3<bool>(
            (p.y >= vi.y),
            (p.y < vj.y),
            (e.x * w.y > e.y * w.x)
        );
        if all(c) || all(!c) {
            s = -s;
        }

        vj = vi;
    }

    return s * sqrt(d);
}

fn sd_polygon_rounded_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    has_radii: bool,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    var base_dist = sd_polygon_general_buf(p, first, n, size, half_size);
    if !has_radii || n < 3u {
        return base_dist;
    }

    let scale = min(size.x, size.y);
    for (var i = 0u; i < n; i++) {
        let curr = polygon_vertices[first + i];
        let r_curr = curr.z * scale;
        if r_curr <= 0.0 {
            continue;
        }
        let prev_idx = select(i - 1u, n - 1u, i == 0u);
        let next_idx = select(i + 1u, 0u, i + 1u == n);
        let prev = polygon_vertices[first + prev_idx];
        let next = polygon_vertices[first + next_idx];
        let arc_dist = polygon_corner_arc_dist(
            p,
            prev.xy * size - half_size,
            curr.xy * size - half_size,
            next.xy * size - half_size,
            prev.z * scale,
            r_curr,
            next.z * scale,
        );
        base_dist = max(base_dist, arc_dist);
    }

    return base_dist;
}

fn sd_polyline_buf(
    p: vec2<f32>,
    first: u32,
    n: u32,
    half_width: f32,
    join: u32,
    miter_limit: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if n < 2u || half_width <= 0.0 {
        return 1e10;
    }

    var d = 1e10;
    var has_prev = false;
    var prev_t = vec2<f32>(1.0, 0.0);
    var prev_len = 0.0;
    var a = polygon_vertices[first].xy * size - half_size;

    for (var i = 0u; i + 1u < n; i++) {
        let b = polygon_vertices[first + i + 1u].xy * size - half_size;
        let ab = b - a;
        let len = length(ab);
        if len >= 1e-6 {
            let t = ab / len;
            d = min(d, sd_polyline_segment(p, a, b, half_width));
            if has_prev {
                d = min(d, sd_polyline_join(p, a, prev_t, prev_len, t, len, half_width, join, miter_limit));
            }
            prev_t = t;
            prev_len = len;
            has_prev = true;
        }
        a = b;
    }

    return d;
}

// Filled vector path SDF reading lowered line/quadratic segments from `polygon_vertices`.
fn sd_vector_path_fill_buf(
    p: vec2<f32>,
    first: u32,
    seg_count: u32,
    even_odd: bool,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if seg_count == 0u {
        return 1e10;
    }

    var best_d2 = 1e20;
    var winding = 0;

    for (var i = 0u; i < seg_count; i++) {
        let base = first + i * 2u;
        let v0 = polygon_vertices[base];
        let v1 = polygon_vertices[base + 1u];
        let a = v0.xy * size - half_size;
        let b = v0.zw * size - half_size;
        let c = v1.xy * size - half_size;
        let seg_flags = u32(v1.z);

        winding = winding + quad_bezier_winding(p, a, b, c);

        let is_quad = (seg_flags & SEG_FLAG_QUAD) != 0u;
        let min_pt = select(min(a, c), min(min(a, b), c), is_quad);
        let max_pt = select(max(a, c), max(max(a, b), c), is_quad);

        if dist_sq_aabb(p, min_pt, max_pt) < best_d2 {
            let d2 = select(
                sd_segment_dist_t(p, a, c).x,
                sd_quad_bezier_dist_t(p, a, b, c).x,
                is_quad,
            );
            best_d2 = min(best_d2, d2);
        }
    }

    let inside = select(winding != 0, (winding & 1) != 0, even_odd);
    let dist = sqrt(best_d2);
    return select(dist, -dist, inside);
}

// Stroked vector path SDF reading lowered line/quadratic segments from `polygon_vertices`.
fn sd_vector_path_stroke_buf(
    p: vec2<f32>,
    first: u32,
    seg_count: u32,
    half_width: f32,
    cap: u32,
    join: u32,
    miter_limit: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    if seg_count == 0u || half_width <= 0.0 {
        return 1e10;
    }

    let is_dashed = dash > 0.0 && gap > 0.0;
    var d = 1e10;
    var cum_len = 0.0;
    var prev_t_end = vec2<f32>(1.0, 0.0);
    var prev_len = 0.0;
    var first_t_start = vec2<f32>(1.0, 0.0);
    var first_len = 0.0;

    for (var i = 0u; i < seg_count; i++) {
        let base = first + i * 2u;
        let v0 = polygon_vertices[base];
        let v1 = polygon_vertices[base + 1u];
        let a = v0.xy * size - half_size;
        let b = v0.zw * size - half_size;
        let c = v1.xy * size - half_size;
        let seg_flags = u32(v1.z);

        let is_quad = (seg_flags & SEG_FLAG_QUAD) != 0u;
        let is_start = (seg_flags & SEG_FLAG_CONTOUR_START) != 0u;
        let is_end = (seg_flags & SEG_FLAG_CONTOUR_END) != 0u;
        let is_closed = (seg_flags & SEG_FLAG_CONTOUR_CLOSED) != 0u;

        if is_start {
            cum_len = 0.0;
        }

        let tangents = path_segment_tangents(a, b, c, is_quad);
        let t_start = tangents.xy;
        let t_end = tangents.zw;
        var seg_len = length(c - a);
        if is_quad {
            if is_dashed {
                seg_len = quad_bezier_arc_length(a, b, c, 1.0);
            } else {
                seg_len = length(b - a) + length(c - b);
            }
        }

        if is_start {
            first_t_start = t_start;
            first_len = seg_len;
        }

        let min_pt = select(min(a, c), min(min(a, b), c), is_quad);
        let max_pt = select(max(a, c), max(max(a, b), c), is_quad);
        let bound_margin = max(d, 0.0) + half_width * max(miter_limit, 1.0);
        if dist_sq_aabb(p, min_pt, max_pt) <= bound_margin * bound_margin {
            if is_dashed {
                let dt = select(
                    sd_segment_dist_t(p, a, c),
                    sd_quad_bezier_dist_t(p, a, b, c),
                    is_quad,
                );
                let r = sqrt(dt.x);
                let s_local = select(dt.y * seg_len, quad_bezier_arc_length(a, b, c, dt.y), is_quad);
                d = min(d, sd_dash_stroke(r, cum_len + s_local, half_width, dash, gap, offset, cap));
            } else {
                let flat_start = (is_start && !is_closed && cap != 0u)
                    || (!is_start && join != 1u)
                    || (is_start && is_closed && join != 1u);
                let flat_end = (is_end && !is_closed && cap != 0u)
                    || (!is_end && join != 1u)
                    || (is_end && is_closed && join != 1u);

                var d_seg = 1e10;
                if is_quad {
                    let dt = sd_quad_bezier_dist_t(p, a, b, c);
                    d_seg = sqrt(dt.x) - half_width;
                    if flat_start {
                        d_seg = apply_quad_flat_end(p, a, -t_start, half_width, d_seg, dt.y <= 1e-5, dt.y < 0.5);
                    }
                    if flat_end {
                        d_seg = apply_quad_flat_end(p, c, t_end, half_width, d_seg, dt.y >= 1.0 - 1e-5, dt.y > 0.5);
                    }
                } else {
                    d_seg = sd_line_capped(p, a, c, half_width, flat_start, flat_end);
                }
                d = min(d, d_seg);

                if cap == 1u && is_start && !is_closed {
                    d = min(d, sd_polyline_segment(p, a - t_start * half_width, a, half_width));
                }
                if cap == 1u && is_end && !is_closed {
                    d = min(d, sd_polyline_segment(p, c, c + t_end * half_width, half_width));
                }

                if !is_start && join != 1u {
                    d = min(d, sd_polyline_join(p, a, prev_t_end, prev_len, t_start, seg_len, half_width, join, miter_limit));
                }
                if is_end && is_closed && join != 1u {
                    d = min(d, sd_polyline_join(p, c, t_end, seg_len, first_t_start, first_len, half_width, join, miter_limit));
                }
            }
        }

        if is_dashed {
            cum_len = cum_len + seg_len;
        }
        prev_t_end = t_end;
        prev_len = seg_len;
    }

    return d;
}

fn sd_vector_path_buf(
    p: vec2<f32>,
    rec: PolygonRecord,
    scale: f32,
    size: vec2<f32>,
    half_size: vec2<f32>,
) -> f32 {
    let is_stroke = (rec.flags & 1u) != 0u;
    if !is_stroke {
        let even_odd = (rec.flags & 2u) != 0u;
        return sd_vector_path_fill_buf(p, rec.first_vertex, rec.vertex_count, even_odd, size, half_size);
    }
    let cap = (rec.flags >> 1u) & 3u;
    let join = (rec.flags >> 3u) & 3u;
    let half_width = rec.params0.x * scale * 0.5;
    let miter_limit = rec.params0.y;
    let dash = rec.params0.z * scale;
    let gap = rec.params0.w * scale;
    let offset = rec.scalar * scale;
    return sd_vector_path_stroke_buf(
        p,
        rec.first_vertex,
        rec.vertex_count,
        half_width,
        cap,
        join,
        miter_limit,
        dash,
        gap,
        offset,
        size,
        half_size,
    );
}

// Compute SDF distance for a given shape type.
// Dispatches to the correct SDF based on shape_type:
//   0 = RoundedRect (sd_rounded_box_smooth)
//   1 = Ellipse (sd_ellipse)
//   2 = Polygon (sd_polygon_rounded_buf via storage buffer)
//   5 = Polyline (sd_polyline_buf via storage buffer)
//   6 = Vector Path (sd_vector_path_buf via storage buffer)
//   other = RoundedRect fallback
fn sdf_for_shape(p: vec2<f32>, half_size: vec2<f32>, radii: vec4<f32>, smoothing: f32, shape_type: u32) -> f32 {
    if shape_type == 1u {
        return sd_ellipse(p, half_size);
    }
    if shape_type == 2u {
        let polygon_id = u32(uniforms.polygon_id);
        let rec = polygons[polygon_id];
        let size = half_size * 2.0;
        return sd_polygon_rounded_buf(
            p,
            rec.first_vertex,
            rec.vertex_count,
            (rec.flags & 1u) != 0u,
            size,
            half_size,
        );
    }
    if shape_type == 5u {
        let polygon_id = u32(uniforms.polygon_id);
        let rec = polygons[polygon_id];
        let size = half_size * 2.0;
        let scale = select(1.0, uniforms.scale_factor, uniforms.scale_factor > 0.0);
        let half_width = rec.params0.x * scale * 0.5;
        let d = sd_polyline_buf(
            p,
            rec.first_vertex,
            rec.vertex_count,
            half_width,
            rec.flags,
            rec.params0.y,
            size,
            half_size,
        );
        return max(d, sd_rounded_box(p, half_size, vec4<f32>(0.0)));
    }
    if shape_type == 6u {
        let polygon_id = u32(uniforms.polygon_id);
        let rec = polygons[polygon_id];
        let size = half_size * 2.0;
        let scale = select(1.0, uniforms.scale_factor, uniforms.scale_factor > 0.0);
        let d = sd_vector_path_buf(p, rec, scale, size, half_size);
        return max(d, sd_rounded_box(p, half_size, vec4<f32>(0.0)));
    }
    return sd_rounded_box_smooth(p, half_size, radii, smoothing);
}

// Compute SDF gradient via central differences for a given shape type.
// Uses adaptive sample distance: large in the interior to smooth out the
// max(q.x, q.y) gradient kink along the diagonal, small near the edge
// where precision matters for refraction.
fn sdf_gradient_for_shape(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32,
    center_dist: f32,
) -> vec2<f32> {
    var eps = 1.0;
    if smoothing > 0.0 {
        // Adaptive eps: at the edge (SDF≈0) use 1px for precision.
        // Deep in the interior, use up to 16px to smooth the diagonal kink.
        eps = clamp(-center_dist * 0.5, 1.0, 16.0);
    }
    let h = vec2<f32>(eps, 0.0);
    let gx = sdf_for_shape(p + h.xy, half_size, radii, smoothing, shape_type)
           - sdf_for_shape(p - h.xy, half_size, radii, smoothing, shape_type);
    let gy = sdf_for_shape(p + h.yx, half_size, radii, smoothing, shape_type)
           - sdf_for_shape(p - h.yx, half_size, radii, smoothing, shape_type);
    return vec2<f32>(gx, gy);
}

struct ClipMask {
    alpha: f32,
    dist: f32,
}

// Coverage and signed centre distance of the clip shape at this fragment,
// filtered over `width` pixels. Returning `dist` alongside `alpha` lets
// displacement and rim stages reuse the centre SDF without re-walking high-
// vertex polygon/polyline buffers.
fn clip_coverage_with_dist(
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32,
    width: f32,
) -> ClipMask {
    let dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);
    if !coverage_needs_grid(dist, width) {
        return ClipMask(coverage_single(dist, width), dist);
    }

    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let d = sdf_for_shape(
            p + coverage_cell_offset(i) * width, half_size, radii, smoothing, shape_type
        );
        covered = covered + coverage_cell_area(d, width);
    }
    return ClipMask(covered / f32(COVERAGE_CELL_COUNT), dist);
}

// Unprojects a target-space fragment pixel position through `plane_3d`'s
// inverse homography into centered local plane coordinates (xy) and
// homogeneous denominator (z = 1/w; <= 0 means behind the camera plane).
fn unproject_plane_3d_h(frag_pos: vec2<f32>) -> vec3<f32> {
    return plane_3d.inv_col0.xyz * frag_pos.x
         + plane_3d.inv_col1.xyz * frag_pos.y
         + plane_3d.inv_col2.xyz;
}

fn clip_mask_3d(
    frag_pos: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    smoothing: f32,
    shape_type: u32,
    width: f32,
) -> ClipMask {
    let h = unproject_plane_3d_h(frag_pos);
    if h.z <= 1e-6 {
        return ClipMask(0.0, 1e6);
    }
    let inv_z = 1.0 / h.z;
    let p = h.xy * inv_z;
    let dist = sdf_for_shape(p, half_size, radii, smoothing, shape_type);

    // Exact analytical screen-to-local Jacobian (quotient rule on h.xy / h.z).
    let jx = (plane_3d.inv_col0.xy - p * plane_3d.inv_col0.z) * inv_z;
    let jy = (plane_3d.inv_col1.xy - p * plane_3d.inv_col1.z) * inv_z;
    let max_step = max(max(length(jx), length(jy)), 1e-4) * width;

    // Fast path away from the boundary: coverage is flat 0 or 1.
    if abs(dist) > 2.5 * max_step {
        return ClipMask(select(0.0, 1.0, dist < 0.0), dist);
    }

    // Directional SDF change per screen pixel along screen X and Y axes.
    let d_sx = sdf_for_shape(p + 0.5 * jx, half_size, radii, smoothing, shape_type)
             - sdf_for_shape(p - 0.5 * jx, half_size, radii, smoothing, shape_type);
    let d_sy = sdf_for_shape(p + 0.5 * jy, half_size, radii, smoothing, shape_type)
             - sdf_for_shape(p - 0.5 * jy, half_size, radii, smoothing, shape_type);
    let px_step = max(length(vec2<f32>(d_sx, d_sy)), 1e-4) * width;

    if !coverage_needs_grid(dist, px_step) {
        return ClipMask(coverage_single(dist, px_step), dist);
    }

    var covered = 0.0;
    for (var i = 0; i < COVERAGE_CELL_COUNT; i = i + 1) {
        let cell_off = coverage_cell_offset(i) * width;
        let hc = unproject_plane_3d_h(frag_pos + cell_off);
        if hc.z > 1e-6 {
            let pc = hc.xy / hc.z;
            let dc = sdf_for_shape(pc, half_size, radii, smoothing, shape_type);
            covered = covered + coverage_cell_area(dc, px_step);
        }
    }
    return ClipMask(covered / f32(COVERAGE_CELL_COUNT), dist);
}

fn clip_mask(frag_pos: vec2<f32>, width: f32) -> ClipMask {
    // Check if masking is enabled (clip_rect has non-zero size)
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return ClipMask(1.0, -1e6); // No masking
    }

    let shape_type = u32(uniforms.shape_type);

    if plane_3d.inv_col2.w > 0.5 {
        return clip_mask_3d(
            frag_pos,
            clip_size * 0.5,
            uniforms.corner_radii,
            uniforms.corner_smoothing.x,
            shape_type,
            width,
        );
    }

    let has_rotation = abs(uniforms.rotation) > 0.001;

    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    var p = frag_pos - clip_center;

    if has_rotation {
        let cos_r = cos(uniforms.rotation);
        let sin_r = sin(uniforms.rotation);
        p = vec2<f32>(
            p.x * cos_r + p.y * sin_r,
           -p.x * sin_r + p.y * cos_r,
        );
    }

    return clip_coverage_with_dist(
        p,
        clip_size * 0.5,
        uniforms.corner_radii,
        uniforms.corner_smoothing.x,
        shape_type,
        width,
    );
}

fn clip_mask_alpha(frag_pos: vec2<f32>, width: f32) -> f32 {
    return clip_mask(frag_pos, width).alpha;
}

// The crisp clip mask: coverage over exactly one pixel.
fn sdf_mask_alpha(frag_pos: vec2<f32>) -> f32 {
    return clip_mask(frag_pos, 1.0).alpha;
}

fn rim_coverage_from_dist(dist: f32, width: f32) -> f32 {
    let inward = -dist;
    let covered = min(width, inward + 0.5) - max(0.0, inward - 0.5);
    return clamp(covered, 0.0, 1.0) * step(0.001, width);
}

// ============================================================================
// Adaptive Vibrancy Functions
// ============================================================================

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
    // Apply SDF mask for rounded corners and keep the centre signed distance
    // so displacement and rim stages don't re-evaluate the shape SDF.
    let mask = clip_mask(in.position.xy, 1.0);
    let mask_alpha = mask.alpha;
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
    let time = uniforms.displacement.w;
    let displacement_edge_strength = uniforms.corner_smoothing.y;
    let geom_shape_type = u32(uniforms.shape_type);

    let is_3d = plane_3d.inv_col2.w > 0.5;
    // Displacement works in un-rotated rect [0,1] space so magnification
    // and refraction have consistent scale regardless of rotation or 3D tilt.
    var local_uv = vec2<f32>(0.5, 0.5);
    var disp_frag_pos = in.position.xy;
    if is_3d {
        if clip_size.x > 0.0 && clip_size.y > 0.0 {
            let h = unproject_plane_3d_h(in.position.xy);
            let local_p = h.xy / max(h.z, 1e-6);
            local_uv = local_p / clip_size + vec2<f32>(0.5, 0.5);
            disp_frag_pos = clip_pos + clip_size * 0.5 + local_p;
        }
    } else if clip_size.x > 0.0 && clip_size.y > 0.0 {
        local_uv = (in.position.xy - clip_pos) / clip_size;
    }

    // Apply displacement in un-rotated rect space
    let displaced_local = apply_displacement_sdf(
        local_uv,
        displacement_shape,
        displacement_strength,
        displacement_edge_strength,
        displacement_ior,
        time,
        disp_frag_pos,
        clip_pos,
        clip_size,
        uniforms.corner_radii,
        uniforms.corner_smoothing.x,
        geom_shape_type,
        mask.dist
    );

    // Convert from un-rotated rect space to AABB space for composite_uv_rect.
    var displaced_aabb = displaced_local;
    if is_3d {
        // 3D-projected backdrop region: sample blur texture directly in
        // target-space AABB [0, 1] coordinates plus any local displacement delta.
        let aabb_pos = plane_3d.aabb_rect.xy;
        let aabb_size = max(plane_3d.aabb_rect.zw, vec2<f32>(1e-5));
        let base_aabb = (in.position.xy - aabb_pos) / aabb_size;
        let delta_local = (displaced_local - local_uv) * clip_size;
        displaced_aabb = base_aabb + delta_local / aabb_size;
    } else if abs(uniforms.rotation) > 0.001 {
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
    var raw_blur_linear = interior.raw_blur;
    if uniforms.rim.x > 0.0 {
        let rim_t = rim_coverage_from_dist(mask.dist, uniforms.rim.x);
        if rim_t > 0.0 {
            let rim = glass_colour_stage(color.rgb, uniforms.rim_fill_color, vibrancy, uniforms.rim.y, mix_encoded, use_linear);
            color = vec4(mix(interior.processed, rim.processed, rim_t), color.a);
            raw_blur_linear = mix(interior.raw_blur, rim.raw_blur, rim_t);
        } else {
            color = vec4(interior.processed, color.a);
        }
    } else {
        color = vec4(interior.processed, color.a);
    }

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

    return vec4<f32>(final_rgb, mask_alpha * uniforms.effect.y);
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
    return vec4<f32>(final_rgb, mask_alpha * uniforms.effect.y);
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

    // Apply border alpha and region opacity
    color.a *= border_alpha * uniforms.effect.y;
    return color;
}
