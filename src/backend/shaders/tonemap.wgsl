// Tone Mapping Shader
//
// Full-screen post-process that maps linear HDR [0,inf) to display output.
// Runs between the Rgba16Float compositor intermediate and the swapchain.
// The result is written linear for sRGB (the view encodes) and scRGB (the
// display takes linear floats) surfaces, and PQ-encoded in BT.2020 for an
// HDR10 surface, whose signal is absolute luminance.
// Bloom (bloom.wgsl's mip 0) is added to the scene first, scaled by
// `bloom_intensity`, so both are exposed and tone-mapped together.
//
// Operators:
//   0 = ACES Filmic — cinematic highlight rolloff, industry standard
//   1 = Reinhard (extended) — softer, preserves more highlight detail
//   2 = Passthrough — no tone mapping (for HDR displays)

struct TonemapUniforms {
    // Exposure value adjustment in EV stops. 0.0 = no change.
    exposure: f32,
    // Tone mapping tone_op: 0 = ACES, 1 = Reinhard, 2 = Passthrough
    tone_op: u32,
    // Display peak luminance in nits (SDR: 80.0, HDR: 400-1000+)
    max_nits: f32,
    // Display encoding:
    //   0 = linear BT.709 out (sRGB view / scRGB)
    //   1 = BT.2100 PQ (HDR10)
    //   2 = linear Display P3 clamped to [0, 1] (for *Srgb views)
    //   3 = sRGB-encoded Display P3 clamped to [0, 1] (for non-sRGB views like Rgb10a2Unorm)
    display_encoding: u32,
    // Strength of the bloom texture added to the scene; 0 when no bloom is bound.
    bloom_intensity: f32,
    // Luminance a value of 1.0 shows at, in nits.
    sdr_white_nits: f32,
    // Surface alpha mode: 0 = opaque (direct), 1 = premultiplied, 2 = postmultiplied (straight).
    alpha_mode: u32,
    _pad1: u32,
}

@group(0) @binding(0)
var source: texture_2d<f32>;

@group(0) @binding(1)
var source_sampler: sampler;

@group(0) @binding(2)
var<uniform> uniforms: TonemapUniforms;

// Bloom at half the scene's resolution (or a 1x1 black texture when bloom is
// off); bilinear upsampling here is the chain's last, cheapest step.
@group(0) @binding(3)
var bloom: texture_2d<f32>;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Fullscreen triangle: 3 vertices cover entire screen
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let tri = fullscreen_triangle_pos_uv(vertex_index);
    out.position = vec4<f32>(tri.xy, 0.0, 1.0);
    out.uv = tri.zw;
    return out;
}

// ACES Filmic tone mapping (Narkowicz 2015 approximation).
// Maps [0,inf) -> [0,1) with cinematic highlight rolloff.
fn aces_filmic(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51;
    let b = 0.03;
    let c = 2.43;
    let d = 0.59;
    let e = 0.14;
    return saturate((x * (a * x + b)) / (x * (c * x + d) + e));
}

// Reinhard extended tone mapping.
// max_white controls the luminance level that maps to pure white.
fn reinhard_extended(x: vec3<f32>, max_white: f32) -> vec3<f32> {
    let numerator = x * (1.0 + x / (max_white * max_white));
    return numerator / (1.0 + x);
}

// Linear BT.709 to linear BT.2020 (both D65, so white maps to white).
fn bt709_to_bt2020(c: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        vec3<f32>(0.627404, 0.069097, 0.016391),
        vec3<f32>(0.329283, 0.919540, 0.088013),
        vec3<f32>(0.043313, 0.011362, 0.895595),
    );
    return m * c;
}

// SMPTE ST 2084 perceptual quantizer: absolute nits to a [0, 1] code, with
// 10 000 nits at 1.0. Mirrors `math::hdr_transfer::pq_encode`.
fn pq_encode(nits: vec3<f32>) -> vec3<f32> {
    let m1 = 2610.0 / 16384.0;
    let m2 = 2523.0 / 4096.0 * 128.0;
    let c1 = 3424.0 / 4096.0;
    let c2 = 2413.0 / 4096.0 * 32.0;
    let c3 = 2392.0 / 4096.0 * 32.0;
    let y = clamp(nits / 10000.0, vec3<f32>(0.0), vec3<f32>(1.0));
    let ym1 = pow(y, vec3<f32>(m1));
    return pow((c1 + c2 * ym1) / (1.0 + c3 * ym1), vec3<f32>(m2));
}

// HDR10 signal for a linear BT.709 colour given relative to SDR white.
fn encode_hdr10(linear_bt709: vec3<f32>, sdr_white_nits: f32) -> vec3<f32> {
    return pq_encode(bt709_to_bt2020(linear_bt709) * sdr_white_nits);
}

@fragment
fn fs_tonemap(in: VertexOutput) -> @location(0) vec4<f32> {
    // Both samples unconditional for WebGPU uniform control flow
    let hdr_color = textureSample(source, source_sampler, in.uv);
    let glow = textureSample(bloom, source_sampler, in.uv).rgb;

    // On transparent surfaces, the Rgba16Float scene holds premultiplied linear
    // light. Un-premultiply before non-linear tone mapping / PQ encoding so
    // translucent pixels keep true chromaticity, then re-premultiply if the
    // swapchain uses PreMultiplied compositing.
    let a = clamp(hdr_color.a, 0.0, 1.0);
    var base_rgb = hdr_color.rgb;
    if uniforms.alpha_mode != 0u {
        base_rgb = select(vec3<f32>(0.0), hdr_color.rgb / max(a, 1e-4), a > 1e-4);
    }

    // Apply exposure: multiply by 2^exposure_ev
    let exposure_scale = pow(2.0, uniforms.exposure);
    let exposed = (base_rgb + glow * uniforms.bloom_intensity) * exposure_scale;

    // Apply tone mapping tone_op
    var mapped: vec3<f32>;
    if uniforms.tone_op == 1u {
        // Reinhard extended: the display's peak luminance in scene units,
        // where 1.0 is SDR white
        let max_white = uniforms.max_nits / uniforms.sdr_white_nits;
        mapped = reinhard_extended(exposed, max_white);
    } else if uniforms.tone_op == 2u {
        // Passthrough: no tone mapping (for HDR displays)
        mapped = exposed;
    } else {
        // Default: ACES Filmic
        mapped = aces_filmic(exposed);
    }

    var encoded = mapped;
    if uniforms.display_encoding == 1u {
        encoded = encode_hdr10(mapped, uniforms.sdr_white_nits);
    } else if uniforms.display_encoding == 2u {
        encoded = clamp(linear_srgb_to_display_p3(mapped), vec3<f32>(0.0), vec3<f32>(1.0));
    } else if uniforms.display_encoding == 3u {
        encoded = linear_to_srgb(clamp(linear_srgb_to_display_p3(mapped), vec3<f32>(0.0), vec3<f32>(1.0)));
    }

    if uniforms.alpha_mode == 1u {
        encoded = encoded * a;
    }

    // Preserve original alpha (clamped on transparent targets)
    let out_alpha = select(hdr_color.a, a, uniforms.alpha_mode != 0u);
    return vec4<f32>(encoded, out_alpha);
}
