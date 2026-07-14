// Gradient utilities for Lumina
// Includes Oklab color space conversion and multi-stop gradient sampling.
//
// This file is designed to be included in sdf.wgsl via copy/paste or preprocessor.
// All functions are prefixed to avoid naming conflicts.

// ============================================================================
// Constants
// ============================================================================

// Gradient type constants (matches Rust GradientType enum)
const GRADIENT_LINEAR: u32 = 0u;
const GRADIENT_RADIAL: u32 = 1u;
const GRADIENT_CONIC: u32 = 2u;

// Tile mode constants (matches Rust GradientTile enum)
const TILE_CLAMP: u32 = 0u;
const TILE_REPEAT: u32 = 1u;
const TILE_MIRROR: u32 = 2u;

// Color space constants (matches Rust ColorSpace enum — append-only, never reorder)
const COLORSPACE_LINEAR_SRGB: u32 = 0u;
const COLORSPACE_OKLAB: u32 = 1u;
const COLORSPACE_SRGB: u32 = 2u;

// Pi constant
const PI: f32 = 3.14159265359;
const TAU: f32 = 6.28318530718;

// ============================================================================
// Gradient Definition Structure
// ============================================================================

// Matches Rust GradientDefinition exactly (256 bytes)
struct GradientDefinition {
    // Stop colors: 8 * vec4 = 128 bytes
    stop_colors: array<vec4<f32>, 8>,
    // Stop positions: packed as 2 * vec4 = 32 bytes
    stop_positions: array<vec4<f32>, 2>,
    // Stop easing: packed as 2 * vec4 = 32 bytes
    stop_easing: array<vec4<f32>, 2>,
    // Config: [type, tile_mode, color_space, stop_count] = 16 bytes
    config: vec4<f32>,
    // Type params = 16 bytes
    params0: vec4<f32>,
    // Extended params = 16 bytes
    params1: vec4<f32>,
    // Padding = 16 bytes
    _padding: vec4<f32>,
}

// ============================================================================
// Oklab Color Space Conversion
// ============================================================================
// Reference: https://bottosson.github.io/posts/oklab/
//
// Oklab is a perceptually uniform color space that produces more natural
// gradients than RGB, especially for complementary colors.

fn linear_srgb_to_oklab(c: vec3<f32>) -> vec3<f32> {
    // Convert linear sRGB to LMS (cone response)
    let l = 0.4122214708 * c.r + 0.5363325363 * c.g + 0.0514459929 * c.b;
    let m = 0.2119034982 * c.r + 0.6806995451 * c.g + 0.1073969566 * c.b;
    let s = 0.0883024619 * c.r + 0.2817188376 * c.g + 0.6299787005 * c.b;

    // Apply cube root (approximate perceptual response)
    let l_ = pow(max(l, 0.0), 1.0 / 3.0);
    let m_ = pow(max(m, 0.0), 1.0 / 3.0);
    let s_ = pow(max(s, 0.0), 1.0 / 3.0);

    // Convert to Oklab L, a, b
    return vec3<f32>(
        0.2104542553 * l_ + 0.7936177850 * m_ - 0.0040720468 * s_,
        1.9779984951 * l_ - 2.4285922050 * m_ + 0.4505937099 * s_,
        0.0259040371 * l_ + 0.7827717662 * m_ - 0.8086757660 * s_
    );
}

fn oklab_to_linear_srgb(c: vec3<f32>) -> vec3<f32> {
    // Convert Oklab to LMS'
    let l_ = c.x + 0.3963377774 * c.y + 0.2158037573 * c.z;
    let m_ = c.x - 0.1055613458 * c.y - 0.0638541728 * c.z;
    let s_ = c.x - 0.0894841775 * c.y - 1.2914855480 * c.z;

    // Cube to get LMS
    let l = l_ * l_ * l_;
    let m = m_ * m_ * m_;
    let s = s_ * s_ * s_;

    // Convert LMS to linear sRGB
    return vec3<f32>(
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s
    );
}

// ============================================================================
// sRGB Transfer Functions (IEC 61966-2-1)
// ============================================================================
// Used by COLORSPACE_SRGB to interpolate on gamma-encoded values the way
// browsers interpolate CSS gradients without an explicit color space.

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.04045);
    let linear_low = c / 12.92;
    let linear_high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(linear_high, linear_low, c <= cutoff);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.0031308);
    let srgb_low = c * 12.92;
    let srgb_high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(srgb_high, srgb_low, c <= cutoff);
}

// ============================================================================
// Gradient T Calculation
// ============================================================================

// Compute t for linear gradient based on angle
fn gradient_compute_linear_t(local_uv: vec2<f32>, angle: f32) -> f32 {
    // angle=0 is left-to-right, angle=PI/2 is top-to-bottom
    let direction = vec2<f32>(cos(angle), sin(angle));
    // Map local_uv from [-0.5, 0.5] to [0, 1] range
    let normalized_uv = local_uv + vec2<f32>(0.5);
    return dot(normalized_uv, direction);
}

// Compute t for radial gradient from center
fn gradient_compute_radial_t(local_uv: vec2<f32>, center: vec2<f32>, radius: vec2<f32>) -> f32 {
    // Map local_uv from [-0.5, 0.5] to [0, 1] range
    let normalized_uv = local_uv + vec2<f32>(0.5);
    // Compute distance from center, normalized by radius
    let delta = (normalized_uv - center) / max(radius, vec2<f32>(0.001));
    return length(delta);
}

// Compute t for conic gradient around center
fn gradient_compute_conic_t(local_uv: vec2<f32>, center: vec2<f32>, start_angle: f32) -> f32 {
    // Map local_uv from [-0.5, 0.5] to [0, 1] range
    let normalized_uv = local_uv + vec2<f32>(0.5);
    let delta = normalized_uv - center;

    // Compute angle from center (atan2 returns -PI to PI)
    var angle = atan2(delta.y, delta.x) - start_angle;

    // Normalize to [0, 1] range
    angle = angle / TAU;

    // Handle negative angles (wrap around)
    if angle < 0.0 {
        angle = angle + 1.0;
    }

    return angle;
}

// Apply tile mode to t value
fn gradient_apply_tile_mode(t: f32, mode: u32) -> f32 {
    if mode == TILE_CLAMP {
        return clamp(t, 0.0, 1.0);
    } else if mode == TILE_REPEAT {
        return fract(t);
    } else { // TILE_MIRROR
        // t=0->1 goes forward, t=1->2 goes backward, etc.
        let t2 = t * 2.0;
        let cycle = floor(t2);
        let frac = fract(t2);
        // Odd cycles go backward
        if (u32(cycle) & 1u) == 1u {
            return 1.0 - frac;
        }
        return frac;
    }
}

// ============================================================================
// Multi-Stop Gradient Sampling
// ============================================================================

// Get stop position from packed array
fn gradient_get_stop_position(grad: GradientDefinition, index: u32) -> f32 {
    let vec_idx = index / 4u;
    let comp_idx = index % 4u;
    return grad.stop_positions[vec_idx][comp_idx];
}

// Get stop easing from packed array
fn gradient_get_stop_easing(grad: GradientDefinition, index: u32) -> f32 {
    let vec_idx = index / 4u;
    let comp_idx = index % 4u;
    return grad.stop_easing[vec_idx][comp_idx];
}

// Sample gradient at t value with all options
fn gradient_sample(grad: GradientDefinition, raw_t: f32) -> vec4<f32> {
    let gradient_type = u32(grad.config.x);
    let tile_mode = u32(grad.config.y);
    let color_space = u32(grad.config.z);
    let stop_count = u32(grad.config.w);

    // Handle edge case: no stops
    if stop_count == 0u {
        return vec4<f32>(0.0);
    }

    // Handle edge case: single stop
    if stop_count == 1u {
        return grad.stop_colors[0];
    }

    // Apply tile mode
    let t = gradient_apply_tile_mode(raw_t, tile_mode);

    // Find the two stops to interpolate between
    var lower_idx = 0u;
    var upper_idx = 1u;

    // Linear search through stops (8 stops max, so this is fast)
    for (var i = 0u; i < stop_count - 1u; i = i + 1u) {
        let pos = gradient_get_stop_position(grad, i);
        if t >= pos {
            lower_idx = i;
            upper_idx = min(i + 1u, stop_count - 1u);
        }
    }

    // Get stop data
    let lower_pos = gradient_get_stop_position(grad, lower_idx);
    let upper_pos = gradient_get_stop_position(grad, upper_idx);
    let lower_color = grad.stop_colors[lower_idx];
    let upper_color = grad.stop_colors[upper_idx];
    let easing = gradient_get_stop_easing(grad, upper_idx);

    // Calculate local t between these two stops
    var local_t = 0.0;
    let range = upper_pos - lower_pos;
    if range > 0.0001 {
        local_t = clamp((t - lower_pos) / range, 0.0, 1.0);
    }

    // Apply easing (power function)
    // easing < 1: ease-in (slow start)
    // easing = 1: linear
    // easing > 1: ease-out (slow end)
    local_t = pow(local_t, easing);

    // Interpolate color based on color space.
    // Alpha always mixes linearly — it is coverage, never gamma-encoded.
    var result: vec4<f32>;

    if color_space == COLORSPACE_OKLAB {
        // Interpolate in Oklab space for perceptual uniformity
        let lower_lab = linear_srgb_to_oklab(lower_color.rgb);
        let upper_lab = linear_srgb_to_oklab(upper_color.rgb);
        let mixed_lab = mix(lower_lab, upper_lab, local_t);
        let rgb = oklab_to_linear_srgb(mixed_lab);
        let alpha = mix(lower_color.a, upper_color.a, local_t);
        // Clamp RGB to valid range (Oklab can produce out-of-gamut colors)
        result = vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), alpha);
    } else if color_space == COLORSPACE_SRGB {
        // Interpolate on gamma-encoded values (browser-default CSS gradients):
        // a browser's linear-gradient(black, white) midpoint is encoded 128,
        // which linear-light mixing would render as encoded ~188.
        let lower_enc = linear_to_srgb(max(lower_color.rgb, vec3<f32>(0.0)));
        let upper_enc = linear_to_srgb(max(upper_color.rgb, vec3<f32>(0.0)));
        let mixed_enc = mix(lower_enc, upper_enc, local_t);
        let alpha = mix(lower_color.a, upper_color.a, local_t);
        result = vec4<f32>(srgb_to_linear(mixed_enc), alpha);
    } else {
        // Linear-light sRGB interpolation (default)
        result = mix(lower_color, upper_color, local_t);
    }

    return result;
}

// ============================================================================
// Main Gradient Evaluation Function
// ============================================================================

// Evaluate gradient at a point
// - grad: The gradient definition
// - local_pos: Fragment position relative to quad center (in physical pixels)
// - size: Quad size (in physical pixels)
// - scale: Display scale factor (logical px -> physical px); pass the frame's
//   scale so logical-px lengths (a linear gradient's period/phase) hold their
//   size on HiDPI displays. This file stays uniform-free, so the caller
//   threads it in rather than reading a frame uniform here.
fn gradient_evaluate(grad: GradientDefinition, local_pos: vec2<f32>, size: vec2<f32>, scale: f32) -> vec4<f32> {
    let gradient_type = u32(grad.config.x);
    let stop_count = u32(grad.config.w);

    // Early out for empty gradients
    if stop_count == 0u {
        return vec4<f32>(0.0);
    }

    // Normalize position to [-0.5, 0.5] range
    let local_uv = local_pos / size;

    // Calculate t based on gradient type
    var t: f32;

    if gradient_type == GRADIENT_LINEAR {
        let angle = grad.params0.x;
        let period_px = grad.params0.y;
        if period_px > 0.0 {
            // Pixel-period tiling: the stops span `period_px` logical px
            // along the axis instead of the box's projection, so the
            // pattern keeps its size on any box. local_pos/size are in
            // physical px, so logical lengths scale by `scale`.
            let dir = vec2<f32>(cos(angle), sin(angle));
            let corner_pos = local_pos + size * 0.5;
            let t_px = dot(corner_pos, dir);
            let phase_px = grad.params0.z;
            t = (t_px - phase_px * scale) / (period_px * scale);
        } else {
            t = gradient_compute_linear_t(local_uv, angle);
        }
    } else if gradient_type == GRADIENT_RADIAL {
        let center = grad.params0.xy;
        let radius = grad.params0.zw;
        t = gradient_compute_radial_t(local_uv, center, radius);
    } else { // GRADIENT_CONIC
        let center = grad.params0.xy;
        let start_angle = grad.params0.z;
        t = gradient_compute_conic_t(local_uv, center, start_angle);
    }

    return gradient_sample(grad, t);
}
