// Prelude prepended to every shader module (see `backend::shaders`). wgpu
// compiles each `.wgsl` standalone, so anything two shaders must agree on lives
// here rather than in two copies that drift apart.

// ============================================================================
// Coverage
// ============================================================================
//
// Turning a signed distance into the fraction of a pixel a shape covers. The
// shape math differs per shader — one has a polygon buffer, another only a clip
// rect — so each keeps its own SDF and its own sampling loop, and what is shared
// is the estimator: where the cells sit, how wide each cell's filter is, and
// where the grid stops being worth it. Those are what must not drift, because
// two paths disagreeing by a fraction of a pixel is exactly how a mask-clipped
// corner stops matching the border drawn around it.
//
// A one-pixel box filter of the distance is analytically exact for a straight
// edge but over-counts a convex curved one, which pinches a stroke and lets the
// fill encroach at rounded corners. So near the boundary the pixel is split into
// a uniform grid and each cell contributes its own coverage: curvature is
// resolved at the cell scale, for any shape, with no per-shape math.
//
// Each cell is filtered at *its own* footprint, not the pixel's. The cell
// filters tile the pixel, so a straight edge stays exact at any orientation and
// a grid-aligned one still saturates. (Filtering every cell at the full pixel
// width would blur twice — a 1px ramp, then averaged over the cell spread — and
// desaturates a grid-aligned edge to byte 225. Hard inside/outside tests avoid
// that but quantise coverage to 1/N^2, and a staircase that coarse bands along a
// shallow edge and shifts under any resampling.)

const COVERAGE_CELLS: i32 = 3;
const COVERAGE_CELL_COUNT: i32 = 9; // COVERAGE_CELLS squared

// Centre of cell `i`, in pixels: -(1/2 - 1/2N) to +(1/2 - 1/2N) on each axis.
fn coverage_cell_offset(i: i32) -> vec2<f32> {
    let cell = vec2<f32>(f32(i % COVERAGE_CELLS), f32(i / COVERAGE_CELLS));
    return (cell + 0.5) / f32(COVERAGE_CELLS) - 0.5;
}

// Coverage of one cell, from the distance at its centre. `px` is the distance
// step across one whole pixel, so the cell spans `px / COVERAGE_CELLS`.
fn coverage_cell_area(d: f32, px: f32) -> f32 {
    return clamp(0.5 - d / (px / f32(COVERAGE_CELLS)), 0.0, 1.0);
}

// Coverage from a single sample at the pixel centre. Exact wherever the boundary
// is straight, and away from the edge coverage is flat, so this is what the grid
// would converge to anyway.
fn coverage_single(d: f32, px: f32) -> f32 {
    return clamp(0.5 - d / px, 0.0, 1.0);
}

// Whether this fragment is near enough the boundary for the grid to be worth
// evaluating; outside the band `coverage_single` is already exact.
fn coverage_needs_grid(d: f32, px: f32) -> bool {
    return abs(d) <= 2.0 * px;
}

// ============================================================================
// Glyph coverage
// ============================================================================
//
// A raster glyph is rasterized at the size it is drawn, so drawn untransformed
// on the pixel grid, every pixel's sample point lands on a texel centre and the
// pixel must show that texel's coverage exactly. Through a linear filter it
// does so only to the sampler's precision: the sample point reaches the
// fragment through the target's size and the quad's interpolation a few ulps
// off the centre, by an amount that differs between targets (a texture cut to
// fit a device and a full one). A texture unit weighs subtexel positions with
// about 8 bits and rounds that away; a sampler with full float weights
// (llvmpipe's) keeps it, and an edge pixel on a rounding boundary moves a
// level. So wherever the sample point is on a texel centre, the glyph shaders
// read the texel itself. The test is the sample point, not how the quad was
// placed, because a target may map content to its pixels at any scale (a
// downsampled capture, a zoomed subtree) that the vertex stage cannot see.

// How far a sample point may sit from a texel centre and still read that texel,
// in texels. Inside the 1/512 texel within which a texture unit with 8
// subtexel bits rounds a sample onto the centre (4 bits, the Vulkan minimum,
// round coarser still), so wherever this reads the texel, a GPU's filter
// returns the same one; far outside the float error of the sample point of a
// glyph drawn texel for pixel, a few ulps of a position within one glyph.
const TEXEL_CENTRE_TOLERANCE: f32 = 0.0009765625; // 1/1024

// Clamped integer atlas coordinates for the texel at `texel_pos` inside `rect`
// (u0, v0, u1, v1, whole texels). Callers pass this directly to `textureLoad`
// on their module-scope atlas binding rather than passing `texture_2d<f32>` as
// a function parameter — Naga's SPIR-V backend emits `OpFunctionParameter` for
// texture arguments, which crashes Arm Mali's Vulkan compiler (`libGLES_mali.so`
// `spir2lir::image_addr_is_yuv` null dereference on Pixel 9 Pro).
fn glyph_texel_coord(rect: vec4<f32>, texel_pos: vec2<f32>) -> vec2<i32> {
    return vec2<i32>(clamp(rect.xy + floor(texel_pos), rect.xy, rect.zw - 1.0));
}

// A glyph's coverage at `texel_pos`, the sample point in texels from the corner
// of the glyph's atlas rect `rect` (u0, v0, u1, v1, whole texels). On a texel
// centre, `texel_alpha` (loaded by the caller at `glyph_texel_coord`), or 0
// outside the rect; elsewhere `filtered`, the caller's linear sample at the
// same point (textureSample has to stay in uniform control flow, so the caller
// takes it unconditionally).
fn glyph_coverage(rect: vec4<f32>, texel_pos: vec2<f32>, texel_alpha: f32, filtered: f32) -> f32 {
    let centred = all(abs(fract(texel_pos) - 0.5) <= vec2<f32>(TEXEL_CENTRE_TOLERANCE));
    let inside = all(texel_pos >= vec2<f32>(0.0)) && all(texel_pos < rect.zw - rect.xy);
    let exact = select(0.0, texel_alpha, inside);
    return select(filtered, exact, centred);
}

// RGBA counterpart to `glyph_coverage` for colour glyph atlases.
fn glyph_coverage_rgba(
    rect: vec4<f32>,
    texel_pos: vec2<f32>,
    texel_color: vec4<f32>,
    filtered: vec4<f32>,
) -> vec4<f32> {
    let centred = all(abs(fract(texel_pos) - 0.5) <= vec2<f32>(TEXEL_CENTRE_TOLERANCE));
    let inside = all(texel_pos >= vec2<f32>(0.0)) && all(texel_pos < rect.zw - rect.xy);
    let exact = select(vec4<f32>(0.0), texel_color, inside);
    return select(filtered, exact, centred);
}

// Where corner `t` (0 to 1 across the quad's atlas rect of `texels`) of a
// glyph quad lands, in the same 0-to-1 measure. A glyph not drawn texel for
// pixel (`resampled`: transformed, or stretched from its texels) is
// reconstructed by the filter, which reaches half a texel past its rect on
// every side; the quad grows that far, or its edges, off the pixel grid, cut
// the glyph's anti-aliasing. The atlas keeps a blank gutter a texel wide
// around every glyph, so the reach reads nothing of a neighbour.
fn glyph_quad_corner(t: vec2<f32>, texels: vec2<f32>, resampled: bool) -> vec2<f32> {
    let reach = select(vec2<f32>(0.0), 0.5 / max(texels, vec2<f32>(1.0)), resampled);
    return t * (1.0 + 2.0 * reach) - reach;
}

// ============================================================================
// Text on a target that blends in linear light
// ============================================================================
//
// A glyph's edge pixels are part ink and part paper. Every platform's text
// mixes the two as encoded sRGB values; a target that blends in linear light
// mixes them as light, which thins dark text and thickens light text. The
// glyph shaders blend there with the coverage that stores what the encoded
// mix would have. `math::text_blend` states the same function and tests it.

// sRGB encode and decode (IEC 61966-2-1) of colours in 0 to 1.
fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    let low = c * 12.92;
    let high = 1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(high, low, c <= vec3<f32>(0.0031308));
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return srgb_decode(c);
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return srgb_encode(c);
}

// Linear BT.709 (extended linear sRGB) to linear Display P3 (D65 white point).
// Mirrors `math::color_gamut::SRGB_TO_DISPLAY_P3` (WGSL mat3x3 is column-major).
fn linear_srgb_to_display_p3(c: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        vec3<f32>(0.82246197, 0.03319420, 0.01708263),
        vec3<f32>(0.17753803, 0.96680580, 0.07239744),
        vec3<f32>(0.0, 0.0, 0.91051993),
    );
    return m * c;
}

// Linear Display P3 to linear BT.709 (extended linear sRGB).
// Mirrors `math::color_gamut::DISPLAY_P3_TO_SRGB` (WGSL mat3x3 is column-major).
fn display_p3_to_linear_srgb(c: vec3<f32>) -> vec3<f32> {
    let m = mat3x3<f32>(
        vec3<f32>(1.22494018, -0.04205695, -0.01963755),
        vec3<f32>(-0.22494018, 1.04205695, -0.07863605),
        vec3<f32>(0.0, 0.0, 1.09827360),
    );
    return m * c;
}

// Unpremultiply guard: floor for the `rgb / a` divide so a near-zero alpha can't
// blow up. The multiply back by alpha suppresses any error at tiny alpha, so the
// exact value is not load-bearing.
const EPSILON: f32 = 1e-5;

// Premultiplied linear colour to what a browser's layer holds: the straight
// colour encoded, then scaled by alpha. Encoding the premultiplied value
// instead would read a translucent white as an opaque grey.
fn encode_premultiplied(c: vec4<f32>) -> vec4<f32> {
    let straight = max(c.rgb / max(c.a, EPSILON), vec3<f32>(0.0));
    return vec4<f32>(linear_to_srgb(straight) * c.a, c.a);
}

// The inverse of `encode_premultiplied`.
fn decode_premultiplied(c: vec4<f32>) -> vec4<f32> {
    let straight = max(c.rgb / max(c.a, EPSILON), vec3<f32>(0.0));
    return vec4<f32>(srgb_to_linear(straight) * c.a, c.a);
}

// How much each linear channel contributes to luminance (Rec. 709).
const LUMINANCE_SHARE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, LUMINANCE_SHARE);
}

// The coverage whose blend in linear light comes nearest the colour that
// `coverage` of `ink` over `paper` gives when their encoded values are
// blended; both colours linear, read clamped to 0 to 1. Exact between greys;
// between colours, the nearest point on the line from paper to ink, each
// channel weighed by its share of luminance. `paper.a` is how much of the
// correction to apply: 1 for a paper that is known, less for one assumed
// from the ink. An ink the colour of its paper keeps its coverage.
fn gamma_matched_coverage_preencoded(
    coverage: f32,
    ink: vec3<f32>,
    paper: vec4<f32>,
    ink_srgb: vec3<f32>,
    paper_srgb: vec3<f32>,
) -> f32 {
    if coverage <= 0.0 || coverage >= 1.0 || paper.a <= 0.0 {
        return coverage;
    }
    let ink_linear = clamp(ink, vec3<f32>(0.0), vec3<f32>(1.0));
    let paper_linear = clamp(paper.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let mixed = mix(paper_srgb, ink_srgb, coverage);
    let line = ink_linear - paper_linear;
    let weighed = LUMINANCE_SHARE * line;
    let length = dot(weighed, line);
    let along = dot(weighed, srgb_decode(mixed) - paper_linear);
    let matched = clamp(along / max(length, 1e-12), 0.0, 1.0);
    return mix(coverage, select(coverage, matched, length > 0.0), paper.a);
}

fn gamma_matched_coverage(coverage: f32, ink: vec3<f32>, paper: vec4<f32>) -> f32 {
    if coverage <= 0.0 || coverage >= 1.0 || paper.a <= 0.0 {
        return coverage;
    }
    let ink_linear = clamp(ink, vec3<f32>(0.0), vec3<f32>(1.0));
    let paper_linear = clamp(paper.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    return gamma_matched_coverage_preencoded(
        coverage,
        ink_linear,
        paper,
        srgb_encode(ink_linear),
        srgb_encode(paper_linear),
    );
}

// DirectWrite's grayscale contrast enhancement (1.0) and gamma-1.8 alpha
// correction on `coverage` drawn in linear RGB `ink`. Mirrors
// `math::text_blend::direct_write_coverage`.
fn direct_write_coverage(coverage: f32, ink: vec3<f32>) -> f32 {
    let a0 = clamp(coverage, 0.0, 1.0);
    let ink_srgb = srgb_encode(clamp(ink, vec3<f32>(0.0), vec3<f32>(1.0)));
    let luma = dot(ink_srgb, vec3<f32>(0.30, 0.59, 0.11));
    let k = clamp((0.75 - luma) * 4.0, 0.0, 1.0);
    let a = a0 * (k + 1.0) / (a0 * k + 1.0);
    let f = dot(ink_srgb, vec3<f32>(0.25, 0.50, 0.25));
    return clamp(a + a * (1.0 - a) * (-0.808 * a + 1.551 * f - 0.378), 0.0, 1.0);
}

// ============================================================================
// Glyph style rows
// ============================================================================
//
// What a run of outlined or distance-field glyphs shares, stored once: each
// instance names its row of the frame's table. Matches Rust `GlyphStyle`
// (80 bytes); its lengths are in target pixels. Scalars, not a vec2: a
// storage buffer aligns vectors as Rust does not.
struct GlyphStyle {
    fill: vec4<f32>,
    outline_color: vec4<f32>,
    shadow_color: vec4<f32>,
    // [r, g, b, strength], linear (see gamma_matched_coverage).
    paper: vec4<f32>,
    shadow_offset_x: f32,
    shadow_offset_y: f32,
    shadow_blur: f32,
    outline_width: f32,
    // How far a distance-field glyph's edges move outward, in pixels.
    dilation: f32,
}

// ============================================================================
// Vertex, NDC, and clip helpers
// ============================================================================

// Full-screen triangle covering clip space in 3 vertices.
// Returns (ndc_x, ndc_y, uv_x, uv_y) with y-down UV ((0,0) top-left).
fn fullscreen_triangle_pos_uv(vertex_index: u32) -> vec4<f32> {
    let x = f32(i32(vertex_index) / 2) * 4.0 - 1.0;
    let y = f32(i32(vertex_index) % 2) * 4.0 - 1.0;
    return vec4<f32>(x, y, (x + 1.0) * 0.5, (1.0 - y) * 0.5);
}

// Convert target-local pixel coordinates (y-down) to clip-space NDC (y-up).
fn pixel_to_ndc(view_pos: vec2<f32>, viewport_size: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        (view_pos.x / viewport_size.x) * 2.0 - 1.0,
        1.0 - (view_pos.y / viewport_size.y) * 2.0,
    );
}

// Floor for the projective w of a perspective-transformed vertex (w = 1 - z/d).
// Caps magnification at 20x and keeps geometry that reaches or crosses the
// camera plane saturated instead of inverting or producing NaN.
const MIN_PERSPECTIVE_W: f32 = 0.05;

// 3D planar transform + perspective camera (64 bytes, 4 x vec4<f32>).
// Mirrors Rust `math::transform3d::PlaneTransform3D`.
// Maps a 2D point (lx, ly) on a planar surface (in target physical pixels) to
// 3D world space: P = p0.xyz + lx * ux.xyz + ly * uy.xyz, then projects through
// camera = [distance, vanishing_x, vanishing_y, enabled].
struct PlaneTransform3D {
    ux: vec4<f32>,
    uy: vec4<f32>,
    p0: vec4<f32>,
    camera: vec4<f32>,
}

// Projects a 2D pixel position through `plane` (when `plane.camera.w > 0.5`)
// into clip space with true projective w for perspective-correct interpolation.
// When `plane.camera.w <= 0.5`, reduces to standard orthographic 2D NDC.
fn project_plane_3d_clip(
    pixel_pos: vec2<f32>,
    z_index: f32,
    viewport_offset: vec2<f32>,
    viewport_size: vec2<f32>,
    plane: PlaneTransform3D,
) -> vec4<f32> {
    if plane.camera.w <= 0.5 {
        let ndc = pixel_to_ndc(pixel_pos - viewport_offset, viewport_size);
        return vec4<f32>(ndc, z_index, 1.0);
    }
    let world_3d = plane.p0.xyz + pixel_pos.x * plane.ux.xyz + pixel_pos.y * plane.uy.xyz;
    let ndc = pixel_to_ndc(world_3d.xy - viewport_offset, viewport_size);
    var clip = vec4<f32>(ndc, z_index, 1.0);
    if plane.camera.x > 0.0 {
        let w = max(1.0 - world_3d.z / plane.camera.x, MIN_PERSPECTIVE_W);
        let v = pixel_to_ndc(plane.camera.yz - viewport_offset, viewport_size);
        clip = vec4<f32>(clip.xy + v * (w - 1.0), clip.z * w, w);
    }
    return clip;
}

// Whether a content-space fragment coordinate lies outside clip rect [x, y, w, h].
fn outside_clip_rect(frag: vec2<f32>, cr: vec4<f32>) -> bool {
    return frag.x < cr.x || frag.x >= cr.x + cr.z || frag.y < cr.y || frag.y >= cr.y + cr.w;
}

// Whether a glyph's [skew_x, rotation, scale_x, scale_y] carries a non-identity transform.
fn glyph_has_transform(transform_params: vec4<f32>) -> bool {
    let scale_x = select(transform_params.z, 1.0, transform_params.z == 0.0);
    let scale_y = select(transform_params.w, 1.0, transform_params.w == 0.0);
    return abs(transform_params.x) > 0.001 || abs(transform_params.y) > 0.001 ||
           abs(scale_x - 1.0) > 0.001 || abs(scale_y - 1.0) > 0.001;
}

// Position of a glyph quad corner in content pixels after scale -> shear -> rotate around `origin`.
fn glyph_transform_pos(
    pos: vec2<f32>,
    size: vec2<f32>,
    corner: vec2<f32>,
    transform_params: vec4<f32>,
    origin: vec2<f32>,
) -> vec2<f32> {
    if !glyph_has_transform(transform_params) {
        return pos + corner * size;
    }
    let skew_x = transform_params.x;
    let rotation = transform_params.y;
    let scale = vec2<f32>(
        select(transform_params.z, 1.0, transform_params.z == 0.0),
        select(transform_params.w, 1.0, transform_params.w == 0.0),
    );
    let cos_r = cos(rotation);
    let sin_r = sin(rotation);
    let scale_mat = mat2x2<f32>(vec2<f32>(scale.x, 0.0), vec2<f32>(0.0, scale.y));
    let rot = mat2x2<f32>(vec2<f32>(cos_r, sin_r), vec2<f32>(-sin_r, cos_r));
    let shear = mat2x2<f32>(vec2<f32>(1.0, 0.0), vec2<f32>(skew_x, 1.0));
    let mat = rot * shear * scale_mat;
    let local = corner * size - origin;
    return pos + mat * local + origin;
}

// ============================================================================
// Shape SDFs & Polygon unpacking
// ============================================================================

// 48-byte shape record indexed by polygon_id. Mirrors Rust `PolygonRecord`.
// - Polygon (2):  first_vertex, vertex_count into polygon_vertices ([x, y, radius, 0]);
//                 flags bit 0 = has non-zero per-vertex corner radii.
// - Line (3):     params0 = [start.x, start.y, end.x, end.y],
//                 params1 = [cap_style, dash, gap, offset], scalar = thickness_px.
// - Arc (4):      params0 = [start_angle, sweep_angle, inner_radius, outer_radius],
//                 params1.x = round_caps.
// - Polyline (5): params0 = [width_px, miter_limit, 0, 0],
//                 first_vertex, vertex_count into polygon_vertices ([x, y, 0, 0]);
//                 flags = join style (0 = Miter, 1 = Round, 2 = Bevel).
struct PolygonRecord {
    params0: vec4<f32>,
    params1: vec4<f32>,
    first_vertex: u32,
    vertex_count: u32,
    flags: u32,
    scalar: f32,
}

// Signed distance to one unbounded rounded-corner region: the intersection
// of a corner's two edge half-planes, with the corner cut to its circle.
// corner_sign is the corner's outward direction (top-left = (-1, -1)).
// Folding p by the corner's own signs — rather than abs(p) — keeps the
// formula exact past the box midlines, where an over-half arc reaches.
fn sd_rounded_corner(p: vec2<f32>, b: vec2<f32>, corner_sign: vec2<f32>, r: f32) -> f32 {
    let q = corner_sign * p - b + vec2<f32>(r);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r;
}

// Signed distance function for a rounded rectangle.
// p: point relative to rectangle center, b: half-size, r: [tl, tr, br, bl].
// Radii are expected CSS-normalized (adjacent radii never oversubscribe an
// edge — math::normalize_corner_radii). A single radius may still legally
// reach the full box dimension, so arcs can cross the midlines.
fn sd_rounded_box(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    let max_radius = max(max(r.x, r.y), max(r.z, r.w));
    if max_radius <= min(b.x, b.y) {
        var radii = r;
        if p.x > 0.0 {
            radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z);
        }
        if p.y > 0.0 {
            radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x);
        }
        let radius = radii.x;

        let q = abs(p) - b + vec2<f32>(radius);
        return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - radius;
    }

    // Over-half arcs cross a midline; intersect all four rounded-corner regions.
    let d_tl = sd_rounded_corner(p, b, vec2<f32>(-1.0, -1.0), r.x);
    let d_tr = sd_rounded_corner(p, b, vec2<f32>(1.0, -1.0), r.y);
    let d_br = sd_rounded_corner(p, b, vec2<f32>(1.0, 1.0), r.z);
    let d_bl = sd_rounded_corner(p, b, vec2<f32>(-1.0, 1.0), r.w);
    return max(max(d_tl, d_tr), max(d_br, d_bl));
}

// Iñigo Quilez's cubic smooth-corner SDF in normalized rotated UV space.
// Curve c(t) = (t^3 - 3t^2 + 2) / 3, t in [0, 1], C^2 at both endpoints.
fn sdf_corner_cubic(uv: vec2<f32>) -> f32 {
    var ta: f32 = 0.0;
    var tb: f32 = 1.0;
    for (var i: i32 = 0; i < 12; i = i + 1) {
        let t = 0.5 * (ta + tb);
        let c = (t * t * (t - 3.0) + 2.0) / 3.0;
        let dc = t * (t - 2.0);
        let y = (uv.x - t) + (uv.y - c) * dc;
        if y > 0.0 { ta = t; } else { tb = t; }
    }
    let ca = (ta * ta * (ta - 3.0) + 2.0) / 3.0;
    let cb = (tb * tb * (tb - 3.0) + 2.0) / 3.0;
    let qa = vec2<f32>(ta, ca);
    let qb = vec2<f32>(tb, cb);
    let pa = uv - qa;
    let di = qb - qa;
    let denom = max(dot(di, di), 1e-20);
    let h = clamp(dot(pa, di) / denom, 0.0, 1.0);
    return length(pa - di * h) * sign(pa.y * di.x - pa.x * di.y);
}

// Signed distance function for a smoothed rounded rectangle (G2-continuous squircle).
// smoothing: 0.0 = circular arc, 0.6 = continuous squircle, 1.0 = max smoothness.
fn sd_rounded_box_smooth(
    p: vec2<f32>,
    b: vec2<f32>,
    r: vec4<f32>,
    smoothing: f32
) -> f32 {
    if smoothing <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    var radii = r;
    if p.x > 0.0 {
        radii = vec4<f32>(radii.y, radii.x, radii.w, radii.z);
    }
    if p.y > 0.0 {
        radii = vec4<f32>(radii.w, radii.z, radii.y, radii.x);
    }
    let radius = radii.x;

    if radius <= 0.0 {
        return sd_rounded_box(p, b, r);
    }

    let edge_extension = 1.0 + smoothing * 0.88;
    let half_min = min(b.x, b.y);
    let R = min(radius * edge_extension, max(half_min, 1e-4));

    let q = abs(p) - b + vec2<f32>(R);

    if min(q.x, q.y) < 0.0 {
        return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - R;
    }

    let uv = vec2<f32>(abs(q.x - q.y), q.x + q.y - R) / R;
    let d_uv = sdf_corner_cubic(uv);
    return d_uv * R * 0.70710677;
}

// Exact signed distance for an ellipse with half-axes `ab`.
fn sd_ellipse(p: vec2<f32>, ab: vec2<f32>) -> f32 {
    if ab.x <= 0.0 || ab.y <= 0.0 {
        return length(p);
    }
    if ab.x == ab.y {
        return length(p) - ab.x;
    }

    // Eight Newton steps hold error under 1e-4 px from aspect 1 to 300.
    let q = abs(p);
    let start = ab * (q - ab);
    var cs = normalize(select(vec2<f32>(1.0, 0.01), vec2<f32>(0.01, 1.0), start.x < start.y));
    for (var i = 0; i < 8; i = i + 1) {
        let u = ab * cs;
        let v = ab * vec2<f32>(-cs.y, cs.x);
        let along = dot(q - u, v);
        let reach = dot(q - u, u) + dot(v, v);
        let across = sqrt(max(reach * reach - along * along, 0.0));
        cs = vec2<f32>(cs.x * across - cs.y * along, cs.y * across + cs.x * along) / reach;
    }
    let distance = length(q - ab * cs);
    return select(-distance, distance, dot(q / ab, q / ab) > 1.0);
}

// Per-vertex circular-corner rounding contribution for a polygon vertex.
// Returns `-1e10` when `p` is outside the corner arc wedge or the corner is
// sharp/degenerate; callers fold with `base_dist = max(base_dist, ...)`.
fn polygon_corner_arc_dist(
    p: vec2<f32>,
    v_prev: vec2<f32>,
    v_curr: vec2<f32>,
    v_next: vec2<f32>,
    r_prev: f32,
    r_curr: f32,
    r_next: f32,
) -> f32 {
    if r_curr <= 0.0 {
        return -1e10;
    }

    let dp = v_prev - v_curr;
    let dn = v_next - v_curr;
    let lp = length(dp);
    let ln = length(dn);
    if lp < 1e-6 || ln < 1e-6 {
        return -1e10;
    }
    let dp_n = dp / lp;
    let dn_n = dn / ln;

    let cos_theta = dot(dp_n, dn_n);
    let sin_half = sqrt(max((1.0 - cos_theta) * 0.5, 0.0));
    if sin_half < 1e-4 {
        return -1e10;
    }
    let cos_half = sqrt(max((1.0 + cos_theta) * 0.5, 1e-12));

    // Split each edge proportionally to its endpoints' radii so tangent points never overlap.
    let rp = max(r_prev, 0.0);
    let rn = max(r_next, 0.0);
    let share_p = select(lp * 0.5, lp * r_curr / (r_curr + rp), r_curr + rp > 0.0);
    let share_n = select(ln * 0.5, ln * r_curr / (r_curr + rn), r_curr + rn > 0.0);
    let max_tangent = min(share_p, share_n);
    let ri = min(r_curr, max_tangent * sin_half / cos_half);

    let bis = dp_n + dn_n;
    let bis_len = length(bis);
    if bis_len < 1e-6 {
        return -1e10;
    }
    let offset = ri / sin_half;
    let center = v_curr + (bis / bis_len) * offset;
    let tangent_offset = ri * cos_half / sin_half;

    let w = p - v_curr;
    let proj_prev = dot(w, dp_n);
    let proj_next = dot(w, dn_n);

    if proj_prev < tangent_offset && proj_next < tangent_offset {
        return length(p - center) - ri;
    }
    return -1e10;
}

// Flat-capped polyline segment SDF from `a` to `b` with half stroke width `half_width`.
// Mirror of `lumina::math::sdf::sd_polyline_segment`.
fn sd_polyline_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, half_width: f32) -> f32 {
    let ab = b - a;
    let len = length(ab);
    if len < 1e-6 {
        return 1e10;
    }
    let t = ab / len;
    let n = vec2<f32>(-t.y, t.x);
    let m = p - 0.5 * (a + b);
    let q = vec2<f32>(abs(dot(m, t)) - 0.5 * len, abs(dot(m, n)) - half_width);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0)));
}

// Analytical polyline corner join SDF at vertex `v` connecting `t_in` (length `len_in`)
// to `t_out` (length `len_out`). join: 0 = Miter, 1 = Round, 2 = Bevel.
// Mirror of `lumina::math::sdf::sd_polyline_join`.
fn sd_polyline_join(
    p: vec2<f32>,
    v: vec2<f32>,
    t_in: vec2<f32>,
    len_in: f32,
    t_out: vec2<f32>,
    len_out: f32,
    half_width: f32,
    join: u32,
    miter_limit: f32,
) -> f32 {
    let w = p - v;
    let d_back = max(-dot(w, t_in) - len_in, dot(w, t_out) - len_out);

    let cross = t_in.x * t_out.y - t_in.y * t_out.x;
    let dot_t = clamp(dot(t_in, t_out), -1.0, 1.0);

    if abs(cross) < 1e-5 && dot_t >= 0.0 {
        return 1e10;
    }

    if join == 1u {
        return max(length(w) - half_width, d_back);
    }

    let cos_half = sqrt(max((1.0 + dot_t) * 0.5, 0.0));
    if cos_half < 1e-4 {
        return 1e10;
    }

    let s = select(-1.0, 1.0, cross >= 0.0);
    let u_in = vec2<f32>(s * t_in.y, -s * t_in.x);
    let u_out = vec2<f32>(s * t_out.y, -s * t_out.x);

    let b_raw = u_in + u_out;
    let b_len = length(b_raw);
    if b_len < 1e-6 {
        return 1e10;
    }
    let b = b_raw / b_len;

    let w_u_in = dot(w, u_in);
    let w_u_out = dot(w, u_out);
    let d1 = w_u_in - half_width;
    let d2 = w_u_out - half_width;
    let d_bounds = max(max(-w_u_in - half_width, -w_u_out - half_width), d_back);

    if join == 0u && (1.0 / cos_half) <= miter_limit {
        let d_planes = max(max(d1, d2), d_bounds);
        if d_planes <= 0.0 {
            return d_planes;
        }
        let q = w - b * (half_width / cos_half);
        if -dot(q, t_in) <= 0.0 && dot(q, t_out) <= 0.0 {
            return max(length(q), d_planes);
        }
        return d_planes;
    }

    let c_bevel = half_width * cos_half;
    let d_b = dot(w, b) - c_bevel;
    let d_planes = max(max(max(d1, d2), d_b), d_bounds);
    if d_planes <= 0.0 {
        return d_planes;
    }
    let a_pt = u_in * half_width;
    let b_pt = u_out * half_width;
    let ab = b_pt - a_pt;
    let wa = w - a_pt;
    let ab_len2 = dot(ab, ab);
    let t = select(0.0, clamp(dot(wa, ab) / ab_len2, 0.0, 1.0), ab_len2 > 1e-12);
    let d_bevel_seg = length(wa - ab * t);
    return max(d_bevel_seg, d_planes);
}

// ============================================================================
// Vector Path Helpers (Quadratic Bézier SDF, Winding, Caps, Dashes)
// ============================================================================
//
// Pure geometry helpers shared between `sdf.wgsl` and `material.wgsl` and
// mirrored 1:1 in `lumina::math::path_sdf`.

const SEG_FLAG_QUAD: u32 = 1u;
const SEG_FLAG_CONTOUR_START: u32 = 2u;
const SEG_FLAG_CONTOUR_END: u32 = 4u;
const SEG_FLAG_CONTOUR_CLOSED: u32 = 8u;

fn dist_sq_aabb(p: vec2<f32>, min_pt: vec2<f32>, max_pt: vec2<f32>) -> f32 {
    let d = max(max(min_pt - p, p - max_pt), vec2<f32>(0.0));
    return dot(d, d);
}

fn cbrt_signed(x: f32) -> f32 {
    let ax = abs(x);
    return select(0.0, sign(x) * pow(max(ax, 1e-30), 1.0 / 3.0), ax > 0.0);
}

// Minimum squared distance and closest parameter `t` in [0, 1] from `p` to
// line segment `a -> b`. Mirror of `math::path_sdf::sd_segment_dist_t`.
fn sd_segment_dist_t(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> vec2<f32> {
    let pa = p - a;
    let ba = b - a;
    let ba2 = dot(ba, ba);
    let t = select(0.0, clamp(dot(pa, ba) / ba2, 0.0, 1.0), ba2 > 1e-12);
    let r = pa - ba * t;
    return vec2<f32>(dot(r, r), t);
}

// Minimum squared distance and closest parameter `t` in [0, 1] from `p` to
// quadratic Bézier `(a, b, c)` via closed-form depressed cubic roots.
// Mirror of `math::path_sdf::sd_quad_bezier_dist_t`.
fn sd_quad_bezier_dist_t(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> vec2<f32> {
    let av = b - a;
    let bv = a - 2.0 * b + c;
    let bb = dot(bv, bv);
    let chord = c - a;
    let chord2 = dot(chord, chord);
    if bb < 1e-7 * max(chord2, 1.0) {
        return sd_segment_dist_t(p, a, c);
    }

    let cv = av * 2.0;
    let dv = a - p;

    let kk = 1.0 / bb;
    let kx = kk * dot(av, bv);
    let ky = kk * (2.0 * dot(av, av) + dot(dv, bv)) / 3.0;
    let kz = kk * dot(dv, av);

    let p_c = ky - kx * kx;
    let p3 = p_c * p_c * p_c;
    let q_c = kx * (2.0 * kx * kx - 3.0 * ky) + kz;
    let h = q_c * q_c + 4.0 * p3;

    if h >= 0.0 {
        let sh = sqrt(h);
        let x0 = (sh - q_c) * 0.5;
        let x1 = (-sh - q_c) * 0.5;
        let t = clamp(cbrt_signed(x0) + cbrt_signed(x1) - kx, 0.0, 1.0);
        let q = dv + (cv + bv * t) * t;
        return vec2<f32>(dot(q, q), t);
    }

    let z = sqrt(max(-p_c, 0.0));
    let denom = p_c * z * 2.0;
    let v = select(0.0, acos(clamp(q_c / denom, -1.0, 1.0)) / 3.0, abs(denom) > 1e-12);
    let m = cos(v);
    let n = sin(v) * 1.7320508;
    let t0 = clamp((m + m) * z - kx, 0.0, 1.0);
    let t1 = clamp((-n - m) * z - kx, 0.0, 1.0);
    let q0 = dv + (cv + bv * t0) * t0;
    let q1 = dv + (cv + bv * t1) * t1;
    let d0 = dot(q0, q0);
    let d1 = dot(q1, q1);
    return select(vec2<f32>(d1, t1), vec2<f32>(d0, t0), d0 <= d1);
}

// Exact horizontal-ray (+x) winding contribution of quadratic Bézier `(a, b, c)`
// relative to `p` using 3-bit vertical half-space classification and Citardauq
// root stabilization. Mirror of `math::path_sdf::quad_bezier_winding`.
fn quad_bezier_winding(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> i32 {
    let p0 = a - p;
    let p1 = b - p;
    let p2 = c - p;

    let code = select(0u, 1u, p0.y > 0.0)
        | select(0u, 2u, p1.y > 0.0)
        | select(0u, 4u, p2.y > 0.0);
    if code == 0u || code == 7u {
        return 0;
    }

    let ay = p0.y - 2.0 * p1.y + p2.y;
    let by = p0.y - p1.y;
    let cy = p0.y;

    let disc = by * by - ay * cy;
    if disc < 0.0 {
        return 0;
    }
    let s = sqrt(disc);

    var t1 = 0.0;
    var t2 = 0.0;
    if by >= 0.0 {
        let q = by + s;
        t1 = select(0.0, cy / q, q > 1e-12);
        t2 = select(0.0, q / ay, abs(ay) > 1e-12);
    } else {
        let q = by - s;
        t1 = select(0.0, q / ay, abs(ay) > 1e-12);
        t2 = select(0.0, cy / q, abs(q) > 1e-12);
    }

    let ax = p0.x - 2.0 * p1.x + p2.x;
    let bx = p1.x - p0.x;

    let use_t1 = (code == 1u) || (code == 2u) || (code == 3u) || (code == 5u);
    let use_t2 = (code == 2u) || (code == 4u) || (code == 5u) || (code == 6u);

    var w = 0;
    if use_t1 {
        let x1 = (ax * t1 + 2.0 * bx) * t1 + p0.x;
        if x1 > 0.0 {
            w = w - 1;
        }
    }
    if use_t2 {
        let x2 = (ax * t2 + 2.0 * bx) * t2 + p0.x;
        if x2 > 0.0 {
            w = w + 1;
        }
    }
    return w;
}

// 3-point Gauss-Legendre arc length of quadratic Bézier `(a, b, c)` over [0, t_end].
// Mirror of `math::path_sdf::quad_bezier_arc_length`.
fn quad_bezier_arc_length(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, t_end: f32) -> f32 {
    if t_end <= 0.0 {
        return 0.0;
    }
    let ab = b - a;
    let d2 = a - 2.0 * b + c;
    let half = 0.5 * t_end;
    let off = half * 0.7745967;
    let u0 = half - off;
    let u1 = half;
    let u2 = half + off;
    let s0 = length(2.0 * (ab + d2 * u0));
    let s1 = length(2.0 * (ab + d2 * u1));
    let s2 = length(2.0 * (ab + d2 * u2));
    return half * ((5.0 / 9.0) * s0 + (8.0 / 9.0) * s1 + (5.0 / 9.0) * s2);
}

// Unit start (xy) and end (zw) tangents for segment `(a, b, c)`.
fn path_segment_tangents(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, is_quad: bool) -> vec4<f32> {
    let chord = c - a;
    let chord_len = length(chord);
    let fallback = select(vec2<f32>(1.0, 0.0), chord / max(chord_len, 1e-6), chord_len > 1e-6);
    if !is_quad {
        return vec4<f32>(fallback, fallback);
    }
    let s0 = b - a;
    let l0 = length(s0);
    let t_start = select(fallback, s0 / max(l0, 1e-6), l0 > 1e-6);
    let s1 = c - b;
    let l1 = length(s1);
    let t_end = select(fallback, s1 / max(l1, 1e-6), l1 > 1e-6);
    return vec4<f32>(t_start, t_end);
}

// Line segment stroke SDF where each end is independently flat or round.
// Mirror of `math::path_sdf::sd_line_capped`.
fn sd_line_capped(
    p: vec2<f32>,
    a: vec2<f32>,
    b: vec2<f32>,
    half_width: f32,
    flat_start: bool,
    flat_end: bool,
) -> f32 {
    if flat_start && flat_end {
        return sd_polyline_segment(p, a, b, half_width);
    }
    if !flat_start && !flat_end {
        return sqrt(sd_segment_dist_t(p, a, b).x) - half_width;
    }
    let ab = b - a;
    let len = length(ab);
    if len < 1e-6 {
        return 1e10;
    }
    let t = ab / len;
    let n = vec2<f32>(-t.y, t.x);
    let w = p - a;
    let u = dot(w, t);
    let v = abs(dot(w, n));

    if !flat_start && u < 0.0 {
        return length(vec2<f32>(u, v)) - half_width;
    }
    if !flat_end && u > len {
        return length(vec2<f32>(u - len, v)) - half_width;
    }
    var qx = 0.0;
    if flat_start && u < 0.0 {
        qx = -u;
    } else if flat_end && u > len {
        qx = u - len;
    } else {
        let ds = select(-1e10, -u, flat_start);
        let de = select(-1e10, u - len, flat_end);
        qx = max(ds, de);
    }
    let qy = v - half_width;
    return min(max(qx, qy), 0.0) + length(max(vec2<f32>(qx, qy), vec2<f32>(0.0)));
}

// Local flat cut at a quadratic Bézier endpoint with outward tangent `out_t`.
fn apply_quad_flat_end(
    p: vec2<f32>,
    endpoint: vec2<f32>,
    out_t: vec2<f32>,
    half_width: f32,
    d_seg: f32,
    at_endpoint: bool,
    in_end_half: bool,
) -> f32 {
    let w = p - endpoint;
    let dx = dot(w, out_t);
    if at_endpoint && dx >= 0.0 {
        let n = vec2<f32>(-out_t.y, out_t.x);
        let dy = abs(dot(w, n)) - half_width;
        return length(vec2<f32>(dx, max(dy, 0.0)));
    }
    if in_end_half && dx < 0.0 {
        return max(d_seg, dx);
    }
    return d_seg;
}

// Smooth 1D repeating dash stroke SDF along arc length `s`.
// cap: 0 = Round, 1 = Square, 2 = Flat. Mirror of `math::path_sdf::sd_dash_stroke`.
fn sd_dash_stroke(
    r: f32,
    s: f32,
    half_width: f32,
    dash: f32,
    gap: f32,
    offset: f32,
    cap: u32,
) -> f32 {
    let period = dash + gap;
    let shifted = s + offset;
    let phase = shifted - floor(shifted / period) * period;
    let d_along = select(min(phase - dash, period - phase), max(-phase, phase - dash), phase <= dash);
    if cap == 0u {
        return length(vec2<f32>(r, max(d_along, 0.0))) - half_width;
    }
    let da = select(d_along, d_along - half_width, cap == 1u);
    let dp = r - half_width;
    return min(max(dp, da), 0.0) + length(max(vec2<f32>(dp, da), vec2<f32>(0.0)));
}
