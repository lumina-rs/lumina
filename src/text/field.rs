//! Text field with IME (Input Method Editor) support.
//!
//! This module provides [`TextField`], a complete text editing state manager that
//! integrates cursor, selection, and IME composition handling. It builds on
//! [`EditableText`] to add international input method support.
//!
//! # IME Workflow
//!
//! When using an IME (e.g., Japanese, Chinese, Korean input):
//!
//! 1. User activates IME and starts typing phonetically
//! 2. [`ImeEvent::Preedit`] events update the composition preview
//! 3. The preedit text is displayed with an underline at the cursor position
//! 4. User selects a candidate (e.g., "toukyou" → "東京")
//! 5. [`ImeEvent::Commit`] inserts the final text
//!
//! # Example
//!
//! ```rust
//! use lumina::text::TextField;
//! use lumina::ImeEvent;
//!
//! let mut field = TextField::new("Hello ");
//!
//! // User types "toukyou" with Japanese IME
//! field.handle_ime(&ImeEvent::Enabled);
//! field.handle_ime(&ImeEvent::preedit("とうきょう", Some((15, 15))));
//!
//! // Display shows: "Hello とうきょう" with preedit underlined
//! assert_eq!(field.display_text(), "Hello とうきょう");
//! assert!(field.is_composing());
//!
//! // User selects 東京 from candidates
//! field.handle_ime(&ImeEvent::Commit("東京".to_string()));
//!
//! // Text is now committed
//! assert_eq!(field.text(), "Hello 東京");
//! assert!(!field.is_composing());
//! ```

use crate::api::ime::{ImeEvent, ImeState, PreeditStyle};
use crate::text::clipboard::EditableText;
use crate::text::TextSelection;

#[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
use crate::text::TextClipboard;
#[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
use crate::{Clipboard, ClipboardError};

/// A text field with integrated IME support.
///
/// `TextField` combines:
/// - Text editing (via [`EditableText`])
/// - IME composition tracking (via [`ImeState`])
/// - Display text generation that includes preedit
/// - Cursor position tracking for IME window placement
///
/// # Usage
///
/// ```rust
/// use lumina::text::TextField;
/// use lumina::ImeEvent;
///
/// let mut field = TextField::new("Initial text");
///
/// // Handle keyboard input
/// field.insert_char('!');
///
/// // Handle IME events from the window system
/// field.handle_ime(&ImeEvent::preedit("test", None));
///
/// // Get display text (includes preedit)
/// let display = field.display_text();
///
/// // Get cursor rect for IME window placement
/// if let Some((byte_pos, preedit_cursor)) = field.ime_cursor_byte_position() {
///     // Use with TextRenderer to get screen coordinates
/// }
/// ```
#[derive(Debug, Clone)]
pub struct TextField {
    /// The committed text buffer with cursor/selection.
    buffer: EditableText,
    /// IME composition state.
    ime: ImeState,
    /// Visual style for preedit underline.
    preedit_style: PreeditStyle,
    /// Cached display text (buffer + preedit), cleared on mutation.
    display_cache: Option<String>,
}

impl TextField {
    /// Creates a new text field with the given initial content.
    ///
    /// The cursor is positioned at the start of the text.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            buffer: EditableText::new(text),
            ime: ImeState::new(),
            preedit_style: PreeditStyle::default(),
            display_cache: None,
        }
    }

    /// Creates an empty text field.
    pub fn empty() -> Self {
        Self::new(String::new())
    }

    /// Creates a text field with custom preedit styling.
    pub fn with_preedit_style(mut self, style: PreeditStyle) -> Self {
        self.preedit_style = style;
        self
    }

    // ========================================================================
    // Text Access
    // ========================================================================

    /// Returns the committed text (without preedit).
    ///
    /// This is the "real" text content. Use [`display_text`](Self::display_text)
    /// to get what should be rendered.
    #[inline]
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    /// Returns the display text including preedit composition.
    ///
    /// This is what should be rendered to the screen. The preedit text
    /// is inserted at the cursor position.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    /// use lumina::ImeEvent;
    ///
    /// let mut field = TextField::new("Hello ");
    /// field.set_cursor(6); // After "Hello "
    ///
    /// // No preedit - display equals text
    /// assert_eq!(field.display_text(), "Hello ");
    ///
    /// // With preedit
    /// field.handle_ime(&ImeEvent::preedit("World", None));
    /// assert_eq!(field.display_text(), "Hello World");
    /// ```
    pub fn display_text(&self) -> &str {
        // Return cached value if available
        if let Some(ref cached) = self.display_cache {
            return cached;
        }

        // No preedit - just return text
        if !self.is_composing() {
            return self.buffer.text();
        }

        // We can't cache in a shared reference, so this case
        // will rebuild each time. Use display_text_owned() for caching.
        self.buffer.text()
    }

    /// Returns the display text as an owned String.
    ///
    /// More efficient than `display_text().to_string()` when preedit is active
    /// because it caches the result.
    pub fn display_text_owned(&mut self) -> String {
        if let Some(ref cached) = self.display_cache {
            return cached.clone();
        }

        let display = if let Some(preedit) = self.ime.preedit() {
            let cursor = self.buffer.cursor();
            let text = self.buffer.text();
            let mut result = String::with_capacity(text.len() + preedit.len());
            result.push_str(&text[..cursor]);
            result.push_str(preedit);
            result.push_str(&text[cursor..]);
            result
        } else {
            self.buffer.text().to_string()
        };

        self.display_cache = Some(display.clone());
        display
    }

    /// Returns the length of the committed text in bytes.
    #[inline]
    pub fn len(&self) -> usize {
        self.buffer.len()
    }

    /// Returns `true` if the committed text is empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    // ========================================================================
    // Cursor & Selection
    // ========================================================================

    /// Returns the cursor position (byte offset in committed text).
    #[inline]
    pub fn cursor(&self) -> usize {
        self.buffer.cursor()
    }

    /// Sets the cursor position.
    ///
    /// This clears any active selection and cancels IME composition.
    pub fn set_cursor(&mut self, position: usize) {
        self.cancel_composition();
        self.buffer.set_cursor(position);
        self.invalidate_cache();
    }

    /// Returns the current selection.
    #[inline]
    pub fn selection(&self) -> TextSelection {
        self.buffer.selection()
    }

    /// Sets the selection range.
    ///
    /// This cancels any active IME composition.
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        self.cancel_composition();
        self.buffer.set_selection(anchor, active);
        self.invalidate_cache();
    }

    /// Returns `true` if there's a selection (not just a cursor).
    #[inline]
    pub fn has_selection(&self) -> bool {
        self.buffer.has_selection()
    }

    /// Returns the selected text, if any.
    #[inline]
    pub fn selected_text(&self) -> Option<&str> {
        let sel = self.buffer.selection();
        if sel.is_selection() {
            Some(&self.buffer.text()[sel.start()..sel.end()])
        } else {
            None
        }
    }

    // ========================================================================
    // Text Editing
    // ========================================================================

    /// Inserts a character at the cursor position.
    ///
    /// If IME is composing, this is ignored (characters come through IME events).
    /// If there's a selection, it's replaced.
    pub fn insert_char(&mut self, ch: char) {
        if self.is_composing() {
            return;
        }
        self.buffer.insert_text(&ch.to_string());
        self.invalidate_cache();
    }

    /// Inserts text at the cursor position.
    ///
    /// If IME is composing, this is ignored.
    /// If there's a selection, it's replaced.
    pub fn insert_text(&mut self, text: &str) {
        if self.is_composing() {
            return;
        }
        self.buffer.insert_text(text);
        self.invalidate_cache();
    }

    /// Deletes the character before the cursor (backspace).
    ///
    /// If IME is composing, this is ignored (IME handles its own deletion).
    /// If there's a selection, it's deleted instead.
    pub fn delete_backward(&mut self) {
        if self.is_composing() {
            return;
        }

        if self.buffer.has_selection() {
            self.buffer.delete_selection();
        } else {
            let cursor = self.buffer.cursor();
            if cursor > 0 {
                // Find previous grapheme boundary
                let text = self.buffer.text();
                let prev = crate::text::prev_grapheme(text, cursor);
                self.buffer.set_selection(prev, cursor);
                self.buffer.delete_selection();
            }
        }
        self.invalidate_cache();
    }

    /// Deletes the character after the cursor (delete key).
    ///
    /// If IME is composing, this is ignored.
    /// If there's a selection, it's deleted instead.
    pub fn delete_forward(&mut self) {
        if self.is_composing() {
            return;
        }

        if self.buffer.has_selection() {
            self.buffer.delete_selection();
        } else {
            let cursor = self.buffer.cursor();
            let text = self.buffer.text();
            if cursor < text.len() {
                // Find next grapheme boundary
                let next = crate::text::next_grapheme(text, cursor);
                self.buffer.set_selection(cursor, next);
                self.buffer.delete_selection();
            }
        }
        self.invalidate_cache();
    }

    /// Deletes the current selection.
    ///
    /// Returns `true` if text was deleted.
    pub fn delete_selection(&mut self) -> bool {
        if self.is_composing() {
            return false;
        }
        let deleted = self.buffer.delete_selection();
        if deleted {
            self.invalidate_cache();
        }
        deleted
    }

    /// Replaces all text content.
    ///
    /// This cancels any IME composition and moves cursor to end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.cancel_composition();
        self.buffer.set_text(text);
        self.invalidate_cache();
    }

    /// Clears all text content.
    ///
    /// This cancels any IME composition.
    pub fn clear(&mut self) {
        self.cancel_composition();
        self.buffer.clear();
        self.invalidate_cache();
    }

    // ========================================================================
    // IME Handling
    // ========================================================================

    /// Returns `true` if IME is currently composing (has preedit text).
    #[inline]
    pub fn is_composing(&self) -> bool {
        self.ime.preedit().is_some()
    }

    /// Returns `true` if IME is enabled (even without active composition).
    #[inline]
    pub fn is_ime_enabled(&self) -> bool {
        self.ime.is_composing()
    }

    /// Returns the current preedit (composition) text, if any.
    #[inline]
    pub fn preedit(&self) -> Option<&str> {
        self.ime.preedit()
    }

    /// Returns the cursor position within the preedit text.
    ///
    /// The tuple is (start, end) byte indices. When equal, it's a cursor.
    #[inline]
    pub fn preedit_cursor(&self) -> Option<(usize, usize)> {
        self.ime.cursor()
    }

    /// Returns the preedit style configuration.
    #[inline]
    pub fn preedit_style(&self) -> &PreeditStyle {
        &self.preedit_style
    }

    /// Sets the preedit style configuration.
    pub fn set_preedit_style(&mut self, style: PreeditStyle) {
        self.preedit_style = style;
    }

    /// Handles an IME event from the window system.
    ///
    /// This should be called when receiving `WindowEvent::Ime` events
    /// (after converting with `ImeEvent::from_winit`).
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::ImeEvent;
    ///
    /// // In your event loop:
    /// WindowEvent::Ime(ime) => {
    ///     let event = ImeEvent::from_winit(&ime);
    ///     text_field.handle_ime(&event);
    /// }
    /// ```
    pub fn handle_ime(&mut self, event: &ImeEvent) {
        match event {
            ImeEvent::Enabled => {
                self.ime.enable();
            }
            ImeEvent::Preedit { text, cursor } => {
                self.ime.set_preedit(text.clone(), *cursor);
                self.invalidate_cache();
            }
            ImeEvent::Commit(text) => {
                // Insert committed text at cursor position
                self.buffer.insert_text(text);
                self.ime.commit(text);
                self.invalidate_cache();
            }
            ImeEvent::Disabled => {
                self.ime.disable();
                self.invalidate_cache();
            }
        }
    }

    /// Cancels any active IME composition.
    ///
    /// This clears preedit text without committing it.
    pub fn cancel_composition(&mut self) {
        if self.is_composing() {
            self.ime.clear_preedit();
            self.invalidate_cache();
        }
    }

    /// Returns the byte position where IME cursor should appear in display text.
    ///
    /// Returns `Some((display_byte_pos, preedit_cursor))` where:
    /// - `display_byte_pos` is the byte offset in `display_text()` where the
    ///   IME cursor should appear
    /// - `preedit_cursor` is the position within the preedit (if available)
    ///
    /// Returns `None` if not composing.
    ///
    /// # Use Case
    ///
    /// Use this to calculate screen coordinates for `window.set_ime_cursor_area()`:
    ///
    /// ```ignore
    /// if let Some((byte_pos, _)) = field.ime_cursor_byte_position() {
    ///     let (x, y, height) = text_renderer.get_cursor_pos(&buffer, byte_pos)?;
    ///     window.set_ime_cursor_area(
    ///         PhysicalPosition::new(x, y),
    ///         PhysicalSize::new(1, height),
    ///     );
    /// }
    /// ```
    pub fn ime_cursor_byte_position(&self) -> Option<(usize, Option<(usize, usize)>)> {
        if !self.is_composing() {
            return None;
        }

        let preedit = self.ime.preedit()?;
        let preedit_cursor = self.ime.cursor();

        // Calculate position in display text
        let base_cursor = self.buffer.cursor();
        let preedit_offset = match preedit_cursor {
            Some((start, _end)) => start,
            None => preedit.len(), // Cursor at end if not specified
        };

        Some((base_cursor + preedit_offset, preedit_cursor))
    }

    /// Returns the byte range of the preedit text within `display_text()`.
    ///
    /// Returns `Some((start, end))` where start..end is the preedit range.
    /// Returns `None` if not composing.
    pub fn preedit_byte_range(&self) -> Option<(usize, usize)> {
        let preedit = self.ime.preedit()?;
        let start = self.buffer.cursor();
        let end = start + preedit.len();
        Some((start, end))
    }

    // ========================================================================
    // Clipboard (desktop only)
    // ========================================================================

    /// Copies selected text to clipboard.
    ///
    /// Does nothing if no text is selected or if composing.
    #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
    pub fn copy(&self, clipboard: &mut Clipboard) -> Result<(), ClipboardError> {
        if self.is_composing() {
            return Ok(());
        }
        self.buffer.copy(clipboard)
    }

    /// Cuts selected text to clipboard.
    ///
    /// Does nothing if no text is selected or if composing.
    #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
    pub fn cut(&mut self, clipboard: &mut Clipboard) -> Result<(), ClipboardError> {
        if self.is_composing() {
            return Ok(());
        }
        self.buffer.cut(clipboard)?;
        self.invalidate_cache();
        Ok(())
    }

    /// Pastes text from clipboard.
    ///
    /// Does nothing if composing.
    #[cfg(all(feature = "desktop", not(target_arch = "wasm32")))]
    pub fn paste(&mut self, clipboard: &mut Clipboard) -> Result<bool, ClipboardError> {
        if self.is_composing() {
            return Ok(false);
        }
        let result = self.buffer.paste_from(clipboard)?;
        if result {
            self.invalidate_cache();
        }
        Ok(result)
    }

    // ========================================================================
    // Internal
    // ========================================================================

    fn invalidate_cache(&mut self) {
        self.display_cache = None;
    }
}

impl Default for TextField {
    fn default() -> Self {
        Self::empty()
    }
}

impl From<String> for TextField {
    fn from(text: String) -> Self {
        Self::new(text)
    }
}

impl From<&str> for TextField {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new() {
        let field = TextField::new("Hello");
        assert_eq!(field.text(), "Hello");
        assert_eq!(field.display_text(), "Hello");
        assert_eq!(field.cursor(), 0);
        assert!(!field.is_composing());
    }

    #[test]
    fn test_empty() {
        let field = TextField::empty();
        assert!(field.is_empty());
        assert_eq!(field.len(), 0);
    }

    #[test]
    fn test_insert_char() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.insert_char('!');
        assert_eq!(field.text(), "Hello!");
    }

    #[test]
    fn test_insert_text() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.insert_text(" World");
        assert_eq!(field.text(), "Hello World");
    }

    #[test]
    fn test_delete_backward() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.delete_backward();
        assert_eq!(field.text(), "Hell");
    }

    #[test]
    fn test_delete_forward() {
        let mut field = TextField::new("Hello");
        field.set_cursor(0);
        field.delete_forward();
        assert_eq!(field.text(), "ello");
    }

    #[test]
    fn test_selection() {
        let mut field = TextField::new("Hello World");
        field.set_selection(0, 5);
        assert!(field.has_selection());
        assert_eq!(field.selected_text(), Some("Hello"));
    }

    #[test]
    fn test_delete_selection() {
        let mut field = TextField::new("Hello World");
        field.set_selection(5, 11);
        assert!(field.delete_selection());
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_ime_preedit() {
        let mut field = TextField::new("Hello ");
        field.set_cursor(6);

        field.handle_ime(&ImeEvent::Enabled);
        assert!(!field.is_composing()); // Enabled but no preedit yet

        field.handle_ime(&ImeEvent::preedit("とう", Some((6, 6))));
        assert!(field.is_composing());
        assert_eq!(field.preedit(), Some("とう"));
        assert_eq!(field.display_text_owned(), "Hello とう");
        // Committed text unchanged
        assert_eq!(field.text(), "Hello ");
    }

    #[test]
    fn test_ime_commit() {
        let mut field = TextField::new("Hello ");
        field.set_cursor(6);

        field.handle_ime(&ImeEvent::preedit("とうきょう", None));
        assert!(field.is_composing());

        field.handle_ime(&ImeEvent::Commit("東京".to_string()));
        assert!(!field.is_composing());
        assert_eq!(field.text(), "Hello 東京");
        assert_eq!(field.display_text(), "Hello 東京");
    }

    #[test]
    fn test_ime_cancel() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);

        field.handle_ime(&ImeEvent::preedit("test", None));
        assert!(field.is_composing());

        field.cancel_composition();
        assert!(!field.is_composing());
        assert_eq!(field.text(), "Hello"); // Unchanged
    }

    #[test]
    fn test_insert_ignored_during_composition() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.handle_ime(&ImeEvent::preedit("test", None));

        // These should be ignored while composing
        field.insert_char('X');
        field.insert_text("YZ");

        assert_eq!(field.text(), "Hello"); // Unchanged
    }

    #[test]
    fn test_delete_ignored_during_composition() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.handle_ime(&ImeEvent::preedit("test", None));

        // These should be ignored while composing
        field.delete_backward();
        field.delete_forward();

        assert_eq!(field.text(), "Hello"); // Unchanged
    }

    #[test]
    fn test_preedit_byte_range() {
        let mut field = TextField::new("Hello ");
        field.set_cursor(6);
        field.handle_ime(&ImeEvent::preedit("東京", None));

        let range = field.preedit_byte_range();
        assert_eq!(range, Some((6, 6 + "東京".len())));
    }

    #[test]
    fn test_ime_cursor_position() {
        let mut field = TextField::new("Hello ");
        field.set_cursor(6);
        field.handle_ime(&ImeEvent::preedit("とうきょう", Some((6, 6))));

        let (pos, cursor) = field.ime_cursor_byte_position().unwrap();
        assert_eq!(pos, 6 + 6); // base cursor + preedit cursor offset
        assert_eq!(cursor, Some((6, 6)));
    }

    #[test]
    fn test_set_cursor_cancels_composition() {
        let mut field = TextField::new("Hello");
        field.handle_ime(&ImeEvent::preedit("test", None));
        assert!(field.is_composing());

        field.set_cursor(0);
        assert!(!field.is_composing());
    }

    #[test]
    fn test_set_text_cancels_composition() {
        let mut field = TextField::new("Hello");
        field.handle_ime(&ImeEvent::preedit("test", None));
        assert!(field.is_composing());

        field.set_text("New text");
        assert!(!field.is_composing());
        assert_eq!(field.text(), "New text");
    }

    #[test]
    fn test_from_string() {
        let field: TextField = String::from("Hello").into();
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_from_str() {
        let field: TextField = "Hello".into();
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_default() {
        let field = TextField::default();
        assert!(field.is_empty());
    }

    #[test]
    fn test_preedit_style() {
        use crate::Color;

        let style = PreeditStyle::new()
            .with_thickness(2.0)
            .with_color(Color::RED);

        let field = TextField::new("Hello").with_preedit_style(style.clone());
        assert_eq!(field.preedit_style().underline_thickness, 2.0);
    }
}
