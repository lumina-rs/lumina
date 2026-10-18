//! How the coverage estimator meets an edge, and the area it aims at.
//!
//! The renderer's coverage is a box filter: a pixel shows a shape by the
//! fraction of its area the shape covers, which its 3×3 estimator
//! approximates. Measuring that fraction by quadrature gives what the
//! estimator aims at.

/// How far a pixel centre must sit from an edge for its coverage to be all or
/// nothing. The coverage estimator's 3×3 cells lie within √2/3 px of the
/// centre and each ramps over a sixth of a pixel, so coverage is exact past
/// 0.64 px; the rest is room for the GPU's distance to differ from the CPU's.
pub const CLEAR_OF_EDGE: f32 = 0.75;

/// How far the estimator's coverage may stray from the area it measures, as a
/// fraction of the pixel. Across a straight edge its cells integrate exactly;
/// on a curve each cell sees the edge as straight, which errs most where the
/// curve is tightest. Measured under 0.01 on the 8 and 10 px corner arcs of 1
/// to 3 px borders and on a 20 px arc; twice that leaves room for another
/// GPU's arithmetic.
pub const ESTIMATOR_ERROR: f32 = 0.02;

/// Points of the R2 sequence each pixel is measured at.
const SAMPLES: u32 = 1024;

/// The fraction of pixel `(x, y)` where `inside` holds, in frame coordinates
/// with pixel centres at half-integers. It is measured at [`SAMPLES`] points
/// of the R2 low-discrepancy sequence: unlike a regular grid, its points never
/// line up with an edge of rational slope, which would count a diamond's or a
/// diagonal line's edge in or out along its whole length.
pub fn covered(x: u32, y: u32, inside: impl Fn([f32; 2]) -> bool) -> f32 {
    // The plastic number's reciprocals, which spread the sequence's points
    // most evenly over the square (Roberts, 2018).
    const STEP: [f64; 2] = [0.754_877_666_246_692_7, 0.569_840_290_998_053_3];
    let hits = (0..SAMPLES)
        .filter(|&i| {
            let [u, v] = STEP.map(|step| (0.5 + step * f64::from(i)).fract() as f32);
            inside([x as f32 + u, y as f32 + v])
        })
        .count();
    hits as f32 / SAMPLES as f32
}

/// The area of a simple polygon, in px², by the shoelace formula.
pub fn shoelace(vertices: &[[f32; 2]]) -> f32 {
    let twice: f32 = vertices
        .iter()
        .zip(vertices.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum();
    twice.abs() / 2.0
}
