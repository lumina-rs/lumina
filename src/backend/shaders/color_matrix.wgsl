// Colour-matrix post-processing filter.
//
// Applies `out = clamp(M · rgba + offset, 0, 1)` to `source_texture`, where the
// rows of M and the bias come from a folded CSS `filter` colour chain
// (brightness / contrast / saturate / grayscale / sepia / hue-rotate / invert /
// custom matrix). A whole colour run folds into one matrix on the CPU, so this
// is a single fullscreen pass.
//
// Two entry points share the matrix maths:
//   - `fs_main`: the source is **straight** colour. Used by the whole-frame output
//     filter, which grades the opaque composited scene (α = 1 everywhere).
//   - `fs_premult`: the source is **premultiplied** colour — a layer-filter working
//     buffer (§5.8). A CSS matrix is defined on straight colour, so this unpremulti-
//     plies (`rgb / max(a, ε)`), applies the matrix, then re-premultiplies by the
//     *output* alpha. The seven named ops keep the α row identity, so output α ==
//     input α and the round-trip is exact; a transparent texel (a = 0) stays
//     transparent-black, so no colour bleeds across an alpha edge.
//
// Mirrors `ColorMatrixUniforms` in `pipelines/color_matrix.rs` and `ColorMatrix`
// in `api/filter.rs`. Colours are transformed in the pipeline's working (linear)
// space; the identity alpha row carries alpha through unchanged.

// Unpremultiply guard: floor for the `rgb / a` divide so a near-zero alpha can't
// blow up. Any residual error at tiny alpha is re-suppressed by the multiply-back
// by output alpha, so the exact value is not load-bearing.
const EPSILON: f32 = 1e-5;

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

// Row-major apply: each output channel is its row dotted with the input, plus the
// bias. Explicit dots avoid WGSL's column-major `mat4x4` construction silently
// transposing the row-major coefficients uploaded from Rust. Unclamped, so the
// caller decides where clamping happens (on straight colour, before re-premultiply).
fn apply_matrix(color: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(
        dot(color_filter.row0, color),
        dot(color_filter.row1, color),
        dot(color_filter.row2, color),
        dot(color_filter.row3, color),
    ) + color_filter.offset;
}

// Straight-colour apply (whole-frame output filter): matrix the sampled colour
// directly and clamp to the displayable range.
@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let color = textureSample(source_texture, source_sampler, in.uv);
    return clamp(apply_matrix(color), vec4<f32>(0.0), vec4<f32>(1.0));
}

// Premultiplied-colour apply (layer-filter chain stage): the working buffer holds
// premultiplied colour, but the matrix is defined on straight colour. Unpremultiply,
// matrix + clamp on straight colour, then re-premultiply by the output alpha. A
// transparent texel (a = 0) round-trips to straight (0,0,0); its matrixed offset is
// then multiplied back by output alpha — 0 for the alpha-identity named ops — so it
// stays transparent-black and never tints the halo across an alpha edge.
@fragment
fn fs_premult(in: VertexOutput) -> @location(0) vec4<f32> {
    let premult = textureSample(source_texture, source_sampler, in.uv);
    let a = premult.a;
    let straight = vec4<f32>(premult.rgb / max(a, EPSILON), a);
    let transformed = clamp(apply_matrix(straight), vec4<f32>(0.0), vec4<f32>(1.0));
    return vec4<f32>(transformed.rgb * transformed.a, transformed.a);
}
