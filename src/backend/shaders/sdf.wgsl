// Lumina SDF Shader - Extended Edition
// Renders styled UI elements with:
// - Rounded rectangles via Signed Distance Fields
// - Affine transforms (skew, rotation) for dynamic geometry
// - Texture mixing and grunge overlays for stylized aesthetics
// - SDF distortion for hand-painted/wobbly edges

// ============================================================================
// Structures
// ============================================================================

struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

struct InstanceInput {
    @location(2) quad_pos: vec2<f32>,
    @location(3) quad_size: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) radii: vec4<f32>,
    // border_shadow_sizes [border_width, shadow_softness]
    @location(6) border_shadow_sizes: vec2<f32>,
    @location(7) border_color: vec4<f32>,
    @location(8) shadow_color: vec4<f32>,
    @location(9) shadow_offset: vec2<f32>,
    // transform_style [skew_x, rotation, texture_mix, distortion_strength]
    @location(10) transform_style: vec4<f32>,
    // texture_params [texture_id, tile_scale_x, tile_scale_y, _reserved]
    @location(11) texture_params: vec4<f32>,
    // gradient_start [r, g, b, a]
    @location(12) gradient_start: vec4<f32>,
    // gradient_end [r, g, b, a]
    @location(13) gradient_end: vec4<f32>,
    // gradient_params [angle, enabled, _, _]
    @location(14) gradient_params: vec4<f32>,
    // transform_origin [x, y] normalized (0-1), default (0.5, 0.5) = center
    @location(15) transform_origin: vec2<f32>,
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) local_pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) radii: vec4<f32>,
    // border_shadow_sizes [border_width, shadow_softness]
    @location(4) border_shadow_sizes: vec2<f32>,
    @location(5) border_color: vec4<f32>,
    @location(6) shadow_color: vec4<f32>,
    @location(7) shadow_offset: vec2<f32>,
    @location(8) transform_style: vec4<f32>,
    @location(9) texture_params: vec4<f32>,
    @location(10) uv: vec2<f32>,
    @location(11) gradient_start: vec4<f32>,
    @location(12) gradient_end: vec4<f32>,
    @location(13) gradient_params: vec4<f32>,
}

// Early uniforms - updated once per frame during frame preparation
struct Uniforms {
    viewport_size: vec2<f32>,
    time: f32,        // For animated distortion
    _padding: f32,
}

// Late uniforms - updated just before GPU submission for minimal input latency
struct LateUniforms {
    cursor_x: f32,      // Cursor X position in logical pixels
    cursor_y: f32,      // Cursor Y position in logical pixels
    cursor_pressure: f32, // Cursor pressure (0.0-1.0) for stylus/touch
    _padding: f32,
}

@group(0) @binding(0)
var<uniform> uniforms: Uniforms;

// Texture bindings for material system
@group(1) @binding(0)
var texture_atlas: texture_2d<f32>;
@group(1) @binding(1)
var texture_sampler: sampler;

// Late-latching cursor input - bound at group 2 for independent update
@group(2) @binding(0)
var<uniform> late_uniforms: LateUniforms;

// ============================================================================
// Vertex Shader
// ============================================================================

// Build a 2D affine transform matrix from skew and rotation
fn build_transform(skew_x: f32, rotation: f32) -> mat2x2<f32> {
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);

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

    // Combined: first shear, then rotate
    return rot * shear;
}

@vertex
fn vs_main(vertex: VertexInput, instance: InstanceInput) -> VertexOutput {
    var out: VertexOutput;

    // Unpack transform parameters
    let skew_x = instance.transform_style.x;
    let rotation = instance.transform_style.y;
    let border_width = instance.border_shadow_sizes.x;
    let shadow_softness = instance.border_shadow_sizes.y;

    // Expand quad for shadow rendering
    let shadow_expand = shadow_softness + length(instance.shadow_offset);
    let expanded_size = instance.quad_size + vec2<f32>(shadow_expand * 2.0);
    let expanded_pos = instance.quad_pos - vec2<f32>(shadow_expand);

    // Calculate vertex position relative to transform origin (before transform)
    // transform_origin is in normalized coords (0-1), convert to position within expanded quad
    let origin = instance.transform_origin;
    let local_vertex = (vertex.position - origin) * expanded_size;

    // Build and apply affine transform around the specified origin
    let transform = build_transform(skew_x, rotation);
    let transformed_vertex = transform * local_vertex;

    // Translate to world position (origin point in world space + transformed offset)
    let origin_world = expanded_pos + origin * expanded_size;
    let world_pos = origin_world + transformed_vertex;

    // Convert to NDC
    let ndc = (world_pos / uniforms.viewport_size) * 2.0 - 1.0;
    out.clip_position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);

    // Pass local position (pre-transform) for SDF calculation
    // This keeps the SDF math in the original coordinate space
    out.local_pos = (vertex.position - origin) * expanded_size;
    out.size = instance.quad_size;
    out.color = instance.color;
    out.radii = instance.radii;
    out.border_shadow_sizes = instance.border_shadow_sizes;
    out.border_color = instance.border_color;
    out.shadow_color = instance.shadow_color;
    out.shadow_offset = instance.shadow_offset;
    out.transform_style = instance.transform_style;
    out.texture_params = instance.texture_params;
    out.uv = vertex.uv;
    out.gradient_start = instance.gradient_start;
    out.gradient_end = instance.gradient_end;
    out.gradient_params = instance.gradient_params;

    return out;
}

// ============================================================================
// Fragment Shader Utilities
// ============================================================================

// Signed distance function for a rounded rectangle
// p: point relative to rectangle center
// b: half-size of rectangle
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    // Select corner radius based on quadrant
    // r = [top-left, top-right, bottom-right, bottom-left]
    var radii = r;
    if p.x > 0.0 {
        radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z); // swap left/right
    }
    if p.y > 0.0 {
        radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x); // swap top/bottom
    }
    let radius = radii.x;

    let q = abs(p) - b + vec2<f32>(radius);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
}

// Simple hash function for procedural noise
fn hash21(p: vec2<f32>) -> f32 {
    var p3 = fract(vec3<f32>(p.x, p.y, p.x) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Value noise for smooth distortion
fn value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);

    // Smooth interpolation
    let u = f * f * (3.0 - 2.0 * f);

    // Four corners
    let a = hash21(i);
    let b = hash21(i + vec2<f32>(1.0, 0.0));
    let c = hash21(i + vec2<f32>(0.0, 1.0));
    let d = hash21(i + vec2<f32>(1.0, 1.0));

    // Bilinear interpolation
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

// Fractal noise for more organic distortion
fn fbm_noise(p: vec2<f32>, octaves: i32) -> f32 {
    var value = 0.0;
    var amplitude = 0.5;
    var frequency = 1.0;
    var pos = p;

    for (var i = 0; i < octaves; i++) {
        value += amplitude * value_noise(pos * frequency);
        amplitude *= 0.5;
        frequency *= 2.0;
    }

    return value;
}

// Calculate UV distortion offset for wobbly/hand-painted effect
fn calculate_distortion(uv: vec2<f32>, strength: f32, time: f32) -> vec2<f32> {
    // Skip calculation if no distortion
    let has_distortion = step(0.001, strength);

    // Noise-based distortion with subtle animation
    let noise_scale = 8.0;
    let time_offset = time * 0.5;

    let noise_x = fbm_noise(uv * noise_scale + vec2<f32>(time_offset, 0.0), 3);
    let noise_y = fbm_noise(uv * noise_scale + vec2<f32>(0.0, time_offset + 100.0), 3);

    // Convert to signed offset (-0.5 to 0.5) and scale by strength
    let offset = (vec2<f32>(noise_x, noise_y) - 0.5) * strength * has_distortion;

    return offset;
}

// ============================================================================
// Fragment Shader - Uber Material
// ============================================================================

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let half_size = in.size * 0.5;

    // Unpack transform parameters
    let texture_mix = in.transform_style.z;
    let distortion_strength = in.transform_style.w;

    // Unpack texture parameters
    let texture_id = in.texture_params.x;
    let tile_scale = vec2<f32>(in.texture_params.y, in.texture_params.z);

    // Clamp radii to prevent artifacts
    let max_radius = min(half_size.x, half_size.y);
    let radii = min(in.radii, vec4<f32>(max_radius));

    // Calculate distortion offset for wobbly edges
    let distortion_offset = calculate_distortion(in.uv, distortion_strength, uniforms.time);

    // Apply distortion to local position for SDF (creates wobbly edges)
    let distorted_local_pos = in.local_pos + distortion_offset * in.size;

    // ========================================================================
    // Shadow Pass
    // ========================================================================
    var color = vec4<f32>(0.0);

    // Unpack border/shadow sizes
    let border_width = in.border_shadow_sizes.x;
    let shadow_softness = in.border_shadow_sizes.y;

    // Use mix/step pattern to avoid branching
    let has_shadow = step(0.001, shadow_softness) * step(0.001, in.shadow_color.a);
    let shadow_pos = distorted_local_pos - in.shadow_offset;
    let shadow_dist = sd_rounded_box(shadow_pos, half_size, radii);
    let shadow_alpha = (1.0 - smoothstep(-shadow_softness, shadow_softness, shadow_dist)) * has_shadow;
    color = vec4<f32>(in.shadow_color.rgb, in.shadow_color.a * shadow_alpha);

    // ========================================================================
    // Main Shape SDF
    // ========================================================================
    let dist = sd_rounded_box(distorted_local_pos, half_size, radii);

    // Anti-aliased edge
    let aa_width = fwidth(dist);
    let shape_alpha = 1.0 - smoothstep(-aa_width, aa_width, dist);

    // ========================================================================
    // Uber Material: Gradient + Texture + Color Mixing
    // ========================================================================

    // Calculate gradient color if enabled
    let gradient_angle = in.gradient_params.x;
    let gradient_enabled = in.gradient_params.y;

    // Compute gradient direction from angle
    let grad_dir = vec2<f32>(cos(gradient_angle), sin(gradient_angle));

    // Calculate gradient t value based on local position
    // Map from [-half_size, half_size] to [0, 1]
    let normalized_pos = in.local_pos / in.size + 0.5;
    let gradient_t = dot(normalized_pos - 0.5, grad_dir) + 0.5;
    let gradient_t_clamped = clamp(gradient_t, 0.0, 1.0);

    // Interpolate gradient colors
    let gradient_color = mix(in.gradient_start, in.gradient_end, gradient_t_clamped);

    // Choose between solid color and gradient based on enabled flag
    let base_color = mix(in.color, gradient_color, step(0.5, gradient_enabled));

    // Sample texture if texture_mix > 0 and texture_id > 0
    let has_texture = step(0.001, texture_mix) * step(0.5, texture_id);
    let tex_uv = in.uv * tile_scale;
    let tex_color = textureSample(texture_atlas, texture_sampler, tex_uv);

    // Blend between vector color (or gradient) and texture based on texture_mix
    // When texture_mix = 0: pure vector/gradient color
    // When texture_mix = 1: pure texture (can be grunge overlay, ornate pattern, etc.)
    let blended_color = mix(base_color, tex_color, texture_mix * has_texture);

    // Support multiplicative grunge overlay mode:
    // If texture alpha < 1, use it as a mask/grunge effect
    let grunge_factor = mix(1.0, tex_color.a, texture_mix * has_texture);
    let final_fill_color = vec4<f32>(blended_color.rgb, blended_color.a * grunge_factor);

    // ========================================================================
    // Border Rendering
    // ========================================================================
    let has_border = step(0.001, border_width);

    // Calculate inner SDF for border
    let inner_half_size = half_size - border_width;
    let inner_radii = max(radii - border_width, vec4<f32>(0.0));
    let inner_dist = sd_rounded_box(distorted_local_pos, inner_half_size, inner_radii);

    // Border mask: 1.0 inside border region, 0.0 inside fill region
    let border_alpha = smoothstep(-aa_width, aa_width, inner_dist);

    // Inside the shape: blend between fill and border color
    let inside_shape = step(dist, 0.0);
    let shape_color = mix(final_fill_color, in.border_color, border_alpha * has_border * inside_shape);

    // ========================================================================
    // Final Composite
    // ========================================================================
    // Mix shadow with shape
    color = mix(color, shape_color, shape_alpha);

    return color;
}
