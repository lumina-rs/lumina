// Kawase Blur Shader
//
// Implements iterative box filtering for fast, high-quality blur.
// ~7× faster than Gaussian blur with near-identical visual results.
//
// The Kawase blur uses a 5-tap diagonal pattern that, when iterated
// with increasing offsets, produces a smooth Gaussian-like blur.
//
// Reference: GDC 2003 - Kawase, "Frame Buffer Postprocessing Effects in
// DOUBLE-S.T.E.A.L (Wreckless)"

struct KawaseUniforms {
    // Inverse of texture size for texel offsets
    texel_size: vec2<f32>,
    // Iteration offset: 0.5, 1.5, 2.5, 3.5 for iterations 1-4
    offset: f32,
    // Padding for alignment
    _padding: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: KawaseUniforms;

@group(1) @binding(0)
var input_texture: texture_2d<f32>;

@group(1) @binding(1)
var input_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Full-screen triangle vertices
// Using a single triangle that covers the screen is more efficient than a quad
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let tri = fullscreen_triangle_pos_uv(vertex_index);
    out.position = vec4<f32>(tri.xy, 0.0, 1.0);
    out.uv = tri.zw;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let offset = uniforms.offset * uniforms.texel_size;

    // 5-tap pattern: center + 4 diagonal corners
    // This pattern, when iterated, produces a smooth Gaussian-like blur
    var color = textureSample(input_texture, input_sampler, in.uv);
    color += textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x, -offset.y));
    color += textureSample(input_texture, input_sampler, in.uv + vec2( offset.x, -offset.y));
    color += textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x,  offset.y));
    color += textureSample(input_texture, input_sampler, in.uv + vec2( offset.x,  offset.y));

    return color / 5.0;
}

// Gamma-space variant: averages gamma-encoded values, the way browsers run
// backdrop blurs — darker at bright-dark boundaries than linear light.
//
// The working textures are sRGB-*format*, so `textureSample` already yields
// linear values and the plain `fs_main` above IS the linear-light blur.
// This variant therefore encodes each tap back to sRGB, averages, and
// decodes the result (the render target's sRGB view re-encodes on write).
// Alpha stays linear — it is coverage, never gamma-encoded.
@fragment
fn fs_main_gamma(in: VertexOutput) -> @location(0) vec4<f32> {
    let offset = uniforms.offset * uniforms.texel_size;

    var color = encode_premultiplied(textureSample(input_texture, input_sampler, in.uv));
    color += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x, -offset.y)));
    color += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2( offset.x, -offset.y)));
    color += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x,  offset.y)));
    color += encode_premultiplied(textureSample(input_texture, input_sampler, in.uv + vec2( offset.x,  offset.y)));

    return decode_premultiplied(color / 5.0);
}
