// Wide-Gamut SDR Resolve Shader
//
// Full-screen post-process that maps linear extended sRGB from the Rgba16Float
// compositor intermediate into a wide-gamut SDR swapchain without requiring
// the `hdr` feature or HDR tone mapping.
//
// Encodings:
//   0 = DisplayP3Linear  — linear Display P3 clamped to [0, 1] (hardware *Srgb view encodes)
//   1 = DisplayP3Encoded — sRGB-encoded Display P3 clamped to [0, 1] (for Rgb10a2Unorm / non-sRGB)
//   2 = ScRgbDisplayP3   — linear extended sRGB clamped to the SDR Display P3 cube (DX12 scRGB)
//   3 = SrgbLinear       — linear sRGB clamped to [0, 1] (sRGB fallback on resumed surfaces)

struct GamutResolveUniforms {
    encoding: u32,
    // Surface alpha mode: 0 = opaque (direct), 1 = premultiplied, 2 = postmultiplied (straight).
    alpha_mode: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0)
var source: texture_2d<f32>;

@group(0) @binding(1)
var source_sampler: sampler;

@group(0) @binding(2)
var<uniform> uniforms: GamutResolveUniforms;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let tri = fullscreen_triangle_pos_uv(vertex_index);
    out.position = vec4<f32>(tri.xy, 0.0, 1.0);
    out.uv = tri.zw;
    return out;
}

@fragment
fn fs_resolve(in: VertexOutput) -> @location(0) vec4<f32> {
    let scene = textureSample(source, source_sampler, in.uv);

    let a = clamp(scene.a, 0.0, 1.0);
    var rgb = scene.rgb;
    if uniforms.alpha_mode != 0u {
        rgb = select(vec3<f32>(0.0), scene.rgb / max(a, 1e-4), a > 1e-4);
    }

    var encoded: vec3<f32>;
    if uniforms.encoding == 1u {
        let p3 = clamp(linear_srgb_to_display_p3(rgb), vec3<f32>(0.0), vec3<f32>(1.0));
        encoded = linear_to_srgb(p3);
    } else if uniforms.encoding == 2u {
        let p3 = clamp(linear_srgb_to_display_p3(rgb), vec3<f32>(0.0), vec3<f32>(1.0));
        encoded = display_p3_to_linear_srgb(p3);
    } else if uniforms.encoding == 3u {
        encoded = clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    } else {
        encoded = clamp(linear_srgb_to_display_p3(rgb), vec3<f32>(0.0), vec3<f32>(1.0));
    }

    if uniforms.alpha_mode == 1u {
        encoded = encoded * a;
    }

    let out_alpha = select(scene.a, a, uniforms.alpha_mode != 0u);
    return vec4<f32>(encoded, out_alpha);
}
