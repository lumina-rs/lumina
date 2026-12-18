//! Platform-aware text editing shortcuts.
//!
//! This module provides text editing actions and platform-aware keyboard shortcut handling.
//! It adapts to platform conventions automatically:
//! - macOS: Option+Arrow for word movement, Cmd+Backspace for line deletion
//! - Linux/Windows: Ctrl+Arrow for word movement
//!
//! # Example
//!
//! ```ignore
//! use lumina::text::{TextEditAction, match_text_edit_action};
//! use lumina::api::Key;
//!
//! // In your keyboard handler
//! if let Some(action) = match_text_edit_action(key, shift, ctrl, alt, meta) {
//!     match action {
//!         TextEditAction::SelectAll => editor.select_all(),
//!         TextEditAction::DeleteWordBackward => editor.delete_word_backward(),
//!         // ... handle other actions
//!     }
//! }
//! ```

use crate::api::shortcuts::Key;

/// A text editing action that can be triggered by keyboard shortcuts.
///
/// These actions are platform-aware and map to the appropriate keyboard
/// shortcuts on each platform.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TextEditAction {
    // === Selection Actions ===
    /// Select all text (Cmd+A / Ctrl+A)
    SelectAll,

    // === Cursor Movement ===
    /// Move cursor left by one character
    Left,
    /// Move cursor right by one character
    Right,
    /// Move cursor up by one line
    Up,
    /// Move cursor down by one line
    Down,
    /// Move cursor left by one word (Option+Left on macOS, Ctrl+Left on Linux/Windows)
    WordLeft,
    /// Move cursor right by one word (Option+Right on macOS, Ctrl+Right on Linux/Windows)
    WordRight,
    /// Move cursor to the start of the line (Home or Cmd+Left on macOS)
    LineStart,
    /// Move cursor to the end of the line (End or Cmd+Right on macOS)
    LineEnd,
    /// Move cursor to the start of the document (Cmd+Up on macOS, Ctrl+Home on Linux/Windows)
    DocumentStart,
    /// Move cursor to the end of the document (Cmd+Down on macOS, Ctrl+End on Linux/Windows)
    DocumentEnd,

    // === Selection Extension ===
    /// Extend selection left by one character (Shift+Left)
    SelectLeft,
    /// Extend selection right by one character (Shift+Right)
    SelectRight,
    /// Extend selection up by one line (Shift+Up)
    SelectUp,
    /// Extend selection down by one line (Shift+Down)
    SelectDown,
    /// Extend selection left by one word (Shift+Option+Left on macOS, Shift+Ctrl+Left on Linux/Windows)
    SelectWordLeft,
    /// Extend selection right by one word (Shift+Option+Right on macOS, Shift+Ctrl+Right on Linux/Windows)
    SelectWordRight,
    /// Extend selection to line start (Shift+Home or Shift+Cmd+Left on macOS)
    SelectToLineStart,
    /// Extend selection to line end (Shift+End or Shift+Cmd+Right on macOS)
    SelectToLineEnd,
    /// Extend selection to document start
    SelectToDocumentStart,
    /// Extend selection to document end
    SelectToDocumentEnd,

    // === Deletion ===
    /// Delete character before cursor (Backspace)
    DeleteBackward,
    /// Delete character after cursor (Delete)
    DeleteForward,
    /// Delete word before cursor (Option+Backspace on macOS, Ctrl+Backspace on Linux/Windows)
    DeleteWordBackward,
    /// Delete word after cursor (Option+Delete on macOS, Ctrl+Delete on Linux/Windows)
    DeleteWordForward,
    /// Delete to line start (Cmd+Backspace on macOS, not available on Linux/Windows)
    DeleteToLineStart,
    /// Delete to line end (Ctrl+K on both platforms, or Cmd+Delete on macOS)
    DeleteToLineEnd,

    // === Clipboard ===
    /// Copy selection (Cmd+C / Ctrl+C)
    Copy,
    /// Cut selection (Cmd+X / Ctrl+X)
    Cut,
    /// Paste (Cmd+V / Ctrl+V)
    Paste,

    // === Undo/Redo ===
    /// Undo (Cmd+Z / Ctrl+Z)
    Undo,
    /// Redo (Cmd+Shift+Z on macOS, Ctrl+Y or Ctrl+Shift+Z on Linux/Windows)
    Redo,

    // === Other ===
    /// Insert newline (Enter)
    InsertNewline,
    /// Insert tab (Tab)
    InsertTab,
}

/// Matches a key event to a text editing action using platform-aware shortcuts.
///
/// # Arguments
/// * `key` - The key that was pressed
/// * `shift` - Whether Shift is held
/// * `ctrl` - Whether Ctrl is held
/// * `alt` - Whether Alt/Option is held
/// * `meta` - Whether Meta/Cmd is held
///
/// # Returns
/// Some(action) if the key combination matches a text editing shortcut,
/// None otherwise.
///
/// # Platform Behavior
///
/// | Shortcut | macOS | Linux/Windows |
/// |----------|-------|---------------|
/// | Word movement | Option+Arrow | Ctrl+Arrow |
/// | Line start/end | Cmd+Left/Right | Home/End |
/// | Delete word back | Option+Backspace | Ctrl+Backspace |
/// | Delete word forward | Option+Delete | Ctrl+Delete |
/// | Delete to line start | Cmd+Backspace | — |
/// | Delete to line end | Ctrl+K | Ctrl+K |
pub fn match_text_edit_action(
    key: Key,
    shift: bool,
    ctrl: bool,
    alt: bool,
    meta: bool,
) -> Option<TextEditAction> {
    // Platform-specific modifiers
    let is_macos = crate::platform::mac_keyboard_conventions();
    let primary = if is_macos { meta } else { ctrl };
    let word_mod = if is_macos { alt } else { ctrl };

    // === Clipboard (Primary+Key) ===
    if primary && !shift && !alt && (is_macos || !meta) {
        match key {
            Key::A => return Some(TextEditAction::SelectAll),
            Key::C => return Some(TextEditAction::Copy),
            Key::X => return Some(TextEditAction::Cut),
            Key::V => return Some(TextEditAction::Paste),
            Key::Z => return Some(TextEditAction::Undo),
            _ => {}
        }
    }

    // === Redo ===
    // macOS: Cmd+Shift+Z
    // Linux/Windows: Ctrl+Y OR Ctrl+Shift+Z
    if is_macos && meta && shift && !alt && !ctrl && key == Key::Z {
        return Some(TextEditAction::Redo);
    }
    if !is_macos && ctrl && !alt && !meta {
        if key == Key::Y && !shift {
            return Some(TextEditAction::Redo);
        }
        if key == Key::Z && shift {
            return Some(TextEditAction::Redo);
        }
    }

    // === Delete to line end (Ctrl+K on both platforms) ===
    if ctrl && !shift && !alt && !meta && key == Key::K {
        return Some(TextEditAction::DeleteToLineEnd);
    }

    // === Delete to line start (Cmd+Backspace on macOS only) ===
    if is_macos && meta && !shift && !alt && !ctrl && key == Key::Backspace {
        return Some(TextEditAction::DeleteToLineStart);
    }

    // === Delete to line end (Cmd+Delete on macOS) ===
    if is_macos && meta && !shift && !alt && !ctrl && key == Key::Delete {
        return Some(TextEditAction::DeleteToLineEnd);
    }

    // === Word deletion ===
    if word_mod && !shift && key == Key::Backspace {
        // Avoid conflict with line-start deletion on macOS
        if is_macos && meta {
            return None;
        }
        return Some(TextEditAction::DeleteWordBackward);
    }
    if word_mod && !shift && key == Key::Delete {
        // Avoid conflict with line-end deletion on macOS
        if is_macos && meta {
            return None;
        }
        return Some(TextEditAction::DeleteWordForward);
    }

    // === Arrow key navigation ===
    match key {
        Key::Left => {
            if is_macos && meta {
                return Some(if shift {
                    TextEditAction::SelectToLineStart
                } else {
                    TextEditAction::LineStart
                });
            }
            if word_mod {
                return Some(if shift {
                    TextEditAction::SelectWordLeft
                } else {
                    TextEditAction::WordLeft
                });
            }
            return Some(if shift {
                TextEditAction::SelectLeft
            } else {
                TextEditAction::Left
            });
        }
        Key::Right => {
            if is_macos && meta {
                return Some(if shift {
                    TextEditAction::SelectToLineEnd
                } else {
                    TextEditAction::LineEnd
                });
            }
            if word_mod {
                return Some(if shift {
                    TextEditAction::SelectWordRight
                } else {
                    TextEditAction::WordRight
                });
            }
            return Some(if shift {
                TextEditAction::SelectRight
            } else {
                TextEditAction::Right
            });
        }
        Key::Up => {
            if is_macos && meta {
                return Some(if shift {
                    TextEditAction::SelectToDocumentStart
                } else {
                    TextEditAction::DocumentStart
                });
            }
            return Some(if shift {
                TextEditAction::SelectUp
            } else {
                TextEditAction::Up
            });
        }
        Key::Down => {
            if is_macos && meta {
                return Some(if shift {
                    TextEditAction::SelectToDocumentEnd
                } else {
                    TextEditAction::DocumentEnd
                });
            }
            return Some(if shift {
                TextEditAction::SelectDown
            } else {
                TextEditAction::Down
            });
        }
        Key::Home => {
            if ctrl && !is_macos {
                return Some(if shift {
                    TextEditAction::SelectToDocumentStart
                } else {
                    TextEditAction::DocumentStart
                });
            }
            return Some(if shift {
                TextEditAction::SelectToLineStart
            } else {
                TextEditAction::LineStart
            });
        }
        Key::End => {
            if ctrl && !is_macos {
                return Some(if shift {
                    TextEditAction::SelectToDocumentEnd
                } else {
                    TextEditAction::DocumentEnd
                });
            }
            return Some(if shift {
                TextEditAction::SelectToLineEnd
            } else {
                TextEditAction::LineEnd
            });
        }
        _ => {}
    }

    // === Simple keys (no modifiers or only shift for text input) ===
    if !ctrl && !alt && !meta {
        match key {
            Key::Backspace => return Some(TextEditAction::DeleteBackward),
            Key::Delete => return Some(TextEditAction::DeleteForward),
            Key::Enter => return Some(TextEditAction::InsertNewline),
            Key::Tab if !shift => return Some(TextEditAction::InsertTab),
            _ => {}
        }
    }

    None
}

/// Returns whether an action extends the current selection.
pub fn is_selection_action(action: TextEditAction) -> bool {
    matches!(
        action,
        TextEditAction::SelectAll
            | TextEditAction::SelectLeft
            | TextEditAction::SelectRight
            | TextEditAction::SelectUp
            | TextEditAction::SelectDown
            | TextEditAction::SelectWordLeft
            | TextEditAction::SelectWordRight
            | TextEditAction::SelectToLineStart
            | TextEditAction::SelectToLineEnd
            | TextEditAction::SelectToDocumentStart
            | TextEditAction::SelectToDocumentEnd
    )
}

/// Returns the base movement action for a selection action.
///
/// For example, `SelectWordLeft` returns `Some(WordLeft)`.
/// Non-selection actions return None.
pub fn base_movement_action(action: TextEditAction) -> Option<TextEditAction> {
    match action {
        TextEditAction::SelectLeft => Some(TextEditAction::Left),
        TextEditAction::SelectRight => Some(TextEditAction::Right),
        TextEditAction::SelectUp => Some(TextEditAction::Up),
        TextEditAction::SelectDown => Some(TextEditAction::Down),
        TextEditAction::SelectWordLeft => Some(TextEditAction::WordLeft),
        TextEditAction::SelectWordRight => Some(TextEditAction::WordRight),
        TextEditAction::SelectToLineStart => Some(TextEditAction::LineStart),
        TextEditAction::SelectToLineEnd => Some(TextEditAction::LineEnd),
        TextEditAction::SelectToDocumentStart => Some(TextEditAction::DocumentStart),
        TextEditAction::SelectToDocumentEnd => Some(TextEditAction::DocumentEnd),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Helper for cleaner test assertions
    fn action(key: Key, shift: bool, ctrl: bool, alt: bool, meta: bool) -> Option<TextEditAction> {
        match_text_edit_action(key, shift, ctrl, alt, meta)
    }

    // =========================================================================
    // Basic Navigation Tests
    // =========================================================================

    #[test]
    fn arrow_keys_without_modifiers() {
        assert_eq!(
            action(Key::Left, false, false, false, false),
            Some(TextEditAction::Left)
        );
        assert_eq!(
            action(Key::Right, false, false, false, false),
            Some(TextEditAction::Right)
        );
        assert_eq!(
            action(Key::Up, false, false, false, false),
            Some(TextEditAction::Up)
        );
        assert_eq!(
            action(Key::Down, false, false, false, false),
            Some(TextEditAction::Down)
        );
    }

    #[test]
    fn shift_arrow_extends_selection() {
        assert_eq!(
            action(Key::Left, true, false, false, false),
            Some(TextEditAction::SelectLeft)
        );
        assert_eq!(
            action(Key::Right, true, false, false, false),
            Some(TextEditAction::SelectRight)
        );
        assert_eq!(
            action(Key::Up, true, false, false, false),
            Some(TextEditAction::SelectUp)
        );
        assert_eq!(
            action(Key::Down, true, false, false, false),
            Some(TextEditAction::SelectDown)
        );
    }

    #[test]
    fn home_end_keys() {
        assert_eq!(
            action(Key::Home, false, false, false, false),
            Some(TextEditAction::LineStart)
        );
        assert_eq!(
            action(Key::End, false, false, false, false),
            Some(TextEditAction::LineEnd)
        );
        assert_eq!(
            action(Key::Home, true, false, false, false),
            Some(TextEditAction::SelectToLineStart)
        );
        assert_eq!(
            action(Key::End, true, false, false, false),
            Some(TextEditAction::SelectToLineEnd)
        );
    }

    // =========================================================================
    // macOS-Specific Tests
    // =========================================================================

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_word_movement() {
        // Option+Arrow for word movement on macOS
        assert_eq!(
            action(Key::Left, false, false, true, false),
            Some(TextEditAction::WordLeft)
        );
        assert_eq!(
            action(Key::Right, false, false, true, false),
            Some(TextEditAction::WordRight)
        );
        assert_eq!(
            action(Key::Left, true, false, true, false),
            Some(TextEditAction::SelectWordLeft)
        );
        assert_eq!(
            action(Key::Right, true, false, true, false),
            Some(TextEditAction::SelectWordRight)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_cmd_arrow_line_movement() {
        // Cmd+Arrow for line start/end on macOS
        assert_eq!(
            action(Key::Left, false, false, false, true),
            Some(TextEditAction::LineStart)
        );
        assert_eq!(
            action(Key::Right, false, false, false, true),
            Some(TextEditAction::LineEnd)
        );
        assert_eq!(
            action(Key::Left, true, false, false, true),
            Some(TextEditAction::SelectToLineStart)
        );
        assert_eq!(
            action(Key::Right, true, false, false, true),
            Some(TextEditAction::SelectToLineEnd)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_cmd_up_down_document() {
        // Cmd+Up/Down for document start/end on macOS
        assert_eq!(
            action(Key::Up, false, false, false, true),
            Some(TextEditAction::DocumentStart)
        );
        assert_eq!(
            action(Key::Down, false, false, false, true),
            Some(TextEditAction::DocumentEnd)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_word_deletion() {
        // Option+Backspace/Delete for word deletion on macOS
        assert_eq!(
            action(Key::Backspace, false, false, true, false),
            Some(TextEditAction::DeleteWordBackward)
        );
        assert_eq!(
            action(Key::Delete, false, false, true, false),
            Some(TextEditAction::DeleteWordForward)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_line_deletion() {
        // Cmd+Backspace for line deletion on macOS
        assert_eq!(
            action(Key::Backspace, false, false, false, true),
            Some(TextEditAction::DeleteToLineStart)
        );
        assert_eq!(
            action(Key::Delete, false, false, false, true),
            Some(TextEditAction::DeleteToLineEnd)
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn macos_redo() {
        // Cmd+Shift+Z for redo on macOS
        assert_eq!(
            action(Key::Z, true, false, false, true),
            Some(TextEditAction::Redo)
        );
    }

    // =========================================================================
    // Linux/Windows-Specific Tests
    // =========================================================================

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn linux_word_movement() {
        // Ctrl+Arrow for word movement on Linux/Windows
        assert_eq!(
            action(Key::Left, false, true, false, false),
            Some(TextEditAction::WordLeft)
        );
        assert_eq!(
            action(Key::Right, false, true, false, false),
            Some(TextEditAction::WordRight)
        );
        assert_eq!(
            action(Key::Left, true, true, false, false),
            Some(TextEditAction::SelectWordLeft)
        );
        assert_eq!(
            action(Key::Right, true, true, false, false),
            Some(TextEditAction::SelectWordRight)
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn linux_word_deletion() {
        // Ctrl+Backspace/Delete for word deletion on Linux/Windows
        assert_eq!(
            action(Key::Backspace, false, true, false, false),
            Some(TextEditAction::DeleteWordBackward)
        );
        assert_eq!(
            action(Key::Delete, false, true, false, false),
            Some(TextEditAction::DeleteWordForward)
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn linux_ctrl_home_end_document() {
        // Ctrl+Home/End for document start/end on Linux/Windows
        assert_eq!(
            action(Key::Home, false, true, false, false),
            Some(TextEditAction::DocumentStart)
        );
        assert_eq!(
            action(Key::End, false, true, false, false),
            Some(TextEditAction::DocumentEnd)
        );
    }

    #[test]
    #[cfg(not(target_os = "macos"))]
    fn linux_redo() {
        // Ctrl+Y OR Ctrl+Shift+Z for redo on Linux/Windows
        assert_eq!(
            action(Key::Y, false, true, false, false),
            Some(TextEditAction::Redo)
        );
        assert_eq!(
            action(Key::Z, true, true, false, false),
            Some(TextEditAction::Redo)
        );
    }

    // =========================================================================
    // Cross-Platform Tests
    // =========================================================================

    #[test]
    fn ctrl_k_delete_to_line_end() {
        // Ctrl+K for delete to line end on all platforms
        assert_eq!(
            action(Key::K, false, true, false, false),
            Some(TextEditAction::DeleteToLineEnd)
        );
    }

    #[test]
    fn basic_deletion() {
        assert_eq!(
            action(Key::Backspace, false, false, false, false),
            Some(TextEditAction::DeleteBackward)
        );
        assert_eq!(
            action(Key::Delete, false, false, false, false),
            Some(TextEditAction::DeleteForward)
        );
    }

    #[test]
    fn enter_and_tab() {
        assert_eq!(
            action(Key::Enter, false, false, false, false),
            Some(TextEditAction::InsertNewline)
        );
        assert_eq!(
            action(Key::Tab, false, false, false, false),
            Some(TextEditAction::InsertTab)
        );
    }

    // =========================================================================
    // Helper Function Tests
    // =========================================================================

    #[test]
    fn is_selection_action_works() {
        assert!(is_selection_action(TextEditAction::SelectAll));
        assert!(is_selection_action(TextEditAction::SelectLeft));
        assert!(is_selection_action(TextEditAction::SelectWordRight));
        assert!(!is_selection_action(TextEditAction::Left));
        assert!(!is_selection_action(TextEditAction::DeleteBackward));
    }

    #[test]
    fn base_movement_action_works() {
        assert_eq!(
            base_movement_action(TextEditAction::SelectLeft),
            Some(TextEditAction::Left)
        );
        assert_eq!(
            base_movement_action(TextEditAction::SelectWordRight),
            Some(TextEditAction::WordRight)
        );
        assert_eq!(base_movement_action(TextEditAction::Left), None);
        assert_eq!(base_movement_action(TextEditAction::Copy), None);
    }
}
