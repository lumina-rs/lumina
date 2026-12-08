// Feedback Shader
//
// Used for render-to-texture feedback effects (MilkDrop-style):
// - Infinite tunnel/zoom effects
// - Motion blur and trails
// - Kaleidoscope rotations
// - Warp distortions (radial, swirl, wave)

// Warp mode constants
const WARP_NONE: u32 = 0u;
const WARP_RADIAL: u32 = 1u;
const WARP_SWIRL: u32 = 2u;
const WARP_WAVE: u32 = 3u;

struct FeedbackUniforms {
    // Alpha decay per frame (0.0 = no persistence, 1.0 = infinite)
    decay: f32,
    // Zoom factor (1.0 = no zoom, >1.0 = zoom in)
    zoom: f32,
    // Rotation in radians
    rotation: f32,
    // Warp mode (0 = none, 1 = radial, 2 = swirl, 3 = wave)
    warp_mode: u32,

    // Translation offset [x, y]
    translation: vec2<f32>,
    // Warp param 1 (strength for radial/swirl, amplitude for wave)
    warp_param1: f32,
    // Warp param 2 (frequency for wave, center.x for swirl)
    warp_param2: f32,

    // Warp param 3 (phase for wave, center.y for swirl)
    warp_param3: f32,
    // Whether to use additive blending (0 = normal, 1 = additive)
    additive: u32,
    // Width over height of the buffers
    aspect: f32,
    // Padding for 16-byte alignment
    _padding: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: FeedbackUniforms;

@group(1) @binding(0)
var feedback_texture: texture_2d<f32>;

@group(1) @binding(1)
var feedback_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Full-screen triangle
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;

    // Generate full-screen triangle vertices
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

    out.position = vec4<f32>(x, y, 0.0, 1.0);

    // Base UV coordinates (0,0 at top-left, 1,1 at bottom-right)
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);

    return out;
}

// Apply radial (barrel/pincushion) distortion in pixel proportions so circles
// stay circular on non-square viewports.
fn apply_radial_warp(uv: vec2<f32>, strength: f32) -> vec2<f32> {
    let centered = uv - vec2<f32>(0.5);
    let p = vec2<f32>(centered.x * uniforms.aspect, centered.y);
    let dist = length(p);

    // Radial distortion: r' = r * (1 + k * r^2)
    let factor = 1.0 + strength * dist * dist;
    return centered * factor + vec2<f32>(0.5);
}

// Apply swirl distortion in pixel proportions so swirls stay circular instead
// of shearing into ellipses on wide viewports.
fn apply_swirl_warp(uv: vec2<f32>, strength: f32, center: vec2<f32>) -> vec2<f32> {
    let centered = uv - center;
    let p = vec2<f32>(centered.x * uniforms.aspect, centered.y);
    let dist = length(p);

    // Rotation angle increases with distance from center
    let angle = strength * dist;
    let cos_a = cos(angle);
    let sin_a = sin(angle);

    // Rotate in isotropic pixel space, then map x back to UV
    let rotated = vec2<f32>(
        (p.x * cos_a - p.y * sin_a) / uniforms.aspect,
        p.x * sin_a + p.y * cos_a
    );

    return rotated + center;
}

// Apply wave distortion
fn apply_wave_warp(uv: vec2<f32>, amplitude: f32, frequency: f32, phase: f32) -> vec2<f32> {
    // Sine wave displacement
    let wave_x = sin(uv.y * frequency * 6.283185 + phase) * amplitude;
    let wave_y = sin(uv.x * frequency * 6.283185 + phase * 1.3) * amplitude;

    return uv + vec2<f32>(wave_x, wave_y);
}

// Apply all warp distortions based on mode
fn apply_warp(uv: vec2<f32>) -> vec2<f32> {
    switch uniforms.warp_mode {
        case WARP_RADIAL: {
            return apply_radial_warp(uv, uniforms.warp_param1);
        }
        case WARP_SWIRL: {
            let center = vec2<f32>(uniforms.warp_param2, uniforms.warp_param3);
            return apply_swirl_warp(uv, uniforms.warp_param1, center);
        }
        case WARP_WAVE: {
            return apply_wave_warp(uv, uniforms.warp_param1, uniforms.warp_param2, uniforms.warp_param3);
        }
        default: {
            return uv;
        }
    }
}

// Apply zoom, rotation, translation transforms
fn apply_transform(uv: vec2<f32>) -> vec2<f32> {
    // Center-relative for rotation and zoom
    var centered = uv - vec2<f32>(0.5);

    // Apply zoom (scale around center)
    centered = centered / uniforms.zoom;

    // Rotate in pixel proportions: x measured in heights, so a square on
    // a wide frame turns as a square rather than shearing.
    let cos_r = cos(uniforms.rotation);
    let sin_r = sin(uniforms.rotation);
    let p = vec2<f32>(centered.x * uniforms.aspect, centered.y);
    let rotated = vec2<f32>(
        (p.x * cos_r - p.y * sin_r) / uniforms.aspect,
        p.x * sin_r + p.y * cos_r
    );

    // Apply translation and recenter
    return rotated + vec2<f32>(0.5) - uniforms.translation;
}

// Main feedback fragment shader
@fragment
fn fs_feedback(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply transforms: first geometric, then warp
    var uv = apply_transform(in.uv);
    uv = apply_warp(uv);

    // Clamp to valid UV range to avoid edge artifacts
    let clamped_uv = clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999));

    // Check if UV is out of bounds (for edge fade)
    let is_oob = any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0));

    // Sample the feedback texture
    var color = textureSample(feedback_texture, feedback_sampler, clamped_uv);

    // Decay fades coverage, so the frame fades toward the colour the
    // target was cleared to: 0 keeps nothing, 1 keeps everything.
    color.a *= uniforms.decay;

    // Fade to transparent at edges
    if is_oob {
        color = vec4<f32>(0.0);
    }

    return color;
}

// Additive blend variant - accumulates brightness
@fragment
fn fs_feedback_additive(in: VertexOutput) -> @location(0) vec4<f32> {
    // Same transforms as normal mode
    var uv = apply_transform(in.uv);
    uv = apply_warp(uv);

    let clamped_uv = clamp(uv, vec2<f32>(0.001), vec2<f32>(0.999));
    let is_oob = any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0));

    var color = textureSample(feedback_texture, feedback_sampler, clamped_uv);

    // For additive, decay RGB but keep alpha at 1 for full contribution
    color = vec4<f32>(color.rgb * uniforms.decay, 1.0);

    if is_oob {
        color = vec4<f32>(0.0);
    }

    return color;
}
