// Tone Mapping Shader
//
// Full-screen post-process that maps linear HDR [0,inf) to display output.
// Runs between the Rgba16Float compositor intermediate and the sRGB swapchain.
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
    // Output color space: 0 = sRGB (default), 1 = Display-P3, 2 = Rec.2020 (reserved)
    output_color_space: u32,
    // Strength of the bloom texture added to the scene; 0 when no bloom is bound.
    bloom_intensity: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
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
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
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

@fragment
fn fs_tonemap(in: VertexOutput) -> @location(0) vec4<f32> {
    // Both samples unconditional for WebGPU uniform control flow
    let hdr_color = textureSample(source, source_sampler, in.uv);
    let glow = textureSample(bloom, source_sampler, in.uv).rgb;

    // Apply exposure: multiply by 2^exposure_ev
    let exposure_scale = pow(2.0, uniforms.exposure);
    let exposed = (hdr_color.rgb + glow * uniforms.bloom_intensity) * exposure_scale;

    // Apply tone mapping tone_op
    var mapped: vec3<f32>;
    if uniforms.tone_op == 1u {
        // Reinhard extended: max_white derived from display peak luminance
        // relative to SDR reference (80 nits)
        let max_white = uniforms.max_nits / 80.0;
        mapped = reinhard_extended(exposed, max_white);
    } else if uniforms.tone_op == 2u {
        // Passthrough: no tone mapping (for HDR displays)
        mapped = exposed;
    } else {
        // Default: ACES Filmic
        mapped = aces_filmic(exposed);
    }

    // Preserve original alpha
    return vec4<f32>(mapped, hdr_color.a);
}
