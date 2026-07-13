// Separable Gaussian Blur Shader
//
// This shader implements a two-pass Gaussian blur:
// - First pass: Horizontal blur
// - Second pass: Vertical blur
//
// The separation reduces complexity from O(n^2) to O(2n) samples.

struct BlurUniforms {
    // Direction: (1.0, 0.0) for horizontal, (0.0, 1.0) for vertical
    direction: vec2<f32>,
    // Inverse of texture size for texel offsets
    texel_size: vec2<f32>,
    // Blur sigma (controls kernel size and weights)
    sigma: f32,
    // 1 = average gamma-encoded values (browser-parity), 0 = linear light.
    // The textures are sRGB-format, so samples arrive linear; gamma mode
    // encodes each tap, averages, and decodes the result for the sRGB write.
    gamma_space: u32,
}

@group(0) @binding(0)
var<uniform> uniforms: BlurUniforms;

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

// Calculate Gaussian weight for a given offset
fn gaussian_weight(offset: f32, sigma: f32) -> f32 {
    let two_sigma_sq = 2.0 * sigma * sigma;
    return exp(-offset * offset / two_sigma_sq);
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

// In gamma mode, re-encodes a tap's rgb so the weighted average runs on
// encoded values (browser-parity). Alpha stays linear — it is coverage.
fn tap(uv: vec2<f32>, gamma: bool) -> vec4<f32> {
    let c = textureSample(input_texture, input_sampler, uv);
    if gamma {
        return vec4(linear_to_srgb(c.rgb), c.a);
    }
    return c;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let sigma = max(uniforms.sigma, 0.001);
    let gamma = uniforms.gamma_space == 1u;

    // Kernel radius: 3 * sigma captures 99.7% of the distribution
    let radius = i32(ceil(sigma * 3.0));

    // Sample direction (horizontal or vertical)
    let step = uniforms.direction * uniforms.texel_size;

    // Accumulate weighted samples
    var color = vec4<f32>(0.0);
    var weight_sum = 0.0;

    // Center sample
    let center_weight = gaussian_weight(0.0, sigma);
    color += tap(in.uv, gamma) * center_weight;
    weight_sum += center_weight;

    // Symmetric samples (exploit symmetry for efficiency)
    for (var i = 1; i <= radius; i++) {
        let offset = f32(i);
        let weight = gaussian_weight(offset, sigma);

        color += tap(in.uv + step * offset, gamma) * weight;
        color += tap(in.uv - step * offset, gamma) * weight;
        weight_sum += weight * 2.0;
    }

    // Normalize to preserve energy
    var result = color / weight_sum;
    if gamma {
        result = vec4(srgb_to_linear(result.rgb), result.a);
    }
    return result;
}
