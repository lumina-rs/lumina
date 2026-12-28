//! The default script → Google Fonts family table.
//!
//! This is the only static piece of the zero-config fallback: which css2
//! family to consult when a codepoint has no coverage. The actual slice
//! URLs and precise ranges come from Google's CSS at runtime
//! ([`css`](super::css)); this table only needs to be right about which
//! *family* owns a script, so its ranges are whole Unicode blocks.
//!
//! Han unification is resolved here: the shared Han blocks appear under
//! four families with locale tags, and per-codepoint selection prefers the
//! family matching the user locale (`zh-TW` → TC, `ja` → JP, ...), falling
//! back to table order (Simplified Chinese first, by user population) when
//! the locale says nothing.

use std::ops::RangeInclusive;

use super::locale_has_prefix;

/// A Google Fonts family responsible for a set of Unicode blocks.
#[derive(Debug)]
#[non_exhaustive]
pub struct FallbackFamily {
    /// css2 family name, e.g. `"Noto Sans JP"`.
    pub name: &'static str,
    /// BCP-47 tags this family is preferred for; empty = any locale.
    /// Same semantics as [`FontSlice::locales`](super::FontSlice::locales).
    pub locales: &'static [&'static str],
    /// Unicode blocks the family owns.
    pub ranges: &'static [RangeInclusive<u32>],
}

impl FallbackFamily {
    fn covers(&self, ch: char) -> bool {
        let cp = u32::from(ch);
        self.ranges.iter().any(|r| r.contains(&cp))
    }

    /// Length of the longest of this family's tags that prefixes the user
    /// locale — the BCP-47 best-match score. `None` when nothing matches.
    /// A locale-neutral family (no tags) scores `Some(0)`: it matches any
    /// locale but loses to any tagged match.
    fn locale_match_len(&self, user_locale: &str) -> Option<usize> {
        if self.locales.is_empty() {
            return Some(0);
        }
        self.locales
            .iter()
            .filter(|tag| locale_has_prefix(user_locale, tag))
            .map(|tag| tag.len())
            .max()
    }
}

/// Han blocks shared by the four CJK families.
const HAN: &[RangeInclusive<u32>] = &[
    0x2E80..=0x2FDF,   // CJK radicals + Kangxi radicals
    0x3000..=0x303F,   // CJK symbols and punctuation
    0x31C0..=0x31EF,   // CJK strokes
    0x3400..=0x4DBF,   // Extension A
    0x4E00..=0x9FFF,   // Unified ideographs
    0xF900..=0xFAFF,   // Compatibility ideographs
    0xFF00..=0xFFEF,   // Halfwidth and fullwidth forms
    0x20000..=0x2FA1F, // Extensions B..F + supplement
];

/// Han plus the Japanese kana blocks.
const HAN_AND_KANA: &[RangeInclusive<u32>] = &[
    0x2E80..=0x2FDF,
    0x3000..=0x303F,
    0x3040..=0x309F, // Hiragana
    0x30A0..=0x30FF, // Katakana
    0x31C0..=0x31EF,
    0x31F0..=0x31FF, // Katakana phonetic extensions
    0x3400..=0x4DBF,
    0x4E00..=0x9FFF,
    0xF900..=0xFAFF,
    0xFF00..=0xFFEF,
    0x20000..=0x2FA1F,
];

/// Han plus the Korean Hangul blocks.
const HAN_AND_HANGUL: &[RangeInclusive<u32>] = &[
    0x1100..=0x11FF, // Hangul jamo
    0x2E80..=0x2FDF,
    0x3000..=0x303F,
    0x3130..=0x318F, // Hangul compatibility jamo
    0x3400..=0x4DBF,
    0x4E00..=0x9FFF,
    0xA960..=0xA97F, // Jamo extended-A
    0xAC00..=0xD7AF, // Hangul syllables
    0xD7B0..=0xD7FF, // Jamo extended-B
    0xF900..=0xFAFF,
    0xFF00..=0xFFEF,
    0x20000..=0x2FA1F,
];

/// The default table. Selection is BCP-47 longest-tag-match
/// ([`family_for`]), so order only breaks ties:
///
/// - Han unification: SC carries the bare `zh` tag, TC the specific
///   Traditional tags. A `zh-TW` locale matches both (`zh` is a prefix of
///   `zh-TW`), but TC's `zh-TW` is the longer match and wins; plain
///   `zh`/`zh-CN` match only SC. A locale with no CJK signal (`en-US`)
///   matches no tags, and table order makes SC the Han default.
/// - Kana blocks exist only under JP and Hangul only under KR, so Japanese
///   or Korean text fetches those families regardless of locale.
// A script covered by a single block is still a list of blocks; the lint
// reads a one-element range array as a mistaken `Vec` of the range's values.
#[allow(clippy::single_range_in_vec_init)]
pub const DEFAULT_FAMILIES: &[FallbackFamily] = &[
    FallbackFamily {
        name: "Noto Sans SC",
        locales: &["zh"],
        ranges: HAN,
    },
    FallbackFamily {
        name: "Noto Sans TC",
        locales: &["zh-TW", "zh-HK", "zh-MO", "zh-Hant"],
        ranges: HAN,
    },
    FallbackFamily {
        name: "Noto Sans JP",
        locales: &["ja"],
        ranges: HAN_AND_KANA,
    },
    FallbackFamily {
        name: "Noto Sans KR",
        locales: &["ko"],
        ranges: HAN_AND_HANGUL,
    },
    FallbackFamily {
        name: "Noto Sans Arabic",
        locales: &[],
        ranges: &[
            0x0600..=0x06FF,
            0x0750..=0x077F,
            0x08A0..=0x08FF,
            0xFB50..=0xFDFF,
            0xFE70..=0xFEFF,
        ],
    },
    FallbackFamily {
        name: "Noto Sans Hebrew",
        locales: &[],
        ranges: &[0x0590..=0x05FF, 0xFB1D..=0xFB4F],
    },
    FallbackFamily {
        name: "Noto Sans Devanagari",
        locales: &[],
        ranges: &[0x0900..=0x097F, 0xA8E0..=0xA8FF],
    },
    FallbackFamily {
        name: "Noto Sans Bengali",
        locales: &[],
        ranges: &[0x0980..=0x09FF],
    },
    FallbackFamily {
        name: "Noto Sans Gurmukhi",
        locales: &[],
        ranges: &[0x0A00..=0x0A7F],
    },
    FallbackFamily {
        name: "Noto Sans Gujarati",
        locales: &[],
        ranges: &[0x0A80..=0x0AFF],
    },
    FallbackFamily {
        name: "Noto Sans Oriya",
        locales: &[],
        ranges: &[0x0B00..=0x0B7F],
    },
    FallbackFamily {
        name: "Noto Sans Tamil",
        locales: &[],
        ranges: &[0x0B80..=0x0BFF],
    },
    FallbackFamily {
        name: "Noto Sans Telugu",
        locales: &[],
        ranges: &[0x0C00..=0x0C7F],
    },
    FallbackFamily {
        name: "Noto Sans Kannada",
        locales: &[],
        ranges: &[0x0C80..=0x0CFF],
    },
    FallbackFamily {
        name: "Noto Sans Malayalam",
        locales: &[],
        ranges: &[0x0D00..=0x0D7F],
    },
    FallbackFamily {
        name: "Noto Sans Sinhala",
        locales: &[],
        ranges: &[0x0D80..=0x0DFF],
    },
    FallbackFamily {
        name: "Noto Sans Thai",
        locales: &[],
        ranges: &[0x0E00..=0x0E7F],
    },
    FallbackFamily {
        name: "Noto Sans Lao",
        locales: &[],
        ranges: &[0x0E80..=0x0EFF],
    },
    FallbackFamily {
        name: "Noto Sans Myanmar",
        locales: &[],
        ranges: &[0x1000..=0x109F, 0xAA60..=0xAA7F],
    },
    FallbackFamily {
        name: "Noto Sans Georgian",
        locales: &[],
        ranges: &[0x10A0..=0x10FF, 0x1C90..=0x1CBF],
    },
    FallbackFamily {
        name: "Noto Sans Armenian",
        locales: &[],
        ranges: &[0x0530..=0x058F, 0xFB13..=0xFB17],
    },
    FallbackFamily {
        name: "Noto Sans Ethiopic",
        locales: &[],
        ranges: &[0x1200..=0x137F, 0x1380..=0x139F, 0x2D80..=0x2DDF],
    },
    FallbackFamily {
        name: "Noto Sans Khmer",
        locales: &[],
        ranges: &[0x1780..=0x17FF, 0x19E0..=0x19FF],
    },
    // Google Fonts serves Noto Color Emoji as pure COLRv1 (zero v0 fallback
    // layers), so only enroll it when the COLRv1 rasterizer is compiled in —
    // otherwise fallback would download slices that render blank.
    #[cfg(feature = "color-fonts")]
    FallbackFamily {
        name: "Noto Color Emoji",
        locales: &[],
        ranges: &[
            0x2600..=0x26FF,   // Miscellaneous Symbols
            0x2700..=0x27BF,   // Dingbats
            0x1F1E6..=0x1F1FF, // Regional Indicator Symbols (flags)
            0x1F300..=0x1F5FF, // Miscellaneous Symbols and Pictographs
            0x1F600..=0x1F64F, // Emoticons
            0x1F680..=0x1F6FF, // Transport and Map Symbols
            0x1F900..=0x1F9FF, // Supplemental Symbols and Pictographs
            0x1FA70..=0x1FAFF, // Symbols and Pictographs Extended-A
        ],
    },
    // Broad Latin/Greek/Cyrillic sweeper for codepoints past Inter's
    // coverage (rare diacritics, historic blocks). Last on purpose — it
    // must never shadow a script family above.
    FallbackFamily {
        name: "Noto Sans",
        locales: &[],
        ranges: &[
            0x0100..=0x024F, // Latin extended A/B
            0x0370..=0x03FF, // Greek
            0x0400..=0x052F, // Cyrillic + supplement
            0x1E00..=0x1EFF, // Latin extended additional
            0x2C60..=0x2C7F, // Latin extended-C
            0xA720..=0xA7FF, // Latin extended-D
        ],
    },
];

/// Per-codepoint family choice: among covering families, the one whose
/// locale tag best matches the user locale (BCP-47 longest prefix match);
/// families whose tags don't match at all are used only when nothing
/// matches. Ties break by table order. `None` when no family owns the
/// codepoint's block.
pub fn family_for(families: &[FallbackFamily], ch: char, user_locale: &str) -> Option<usize> {
    let mut best: Option<(usize, usize)> = None; // (match_len, index), max by len then min by index
    let mut first_covering = None;
    for (i, family) in families.iter().enumerate() {
        if !family.covers(ch) {
            continue;
        }
        first_covering.get_or_insert(i);
        if let Some(len) = family.locale_match_len(user_locale)
            && best.is_none_or(|(best_len, _)| len > best_len)
        {
            best = Some((len, i));
        }
    }
    best.map(|(_, i)| i).or(first_covering)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name_for(ch: char, locale: &str) -> Option<&'static str> {
        family_for(DEFAULT_FAMILIES, ch, locale).map(|i| DEFAULT_FAMILIES[i].name)
    }

    #[test]
    fn han_unification_follows_locale() {
        assert_eq!(name_for('你', "zh-CN"), Some("Noto Sans SC"));
        assert_eq!(name_for('你', "zh"), Some("Noto Sans SC"));
        assert_eq!(name_for('你', "zh-Hans"), Some("Noto Sans SC"));
        assert_eq!(name_for('你', "zh-TW"), Some("Noto Sans TC"));
        assert_eq!(name_for('你', "zh-Hant"), Some("Noto Sans TC"));
        assert_eq!(name_for('你', "zh-HK"), Some("Noto Sans TC"));
        assert_eq!(name_for('你', "ja-JP"), Some("Noto Sans JP"));
        assert_eq!(name_for('你', "ko"), Some("Noto Sans KR"));
    }

    #[test]
    fn locale_less_han_defaults_to_simplified() {
        assert_eq!(name_for('你', "en-US"), Some("Noto Sans SC"));
    }

    #[test]
    fn kana_and_hangul_ignore_locale() {
        assert_eq!(name_for('あ', "en-US"), Some("Noto Sans JP"));
        assert_eq!(name_for('カ', "zh-CN"), Some("Noto Sans JP"));
        assert_eq!(name_for('한', "en-US"), Some("Noto Sans KR"));
    }

    #[test]
    fn single_family_scripts_resolve() {
        assert_eq!(name_for('ع', "en-US"), Some("Noto Sans Arabic"));
        assert_eq!(name_for('ท', "en-US"), Some("Noto Sans Thai"));
        assert_eq!(name_for('א', "en-US"), Some("Noto Sans Hebrew"));
        assert_eq!(name_for('द', "en-US"), Some("Noto Sans Devanagari"));
    }

    #[test]
    fn uncovered_codepoints_have_no_family() {
        assert_eq!(name_for('\u{E000}', "en-US"), None); // private use
        assert_eq!(name_for('A', "en-US"), None); // ASCII: bundled Inter's job
    }

    #[test]
    fn emoji_fallback_follows_color_fonts_feature() {
        let expected = if cfg!(feature = "color-fonts") {
            Some("Noto Color Emoji")
        } else {
            None
        };
        for ch in ['😀', '🔥', '🚀', '🥳', '🫶', '☀', '❤', '🇺'] {
            assert_eq!(
                name_for(ch, "en-US"),
                expected,
                "codepoint U+{:04X}",
                u32::from(ch)
            );
        }
    }

    #[test]
    fn table_ranges_are_well_formed() {
        for family in DEFAULT_FAMILIES {
            for range in family.ranges {
                assert!(
                    range.start() <= range.end(),
                    "{}: inverted range {range:?}",
                    family.name
                );
            }
        }
    }
}
