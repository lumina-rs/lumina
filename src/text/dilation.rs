//! Whether glyphs are drawn heavier than their outlines.

/// Whether glyphs are drawn heavier than their outlines.
///
/// macOS thickens the text it draws unless an application turns that off,
/// and calls it font smoothing: every edge of a glyph's outline moves outward
/// by a distance set by the glyph's size and the luminance of its ink, light
/// ink the farthest. Text drawn from the outlines alone looks thin beside a
/// Mac's own, by an eighth of its weight for black on white and a third for
/// white on black at reading sizes.
///
/// The setting covers every glyph a [`TextRenderer`](crate::text::TextRenderer)
/// draws from an outline, raster or distance field. A glyph fitted to the
/// pixel grid (see [`GlyphHinting`](crate::text::GlyphHinting)) keeps the
/// height it was fitted to and thickens within it. An emoji is drawn as its
/// font has it either way.
///
/// A [`Renderer`](crate::backend::Renderer)'s window starts with
/// [`GlyphDilation::platform`], what the platform's own text does. Everything
/// else (a [`Compositor`](crate::compositor::Compositor) built directly, a
/// headless frame) starts undilated, on every platform alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum GlyphDilation {
    /// Draw outlines as designed.
    #[default]
    Undilated,
    /// Move outlines outward by the ink's luminance and the glyph's size, as
    /// macOS's font smoothing does: at most 0.3 device pixels on each side,
    /// which white ink reaches at 19 device pixels per em and black at 52.
    /// Text in one colour is one weight; text whose colour animates changes
    /// weight at four luminances on the way from black to white. A raster
    /// glyph drawn larger than
    /// [`MAX_RASTER_PX_PER_EM`](crate::text::MAX_RASTER_PX_PER_EM) is the
    /// dilated glyph of that size enlarged, so its outline moves as many
    /// times farther as it is stretched.
    ByInkAndSize,
}

impl GlyphDilation {
    /// What this platform's own text does: [`ByInkAndSize`](Self::ByInkAndSize)
    /// on macOS, a browser on a Mac included, and [`Undilated`](Self::Undilated)
    /// elsewhere.
    pub fn platform() -> Self {
        if crate::platform::host_is_macos() {
            Self::ByInkAndSize
        } else {
            Self::Undilated
        }
    }

    /// This setting as a web page's own text has it: [`Undilated`](Self::Undilated)
    /// where the page turns font smoothing off, and unchanged otherwise.
    ///
    /// The two arguments are the computed `-webkit-font-smoothing` and
    /// `-moz-osx-font-smoothing` of the element the text is drawn into. Both
    /// are inherited, so they carry what the page around it chose. A page
    /// that sets `antialiased` (or `none`), which pages pair with Firefox's
    /// `grayscale`, has asked for text as its outlines have it.
    pub fn on_a_page(self, webkit_font_smoothing: &str, moz_osx_font_smoothing: &str) -> Self {
        let off = matches!(webkit_font_smoothing, "antialiased" | "none")
            || moz_osx_font_smoothing == "grayscale";
        if off { Self::Undilated } else { self }
    }

    /// How far, in device pixels, every edge of a glyph drawn at
    /// `device_px_per_em` in `ink` (linear RGB) moves outward.
    pub fn px(self, device_px_per_em: f32, ink: [f32; 3]) -> f32 {
        match self {
            Self::Undilated => 0.0,
            Self::ByInkAndSize => crate::math::glyph_dilation::ink_dilation(device_px_per_em, ink),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 3] = [1.0; 3];
    const BLACK: [f32; 3] = [0.0; 3];

    #[test]
    fn undilated_moves_no_outline() {
        for size in [9.0, 13.0, 26.0, 64.0] {
            assert_eq!(GlyphDilation::Undilated.px(size, WHITE), 0.0);
            assert_eq!(GlyphDilation::Undilated.px(size, BLACK), 0.0);
        }
    }

    #[test]
    fn light_ink_is_moved_farther_than_dark() {
        let dilation = GlyphDilation::ByInkAndSize;
        for size in [9.0, 13.0, 26.0] {
            assert!(dilation.px(size, BLACK) > 0.0, "{size}");
            assert!(
                dilation.px(size, WHITE) > dilation.px(size, BLACK),
                "{size}"
            );
        }
    }

    #[test]
    fn a_page_that_turns_font_smoothing_off_is_not_dilated() {
        let dilated = GlyphDilation::ByInkAndSize;
        for (webkit, moz) in [("auto", "auto"), ("", ""), ("subpixel-antialiased", "auto")] {
            assert_eq!(
                dilated.on_a_page(webkit, moz),
                dilated,
                "{webkit:?} {moz:?}"
            );
        }
        for (webkit, moz) in [
            ("antialiased", "auto"),
            ("none", ""),
            ("", "grayscale"),
            ("grayscale", "grayscale"),
        ] {
            assert_eq!(
                dilated.on_a_page(webkit, moz),
                GlyphDilation::Undilated,
                "{webkit:?} {moz:?}"
            );
        }
        assert_eq!(
            GlyphDilation::Undilated.on_a_page("auto", "auto"),
            GlyphDilation::Undilated,
            "a page does not turn dilation on"
        );
    }

    #[test]
    fn macos_dilates_and_other_platforms_do_not() {
        let expected = if cfg!(target_os = "macos") {
            GlyphDilation::ByInkAndSize
        } else {
            GlyphDilation::Undilated
        };
        assert_eq!(GlyphDilation::platform(), expected);
    }
}
