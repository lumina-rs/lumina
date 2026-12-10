// SDF text rendering shader (MTSDF format).
//
// Renders resolution-independent text using Multi-channel Signed Distance Fields.
// - RGB channels: Multi-channel SDF for sharp corner preservation
// - A channel: True SDF for effects (outlines, glows, shadows)
//
// Key features:
// - Sharp text at any scale (no blur when zooming)
// - Configurable outline/stroke effects using true SDF
// - Drop shadows with offset and blur
// - Consistent anti-aliasing via screen_px_range

// Uniforms for viewport transformation and SDF parameters
// Layout: 48 bytes total (3x vec4)
struct Uniforms {
    // [viewport_width, viewport_height, atlas_width, atlas_height]
    viewport_atlas: vec4<f32>,
    // [sdf_range, blend_space (1.0 = raw target, gamma-encode output), glyph_contrast (1.0 = DirectWrite), pad]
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

// The frame's glyph style rows (common.wgsl), read by the row an instance
// names.
@group(2) @binding(0)
var<storage, read> glyph_styles: array<GlyphStyle>;

// Vertex inputs (unit quad)
struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
}

// Instance inputs
struct InstanceInput {
    @location(2) inst_rect: vec4<f32>,            // [x, y, width, height] pixels
    @location(3) inst_uv: vec4<f32>,              // u0, v0, u1, v1 (atlas texels)
    @location(4) inst_transform: vec4<f32>,       // [skew_x, rotation, scale_x, scale_y]
    @location(5) inst_origin: vec4<f32>,          // [origin_x, origin_y, screen_px_range, _]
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
    @location(6) screen_px_range: f32,
    @location(7) glyph_uv_bounds: vec4<f32>,
    @location(8) @interpolate(flat) clip_rect: vec4<f32>,
    @location(9) @interpolate(flat) layer: u32,
    @location(10) shadow_blur: f32,
    // Atlas UV per pixel of the glyph's quad, which turns pixel distances
    // (blur, the outline past the field's reach) into sample offsets.
    @location(11) uv_per_px: vec2<f32>,
    // The colour the glyph is drawn over and how much to correct for it
    // (common.wgsl, text on a target that blends in linear light).
    @location(12) @interpolate(flat) paper: vec4<f32>,
    // How far the glyph's edges move outward, in atlas UV along each axis.
    @location(13) dilation: vec2<f32>,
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

// The 16 directions the raster lane's outline taps, every 22.5°.
const outline_directions: array<vec2<f32>, 16> = array<vec2<f32>, 16>(
    vec2<f32>(1.0, 0.0),
    vec2<f32>(0.9239, 0.3827),
    vec2<f32>(0.7071, 0.7071),
    vec2<f32>(0.3827, 0.9239),
    vec2<f32>(0.0, 1.0),
    vec2<f32>(-0.3827, 0.9239),
    vec2<f32>(-0.7071, 0.7071),
    vec2<f32>(-0.9239, 0.3827),
    vec2<f32>(-1.0, 0.0),
    vec2<f32>(-0.9239, -0.3827),
    vec2<f32>(-0.7071, -0.7071),
    vec2<f32>(-0.3827, -0.9239),
    vec2<f32>(0.0, -1.0),
    vec2<f32>(0.3827, -0.9239),
    vec2<f32>(0.7071, -0.7071),
    vec2<f32>(0.9239, -0.3827)
);

// Compute median of three values (MSDF reconstruction)
fn median3(r: f32, g: f32, b: f32) -> f32 {
    return max(min(r, g), min(max(r, g), b));
}

// The atlas at `uv`, zero outside the glyph's slot so neighbouring glyphs
// never bleed in. Masked rather than branched, and read at an explicit level
// (the atlas has one), which WebGPU allows in non-uniform control flow: only
// the layer an instance paints takes its taps.
fn sample_atlas_level(uv: vec2<f32>, bounds: vec4<f32>) -> vec4<f32> {
    let texel = textureSampleLevel(sdf_atlas, sdf_sampler, uv, 0.0);
    let in_bounds = step(bounds.x, uv.x) * step(uv.x, bounds.z)
        * step(bounds.y, uv.y) * step(uv.y, bounds.w);
    return texel * in_bounds;
}

// The glyph's two fields at `uv` as stored, 0.5 on its edge: x from the
// multi-channel field, y the true distance, both of the glyph as dilated.
//
// Dilation moves every edge `dilation` outward sideways and up or down, and
// the whole glyph up by as much (math/glyph_dilation.rs). The dilated glyph
// therefore covers a point wherever the plain one covers any of a box that
// reaches `dilation` to either side of the point and twice that below it,
// and its fields are the highest the plain glyph's are over the box. They
// are read at the box's corners and its middle: exact for a stroke wider
// than `dilation`, as the stems of every weight are.
fn fields_at(uv: vec2<f32>, bounds: vec4<f32>, dilation: vec2<f32>) -> vec2<f32> {
    let middle = uv + vec2<f32>(0.0, dilation.y);
    let texel = sample_atlas_level(middle, bounds);
    var fields = vec2<f32>(median3(texel.r, texel.g, texel.b), texel.a);
    if dilation.x > 0.0 {
        for (var i = 0; i < 4; i = i + 1) {
            let corner = vec2<f32>(f32(i % 2), f32(i / 2)) * 2.0 - 1.0;
            let tap = sample_atlas_level(middle + corner * dilation, bounds);
            fields = max(fields, vec2<f32>(median3(tap.r, tap.g, tap.b), tap.a));
        }
    }
    return fields;
}

// The glyph's coverage at `uv`, from the multi-channel field.
fn coverage_at(uv: vec2<f32>, bounds: vec4<f32>, px_range: f32, dilation: vec2<f32>) -> f32 {
    let field = fields_at(uv, bounds, dilation).x;
    return clamp((field - 0.5) * px_range + 0.5, 0.0, 1.0);
}

// The glyph grown by `grow` pixels at `uv`, from the true SDF. Exact while
// the grown edge's anti-aliasing lies within the field's reach (px_range / 2
// pixels past the outline): `grow` + 0.5 <= px_range / 2. Beyond the glyph's
// slot the field reads as its reach, so a grow at that bound covers nothing.
fn dilated_at(
    uv: vec2<f32>,
    bounds: vec4<f32>,
    px_range: f32,
    grow: f32,
    dilation: vec2<f32>,
) -> f32 {
    let field = fields_at(uv, bounds, dilation).y;
    return clamp((field - 0.5) * px_range + grow + 0.5, 0.0, 1.0);
}

// The glyph dilated by `width` pixels. Within the field's reach the true SDF
// gives it exactly. Past it, the glyph dilated as far as the field allows is
// unioned at the centre and at the raster lane's 16 directions a circle of
// the remaining radius away: exact across a straight edge, a 16-gon's 2 %
// short of the circle between directions, and nothing where every tap reads
// past the field, so no halo fills the padded quad. Each tap is whole only
// half a pixel inside its grown edge, so beside a mark smaller than the
// circle, where the nearest tap grazes it, the ring can fall a little short
// of whole.
fn outline_coverage(
    uv: vec2<f32>,
    bounds: vec4<f32>,
    px_range: f32,
    width: f32,
    uv_per_px: vec2<f32>,
    dilation: vec2<f32>,
) -> f32 {
    let reach = px_range * 0.5;
    if width + 0.5 <= reach {
        return dilated_at(uv, bounds, px_range, width, dilation);
    }
    let grow = reach - 0.5;
    let rest = width - grow;
    var dilated = dilated_at(uv, bounds, px_range, grow, dilation);
    for (var i = 0; i < 16; i = i + 1) {
        let tap = uv + outline_directions[i] * rest * uv_per_px;
        dilated = max(dilated, dilated_at(tap, bounds, px_range, grow, dilation));
    }
    return dilated;
}

// The shadow's coverage: the glyph moved by its offset, and blurred by the
// raster lane's 32-tap Vogel disk of `blur` pixels' radius when it has one.
fn shadow_coverage(
    uv: vec2<f32>,
    bounds: vec4<f32>,
    px_range: f32,
    offset: vec2<f32>,
    blur: f32,
    uv_per_px: vec2<f32>,
    dilation: vec2<f32>,
) -> f32 {
    let at = uv - offset;
    if blur < 0.5 {
        return coverage_at(at, bounds, px_range, dilation);
    }
    var sum = 0.0;
    for (var i = 0; i < 32; i = i + 1) {
        let tap = at + vogel_offsets[i] * blur * uv_per_px;
        sum += coverage_at(tap, bounds, px_range, dilation);
    }
    return sum / 32.0;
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
        let local = vertex.position * instance.inst_rect.zw - origin;
        let transformed = transform * local + origin;
        pixel_pos = instance.inst_rect.xy + transformed;
    } else {
        pixel_pos = instance.inst_rect.xy + vertex.position * instance.inst_rect.zw;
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

    let style = glyph_styles[instance.inst_style];
    out.color = style.fill;
    out.paper = style.paper;
    out.outline_color = style.outline_color;
    out.outline_width = style.outline_width;
    out.shadow_color = style.shadow_color;
    out.screen_px_range = screen_px_range;
    out.glyph_uv_bounds = instance.inst_glyph_uv_bounds / atlas_texels.xyxy;
    out.clip_rect = instance.inst_clip_rect;
    out.layer = instance.inst_layer;
    out.shadow_blur = style.shadow_blur;
    out.uv_per_px = (instance.inst_uv.zw - instance.inst_uv.xy)
        / max(instance.inst_rect.zw, vec2<f32>(1e-6)) / atlas_texels;
    // The shadow's offset is in pixels of the glyph as drawn; the fragment
    // stage moves its sample by it in atlas UV.
    out.shadow_offset =
        vec2<f32>(style.shadow_offset_x, style.shadow_offset_y) * out.uv_per_px;
    out.dilation = style.dilation * out.uv_per_px;

    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // Fragment-shader clipping — replaces hardware scissor rects.
    // clip_position.xy is in render-target pixels; adding viewport_offset
    // maps it back to content space, where instance clip rects live.
    // Mirrors the same mapping in text.wgsl.
    let frag = in.clip_position.xy + uniforms.viewport_offset.xy;
    let cr = in.clip_rect;
    if frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w {
        discard;
    }

    // screen_px_range is how many screen pixels the field's range covers;
    // under one, the edge's anti-aliasing would be wider than a pixel.
    let px_range = max(in.screen_px_range, 1.0);
    let fill_alpha = coverage_at(in.uv, in.glyph_uv_bounds, px_range, in.dilation);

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
    if in.outline_width > 0.0 && in.layer != LAYER_SHADOW {
        let dilated = outline_coverage(
            in.uv,
            in.glyph_uv_bounds,
            px_range,
            in.outline_width,
            in.uv_per_px,
            in.dilation,
        );
        ring = max(dilated, fill_alpha) - fill_alpha;
    }
    let ring_alpha = in.outline_color.a * ring;

    // Colours in the target's encoding: on raw UNORM targets the hardware
    // coverage blend runs on encoded bytes, as every platform's text is
    // blended, so the fill mixes with the stroke there too. A target that
    // blends in linear light is given the coverage that stores the same
    // pixel: the ring's against the paper it borders, and the fill's too
    // where no ring lies between them. A shadow is light falling off and
    // keeps its coverage.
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
        let shadow_alpha = shadow_coverage(
            in.uv,
            in.glyph_uv_bounds,
            px_range,
            in.shadow_offset,
            in.shadow_blur,
            in.uv_per_px,
            in.dilation,
        );
        return vec4<f32>(shadow, in.shadow_color.a * shadow_alpha);
    }
    let dw = uniforms.params.z == 1.0;
    if in.layer == LAYER_OUTLINE {
        let ring_cov = select(ring, direct_write_coverage(ring, in.outline_color.rgb), dw);
        let out_a = in.outline_color.a * ring_cov;
        let matched = gamma_matched_coverage(out_a, in.outline_color.rgb, in.paper);
        return vec4<f32>(stroke, select(matched, out_a, raw));
    }
    // The fill completes the partition its ring began. The ring left what
    // lay beneath at (1 - ring_alpha) under stroke at ring_alpha; this alpha
    // and colour, laid over that, leave the fill's share at fill paint and the
    // ring's at stroke. The ring leaves at least the fill's share of the
    // pixel, so alpha stays at or under the fill's own.
    let fill_cov = select(
        fill_alpha,
        direct_write_coverage(fill_alpha, in.color.rgb),
        dw && in.outline_width <= 0.0,
    );
    let alpha = in.color.a * fill_cov / max(1.0 - ring_alpha, 1e-6);
    let matched = gamma_matched_coverage(alpha, in.color.rgb, in.paper);
    let on_paper = !raw && in.outline_width <= 0.0;
    return vec4<f32>(mix(fill, stroke, ring_alpha), select(alpha, matched, on_paper));
}
