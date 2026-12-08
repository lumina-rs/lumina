// Color glyph rendering shader (RGBA emoji, COLR, CBDT/sbix bitmaps).
//
// Renders textured quads from an Rgba8UnormSrgb premultiplied-linear glyph atlas.
// Ignores instance RGB (color glyphs carry their own palette) while honoring
// instance alpha (fades, presence animations) and affine transforms.

struct Uniforms {
    viewport_size: vec2<f32>,
    viewport_offset: vec2<f32>,
    // 1 = raw (non-sRGB) target: gamma-encode output rgb; 0 = sRGB/linear view.
    blend_space: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

@group(1) @binding(0)
var color_atlas: texture_2d<f32>;

@group(1) @binding(1)
var color_sampler: sampler;

struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

struct InstanceInput {
    @location(2) inst_position: vec2<f32>,
    @location(3) inst_size: vec2<f32>,
    @location(4) inst_uv: vec4<f32>,         // u0, v0, u1, v1 in atlas texels
    @location(5) inst_color: vec4<f32>,      // only .a (opacity) is applied
    @location(6) inst_transform: vec4<f32>,  // [skew_x, rotation, scale_x, scale_y]
    @location(7) inst_origin: vec4<f32>,     // [origin_x, origin_y, _, _]
    @location(8) inst_z_index: vec4<f32>,    // [z_index, _, _, _]
    @location(9) inst_clip_rect: vec4<f32>,  // [x, y, w, h] physical pixels
    @location(10) inst_paper: vec4<f32>,     // unused for color glyphs
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
    @location(2) @interpolate(flat) clip_rect: vec4<f32>,
    @location(3) texel_pos: vec2<f32>,
    @location(4) @interpolate(flat) glyph_rect: vec4<f32>,
}

fn build_transform(skew_x: f32, rotation: f32, scale: vec2<f32>) -> mat2x2<f32> {
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);
    let scale_mat = mat2x2<f32>(
        vec2<f32>(scale.x, 0.0),
        vec2<f32>(0.0, scale.y)
    );
    let rot = mat2x2<f32>(
        vec2<f32>(cos_r, sin_r),
        vec2<f32>(-sin_r, cos_r)
    );
    let shear = mat2x2<f32>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(skew_x, 1.0)
    );
    return rot * shear * scale_mat;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    let skew_x = instance.inst_transform.x;
    let rotation = instance.inst_transform.y;
    let scale = vec2<f32>(
        select(instance.inst_transform.z, 1.0, instance.inst_transform.z == 0.0),
        select(instance.inst_transform.w, 1.0, instance.inst_transform.w == 0.0)
    );
    let origin = instance.inst_origin.xy;

    let has_transform = abs(skew_x) > 0.001 || abs(rotation) > 0.001 ||
                        abs(scale.x - 1.0) > 0.001 || abs(scale.y - 1.0) > 0.001;

    let texels = instance.inst_uv.zw - instance.inst_uv.xy;
    let resampled = has_transform || any(abs(instance.inst_size - texels) > vec2<f32>(0.001));
    let corner = glyph_quad_corner(vertex.uv, texels, resampled);

    var pixel_pos: vec2<f32>;
    if has_transform {
        let transform = build_transform(skew_x, rotation, scale);
        let local = corner * instance.inst_size - origin;
        let transformed = transform * local + origin;
        pixel_pos = instance.inst_position + transformed;
    } else {
        pixel_pos = instance.inst_position + corner * instance.inst_size;
    }

    let view_pos = pixel_pos - uniforms.viewport_offset;
    let ndc = vec2<f32>(
        (view_pos.x / uniforms.viewport_size.x) * 2.0 - 1.0,
        1.0 - (view_pos.y / uniforms.viewport_size.y) * 2.0
    );

    out.clip_position = vec4<f32>(ndc, instance.inst_z_index.x, 1.0);

    let atlas_texels = vec2<f32>(textureDimensions(color_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.opacity = instance.inst_color.a;
    out.clip_rect = instance.inst_clip_rect;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample in uniform control flow before the clip discard so WebGPU's Tint
    // validator accepts the implicit-derivative textureSample unconditionally.
    let filtered = textureSample(color_atlas, color_sampler, in.uv);

    let frag = in.clip_position.xy + uniforms.viewport_offset;
    let cr = in.clip_rect;
    if frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w {
        discard;
    }

    // Exact texel-center read when drawn 1:1 on the pixel grid (matches
    // glyph_coverage in common.wgsl so backends agree across GPUs).
    let centred = all(abs(fract(in.texel_pos) - 0.5) <= vec2<f32>(TEXEL_CENTRE_TOLERANCE));
    let inside = all(in.texel_pos >= vec2<f32>(0.0)) &&
                 all(in.texel_pos < in.glyph_rect.zw - in.glyph_rect.xy);
    let texel = clamp(
        in.glyph_rect.xy + floor(in.texel_pos),
        in.glyph_rect.xy,
        in.glyph_rect.zw - 1.0
    );
    let exact = select(vec4<f32>(0.0), textureLoad(color_atlas, vec2<i32>(texel), 0), inside);
    let tex = select(filtered, exact, centred);

    // Atlas texels are linear premultiplied; scale all four channels by opacity.
    var out_color = tex * in.opacity;

    if uniforms.blend_space == 1u {
        // Raw (non-sRGB) render target: encode straight linear RGB to sRGB and
        // re-premultiply so PREMULTIPLIED_ALPHA_BLENDING blends in sRGB space.
        let straight = out_color.rgb / max(out_color.a, 1e-5);
        let encoded = srgb_encode(max(straight, vec3<f32>(0.0)));
        out_color = vec4<f32>(encoded * out_color.a, out_color.a);
    }

    return out_color;
}
