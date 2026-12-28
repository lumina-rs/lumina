// Text rendering shader with affine transform support.
//
// Renders textured quads from a grayscale glyph atlas.
// Supports skew, rotation, and scale transforms for stylized text effects.

// Uniforms for viewport transformation
struct Uniforms {
    viewport_size: vec2<f32>,
    // Content-space origin of the render target: subtracted from glyph
    // positions before NDC, so content-space instances can render into a
    // texture whose origin isn't the window's (0,0). (0,0) for the main pass.
    viewport_offset: vec2<f32>,
    // 1 = raw (non-sRGB) target: gamma-encode the output rgb; 0 = sRGB view.
    blend_space: u32,
    // 1 = DirectWrite contrast & gamma-1.8 coverage curve; 0 = unadjusted.
    glyph_contrast: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

@group(0) @binding(1)
var<uniform> plane_3d: PlaneTransform3D;

// Glyph atlas texture array (grayscale)
@group(1) @binding(0)
var glyph_atlas: texture_2d_array<f32>;

@group(1) @binding(1)
var glyph_sampler: sampler;

// Vertex inputs
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Instance inputs
struct InstanceInput {
    @location(2) inst_position: vec2<f32>,
    @location(3) inst_size: vec2<f32>,
    @location(4) inst_uv: vec4<f32>,           // u0, v0, u1, v1
    @location(5) inst_color: vec4<f32>,
    @location(6) inst_transform: vec4<f32>,    // [skew_x, rotation, scale_x, scale_y]
    @location(7) inst_origin: vec4<f32>,       // [origin_x, origin_y, _, _]
    @location(8) inst_z_index: vec4<f32>,      // [z_index, _, _, _]
    @location(9) inst_clip_rect: vec4<f32>,   // [x, y, w, h] physical pixels
    @location(10) inst_paper: vec4<f32>,      // [r, g, b, strength] linear
    @location(11) inst_page: u32,             // texture_2d_array page index
}

// Vertex outputs
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) @interpolate(flat) clip_rect: vec4<f32>,
    // The sample point in texels from the glyph rect's corner (common.wgsl).
    @location(3) texel_pos: vec2<f32>,
    @location(4) @interpolate(flat) glyph_rect: vec4<f32>,
    // The colour the glyph is drawn over and how much to correct for it
    // (common.wgsl, text on a target that blends in linear light).
    @location(5) @interpolate(flat) paper: vec4<f32>,
    // Pre-encoded sRGB ink and paper (constant per glyph; saves 6 pow() calls per pixel).
    @location(6) @interpolate(flat) ink_srgb: vec3<f32>,
    @location(7) @interpolate(flat) paper_srgb: vec3<f32>,
    @location(8) @interpolate(flat) page: u32,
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

    // Instance UVs are atlas texels, which survive the atlas growing
    // mid-frame; normalize them by the size of the atlas bound now.
    let atlas_texels = vec2<f32>(textureDimensions(glyph_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.color = instance.inst_color;
    out.clip_rect = instance.inst_clip_rect;
    out.paper = instance.inst_paper;
    out.ink_srgb = srgb_encode(clamp(instance.inst_color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    out.paper_srgb = srgb_encode(clamp(instance.inst_paper.rgb, vec3<f32>(0.0), vec3<f32>(1.0)));
    out.page = instance.inst_page;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Fragment-shader clipping — replaces hardware scissor rects.
    // clip_position.xy is in render-target pixels; adding viewport_offset
    // maps it back to content space, where instance clip rects live. A no-op
    // for the main pass (offset 0,0); required inside content-space RTTs
    // (scroll content layers), or every glyph with a real clip rect would be
    // discarded — the clip rect sits at window coordinates the texture-local
    // fragment position never reaches. Mirrors the same mapping in sdf.wgsl.
    if outside_clip_rect(in.clip_position.xy + uniforms.viewport_offset, in.clip_rect) {
        discard;
    }

    let centred = all(abs(fract(in.texel_pos) - 0.5) <= vec2<f32>(TEXEL_CENTRE_TOLERANCE));
    var glyph_alpha: f32;
    if centred {
        let inside = all(in.texel_pos >= vec2<f32>(0.0)) && all(in.texel_pos < in.glyph_rect.zw - in.glyph_rect.xy);
        glyph_alpha = select(0.0, textureLoad(glyph_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), in.page, 0).r, inside);
    } else {
        glyph_alpha = textureSampleLevel(glyph_atlas, glyph_sampler, in.uv, in.page, 0.0).r;
    }
    if glyph_alpha <= 0.0 {
        return vec4<f32>(0.0);
    }
    if uniforms.glyph_contrast == 1u {
        glyph_alpha = direct_write_coverage(glyph_alpha, in.color.rgb);
    }

    // Multiply glyph alpha with text color. On raw targets the color is
    // gamma-encoded so the hardware coverage blend runs on encoded bytes, as
    // every platform's text is blended. A target that blends in linear light
    // is given the coverage that stores the same pixel there.
    var rgb = in.color.rgb;
    var alpha = in.color.a * glyph_alpha;
    if uniforms.blend_space == 1u {
        rgb = linear_to_srgb(max(rgb, vec3<f32>(0.0)));
    } else {
        alpha = gamma_matched_coverage_preencoded(alpha, rgb, in.paper, in.ink_srgb, in.paper_srgb);
    }
    return vec4<f32>(rgb, alpha);
}
