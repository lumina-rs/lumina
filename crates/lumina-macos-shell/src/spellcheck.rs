//! Native macOS `NSSpellChecker` integration.
//!
//! Converts AppKit's UTF-16 `NSRange` offsets exactly into Rust UTF-8 byte
//! offsets across ASCII, accented Latin, CJK, and 4-byte emoji surrogate pairs
//! without ever panicking or splitting a UTF-8 character boundary.
//!
//! On non-macOS targets every function is a safe no-op.

/// UTF-8 byte range of a misspelled word within the checked input string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MisspelledRange {
    /// Inclusive UTF-8 byte start offset (guaranteed on a char boundary).
    pub start: usize,
    /// Exclusive UTF-8 byte end offset (guaranteed on a char boundary).
    pub end: usize,
}

/// Checks `text` for spelling errors using macOS `NSSpellChecker`.
///
/// Pass `language: Some("en_US")` to pin a language or `None` to use the
/// user's configured macOS spelling language(s). Returns all misspelled word
/// ranges as exact UTF-8 byte offsets into `text`.
///
/// Returns an empty `Vec` on non-macOS targets or for empty input.
pub fn check_spelling(text: &str, language: Option<&str>) -> Vec<MisspelledRange> {
    #[cfg(target_os = "macos")]
    {
        macos_spellcheck::check_spelling(text, language)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, language);
        Vec::new()
    }
}

/// Returns ranked spelling suggestions for the UTF-8 byte slice
/// `byte_start..byte_end` within `text`.
///
/// Returns an empty `Vec` on non-macOS targets, for empty/invalid ranges, or
/// when macOS has no suggestions.
pub fn guesses_for_range(
    text: &str,
    byte_start: usize,
    byte_end: usize,
    language: Option<&str>,
) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        macos_spellcheck::guesses_for_range(text, byte_start, byte_end, language)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (text, byte_start, byte_end, language);
        Vec::new()
    }
}

/// Adds `word` to the user's macOS learned-words dictionary.
///
/// Returns `true` when forwarded to `NSSpellChecker`; returns `false` on
/// non-macOS targets or when `word` is empty.
pub fn learn_word(word: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_spellcheck::learn_word(word)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = word;
        false
    }
}

/// Marks `word` as ignored for the current Lumina process's spell-check
/// document tag.
///
/// Returns `true` when forwarded to `NSSpellChecker`; returns `false` on
/// non-macOS targets or when `word` is empty.
pub fn ignore_word(word: &str) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos_spellcheck::ignore_word(word)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = word;
        false
    }
}

/// Converts a UTF-16 code-unit offset in `text` to the nearest valid UTF-8
/// byte offset, never panicking or splitting a multi-byte character.
///
/// If `utf16_offset` lands inside a surrogate pair (second UTF-16 code unit of
/// a 4-byte UTF-8 scalar), `snap_up` controls whether it snaps to the end
/// (`true`) or start (`false`) of that scalar.
pub(crate) fn utf16_offset_to_utf8(text: &str, utf16_offset: usize, snap_up: bool) -> usize {
    let mut u16_pos = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if u16_pos == utf16_offset {
            return byte_idx;
        }
        let next_u16 = u16_pos.saturating_add(ch.len_utf16());
        if utf16_offset < next_u16 {
            return if snap_up {
                byte_idx + ch.len_utf8()
            } else {
                byte_idx
            };
        }
        u16_pos = next_u16;
    }
    text.len()
}

/// Converts a UTF-8 byte range `byte_start..byte_end` into a UTF-16
/// `(location, length)` pair. Returns `None` if the range is empty, reversed,
/// out of bounds, or not aligned on UTF-8 character boundaries.
pub(crate) fn utf8_range_to_utf16(
    text: &str,
    byte_start: usize,
    byte_end: usize,
) -> Option<(usize, usize)> {
    if byte_start >= byte_end
        || byte_end > text.len()
        || !text.is_char_boundary(byte_start)
        || !text.is_char_boundary(byte_end)
    {
        return None;
    }
    let prefix = text.get(..byte_start)?;
    let slice = text.get(byte_start..byte_end)?;
    let location = prefix.encode_utf16().count();
    let length = slice.encode_utf16().count();
    (length > 0).then_some((location, length))
}

#[cfg(target_os = "macos")]
mod macos_spellcheck {
    use std::sync::OnceLock;

    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSInteger, NSNotFound, NSRange, NSString};

    use super::{MisspelledRange, utf8_range_to_utf16, utf16_offset_to_utf8};

    fn document_tag() -> NSInteger {
        static TAG: OnceLock<NSInteger> = OnceLock::new();
        *TAG.get_or_init(NSSpellChecker::uniqueSpellDocumentTag)
    }

    pub(super) fn check_spelling(text: &str, language: Option<&str>) -> Vec<MisspelledRange> {
        if text.is_empty() {
            return Vec::new();
        }
        let checker = NSSpellChecker::sharedSpellChecker();
        let tag = document_tag();
        let ns_text = NSString::from_str(text);
        let total_utf16 = ns_text.length();
        if total_utf16 == 0 {
            return Vec::new();
        }
        // Passing `nil` for `language` to `checkSpellingOfString:startingAt:language:...`
        // returns `NSNotFound` on macOS when `automaticallyIdentifiesLanguages` is active;
        // resolving `checker.language()` uses the user's configured default language reliably.
        let ns_lang = match language {
            Some(lang) if !lang.is_empty() => NSString::from_str(lang),
            _ => checker.language(),
        };
        let mut results = Vec::new();
        let mut offset = 0usize;

        while offset < total_utf16 {
            let Ok(start_arg) = NSInteger::try_from(offset) else {
                break;
            };
            // SAFETY: `word_count` is explicitly documented by AppKit as nullable;
            // `ns_text` and `ns_lang` are valid live `NSString` references.
            #[allow(unsafe_code)]
            let range: NSRange = unsafe {
                checker.checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount(
                    &ns_text,
                    start_arg,
                    Some(&ns_lang),
                    false,
                    tag,
                    std::ptr::null_mut(),
                )
            };

            // `NSNotFound` is `NSInteger::MAX` cast to `usize` in `NSRange.location`.
            if range.location == NSNotFound.cast_unsigned() || range.length == 0 {
                break;
            }
            let Some(u16_end) = range.location.checked_add(range.length) else {
                break;
            };
            if u16_end > total_utf16 {
                break;
            }

            let start = utf16_offset_to_utf8(text, range.location, false);
            let end = utf16_offset_to_utf8(text, u16_end, true);
            if start < end && end <= text.len() {
                results.push(MisspelledRange { start, end });
            }

            // Guarantee strictly forward progress even on degenerate inputs.
            if u16_end <= offset {
                break;
            }
            offset = u16_end;
        }

        results
    }

    pub(super) fn guesses_for_range(
        text: &str,
        byte_start: usize,
        byte_end: usize,
        language: Option<&str>,
    ) -> Vec<String> {
        let Some((location, length)) = utf8_range_to_utf16(text, byte_start, byte_end) else {
            return Vec::new();
        };
        let checker = NSSpellChecker::sharedSpellChecker();
        let tag = document_tag();
        let ns_text = NSString::from_str(text);
        let ns_lang = match language {
            Some(lang) if !lang.is_empty() => NSString::from_str(lang),
            _ => checker.language(),
        };
        let range = NSRange::new(location, length);
        checker
            .guessesForWordRange_inString_language_inSpellDocumentWithTag(
                range,
                &ns_text,
                Some(&ns_lang),
                tag,
            )
            .map(|arr| arr.iter().map(|s| s.to_string()).collect())
            .unwrap_or_default()
    }

    pub(super) fn learn_word(word: &str) -> bool {
        if word.trim().is_empty() {
            return false;
        }
        let checker = NSSpellChecker::sharedSpellChecker();
        let ns_word = NSString::from_str(word);
        checker.learnWord(&ns_word);
        true
    }

    pub(super) fn ignore_word(word: &str) -> bool {
        if word.trim().is_empty() {
            return false;
        }
        let checker = NSSpellChecker::sharedSpellChecker();
        let tag = document_tag();
        let ns_word = NSString::from_str(word);
        checker.ignoreWord_inSpellDocumentWithTag(&ns_word, tag);
        true
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn utf16_utf8_conversion_handles_ascii_accented_cjk_and_emoji() {
        // '🎉' = 4 UTF-8 bytes, 2 UTF-16 units
        // '🚀' = 4 UTF-8 bytes, 2 UTF-16 units
        // 'é'  = 2 UTF-8 bytes, 1 UTF-16 unit
        // '漢' = 3 UTF-8 bytes, 1 UTF-16 unit
        let s = "🎉🚀 é漢 Teh";
        // UTF-16 layout: 🎉(0..2) 🚀(2..4) ' '(4) é(5) 漢(6) ' '(7) T(8) e(9) h(10)
        let teh_start = s.find("Teh").unwrap_or(0);
        assert_eq!(utf16_offset_to_utf8(s, 8, false), teh_start);
        assert_eq!(utf16_offset_to_utf8(s, 11, true), s.len());
        assert_eq!(utf8_range_to_utf16(s, teh_start, s.len()), Some((8, 3)));

        // Surrogate-interior offset snaps cleanly to valid UTF-8 char boundaries.
        assert_eq!(utf16_offset_to_utf8(s, 1, false), 0);
        assert_eq!(utf16_offset_to_utf8(s, 1, true), 4);
        assert!(s.is_char_boundary(utf16_offset_to_utf8(s, 1, false)));
        assert!(s.is_char_boundary(utf16_offset_to_utf8(s, 1, true)));

        // Out-of-bounds or invalid boundary ranges return None.
        assert_eq!(utf8_range_to_utf16(s, 1, 4), None);
        assert_eq!(utf8_range_to_utf16(s, 5, 5), None);
        assert_eq!(utf8_range_to_utf16(s, 0, s.len() + 1), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_flags_ascii_typos_and_returns_english_suggestions() {
        let text = "Teh quik brwn fox";
        let ranges = check_spelling(text, Some("en_US"));
        let flagged: Vec<&str> = ranges.iter().map(|r| &text[r.start..r.end]).collect();
        assert!(
            flagged.contains(&"Teh") && flagged.contains(&"quik") && flagged.contains(&"brwn"),
            "expected typos in {text:?}, got {flagged:?}"
        );

        let quik_range = ranges
            .iter()
            .find(|r| &text[r.start..r.end] == "quik")
            .copied();
        assert!(quik_range.is_some());
        if let Some(r) = quik_range {
            let guesses = guesses_for_range(text, r.start, r.end, Some("en_US"));
            assert!(
                guesses.iter().any(|g| g.eq_ignore_ascii_case("quick")),
                "expected 'quick' among suggestions for 'quik', got {guesses:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_handles_emoji_and_multibyte_prefixes_with_exact_utf8_slices() {
        let text = "🎉🚀 Café Teh wrld";
        let ranges = check_spelling(text, Some("en_US"));
        assert!(!ranges.is_empty(), "expected typos in {text:?}");
        for r in &ranges {
            assert!(text.is_char_boundary(r.start));
            assert!(text.is_char_boundary(r.end));
            assert!(r.start < r.end);
        }
        let flagged: Vec<&str> = ranges.iter().map(|r| &text[r.start..r.end]).collect();
        assert!(
            flagged.contains(&"Teh") && flagged.contains(&"wrld"),
            "expected 'Teh' and 'wrld' after emoji/accented prefix, got {flagged:?}"
        );

        if let Some(wrld) = ranges.iter().find(|r| &text[r.start..r.end] == "wrld") {
            let guesses = guesses_for_range(text, wrld.start, wrld.end, Some("en_US"));
            assert!(
                guesses.iter().any(|g| g.eq_ignore_ascii_case("world")),
                "expected 'world' among suggestions for 'wrld', got {guesses:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_returns_empty_for_valid_english() {
        let ranges = check_spelling(
            "The quick brown fox jumps over the lazy dog.",
            Some("en_US"),
        );
        assert!(ranges.is_empty(), "unexpected misspellings: {ranges:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_default_language_none_flags_typos_and_suggests_guesses() {
        let text = "Lumina renders crisp teh text with nativ macOS spelcheck.";
        let ranges = check_spelling(text, None);
        let flagged: Vec<&str> = ranges.iter().map(|r| &text[r.start..r.end]).collect();
        assert!(
            flagged.contains(&"teh")
                && flagged.contains(&"nativ")
                && flagged.contains(&"spelcheck"),
            "expected typos with language=None in {text:?}, got {flagged:?}"
        );
        if let Some(teh) = ranges.iter().find(|r| &text[r.start..r.end] == "teh") {
            let guesses = guesses_for_range(text, teh.start, teh.end, None);
            assert!(
                guesses.iter().any(|g| g.eq_ignore_ascii_case("the")),
                "expected 'the' among suggestions for 'teh' with language=None, got {guesses:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_ignore_word_suppresses_subsequent_checks() {
        let word = "luminaqxzzignoretest";
        let before = check_spelling(word, Some("en_US"));
        assert_eq!(before.len(), 1);
        assert!(ignore_word(word));
        let after = check_spelling(word, Some("en_US"));
        assert!(after.is_empty(), "ignored word should not be flagged again");
    }
}
