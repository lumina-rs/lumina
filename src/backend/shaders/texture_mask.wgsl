// Texture Mask Shader
//
// Evaluates and applies texture-based alpha or luminance masks to a
// premultiplied offscreen layer RTT:
// - `fs_eval_mask`: samples the user mask texture with fit/offset/mode into a
//   scratch target (used when `blur_radius > 0` before running `BlurPipeline`).
// - `fs_apply_mask`: modulates all four premultiplied channels of `source_texture`
//   by the evaluated mask (either directly from the user mask texture when sharp,
//   or from the pre-blurred scratch target's linear alpha channel when blurred).

struct TextureMaskUniforms {
    // Element layout box in layer-RTT physical pixels: (x, y, width, height).
    element_rect: vec4<f32>,
    // Natural mask texture size in physical pixels (mask_tex_dims * scale).
    mask_size: vec2<f32>,
    // Offset in physical pixels (config.offset * scale).
    offset: vec2<f32>,
    // 0 = Fill, 1 = Cover, 2 = Contain, 3 = None.
    fit: u32,
    // 0 = Alpha, 1 = Straight Luminance (Rec. 709 * alpha),
    // 2 = Premultiplied Luminance (Rec. 709 on premultiplied RTT).
    mode: u32,
    // 0 = normal, 1 = inverted (1.0 - mask).
    invert: u32,
    // 0 = evaluate raw mask texture, 1 = sample pre-evaluated blurred mask (.a) at in.uv.
    pre_evaluated: u32,
}

@group(0) @binding(0)
var<uniform> uniforms: TextureMaskUniforms;

@group(1) @binding(0)
var mask_texture: texture_2d<f32>;

@group(1) @binding(1)
var mask_sampler: sampler;

@group(2) @binding(0)
var source_texture: texture_2d<f32>;

@group(2) @binding(1)
var source_sampler: sampler;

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

// Branchless UV mapping from RTT pixel coordinates to mask texture UV space.
fn compute_mask_uv(frag_px: vec2<f32>) -> vec2<f32> {
    let elem_size = max(uniforms.element_rect.zw, vec2<f32>(1e-4));
    let mask_size = max(uniforms.mask_size, vec2<f32>(1e-4));
    let local_px = frag_px - uniforms.element_rect.xy - uniforms.offset;

    // Fill (0): stretch mask directly across the element's bounds.
    let fill_uv = local_px / elem_size;

    // Cover (1): scale uniformly to cover the element, centered.
    let scale_xy = elem_size / mask_size;
    let cover_scale = max(scale_xy.x, scale_xy.y);
    let cover_uv = (local_px - elem_size * 0.5) / (mask_size * cover_scale) + vec2<f32>(0.5);

    // Contain (2): scale uniformly to fit inside the element, centered.
    let contain_scale = min(scale_xy.x, scale_xy.y);
    let contain_uv = (local_px - elem_size * 0.5) / (mask_size * contain_scale) + vec2<f32>(0.5);

    // None (3): natural mask pixel size anchored at element top-left + offset.
    let none_uv = local_px / mask_size;

    var uv = fill_uv;
    uv = select(uv, cover_uv, uniforms.fit == 1u);
    uv = select(uv, contain_uv, uniforms.fit == 2u);
    uv = select(uv, none_uv, uniforms.fit == 3u);
    return uv;
}

// Evaluates mask coverage in [0, 1]. Uses unconditional textureSample for strict
// WebGPU/Tint uniform control flow.
fn evaluate_mask(in: VertexOutput) -> f32 {
    let computed_uv = compute_mask_uv(in.position.xy);
    let sample_uv = select(computed_uv, in.uv, uniforms.pre_evaluated == 1u);
    let clamped_uv = clamp(sample_uv, vec2<f32>(0.0), vec2<f32>(1.0));

    let sample = textureSample(mask_texture, mask_sampler, clamped_uv);
    let in_bounds = sample_uv.x >= 0.0
        && sample_uv.x <= 1.0
        && sample_uv.y >= 0.0
        && sample_uv.y <= 1.0;

    // CSS Masking Level 1 luminance: Rec. 709 weighted by alpha.
    // Mode 1 samples straight-alpha user textures (`dot(rgb, REC709) * a`);
    // Mode 2 samples premultiplied offscreen view-mask RTTs where `rgb` is
    // already multiplied by alpha (`dot(premult_rgb, REC709)`).
    let lum_base = dot(sample.rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
    let lum_straight = lum_base * sample.a;
    let raw_alpha_or_straight = select(sample.a, lum_straight, uniforms.mode == 1u);
    let raw_value = select(raw_alpha_or_straight, lum_base, uniforms.mode == 2u);
    let bounded = select(0.0, raw_value, in_bounds);
    let evaluated = select(bounded, sample.a, uniforms.pre_evaluated == 1u);
    let final_val = select(evaluated, 1.0 - evaluated, uniforms.invert == 1u);
    return clamp(final_val, 0.0, 1.0);
}

// Writes the evaluated scalar mask into all four channels (alpha stays linear
// across BlurPipeline even on sRGB render targets).
@fragment
fn fs_eval_mask(in: VertexOutput) -> @location(0) vec4<f32> {
    let m = evaluate_mask(in);
    return vec4<f32>(m, m, m, m);
}

// Applies the evaluated mask to a premultiplied source RTT (scales all four
// channels together so premultiplied alpha stays intact).
@fragment
fn fs_apply_mask(in: VertexOutput) -> @location(0) vec4<f32> {
    let m = evaluate_mask(in);
    let src = textureSample(source_texture, source_sampler, in.uv);
    return src * m;
}
