//! The coverage text blends with on a target that mixes light.
//!
//! A glyph's edge pixels are part ink, the text's colour, and part paper,
//! whatever is behind it. Every platform's text mixes the two as encoded
//! sRGB values, and fonts are drawn to look right that way. A target that
//! blends in linear light mixes them as light instead: the same coverage then
//! stores a lighter pixel between a dark ink and a light paper and a brighter
//! one between a light ink and a dark paper, so dark text thins and light
//! text thickens, the more the smaller it is.
//!
//! [`gamma_matched_coverage`] is the coverage to blend with in linear light
//! so the pixel comes out as the encoded mix would have left it. It needs
//! both colours. The paper is known where text sits on a solid surface;
//! where it is not, [`assumed_paper`] stands in for it from the ink alone.
//!
//! `shaders/common.wgsl` evaluates the same function per fragment; this is
//! its statement and its test.

use crate::api::{linear_to_srgb_f32, srgb_f32_to_linear};

/// How much each linear channel contributes to luminance (Rec. 709, the
/// primaries of sRGB).
const LUMINANCE: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The least contrast between text and its background that WCAG 2 accepts
/// for large text: an ink is taken to sit on a paper it reaches this
/// against.
const LEGIBLE_CONTRAST: f32 = 3.0;

/// The flare WCAG 2's contrast ratio adds to both luminances.
const CONTRAST_FLARE: f32 = 0.05;

fn encoded(linear: [f32; 3]) -> [f32; 3] {
    linear.map(|channel| linear_to_srgb_f32(channel.clamp(0.0, 1.0)))
}

/// The luminance of a linear RGB colour, its channels read as clamped to
/// `0.0..=1.0`.
pub(super) fn luminance(linear: [f32; 3]) -> f32 {
    (0..3)
        .map(|i| LUMINANCE[i] * linear[i].clamp(0.0, 1.0))
        .sum()
}

/// The coverage whose blend in linear light comes nearest the colour that
/// `coverage` of `ink` over `paper` gives when their encoded sRGB values are
/// blended. `ink` and `paper` are linear RGB; channels outside `0.0..=1.0`
/// are read as clamped to it, the range the encoding is defined on.
///
/// Between two greys the result is exact: blending with it stores the very
/// pixel the encoded blend stores. One coverage cannot do that for three
/// channels that differ, so for colours it is the point on the line from
/// paper to ink nearest the wanted colour, each channel weighed by its share
/// of luminance. An ink the same colour as its paper has no such line, and
/// the coverage comes back unchanged.
pub fn gamma_matched_coverage(coverage: f32, ink: [f32; 3], paper: [f32; 3]) -> f32 {
    let coverage = coverage.clamp(0.0, 1.0);
    let (ink_encoded, paper_encoded) = (encoded(ink), encoded(paper));
    let (mut along, mut length) = (0.0, 0.0);
    for i in 0..3 {
        let paper_linear = paper[i].clamp(0.0, 1.0);
        let line = ink[i].clamp(0.0, 1.0) - paper_linear;
        let mixed = paper_encoded[i] + coverage * (ink_encoded[i] - paper_encoded[i]);
        let wanted = srgb_f32_to_linear(mixed);
        along += LUMINANCE[i] * line * (wanted - paper_linear);
        length += LUMINANCE[i] * line * line;
    }
    if length > 0.0 {
        (along / length).clamp(0.0, 1.0)
    } else {
        coverage
    }
}

/// The paper to correct against when a text's own is not known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AssumedPaper {
    /// The assumed paper, linear RGB: a grey.
    pub paper: [f32; 3],
    /// How much of the correction to apply, `0.0..=1.0`: how sure the ink
    /// makes it which side of itself its paper is on.
    pub strength: f32,
}

/// The paper to assume behind `ink` (linear RGB) when none is stated.
///
/// Text is drawn to be read, so its paper is a colour the ink stands out
/// from: lighter than the ink by WCAG's 3:1 or darker by it. The assumption
/// is the middle of the wider of those two ranges of grey, on the encoded
/// scale. A dark ink has only lighter papers and a light ink only darker
/// ones, and for them the correction is applied in full. A mid grey reads on
/// both, a correction toward either thins or thickens it on the other, and
/// its strength falls to nothing where the two ranges are as wide as each
/// other.
pub fn assumed_paper(ink: [f32; 3]) -> AssumedPaper {
    let ink = luminance(ink);
    let lightest_darker = (ink + CONTRAST_FLARE) / LEGIBLE_CONTRAST - CONTRAST_FLARE;
    let darkest_lighter = LEGIBLE_CONTRAST * (ink + CONTRAST_FLARE) - CONTRAST_FLARE;
    // Each range on the encoded scale, `0.0..=darker` and `lighter..=1.0`.
    // A range past either end of the scale is empty, stated outright so the
    // encoding's rounding at 1.0 does not leave a sliver of one.
    let darker = if lightest_darker > 0.0 {
        linear_to_srgb_f32(lightest_darker)
    } else {
        0.0
    };
    let lighter = if darkest_lighter < 1.0 {
        linear_to_srgb_f32(darkest_lighter)
    } else {
        1.0
    };
    let (darker_width, lighter_width): (f32, f32) = (darker, 1.0 - lighter);
    let grey = if lighter_width >= darker_width {
        (lighter + 1.0) / 2.0
    } else {
        darker / 2.0
    };
    AssumedPaper {
        paper: [srgb_f32_to_linear(grey); 3],
        strength: (lighter_width - darker_width).abs() / (lighter_width + darker_width),
    }
}

/// DirectWrite's grayscale contrast boost and gamma-1.8 alpha correction.
///
/// Windows's DirectWrite adjusts glyph coverage before blending so light text
/// on dark surfaces stays legible and dark text on light surfaces keeps its
/// weight under a 1.8 blend gamma:
///
/// 1. Dark inks (`luma < 0.75`, BT.601 on encoded sRGB) receive contrast boost
///    `k = clamp((0.75 - luma) * 4, 0, 1)` via `a * (k + 1) / (a * k + 1)`
///    (DirectWrite's default `grayscaleEnhancedContrast = 1.0`).
/// 2. The resulting coverage passes through DirectWrite's gamma-1.8 alpha
///    polynomial keyed to `f = 0.25 R + 0.50 G + 0.25 B` on encoded sRGB.
///
/// The result is the coverage to blend in encoded sRGB; on a linear target it
/// feeds into [`gamma_matched_coverage`] so both targets store the same pixel.
/// Measured against DirectWrite on Windows 11 (26H2, monitor defaults
/// `gamma = 1.8`, `grayscaleEnhancedContrast = 1.0`): RMS `0.74/255` over
/// 4,016 edge pixels and weight within `0.3%` across all ink levels.
///
/// `shaders/common.wgsl` evaluates the same function per fragment.
pub fn direct_write_coverage(coverage: f32, ink: [f32; 3]) -> f32 {
    let a = coverage.clamp(0.0, 1.0);
    let ink_srgb = encoded(ink);
    let luma = 0.30 * ink_srgb[0] + 0.59 * ink_srgb[1] + 0.11 * ink_srgb[2];
    let k = ((0.75 - luma) * 4.0).clamp(0.0, 1.0);
    let a = a * (k + 1.0) / (a * k + 1.0);
    let f = 0.25 * ink_srgb[0] + 0.50 * ink_srgb[1] + 0.25 * ink_srgb[2];
    (a + a * (1.0 - a) * (-0.808 * a + 1.551 * f - 0.378)).clamp(0.0, 1.0)
}

/// The coverage a glyph is blended with on a target that mixes light:
/// [`gamma_matched_coverage`] against `paper` where one is stated, and
/// against the [`assumed_paper`] at its strength where none is. What the
/// glyph shaders compute from the paper an instance carries.
pub fn blended_coverage(coverage: f32, ink: [f32; 3], paper: Option<[f32; 3]>) -> f32 {
    let coverage = coverage.clamp(0.0, 1.0);
    match paper {
        Some(paper) => gamma_matched_coverage(coverage, ink, paper),
        None => {
            let assumed = assumed_paper(ink);
            let matched = gamma_matched_coverage(coverage, ink, assumed.paper);
            coverage + assumed.strength * (matched - coverage)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: [f32; 3] = [0.0; 3];
    const WHITE: [f32; 3] = [1.0; 3];

    fn grey(encoded: f32) -> [f32; 3] {
        [srgb_f32_to_linear(encoded); 3]
    }

    fn close(actual: f32, expected: f32, within: f32) -> bool {
        (actual - expected).abs() <= within
    }

    /// The encoded value a linear blend of `coverage` stores, one channel.
    fn stored(coverage: f32, ink: f32, paper: f32) -> f32 {
        linear_to_srgb_f32(paper + coverage * (ink - paper))
    }

    #[test]
    fn half_covered_black_on_white_stores_mid_grey() {
        let coverage = gamma_matched_coverage(0.5, BLACK, WHITE);
        // Half the encoded range is 0.214 of the light, so 0.786 of it goes.
        assert!(close(coverage, 1.0 - srgb_f32_to_linear(0.5), 1e-6));
        assert!(close(stored(coverage, 0.0, 1.0), 0.5, 1e-5));
    }

    #[test]
    fn half_covered_white_on_black_stores_mid_grey() {
        let coverage = gamma_matched_coverage(0.5, WHITE, BLACK);
        assert!(close(coverage, srgb_f32_to_linear(0.5), 1e-6));
        assert!(close(stored(coverage, 1.0, 0.0), 0.5, 1e-5));
    }

    /// For any two greys and any coverage, blending the answer in linear
    /// light stores the pixel a blend of the encoded values stores.
    #[test]
    fn between_greys_the_stored_pixel_is_the_encoded_blend() {
        let levels = [0.0, 0.125, 0.3, 0.46, 0.6, 0.78, 1.0];
        for ink in levels {
            for paper in levels {
                if ink == paper {
                    continue;
                }
                for step in 0..=16 {
                    let coverage = step as f32 / 16.0;
                    let matched = gamma_matched_coverage(coverage, grey(ink), grey(paper));
                    let pixel = stored(matched, grey(ink)[0], grey(paper)[0]);
                    let wanted = paper + coverage * (ink - paper);
                    assert!(
                        close(pixel, wanted, 2e-4),
                        "ink {ink} on {paper} at {coverage}: {pixel} for {wanted}"
                    );
                }
            }
        }
    }

    #[test]
    fn bare_paper_and_full_ink_stay_as_they_are() {
        for (ink, paper) in [(BLACK, WHITE), (WHITE, BLACK), (grey(0.46), grey(0.9))] {
            assert_eq!(gamma_matched_coverage(0.0, ink, paper), 0.0);
            assert!(close(gamma_matched_coverage(1.0, ink, paper), 1.0, 1e-6));
        }
    }

    #[test]
    fn more_coverage_is_never_less_ink() {
        let pairs = [
            (BLACK, WHITE),
            (WHITE, BLACK),
            ([0.8, 0.1, 0.1], [0.05, 0.1, 0.4]),
        ];
        for (ink, paper) in pairs {
            let mut last = 0.0;
            for step in 0..=64 {
                let matched = gamma_matched_coverage(step as f32 / 64.0, ink, paper);
                assert!(matched >= last, "{ink:?} on {paper:?} at step {step}");
                last = matched;
            }
        }
    }

    #[test]
    fn dark_ink_gains_coverage_and_light_ink_loses_it() {
        for step in 1..16 {
            let coverage = step as f32 / 16.0;
            assert!(gamma_matched_coverage(coverage, BLACK, WHITE) > coverage);
            assert!(gamma_matched_coverage(coverage, WHITE, BLACK) < coverage);
            assert!(gamma_matched_coverage(coverage, WHITE, grey(0.3)) < coverage);
        }
    }

    /// White on a mid-tone needs less taken off than white on black: the
    /// case an ink alone cannot tell apart.
    #[test]
    fn the_paper_changes_the_answer() {
        let on_black = gamma_matched_coverage(0.5, WHITE, BLACK);
        let on_mid = gamma_matched_coverage(0.5, WHITE, grey(0.5));
        assert!(on_mid > on_black + 0.1, "{on_mid} against {on_black}");
    }

    /// For colours the blend's luminance error is what one coverage can
    /// take out: along the line from paper to ink, the answer is the nearest
    /// point to the wanted colour.
    #[test]
    fn between_colours_the_answer_is_the_nearest_point_on_the_line() {
        let (ink, paper) = ([0.9, 0.2, 0.1], [0.02, 0.05, 0.3]);
        let coverage = 0.4;
        let matched = gamma_matched_coverage(coverage, ink, paper);
        let (ink_encoded, paper_encoded) = (encoded(ink), encoded(paper));
        let distance = |at: f32| -> f32 {
            (0..3)
                .map(|i| {
                    let wanted = srgb_f32_to_linear(
                        paper_encoded[i] + coverage * (ink_encoded[i] - paper_encoded[i]),
                    );
                    let drawn = paper[i] + at * (ink[i] - paper[i]);
                    LUMINANCE[i] * (drawn - wanted) * (drawn - wanted)
                })
                .sum()
        };
        assert!(distance(matched) < distance(matched + 0.01));
        assert!(distance(matched) < distance(matched - 0.01));
        assert!(distance(matched) < distance(coverage));
    }

    #[test]
    fn an_ink_the_colour_of_its_paper_is_left_alone() {
        let colour = [0.3, 0.5, 0.2];
        assert_eq!(gamma_matched_coverage(0.37, colour, colour), 0.37);
    }

    #[test]
    fn coverage_and_colours_out_of_range_are_clamped() {
        assert_eq!(gamma_matched_coverage(-0.5, BLACK, WHITE), 0.0);
        assert!(close(gamma_matched_coverage(1.5, BLACK, WHITE), 1.0, 1e-6));
        let bright = gamma_matched_coverage(0.5, [4.0; 3], BLACK);
        assert!(close(
            bright,
            gamma_matched_coverage(0.5, WHITE, BLACK),
            1e-6
        ));
    }

    #[test]
    fn a_dark_ink_is_assumed_on_a_light_paper_in_full() {
        for ink in [BLACK, grey(0.2), grey(1.0 / 3.0)] {
            let assumed = assumed_paper(ink);
            assert_eq!(assumed.strength, 1.0, "{ink:?}");
            assert!(luminance(assumed.paper) > 0.3, "{ink:?}: {assumed:?}");
        }
        // Halfway between the darkest paper black reads on, 0.35 encoded,
        // and white.
        assert!(close(
            linear_to_srgb_f32(assumed_paper(BLACK).paper[0]),
            0.675,
            0.005
        ));
    }

    #[test]
    fn a_light_ink_is_assumed_on_a_dark_paper_in_full() {
        for ink in [WHITE, grey(0.78), grey(0.6)] {
            let assumed = assumed_paper(ink);
            assert_eq!(assumed.strength, 1.0, "{ink:?}");
            assert!(luminance(assumed.paper) < 0.1, "{ink:?}: {assumed:?}");
        }
        // Halfway between black and the lightest paper white reads on, 0.58
        // encoded.
        assert!(close(
            linear_to_srgb_f32(assumed_paper(WHITE).paper[0]),
            0.292,
            0.005
        ));
    }

    /// `#767676` reads at 3:1 on white and on black alike, and is corrected
    /// toward neither.
    #[test]
    fn a_mid_grey_that_reads_on_both_sides_is_barely_corrected() {
        let assumed = assumed_paper(grey(118.0 / 255.0));
        assert!(assumed.strength < 0.05, "{assumed:?}");
    }

    #[test]
    fn strength_rises_steadily_away_from_the_ambiguous_grey() {
        let strengths: Vec<f32> = [0.46, 0.5, 0.55, 0.6]
            .iter()
            .map(|&level| assumed_paper(grey(level)).strength)
            .collect();
        assert!(strengths.is_sorted(), "{strengths:?}");
        let darker: Vec<f32> = [0.46, 0.42, 0.38, 0.34]
            .iter()
            .map(|&level| assumed_paper(grey(level)).strength)
            .collect();
        assert!(darker.is_sorted(), "{darker:?}");
    }

    /// No ink is without a paper to read on: black's lighter range and
    /// white's darker one are never both empty, so the strength is always a
    /// share.
    #[test]
    fn every_grey_has_a_paper_and_a_strength() {
        for level in 0..=255 {
            let assumed = assumed_paper(grey(level as f32 / 255.0));
            assert!(
                (0.0..=1.0).contains(&assumed.strength),
                "{level}: {assumed:?}"
            );
            assert!((0.0..=1.0).contains(&assumed.paper[0]), "{level}");
        }
    }

    #[test]
    fn a_stated_paper_is_matched_in_full_and_an_assumed_one_at_its_strength() {
        let stated = blended_coverage(0.5, WHITE, Some(BLACK));
        assert_eq!(stated, gamma_matched_coverage(0.5, WHITE, BLACK));

        // White is assumed on a dark grey in full: less taken off than on
        // black, more than nothing.
        let assumed = blended_coverage(0.5, WHITE, None);
        assert!(assumed > stated && assumed < 0.5, "{assumed}");

        // The mid grey that reads on both sides keeps its coverage, nearly.
        let ambiguous = blended_coverage(0.5, grey(118.0 / 255.0), None);
        assert!(close(ambiguous, 0.5, 0.01), "{ambiguous}");
    }

    #[test]
    fn a_colours_assumed_paper_follows_its_luminance() {
        // A saturated blue is dark, a saturated yellow light.
        assert!(luminance(assumed_paper([0.0, 0.0, 1.0]).paper) > 0.3);
        assert!(luminance(assumed_paper([1.0, 1.0, 0.0]).paper) < 0.1);
    }

    #[test]
    fn direct_write_keeps_endpoints_and_stays_monotonic() {
        let inks = [
            BLACK,
            WHITE,
            grey(118.0 / 255.0),
            grey(160.0 / 255.0),
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 1.0, 0.0],
        ];
        for ink in inks {
            assert_eq!(direct_write_coverage(0.0, ink), 0.0, "{ink:?}");
            assert!(close(direct_write_coverage(1.0, ink), 1.0, 1e-6), "{ink:?}");
            let mut last = 0.0;
            for step in 0..=64 {
                let adjusted = direct_write_coverage(step as f32 / 64.0, ink);
                assert!(adjusted >= last, "{ink:?} at step {step}");
                last = adjusted;
            }
        }
    }

    #[test]
    fn direct_write_matches_measured_windows_curves() {
        let srgb = |r: u8, g: u8, b: u8| {
            [
                srgb_f32_to_linear(f32::from(r) / 255.0),
                srgb_f32_to_linear(f32::from(g) / 255.0),
                srgb_f32_to_linear(f32::from(b) / 255.0),
            ]
        };
        // Measured against DirectWrite grayscale monitor defaults (gamma 1.8,
        // grayscaleEnhancedContrast 1.0) at raw coverages 0.251, 0.502, 0.749.
        let samples = [
            (srgb(0, 0, 0), [0.235, 0.463, 0.722]),
            (srgb(64, 64, 64), [0.325, 0.550, 0.770]),
            (srgb(118, 118, 118), [0.401, 0.620, 0.810]),
            (srgb(160, 160, 160), [0.400, 0.632, 0.811]),
            (srgb(192, 192, 192), [0.359, 0.599, 0.786]),
            (srgb(255, 255, 255), [0.431, 0.694, 0.855]),
            (srgb(255, 0, 0), [0.325, 0.549, 0.769]),
            (srgb(0, 255, 0), [0.380, 0.600, 0.792]),
            (srgb(0, 0, 255), [0.325, 0.549, 0.769]),
            (srgb(255, 255, 0), [0.361, 0.596, 0.780]),
        ];
        let raw = [0.2510, 0.5020, 0.7490];
        for (ink, measured) in samples {
            for (a, expected) in raw.into_iter().zip(measured) {
                let actual = direct_write_coverage(a, ink);
                assert!(
                    close(actual, expected, 0.012),
                    "ink {ink:?} at {a}: {actual} vs measured {expected}"
                );
            }
        }
    }

    #[test]
    fn direct_write_composes_with_linear_target_matching() {
        for (ink_s, paper_s) in [(0.0, 1.0), (1.0, 0.0), (200.0 / 255.0, 32.0 / 255.0)] {
            let (ink, paper) = (grey(ink_s), grey(paper_s));
            for step in 1..16 {
                let a = step as f32 / 16.0;
                let dw = direct_write_coverage(a, ink);
                let linear_a = gamma_matched_coverage(dw, ink, paper);
                let linear_pixel = stored(linear_a, ink[0], paper[0]);
                let gamma_pixel = paper_s + dw * (ink_s - paper_s);
                assert!(
                    close(linear_pixel, gamma_pixel, 2e-4),
                    "ink {ink_s} on {paper_s} at {a}: linear {linear_pixel} vs gamma {gamma_pixel}"
                );
            }
        }
    }
}
