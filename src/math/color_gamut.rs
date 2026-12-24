//! Display P3 ↔ linear sRGB gamut conversion math.
//!
//! Display P3 shares the D65 white point and IEC 61966-2-1 sRGB transfer
//! function with sRGB (BT.709), differing only in its wider red and green
//! CIE 1931 primaries:
//!
//! - sRGB / BT.709: R `(0.640, 0.330)`, G `(0.300, 0.600)`, B `(0.150, 0.060)`
//! - Display P3:    R `(0.680, 0.320)`, G `(0.265, 0.690)`, B `(0.150, 0.060)`
//! - D65 white:     `(0.3127, 0.3290)`
//!
//! Because Lumina's [`Color`](crate::Color) stores unbounded linear extended
//! sRGB (`f32`), every Display P3 colour is represented losslessly via
//! [`DISPLAY_P3_TO_SRGB`] (using slightly negative or > 1.0 linear sRGB
//! channels for out-of-sRGB P3 saturation) and resolved back to Display P3
//! primaries by [`SRGB_TO_DISPLAY_P3`] in `gamut_resolve.wgsl` and
//! `tonemap.wgsl`. Both directions live here so Rust and WGSL stay tested
//! against the same exact matrices.

use crate::api::{linear_to_srgb_f32, srgb_f32_to_linear};

/// Linear BT.709 (sRGB primaries) to linear Display P3, row-major.
///
/// Both spaces share D65 white and the `(0.15, 0.06)` blue primary, so every
/// row sums to 1.0 and the first two rows have exact zero blue coefficients.
#[allow(clippy::excessive_precision)]
pub const SRGB_TO_DISPLAY_P3: [[f32; 3]; 3] = [
    [0.822_461_968_7, 0.177_538_031_3, 0.0],
    [0.033_194_198_9, 0.966_805_801_1, 0.0],
    [0.017_082_630_7, 0.072_397_440_7, 0.910_519_928_6],
];

/// Linear Display P3 to linear BT.709 (extended linear sRGB), row-major; the
/// exact inverse of [`SRGB_TO_DISPLAY_P3`].
#[allow(clippy::excessive_precision)]
pub const DISPLAY_P3_TO_SRGB: [[f32; 3]; 3] = [
    [1.224_940_176_3, -0.224_940_176_3, 0.0],
    [-0.042_056_954_7, 1.042_056_954_7, 0.0],
    [-0.019_637_554_6, -0.078_636_045_6, 1.098_273_600_1],
];

/// Converts a linear extended-sRGB triple to linear Display P3.
#[inline]
pub const fn linear_srgb_to_linear_p3([r, g, b]: [f32; 3]) -> [f32; 3] {
    let m = &SRGB_TO_DISPLAY_P3;
    [
        m[0][0] * r + m[0][1] * g + m[0][2] * b,
        m[1][0] * r + m[1][1] * g + m[1][2] * b,
        m[2][0] * r + m[2][1] * g + m[2][2] * b,
    ]
}

/// Converts a linear Display P3 triple to linear extended sRGB.
#[inline]
pub const fn linear_p3_to_linear_srgb([r, g, b]: [f32; 3]) -> [f32; 3] {
    let m = &DISPLAY_P3_TO_SRGB;
    [
        m[0][0] * r + m[0][1] * g + m[0][2] * b,
        m[1][0] * r + m[1][1] * g + m[1][2] * b,
        m[2][0] * r + m[2][1] * g + m[2][2] * b,
    ]
}

/// Encodes a linear extended-sRGB colour as an SDR Display P3 signal in
/// `[0, 1]^3` under the sRGB transfer function.
///
/// Mirrors the `DisplayP3Encoded` path in `gamut_resolve.wgsl` and
/// `tonemap.wgsl`.
#[inline]
pub fn encode_display_p3(linear_srgb: [f32; 3]) -> [f32; 3] {
    linear_srgb_to_linear_p3(linear_srgb).map(|c| linear_to_srgb_f32(c.clamp(0.0, 1.0)))
}

/// Decodes a Display P3 signal (sRGB transfer function) to linear extended
/// sRGB.
#[inline]
pub fn decode_display_p3(encoded_p3: [f32; 3]) -> [f32; 3] {
    linear_p3_to_linear_srgb(encoded_p3.map(srgb_f32_to_linear))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn matrices_preserve_d65_white() {
        for m in [&SRGB_TO_DISPLAY_P3, &DISPLAY_P3_TO_SRGB] {
            for row in m {
                let sum: f32 = row.iter().sum();
                assert!(close(sum, 1.0, 1e-6), "row {row:?} sums to {sum}");
            }
        }
        for c in linear_srgb_to_linear_p3([1.0, 1.0, 1.0]) {
            assert!(close(c, 1.0, 1e-6));
        }
        for c in linear_p3_to_linear_srgb([1.0, 1.0, 1.0]) {
            assert!(close(c, 1.0, 1e-6));
        }
    }

    #[test]
    fn matrices_are_exact_inverses() {
        let samples = [
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.2, 0.5, 0.9],
            [1.224_94, -0.042_06, -0.019_64],
        ];
        for s in samples {
            let back = linear_p3_to_linear_srgb(linear_srgb_to_linear_p3(s));
            for (a, b) in back.iter().zip(s) {
                assert!(close(*a, b, 1e-5), "{s:?} came back as {back:?}");
            }
        }
    }

    #[test]
    fn srgb_primaries_land_strictly_inside_display_p3() {
        // Every sRGB primary maps to non-negative Display P3 coordinates <= 1.
        for primary in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            for c in linear_srgb_to_linear_p3(primary) {
                assert!((0.0..=1.0).contains(&c), "{primary:?} mapped to {c}");
            }
        }
        // Apple ColorSync / CSS Color 4 reference 8-bit Display P3 bytes for
        // sRGB primaries:
        //   sRGB red   (255, 0, 0) → P3 (234, 51, 35)
        //   sRGB green (0, 255, 0) → P3 (117, 251, 76)
        //   sRGB blue  (0, 0, 255) → P3 (0, 0, 245)
        let to_u8 = |rgb: [f32; 3]| rgb.map(|c| (c * 255.0).round() as u8);
        assert_eq!(to_u8(encode_display_p3([1.0, 0.0, 0.0])), [234, 51, 35]);
        assert_eq!(to_u8(encode_display_p3([0.0, 1.0, 0.0])), [117, 251, 76]);
        assert_eq!(to_u8(encode_display_p3([0.0, 0.0, 1.0])), [0, 0, 245]);
    }

    #[test]
    fn display_p3_primaries_round_trip_and_preserve_luminance() {
        // CIE 1931 Y for Display P3 primaries (R: 0.22897, G: 0.69174, B: 0.07929).
        let expected_y = [
            ([1.0, 0.0, 0.0], 0.228_975),
            ([0.0, 1.0, 0.0], 0.691_739),
            ([0.0, 0.0, 1.0], 0.079_287),
        ];
        for (p3, y_ref) in expected_y {
            let lin_srgb = decode_display_p3(p3);
            let y = 0.212_639 * lin_srgb[0] + 0.715_169 * lin_srgb[1] + 0.072_192 * lin_srgb[2];
            assert!(
                close(y, y_ref, 5e-4),
                "luminance of P3 {p3:?}: got {y}, expected {y_ref}"
            );
            let back = encode_display_p3(lin_srgb);
            for (a, b) in back.iter().zip(p3) {
                assert!(close(*a, b, 1e-5), "P3 {p3:?} round-tripped to {back:?}");
            }
        }
    }
}
