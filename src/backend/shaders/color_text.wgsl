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

@group(0) @binding(1)
var<uniform> plane_3d: PlaneTransform3D;

@group(1) @binding(0)
var color_atlas: texture_2d_array<f32>;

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
    @location(11) inst_page: u32,            // texture_2d_array page index
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
    @location(2) @interpolate(flat) clip_rect: vec4<f32>,
    @location(3) texel_pos: vec2<f32>,
    @location(4) @interpolate(flat) glyph_rect: vec4<f32>,
    @location(5) @interpolate(flat) page: u32,
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    let has_transform = glyph_has_transform(instance.inst_transform);
    let texels = instance.inst_uv.zw - instance.inst_uv.xy;
    let resampled = has_transform || (plane_3d.camera.w > 0.5) || any(abs(instance.inst_size - texels) > vec2<f32>(0.001));
    let corner = glyph_quad_corner(vertex.uv, texels, resampled);

    let pixel_pos = glyph_transform_pos(
        instance.inst_position,
        instance.inst_size,
        corner,
        instance.inst_transform,
        instance.inst_origin.xy,
    );

    out.clip_position = project_plane_3d_clip(
        pixel_pos,
        instance.inst_z_index.x,
        uniforms.viewport_offset,
        uniforms.viewport_size,
        plane_3d,
    );

    let atlas_texels = vec2<f32>(textureDimensions(color_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.opacity = instance.inst_color.a;
    out.clip_rect = instance.inst_clip_rect;
    out.page = instance.inst_page;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample in uniform control flow before the clip discard so WebGPU's Tint
    // validator accepts the implicit-derivative textureSample unconditionally.
    let filtered = textureSample(color_atlas, color_sampler, in.uv, in.page);

    if outside_clip_rect(in.clip_position.xy + uniforms.viewport_offset, in.clip_rect) {
        discard;
    }

    // Exact texel-center read when drawn 1:1 on the pixel grid (matches
    // glyph_coverage in common.wgsl so backends agree across GPUs).
    let exact = textureLoad(color_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), in.page, 0);
    let tex = glyph_coverage_rgba(in.glyph_rect, in.texel_pos, exact, filtered);

    // Atlas texels are linear premultiplied; scale all four channels by opacity.
    var out_color = tex * in.opacity;

    if uniforms.blend_space == 1u {
        // Raw (non-sRGB) render target: encode straight linear RGB to sRGB and
        // re-premultiply so PREMULTIPLIED_ALPHA_BLENDING blends in sRGB space.
        out_color = encode_premultiplied(out_color);
    }

    return out_color;
}
