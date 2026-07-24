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
