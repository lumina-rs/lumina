//! Text field with IME (Input Method Editor) and undo/redo support.
//!
//! This module provides [`TextField`], a complete text editing state manager that
//! integrates cursor, selection, IME composition, and undo/redo handling. It builds
//! on [`EditableText`] to add international input method support and command-based
//! editing for reversible operations.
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
//! # Undo/Redo
//!
//! Enable undo support with [`with_undo()`](TextField::with_undo):
//!
//! ```rust
//! use lumina::text::TextField;
//!
//! let mut field = TextField::new("Hello").with_undo(100);
//! field.set_cursor(5); // Move cursor to end
//!
//! field.insert_text(" World");
//! assert_eq!(field.text(), "Hello World");
//!
//! field.undo();
//! assert_eq!(field.text(), "Hello");
//!
//! field.redo();
//! assert_eq!(field.text(), "Hello World");
//! ```
//!
//! Undo groups are managed automatically:
//! - Consecutive character typing merges into one undo step
//! - Whitespace/punctuation breaks the group
//! - Cursor movement breaks the group (call [`break_undo_group()`](TextField::break_undo_group))
//!
//! # Example
//!
//! ```rust
//! use lumina::text::TextField;
//! use lumina::ImeEvent;
//!
//! let mut field = TextField::new("Hello ");
//! field.set_cursor(6); // Move cursor to end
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
use crate::text::TextSelection;
use crate::text::clipboard::EditableText;
use crate::text::commands::{DeleteText, InsertText, ReplaceSelection};
use crate::text::undo::UndoManager;

use crate::text::TextClipboard;
#[cfg(all(
    feature = "clipboard",
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
))]
use crate::{Clipboard, ClipboardError};

/// A text field with integrated IME and undo/redo support.
///
/// `TextField` combines:
/// - Text editing (via [`EditableText`])
/// - IME composition tracking (via [`ImeState`])
/// - Undo/redo history (via [`UndoManager`])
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
///
/// # Undo/Redo
///
/// Enable undo with [`with_undo()`](Self::with_undo):
///
/// ```rust
/// use lumina::text::TextField;
///
/// let mut field = TextField::new("Hello").with_undo(100);
/// field.insert_text(" World");
/// field.undo();
/// assert_eq!(field.text(), "Hello");
/// ```
pub struct TextField {
    /// The committed text buffer with cursor/selection.
    buffer: EditableText,
    /// IME composition state.
    ime: ImeState,
    /// Visual style for preedit underline.
    preedit_style: PreeditStyle,
    /// Cached display text (buffer + preedit), cleared on mutation.
    display_cache: Option<String>,
    /// Optional undo/redo manager.
    undo: Option<UndoManager>,
}

impl TextField {
    /// Creates a new text field with the given initial content.
    ///
    /// The cursor is positioned at the start of the text.
    /// Undo is disabled by default; use [`with_undo()`](Self::with_undo) to enable.
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            buffer: EditableText::new(text),
            ime: ImeState::new(),
            preedit_style: PreeditStyle::default(),
            display_cache: None,
            undo: None,
        }
    }

    /// Creates an empty text field.
    pub fn empty() -> Self {
        Self::new(String::new())
    }

    /// Enables undo/redo with the specified history limit.
    ///
    /// # Arguments
    ///
    /// * `max_history` - Maximum number of undo steps to keep. Older steps are
    ///   discarded when this limit is exceeded; 0 keeps none.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// // 100 undo steps is good for most apps
    /// let field = TextField::new("Hello").with_undo(100);
    ///
    /// // For memory-constrained environments
    /// let field = TextField::new("Hello").with_undo(25);
    /// ```
    pub fn with_undo(mut self, max_history: usize) -> Self {
        self.undo = Some(UndoManager::new(max_history));
        self
    }

    /// Enables undo/redo with timeout-based grouping.
    ///
    /// After `group_timeout_ms` milliseconds of no edits, the current undo
    /// group is automatically closed. Use with [`tick()`](Self::tick) to
    /// check timeouts periodically.
    ///
    /// # Arguments
    ///
    /// * `max_history` - Maximum number of undo steps
    /// * `group_timeout_ms` - Milliseconds before group auto-closes
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let field = TextField::new("Hello")
    ///     .with_undo_timeout(100, 500); // Close group after 500ms pause
    /// ```
    pub fn with_undo_timeout(mut self, max_history: usize, group_timeout_ms: u64) -> Self {
        self.undo = Some(UndoManager::with_timeout(max_history, group_timeout_ms));
        self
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
            let cursor = text.floor_char_boundary(cursor);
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
    /// This clears any active selection, cancels IME composition, and breaks
    /// the current undo group.
    pub fn set_cursor(&mut self, position: usize) {
        self.cancel_composition();
        self.break_undo_group();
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
    /// This cancels any active IME composition and breaks the current undo group.
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        self.cancel_composition();
        self.break_undo_group();
        self.buffer.set_selection(anchor, active);
        self.invalidate_cache();
    }

    /// Updates the selection range during an interactive drag (such as moving
    /// touch selection handles) without cancelling IME composition or breaking
    /// the current undo group.
    pub fn adjust_selection(&mut self, anchor: usize, active: usize) {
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
    ///
    /// With undo enabled, consecutive character insertions merge into one undo step.
    pub fn insert_char(&mut self, ch: char) {
        if self.is_composing() {
            return;
        }
        self.do_insert_text(&ch.to_string());
    }

    /// Inserts text at the cursor position.
    ///
    /// If IME is composing, this is ignored.
    /// If there's a selection, it's replaced.
    ///
    /// With undo enabled, this creates a single undo step.
    pub fn insert_text(&mut self, text: &str) {
        if self.is_composing() {
            return;
        }
        self.do_insert_text(text);
    }

    /// Performs text insertion with undo support (does not check IME composing state).
    fn do_insert_text(&mut self, text: &str) {
        let sel = self.buffer.selection();

        if sel.is_selection() {
            // Replace selection
            let old_text = self.buffer.text()[sel.start()..sel.end()].to_string();
            if let Some(ref mut undo) = self.undo {
                let cmd = ReplaceSelection::new(sel.start(), sel.end(), old_text, text);
                let mut buf = self.buffer.text().to_string();
                let mut cursor = self.buffer.cursor();
                undo.execute(cmd, &mut buf, &mut cursor);
                self.buffer.set_text(buf);
                self.buffer.set_cursor(cursor);
            } else {
                self.buffer.insert_text(text);
            }
        } else {
            // Simple insert
            let pos = self.buffer.cursor();
            if let Some(ref mut undo) = self.undo {
                let cmd = InsertText::new(pos, text);
                let mut buf = self.buffer.text().to_string();
                let mut cursor = self.buffer.cursor();
                undo.execute(cmd, &mut buf, &mut cursor);
                self.buffer.set_text(buf);
                self.buffer.set_cursor(cursor);
            } else {
                self.buffer.insert_text(text);
            }
        }
        self.invalidate_cache();
    }

    /// Deletes the character before the cursor (backspace).
    ///
    /// If IME is composing, this is ignored (IME handles its own deletion).
    /// If there's a selection, it's deleted instead.
    ///
    /// With undo enabled, consecutive backspaces merge into one undo step.
    pub fn delete_backward(&mut self) {
        if self.is_composing() {
            return;
        }

        if self.buffer.has_selection() {
            self.do_delete_selection();
        } else {
            let cursor = self.buffer.cursor();
            if cursor > 0 {
                // Find previous grapheme boundary
                let text = self.buffer.text();
                let prev = crate::text::prev_grapheme(text, cursor);
                let deleted = text[prev..cursor].to_string();

                if let Some(ref mut undo) = self.undo {
                    let cmd = DeleteText::new(prev, cursor, deleted);
                    let mut buf = self.buffer.text().to_string();
                    let mut cur = cursor;
                    undo.execute(cmd, &mut buf, &mut cur);
                    self.buffer.set_text(buf);
                    self.buffer.set_cursor(cur);
                } else {
                    self.buffer.set_selection(prev, cursor);
                    self.buffer.delete_selection();
                }
            }
        }
        self.invalidate_cache();
    }

    /// Deletes the character after the cursor (delete key).
    ///
    /// If IME is composing, this is ignored.
    /// If there's a selection, it's deleted instead.
    ///
    /// With undo enabled, consecutive forward deletes merge into one undo step.
    pub fn delete_forward(&mut self) {
        if self.is_composing() {
            return;
        }

        if self.buffer.has_selection() {
            self.do_delete_selection();
        } else {
            let cursor = self.buffer.cursor();
            let text = self.buffer.text();
            if cursor < text.len() {
                // Find next grapheme boundary
                let next = crate::text::next_grapheme(text, cursor);
                let deleted = text[cursor..next].to_string();

                if let Some(ref mut undo) = self.undo {
                    let cmd = DeleteText::new(cursor, next, deleted);
                    let mut buf = self.buffer.text().to_string();
                    let mut cur = cursor;
                    undo.execute(cmd, &mut buf, &mut cur);
                    self.buffer.set_text(buf);
                    self.buffer.set_cursor(cur);
                } else {
                    self.buffer.set_selection(cursor, next);
                    self.buffer.delete_selection();
                }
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
        self.do_delete_selection()
    }

    /// Performs selection deletion with undo support (does not check IME composing state).
    fn do_delete_selection(&mut self) -> bool {
        let sel = self.buffer.selection();
        if !sel.is_selection() {
            return false;
        }

        let deleted = self.buffer.text()[sel.start()..sel.end()].to_string();

        if let Some(ref mut undo) = self.undo {
            let cmd = DeleteText::new(sel.start(), sel.end(), deleted);
            let mut buf = self.buffer.text().to_string();
            let mut cursor = sel.start();
            undo.execute(cmd, &mut buf, &mut cursor);
            self.buffer.set_text(buf);
            self.buffer.set_cursor(cursor);
        } else {
            self.buffer.delete_selection();
        }
        self.invalidate_cache();
        true
    }

    /// Replaces all text content.
    ///
    /// This cancels any IME composition, clears undo history, and moves cursor to end.
    pub fn set_text(&mut self, text: impl Into<String>) {
        self.cancel_composition();
        if let Some(ref mut undo) = self.undo {
            undo.clear();
        }
        self.buffer.set_text(text);
        self.invalidate_cache();
    }

    /// Clears all text content.
    ///
    /// This cancels any IME composition and clears undo history.
    pub fn clear(&mut self) {
        self.cancel_composition();
        if let Some(ref mut undo) = self.undo {
            undo.clear();
        }
        self.buffer.clear();
        self.invalidate_cache();
    }

    // ========================================================================
    // Undo/Redo
    // ========================================================================

    /// Undo the last edit.
    ///
    /// Returns `true` if an undo was performed.
    /// Returns `false` if undo is disabled or there's nothing to undo.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let mut field = TextField::new("Hello").with_undo(100);
    /// field.set_cursor(5); // Move cursor to end
    /// field.insert_text(" World");
    /// assert_eq!(field.text(), "Hello World");
    ///
    /// assert!(field.undo());
    /// assert_eq!(field.text(), "Hello");
    /// ```
    pub fn undo(&mut self) -> bool {
        if self.is_composing() {
            return false;
        }

        let Some(ref mut undo) = self.undo else {
            return false;
        };

        let mut buf = self.buffer.text().to_string();
        let mut cursor = self.buffer.cursor();
        if undo.undo(&mut buf, &mut cursor) {
            self.buffer.set_text(buf);
            self.buffer.set_cursor(cursor);
            self.invalidate_cache();
            true
        } else {
            false
        }
    }

    /// Redo the last undone edit.
    ///
    /// Returns `true` if a redo was performed.
    /// Returns `false` if undo is disabled or there's nothing to redo.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let mut field = TextField::new("Hello").with_undo(100);
    /// field.set_cursor(5); // Move cursor to end
    /// field.insert_text(" World");
    /// field.undo();
    ///
    /// assert!(field.redo());
    /// assert_eq!(field.text(), "Hello World");
    /// ```
    pub fn redo(&mut self) -> bool {
        if self.is_composing() {
            return false;
        }

        let Some(ref mut undo) = self.undo else {
            return false;
        };

        let mut buf = self.buffer.text().to_string();
        let mut cursor = self.buffer.cursor();
        if undo.redo(&mut buf, &mut cursor) {
            self.buffer.set_text(buf);
            self.buffer.set_cursor(cursor);
            self.invalidate_cache();
            true
        } else {
            false
        }
    }

    /// Check if undo is available.
    ///
    /// Returns `false` if undo is disabled or there's nothing to undo.
    pub fn can_undo(&self) -> bool {
        self.undo.as_ref().is_some_and(|u| u.can_undo())
    }

    /// Check if redo is available.
    ///
    /// Returns `false` if undo is disabled or there's nothing to redo.
    pub fn can_redo(&self) -> bool {
        self.undo.as_ref().is_some_and(|u| u.can_redo())
    }

    /// Break the current undo group.
    ///
    /// Call this when the cursor moves to ensure the next edit starts a new
    /// undo group. Consecutive edits will no longer merge with previous edits.
    pub fn break_undo_group(&mut self) {
        if let Some(ref mut undo) = self.undo {
            undo.break_group();
        }
    }

    /// Check undo group timeout.
    ///
    /// Call this periodically (e.g., each frame) with the current timestamp.
    /// If enough time has passed since the last edit, the current undo group
    /// is closed.
    ///
    /// # Arguments
    ///
    /// * `now_ms` - Current timestamp in milliseconds (e.g., `performance.now()`)
    ///
    /// # Returns
    ///
    /// `true` if the group was closed due to timeout.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let mut field = TextField::new("").with_undo_timeout(100, 500);
    ///
    /// // In your render loop:
    /// // let now_ms = performance.now();  // or web_sys::window().performance().now()
    /// // field.tick(now_ms);
    /// ```
    pub fn tick(&mut self, now_ms: f64) -> bool {
        if let Some(ref mut undo) = self.undo {
            undo.check_timeout(now_ms)
        } else {
            false
        }
    }

    /// Returns `true` if undo/redo is enabled for this field.
    pub fn has_undo(&self) -> bool {
        self.undo.is_some()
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
                self.display_cache = None;
                // Eagerly rebuild cache so display_text() returns the composed string
                self.display_text_owned();
            }
            ImeEvent::Commit(text) => {
                // Committed text replaces an active selection (paste arrives
                // as a commit on web; a composition would have consumed the
                // selection already) and otherwise inserts at the cursor.
                let selection = self.buffer.selection();
                if let Some(ref mut undo) = self.undo {
                    let mut buf = self.buffer.text().to_string();
                    let mut cursor = self.buffer.cursor();
                    if selection.is_selection() {
                        let old = buf[selection.start()..selection.end()].to_string();
                        let cmd =
                            ReplaceSelection::new(selection.start(), selection.end(), old, text);
                        undo.execute(cmd, &mut buf, &mut cursor);
                    } else {
                        let cmd = InsertText::new(cursor, text.as_str());
                        undo.execute(cmd, &mut buf, &mut cursor);
                    }
                    self.buffer.set_text(buf);
                    self.buffer.set_cursor(cursor);
                    // IME commits always break the undo group
                    undo.break_group();
                } else {
                    if selection.is_selection() {
                        self.buffer.delete_selection();
                    }
                    self.buffer.insert_text(text);
                }
                self.ime.commit(text);
                self.invalidate_cache();
            }
            ImeEvent::ReplaceRange { range, text } => {
                self.replace_range(*range, text);
            }
            ImeEvent::SetSelection { anchor, focus } => {
                let current = self.buffer.text();
                let valid = *anchor <= current.len()
                    && *focus <= current.len()
                    && current.is_char_boundary(*anchor)
                    && current.is_char_boundary(*focus);
                if valid {
                    self.set_selection(*anchor, *focus);
                }
            }
            ImeEvent::Disabled => {
                self.ime.disable();
                self.invalidate_cache();
            }
        }
    }

    /// Replaces a byte range of the committed text (see
    /// [`ImeEvent::ReplaceRange`]).
    ///
    /// The cursor moves to the end of the replacement and the edit is an
    /// atomic undo step. Ranges that are inverted, out of bounds, or off
    /// UTF-8 character boundaries are ignored — a platform edit computed
    /// against stale text must not corrupt the buffer.
    fn replace_range(&mut self, (start, end): (usize, usize), text: &str) {
        let current = self.buffer.text();
        let valid = start <= end
            && end <= current.len()
            && current.is_char_boundary(start)
            && current.is_char_boundary(end);
        if !valid {
            return;
        }

        if let Some(ref mut undo) = self.undo {
            let old_text = current[start..end].to_string();
            let cmd = ReplaceSelection::new(start, end, old_text, text);
            let mut buf = self.buffer.text().to_string();
            let mut cursor = self.buffer.cursor();
            undo.execute(cmd, &mut buf, &mut cursor);
            self.buffer.set_text(buf);
            self.buffer.set_cursor(cursor);
            // Platform replacements (autocorrect) always break the group, so
            // undo restores the user's own typing as they wrote it.
            undo.break_group();
        } else {
            let mut buf = current.to_string();
            buf.replace_range(start..end, text);
            self.buffer.set_text(buf);
            self.buffer.set_cursor(start + text.len());
        }
        self.invalidate_cache();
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
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
    pub fn copy(&self, clipboard: &mut Clipboard) -> Result<(), ClipboardError> {
        if self.is_composing() {
            return Ok(());
        }
        self.buffer.copy(clipboard)
    }

    /// Cuts selected text to clipboard.
    ///
    /// Does nothing if no text is selected or if composing.
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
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
    #[cfg(all(
        feature = "clipboard",
        not(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))
    ))]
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
    // Accessibility
    // ========================================================================

    /// Returns accessibility attributes for the current text field state, for
    /// the field's view ([`View::accessibility`](crate::api::View::accessibility)).
    ///
    /// The caret and selection are not among them: a screen reader is given
    /// them from the edit state of the view showing the text
    /// ([`View::text_edit_info`](crate::api::View::text_edit_info)), as the
    /// frame drew it.
    ///
    /// # Arguments
    ///
    /// * `label` - The accessible name for this field (e.g., "Username", "Email")
    /// * `multiline` - Whether this is a multiline text area
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    /// use lumina::a11y::{AccessibilityAttrs, Role};
    ///
    /// let field = TextField::new("john_doe");
    /// let attrs = field.accessibility_attrs("Username", false);
    ///
    /// assert_eq!(attrs.label, Some("Username".to_string()));
    /// assert_eq!(attrs.role, Role::TextField);
    /// assert!(attrs.editable);
    /// ```
    pub fn accessibility_attrs(
        &self,
        label: impl Into<String>,
        multiline: bool,
    ) -> crate::a11y::AccessibilityAttrs {
        use crate::a11y::{AccessibilityAttrs, Role};

        AccessibilityAttrs::new()
            .role(Role::TextField)
            .label(label)
            .value(self.text().to_string())
            .editable(true)
            .multiline(multiline)
    }

    /// Returns accessibility attributes with a placeholder.
    ///
    /// Similar to [`accessibility_attrs`](Self::accessibility_attrs) but also
    /// sets placeholder text that screen readers announce when the field is empty.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let field = TextField::empty();
    /// let attrs = field.accessibility_attrs_with_placeholder(
    ///     "Email",
    ///     "name@example.com",
    ///     false,
    /// );
    ///
    /// assert_eq!(attrs.placeholder, Some("name@example.com".to_string()));
    /// ```
    pub fn accessibility_attrs_with_placeholder(
        &self,
        label: impl Into<String>,
        placeholder: impl Into<String>,
        multiline: bool,
    ) -> crate::a11y::AccessibilityAttrs {
        self.accessibility_attrs(label, multiline)
            .placeholder(placeholder)
    }

    /// Returns the selection range for accessibility purposes.
    ///
    /// Returns `(start, end)` byte offsets. When the field has a cursor
    /// (no selection), `start == end`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::TextField;
    ///
    /// let mut field = TextField::new("Hello World");
    /// field.set_selection(0, 5);
    ///
    /// assert_eq!(field.accessibility_selection(), (0, 5));
    /// ```
    pub fn accessibility_selection(&self) -> (usize, usize) {
        let sel = self.selection();
        (sel.anchor, sel.active)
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
    fn test_ime_replace_range() {
        let mut field = TextField::new("I saw teh cat");
        field.set_cursor(13);

        // Autocorrect rewrites the finished word.
        field.handle_ime(&ImeEvent::ReplaceRange {
            range: (6, 9),
            text: "the".to_string(),
        });
        assert_eq!(field.text(), "I saw the cat");
        assert_eq!(field.cursor(), 9);
    }

    #[test]
    fn test_ime_replace_range_invalid_ignored() {
        let mut field = TextField::new("東京");

        // Out of bounds.
        field.handle_ime(&ImeEvent::ReplaceRange {
            range: (0, 99),
            text: "x".to_string(),
        });
        assert_eq!(field.text(), "東京");

        // Off a character boundary ("東" spans bytes 0..3).
        field.handle_ime(&ImeEvent::ReplaceRange {
            range: (0, 1),
            text: "x".to_string(),
        });
        assert_eq!(field.text(), "東京");

        // Inverted.
        field.handle_ime(&ImeEvent::ReplaceRange {
            range: (3, 0),
            text: "x".to_string(),
        });
        assert_eq!(field.text(), "東京");
    }

    #[test]
    fn test_ime_replace_range_undo_is_atomic() {
        let mut field = TextField::new("teh").with_undo(100);
        field.set_cursor(3);

        field.handle_ime(&ImeEvent::ReplaceRange {
            range: (0, 3),
            text: "the".to_string(),
        });
        assert_eq!(field.text(), "the");

        assert!(field.undo());
        assert_eq!(field.text(), "teh");
    }

    #[test]
    fn test_ime_set_selection_moves_caret_and_selection() {
        let mut field = TextField::new("hello 東京");
        field.handle_ime(&ImeEvent::preedit("x", None));
        assert!(field.is_composing());

        // Forward selection across ASCII and multibyte text; cancels composition.
        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 6,
            focus: 9,
        });
        assert!(!field.is_composing());
        assert_eq!(field.selection().anchor, 6);
        assert_eq!(field.selection().active, 9);
        assert_eq!(field.selected_text(), Some("東"));

        // Backward selection keeps its direction.
        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 5,
            focus: 1,
        });
        assert_eq!(field.selection().anchor, 5);
        assert_eq!(field.selection().active, 1);
        assert_eq!(field.selected_text(), Some("ello"));

        // Bare caret.
        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 12,
            focus: 12,
        });
        assert_eq!(field.cursor(), 12);
        assert!(!field.has_selection());
    }

    #[test]
    fn test_ime_set_selection_invalid_ignored() {
        let mut field = TextField::new("東京");
        field.set_cursor(3);

        // Out of bounds.
        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 0,
            focus: 99,
        });
        assert_eq!(field.cursor(), 3);
        assert!(!field.has_selection());

        // Off a UTF-8 character boundary ("東" spans bytes 0..3).
        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 0,
            focus: 1,
        });
        assert_eq!(field.cursor(), 3);
        assert!(!field.has_selection());

        field.handle_ime(&ImeEvent::SetSelection {
            anchor: 2,
            focus: 6,
        });
        assert_eq!(field.cursor(), 3);
        assert!(!field.has_selection());
    }

    #[test]
    fn test_ime_commit_replaces_selection() {
        // Paste arrives as a Commit on web; it must consume the selection.
        let mut field = TextField::new("hello world");
        field.set_selection(6, 11); // "world"

        field.handle_ime(&ImeEvent::Commit("there".to_string()));
        assert_eq!(field.text(), "hello there");
        assert_eq!(field.cursor(), 11);
        assert!(!field.has_selection());
    }

    #[test]
    fn test_ime_commit_replaces_selection_undo() {
        let mut field = TextField::new("hello world").with_undo(100);
        field.set_selection(6, 11);

        field.handle_ime(&ImeEvent::Commit("there".to_string()));
        assert_eq!(field.text(), "hello there");

        assert!(field.undo());
        assert_eq!(field.text(), "hello world");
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

    // =========================================================================
    // Undo/Redo Tests
    // =========================================================================

    #[test]
    fn test_undo_disabled_by_default() {
        let field = TextField::new("Hello");
        assert!(!field.has_undo());
        assert!(!field.can_undo());
        assert!(!field.can_redo());
    }

    #[test]
    fn test_with_undo() {
        let field = TextField::new("Hello").with_undo(100);
        assert!(field.has_undo());
    }

    #[test]
    fn test_undo_insert() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(5);
        field.insert_text(" World");
        assert_eq!(field.text(), "Hello World");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_redo_insert() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(5);
        field.insert_text(" World");
        field.undo();

        assert!(field.redo());
        assert_eq!(field.text(), "Hello World");
    }

    #[test]
    fn test_undo_delete_backward() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(5);
        field.delete_backward();
        assert_eq!(field.text(), "Hell");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_undo_delete_forward() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(0);
        field.delete_forward();
        assert_eq!(field.text(), "ello");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello");
    }

    #[test]
    fn test_undo_replace_selection() {
        let mut field = TextField::new("Hello World").with_undo(100);
        field.set_selection(6, 11);
        field.insert_text("Universe");
        assert_eq!(field.text(), "Hello Universe");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello World");
    }

    #[test]
    fn test_undo_delete_selection() {
        let mut field = TextField::new("Hello World").with_undo(100);
        field.set_selection(5, 11);
        field.delete_selection();
        assert_eq!(field.text(), "Hello");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello World");
    }

    #[test]
    fn test_undo_merge_typing() {
        let mut field = TextField::new("").with_undo(100);

        // Type "Hello" one character at a time
        field.insert_char('H');
        field.insert_char('e');
        field.insert_char('l');
        field.insert_char('l');
        field.insert_char('o');
        assert_eq!(field.text(), "Hello");

        // Should undo all at once since they merge
        assert!(field.undo());
        assert_eq!(field.text(), "");
    }

    #[test]
    fn test_undo_no_merge_after_cursor_move() {
        let mut field = TextField::new("").with_undo(100);

        field.insert_char('a');
        field.insert_char('b');
        field.set_cursor(2); // This breaks the group
        field.insert_char('c');
        assert_eq!(field.text(), "abc");

        // Undo should only remove "c"
        field.undo();
        assert_eq!(field.text(), "ab");

        // Undo should remove "ab"
        field.undo();
        assert_eq!(field.text(), "");
    }

    #[test]
    fn test_redo_cleared_on_new_edit() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(5);

        field.insert_text("!");
        field.undo();
        assert!(field.can_redo());

        field.insert_text("?");
        assert!(!field.can_redo());
    }

    #[test]
    fn test_undo_during_composition_ignored() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.set_cursor(5);
        field.insert_text("!");
        field.handle_ime(&ImeEvent::preedit("test", None));

        // Can't undo during composition
        assert!(!field.undo());
        assert_eq!(field.text(), "Hello!");
    }

    #[test]
    fn test_ime_commit_undo() {
        let mut field = TextField::new("Hello ").with_undo(100);
        field.set_cursor(6);

        field.handle_ime(&ImeEvent::preedit("とうきょう", None));
        field.handle_ime(&ImeEvent::Commit("東京".to_string()));
        assert_eq!(field.text(), "Hello 東京");

        assert!(field.undo());
        assert_eq!(field.text(), "Hello ");
    }

    #[test]
    fn test_set_text_clears_undo() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.insert_text(" World");
        assert!(field.can_undo());

        field.set_text("New content");
        assert!(!field.can_undo());
    }

    #[test]
    fn test_clear_clears_undo() {
        let mut field = TextField::new("Hello").with_undo(100);
        field.insert_text(" World");
        assert!(field.can_undo());

        field.clear();
        assert!(!field.can_undo());
    }

    #[test]
    fn test_break_undo_group() {
        let mut field = TextField::new("").with_undo(100);

        field.insert_char('a');
        field.break_undo_group();
        field.insert_char('b');
        assert_eq!(field.text(), "ab");

        field.undo();
        assert_eq!(field.text(), "a");

        field.undo();
        assert_eq!(field.text(), "");
    }

    #[test]
    fn test_tick_timeout() {
        let mut field = TextField::new("").with_undo_timeout(100, 500);

        // Type quickly
        field.insert_char('a');
        assert!(!field.tick(100.0)); // 100ms elapsed, no timeout

        // Wait longer
        assert!(field.tick(700.0)); // 600ms since last edit, timeout triggers

        // Next edit starts new group
        field.insert_char('b');
        field.undo();
        assert_eq!(field.text(), "a");
    }

    // =========================================================================
    // Accessibility Tests
    // =========================================================================

    #[test]
    fn test_accessibility_attrs() {
        use crate::a11y::Role;

        let field = TextField::new("john_doe");
        let attrs = field.accessibility_attrs("Username", false);

        assert_eq!(attrs.label, Some("Username".to_string()));
        assert_eq!(attrs.role, Role::TextField);
        assert_eq!(attrs.value, Some("john_doe".to_string()));
        assert!(attrs.editable);
        assert!(!attrs.multiline);
    }

    #[test]
    fn test_accessibility_attrs_multiline() {
        let field = TextField::new("Line 1\nLine 2");
        let attrs = field.accessibility_attrs("Notes", true);

        assert!(attrs.multiline);
        assert_eq!(attrs.value, Some("Line 1\nLine 2".to_string()));
    }

    #[test]
    fn test_accessibility_attrs_with_placeholder() {
        let field = TextField::empty();
        let attrs = field.accessibility_attrs_with_placeholder("Email", "name@example.com", false);

        assert_eq!(attrs.placeholder, Some("name@example.com".to_string()));
        assert_eq!(attrs.label, Some("Email".to_string()));
    }

    #[test]
    fn test_accessibility_selection() {
        let mut field = TextField::new("Hello World");
        field.set_selection(6, 11);

        assert_eq!(field.accessibility_selection(), (6, 11));
    }

    #[test]
    fn test_accessibility_cursor() {
        let mut field = TextField::new("Hello");
        field.set_cursor(3);

        assert_eq!(field.accessibility_selection(), (3, 3));
    }

    #[test]
    fn adjust_selection_preserves_composition_and_undo_group() {
        let mut field = TextField::new("Hello");
        field.set_cursor(5);
        field.insert_char('!');
        // Adjusting selection during a handle drag must NOT break the active undo group.
        field.adjust_selection(0, 3);
        assert_eq!(field.selection(), TextSelection::new(0, 3));
        field.set_cursor(6);
        // Meanwhile an active IME composition must survive adjust_selection.
        field.handle_ime(&ImeEvent::Preedit {
            text: "ni".to_string(),
            cursor: Some((2, 2)),
        });
        assert!(field.is_composing());
        field.adjust_selection(1, 4);
        assert!(field.is_composing());
        assert_eq!(field.selection(), TextSelection::new(1, 4));
        // Contrast: set_selection cancels composition.
        field.set_selection(2, 5);
        assert!(!field.is_composing());
    }
}
