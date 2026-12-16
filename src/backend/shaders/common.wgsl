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

// For Polygon shapes: stores up to 24 vertices and per-vertex corner radii.
// For Line shapes (in sdf.wgsl): verts_01 = [start.x, start.y, end.x, end.y],
// verts_23 = [cap_style, dash, gap, offset], verts_45 = [thickness, 0, 0, 0].
struct PolygonData {
    verts_01: vec4<f32>,
    verts_23: vec4<f32>,
    verts_45: vec4<f32>,
    verts_67: vec4<f32>,
    verts_89: vec4<f32>,
    verts_ab: vec4<f32>,
    verts_cd: vec4<f32>,
    verts_ef: vec4<f32>,
    verts_gh: vec4<f32>,
    verts_ij: vec4<f32>,
    verts_kl: vec4<f32>,
    verts_mn: vec4<f32>,

    radii_0: vec4<f32>,
    radii_1: vec4<f32>,
    radii_2: vec4<f32>,
    radii_3: vec4<f32>,
    radii_4: vec4<f32>,
    radii_5: vec4<f32>,
}

// Unpack normalized (0-1) polygon vertices into element-local coordinates centered at origin.
fn unpack_polygon_vertices(poly: PolygonData, size: vec2<f32>, half_size: vec2<f32>) -> array<vec2<f32>, 24> {
    var v: array<vec2<f32>, 24>;
    v[0] = vec2<f32>(poly.verts_01.x, poly.verts_01.y) * size - half_size;
    v[1] = vec2<f32>(poly.verts_01.z, poly.verts_01.w) * size - half_size;
    v[2] = vec2<f32>(poly.verts_23.x, poly.verts_23.y) * size - half_size;
    v[3] = vec2<f32>(poly.verts_23.z, poly.verts_23.w) * size - half_size;
    v[4] = vec2<f32>(poly.verts_45.x, poly.verts_45.y) * size - half_size;
    v[5] = vec2<f32>(poly.verts_45.z, poly.verts_45.w) * size - half_size;
    v[6] = vec2<f32>(poly.verts_67.x, poly.verts_67.y) * size - half_size;
    v[7] = vec2<f32>(poly.verts_67.z, poly.verts_67.w) * size - half_size;
    v[8] = vec2<f32>(poly.verts_89.x, poly.verts_89.y) * size - half_size;
    v[9] = vec2<f32>(poly.verts_89.z, poly.verts_89.w) * size - half_size;
    v[10] = vec2<f32>(poly.verts_ab.x, poly.verts_ab.y) * size - half_size;
    v[11] = vec2<f32>(poly.verts_ab.z, poly.verts_ab.w) * size - half_size;
    v[12] = vec2<f32>(poly.verts_cd.x, poly.verts_cd.y) * size - half_size;
    v[13] = vec2<f32>(poly.verts_cd.z, poly.verts_cd.w) * size - half_size;
    v[14] = vec2<f32>(poly.verts_ef.x, poly.verts_ef.y) * size - half_size;
    v[15] = vec2<f32>(poly.verts_ef.z, poly.verts_ef.w) * size - half_size;
    v[16] = vec2<f32>(poly.verts_gh.x, poly.verts_gh.y) * size - half_size;
    v[17] = vec2<f32>(poly.verts_gh.z, poly.verts_gh.w) * size - half_size;
    v[18] = vec2<f32>(poly.verts_ij.x, poly.verts_ij.y) * size - half_size;
    v[19] = vec2<f32>(poly.verts_ij.z, poly.verts_ij.w) * size - half_size;
    v[20] = vec2<f32>(poly.verts_kl.x, poly.verts_kl.y) * size - half_size;
    v[21] = vec2<f32>(poly.verts_kl.z, poly.verts_kl.w) * size - half_size;
    v[22] = vec2<f32>(poly.verts_mn.x, poly.verts_mn.y) * size - half_size;
    v[23] = vec2<f32>(poly.verts_mn.z, poly.verts_mn.w) * size - half_size;
    return v;
}

// Unpack per-vertex polygon corner radii scaled by `scale`.
fn unpack_polygon_radii(poly: PolygonData, scale: f32) -> array<f32, 24> {
    var r: array<f32, 24>;
    r[0] = poly.radii_0.x * scale;
    r[1] = poly.radii_0.y * scale;
    r[2] = poly.radii_0.z * scale;
    r[3] = poly.radii_0.w * scale;
    r[4] = poly.radii_1.x * scale;
    r[5] = poly.radii_1.y * scale;
    r[6] = poly.radii_1.z * scale;
    r[7] = poly.radii_1.w * scale;
    r[8] = poly.radii_2.x * scale;
    r[9] = poly.radii_2.y * scale;
    r[10] = poly.radii_2.z * scale;
    r[11] = poly.radii_2.w * scale;
    r[12] = poly.radii_3.x * scale;
    r[13] = poly.radii_3.y * scale;
    r[14] = poly.radii_3.z * scale;
    r[15] = poly.radii_3.w * scale;
    r[16] = poly.radii_4.x * scale;
    r[17] = poly.radii_4.y * scale;
    r[18] = poly.radii_4.z * scale;
    r[19] = poly.radii_4.w * scale;
    r[20] = poly.radii_5.x * scale;
    r[21] = poly.radii_5.y * scale;
    r[22] = poly.radii_5.z * scale;
    r[23] = poly.radii_5.w * scale;
    return r;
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

// General simple polygon SDF (winding-number method).
fn sd_polygon_general(p: vec2<f32>, v: array<vec2<f32>, 24>, n: i32) -> f32 {
    if n < 3 {
        return 1e10;
    }

    var d = dot(p - v[0], p - v[0]);
    var s = 1.0;

    var j = n - 1;
    for (var i = 0; i < n; i++) {
        let e = v[j] - v[i];
        let w = p - v[i];

        let b = w - e * clamp(dot(w, e) / dot(e, e), 0.0, 1.0);
        d = min(d, dot(b, b));

        let c = vec3<bool>(
            (p.y >= v[i].y),
            (p.y < v[j].y),
            (e.x * w.y > e.y * w.x)
        );
        if all(c) || all(!c) {
            s = -s;
        }

        j = i;
    }

    return s * sqrt(d);
}

// Polygon SDF with per-vertex corner rounding.
fn sd_polygon_rounded(
    p: vec2<f32>,
    v: array<vec2<f32>, 24>,
    r: array<f32, 24>,
    n: i32
) -> f32 {
    var base_dist = sd_polygon_general(p, v, n);

    for (var i = 0; i < n; i++) {
        if r[i] <= 0.0 {
            continue;
        }

        let prev_idx = (i + n - 1) % n;
        let next_idx = (i + 1) % n;

        let dp = v[prev_idx] - v[i];
        let dn = v[next_idx] - v[i];
        let lp = length(dp);
        let ln = length(dn);
        if lp < 1e-6 || ln < 1e-6 {
            continue;
        }
        let dp_n = dp / lp;
        let dn_n = dn / ln;

        let cos_theta = dot(dp_n, dn_n);
        let sin_half = sqrt(max((1.0 - cos_theta) * 0.5, 0.0));
        if sin_half < 1e-4 {
            continue;
        }
        let cos_half = sqrt(max((1.0 + cos_theta) * 0.5, 1e-12));

        // Split each edge proportionally to its endpoints' radii so tangent points never overlap.
        let rp = max(r[prev_idx], 0.0);
        let rn = max(r[next_idx], 0.0);
        let share_p = select(lp * 0.5, lp * r[i] / (r[i] + rp), r[i] + rp > 0.0);
        let share_n = select(ln * 0.5, ln * r[i] / (r[i] + rn), r[i] + rn > 0.0);
        let max_tangent = min(share_p, share_n);
        let ri = min(r[i], max_tangent * sin_half / cos_half);

        let bis = dp_n + dn_n;
        let bis_len = length(bis);
        if bis_len < 1e-6 {
            continue;
        }
        let offset = ri / sin_half;
        let center = v[i] + (bis / bis_len) * offset;

        let tangent_offset = ri * cos_half / sin_half;

        let w = p - v[i];
        let proj_prev = dot(w, dp_n);
        let proj_next = dot(w, dn_n);

        if proj_prev < tangent_offset && proj_next < tangent_offset {
            let arc_dist = length(p - center) - ri;
            base_dist = max(base_dist, arc_dist);
        }
    }

    return base_dist;
}
