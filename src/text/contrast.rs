//! Whether glyph coverage carries a platform's contrast and gamma curve.

/// Whether glyph coverage carries a platform's contrast and gamma curve.
///
/// Windows's DirectWrite blends text with a 1.8 gamma curve and dark-ink
/// contrast enhancement (`grayscaleEnhancedContrast = 1.0`), which keeps black
/// on white near plain encoded-sRGB weight while making light text on dark
/// backgrounds 7–16% heavier than an unadjusted blend. Without that curve,
/// dark-mode text looks thin beside native Windows apps and browsers.
///
/// The setting covers every monochrome glyph a compositor draws — plain
/// raster, styled raster, and distance-field text — on both gamma and linear
/// targets. Shadows and colour emoji are left as they are.
///
/// A [`Renderer`](crate::backend::Renderer)'s window starts with
/// [`GlyphContrast::platform`], what the platform's own text does. Everything
/// else (a [`Compositor`](crate::compositor::Compositor) built directly, a
/// headless frame) starts [`Unadjusted`](Self::Unadjusted), on every platform
/// alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum GlyphContrast {
    /// Blend glyph coverage as rasterized, without platform contrast shaping.
    #[default]
    Unadjusted,
    /// Apply DirectWrite's grayscale contrast enhancement (`1.0`) and
    /// gamma-1.8 alpha correction before blending
    /// (`math::text_blend::direct_write_coverage`).
    DirectWrite,
}

impl GlyphContrast {
    /// What this platform's own text does: [`DirectWrite`](Self::DirectWrite)
    /// on Windows, a browser on Windows included, and
    /// [`Unadjusted`](Self::Unadjusted) elsewhere.
    pub fn platform() -> Self {
        if crate::platform::host_is_windows() {
            Self::DirectWrite
        } else {
            Self::Unadjusted
        }
    }

    /// Adjusts `coverage` for a glyph drawn in `ink` (linear RGB).
    pub fn coverage(self, coverage: f32, ink: [f32; 3]) -> f32 {
        match self {
            Self::Unadjusted => coverage.clamp(0.0, 1.0),
            Self::DirectWrite => crate::math::text_blend::direct_write_coverage(coverage, ink),
        }
    }

    /// Shader uniform flag: `0` for unadjusted, `1` for DirectWrite.
    pub(crate) fn shader_flag(self) -> u32 {
        match self {
            Self::Unadjusted => 0,
            Self::DirectWrite => 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLACK: [f32; 3] = [0.0; 3];
    const WHITE: [f32; 3] = [1.0; 3];

    #[test]
    fn unadjusted_leaves_coverage_alone() {
        for a in [0.0, 0.25, 0.5, 0.75, 1.0] {
            assert_eq!(GlyphContrast::Unadjusted.coverage(a, BLACK), a);
            assert_eq!(GlyphContrast::Unadjusted.coverage(a, WHITE), a);
        }
    }

    #[test]
    fn direct_write_lifts_light_ink_and_keeps_black_close() {
        let white_half = GlyphContrast::DirectWrite.coverage(0.5, WHITE);
        let black_half = GlyphContrast::DirectWrite.coverage(0.5, BLACK);
        assert!(white_half > 0.65, "white on black lifts: {white_half}");
        assert!(
            (black_half - 0.46).abs() < 0.02,
            "black on white stays near half: {black_half}"
        );
    }

    #[test]
    fn windows_uses_direct_write_and_other_platforms_stay_unadjusted() {
        let expected = if cfg!(target_os = "windows") {
            GlyphContrast::DirectWrite
        } else {
            GlyphContrast::Unadjusted
        };
        assert_eq!(GlyphContrast::platform(), expected);
    }
}
