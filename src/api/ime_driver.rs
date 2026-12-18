//! Building blocks for platform text-input drivers.
//!
//! A text-input driver sits between a platform's text machinery (browser
//! `beforeinput`/composition events, Android's `InputConnection`) and
//! Lumina's event dispatch. Drivers translate platform edit operations into
//! [`ImeEvent`]s and [`KeyEvent`]s; widgets never see platform vocabulary.
//!
//! This module is deliberately DOM-free and platform-free so the
//! translations are plain functions, unit-tested on the host. The wasm
//! driver ([`web::ime`](crate::web) on `wasm32`) is the first consumer; a
//! future Android driver shares the same vocabulary.

use super::events::{KeyEvent, Modifiers};
use super::ime::ImeEvent;
use super::shortcuts::Key;

/// One event produced by a text-input driver.
///
/// Drivers queue these in arrival order — a committed string queued before a
/// forwarded key must reach the widget first, so both kinds share one stream.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum TextInputEvent {
    /// An IME lifecycle or composition event.
    Ime(ImeEvent),
    /// A key event delivered by the driver because the platform's normal key
    /// path cannot carry it (e.g. soft-keyboard keys that never reach winit).
    Key(KeyEvent),
}

/// A discrete edit operation reported by a platform text-input source.
///
/// This is the meeting point of platform edit vocabularies: the browser's
/// [Input Events](https://www.w3.org/TR/input-events-2/) `inputType` values
/// map here, and Android `InputConnection` calls will too. Word-level delete
/// variants are approximated as single deletes — the widget-side edit-action
/// vocabulary is keyed on modifier chords the driver can't synthesize
/// portably, so the driver reports the base intent.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextEditOp {
    /// Insert text at the caret (typing, paste, drop).
    Insert(String),
    /// The enter key: widgets decide between newline and field action.
    NewLine,
    /// Delete backward from the caret (backspace).
    DeleteBackward,
    /// Delete forward from the caret (forward delete).
    DeleteForward,
}

impl TextEditOp {
    /// Maps a `beforeinput` `inputType` (plus its `data` payload) to an op.
    ///
    /// Returns `None` for input types the driver handles elsewhere or
    /// ignores: composition types flow through composition events,
    /// `insertReplacementText` needs target ranges (mirror reconciliation),
    /// and history/format types don't apply to a hidden mirror.
    pub fn from_input_type(input_type: &str, data: Option<&str>) -> Option<Self> {
        match input_type {
            "insertText" | "insertFromPaste" | "insertFromDrop" | "insertFromYank"
            | "insertTranspose" => data
                .filter(|d| !d.is_empty())
                .map(|d| Self::Insert(d.to_string())),
            "insertLineBreak" | "insertParagraph" => Some(Self::NewLine),
            "deleteContentBackward"
            | "deleteWordBackward"
            | "deleteSoftLineBackward"
            | "deleteHardLineBackward"
            | "deleteEntireSoftLine"
            | "deleteByCut" => Some(Self::DeleteBackward),
            "deleteContentForward"
            | "deleteWordForward"
            | "deleteSoftLineForward"
            | "deleteHardLineForward" => Some(Self::DeleteForward),
            _ => None,
        }
    }

    /// Expands the op into the events a widget consumes.
    ///
    /// Inserts commit text; enter and deletes become key events so widgets
    /// apply their own semantics (a single-line field treats Enter as its
    /// action, a text area inserts a newline; deletes respect selection).
    pub fn into_events(self) -> Vec<TextInputEvent> {
        match self {
            Self::Insert(text) => vec![TextInputEvent::Ime(ImeEvent::Commit(text))],
            Self::NewLine => key_press(Key::Enter),
            Self::DeleteBackward => key_press(Key::Backspace),
            Self::DeleteForward => key_press(Key::Delete),
        }
    }
}

/// A down/up pair for a bare key press, as the driver's synthetic streams
/// have no separate release events (soft keyboards don't report them).
fn key_press(key: Key) -> Vec<TextInputEvent> {
    vec![
        TextInputEvent::Key(KeyEvent::down(key, Modifiers::none())),
        TextInputEvent::Key(KeyEvent::up(key, Modifiers::none())),
    ]
}

/// Maps a W3C [`KeyboardEvent.key`] name to the navigation/editing keys a
/// driver forwards itself.
///
/// Deliberately limited to keys that produce no `beforeinput` (navigation,
/// Enter/Tab/Escape) or only sometimes produce one (Backspace/Delete on an
/// empty field) — printable keys always surface through `beforeinput` or
/// composition and must not be double-delivered.
///
/// [`KeyboardEvent.key`]: https://www.w3.org/TR/uievents-key/#named-key-attribute-values
pub fn forwarded_key_from_web_name(name: &str) -> Option<Key> {
    match name {
        "Backspace" => Some(Key::Backspace),
        "Delete" => Some(Key::Delete),
        "Enter" => Some(Key::Enter),
        "Tab" => Some(Key::Tab),
        "Escape" => Some(Key::Escape),
        "ArrowLeft" => Some(Key::Left),
        "ArrowRight" => Some(Key::Right),
        "ArrowUp" => Some(Key::Up),
        "ArrowDown" => Some(Key::Down),
        "Home" => Some(Key::Home),
        "End" => Some(Key::End),
        "PageUp" => Some(Key::PageUp),
        "PageDown" => Some(Key::PageDown),
        _ => None,
    }
}

/// Converts a UTF-16 code-unit index (browser/JVM string coordinates) to a
/// UTF-8 byte index into `s`, clamped to `s.len()`. An index landing inside
/// a surrogate pair (never produced by a correct platform) snaps forward to
/// the next code-point boundary.
pub fn utf16_to_byte_index(s: &str, utf16_index: usize) -> usize {
    let mut units = 0;
    for (byte_index, ch) in s.char_indices() {
        if units >= utf16_index {
            return byte_index;
        }
        units += ch.len_utf16();
    }
    s.len()
}

/// Converts a UTF-8 byte index into `s` to a UTF-16 code-unit index,
/// counting every code point that starts before `byte_index`.
pub fn byte_to_utf16_index(s: &str, byte_index: usize) -> usize {
    s.char_indices()
        .take_while(|(i, _)| *i < byte_index)
        .map(|(_, ch)| ch.len_utf16())
        .sum()
}

/// Computes the single replacement that turns `old` into `new`.
///
/// Returns `(range, replacement)` where replacing `old[range]` with
/// `replacement` yields `new` — the minimal edit under common-prefix/suffix
/// trimming, with both cuts on UTF-8 character boundaries. Returns `None`
/// when the strings are equal (no edit happened).
///
/// This reconstructs an edit a platform applied to a mirror buffer when it
/// reports no target range (browsers report none for `<input>` elements), so
/// it can be forwarded as [`ImeEvent::ReplaceRange`].
pub fn diff_replacement(old: &str, new: &str) -> Option<((usize, usize), String)> {
    if old == new {
        return None;
    }

    let prefix = old
        .char_indices()
        .zip(new.char_indices())
        .find(|((_, a), (_, b))| a != b)
        .map(|((i, _), _)| i)
        .unwrap_or_else(|| old.len().min(new.len()));

    // Longest common suffix of the remainders, in bytes, without overlapping
    // the prefix on either side.
    let old_rest = &old[prefix..];
    let new_rest = &new[prefix..];
    let suffix = old_rest
        .chars()
        .rev()
        .zip(new_rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum::<usize>();

    let range = (prefix, old.len() - suffix);
    let replacement = new[prefix..new.len() - suffix].to_string();
    Some((range, replacement))
}

/// Selects a window of `text` around the caret for platform mirroring.
///
/// Returns `(offset, window)` where `offset` is the byte position of the
/// window's start in `text`. The window spans up to `radius` bytes on each
/// side of `caret` (snapped outward-safe to character boundaries) so huge
/// documents don't get cloned into platform buffers on every event. The
/// whole string is returned when it fits within `2 * radius`.
pub fn window_around(text: &str, caret: usize, radius: usize) -> (usize, &str) {
    if text.len() <= radius * 2 {
        return (0, text);
    }
    let caret = caret.min(text.len());

    let mut start = caret.saturating_sub(radius);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (caret + radius).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    (start, &text[start..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_types_map_to_insert() {
        for input_type in ["insertText", "insertFromPaste", "insertFromDrop"] {
            assert_eq!(
                TextEditOp::from_input_type(input_type, Some("abc")),
                Some(TextEditOp::Insert("abc".to_string())),
                "{input_type}"
            );
        }
    }

    #[test]
    fn insert_without_data_maps_to_none() {
        assert_eq!(TextEditOp::from_input_type("insertText", None), None);
        assert_eq!(TextEditOp::from_input_type("insertText", Some("")), None);
    }

    #[test]
    fn line_breaks_map_to_newline() {
        assert_eq!(
            TextEditOp::from_input_type("insertLineBreak", None),
            Some(TextEditOp::NewLine)
        );
        assert_eq!(
            TextEditOp::from_input_type("insertParagraph", None),
            Some(TextEditOp::NewLine)
        );
    }

    #[test]
    fn deletes_map_directionally() {
        assert_eq!(
            TextEditOp::from_input_type("deleteContentBackward", None),
            Some(TextEditOp::DeleteBackward)
        );
        assert_eq!(
            TextEditOp::from_input_type("deleteWordBackward", None),
            Some(TextEditOp::DeleteBackward)
        );
        assert_eq!(
            TextEditOp::from_input_type("deleteContentForward", None),
            Some(TextEditOp::DeleteForward)
        );
        // Cut = clipboard write + deletion; the deletion half arrives here.
        assert_eq!(
            TextEditOp::from_input_type("deleteByCut", None),
            Some(TextEditOp::DeleteBackward)
        );
    }

    #[test]
    fn composition_and_unknown_types_map_to_none() {
        for input_type in [
            "insertCompositionText",
            "deleteCompositionText",
            "insertReplacementText",
            "historyUndo",
            "formatBold",
        ] {
            assert_eq!(
                TextEditOp::from_input_type(input_type, Some("x")),
                None,
                "{input_type}"
            );
        }
    }

    #[test]
    fn insert_expands_to_commit() {
        let events = TextEditOp::Insert("東京".to_string()).into_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            TextInputEvent::Ime(ImeEvent::Commit(s)) if s == "東京"
        ));
    }

    #[test]
    fn deletes_expand_to_key_press_pairs() {
        let events = TextEditOp::DeleteBackward.into_events();
        assert_eq!(events.len(), 2);
        assert!(matches!(
            &events[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Backspace,
                ..
            })
        ));
        assert!(matches!(
            &events[1],
            TextInputEvent::Key(KeyEvent::Up {
                key: Key::Backspace,
                ..
            })
        ));
    }

    #[test]
    fn newline_expands_to_enter_press() {
        let events = TextEditOp::NewLine.into_events();
        assert!(matches!(
            &events[0],
            TextInputEvent::Key(KeyEvent::Down {
                key: Key::Enter,
                ..
            })
        ));
    }

    #[test]
    fn utf16_byte_roundtrip_ascii() {
        let s = "hello";
        assert_eq!(utf16_to_byte_index(s, 3), 3);
        assert_eq!(byte_to_utf16_index(s, 3), 3);
        assert_eq!(utf16_to_byte_index(s, 99), 5);
    }

    #[test]
    fn utf16_byte_conversion_multibyte() {
        // "東" and "京" are 1 UTF-16 unit / 3 UTF-8 bytes each;
        // "🦀" is a surrogate pair: 2 units / 4 bytes.
        let s = "東京🦀x";
        assert_eq!(utf16_to_byte_index(s, 0), 0);
        assert_eq!(utf16_to_byte_index(s, 1), 3);
        assert_eq!(utf16_to_byte_index(s, 2), 6);
        assert_eq!(utf16_to_byte_index(s, 4), 10); // after the surrogate pair
        assert_eq!(byte_to_utf16_index(s, 6), 2);
        assert_eq!(byte_to_utf16_index(s, 10), 4);
        // An index inside the surrogate pair snaps forward.
        assert_eq!(utf16_to_byte_index(s, 3), 10);
    }

    #[test]
    fn diff_replacement_detects_autocorrect() {
        // "teh " → "the " — autocorrect rewrote the finished word. The
        // minimal edit under prefix/suffix trimming is "eh" → "he" (the
        // leading 't' is common prefix).
        let (range, text) = diff_replacement("I saw teh ", "I saw the ").expect("edit");
        assert_eq!((range, text.as_str()), ((7, 9), "he"));
        let mut s = String::from("I saw teh ");
        s.replace_range(range.0..range.1, &text);
        assert_eq!(s, "I saw the ");
    }

    #[test]
    fn diff_replacement_insert_and_delete() {
        assert_eq!(
            diff_replacement("ab", "aXb"),
            Some(((1, 1), "X".to_string()))
        );
        assert_eq!(diff_replacement("aXb", "ab"), Some(((1, 2), String::new())));
        assert_eq!(diff_replacement("same", "same"), None);
    }

    #[test]
    fn diff_replacement_repeated_chars() {
        // Ambiguous repeats must still produce a valid single edit.
        let (range, text) = diff_replacement("aa", "aaa").expect("edit");
        let mut s = String::from("aa");
        s.replace_range(range.0..range.1, &text);
        assert_eq!(s, "aaa");
    }

    #[test]
    fn diff_replacement_multibyte_boundaries() {
        let (range, text) = diff_replacement("東京", "東都").expect("edit");
        let mut s = String::from("東京");
        assert!(s.is_char_boundary(range.0) && s.is_char_boundary(range.1));
        s.replace_range(range.0..range.1, &text);
        assert_eq!(s, "東都");
    }

    #[test]
    fn window_around_small_text_is_whole() {
        assert_eq!(window_around("hello", 2, 512), (0, "hello"));
    }

    #[test]
    fn window_around_clips_on_char_boundaries() {
        let text = "é".repeat(100); // 200 bytes
        let (offset, window) = window_around(&text, 100, 20);
        assert!(text.is_char_boundary(offset));
        assert!(window.len() >= 40 && window.len() <= 44);
        assert!(offset <= 100 && offset + window.len() >= 100);
    }

    #[test]
    fn forwarded_keys_cover_navigation_not_printables() {
        assert_eq!(forwarded_key_from_web_name("ArrowLeft"), Some(Key::Left));
        assert_eq!(forwarded_key_from_web_name("Enter"), Some(Key::Enter));
        assert_eq!(forwarded_key_from_web_name("a"), None);
        assert_eq!(forwarded_key_from_web_name("Process"), None);
        assert_eq!(forwarded_key_from_web_name(" "), None);
    }
}
