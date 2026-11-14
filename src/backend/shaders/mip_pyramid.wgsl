// Mip-pyramid progressive blur.
//
// Two passes over a mip-chained layer texture:
// - `fs_downsample` renders level i from level i − 1 with the 5-tap kernel
//   (centre ×4, four diagonal corners at one source texel) — the DualFilter
//   downsample, whose per-level variance is known in closed form.
// - `fs_resolve` maps every pixel's ramp value to a Gaussian-equivalent σ,
//   converts σ to a fractional level of detail through the pyramid's variance
//   model, and reconstructs from the two nearest levels: level 0 exactly,
//   higher levels as a cubic B-spline (four bilinear taps each).
//
// Everything is premultiplied; averaging premultiplied colour needs no
// unpremultiply. `textureSampleLevel` takes no derivatives, so the resolve's
// per-pixel branches are legal on WebGPU.

struct DownsampleUniforms {
    // 1 / dimensions of the SOURCE level.
    texel_size: vec2<f32>,
    // 1 = average gamma-encoded values (browser-parity), 0 = linear light.
    gamma_space: u32,
    _pad: u32,
}

struct ResolveUniforms {
    // Linear: from.xy, to.xy. Radial: center.xy, inner, outer.
    ramp_a: vec4<f32>,
    // Element box inside the target: origin.xy, size.xy, in pixels.
    element: vec4<f32>,
    // Gaussian-equivalent σ at ramp value 1, in target pixels.
    sigma_px: f32,
    // Highest level the pyramid holds (levels − 1).
    max_lod: f32,
    // Measured multiplier on the variance model (see `PYRAMID_VARIANCE_SCALE`).
    variance_scale: f32,
    // 0 = linear ramp, 1 = radial ramp.
    ramp_kind: u32,
    gamma_space: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0)
var<uniform> down: DownsampleUniforms;

@group(1) @binding(0)
var input_texture: texture_2d<f32>;

@group(1) @binding(1)
var input_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Full-screen triangle; uv (0, 0) is the top-left texel.
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

// sRGB transfer functions (IEC 61966-2-1) for gamma-space averaging.
fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.04045);
    let linear_low = c / 12.92;
    let linear_high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(linear_high, linear_low, c <= cutoff);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.0031308);
    let srgb_low = c * 12.92;
    let srgb_high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(srgb_high, srgb_low, c <= cutoff);
}

// Unpremultiply guard: floor for the `rgb / a` divide so a near-zero alpha can't
// blow up. The multiply back by alpha suppresses any error at tiny alpha, so the
// exact value is not load-bearing.
const EPSILON: f32 = 1e-5;

// Premultiplied linear colour to what a browser's layer holds: the straight
// colour encoded, then scaled by alpha. Encoding the premultiplied value
// instead would read a translucent white as an opaque grey.
fn encode_premultiplied(c: vec4<f32>) -> vec4<f32> {
    let straight = c.rgb / max(c.a, EPSILON);
    return vec4<f32>(linear_to_srgb(straight) * c.a, c.a);
}

// The inverse of `encode_premultiplied`.
fn decode_premultiplied(c: vec4<f32>) -> vec4<f32> {
    let straight = c.rgb / max(c.a, EPSILON);
    return vec4<f32>(srgb_to_linear(straight) * c.a, c.a);
}

// In gamma mode, re-encodes a tap so the weighted average runs on encoded
// values. Alpha stays linear — it is coverage.
fn encode_tap(c: vec4<f32>, gamma: bool) -> vec4<f32> {
    if gamma {
        return encode_premultiplied(c);
    }
    return c;
}

fn decode_result(c: vec4<f32>, gamma: bool) -> vec4<f32> {
    if gamma {
        return decode_premultiplied(c);
    }
    return c;
}

@fragment
fn fs_downsample(in: VertexOutput) -> @location(0) vec4<f32> {
    let gamma = down.gamma_space == 1u;
    let d = down.texel_size;
    var sum = encode_tap(textureSample(input_texture, input_sampler, in.uv), gamma) * 4.0;
    sum += encode_tap(textureSample(input_texture, input_sampler, in.uv + vec2(-d.x, -d.y)), gamma);
    sum += encode_tap(textureSample(input_texture, input_sampler, in.uv + vec2(d.x, -d.y)), gamma);
    sum += encode_tap(textureSample(input_texture, input_sampler, in.uv + vec2(-d.x, d.y)), gamma);
    sum += encode_tap(textureSample(input_texture, input_sampler, in.uv + vec2(d.x, d.y)), gamma);
    return decode_result(sum / 8.0, gamma);
}

// Its own binding slot: WGSL wants each entry point's bindings unique, and
// keeping both passes in one module means the two uniform blocks coexist.
@group(0) @binding(1)
var<uniform> resolve: ResolveUniforms;

// Variance (in base-level px²) of the pyramid's blur at integer level `l ≥ 1`.
// One downsample step, per axis, in source texels: the destination centre
// falls between two source texels (a ½/½ bilinear pair at ±0.5) and the corner
// taps at ±1 straddle the same way, so the taps sit at ±1.5 (weight ⅛ each)
// and ±0.5 (⅜ each): E[x²] = 0.75. Stepping from level 0 to l sums
// 0.75·(4^l − 1)/3 = (4^l − 1)/4, and the cubic B-spline reconstruction adds
// its own ⅓ texel² = 4^l/3. Total 7·4^l/12 − 1/4; `variance_scale` is the
// measured correction for what the closed form leaves out. Level 0 is exact.
fn level_variance(l: f32) -> f32 {
    return resolve.variance_scale * (exp2(2.0 * l) * (7.0 / 12.0) - 0.25);
}

// Fractional level whose blur variance equals σ². Between two integer levels
// the resolve mixes their images, and a mix of two normalised kernels has the
// mix of their variances, so the inverse is piecewise linear in σ².
fn sigma_to_lod(sigma: f32) -> f32 {
    let v = sigma * sigma;
    let v1 = level_variance(1.0);
    if v <= v1 {
        return min(v / v1, resolve.max_lod);
    }
    let l0 = floor(0.5 * log2((v / resolve.variance_scale + 0.25) * (12.0 / 7.0)));
    let var0 = level_variance(l0);
    let var1 = level_variance(l0 + 1.0);
    let f = (v - var0) / (var1 - var0);
    return min(l0 + f, resolve.max_lod);
}

// Ramp value in [0, 1] for a pixel at `e`, in element-fraction coordinates.
fn ramp_value(e: vec2<f32>) -> f32 {
    if resolve.ramp_kind == 1u {
        let center = resolve.ramp_a.xy;
        let inner = resolve.ramp_a.z;
        let outer = resolve.ramp_a.w;
        // Distance in fractions of the longer side, so rings are circles.
        let q = (e - center) * resolve.element.zw / max(resolve.element.z, resolve.element.w);
        let d = length(q);
        if outer - inner <= 1e-6 {
            return step(inner, d);
        }
        return clamp((d - inner) / (outer - inner), 0.0, 1.0);
    }
    let start = resolve.ramp_a.xy;
    let dir = resolve.ramp_a.zw - start;
    let len_sq = dot(dir, dir);
    // A degenerate ramp (from == to) means "blur everywhere".
    if len_sq <= 1e-8 {
        return 1.0;
    }
    return clamp(dot(e - start, dir) / len_sq, 0.0, 1.0);
}

// Size of pyramid level `level`, halved from the base level's as a mip
// chain's is. Not queried per level: the level differs from pixel to pixel,
// and llvmpipe answers a size query for every pixel it shades together with
// the first one's level, which put the taps of the others on the wrong grid.
fn level_dimensions(level: u32) -> vec2<f32> {
    let base = textureDimensions(input_texture, 0u);
    return vec2<f32>(max(base >> vec2<u32>(level), vec2<u32>(1u)));
}

// Cubic B-spline reconstruction at integer `level` through four bilinear taps
// (Sigg & Hadwiger): the 4×4 footprint collapses to 2×2 fetches at offsets
// that make the hardware's linear weights reproduce the spline weights.
fn bicubic(uv: vec2<f32>, level: f32, gamma: bool) -> vec4<f32> {
    let dims = level_dimensions(u32(level));
    let texel = 1.0 / dims;
    let coord = uv * dims - 0.5;
    let i = floor(coord);
    let f = fract(coord);
    let f2 = f * f;
    let f3 = f2 * f;
    let w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    let w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    let w2 = (1.0 + 3.0 * f + 3.0 * f2 - 3.0 * f3) / 6.0;
    let w3 = f3 / 6.0;
    let s0 = w0 + w1;
    let s1 = w2 + w3;
    let o0 = w1 / s0 - 1.0;
    let o1 = w3 / s1 + 1.0;
    let p0 = (i + 0.5 + o0) * texel;
    let p1 = (i + 0.5 + o1) * texel;
    let c00 = encode_tap(textureSampleLevel(input_texture, input_sampler, vec2(p0.x, p0.y), level), gamma);
    let c10 = encode_tap(textureSampleLevel(input_texture, input_sampler, vec2(p1.x, p0.y), level), gamma);
    let c01 = encode_tap(textureSampleLevel(input_texture, input_sampler, vec2(p0.x, p1.y), level), gamma);
    let c11 = encode_tap(textureSampleLevel(input_texture, input_sampler, vec2(p1.x, p1.y), level), gamma);
    return s0.y * (s0.x * c00 + s1.x * c10) + s1.y * (s0.x * c01 + s1.x * c11);
}

// Level 0 is read exactly (a bilinear fetch at the texel centre), so a ramp
// value of 0 reproduces the source; every other level is reconstructed.
fn sample_level(uv: vec2<f32>, level: f32, gamma: bool) -> vec4<f32> {
    if level < 0.5 {
        return encode_tap(textureSampleLevel(input_texture, input_sampler, uv, 0.0), gamma);
    }
    return bicubic(uv, level, gamma);
}

@fragment
fn fs_resolve(in: VertexOutput) -> @location(0) vec4<f32> {
    let gamma = resolve.gamma_space == 1u;
    let dims = vec2<f32>(textureDimensions(input_texture, 0u));
    let e = (in.uv * dims - resolve.element.xy) / resolve.element.zw;
    let lod = sigma_to_lod(ramp_value(e) * resolve.sigma_px);
    let l0 = floor(lod);
    let l1 = min(l0 + 1.0, resolve.max_lod);
    let mixed = mix(sample_level(in.uv, l0, gamma), sample_level(in.uv, l1, gamma), fract(lod));
    return decode_result(mixed, gamma);
}
