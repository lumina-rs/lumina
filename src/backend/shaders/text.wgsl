// Text rendering shader for glyph atlas.
//
// Renders textured quads from a grayscale glyph atlas.
// Uses subpixel anti-aliasing via alpha blending.

// Uniforms for viewport transformation
struct Uniforms {
    viewport_size: vec2<f32>,
    _padding: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

// Glyph atlas texture (grayscale)
@group(1) @binding(0)
var glyph_atlas: texture_2d<f32>;

@group(1) @binding(1)
var glyph_sampler: sampler;

// Vertex inputs
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Instance inputs
struct InstanceInput {
    @location(2) inst_position: vec2<f32>,
    @location(3) inst_size: vec2<f32>,
    @location(4) inst_uv: vec4<f32>,       // u0, v0, u1, v1
    @location(5) inst_color: vec4<f32>,
}

// Vertex outputs
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    // Calculate pixel position
    let pixel_pos = instance.inst_position + vertex.position * instance.inst_size;

    // Convert to NDC (normalized device coordinates)
    // Flip Y axis (GPU has Y pointing down in framebuffer)
    let ndc = vec2<f32>(
        (pixel_pos.x / uniforms.viewport_size.x) * 2.0 - 1.0,
        1.0 - (pixel_pos.y / uniforms.viewport_size.y) * 2.0
    );

    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);

    // Interpolate UV coordinates within the glyph's atlas region
    out.uv = mix(
        instance.inst_uv.xy,  // u0, v0
        instance.inst_uv.zw,  // u1, v1
        vertex.uv
    );

    out.color = instance.inst_color;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample the glyph alpha from the atlas (R channel)
    let glyph_alpha = textureSample(glyph_atlas, glyph_sampler, in.uv).r;

    // Multiply glyph alpha with text color
    return vec4<f32>(in.color.rgb, in.color.a * glyph_alpha);
}
