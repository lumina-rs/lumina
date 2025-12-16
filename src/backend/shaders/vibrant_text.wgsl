// Vibrant Text Shader
//
// Renders text that adapts to the backdrop behind it, similar to
// Apple's vibrancy text effects. The text color and appearance
// adjust based on the luminance of the background.
//
// Features:
// - Backdrop-aware contrast adjustment
// - Luminance-based color adaptation
// - Optional secondary color for high-contrast readability
//
// Reference: Apple Human Interface Guidelines - Vibrancy

struct VibrantTextUniforms {
    // Viewport size for coordinate transformation
    viewport_size: vec2<f32>,
    // Primary text color (RGBA)
    primary_color: vec4<f32>,
    // Secondary color used for contrast (shadow/outline)
    secondary_color: vec4<f32>,
    // Vibrancy settings:
    // x: minimum luminance threshold (0.0-1.0, text goes dark below this)
    // y: maximum luminance threshold (0.0-1.0, text goes light above this)
    // z: contrast boost (0.0-1.0, how much to enhance contrast)
    // w: reserved
    vibrancy_params: vec4<f32>,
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

struct TextInstance {
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) uv_pos: vec2<f32>,
    @location(3) uv_size: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) transform: vec4<f32>, // skew_x, rotation, scale_x, scale_y
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) screen_pos: vec2<f32>,
}

// Standard 2x3 affine transform matrix from transform params
fn build_transform(t: vec4<f32>) -> mat2x2<f32> {
    let skew_x = t.x;
    let rotation = t.y;
    let scale_x = t.z;
    let scale_y = t.w;

    let cos_r = cos(rotation);
    let sin_r = sin(rotation);

    // Rotation matrix
    let rot = mat2x2<f32>(
        cos_r, sin_r,
        -sin_r, cos_r
    );

    // Scale matrix
    let scale = mat2x2<f32>(
        scale_x, 0.0,
        0.0, scale_y
    );

    // Skew matrix
    let skew = mat2x2<f32>(
        1.0, 0.0,
        tan(skew_x), 1.0
    );

    return rot * scale * skew;
}

@vertex
fn vs_main(
    @builtin(vertex_index) vertex_index: u32,
    instance: TextInstance,
) -> VertexOutput {
    var out: VertexOutput;

    // Quad vertices (two triangles)
    let corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), // TL
        vec2<f32>(1.0, 0.0), // TR
        vec2<f32>(0.0, 1.0), // BL
        vec2<f32>(1.0, 0.0), // TR
        vec2<f32>(1.0, 1.0), // BR
        vec2<f32>(0.0, 1.0), // BL
    );

    let corner = corners[vertex_index];

    // Build transform matrix
    let transform = build_transform(instance.transform);

    // Transform the corner position
    let local_pos = corner * instance.size;
    let center = instance.size * 0.5;
    let transformed_local = transform * (local_pos - center) + center;

    // World position
    let world_pos = instance.pos + transformed_local;

    // Convert to NDC
    let ndc = vec2<f32>(
        (world_pos.x / uniforms.viewport_size.x) * 2.0 - 1.0,
        1.0 - (world_pos.y / uniforms.viewport_size.y) * 2.0
    );

    out.clip_position = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = instance.uv_pos + corner * instance.uv_size;
    out.color = instance.color;
    out.screen_pos = world_pos / uniforms.viewport_size;

    return out;
}

// Calculate luminance (Rec. 709)
fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Sample text glyph alpha
    let glyph_alpha = textureSample(text_atlas, text_sampler, in.uv).r;

    if glyph_alpha < 0.01 {
        discard;
    }

    // Sample backdrop at this position
    let backdrop = textureSample(backdrop_texture, backdrop_sampler, in.screen_pos);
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

    // Apply instance color modulation
    text_color = text_color * in.color;

    // Apply contrast boost
    // When contrast boost is high, increase alpha for better readability
    let contrast_factor = 1.0 + contrast_boost * (1.0 - abs(bg_luminance - 0.5) * 2.0);
    text_color.a = text_color.a * glyph_alpha * contrast_factor;

    return text_color;
}

// Simple variant without backdrop sampling (fallback)
@fragment
fn fs_simple(in: VertexOutput) -> @location(0) vec4<f32> {
    let glyph_alpha = textureSample(text_atlas, text_sampler, in.uv).r;

    if glyph_alpha < 0.01 {
        discard;
    }

    var color = in.color * uniforms.primary_color;
    color.a = color.a * glyph_alpha;
    return color;
}
