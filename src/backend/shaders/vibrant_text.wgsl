// Vibrant Text Shader
//
// Renders text that adapts to the backdrop behind it, similar to
// Backdrop-adaptive vibrancy text effects. The text color and appearance
// adjust based on the luminance of the background.
//
// Features:
// - Backdrop-aware contrast adjustment
// - Luminance-based color adaptation
// - Optional secondary color for high-contrast readability
//
// Reference: Luminance-adaptive text contrast over translucent backdrops

struct VibrantTextUniforms {
    // Viewport size for coordinate transformation
    viewport_size: vec2<f32>,
    // Backdrop texture scale (viewport_size / texture_size)
    // Used to correctly sample from bucketed textures
    backdrop_scale: vec2<f32>,
    // Primary text color (RGBA) - used for dark backgrounds
    primary_color: vec4<f32>,
    // Secondary color (RGBA) - used for light backgrounds
    secondary_color: vec4<f32>,
    // Vibrancy settings:
    // x: minimum luminance threshold (0.0-1.0, text goes dark below this)
    // y: maximum luminance threshold (0.0-1.0, text goes light above this)
    // z: contrast boost (0.0-1.0, how much to enhance contrast)
    // w: reserved
    vibrancy_params: vec4<f32>,
    // Content-space origin of the render target: subtracted from glyph
    // positions before NDC, so content-space instances can render into a
    // texture whose origin isn't the window's (0,0). (0,0) for the main pass.
    viewport_offset: vec2<f32>,
    _padding: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: VibrantTextUniforms;

@group(0) @binding(1)
var<uniform> plane_3d: PlaneTransform3D;

// Text atlas texture array
@group(1) @binding(0)
var text_atlas: texture_2d_array<f32>;

@group(1) @binding(1)
var text_sampler: sampler;

// Backdrop texture (blurred background)
@group(2) @binding(0)
var backdrop_texture: texture_2d<f32>;

@group(2) @binding(1)
var backdrop_sampler: sampler;

// Vertex inputs (from unit quad vertex buffer)
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Instance inputs (matching TextInstance layout)
struct InstanceInput {
    @location(2) inst_position: vec2<f32>,
    @location(3) inst_size: vec2<f32>,
    @location(4) inst_uv: vec4<f32>,           // u0, v0, u1, v1
    @location(5) inst_color: vec4<f32>,
    @location(6) inst_transform: vec4<f32>,    // [skew_x, rotation, scale_x, scale_y]
    @location(7) inst_origin: vec4<f32>,       // [origin_x, origin_y, _, _]
    @location(8) inst_z_index: vec4<f32>,      // [z_index, _, _, _]
    @location(11) inst_page: u32,              // texture_2d_array page index
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) screen_pos: vec2<f32>,
    // The sample point in texels from the glyph rect's corner (common.wgsl).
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

    let view_pos = pixel_pos - uniforms.viewport_offset;
    out.clip_position = project_plane_3d_clip(
        pixel_pos,
        instance.inst_z_index.x,
        uniforms.viewport_offset,
        uniforms.viewport_size,
        plane_3d,
    );

    // Instance UVs are atlas texels, which survive the atlas growing
    // mid-frame; normalize them by the size of the atlas bound now.
    let atlas_texels = vec2<f32>(textureDimensions(text_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.color = instance.inst_color;

    // Position within the render target for backdrop sampling (0-1 range) —
    // target-local, so it stays aligned with the backdrop copy when the
    // target's origin isn't the window's.
    out.screen_pos = view_pos / uniforms.viewport_size;
    out.page = instance.inst_page;

    return out;
}

fn glyph_alpha_at(in: VertexOutput) -> f32 {
    let filtered = textureSample(text_atlas, text_sampler, in.uv, in.page).r;
    let exact = textureLoad(text_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), in.page, 0).r;
    return glyph_coverage(in.glyph_rect, in.texel_pos, exact, filtered);
}

// Maximum half-width (in linear luminance) for derivative-based anti-aliasing
// along the threshold contour. Bounding this prevents a sharp step seam in the
// same 2x2 fragment quad from pulling adjacent flat pixels into gray.
const VIBRANT_AA_MAX_HALF_WIDTH: f32 = 0.02;

fn vibrant_fragment(in: VertexOutput, is_srgb: bool) -> vec4<f32> {
    let glyph_alpha = glyph_alpha_at(in);

    // Sample backdrop and take its screen-space derivative before any discard
    // so both stay in uniform control flow (WebGPU) with live quad lanes.
    let screen_uv = select(
        in.screen_pos,
        in.clip_position.xy / uniforms.viewport_size,
        plane_3d.camera.w > 0.5,
    );
    let backdrop_uv = screen_uv * uniforms.backdrop_scale;
    let backdrop_raw = textureSample(backdrop_texture, backdrop_sampler, backdrop_uv);
    let backdrop_linear = select(
        backdrop_raw.rgb,
        srgb_to_linear(max(backdrop_raw.rgb, vec3<f32>(0.0))),
        is_srgb,
    );
    let bg_luminance = luminance(backdrop_linear);
    let lum_fw = fwidth(bg_luminance);

    if glyph_alpha < 0.01 {
        discard;
    }

    let lum_min = uniforms.vibrancy_params.x;
    let lum_max = uniforms.vibrancy_params.y;
    let contrast_boost = uniforms.vibrancy_params.z;

    let mid = (lum_min + lum_max) * 0.5;
    let explicit_half = max(lum_max - lum_min, 0.0) * 0.5;
    let aa_half = min(lum_fw * 0.5, VIBRANT_AA_MAX_HALF_WIDTH);
    let half_range = max(explicit_half, aa_half);

    var transition: f32;
    if half_range <= 1e-6 {
        // Flat backdrop with zero-width threshold: snap cleanly instead of
        // blending primary and secondary into low-contrast mid-gray.
        transition = select(0.0, 1.0, bg_luminance >= mid);
    } else {
        transition = smoothstep(mid - half_range, mid + half_range, bg_luminance);
    }

    // Primary is for dark backgrounds, secondary for light backgrounds.
    var text_color = mix(uniforms.primary_color, uniforms.secondary_color, transition);

    // Vibrancy replaces the text's own color, so only the instance alpha
    // applies — opacity fades and presence animations still compose. A View
    // defaults its text color to black, which would otherwise zero every
    // adapted glyph.
    text_color.a = text_color.a * in.color.a;

    // Gentle stroke-weight lift nearest the crossover luminance, fading to 0
    // at pure black (0.0) and pure white (1.0) where contrast is already maximal.
    let side_span = select(max(1.0 - mid, 1e-4), max(mid, 1e-4), bg_luminance < mid);
    let mid_proximity = clamp(1.0 - abs(bg_luminance - mid) / side_span, 0.0, 1.0);
    let contrast_factor = 1.0 + contrast_boost * mid_proximity;
    text_color.a = clamp(text_color.a * glyph_alpha * contrast_factor, 0.0, 1.0);

    if is_srgb {
        text_color = vec4<f32>(
            linear_to_srgb(max(text_color.rgb, vec3<f32>(0.0))),
            text_color.a,
        );
    }

    return text_color;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    return vibrant_fragment(in, false);
}

@fragment
fn fs_main_srgb(in: VertexOutput) -> @location(0) vec4<f32> {
    return vibrant_fragment(in, true);
}

// Simple variant without backdrop sampling (fallback)
fn simple_fragment(in: VertexOutput, is_srgb: bool) -> vec4<f32> {
    let glyph_alpha = glyph_alpha_at(in);

    if glyph_alpha < 0.01 {
        discard;
    }

    var color = in.color * uniforms.primary_color;
    color.a = color.a * glyph_alpha;
    if is_srgb {
        color = vec4<f32>(linear_to_srgb(max(color.rgb, vec3<f32>(0.0))), color.a);
    }
    return color;
}

@fragment
fn fs_simple(in: VertexOutput) -> @location(0) vec4<f32> {
    return simple_fragment(in, false);
}

@fragment
fn fs_simple_srgb(in: VertexOutput) -> @location(0) vec4<f32> {
    return simple_fragment(in, true);
}
