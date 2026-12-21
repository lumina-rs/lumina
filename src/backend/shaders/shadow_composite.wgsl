// Composites a single-channel R8Unorm blurred text shadow coverage target
// onto the destination render target once, with the run's shadow colour.

struct ShadowCompositeUniforms {
    // Destination rectangle [x, y, w, h] in destination render-target pixels.
    dst_rect: vec4<f32>,
    // Destination render-target viewport [width, height] in pixels.
    dst_viewport: vec2<f32>,
    // Source coverage region [w, h] in pixels inside the scratch texture,
    // normalized against the scratch texture's dimensions in vs_main.
    src_size: vec2<f32>,
    // Linear shadow colour [r, g, b, a].
    shadow_color: vec4<f32>,
    // 1 = raw (non-sRGB) target: gamma-encode output rgb; 0 = sRGB view.
    blend_space: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0)
var<uniform> shadow_uniforms: ShadowCompositeUniforms;

@group(1) @binding(0)
var shadow_coverage: texture_2d<f32>;

@group(1) @binding(1)
var shadow_sampler: sampler;

struct ShadowVertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

struct ShadowVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(vertex: ShadowVertexInput) -> ShadowVertexOutput {
    var out: ShadowVertexOutput;
    let pixel_pos = shadow_uniforms.dst_rect.xy + vertex.uv * shadow_uniforms.dst_rect.zw;
    let ndc = pixel_to_ndc(pixel_pos, shadow_uniforms.dst_viewport);
    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    let tex_dims = vec2<f32>(textureDimensions(shadow_coverage));
    out.uv = (vertex.uv * shadow_uniforms.src_size) / tex_dims;
    return out;
}

@fragment
fn fs_main(in: ShadowVertexOutput) -> @location(0) vec4<f32> {
    let cov = textureSampleLevel(shadow_coverage, shadow_sampler, in.uv, 0.0).r;
    let raw = shadow_uniforms.blend_space == 1u;
    let rgb = select(
        shadow_uniforms.shadow_color.rgb,
        srgb_encode(max(shadow_uniforms.shadow_color.rgb, vec3<f32>(0.0))),
        raw,
    );
    return vec4<f32>(rgb, shadow_uniforms.shadow_color.a * cov);
}
