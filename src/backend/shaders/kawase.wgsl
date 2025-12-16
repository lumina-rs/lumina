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

    // Generate full-screen triangle vertices
    // Vertex 0: (-1, -1), Vertex 1: (3, -1), Vertex 2: (-1, 3)
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

    out.position = vec4<f32>(x, y, 0.0, 1.0);
    // UV coordinates: (0,1) to (1,0) for proper texture sampling
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);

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

// Variant with linear color space conversion for high-quality blur
// Prevents dark halos around bright objects
@fragment
fn fs_main_linear(in: VertexOutput) -> @location(0) vec4<f32> {
    let offset = uniforms.offset * uniforms.texel_size;

    // Sample in sRGB, convert to linear, blur, convert back
    var color = srgb_to_linear(textureSample(input_texture, input_sampler, in.uv).rgb);
    color += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x, -offset.y)).rgb);
    color += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2( offset.x, -offset.y)).rgb);
    color += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2(-offset.x,  offset.y)).rgb);
    color += srgb_to_linear(textureSample(input_texture, input_sampler, in.uv + vec2( offset.x,  offset.y)).rgb);

    let blurred = color / 5.0;
    return vec4(linear_to_srgb(blurred), 1.0);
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
