// HDR Threshold Bloom
//
// Three full-screen passes over a chain of progressively halved Rgba16Float
// mips, all in linear light:
//
//   fs_bright_downsample  scene (full res) -> mip 0 (half res), thresholded
//   fs_downsample         mip N -> mip N+1
//   fs_upsample           mip N+1 -> mip N, added (ONE/ONE) onto what is there
//
// After the upsample walk, mip 0 holds the full pyramid sum: the bloom
// texture that the tonemap pass adds back to the scene.
//
// The bright pass thresholds exposure-scaled brightness — the same 2^EV the
// tonemap pass applies — so changing exposure never silently retunes every
// threshold in a scene. Its output stays in unexposed scene units, because
// the tonemap pass exposes scene and bloom together.
//
// Everything is branchless: every textureSample is unconditional and the
// threshold is pure max/clamp arithmetic, as WebGPU's uniformity analysis
// requires.

struct BloomUniforms {
    // 1 / size of the texture being sampled.
    texel_size: vec2<f32>,
    // Brightness at which a pixel starts to bloom (exposure-scaled, linear).
    threshold: f32,
    // Soft-knee half-width in the same units as `threshold` (0 = hard cutoff).
    knee: f32,
    // 2^exposure_ev — the factor the tonemap pass applies.
    exposure_scale: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

@group(0) @binding(0)
var source: texture_2d<f32>;

@group(0) @binding(1)
var source_sampler: sampler;

@group(0) @binding(2)
var<uniform> uniforms: BloomUniforms;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Fullscreen triangle: 3 vertices cover the entire target.
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

fn tap(uv: vec2<f32>, offset: vec2<f32>) -> vec3<f32> {
    return textureSample(source, source_sampler, uv + offset * uniforms.texel_size).rgb;
}

// The fraction of a pixel's colour that blooms, from its exposure-scaled
// brightness (largest channel — so a saturated colour blooms as soon as any
// channel crosses the threshold, where luminance would call 3x pure red
// sub-threshold).
//
// Above the knee the contribution is `b - threshold`; inside the knee it
// follows the quadratic `(b - threshold + knee)^2 / (4 knee)`, which meets the
// linear part with matching slope at `b = threshold + knee` and reaches zero
// at `b = threshold - knee`. Mirrored in Rust as `bloom::bright_weight`.
fn bright_weight(color: vec3<f32>) -> f32 {
    let exposed = color * uniforms.exposure_scale;
    let b = max(exposed.r, max(exposed.g, exposed.b));
    let k = uniforms.knee;
    let soft = clamp(b - uniforms.threshold + k, 0.0, 2.0 * k);
    let soft_sq = soft * soft / (4.0 * k + 1e-5);
    let contribution = max(b - uniforms.threshold, soft_sq);
    return contribution / max(b, 1e-5);
}

fn bright_tap(uv: vec2<f32>, offset: vec2<f32>) -> vec3<f32> {
    let c = tap(uv, offset);
    return c * bright_weight(c);
}

// 13-tap downsample (Jimenez, "Next Generation Post Processing in Call of
// Duty: Advanced Warfare"). The target is half the source resolution, so `uv`
// sits on a source texel corner: the four ±1 taps are bilinear 2x2 box
// averages and the ±2 ring closes the filter. Weights sum to 1.
//
//   a b c        centre e:   0.125
//    j k         j k l m:    0.125 each
//   d e f        b d f h:    0.0625 each
//    l m         a c g i:    0.03125 each
//   g h i

@fragment
fn fs_bright_downsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv = in.uv;
    var sum = bright_tap(uv, vec2<f32>(0.0, 0.0)) * 0.125;
    sum += (bright_tap(uv, vec2<f32>(-1.0, -1.0)) + bright_tap(uv, vec2<f32>(1.0, -1.0))
        + bright_tap(uv, vec2<f32>(-1.0, 1.0)) + bright_tap(uv, vec2<f32>(1.0, 1.0))) * 0.125;
    sum += (bright_tap(uv, vec2<f32>(0.0, -2.0)) + bright_tap(uv, vec2<f32>(-2.0, 0.0))
        + bright_tap(uv, vec2<f32>(2.0, 0.0)) + bright_tap(uv, vec2<f32>(0.0, 2.0))) * 0.0625;
    sum += (bright_tap(uv, vec2<f32>(-2.0, -2.0)) + bright_tap(uv, vec2<f32>(2.0, -2.0))
        + bright_tap(uv, vec2<f32>(-2.0, 2.0)) + bright_tap(uv, vec2<f32>(2.0, 2.0))) * 0.03125;
    return vec4<f32>(sum, 1.0);
}

@fragment
fn fs_downsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv = in.uv;
    var sum = tap(uv, vec2<f32>(0.0, 0.0)) * 0.125;
    sum += (tap(uv, vec2<f32>(-1.0, -1.0)) + tap(uv, vec2<f32>(1.0, -1.0))
        + tap(uv, vec2<f32>(-1.0, 1.0)) + tap(uv, vec2<f32>(1.0, 1.0))) * 0.125;
    sum += (tap(uv, vec2<f32>(0.0, -2.0)) + tap(uv, vec2<f32>(-2.0, 0.0))
        + tap(uv, vec2<f32>(2.0, 0.0)) + tap(uv, vec2<f32>(0.0, 2.0))) * 0.0625;
    sum += (tap(uv, vec2<f32>(-2.0, -2.0)) + tap(uv, vec2<f32>(2.0, -2.0))
        + tap(uv, vec2<f32>(-2.0, 2.0)) + tap(uv, vec2<f32>(2.0, 2.0))) * 0.03125;
    return vec4<f32>(sum, 1.0);
}

// 9-tap tent upsample, one source texel wide: 1-2-1 / 2-4-2 / 1-2-1 over 16.
// Blended additively onto the destination mip by the pipeline, so the walk
// back up the chain accumulates every level's blur into mip 0.
@fragment
fn fs_upsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let uv = in.uv;
    var sum = tap(uv, vec2<f32>(0.0, 0.0)) * 4.0;
    sum += (tap(uv, vec2<f32>(0.0, -1.0)) + tap(uv, vec2<f32>(-1.0, 0.0))
        + tap(uv, vec2<f32>(1.0, 0.0)) + tap(uv, vec2<f32>(0.0, 1.0))) * 2.0;
    sum += tap(uv, vec2<f32>(-1.0, -1.0)) + tap(uv, vec2<f32>(1.0, -1.0))
        + tap(uv, vec2<f32>(-1.0, 1.0)) + tap(uv, vec2<f32>(1.0, 1.0));
    return vec4<f32>(sum / 16.0, 1.0);
}
