//! Reference W3C Compositing and Blending Level 1 math in pure Rust.
//!
//! Mirrors the blend formulas in `src/backend/shaders/sdf.wgsl` line-for-line
//! so unit tests and GPU visual tests share one analytical ground truth.
//!
//! All blend functions operate on straight (unpremultiplied) RGB channels in
//! `[0.0, 1.0]` in the target's active [`BlendSpace`](crate::BlendSpace), and
//! [`composite_premultiplied`] combines them using the W3C premultiplied
//! Source-Over compositing equation:
//!
//! ```text
//! α_o = α_s + α_b * (1 - α_s)
//! c_o = (1 - α_b) * c_s + (1 - α_s) * c_b + α_s * α_b * B(C_b, C_s)
//! ```

use crate::api::BlendMode;

/// Unpremultiply guard matching `EPSILON` in `common.wgsl`.
const EPSILON: f32 = 1e-5;

/// W3C Compositing & Blending Level 1 §9.2 luminosity helper:
/// `Lum(C) = 0.3 * R + 0.59 * G + 0.11 * B`.
#[inline]
pub fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

/// W3C Compositing & Blending Level 1 §9.2 saturation helper:
/// `Sat(C) = max(R, G, B) - min(R, G, B)`.
#[inline]
pub fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

/// W3C Compositing & Blending Level 1 §9.2 `ClipColor(C)`.
///
/// Brings any out-of-gamut channel back into `[0.0, 1.0]` by scaling toward
/// the color's luminosity `L`, preserving hue and luminosity.
#[inline]
pub fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut out = c;
    if n < 0.0 {
        let denom = (l - n).max(1e-7);
        for ch in &mut out {
            *ch = l + ((*ch - l) * l) / denom;
        }
    }
    if x > 1.0 {
        let denom = (x - l).max(1e-7);
        for ch in &mut out {
            *ch = l + ((*ch - l) * (1.0 - l)) / denom;
        }
    }
    [
        out[0].clamp(0.0, 1.0),
        out[1].clamp(0.0, 1.0),
        out[2].clamp(0.0, 1.0),
    ]
}

/// W3C Compositing & Blending Level 1 §9.2 `SetLum(C, l)`.
#[inline]
pub fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

/// W3C Compositing & Blending Level 1 §9.2 `SetSat(C, s)`.
///
/// Algebraically identical to sorting `(min, mid, max)` and mapping
/// `min -> 0`, `mid -> (mid - min) * s / (max - min)`, `max -> s`,
/// including all channel-tie orderings.
#[inline]
pub fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mn = c[0].min(c[1]).min(c[2]);
    let mx = c[0].max(c[1]).max(c[2]);
    let delta = mx - mn;
    if delta > 0.0 {
        [
            ((c[0] - mn) * s) / delta,
            ((c[1] - mn) * s) / delta,
            ((c[2] - mn) * s) / delta,
        ]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Evaluates a single separable W3C blend mode channel `B(b, s)` for
/// `b, s` in `[0.0, 1.0]`.
#[inline]
pub fn blend_channel(b: f32, s: f32, mode: BlendMode) -> f32 {
    match mode {
        BlendMode::Normal | BlendMode::Additive => s,
        BlendMode::Multiply => b * s,
        BlendMode::Screen => b + s - b * s,
        BlendMode::Darken => b.min(s),
        BlendMode::Lighten => b.max(s),
        BlendMode::ColorDodge => {
            if b == 0.0 {
                0.0
            } else if s == 1.0 {
                1.0
            } else {
                (b / (1.0 - s)).min(1.0)
            }
        }
        BlendMode::ColorBurn => {
            if b == 1.0 {
                1.0
            } else if s == 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - b) / s).min(1.0)
            }
        }
        BlendMode::HardLight => {
            if s <= 0.5 {
                b * (2.0 * s)
            } else {
                let s2 = 2.0 * s - 1.0;
                b + s2 - b * s2
            }
        }
        BlendMode::Overlay => {
            if b <= 0.5 {
                s * (2.0 * b)
            } else {
                let b2 = 2.0 * b - 1.0;
                s + b2 - s * b2
            }
        }
        BlendMode::SoftLight => {
            if s <= 0.5 {
                b - (1.0 - 2.0 * s) * b * (1.0 - b)
            } else {
                let d = if b <= 0.25 {
                    ((16.0 * b - 12.0) * b + 4.0) * b
                } else {
                    b.sqrt()
                };
                b + (2.0 * s - 1.0) * (d - b)
            }
        }
        BlendMode::Difference => (b - s).abs(),
        BlendMode::Exclusion => b + s - 2.0 * b * s,
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity => s,
    }
}

/// Evaluates `B(C_b, C_s)` on straight RGB colors in `[0.0, 1.0]`.
#[inline]
pub fn blend_rgb(backdrop: [f32; 3], source: [f32; 3], mode: BlendMode) -> [f32; 3] {
    let cb = [
        backdrop[0].clamp(0.0, 1.0),
        backdrop[1].clamp(0.0, 1.0),
        backdrop[2].clamp(0.0, 1.0),
    ];
    let cs = [
        source[0].clamp(0.0, 1.0),
        source[1].clamp(0.0, 1.0),
        source[2].clamp(0.0, 1.0),
    ];
    match mode {
        BlendMode::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        BlendMode::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        BlendMode::Color => set_lum(cs, lum(cb)),
        BlendMode::Luminosity => set_lum(cb, lum(cs)),
        _ => [
            blend_channel(cb[0], cs[0], mode),
            blend_channel(cb[1], cs[1], mode),
            blend_channel(cb[2], cs[2], mode),
        ],
    }
}

/// Composites a straight-alpha `source` `(C_s, α_s)` over a premultiplied
/// `backdrop` `(c_b, α_b)` using `mode`, returning the premultiplied result
/// `(c_o, α_o)`.
#[inline]
pub fn composite_premultiplied(
    backdrop_premult: [f32; 4],
    source_straight: [f32; 4],
    mode: BlendMode,
) -> [f32; 4] {
    let a_s = source_straight[3].clamp(0.0, 1.0);
    let a_b = backdrop_premult[3].clamp(0.0, 1.0);
    let c_s = [
        source_straight[0].max(0.0) * a_s,
        source_straight[1].max(0.0) * a_s,
        source_straight[2].max(0.0) * a_s,
    ];
    let c_b = [
        backdrop_premult[0],
        backdrop_premult[1],
        backdrop_premult[2],
    ];

    if mode == BlendMode::Additive {
        return [
            c_s[0] + c_b[0],
            c_s[1] + c_b[1],
            c_s[2] + c_b[2],
            (a_s + a_b).min(1.0),
        ];
    }

    let straight_b = if a_b > 0.0 {
        let inv = 1.0 / a_b.max(EPSILON);
        [
            (c_b[0] * inv).clamp(0.0, 1.0),
            (c_b[1] * inv).clamp(0.0, 1.0),
            (c_b[2] * inv).clamp(0.0, 1.0),
        ]
    } else {
        [0.0, 0.0, 0.0]
    };
    let straight_s = [
        source_straight[0].clamp(0.0, 1.0),
        source_straight[1].clamp(0.0, 1.0),
        source_straight[2].clamp(0.0, 1.0),
    ];
    let blended = blend_rgb(straight_b, straight_s, mode);
    let a_o = a_s + a_b * (1.0 - a_s);
    [
        (1.0 - a_b) * c_s[0] + (1.0 - a_s) * c_b[0] + a_s * a_b * blended[0],
        (1.0 - a_b) * c_s[1] + (1.0 - a_s) * c_b[1] + a_s * a_b * blended[1],
        (1.0 - a_b) * c_s[2] + (1.0 - a_s) * c_b[2] + a_s * a_b * blended[2],
        a_o,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn approx3(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
        approx(a[0], b[0], tol) && approx(a[1], b[1], tol) && approx(a[2], b[2], tol)
    }

    #[test]
    fn color_dodge_and_burn_w3c_edge_cases() {
        // W3C §9.1.6: Cb == 0 checked before Cs == 1
        assert_eq!(blend_channel(0.0, 1.0, BlendMode::ColorDodge), 0.0);
        assert_eq!(blend_channel(0.0, 0.5, BlendMode::ColorDodge), 0.0);
        assert_eq!(blend_channel(0.25, 1.0, BlendMode::ColorDodge), 1.0);
        assert!(approx(
            blend_channel(0.25, 0.5, BlendMode::ColorDodge),
            0.5,
            1e-6
        ));
        assert_eq!(blend_channel(0.8, 0.5, BlendMode::ColorDodge), 1.0);

        // W3C §9.1.7: Cb == 1 checked before Cs == 0
        assert_eq!(blend_channel(1.0, 0.0, BlendMode::ColorBurn), 1.0);
        assert_eq!(blend_channel(1.0, 0.5, BlendMode::ColorBurn), 1.0);
        assert_eq!(blend_channel(0.75, 0.0, BlendMode::ColorBurn), 0.0);
        assert!(approx(
            blend_channel(0.75, 0.5, BlendMode::ColorBurn),
            0.5,
            1e-6
        ));
        assert_eq!(blend_channel(0.2, 0.5, BlendMode::ColorBurn), 0.0);
    }

    #[test]
    fn overlay_is_swapped_hard_light() {
        for bi in 0..=10 {
            for si in 0..=10 {
                let b = bi as f32 / 10.0;
                let s = si as f32 / 10.0;
                assert!(
                    approx(
                        blend_channel(b, s, BlendMode::Overlay),
                        blend_channel(s, b, BlendMode::HardLight),
                        1e-6
                    ),
                    "mismatch at b={b}, s={s}"
                );
            }
        }
    }

    #[test]
    fn soft_light_continuous_at_quarter_and_neutral_at_half() {
        // Neutral at s == 0.5: B(b, 0.5) == b
        for bi in 0..=10 {
            let b = bi as f32 / 10.0;
            assert!(approx(blend_channel(b, 0.5, BlendMode::SoftLight), b, 1e-6));
        }
        // Continuous across b == 0.25 when s > 0.5
        let left = blend_channel(0.25, 0.8, BlendMode::SoftLight);
        let right = blend_channel(0.250001, 0.8, BlendMode::SoftLight);
        assert!(approx(left, right, 1e-4), "left={left} right={right}");
    }

    #[test]
    fn difference_and_exclusion_identities() {
        for bi in 0..=10 {
            let b = bi as f32 / 10.0;
            assert!(approx(
                blend_channel(b, b, BlendMode::Difference),
                0.0,
                1e-6
            ));
            assert!(approx(
                blend_channel(b, 1.0, BlendMode::Difference),
                1.0 - b,
                1e-6
            ));
            assert!(approx(blend_channel(b, 0.0, BlendMode::Exclusion), b, 1e-6));
            assert!(approx(
                blend_channel(b, 1.0, BlendMode::Exclusion),
                1.0 - b,
                1e-6
            ));
            assert!(approx(
                blend_channel(b, 0.5, BlendMode::Exclusion),
                0.5,
                1e-6
            ));
        }
    }

    #[test]
    fn set_sat_matches_sorted_w3c_definition_including_ties() {
        let cases = [
            ([0.2, 0.5, 0.8], 0.6),
            ([0.8, 0.5, 0.2], 0.6),
            ([0.5, 0.2, 0.8], 0.6),
            ([0.3, 0.3, 0.9], 0.4), // min == mid tie
            ([0.2, 0.7, 0.7], 0.5), // mid == max tie
            ([0.4, 0.4, 0.4], 0.7), // all equal (achromatic)
        ];
        for (c, s) in cases {
            let out = set_sat(c, s);
            let mn = c[0].min(c[1]).min(c[2]);
            let mx = c[0].max(c[1]).max(c[2]);
            if mx > mn {
                assert!(approx(sat(out), s, 1e-5), "c={c:?} s={s} out={out:?}");
                assert!(approx(out[0].min(out[1]).min(out[2]), 0.0, 1e-6));
            } else {
                assert_eq!(out, [0.0, 0.0, 0.0]);
            }
        }
    }

    #[test]
    fn clip_color_preserves_luminosity_and_bounds() {
        let out_of_gamut = [[-0.2, 0.5, 0.9], [0.2, 0.8, 1.4], [-0.3, 0.6, 1.3]];
        for c in out_of_gamut {
            let l = lum(c);
            let clipped = clip_color(c);
            for ch in clipped {
                assert!((0.0..=1.0).contains(&ch), "out of bounds: {clipped:?}");
            }
            assert!(
                approx(lum(clipped), l, 1e-5),
                "luminosity drifted: expected {l}, got {}",
                lum(clipped)
            );
        }
    }

    #[test]
    fn hsl_modes_preserve_target_luminosity() {
        let cb = [0.2, 0.5, 0.8];
        let cs = [0.9, 0.3, 0.1];

        let h = blend_rgb(cb, cs, BlendMode::Hue);
        let s = blend_rgb(cb, cs, BlendMode::Saturation);
        let c = blend_rgb(cb, cs, BlendMode::Color);
        let l = blend_rgb(cb, cs, BlendMode::Luminosity);

        assert!(approx(lum(h), lum(cb), 1e-5));
        assert!(approx(lum(s), lum(cb), 1e-5));
        assert!(approx(lum(c), lum(cb), 1e-5));
        assert!(approx(lum(l), lum(cs), 1e-5));

        // Saturation of achromatic source zeroes color saturation.
        let gray_sat = blend_rgb(cb, [0.5, 0.5, 0.5], BlendMode::Saturation);
        assert!(approx3(gray_sat, [lum(cb); 3], 1e-5));
    }

    #[test]
    fn transparent_backdrop_and_source_identities_for_every_mode() {
        let src = [0.7, 0.4, 0.2, 0.6];
        let dst = [0.15, 0.25, 0.35, 0.5]; // premultiplied

        for &mode in BlendMode::ALL {
            if mode == BlendMode::Additive {
                continue;
            }
            // Transparent backdrop: output must equal premultiplied source
            let over_empty = composite_premultiplied([0.0, 0.0, 0.0, 0.0], src, mode);
            assert!(
                approx3(
                    [over_empty[0], over_empty[1], over_empty[2]],
                    [src[0] * src[3], src[1] * src[3], src[2] * src[3]],
                    1e-5
                ),
                "mode={mode:?} over transparent backdrop: {over_empty:?}"
            );
            assert!(approx(over_empty[3], src[3], 1e-6));

            // Transparent source: output must equal backdrop unchanged
            let transparent_src = composite_premultiplied(dst, [0.9, 0.1, 0.5, 0.0], mode);
            assert!(
                approx3(
                    [transparent_src[0], transparent_src[1], transparent_src[2]],
                    [dst[0], dst[1], dst[2]],
                    1e-5
                ),
                "mode={mode:?} with alpha=0 source: {transparent_src:?}"
            );
            assert!(approx(transparent_src[3], dst[3], 1e-6));

            // No NaNs or infinities on any input
            let mixed = composite_premultiplied(dst, src, mode);
            assert!(
                mixed.iter().all(|v| v.is_finite()),
                "mode={mode:?} non-finite: {mixed:?}"
            );
        }
    }

    #[test]
    fn screen_and_opaque_multiply_match_hardware_equations() {
        let cb_straight = [0.3_f32, 0.6, 0.8];
        let cs_straight = [0.7_f32, 0.2, 0.5];
        let a_s = 0.65_f32;
        let a_b = 0.45_f32;
        let cb_premult = [
            cb_straight[0] * a_b,
            cb_straight[1] * a_b,
            cb_straight[2] * a_b,
            a_b,
        ];
        let cs_premult = [
            cs_straight[0] * a_s,
            cs_straight[1] * a_s,
            cs_straight[2] * a_s,
        ];

        // Screen hardware equation: c_s + (1 - c_s) * c_b holds for ALL alpha_b
        let w3c_screen = composite_premultiplied(
            cb_premult,
            [cs_straight[0], cs_straight[1], cs_straight[2], a_s],
            BlendMode::Screen,
        );
        for i in 0..3 {
            let hw = cs_premult[i] + (1.0 - cs_premult[i]) * cb_premult[i];
            assert!(approx(w3c_screen[i], hw, 1e-5));
        }

        // Multiply hardware equation: c_s * c_b + (1 - a_s) * c_b holds when alpha_b == 1
        let cb_opaque = [cb_straight[0], cb_straight[1], cb_straight[2], 1.0];
        let w3c_mul = composite_premultiplied(
            cb_opaque,
            [cs_straight[0], cs_straight[1], cs_straight[2], a_s],
            BlendMode::Multiply,
        );
        for i in 0..3 {
            let hw = cs_premult[i] * cb_opaque[i] + (1.0 - a_s) * cb_opaque[i];
            assert!(approx(w3c_mul[i], hw, 1e-5));
        }
    }
}
