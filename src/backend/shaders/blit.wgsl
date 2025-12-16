// Blit / Copy Shader
//
// Used for:
// - Copying textures between render targets
// - Final compositing of blurred background with scene
// - Downsampling/upsampling between different resolution targets

struct BlitUniforms {
    // Tint color multiplied with texture sample
    tint: vec4<f32>,
    // Source UV rect: (x, y, width, height) - for sampling a sub-region
    source_rect: vec4<f32>,
    // Clip rect in pixels: (x, y, width, height). For SDF corner masking.
    // Set to (0, 0, 0, 0) to disable masking.
    clip_rect: vec4<f32>,
    // Corner radii in pixels: [top-left, top-right, bottom-right, bottom-left]
    corner_radii: vec4<f32>,
}

@group(0) @binding(0)
var<uniform> uniforms: BlitUniforms;

@group(1) @binding(0)
var source_texture: texture_2d<f32>;

@group(1) @binding(1)
var source_sampler: sampler;

struct VertexOutput {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

// Full-screen triangle
@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOutput {
    var out: VertexOutput;

    // Generate full-screen triangle vertices
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;

    out.position = vec4<f32>(x, y, 0.0, 1.0);

    // UV coordinates with source rect transformation
    let base_uv = vec2<f32>((x + 1.0) * 0.5, (1.0 - y) * 0.5);
    out.uv = uniforms.source_rect.xy + base_uv * uniforms.source_rect.zw;

    return out;
}

// Signed distance function for rounded rectangle
// p: point relative to rectangle center
// b: half-size of rectangle (width/2, height/2)
// r: corner radii [top-left, top-right, bottom-right, bottom-left]
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    // Select corner radius based on quadrant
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

// Calculate alpha for SDF-based masking with anti-aliasing
fn sdf_mask_alpha(frag_pos: vec2<f32>) -> f32 {
    // Check if masking is enabled (clip_rect has non-zero size)
    let clip_size = uniforms.clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 {
        return 1.0; // No masking
    }

    // Check if any corner radius is non-zero
    let max_radius = max(max(uniforms.corner_radii.x, uniforms.corner_radii.y),
                         max(uniforms.corner_radii.z, uniforms.corner_radii.w));
    if max_radius <= 0.0 {
        return 1.0; // No rounded corners, scissor rect handles clipping
    }

    // Calculate position relative to clip rect center
    let clip_center = uniforms.clip_rect.xy + clip_size * 0.5;
    let p = frag_pos - clip_center;

    // Calculate SDF
    let half_size = clip_size * 0.5;
    let dist = sd_rounded_box(p, half_size, uniforms.corner_radii);

    // Anti-aliased edge (1 pixel transition)
    return 1.0 - smoothstep(-1.0, 1.0, dist);
}

// Simple copy with tint
@fragment
fn fs_copy(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    var color = textureSample(source_texture, source_sampler, in.uv) * uniforms.tint;
    color.a *= mask_alpha;
    return color;
}

// Alpha blend composite: source over destination
// Used when compositing UI elements over blurred background
@fragment
fn fs_composite(in: VertexOutput) -> @location(0) vec4<f32> {
    // Apply SDF mask for rounded corners
    let mask_alpha = sdf_mask_alpha(in.position.xy);
    if mask_alpha <= 0.0 {
        discard;
    }

    var color = textureSample(source_texture, source_sampler, in.uv) * uniforms.tint;
    color.a *= mask_alpha;
    return color;
}
