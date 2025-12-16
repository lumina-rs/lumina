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
}

@group(0) @binding(0)
var<uniform> uniforms: MaterialUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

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

// Apply noise for anti-banding
fn apply_noise(color: vec3<f32>, screen_pos: vec2<f32>, intensity: f32, stable: bool) -> vec3<f32> {
    // Scale screen position for noise frequency
    var noise_pos = screen_pos * 1000.0;

    // Add offset if not using stable noise (for per-frame animation)
    if !stable {
        noise_pos += uniforms.screen_offset * 100.0;
    }

    let noise = triangular_noise(noise_pos);
    return color + vec3<f32>(noise * intensity);
}

// Main material composite fragment shader
@fragment
fn fs_material(in: VertexOutput) -> @location(0) vec4<f32> {
    // Unpack material parameters
    let vibrancy = uniforms.material.x;
    let brightness = uniforms.material.y;
    let noise_intensity = uniforms.material.z;
    let flags = u32(uniforms.material.w);
    let use_linear = (flags & 1u) != 0u;
    let stable_noise = (flags & 2u) != 0u;

    // Sample source texture
    var color = textureSample(source_texture, source_sampler, in.uv);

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
        color = vec4(apply_noise(color.rgb, in.screen_pos, noise_intensity, stable_noise), color.a);
    }

    // Clamp to valid range
    return clamp(color, vec4<f32>(0.0), vec4<f32>(1.0));
}

// Simple copy variant (no material processing, for performance)
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(source_texture, source_sampler, in.uv) * uniforms.tint;
}
