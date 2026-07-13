// Drop-shadow composite — the one genuinely new pass of a layer-filter
// `drop-shadow` segment (the shadow's blur reuses the shared Gaussian).
//
// CSS `drop-shadow(x y blur color)` paints a blurred, offset, tinted copy of the
// content's alpha UNDER the content. By the time this pass runs, the segment has
// already Gaussian-blurred the layer's premultiplied working buffer, so that
// buffer's alpha channel *is* the blurred coverage `a_blur`. This pass samples:
//   - `blurred_texture` at `uv - offset_uv` (the shadow appears shifted BY
//     +offset, so its value at a pixel comes from the coverage at -offset),
//   - `content_texture` at `uv` (the untouched layer content),
// tints the coverage, and emits content-over-shadow in one REPLACE write:
//
//   shadow = (color.rgb·color.a, color.a) · a_blur     premultiplied by construction
//   out    = content + shadow · (1 - content.a)        Porter–Duff OVER, premult
//
// Everything stays premultiplied-linear (§5.8); `color` arrives straight linear
// and is premultiplied here, scaled by the blurred coverage.
//
// Both `textureSample`s are unconditional (WebGPU uniform control flow). The
// offset lookup can step outside [0, 1]; a branchless `step()` mask zeroes those
// taps exactly. With the chain's spatial padding the clamped edge texels are
// already ~transparent, so the mask is cheap hardening that also keeps the pass
// correct for any caller — it never relies on how generously the source was padded.

struct ShadowUniforms {
    // Shadow offset in UV units of the working buffer (physical px / buffer size).
    offset_uv: vec2<f32>,
    // 1 = composite on gamma-encoded values (chain runs in BlendSpace::Srgb),
    // 0 = premultiplied-linear (default). Samples arrive linear either way
    // (sRGB-format textures); gamma mode encodes around the OVER.
    gamma_space: u32,
    _pad: u32,
    // Shadow tint, straight linear RGBA.
    color: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> shadow: ShadowUniforms;

@group(1) @binding(0)
var blurred_texture: texture_2d<f32>;

@group(1) @binding(1)
var content_texture: texture_2d<f32>;

@group(1) @binding(2)
var source_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Fullscreen triangle, matching the blit shader's UV convention (y-down, so a
// positive offset_uv.y moves the shadow down, like CSS).
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    return out;
}

// sRGB transfer functions (IEC 61966-2-1) for gamma-space compositing.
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

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    var content = textureSample(content_texture, source_sampler, in.uv);
    let shadow_uv = in.uv - shadow.offset_uv;
    let blurred = textureSample(blurred_texture, source_sampler, shadow_uv);

    // Zero any tap that stepped outside the buffer, branchlessly.
    let in_bounds = step(0.0, shadow_uv.x) * step(shadow_uv.x, 1.0)
        * step(0.0, shadow_uv.y) * step(shadow_uv.y, 1.0);
    let coverage = blurred.a * in_bounds;

    // In gamma mode the tint premultiplies and the OVER runs on encoded rgb
    // (how a browser composites a drop-shadow); alpha is untouched.
    var tint_rgb = shadow.color.rgb;
    let gamma = shadow.gamma_space == 1u;
    if gamma {
        content = vec4<f32>(linear_to_srgb(content.rgb), content.a);
        tint_rgb = linear_to_srgb(tint_rgb);
    }

    let tinted = vec4<f32>(tint_rgb * shadow.color.a, shadow.color.a) * coverage;
    var out = content + tinted * (1.0 - content.a);
    if gamma {
        out = vec4<f32>(srgb_to_linear(out.rgb), out.a);
    }
    return out;
}
