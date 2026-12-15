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
    let tri = fullscreen_triangle_pos_uv(vertex_index);
    out.position = vec4<f32>(tri.xy, 0.0, 1.0);
    out.uv = tri.zw;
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

// Gamma-space variants: average gamma-encoded values, the way browsers run
// backdrop blurs — darker at bright-dark boundaries than linear light.
//
// The working textures are sRGB-*format*, so `textureSample` already yields
// linear values and the plain variants above ARE the linear-light blur.
// These variants encode each tap back to sRGB, average, and decode the
// result (the render target's sRGB view re-encodes on write). Alpha stays
// linear — it is coverage, never gamma-encoded.

@fragment
fn fs_downsample_gamma(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    var sum = encode_premultiplied(textureSample(input_texture, input_sampler, in.uv)) * 4.0;
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x, -halfpixel.y)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x,  halfpixel.y)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2( halfpixel.x,  halfpixel.y)));

    return decode_premultiplied(sum / 8.0);
}

@fragment
fn fs_upsample_gamma(in: VertexOutput) -> @location(0) vec4<f32> {
    let halfpixel = uniforms.texel_size * uniforms.offset;

    // Same tent kernel as fs_upsample: axial taps weight 1, diagonal taps
    // weight 3 (1 + 2), total 16 — only the averaging space differs.
    var sum = encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x * 2.0, 0.0)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(0.0, halfpixel.y * 2.0)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x * 2.0, 0.0)));
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(0.0, -halfpixel.y * 2.0)));

    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, halfpixel.y))) * 3.0;
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, halfpixel.y))) * 3.0;
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(halfpixel.x, -halfpixel.y))) * 3.0;
    sum += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-halfpixel.x, -halfpixel.y))) * 3.0;

    return decode_premultiplied(sum / 16.0);
}
