//! Whether raster glyphs are fitted to the pixel grid.

/// Whether raster glyphs are fitted to the pixel grid.
///
/// Hinting runs a font's own instructions, which move its stems, x-height
/// and baseline onto whole pixels at each size: at 1x density (a Steam
/// Deck's screen, an ordinary monitor) small text reads crisper. Unhinted
/// glyphs keep their outlines as designed: softer at small sizes on a 1x
/// screen, the way macOS draws text, and the same shape at every size, so
/// they line up with scalable text (which is never hinted) and keep their
/// form while a size animates. At 2x the two are hard to tell apart.
///
/// The setting covers every raster glyph a [`TextRenderer`](crate::text::TextRenderer)
/// draws. A font without hinting instructions draws the same either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GlyphHinting {
    /// Fit outlines to the pixel grid.
    #[default]
    Hinted,
    /// Draw outlines as designed.
    Unhinted,
}

impl GlyphHinting {
    /// The flags a glyph's cache key carries for this setting. A hinted and
    /// an unhinted raster of one glyph are different pixels, so the flag is
    /// part of the key the atlas stores them under.
    pub(crate) fn cache_key_flags(self) -> cosmic_text::CacheKeyFlags {
        match self {
            Self::Hinted => cosmic_text::CacheKeyFlags::empty(),
            Self::Unhinted => cosmic_text::CacheKeyFlags::DISABLE_HINTING,
        }
    }
}
