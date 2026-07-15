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
            "deleteContentBackward" | "deleteWordBackward" | "deleteSoftLineBackward"
            | "deleteHardLineBackward" | "deleteEntireSoftLine" => Some(Self::DeleteBackward),
            "deleteContentForward" | "deleteWordForward" | "deleteSoftLineForward"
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
            TextInputEvent::Key(KeyEvent::Down { key: Key::Backspace, .. })
        ));
        assert!(matches!(
            &events[1],
            TextInputEvent::Key(KeyEvent::Up { key: Key::Backspace, .. })
        ));
    }

    #[test]
    fn newline_expands_to_enter_press() {
        let events = TextEditOp::NewLine.into_events();
        assert!(matches!(
            &events[0],
            TextInputEvent::Key(KeyEvent::Down { key: Key::Enter, .. })
        ));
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
