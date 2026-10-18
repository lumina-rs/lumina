//! The area of a pixel a shape covers, measured rather than estimated.
//!
//! The renderer's coverage is a box filter: a pixel shows a shape by the
//! fraction of its area the shape covers, which its 3×3 estimator
//! approximates. Measuring that fraction on a fine grid of sample points gives
//! what the estimator aims at.

/// How far the estimator's coverage may stray from the area it measures, as a
/// fraction of the pixel. Across a straight edge its cells integrate exactly;
/// on a curve each cell sees the edge as straight, which errs most where the
/// curve is tightest. Measured under 0.01 on the 8 and 10 px corner arcs of 1
/// to 3 px borders and on a 20 px arc; twice that leaves room for another
/// GPU's arithmetic.
pub const ESTIMATOR_ERROR: f32 = 0.02;

/// Sample points per pixel along each axis; the area is known to
/// `1 / GRID²` of a pixel.
const GRID: u32 = 16;

/// The fraction of pixel `(x, y)` where `inside` holds, measured on a
/// `GRID × GRID` grid of sample points (frame coordinates, pixel centres at
/// half-integers).
pub fn covered(x: u32, y: u32, inside: impl Fn([f32; 2]) -> bool) -> f32 {
    let hits = (0..GRID * GRID)
        .filter(|i| {
            let sx = x as f32 + ((i % GRID) as f32 + 0.5) / GRID as f32;
            let sy = y as f32 + ((i / GRID) as f32 + 0.5) / GRID as f32;
            inside([sx, sy])
        })
        .count();
    hits as f32 / (GRID * GRID) as f32
}
