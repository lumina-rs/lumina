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

// How much each linear channel contributes to luminance (Rec. 709).
const LUMINANCE_SHARE: vec3<f32> = vec3<f32>(0.2126, 0.7152, 0.0722);

// The coverage whose blend in linear light comes nearest the colour that
// `coverage` of `ink` over `paper` gives when their encoded values are
// blended; both colours linear, read clamped to 0 to 1. Exact between greys;
// between colours, the nearest point on the line from paper to ink, each
// channel weighed by its share of luminance. `paper.a` is how much of the
// correction to apply: 1 for a paper that is known, less for one assumed
// from the ink. An ink the colour of its paper keeps its coverage.
fn gamma_matched_coverage(coverage: f32, ink: vec3<f32>, paper: vec4<f32>) -> f32 {
    let ink_linear = clamp(ink, vec3<f32>(0.0), vec3<f32>(1.0));
    let paper_linear = clamp(paper.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
    let mixed = mix(srgb_encode(paper_linear), srgb_encode(ink_linear), coverage);
    let line = ink_linear - paper_linear;
    let weighed = LUMINANCE_SHARE * line;
    let length = dot(weighed, line);
    let along = dot(weighed, srgb_decode(mixed) - paper_linear);
    let matched = clamp(along / max(length, 1e-12), 0.0, 1.0);
    return mix(coverage, select(coverage, matched, length > 0.0), paper.a);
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
