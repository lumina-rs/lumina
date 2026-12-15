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

// sRGB encode (IEC 61966-2-1) for raw UNORM targets.
fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let cutoff = vec3<f32>(0.0031308);
    let srgb_low = c * 12.92;
    let srgb_high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(srgb_high, srgb_low, c <= cutoff);
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

// Glyph atlas texture (grayscale)
@group(1) @binding(0)
var glyph_atlas: texture_2d<f32>;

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
}

// Build 2D affine transform matrix: scale -> shear -> rotate
fn build_transform(skew_x: f32, rotation: f32, scale: vec2<f32>) -> mat2x2<f32> {
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);

    // Scale matrix
    let scale_mat = mat2x2<f32>(
        vec2<f32>(scale.x, 0.0),
        vec2<f32>(0.0, scale.y)
    );

    // Rotation matrix
    let rot = mat2x2<f32>(
        vec2<f32>(cos_r, sin_r),
        vec2<f32>(-sin_r, cos_r)
    );

    // Shear/skew matrix (horizontal shear)
    let shear = mat2x2<f32>(
        vec2<f32>(1.0, 0.0),
        vec2<f32>(skew_x, 1.0)
    );

    // Combined: scale -> shear -> rotate
    return rot * shear * scale_mat;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    // Unpack transform parameters
    let skew_x = instance.inst_transform.x;
    let rotation = instance.inst_transform.y;
    // Default scale to 1.0 if zero (for backwards compatibility)
    let scale = vec2<f32>(
        select(instance.inst_transform.z, 1.0, instance.inst_transform.z == 0.0),
        select(instance.inst_transform.w, 1.0, instance.inst_transform.w == 0.0)
    );

    // Transform origin (offset from position)
    let origin = instance.inst_origin.xy;

    // Check if any transform is applied (branchless fast path detection)
    let has_transform = abs(skew_x) > 0.001 || abs(rotation) > 0.001 ||
                        abs(scale.x - 1.0) > 0.001 || abs(scale.y - 1.0) > 0.001;

    let texels = instance.inst_uv.zw - instance.inst_uv.xy;
    let resampled = has_transform || any(abs(instance.inst_size - texels) > vec2<f32>(0.001));
    let corner = glyph_quad_corner(vertex.uv, texels, resampled);

    var pixel_pos: vec2<f32>;

    if has_transform {
        // Build transform matrix
        let transform = build_transform(skew_x, rotation, scale);

        // Local position relative to origin
        let local = corner * instance.inst_size - origin;

        // Apply transform around origin
        let transformed = transform * local + origin;

        // Final position
        pixel_pos = instance.inst_position + transformed;
    } else {
        // Fast path: no transform
        pixel_pos = instance.inst_position + corner * instance.inst_size;
    }

    // Convert to NDC (normalized device coordinates)
    // Flip Y axis (GPU has Y pointing down in framebuffer)
    let view_pos = pixel_pos - uniforms.viewport_offset;
    let ndc = vec2<f32>(
        (view_pos.x / uniforms.viewport_size.x) * 2.0 - 1.0,
        1.0 - (view_pos.y / uniforms.viewport_size.y) * 2.0
    );

    // Use z_index for depth ordering (already normalized to [0,1] range by compositor)
    out.clip_position = vec4<f32>(ndc, instance.inst_z_index.x, 1.0);

    // Instance UVs are atlas texels, which survive the atlas growing
    // mid-frame; normalize them by the size of the atlas bound now.
    let atlas_texels = vec2<f32>(textureDimensions(glyph_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.color = instance.inst_color;
    out.clip_rect = instance.inst_clip_rect;
    out.paper = instance.inst_paper;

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
    let frag = in.clip_position.xy + uniforms.viewport_offset;
    let cr = in.clip_rect;
    if frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w {
        discard;
    }

    let filtered = textureSample(glyph_atlas, glyph_sampler, in.uv).r;
    let exact = textureLoad(glyph_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), 0).r;
    var glyph_alpha = glyph_coverage(in.glyph_rect, in.texel_pos, exact, filtered);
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
        alpha = gamma_matched_coverage(alpha, rgb, in.paper);
    }
    return vec4<f32>(rgb, alpha);
}
