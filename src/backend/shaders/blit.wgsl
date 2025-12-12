// Blit / Copy Shader
//
// Used for:
// - Copying textures between render targets
// - Final compositing of blurred background with scene
// - Downsampling/upsampling between different resolution targets

struct BlitUniforms {
    // Tint color multiplied with texture sample
    tint: vec4<f32>,
    // Source UV rect: (x, y, width, height) - for sampling a sub-region
    source_rect: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: BlitUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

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

    // UV coordinates with source rect transformation
    let base_uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    out.uv = uniforms.source_rect.xy + base_uv * uniforms.source_rect.zw;

    return out;
}

// Simple copy with tint
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    return textureSample(source_texture, source_sampler, in.uv) * uniforms.tint;
}

// Alpha blend composite: source over destination
// Used when compositing UI elements over blurred background
@fragment
fn fs_composite(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);
    return color * uniforms.tint;
}
