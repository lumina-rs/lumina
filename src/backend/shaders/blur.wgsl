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
    // Padding for alignment
    _padding: f32,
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

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let sigma = max(uniforms.sigma, 0.001);

    // Kernel radius: 3 * sigma captures 99.7% of the distribution
    let radius = i32(ceil(sigma * 3.0));

    // Sample direction (horizontal or vertical)
    let step = uniforms.direction * uniforms.texel_size;

    // Accumulate weighted samples
    var color = vec4<f32>(0.0);
    var weight_sum = 0.0;

    // Center sample
    let center_weight = gaussian_weight(0.0, sigma);
    color += textureSample(input_texture, input_sampler, in.uv) * center_weight;
    weight_sum += center_weight;

    // Symmetric samples (exploit symmetry for efficiency)
    for (var i = 1; i <= radius; i++) {
        let offset = f32(i);
        let weight = gaussian_weight(offset, sigma);

        let uv_pos = in.uv + step * offset;
        let uv_neg = in.uv - step * offset;

        color += textureSample(input_texture, input_sampler, uv_pos) * weight;
        color += textureSample(input_texture, input_sampler, uv_neg) * weight;
        weight_sum += weight * 2.0;
    }

    // Normalize to preserve energy
    return color / weight_sum;
}

// Alternative optimized version using linear sampling
// This halves the number of texture samples by exploiting bilinear filtering
// Can be enabled for better performance on bandwidth-limited GPUs

@fragment
fn fs_main_linear(in: VertexOutput) -> @location(0) vec4<f32> {
    let sigma = max(uniforms.sigma, 0.001);

    // For linear sampling, we use pairs of samples
    // Optimal for sigma around 1.5-3.0
    let radius = i32(ceil(sigma * 2.0));

    let step = uniforms.direction * uniforms.texel_size;

    var color = vec4<f32>(0.0);
    var weight_sum = 0.0;

    // Center sample
    let center_weight = gaussian_weight(0.0, sigma);
    color += textureSample(input_texture, input_sampler, in.uv) * center_weight;
    weight_sum += center_weight;

    // Paired linear samples
    for (var i = 1; i <= radius; i += 2) {
        let w0 = gaussian_weight(f32(i), sigma);
        let w1 = gaussian_weight(f32(i + 1), sigma);
        let combined_weight = w0 + w1;

        // Offset that takes advantage of bilinear filtering
        let linear_offset = (f32(i) * w0 + f32(i + 1) * w1) / combined_weight;

        let uv_pos = in.uv + step * linear_offset;
        let uv_neg = in.uv - step * linear_offset;

        color += textureSample(input_texture, input_sampler, uv_pos) * combined_weight;
        color += textureSample(input_texture, input_sampler, uv_neg) * combined_weight;
        weight_sum += combined_weight * 2.0;
    }

    return color / weight_sum;
}
