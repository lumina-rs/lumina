// DualFilter Blur Shader
//
// Implements a pyramid blur using iterative downsample/upsample passes.
// ~14× faster than Gaussian blur for large radii with good quality.
//
// The algorithm works in two phases:
// 1. Downsample: Progressively halve resolution with 5-tap blur
// 2. Upsample: Progressively double resolution with 9-tap blur
//
// Each level adds approximately 2σ of blur, so 3 levels ≈ 6σ.
//
// Reference: SIGGRAPH 2015 - ARM "Bandwidth-efficient rendering"

struct DualFilterUniforms {
    // Inverse of texture size for texel offsets
    texel_size: vec2<f32>,
    // Blur offset multiplier (controls blur strength per pass)
    offset: f32,
    // Padding for alignment
    _padding: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: DualFilterUniforms;

@group(1) @binding(0)
var input_texture: texture_2d<f32>;

@group(1) @binding(1)
var input_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Full-screen triangle vertices
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;

    // Generate full-screen triangle vertices
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);

    return out;
}

// Downsample pass: 5-tap filter
// Samples center + 4 diagonal corners, produces half-resolution output
@fragment
fn fs_downsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    // 5-tap pattern: center + 4 corners
    // Weight distribution: center = 4, corners = 1 each (total = 8)
    var sum = textureSample(input_texture, input_sampler, in.uv) * 4.0;
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x, -halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x,  halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x,  halfpixel.y));

    return sum / 8.0;
}

// Upsample pass: 9-tap filter (tent filter)
// Samples 8 neighbors + center, produces double-resolution output
@fragment
fn fs_upsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    // 9-tap tent filter pattern
    // Corner samples (weight 1)
    var sum = textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x * 2.0, 0.0));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(0.0, halfpixel.y * 2.0));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x * 2.0, 0.0));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, -halfpixel.y));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(0.0, -halfpixel.y * 2.0));
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y));

    // Center samples (weight 2 each, sampled twice effectively)
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, halfpixel.y)) * 2.0;
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, halfpixel.y)) * 2.0;
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, -halfpixel.y)) * 2.0;
    sum += textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y)) * 2.0;

    return sum / 16.0;
}

// Linear color space variant - downsample
@fragment
fn fs_downsample_linear(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    var sum = srgb_to_linear(textureSample(input_texture, input_sampler, in.uv).rgb) * 4.0;
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x, -halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x,  halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x,  halfpixel.y)).rgb);

    return vec4(linear_to_srgb(sum / 8.0), 1.0);
}

// Linear color space variant - upsample
@fragment
fn fs_upsample_linear(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    var sum = srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x * 2.0, 0.0)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(0.0, halfpixel.y * 2.0)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x * 2.0, 0.0)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, -halfpixel.y)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(0.0, -halfpixel.y * 2.0)).rgb);
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y)).rgb);

    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, halfpixel.y)).rgb) * 2.0;
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, halfpixel.y)).rgb) * 2.0;
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, -halfpixel.y)).rgb) * 2.0;
    sum += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y)).rgb) * 2.0;

    return vec4(linear_to_srgb(sum / 16.0), 1.0);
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
