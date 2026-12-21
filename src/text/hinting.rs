//! Whether raster glyphs are fitted to the pixel grid.

/// Whether raster glyphs are fitted to the pixel grid.
///
/// Hinting runs a font's own instructions, which move its stems, x-height
/// and baseline onto whole pixels at each size: at 1x density (a Steam
/// Deck's screen, an ordinary monitor) small text reads crisper. Unhinted
/// glyphs keep their outlines as designed: softer at small sizes on a 1x
/// screen, and the same shape at every size, so they line up with scalable
/// text (which is never hinted) and keep their form while a size animates.
/// At 2x the two are hard to tell apart.
///
/// The setting covers every raster glyph a [`TextRenderer`](crate::text::TextRenderer)
/// draws. A font without hinting instructions draws the same either way.
///
/// A [`Renderer`](crate::backend::Renderer)'s window starts with
/// [`GlyphHinting::platform`], what the platform's own text does. Everything
/// else (a [`Compositor`](crate::compositor::Compositor) built directly, a
/// headless frame) starts hinted, on every platform alike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum GlyphHinting {
    /// Fit outlines to the pixel grid.
    #[default]
    Hinted,
    /// Draw outlines as designed.
    Unhinted,
    /// Fit outlines to the pixel grid at whole sizes up to 18 device pixels
    /// per em and draw them as designed at every other size, which are the
    /// sizes macOS fits its own text to pixel rows at. On a 2x display that
    /// is text of 9 px and under, so nearly all of it is drawn as designed.
    SmallWholeSizes,
}

/// The largest size [`GlyphHinting::SmallWholeSizes`] fits to the grid, in
/// device pixels per em. Measured, not chosen: Core Text on macOS 27.2 drew
/// lowercase a whole number of rows tall at each whole size from 10 to 18,
/// and as the outline has it at 19 and over and at the half sizes between,
/// at 1x and at 2x, in a font with hinting instructions and in one without.
const LARGEST_FITTED_PX_PER_EM: f32 = 18.0;

impl GlyphHinting {
    /// What this platform's own text does: [`SmallWholeSizes`](Self::SmallWholeSizes)
    /// on Apple platforms (macOS, iOS, and iPadOS — browsers included, so 2x/3x
    /// Retina text draws unhinted alongside Core Text and WebKit), and
    /// [`Hinted`](Self::Hinted) elsewhere.
    pub fn platform() -> Self {
        if crate::platform::host_is_apple() {
            Self::SmallWholeSizes
        } else {
            Self::Hinted
        }
    }

    /// Whether a glyph drawn at `device_px_per_em` is fitted to the grid.
    pub fn fits(self, device_px_per_em: f32) -> bool {
        match self {
            Self::Hinted => true,
            Self::Unhinted => false,
            Self::SmallWholeSizes => {
                device_px_per_em <= LARGEST_FITTED_PX_PER_EM && device_px_per_em.fract() == 0.0
            }
        }
    }

    /// The flags the cache key of a glyph drawn at `device_px_per_em`
    /// carries for this setting. A hinted and an unhinted raster of one
    /// glyph are different pixels, so the flag is part of the key the atlas
    /// stores them under.
    pub(crate) fn cache_key_flags(self, device_px_per_em: f32) -> cosmic_text::CacheKeyFlags {
        if self.fits(device_px_per_em) {
            cosmic_text::CacheKeyFlags::empty()
        } else {
            cosmic_text::CacheKeyFlags::DISABLE_HINTING
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic_text::CacheKeyFlags;

    #[test]
    fn hinted_and_unhinted_do_not_look_at_the_size() {
        for size in [9.0, 13.0, 13.5, 18.0, 19.0, 64.0] {
            assert!(GlyphHinting::Hinted.fits(size));
            assert!(!GlyphHinting::Unhinted.fits(size));
        }
    }

    #[test]
    fn small_whole_sizes_are_fitted_and_no_others() {
        let hinting = GlyphHinting::SmallWholeSizes;
        for size in [10.0, 13.0, 16.0, 18.0] {
            assert!(hinting.fits(size), "{size}");
        }
        for size in [19.0, 20.0, 26.0, 64.0] {
            assert!(
                !hinting.fits(size),
                "{size} is over the largest fitted size"
            );
        }
        for size in [12.5, 13.5, 16.25, 17.999] {
            assert!(!hinting.fits(size), "{size} is not a whole size");
        }
    }

    #[test]
    fn an_unfitted_glyph_is_keyed_apart_from_a_fitted_one() {
        let hinting = GlyphHinting::SmallWholeSizes;
        assert_eq!(hinting.cache_key_flags(13.0), CacheKeyFlags::empty());
        assert_eq!(
            hinting.cache_key_flags(26.0),
            CacheKeyFlags::DISABLE_HINTING
        );
        assert_eq!(
            GlyphHinting::Hinted.cache_key_flags(26.0),
            CacheKeyFlags::empty()
        );
        assert_eq!(
            GlyphHinting::Unhinted.cache_key_flags(13.0),
            CacheKeyFlags::DISABLE_HINTING
        );
    }

    #[test]
    fn macos_fits_small_whole_sizes_and_other_platforms_hint() {
        let expected = if cfg!(target_os = "macos") {
            GlyphHinting::SmallWholeSizes
        } else {
            GlyphHinting::Hinted
        };
        assert_eq!(GlyphHinting::platform(), expected);
    }
}
