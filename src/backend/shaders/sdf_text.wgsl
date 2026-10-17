// SDF text rendering shader (MTSDF format).
//
// Renders resolution-independent text using Multi-channel Signed Distance Fields.
// - RGB channels: Multi-channel SDF for sharp corner preservation
// - A channel: True SDF for effects (outlines, glows, shadows)
//
// Key features:
// - Sharp text at any scale (no blur when zooming)
// - Configurable outline/stroke effects using true SDF
// - Drop shadows with offset
// - Consistent anti-aliasing via screen_px_range

// Uniforms for viewport transformation and SDF parameters
// Layout: 48 bytes total (3x vec4)
struct Uniforms {
    // [viewport_width, viewport_height, atlas_width, atlas_height]
    viewport_atlas: vec4<f32>,
    // [sdf_range, blend_space (1.0 = raw target, gamma-encode output), pad, pad]
    params: vec4<f32>,
    // [offset_x, offset_y, pad, pad] — render target origin in content space.
    // Zero for the main pass; inside a scroll/filter RTT it maps instance
    // positions (content space) into the target's local space, and maps
    // fragment positions back for the clip-rect test.
    viewport_offset: vec4<f32>,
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

// MTSDF atlas texture (RGBA8)
@group(1) @binding(0)
var sdf_atlas: texture_2d<f32>;

@group(1) @binding(1)
var sdf_sampler: sampler;

// Vertex inputs (unit quad)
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
    @location(7) inst_origin: vec4<f32>,       // [origin_x, origin_y, screen_px_range, _]
    @location(8) inst_outline_color: vec4<f32>,
    @location(9) inst_outline_params: vec4<f32>,  // [width, _, _, _]
    @location(10) inst_shadow_color: vec4<f32>,
    @location(11) inst_shadow_params: vec4<f32>,  // [offset_x, offset_y, _, _] (atlas texels)
    @location(12) inst_glyph_uv_bounds: vec4<f32>, // [u0, v0, u1, v1]
    @location(13) inst_z_index: vec4<f32>,        // [z_index, _, _, _]
    @location(14) inst_clip_rect: vec4<f32>,      // [x, y, w, h] physical pixels
    @location(15) inst_layer: u32,                // GlyphLayer
}

// GlyphLayer: which layer of its glyph an instance paints. A run's instances
// come a layer at a time, shadows, then rings, then fills.
const LAYER_FILL: u32 = 0u;
const LAYER_SHADOW: u32 = 1u;
const LAYER_OUTLINE: u32 = 2u;

// Vertex outputs
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) outline_color: vec4<f32>,
    @location(3) outline_width: f32,
    @location(4) shadow_color: vec4<f32>,
    @location(5) shadow_offset: vec2<f32>,
    @location(6) screen_px_range: f32,
    @location(7) glyph_uv_bounds: vec4<f32>,
    @location(8) @interpolate(flat) clip_rect: vec4<f32>,
    @location(9) @interpolate(flat) layer: u32,
}

// Compute median of three values (MSDF reconstruction)
fn median3(r: f32, g: f32, b: f32) -> f32 {
    return max(min(r, g), min(max(r, g), b));
}

// Zero outside the glyph's slot in the atlas, so neighbouring glyphs never
// bleed in. Masked rather than branched: an early return would put the sample
// in non-uniform control flow, which WebGPU rejects.
fn sample_atlas_safe(uv: vec2<f32>, bounds: vec4<f32>) -> vec4<f32> {
    let texel = textureSample(sdf_atlas, sdf_sampler, uv);
    let in_bounds = step(bounds.x, uv.x) * step(uv.x, bounds.z)
        * step(bounds.y, uv.y) * step(uv.y, bounds.w);
    return texel * in_bounds;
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
    let scale = vec2<f32>(
        select(instance.inst_transform.z, 1.0, instance.inst_transform.z == 0.0),
        select(instance.inst_transform.w, 1.0, instance.inst_transform.w == 0.0)
    );

    // Transform origin and screen_px_range packed together
    let origin = instance.inst_origin.xy;
    let screen_px_range = instance.inst_origin.z;

    // Check if any transform is applied
    let has_transform = abs(skew_x) > 0.001 || abs(rotation) > 0.001 ||
                        abs(scale.x - 1.0) > 0.001 || abs(scale.y - 1.0) > 0.001;

    var pixel_pos: vec2<f32>;

    if has_transform {
        let transform = build_transform(skew_x, rotation, scale);
        let local = vertex.position * instance.inst_size - origin;
        let transformed = transform * local + origin;
        pixel_pos = instance.inst_position + transformed;
    } else {
        pixel_pos = instance.inst_position + vertex.position * instance.inst_size;
    }

    // Convert to NDC. viewport_offset shifts content-space positions into
    // the render target's local space (zero for the main pass).
    let view_pos = pixel_pos - uniforms.viewport_offset.xy;
    let ndc = vec2<f32>(
        (view_pos.x / uniforms.viewport_atlas.xy.x) * 2.0 - 1.0,
        1.0 - (view_pos.y / uniforms.viewport_atlas.xy.y) * 2.0
    );

    // Use z_index for depth ordering (already normalized to [0,1] range by compositor)
    out.clip_position = vec4<f32>(ndc, instance.inst_z_index.x, 1.0);

    // Instance UVs are atlas texels, which survive the atlas growing
    // mid-frame; normalize them by the size of the atlas bound now.
    let atlas_texels = vec2<f32>(textureDimensions(sdf_atlas));
    out.uv = mix(
        instance.inst_uv.xy,
        instance.inst_uv.zw,
        vertex.uv
    ) / atlas_texels;

    out.color = instance.inst_color;
    out.outline_color = instance.inst_outline_color;
    out.outline_width = instance.inst_outline_params.x;
    out.shadow_color = instance.inst_shadow_color;
    out.shadow_offset = instance.inst_shadow_params.xy / atlas_texels;
    out.screen_px_range = screen_px_range;
    out.glyph_uv_bounds = instance.inst_glyph_uv_bounds / atlas_texels.xyxy;
    out.clip_rect = instance.inst_clip_rect;
    out.layer = instance.inst_layer;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Fragment-shader clipping — replaces hardware scissor rects.
    // clip_position.xy is in render-target pixels; adding viewport_offset
    // maps it back to content space, where instance clip rects live.
    // Mirrors the same mapping in text.wgsl. Discard demotes to a helper
    // invocation (derivatives stay valid), so the textureSample below
    // remains legal under WebGPU's uniformity analysis.
    let frag = in.clip_position.xy + uniforms.viewport_offset.xy;
    let cr = in.clip_rect;
    if frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w {
        discard;
    }

    // Sample MTSDF atlas safely
    let mtsdf = sample_atlas_safe(in.uv, in.glyph_uv_bounds);

    // Reconstruct signed distance from multi-channel (median of RGB)
    let msdf_dist = median3(mtsdf.r, mtsdf.g, mtsdf.b);
    // True SDF from alpha channel (for effects)
    let true_sdf = mtsdf.a;

    // Convert from [0, 1] to signed distance
    // Standard MSDF convention: >0.5 is inside the glyph, <0.5 is outside
    // After subtraction: positive sd = inside, negative sd = outside
    let sd = msdf_dist - 0.5;
    let true_sd = true_sdf - 0.5;

    // Screen-space anti-aliasing
    // screen_px_range determines how many screen pixels the SDF range covers
    let px_range = max(in.screen_px_range, 1.0);

    // Compute alpha with anti-aliasing
    // The 0.5 offset centers the AA on the edge
    let fill_alpha = clamp(sd * px_range + 0.5, 0.0, 1.0);

    // Shadow offset is in UV units, negative to sample "backwards" to source.
    // Sampled before the layer branches: the layer varies per instance, so a
    // sample inside a branch would be in non-uniform control flow.
    let shadow_mtsdf = sample_atlas_safe(in.uv - in.shadow_offset, in.glyph_uv_bounds);
    let shadow_sd = median3(shadow_mtsdf.r, shadow_mtsdf.g, shadow_mtsdf.b) - 0.5;
    let shadow_alpha = clamp(shadow_sd * px_range + 0.5, 0.0, 1.0);

    // The dilated glyph and the fill are nested coverages of one shape —
    // ring ∪ fill IS the dilated glyph — not independent alpha layers.
    // Blending them as separate layers under-covers wherever both are
    // fractional, which at sub-pixel widths turns the whole stroke into a
    // translucent halo. The pixel is partitioned instead: fraction
    // `fill_alpha` is fill paint, `ring` stroke paint. The ring grows outward
    // only, so no stroke lies under the fill: a transparent fill leaves the
    // glyph hollow. The ring uses the true SDF (smoother, better for effects):
    // the dilated glyph is the fill grown by outline_width. The MSDF fill and
    // true-SDF dilation can disagree by a fraction of a texel near corners;
    // max() enforces the fill ⊆ dilated nesting.
    var ring = 0.0;
    if in.outline_width > 0.0 {
        let outline_dist = true_sd + in.outline_width / px_range;
        let dilated = clamp(outline_dist * px_range + 0.5, 0.0, 1.0);
        ring = max(dilated, fill_alpha) - fill_alpha;
    }
    let ring_alpha = in.outline_color.a * ring;

    // Colours in the target's encoding: on raw UNORM targets the hardware
    // coverage blend runs on encoded bytes (browser/legacy look), so the fill
    // mixes with the stroke there too.
    let raw = uniforms.params.y == 1.0;
    let fill = select(in.color.rgb, linear_to_srgb(max(in.color.rgb, vec3<f32>(0.0))), raw);
    let stroke = select(
        in.outline_color.rgb,
        linear_to_srgb(max(in.outline_color.rgb, vec3<f32>(0.0))),
        raw
    );
    let shadow = select(
        in.shadow_color.rgb,
        linear_to_srgb(max(in.shadow_color.rgb, vec3<f32>(0.0))),
        raw
    );

    if in.layer == LAYER_SHADOW {
        return vec4<f32>(shadow, in.shadow_color.a * shadow_alpha);
    }
    if in.layer == LAYER_OUTLINE {
        return vec4<f32>(stroke, ring_alpha);
    }
    // The fill completes the partition its ring began. The ring left what
    // lay beneath at (1 - ring_alpha) under stroke at ring_alpha; this alpha
    // and colour, laid over that, leave the fill's share at fill paint and the
    // ring's at stroke. The ring leaves at least the fill's share of the
    // pixel, so alpha stays at or under the fill's own.
    let alpha = in.color.a * fill_alpha / max(1.0 - ring_alpha, 1e-6);
    return vec4<f32>(mix(fill, stroke, ring_alpha), alpha);
}
