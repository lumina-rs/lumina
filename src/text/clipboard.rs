//! Text clipboard operations.
//!
//! This module provides clipboard integration for text editing, building on
//! top of the platform clipboard infrastructure in `lumina::platform::desktop::clipboard`.
//!
//! # Example
//!
//! ```rust,ignore
//! use lumina::text::{EditableText, TextClipboard};
//! use lumina::Clipboard;
//!
//! // Create editable text buffer
//! let mut buffer = EditableText::new("Hello, World!");
//!
//! // Select "World"
//! buffer.set_selection(7, 12);
//!
//! // Copy selection to clipboard
//! let mut clipboard = Clipboard::new()?;
//! buffer.copy(&mut clipboard)?;
//!
//! // Paste somewhere else
//! buffer.set_cursor(0);
//! buffer.paste_from(&mut clipboard)?;
//! // Result: "WorldHello, World!"
//! ```

use crate::text::TextSelection;

#[cfg(all(
    feature = "clipboard",
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
))]
use crate::{Clipboard, ClipboardError};

/// Trait for text buffers that support clipboard operations.
///
/// Implement this trait to enable copy/cut/paste in your text editing component.
/// The trait provides default implementations for clipboard operations that delegate
/// to the core text manipulation methods.
pub trait TextClipboard {
    /// Get the full text content.
    fn text(&self) -> &str;

    /// Get the current selection range, or cursor position if no selection.
    fn selection(&self) -> TextSelection;

    /// Get the selected text, if any.
    ///
    /// Returns `None` if no text is selected (cursor only).
    fn selected_text(&self) -> Option<&str> {
        let sel = self.selection();
        if sel.is_selection() {
            Some(&self.text()[sel.start()..sel.end()])
        } else {
            None
        }
    }

    /// Insert text at the current cursor position, replacing any selection.
    ///
    /// Returns the new cursor position after insertion.
    fn insert_text(&mut self, text: &str) -> usize;

    /// Delete the current selection.
    ///
    /// Returns `true` if text was deleted, `false` if nothing was selected.
    fn delete_selection(&mut self) -> bool;

    /// Copy selected text to clipboard.
    ///
    /// Does nothing if no text is selected.
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    fn copy(&self, clipboard: &mut Clipboard) -> Result<(), ClipboardError> {
        if let Some(text) = self.selected_text() {
            clipboard.set_text(text)
        } else {
            Ok(())
        }
    }

    /// Cut selected text to clipboard.
    ///
    /// Copies the selection to clipboard, then deletes it.
    /// Does nothing if no text is selected.
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    fn cut(&mut self, clipboard: &mut Clipboard) -> Result<(), ClipboardError> {
        if let Some(text) = self.selected_text() {
            clipboard.set_text(text)?;
            self.delete_selection();
        }
        Ok(())
    }

    /// Paste text from clipboard at the current cursor position.
    ///
    /// If there's a selection, it will be replaced with the pasted text.
    ///
    /// Returns `Ok(true)` if text was pasted, `Ok(false)` if clipboard was empty.
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    fn paste_from(&mut self, clipboard: &mut Clipboard) -> Result<bool, ClipboardError> {
        match clipboard.get_text() {
            Ok(text) => {
                self.insert_text(&text);
                Ok(true)
            }
            Err(ClipboardError::Empty) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// A simple editable text buffer with cursor and selection support.
///
/// This provides a basic implementation of `TextClipboard` for use in
/// examples and simple text editing scenarios.
///
/// # Example
///
/// ```rust
/// use lumina::text::{EditableText, TextClipboard};
///
/// let mut buffer = EditableText::new("Hello, World!");
///
/// // Position cursor at index 7
/// buffer.set_cursor(7);
///
/// // Insert text
/// buffer.insert_text("beautiful ");
/// assert_eq!(buffer.text(), "Hello, beautiful World!");
///
/// // Select "beautiful"
/// buffer.set_selection(7, 17);
///
/// // Delete selection
/// buffer.delete_selection();
/// assert_eq!(buffer.text(), "Hello, World!");
/// ```
#[derive(Debug, Clone)]
pub struct EditableText {
    text: String,
    selection: TextSelection,
}

impl EditableText {
    /// Create a new editable text buffer with the given initial content.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            selection: TextSelection::cursor(0),
        }
    }

    /// Create an empty editable text buffer.
    pub fn empty() -> Self {
        Self::new(String::new())
    }

    /// Set the cursor position (no selection).
    ///
    /// The position is clamped to valid bounds.
    pub fn set_cursor(&mut self, position: usize) {
        let pos = position.min(self.text.len());
        self.selection = TextSelection::cursor(pos);
    }

    /// Set a selection range.
    ///
    /// Both positions are clamped to valid bounds.
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        let anchor = anchor.min(self.text.len());
        let active = active.min(self.text.len());
        self.selection = TextSelection::new(anchor, active);
    }

    /// Get the current cursor position (the active end of the selection).
    pub fn cursor(&self) -> usize {
        self.selection.active
    }

    /// Returns `true` if there's a selection (not just a cursor).
    pub fn has_selection(&self) -> bool {
        self.selection.is_selection()
    }

    /// Get the text content as a mutable reference.
    ///
    /// **Warning:** Modifying the text directly may invalidate the cursor/selection.
    /// Prefer using `insert_text` and `delete_selection` instead.
    pub fn text_mut(&mut self) -> &mut String {
        &mut self.text
    }

    /// Replace all text content.
    ///
    /// Cursor is moved to the end of the new text.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.selection = TextSelection::cursor(self.text.len());
    }

    /// Clear all text content.
    pub fn clear(&mut self) {
        self.text.clear();
        self.selection = TextSelection::cursor(0);
    }

    /// Get the length of the text in bytes.
    pub fn len(&self) -> usize {
        self.text.len()
    }

    /// Returns `true` if the text is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

impl TextClipboard for EditableText {
    fn text(&self) -> &str {
        &self.text
    }

    fn selection(&self) -> TextSelection {
        self.selection
    }

    fn insert_text(&mut self, text: &str) -> usize {
        // If there's a selection, delete it first
        if self.selection.is_selection() {
            self.delete_selection();
        }

        let pos = self.selection.active;
        self.text.insert_str(pos, text);

        // Move cursor to end of inserted text
        let new_pos = pos + text.len();
        self.selection = TextSelection::cursor(new_pos);
        new_pos
    }

    fn delete_selection(&mut self) -> bool {
        if !self.selection.is_selection() {
            return false;
        }

        let start = self.selection.start();
        let end = self.selection.end();

        self.text.replace_range(start..end, "");

        // Move cursor to start of deleted range
        self.selection = TextSelection::cursor(start);
        true
    }
}

impl Default for EditableText {
    fn default() -> Self {
        Self::empty()
    }
}

impl From<String> for EditableText {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for EditableText {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_editable_text_new() {
        let buffer = EditableText::new("Hello");
        assert_eq!(buffer.text(), "Hello");
        assert_eq!(buffer.cursor(), 0);
        assert!(!buffer.has_selection());
    }

    #[test]
    fn test_editable_text_empty() {
        let buffer = EditableText::empty();
        assert_eq!(buffer.text(), "");
        assert!(buffer.is_empty());
    }

    #[test]
    fn test_set_cursor() {
        let mut buffer = EditableText::new("Hello");
        buffer.set_cursor(3);
        assert_eq!(buffer.cursor(), 3);
        assert!(!buffer.has_selection());
    }

    #[test]
    fn test_set_cursor_clamped() {
        let mut buffer = EditableText::new("Hi");
        buffer.set_cursor(100);
        assert_eq!(buffer.cursor(), 2); // Clamped to text length
    }

    #[test]
    fn test_set_selection() {
        let mut buffer = EditableText::new("Hello");
        buffer.set_selection(1, 4);
        assert!(buffer.has_selection());
        assert_eq!(buffer.selection().start(), 1);
        assert_eq!(buffer.selection().end(), 4);
    }

    #[test]
    fn test_selected_text() {
        let mut buffer = EditableText::new("Hello, World!");
        buffer.set_selection(7, 12);
        assert_eq!(buffer.selected_text(), Some("World"));
    }

    #[test]
    fn test_selected_text_none() {
        let buffer = EditableText::new("Hello");
        assert_eq!(buffer.selected_text(), None);
    }

    #[test]
    fn test_insert_text() {
        let mut buffer = EditableText::new("Hello!");
        buffer.set_cursor(5);
        buffer.insert_text(" World");
        assert_eq!(buffer.text(), "Hello World!");
        assert_eq!(buffer.cursor(), 11);
    }

    #[test]
    fn test_insert_text_replaces_selection() {
        let mut buffer = EditableText::new("Hello, World!");
        buffer.set_selection(7, 12);
        buffer.insert_text("Universe");
        assert_eq!(buffer.text(), "Hello, Universe!");
        assert_eq!(buffer.cursor(), 15);
    }

    #[test]
    fn test_delete_selection() {
        let mut buffer = EditableText::new("Hello, World!");
        buffer.set_selection(5, 7);
        assert!(buffer.delete_selection());
        assert_eq!(buffer.text(), "HelloWorld!");
        assert_eq!(buffer.cursor(), 5);
    }

    #[test]
    fn test_delete_selection_no_selection() {
        let mut buffer = EditableText::new("Hello");
        buffer.set_cursor(3);
        assert!(!buffer.delete_selection());
        assert_eq!(buffer.text(), "Hello"); // Unchanged
    }

    #[test]
    fn test_set_text() {
        let mut buffer = EditableText::new("Hello");
        buffer.set_text("World");
        assert_eq!(buffer.text(), "World");
        assert_eq!(buffer.cursor(), 5); // At end
    }

    #[test]
    fn test_clear() {
        let mut buffer = EditableText::new("Hello");
        buffer.clear();
        assert!(buffer.is_empty());
        assert_eq!(buffer.cursor(), 0);
    }

    #[test]
    fn test_from_string() {
        let buffer: EditableText = String::from("Hello").into();
        assert_eq!(buffer.text(), "Hello");
    }

    #[test]
    fn test_from_str() {
        let buffer: EditableText = "Hello".into();
        assert_eq!(buffer.text(), "Hello");
    }
}
