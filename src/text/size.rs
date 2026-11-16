//! The sizes text is shaped and drawn at.
//!
//! A font size or a line height reaches the engine as a bare `f32`, which can
//! hold what no text has: a size below zero, an infinite one, or no number at
//! all. Each of those counts as zero, as CSS takes a computed length below
//! zero for zero, so every size an app passes draws something definite: a
//! spring that carries a size through zero draws nothing for those frames and
//! comes back.

use cosmic_text::Metrics;

/// `size` as text can have it, in the unit it was given: zero for a size
/// below zero, an infinite one, or one that is not a number.
///
/// An infinite size is no size rather than the largest one: text at
/// `f32::MAX` measures as infinite again, and layout would carry that into
/// everything beside it.
pub(crate) fn drawable_size(size: f32) -> f32 {
    if size.is_finite() && size > 0.0 {
        size
    } else {
        0.0
    }
}

/// The metrics cosmic-text shapes a run of `font_size` and `line_height` at,
/// in device pixels at `scale`.
///
/// cosmic-text asserts that neither is zero, and its scroll pass never
/// settles on lines of no height or less. Zero therefore reaches it as the
/// smallest positive size: glyphs and lines that small cover no pixel, and
/// the run keeps its text, so its cursors and its accessibility runs stay
/// those of the text it was given.
pub(super) fn shaping_metrics(font_size: f32, line_height: f32, scale: f32) -> Metrics {
    Metrics::new(shapeable(font_size * scale), shapeable(line_height * scale))
}

/// A length in device pixels as cosmic-text accepts it.
fn shapeable(device_px: f32) -> f32 {
    drawable_size(device_px).max(f32::MIN_POSITIVE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_text_can_have_is_kept() {
        for size in [0.0, f32::MIN_POSITIVE, 0.01, 14.0, 512.0, 1e30, f32::MAX] {
            assert_eq!(drawable_size(size), size);
        }
    }

    #[test]
    fn a_size_no_text_has_is_zero() {
        let sizes = [
            -0.0,
            -1e-30,
            -14.0,
            f32::MIN,
            f32::NEG_INFINITY,
            f32::INFINITY,
            f32::NAN,
        ];
        for size in sizes {
            let drawn = drawable_size(size);
            assert_eq!(drawn, 0.0, "{size}");
            assert!(drawn.is_sign_positive(), "{size}");
        }
    }

    #[test]
    fn metrics_are_the_run_in_device_pixels() {
        let metrics = shaping_metrics(14.0, 18.0, 2.0);
        assert_eq!((metrics.font_size, metrics.line_height), (28.0, 36.0));
    }

    /// cosmic-text takes any positive finite size, and nothing else.
    #[test]
    fn metrics_are_positive_and_finite_whatever_the_run_asks() {
        let sizes = [
            0.0,
            -0.0,
            -14.0,
            1e-44,
            14.0,
            f32::MAX,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NAN,
        ];
        for font_size in sizes {
            for line_height in sizes {
                for scale in [0.001, 1.0, 2.0, f32::INFINITY] {
                    let metrics = shaping_metrics(font_size, line_height, scale);
                    for length in [metrics.font_size, metrics.line_height] {
                        assert!(
                            length.is_finite() && length > 0.0,
                            "{font_size} / {line_height} at {scale} gave {metrics:?}"
                        );
                    }
                }
            }
        }
    }
}
