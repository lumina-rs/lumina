//! HDR10 signal encoding: the SMPTE ST 2084 perceptual quantizer (PQ) and the
//! BT.709 ↔ BT.2020 primaries conversion.
//!
//! An HDR10 surface stores BT.2020 colour under the PQ transfer function, an
//! absolute-luminance encoding: code 1.0 is 10 000 nits regardless of the
//! display. The tonemap shader encodes with these formulas and screenshot
//! readback decodes with them, so both directions live here where they can be
//! tested against the standard's reference values.

/// Reference white for graphics on an HDR10 display, in nits (ITU-R BT.2408).
///
/// Used when the OS does not report where it maps SDR white.
pub const HDR10_REFERENCE_WHITE_NITS: f32 = 203.0;

/// SDR reference white, in nits: the luminance an sRGB or scRGB value of 1.0
/// denotes.
pub const SDR_REFERENCE_WHITE_NITS: f32 = 80.0;

/// The luminance PQ code 1.0 denotes, in nits.
pub const PQ_PEAK_NITS: f32 = 10_000.0;

const PQ_M1: f32 = 2610.0 / 16384.0;
const PQ_M2: f32 = 2523.0 / 4096.0 * 128.0;
const PQ_C1: f32 = 3424.0 / 4096.0;
const PQ_C2: f32 = 2413.0 / 4096.0 * 32.0;
const PQ_C3: f32 = 2392.0 / 4096.0 * 32.0;

/// Encodes an absolute luminance in nits as a PQ code value in `[0, 1]`.
///
/// Luminance is clamped to `[0, 10 000]` nits before encoding, so an
/// over-bright input saturates at code 1.0 rather than going out of range.
pub fn pq_encode(nits: f32) -> f32 {
    let y = (nits / PQ_PEAK_NITS).clamp(0.0, 1.0);
    let ym1 = y.powf(PQ_M1);
    ((PQ_C1 + PQ_C2 * ym1) / (1.0 + PQ_C3 * ym1)).powf(PQ_M2)
}

/// Decodes a PQ code value in `[0, 1]` to an absolute luminance in nits.
pub fn pq_decode(code: f32) -> f32 {
    let e = code.clamp(0.0, 1.0);
    let em2 = e.powf(1.0 / PQ_M2);
    let y = ((em2 - PQ_C1).max(0.0) / (PQ_C2 - PQ_C3 * em2)).powf(1.0 / PQ_M1);
    y * PQ_PEAK_NITS
}

/// Linear BT.709 (sRGB primaries) to linear BT.2020, row-major.
///
/// Both spaces share the D65 white point, so each row sums to one and white
/// maps to white.
pub const BT709_TO_BT2020: [[f32; 3]; 3] = [
    [0.627_404, 0.329_283, 0.043_313],
    [0.069_097, 0.919_540, 0.011_362],
    [0.016_391, 0.088_013, 0.895_595],
];

/// Linear BT.2020 to linear BT.709, row-major; the inverse of
/// [`BT709_TO_BT2020`].
pub const BT2020_TO_BT709: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641, -0.072_850],
    [-0.124_550, 1.132_9, -0.008_349],
    [-0.018_151, -0.100_579, 1.118_73],
];

/// Applies a row-major 3×3 matrix to an RGB triple.
pub fn apply_matrix(m: &[[f32; 3]; 3], [r, g, b]: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * r + m[0][1] * g + m[0][2] * b,
        m[1][0] * r + m[1][1] * g + m[1][2] * b,
        m[2][0] * r + m[2][1] * g + m[2][2] * b,
    ]
}

/// Encodes a linear BT.709 colour, expressed relative to SDR white, as an
/// HDR10 signal: BT.2020 primaries under PQ, with `sdr_white_nits` giving the
/// luminance that 1.0 sits at.
pub fn encode_hdr10(linear_bt709: [f32; 3], sdr_white_nits: f32) -> [f32; 3] {
    apply_matrix(&BT709_TO_BT2020, linear_bt709).map(|c| pq_encode(c * sdr_white_nits))
}

/// Decodes an HDR10 signal back to linear BT.709 relative to SDR white; the
/// inverse of [`encode_hdr10`].
pub fn decode_hdr10(pq_bt2020: [f32; 3], sdr_white_nits: f32) -> [f32; 3] {
    apply_matrix(
        &BT2020_TO_BT709,
        pq_bt2020.map(|c| pq_decode(c) / sdr_white_nits),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tolerance: f32) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn pq_reference_points() {
        // ITU-R BT.2100 table values.
        assert!(close(pq_encode(0.0), 0.0, 1e-6));
        assert!(close(pq_encode(100.0), 0.508, 5e-4));
        assert!(close(pq_encode(203.0), 0.581, 5e-4));
        assert!(close(pq_encode(1000.0), 0.752, 5e-4));
        assert!(close(pq_encode(PQ_PEAK_NITS), 1.0, 1e-6));
    }

    #[test]
    fn pq_is_monotonic_and_saturates() {
        let mut last = pq_encode(0.0);
        for step in 1..=200 {
            let code = pq_encode(step as f32 * 50.0);
            assert!(code >= last, "PQ must not decrease");
            last = code;
        }
        assert!(close(pq_encode(20_000.0), 1.0, 1e-6));
        // PQ's zero is c1^m2, a hair above 0; negative input clamps to it.
        assert_eq!(pq_encode(-5.0), pq_encode(0.0));
        assert!(pq_encode(0.0) < 1e-6);
    }

    #[test]
    fn pq_round_trips() {
        for nits in [0.5, 1.0, 10.0, 80.0, 203.0, 400.0, 1000.0, 4000.0, 9999.0] {
            let back = pq_decode(pq_encode(nits));
            assert!(
                close(back, nits, nits * 1e-3),
                "{nits} nits round-tripped to {back}"
            );
        }
        assert!(close(pq_decode(0.0), 0.0, 1e-6));
        assert!(close(pq_decode(1.0), PQ_PEAK_NITS, 1.0));
    }

    #[test]
    fn primaries_matrices_preserve_white() {
        for m in [&BT709_TO_BT2020, &BT2020_TO_BT709] {
            for row in m {
                let sum: f32 = row.iter().sum();
                assert!(close(sum, 1.0, 2e-5), "row {row:?} sums to {sum}");
            }
            let white = apply_matrix(m, [1.0, 1.0, 1.0]);
            for c in white {
                assert!(close(c, 1.0, 2e-5));
            }
        }
    }

    #[test]
    fn primaries_matrices_invert() {
        let colors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.2, 0.5, 0.9]];
        for c in colors {
            let back = apply_matrix(&BT2020_TO_BT709, apply_matrix(&BT709_TO_BT2020, c));
            for (a, b) in back.iter().zip(c) {
                assert!(close(*a, b, 1e-4), "{c:?} came back as {back:?}");
            }
        }
    }

    #[test]
    fn bt709_red_is_inside_bt2020() {
        // BT.2020 is the wider gamut, so every BT.709 primary lands at
        // non-negative BT.2020 coordinates.
        for c in apply_matrix(&BT709_TO_BT2020, [1.0, 0.0, 0.0]) {
            assert!(c >= 0.0);
        }
    }

    #[test]
    fn hdr10_white_sits_at_reference_white() {
        let code = encode_hdr10([1.0, 1.0, 1.0], HDR10_REFERENCE_WHITE_NITS);
        for c in code {
            assert!(close(c, pq_encode(203.0), 1e-5));
        }
        let back = decode_hdr10(code, HDR10_REFERENCE_WHITE_NITS);
        for c in back {
            assert!(close(c, 1.0, 1e-3));
        }
    }

    #[test]
    fn hdr10_round_trips_colour() {
        let color = [0.25, 0.6, 1.5];
        let back = decode_hdr10(encode_hdr10(color, 203.0), 203.0);
        for (a, b) in back.iter().zip(color) {
            assert!(
                close(*a, b, b * 2e-3 + 1e-3),
                "{color:?} came back as {back:?}"
            );
        }
    }
}
