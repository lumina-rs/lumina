// Colour-matrix post-processing filter.
//
// Applies `out = clamp(M · rgba + offset, 0, 1)` to `source_texture`, where the
// rows of M and the bias come from a folded CSS `filter` colour chain
// (brightness / contrast / saturate / grayscale / sepia / hue-rotate / invert /
// custom matrix). A whole colour run folds into one matrix on the CPU, so this
// is a single fullscreen pass.
//
// Mirrors `ColorMatrixUniforms` in `pipelines/color_matrix.rs` and `ColorMatrix`
// in `api/filter.rs`. Colours are transformed in the pipeline's working (linear)
// space; the identity alpha row carries alpha through unchanged.

struct FilterUniforms {
    // Each row is dotted with the input RGBA to produce one output channel, so
    // `row0 = (Rr, Rg, Rb, Ra)` weights the inputs into the output red, etc.
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    row3: vec4<f32>,
    // Per-channel bias added after the matrix multiply.
    offset: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> color_filter: FilterUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Fullscreen triangle (3 vertices), matching the blit shader's UV convention so
// the filtered image is never flipped relative to the rest of the pipeline.
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);
    // Row-major apply: each output channel is its row dotted with the input.
    // Explicit dots avoid WGSL's column-major `mat4x4` construction silently
    // transposing the row-major coefficients uploaded from Rust.
    let transformed = vec4<f32>(
        dot(color_filter.row0, color),
        dot(color_filter.row1, color),
        dot(color_filter.row2, color),
        dot(color_filter.row3, color),
    ) + color_filter.offset;
    return clamp(transformed, vec4<f32>(0.0), vec4<f32>(1.0));
}
