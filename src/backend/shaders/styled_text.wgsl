// Styled text rendering shader with outline and shadow support.
//
// Renders textured quads from a grayscale glyph atlas with:
// - Configurable text outlines (16-tap kernel for smooth coverage)
// - Drop shadows with offset and blur
// - Affine transforms (skew, rotation, scale)
// - UV bounds clamping to prevent atlas bleeding (critical for expanded quads)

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

// Glyph atlas texture (grayscale)
@group(1) @binding(0)
var glyph_atlas: texture_2d<f32>;

@group(1) @binding(1)
var glyph_sampler: sampler;

// The frame's glyph style rows (common.wgsl), read by the row an instance
// names.
@group(2) @binding(0)
var<storage, read> glyph_styles: array<GlyphStyle>;

// Vertex inputs
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Instance inputs (StyledTextInstance)
struct InstanceInput {
    @location(2) inst_rect: vec4<f32>,            // [x, y, width, height] pixels
    @location(3) inst_uv: vec4<f32>,              // u0, v0, u1, v1 (may be expanded for outline/shadow)
    @location(4) inst_transform: vec4<f32>,       // [skew_x, rotation, scale_x, scale_y]
    @location(5) inst_origin: vec4<f32>,          // [origin_x, origin_y, _, _]
    @location(6) inst_glyph_uv_bounds: vec4<f32>, // [u0, v0, u1, v1] the glyph's own
    @location(7) inst_z_index: vec4<f32>,         // [z_index, _, _, _]
    @location(8) inst_clip_rect: vec4<f32>,       // [x, y, w, h] physical pixels
    @location(9) inst_layer: u32,                 // GlyphLayer
    @location(10) inst_style: u32,                // row of glyph_styles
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
    @location(6) shadow_blur: f32,
    @location(7) uv_scale: vec2<f32>,  // For computing pixel offsets in UV space
    @location(8) uv_bounds: vec4<f32>, // [uv_min.x, uv_min.y, uv_max.x, uv_max.y] for clamping
    @location(9) @interpolate(flat) clip_rect: vec4<f32>,
    // The sample point in texels from the glyph rect's corner (common.wgsl);
    // the padded quad reaches past the rect, so it can be negative.
    @location(10) texel_pos: vec2<f32>,
    @location(11) @interpolate(flat) glyph_rect: vec4<f32>,
    @location(12) @interpolate(flat) layer: u32,
    // The colour the glyph is drawn over and how much to correct for it
    // (common.wgsl, text on a target that blends in linear light).
    @location(13) @interpolate(flat) paper: vec4<f32>,
}

// Precomputed 32-tap Vogel Disk offsets (Golden Angle Spiral)
// r = sqrt(i / 32.0), theta = i * 2.3999632
const vogel_offsets: array<vec2<f32>, 32> = array<vec2<f32>, 32>(
    vec2<f32>(0.0, 0.0),
    vec2<f32>(-0.130350, 0.119411),
    vec2<f32>(0.021856, -0.249043),
    vec2<f32>(0.186296, 0.242990),
    vec2<f32>(-0.348149, -0.061583),
    vec2<f32>(0.333524, -0.212160),
    vec2<f32>(-0.112412, 0.418167),
    vec2<f32>(-0.215570, -0.415066),
    vec2<f32>(0.469661, 0.171519),
    vec2<f32>(-0.490208, 0.202351),
    vec2<f32>(0.236937, -0.506321),
    vec2<f32>(0.175471, 0.559428),
    vec2<f32>(-0.529832, -0.307048),
    vec2<f32>(0.622511, -0.136858),
    vec2<f32>(-0.380412, 0.541098),
    vec2<f32>(-0.087986, -0.678976),
    vec2<f32>(0.540689, 0.455693),
    vec2<f32>(-0.728247, 0.030116),
    vec2<f32>(0.531622, -0.529035),
    vec2<f32>(-0.035592, 0.769729),
    vec2<f32>(-0.506525, -0.606986),
    vec2<f32>(0.802858, 0.108023),
    vec2<f32>(-0.680619, 0.473558),
    vec2<f32>(0.186074, -0.827119),
    vec2<f32>(0.430572, 0.751404),
    vec2<f32>(-0.842070, -0.268642),
    vec2<f32>(0.818272, -0.378063),
    vec2<f32>(-0.354619, 0.847346),
    vec2<f32>(-0.316594, -0.880209),
    vec2<f32>(0.842676, 0.442886),
    vec2<f32>(-0.936264, 0.246797),
    vec2<f32>(0.532319, -0.827881)
);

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

    let origin = instance.inst_origin.xy;

    // Check if any transform is applied
    let has_transform = abs(skew_x) > 0.001 || abs(rotation) > 0.001 ||
                        abs(scale.x - 1.0) > 0.001 || abs(scale.y - 1.0) > 0.001;

    let texels = instance.inst_uv.zw - instance.inst_uv.xy;
    let resampled = has_transform || any(abs(instance.inst_rect.zw - texels) > vec2<f32>(0.001));
    let corner = glyph_quad_corner(vertex.uv, texels, resampled);

    var pixel_pos: vec2<f32>;

    if has_transform {
        let transform = build_transform(skew_x, rotation, scale);
        let local = corner * instance.inst_rect.zw - origin;
        let transformed = transform * local + origin;
        pixel_pos = instance.inst_rect.xy + transformed;
    } else {
        pixel_pos = instance.inst_rect.xy + corner * instance.inst_rect.zw;
    }

    // Convert to NDC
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

    // Pass through styling parameters
    let style = glyph_styles[instance.inst_style];
    out.color = style.fill;
    out.paper = style.paper;
    out.outline_color = style.outline_color;
    out.outline_width = style.outline_width;
    out.shadow_color = style.shadow_color;
    out.shadow_offset = vec2<f32>(style.shadow_offset_x, style.shadow_offset_y);
    out.shadow_blur = style.shadow_blur;

    // UV per pixel of the quad, for offsets measured in pixels
    let uv_range = (instance.inst_uv.zw - instance.inst_uv.xy) / atlas_texels;
    out.uv_scale = uv_range / instance.inst_rect.zw;

    // Where samples may land: the glyph's own rect, not the padded quad's,
    // and the half texel past it that its filtered reconstruction reaches,
    // which the atlas's gutter holds blank.
    out.uv_bounds = (instance.inst_glyph_uv_bounds + vec4<f32>(-0.5, -0.5, 0.5, 0.5))
        / atlas_texels.xyxy;
    out.clip_rect = instance.inst_clip_rect;

    // From the glyph's corner, not the padded quad's: the padding's extent is
    // a small difference, where the atlas coordinates are large numbers.
    out.texel_pos = (instance.inst_uv.xy - instance.inst_glyph_uv_bounds.xy) + corner * texels;
    out.glyph_rect = instance.inst_glyph_uv_bounds;
    out.layer = instance.inst_layer;

    return out;
}

// Sample glyph alpha with offset (in pixels), returning 0 past `uv_bounds`, the
// glyph's reach.
// The level is explicit, which WebGPU allows in non-uniform control flow, so
// only the layer an instance paints takes its taps; the atlas has one level.
fn sample_alpha_bounded(uv: vec2<f32>, offset_px: vec2<f32>, uv_scale: vec2<f32>, uv_bounds: vec4<f32>) -> f32 {
    let offset_uv = offset_px * uv_scale;
    let sample_uv = uv + offset_uv;

    // Clamp to bounds to ensure we don't sample neighbors in the atlas
    let clamped_uv = clamp(sample_uv, uv_bounds.xy, uv_bounds.zw);

    let alpha = textureSampleLevel(glyph_atlas, glyph_sampler, clamped_uv, 0.0).r;

    // Mask to zero if outside bounds
    let epsilon = 0.0001;
    let in_bounds = step(uv_bounds.x - epsilon, sample_uv.x) *
                    step(sample_uv.x, uv_bounds.z + epsilon) *
                    step(uv_bounds.y - epsilon, sample_uv.y) *
                    step(sample_uv.y, uv_bounds.w + epsilon);

    return alpha * in_bounds;
}

// 16-tap outline kernel - samples at cardinal, diagonal, and intermediate angles
// This provides better coverage than 8-tap, reducing gaps in the outline
fn outline_alpha(uv: vec2<f32>, width: f32, uv_scale: vec2<f32>, uv_bounds: vec4<f32>) -> f32 {
    // Sample at 4 cardinal directions (0°, 90°, 180°, 270°)
    let a0 = sample_alpha_bounded(uv, vec2<f32>(-width, 0.0), uv_scale, uv_bounds);
    let a1 = sample_alpha_bounded(uv, vec2<f32>(width, 0.0), uv_scale, uv_bounds);
    let a2 = sample_alpha_bounded(uv, vec2<f32>(0.0, -width), uv_scale, uv_bounds);
    let a3 = sample_alpha_bounded(uv, vec2<f32>(0.0, width), uv_scale, uv_bounds);

    // Sample at 4 diagonal directions (45°, 135°, 225°, 315°)
    let diag = width * 0.7071; // 1/sqrt(2)
    let a4 = sample_alpha_bounded(uv, vec2<f32>(-diag, -diag), uv_scale, uv_bounds);
    let a5 = sample_alpha_bounded(uv, vec2<f32>(diag, -diag), uv_scale, uv_bounds);
    let a6 = sample_alpha_bounded(uv, vec2<f32>(-diag, diag), uv_scale, uv_bounds);
    let a7 = sample_alpha_bounded(uv, vec2<f32>(diag, diag), uv_scale, uv_bounds);

    // Sample at 8 intermediate angles (22.5°, 67.5°, etc.) for smoother coverage
    let sin_22 = 0.3827; // sin(22.5°)
    let cos_22 = 0.9239; // cos(22.5°)
    let dx1 = width * cos_22;
    let dy1 = width * sin_22;
    let dx2 = width * sin_22;
    let dy2 = width * cos_22;

    let a8  = sample_alpha_bounded(uv, vec2<f32>(-dx1, -dy1), uv_scale, uv_bounds);
    let a9  = sample_alpha_bounded(uv, vec2<f32>(dx1, -dy1), uv_scale, uv_bounds);
    let a10 = sample_alpha_bounded(uv, vec2<f32>(-dx1, dy1), uv_scale, uv_bounds);
    let a11 = sample_alpha_bounded(uv, vec2<f32>(dx1, dy1), uv_scale, uv_bounds);
    let a12 = sample_alpha_bounded(uv, vec2<f32>(-dx2, -dy2), uv_scale, uv_bounds);
    let a13 = sample_alpha_bounded(uv, vec2<f32>(dx2, -dy2), uv_scale, uv_bounds);
    let a14 = sample_alpha_bounded(uv, vec2<f32>(-dx2, dy2), uv_scale, uv_bounds);
    let a15 = sample_alpha_bounded(uv, vec2<f32>(dx2, dy2), uv_scale, uv_bounds);

    // Union of all samples (max for outline coverage)
    let cardinal = max(max(a0, a1), max(a2, a3));
    let diagonal = max(max(a4, a5), max(a6, a7));
    let inter1 = max(max(a8, a9), max(a10, a11));
    let inter2 = max(max(a12, a13), max(a14, a15));

    return max(max(cardinal, diagonal), max(inter1, inter2));
}

// Shadow with optional blur (multi-sample for soft shadows).
fn shadow_alpha(uv: vec2<f32>, offset: vec2<f32>, blur: f32, uv_scale: vec2<f32>, uv_bounds: vec4<f32>) -> f32 {
    // Hard shadow - single sample
    let hard = sample_alpha_bounded(uv, -offset, uv_scale, uv_bounds);

    // Soft shadow - 32-tap Vogel Disk blur kernel (Golden Angle Spiral)
    var accum: f32 = 0.0;
    for (var i = 0; i < 32; i = i + 1) {
        let tap_offset = vogel_offsets[i] * blur;
        accum += sample_alpha_bounded(uv, -offset + tap_offset, uv_scale, uv_bounds);
    }
    let soft = accum * 0.03125; // 1.0/32.0

    // Select hard or soft based on blur amount
    return select(soft, hard, blur < 0.5);
}

// Sample glyph alpha with bounds check - returns 0 past the glyph's reach.
// Always samples to satisfy WebGPU's uniform control flow requirement for textureSample.
fn sample_alpha_at(uv: vec2<f32>, uv_bounds: vec4<f32>) -> f32 {
    // Clamp to the reach so we never sample adjacent glyphs in the atlas
    let clamped_uv = clamp(uv, uv_bounds.xy, uv_bounds.zw);

    // Always sample (WebGPU requires textureSample in uniform control flow)
    let alpha = textureSample(glyph_atlas, glyph_sampler, clamped_uv).r;

    // Mask to zero if outside bounds
    let epsilon = 0.0001;
    let in_bounds = step(uv_bounds.x - epsilon, uv.x) *
                    step(uv.x, uv_bounds.z + epsilon) *
                    step(uv_bounds.y - epsilon, uv.y) *
                    step(uv.y, uv_bounds.w + epsilon);

    return alpha * in_bounds;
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

    // Sample the base glyph alpha WITH bounds check
    // This prevents sampling adjacent glyphs when we're in the expanded padding region
    // The outline and shadow taps sit at fractional offsets by design and keep
    // the filter; only the fill can land on a texel centre.
    let exact = textureLoad(glyph_atlas, glyph_texel_coord(in.glyph_rect, in.texel_pos), 0).r;
    let fill_alpha = glyph_coverage(
        in.glyph_rect,
        in.texel_pos,
        exact,
        sample_alpha_at(in.uv, in.uv_bounds),
    );

    // Colours in the target's encoding: on a raw target the hardware blends
    // coverage on encoded bytes, as every platform's text is blended, so the
    // fill mixes with the stroke there too. A target that blends in linear
    // light is given the coverage that stores the same pixel: the ring's
    // against the paper it borders, and the fill's too where no ring lies
    // between them. A shadow is light falling off and keeps its coverage.
    let raw = uniforms.blend_space == 1u;
    let fill = select(in.color.rgb, srgb_encode(max(in.color.rgb, vec3<f32>(0.0))), raw);
    let stroke = select(
        in.outline_color.rgb,
        srgb_encode(max(in.outline_color.rgb, vec3<f32>(0.0))),
        raw
    );
    let shadow = select(
        in.shadow_color.rgb,
        srgb_encode(max(in.shadow_color.rgb, vec3<f32>(0.0))),
        raw
    );

    if in.layer == LAYER_SHADOW {
        let shadow_a = shadow_alpha(in.uv, in.shadow_offset, in.shadow_blur, in.uv_scale, in.uv_bounds);
        return vec4<f32>(shadow, in.shadow_color.a * shadow_a);
    }

    // The ring and the fill are nested coverages of one shape — their union
    // IS the dilated glyph — not independent alpha layers: laid over each
    // other they under-cover wherever both are fractional (dilated coverage
    // 1.0, fill 0.5, same-colour opaque stroke: true alpha 1.0, over gives
    // 0.75), which at sub-pixel widths turns the whole stroke into a
    // translucent halo. The pixel is partitioned instead: fraction `fill_alpha`
    // is fill paint, `ring` stroke paint, the rest uncovered. The ring grows
    // outward only, so no stroke lies under the fill: a translucent fill shows
    // what is behind the glyph, and a transparent one leaves it hollow. The
    // outline taps don't include the centre sample, so max() keeps the fill
    // inside the dilation against tap-estimate noise.
    var ring = 0.0;
    if in.outline_width > 0.0 {
        let dilated = outline_alpha(in.uv, in.outline_width, in.uv_scale, in.uv_bounds);
        ring = max(dilated, fill_alpha) - fill_alpha;
    }
    let dw = uniforms.glyph_contrast == 1u;
    let ring_a = in.outline_color.a * ring;
    if in.layer == LAYER_OUTLINE {
        let ring_cov = select(ring, direct_write_coverage(ring, in.outline_color.rgb), dw);
        let out_a = in.outline_color.a * ring_cov;
        let matched = gamma_matched_coverage(out_a, in.outline_color.rgb, in.paper);
        return vec4<f32>(stroke, select(matched, out_a, raw));
    }

    // The fill completes the partition its ring began. The ring left
    // what lay beneath at (1 - ring_a) under stroke at ring_a; this alpha and
    // colour, laid over that, leave the fill's share at fill paint and the
    // ring's at stroke, where laying the fill over the ring would halo. The
    // ring leaves at least the fill's share of the pixel, so alpha stays at or
    // under the fill's own.
    let fill_cov = select(
        fill_alpha,
        direct_write_coverage(fill_alpha, in.color.rgb),
        dw && in.outline_width <= 0.0,
    );
    let alpha = in.color.a * fill_cov / max(1.0 - ring_a, 1e-6);
    let matched = gamma_matched_coverage(alpha, in.color.rgb, in.paper);
    let on_paper = !raw && in.outline_width <= 0.0;
    return vec4<f32>(mix(fill, stroke, ring_a), select(alpha, matched, on_paper));
}
