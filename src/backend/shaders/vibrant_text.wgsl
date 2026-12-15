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

// Text atlas texture
@group(1) @binding(0)
var text_atlas: texture_2d<f32>;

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
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) screen_pos: vec2<f32>,
    // The sample point in texels from the glyph rect's corner (common.wgsl).
    @location(3) texel_pos: vec2<f32>,
    @location(4) @interpolate(flat) glyph_rect: vec4<f32>,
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
    let atlas_texels = vec2<f32>(textureDimensions(text_atlas));
    out.uv = mix(instance.inst_uv.xy, instance.inst_uv.zw, corner) / atlas_texels;
    out.texel_pos = corner * texels;
    out.glyph_rect = instance.inst_uv;

    out.color = instance.inst_color;

    // Position within the render target for backdrop sampling (0-1 range) —
    // target-local, so it stays aligned with the backdrop copy when the
    // target's origin isn't the window's.
    out.screen_pos = view_pos / uniforms.viewport_size;

    return out;
}

// Calculate luminance (Rec. 709)
fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

fn glyph_alpha_at(in: VertexOutput) -> f32 {
    let filtered = textureSample(text_atlas, text_sampler, in.uv).r;
    let exact = textureLoad(text_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), 0).r;
    return glyph_coverage(in.glyph_rect, in.texel_pos, exact, filtered);
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let glyph_alpha = glyph_alpha_at(in);

    if glyph_alpha < 0.01 {
        discard;
    }

    // Sample backdrop at this position
    // Apply backdrop_scale to account for texture bucketing
    let backdrop_uv = in.screen_pos * uniforms.backdrop_scale;
    let backdrop = textureSample(backdrop_texture, backdrop_sampler, backdrop_uv);
    let bg_luminance = luminance(backdrop.rgb);

    // Vibrancy parameters
    let lum_min = uniforms.vibrancy_params.x;
    let lum_max = uniforms.vibrancy_params.y;
    let contrast_boost = uniforms.vibrancy_params.z;

    // Determine text color based on background luminance
    // Dark backgrounds -> use primary color (usually white/light)
    // Light backgrounds -> use secondary color (usually dark)
    let lum_range = lum_max - lum_min;
    let t = clamp((bg_luminance - lum_min) / max(lum_range, 0.001), 0.0, 1.0);

    // Mix between primary and secondary based on background luminance
    // Use smoothstep for softer transition
    let transition = smoothstep(0.0, 1.0, t);

    // Primary is for dark backgrounds, secondary for light backgrounds
    var text_color = mix(uniforms.primary_color, uniforms.secondary_color, transition);

    // Vibrancy replaces the text's own color, so only the instance alpha
    // applies — opacity fades and presence animations still compose. A View
    // defaults its text color to black, which would otherwise zero every
    // adapted glyph.
    text_color.a = text_color.a * in.color.a;

    // Apply contrast boost
    // When contrast boost is high, increase alpha for better readability
    let contrast_factor = 1.0 + contrast_boost * (1.0 - abs(bg_luminance - 0.5) * 2.0);
    text_color.a = text_color.a * glyph_alpha * contrast_factor;

    return text_color;
}

// Simple variant without backdrop sampling (fallback)
@fragment
fn fs_simple(in: VertexOutput) -> @location(0) vec4<f32> {
    let glyph_alpha = glyph_alpha_at(in);

    if glyph_alpha < 0.01 {
        discard;
    }

    var color = in.color * uniforms.primary_color;
    color.a = color.a * glyph_alpha;
    return color;
}
