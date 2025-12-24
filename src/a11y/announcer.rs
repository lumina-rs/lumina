//! Live announcements for text editing operations.
//!
//! This module provides [`TextAnnouncer`] which generates announcements for
//! screen readers when cursor position or selection changes. These announcements
//! help blind users understand what text they're navigating through.
//!
//! # Usage
//!
//! ```rust
//! use lumina::a11y::TextAnnouncer;
//!
//! let mut announcer = TextAnnouncer::new();
//! let text = "Hello World";
//!
//! // User presses Right arrow from position 0 to 1
//! if let Some(msg) = announcer.on_cursor_move(0, 1, text) {
//!     // msg is "H" - announce what was passed over
//!     // Screen reader will say "H"
//! }
//!
//! // User presses Shift+End to select to end of line
//! if let Some(msg) = announcer.on_selection_change(None, Some((0, 11)), text) {
//!     // msg is "selected: Hello World"
//! }
//! ```
//!
//! # Integration
//!
//! Connect the announcer output to a live region:
//!
//! ```ignore
//! // Desktop (AccessKit): Set live region content
//! if let Some(announcement) = announcer.on_cursor_move(old, new, text) {
//!     live_region_node.set_live(Live::Polite);
//!     live_region_node.set_value(announcement);
//! }
//!
//! // WASM (ARIA): Update aria-live element
//! if let Some(announcement) = announcer.on_cursor_move(old, new, text) {
//!     live_region_element.set_text_content(Some(&announcement));
//! }
//! ```

use unicode_segmentation::UnicodeSegmentation;

/// Generates screen reader announcements for text navigation.
///
/// `TextAnnouncer` tracks cursor movement and selection changes to produce
/// appropriate announcements. It remembers the last known state to determine
/// what changed.
///
/// # Announcement Behaviors
///
/// - **Character movement**: Announces the character passed over
/// - **Word movement**: Announces the word navigated to
/// - **Line movement**: Announces the new line content
/// - **Selection created**: "selected: {text}"
/// - **Selection extended**: "extended selection to: {text}"
/// - **Selection cleared**: "selection cleared"
///
/// # Example
///
/// ```rust
/// use lumina::a11y::TextAnnouncer;
///
/// let mut ann = TextAnnouncer::new();
/// let text = "Hello, World!";
///
/// // Character by character navigation
/// assert_eq!(ann.on_cursor_move(0, 1, text), Some("H".to_string()));
/// assert_eq!(ann.on_cursor_move(1, 2, text), Some("e".to_string()));
///
/// // Moving backwards
/// assert_eq!(ann.on_cursor_move(2, 1, text), Some("e".to_string()));
/// ```
#[derive(Debug, Clone, Default)]
pub struct TextAnnouncer {
    /// Last known cursor position (byte offset)
    last_cursor: Option<usize>,
    /// Last known selection range (start, end byte offsets)
    last_selection: Option<(usize, usize)>,
}

impl TextAnnouncer {
    /// Creates a new announcer with no prior state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an announcer with a known initial cursor position.
    ///
    /// Use this when you know the starting cursor position (e.g., when a
    /// text field receives focus).
    pub fn with_cursor(cursor: usize) -> Self {
        Self {
            last_cursor: Some(cursor),
            last_selection: None,
        }
    }

    /// Generates an announcement for cursor movement.
    ///
    /// Returns `Some(announcement)` describing what text was passed over,
    /// or `None` if the movement doesn't warrant an announcement.
    ///
    /// # Arguments
    ///
    /// * `old_cursor` - Previous cursor position (byte offset)
    /// * `new_cursor` - New cursor position (byte offset)
    /// * `text` - The text content
    ///
    /// # Returns
    ///
    /// - Moving forward: Returns the character(s) passed over
    /// - Moving backward: Returns the character(s) passed over
    /// - No movement: Returns `None`
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::a11y::TextAnnouncer;
    ///
    /// let mut ann = TextAnnouncer::new();
    /// let text = "Hello";
    ///
    /// // Moving right
    /// assert_eq!(ann.on_cursor_move(0, 1, text), Some("H".to_string()));
    ///
    /// // Moving left
    /// assert_eq!(ann.on_cursor_move(5, 4, text), Some("o".to_string()));
    /// ```
    pub fn on_cursor_move(
        &mut self,
        old_cursor: usize,
        new_cursor: usize,
        text: &str,
    ) -> Option<String> {
        // Update state
        self.last_cursor = Some(new_cursor);

        // No movement
        if old_cursor == new_cursor {
            return None;
        }

        // Clamp to valid range
        let len = text.len();
        let old = old_cursor.min(len);
        let new = new_cursor.min(len);

        if old == new {
            return None;
        }

        // Extract the text that was passed over
        let (start, end) = if new > old { (old, new) } else { (new, old) };

        // Get the text, handling unicode properly
        let passed = &text[start..end];

        if passed.is_empty() {
            return None;
        }

        Some(passed.to_string())
    }

    /// Generates an announcement for word-level cursor movement.
    ///
    /// This is typically used for Ctrl+Arrow (or Option+Arrow on macOS) navigation.
    /// Announces the word that was navigated to.
    ///
    /// # Arguments
    ///
    /// * `new_cursor` - New cursor position (byte offset)
    /// * `text` - The text content
    ///
    /// # Returns
    ///
    /// The word at or around the cursor position.
    pub fn on_word_move(&mut self, new_cursor: usize, text: &str) -> Option<String> {
        self.last_cursor = Some(new_cursor);

        // Find word at cursor
        let word = word_at_position(text, new_cursor);
        if word.is_empty() {
            None
        } else {
            Some(word.to_string())
        }
    }

    /// Generates an announcement for line-level cursor movement.
    ///
    /// This is typically used for Up/Down arrow navigation. Announces the
    /// content of the new line.
    ///
    /// # Arguments
    ///
    /// * `new_cursor` - New cursor position (byte offset)
    /// * `text` - The text content
    ///
    /// # Returns
    ///
    /// The content of the line containing the cursor, or "blank line" if empty.
    pub fn on_line_move(&mut self, new_cursor: usize, text: &str) -> Option<String> {
        self.last_cursor = Some(new_cursor);

        // Find line at cursor
        let line = line_at_position(text, new_cursor);

        if line.is_empty() {
            Some("blank line".to_string())
        } else {
            Some(line.to_string())
        }
    }

    /// Generates an announcement for selection changes.
    ///
    /// # Arguments
    ///
    /// * `old_selection` - Previous selection (start, end), or `None` for no selection
    /// * `new_selection` - New selection (start, end), or `None` for no selection
    /// * `text` - The text content
    ///
    /// # Returns
    ///
    /// - Selection created: "selected: {text}"
    /// - Selection extended: "extended to: {added text}"
    /// - Selection cleared: "selection cleared"
    /// - No change: `None`
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::a11y::TextAnnouncer;
    ///
    /// let mut ann = TextAnnouncer::new();
    /// let text = "Hello World";
    ///
    /// // Create selection
    /// let msg = ann.on_selection_change(None, Some((0, 5)), text);
    /// assert_eq!(msg, Some("selected: Hello".to_string()));
    ///
    /// // Extend selection
    /// let msg = ann.on_selection_change(Some((0, 5)), Some((0, 11)), text);
    /// assert_eq!(msg, Some("extended to:  World".to_string()));
    ///
    /// // Clear selection
    /// let msg = ann.on_selection_change(Some((0, 11)), None, text);
    /// assert_eq!(msg, Some("selection cleared".to_string()));
    /// ```
    pub fn on_selection_change(
        &mut self,
        old_selection: Option<(usize, usize)>,
        new_selection: Option<(usize, usize)>,
        text: &str,
    ) -> Option<String> {
        // Update state
        self.last_selection = new_selection;

        match (old_selection, new_selection) {
            // No change
            (None, None) => None,
            (Some((oa, ob)), Some((na, nb))) if oa == na && ob == nb => None,

            // Selection cleared
            (Some(_), None) => Some("selection cleared".to_string()),

            // New selection created
            (None, Some((start, end))) => {
                let (s, e) = normalize_range(start, end);
                let selected = &text[s.min(text.len())..e.min(text.len())];
                if selected.is_empty() {
                    None
                } else {
                    Some(format!("selected: {}", selected))
                }
            }

            // Selection extended or contracted
            (Some((old_start, old_end)), Some((new_start, new_end))) => {
                let (os, oe) = normalize_range(old_start, old_end);
                let (ns, ne) = normalize_range(new_start, new_end);

                // Calculate the difference
                if ns == os {
                    // Start same, end changed
                    if ne > oe {
                        // Extended
                        let added = &text[oe.min(text.len())..ne.min(text.len())];
                        Some(format!("extended to: {}", added))
                    } else {
                        // Contracted
                        let removed = &text[ne.min(text.len())..oe.min(text.len())];
                        Some(format!("unselected: {}", removed))
                    }
                } else if ne == oe {
                    // End same, start changed
                    if ns < os {
                        // Extended backward
                        let added = &text[ns.min(text.len())..os.min(text.len())];
                        Some(format!("extended to: {}", added))
                    } else {
                        // Contracted from start
                        let removed = &text[os.min(text.len())..ns.min(text.len())];
                        Some(format!("unselected: {}", removed))
                    }
                } else {
                    // Complete change - announce new selection
                    let selected = &text[ns.min(text.len())..ne.min(text.len())];
                    Some(format!("selected: {}", selected))
                }
            }
        }
    }

    /// Generates an announcement for text insertion.
    ///
    /// # Arguments
    ///
    /// * `inserted` - The text that was inserted
    ///
    /// # Returns
    ///
    /// For single characters, returns the character.
    /// For multiple characters, returns "inserted: {text}".
    pub fn on_text_insert(&mut self, inserted: &str) -> Option<String> {
        if inserted.is_empty() {
            return None;
        }

        // Count graphemes
        let graphemes: Vec<&str> = inserted.graphemes(true).collect();

        if graphemes.len() == 1 {
            // Single character - just announce it
            Some(graphemes[0].to_string())
        } else {
            // Multiple characters (e.g., paste)
            Some(format!("inserted: {}", inserted))
        }
    }

    /// Generates an announcement for text deletion.
    ///
    /// # Arguments
    ///
    /// * `deleted` - The text that was deleted
    ///
    /// # Returns
    ///
    /// For single characters, returns "deleted: {char}".
    /// For multiple characters (selection delete), returns "deleted: {text}".
    pub fn on_text_delete(&mut self, deleted: &str) -> Option<String> {
        if deleted.is_empty() {
            return None;
        }

        Some(format!("deleted: {}", deleted))
    }

    /// Resets the announcer state.
    ///
    /// Call this when the text field loses focus or content is completely
    /// replaced to prevent incorrect announcements.
    pub fn reset(&mut self) {
        self.last_cursor = None;
        self.last_selection = None;
    }

    /// Updates cursor position without generating an announcement.
    ///
    /// Useful for silently updating state after programmatic changes.
    pub fn set_cursor(&mut self, cursor: usize) {
        self.last_cursor = Some(cursor);
    }

    /// Updates selection without generating an announcement.
    ///
    /// Useful for silently updating state after programmatic changes.
    pub fn set_selection(&mut self, selection: Option<(usize, usize)>) {
        self.last_selection = selection;
    }
}

/// Normalizes a range to ensure start <= end.
fn normalize_range(start: usize, end: usize) -> (usize, usize) {
    if start <= end {
        (start, end)
    } else {
        (end, start)
    }
}

/// Finds the word at the given byte position.
fn word_at_position(text: &str, pos: usize) -> &str {
    let pos = pos.min(text.len());

    // Find word boundaries
    let bytes = text.as_bytes();

    // Search backwards for word start
    let mut start = pos;
    while start > 0 && !bytes[start - 1].is_ascii_whitespace() {
        start -= 1;
    }

    // Search forwards for word end
    let mut end = pos;
    while end < text.len() && !bytes[end].is_ascii_whitespace() {
        end += 1;
    }

    &text[start..end]
}

/// Finds the line at the given byte position.
fn line_at_position(text: &str, pos: usize) -> &str {
    let pos = pos.min(text.len());
    let bytes = text.as_bytes();

    // Find line start
    let mut start = pos;
    while start > 0 && bytes[start - 1] != b'\n' {
        start -= 1;
    }

    // Find line end
    let mut end = pos;
    while end < text.len() && bytes[end] != b'\n' {
        end += 1;
    }

    &text[start..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // Cursor Movement Tests
    // =========================================================================

    #[test]
    fn cursor_move_forward() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello";

        assert_eq!(ann.on_cursor_move(0, 1, text), Some("H".to_string()));
        assert_eq!(ann.on_cursor_move(1, 2, text), Some("e".to_string()));
    }

    #[test]
    fn cursor_move_backward() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello";

        assert_eq!(ann.on_cursor_move(5, 4, text), Some("o".to_string()));
        assert_eq!(ann.on_cursor_move(4, 3, text), Some("l".to_string()));
    }

    #[test]
    fn cursor_move_no_change() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello";

        assert_eq!(ann.on_cursor_move(2, 2, text), None);
    }

    #[test]
    fn cursor_move_multiple_chars() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        // Jump multiple characters (e.g., word navigation)
        assert_eq!(ann.on_cursor_move(0, 5, text), Some("Hello".to_string()));
    }

    #[test]
    fn cursor_move_unicode() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello 東京!";

        // Move past ASCII
        assert_eq!(ann.on_cursor_move(0, 6, text), Some("Hello ".to_string()));

        // Move past first kanji (東 = 3 bytes)
        assert_eq!(ann.on_cursor_move(6, 9, text), Some("東".to_string()));
    }

    // =========================================================================
    // Word Movement Tests
    // =========================================================================

    #[test]
    fn word_move_simple() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        assert_eq!(ann.on_word_move(0, text), Some("Hello".to_string()));
        assert_eq!(ann.on_word_move(6, text), Some("World".to_string()));
    }

    #[test]
    fn word_move_in_middle() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        // Cursor in middle of word
        assert_eq!(ann.on_word_move(2, text), Some("Hello".to_string()));
    }

    // =========================================================================
    // Line Movement Tests
    // =========================================================================

    #[test]
    fn line_move_simple() {
        let mut ann = TextAnnouncer::new();
        let text = "Line 1\nLine 2\nLine 3";

        assert_eq!(ann.on_line_move(0, text), Some("Line 1".to_string()));
        assert_eq!(ann.on_line_move(7, text), Some("Line 2".to_string()));
        assert_eq!(ann.on_line_move(14, text), Some("Line 3".to_string()));
    }

    #[test]
    fn line_move_blank_line() {
        let mut ann = TextAnnouncer::new();
        let text = "Line 1\n\nLine 3";

        // Empty line between 6 and 8
        assert_eq!(ann.on_line_move(7, text), Some("blank line".to_string()));
    }

    // =========================================================================
    // Selection Tests
    // =========================================================================

    #[test]
    fn selection_created() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        let msg = ann.on_selection_change(None, Some((0, 5)), text);
        assert_eq!(msg, Some("selected: Hello".to_string()));
    }

    #[test]
    fn selection_cleared() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        let msg = ann.on_selection_change(Some((0, 5)), None, text);
        assert_eq!(msg, Some("selection cleared".to_string()));
    }

    #[test]
    fn selection_extended() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        // Start same, extend end
        let msg = ann.on_selection_change(Some((0, 5)), Some((0, 11)), text);
        assert_eq!(msg, Some("extended to:  World".to_string()));
    }

    #[test]
    fn selection_contracted() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        // Contract from end
        let msg = ann.on_selection_change(Some((0, 11)), Some((0, 5)), text);
        assert_eq!(msg, Some("unselected:  World".to_string()));
    }

    #[test]
    fn selection_no_change() {
        let mut ann = TextAnnouncer::new();
        let text = "Hello World";

        assert_eq!(ann.on_selection_change(None, None, text), None);
        assert_eq!(
            ann.on_selection_change(Some((0, 5)), Some((0, 5)), text),
            None
        );
    }

    // =========================================================================
    // Text Insert/Delete Tests
    // =========================================================================

    #[test]
    fn text_insert_single_char() {
        let mut ann = TextAnnouncer::new();

        assert_eq!(ann.on_text_insert("a"), Some("a".to_string()));
        assert_eq!(ann.on_text_insert("東"), Some("東".to_string()));
    }

    #[test]
    fn text_insert_multiple() {
        let mut ann = TextAnnouncer::new();

        assert_eq!(
            ann.on_text_insert("Hello"),
            Some("inserted: Hello".to_string())
        );
    }

    #[test]
    fn text_insert_empty() {
        let mut ann = TextAnnouncer::new();

        assert_eq!(ann.on_text_insert(""), None);
    }

    #[test]
    fn text_delete() {
        let mut ann = TextAnnouncer::new();

        assert_eq!(ann.on_text_delete("a"), Some("deleted: a".to_string()));
        assert_eq!(
            ann.on_text_delete("Hello"),
            Some("deleted: Hello".to_string())
        );
    }

    // =========================================================================
    // State Management Tests
    // =========================================================================

    #[test]
    fn reset_clears_state() {
        let mut ann = TextAnnouncer::with_cursor(5);
        ann.set_selection(Some((0, 5)));

        ann.reset();

        assert!(ann.last_cursor.is_none());
        assert!(ann.last_selection.is_none());
    }

    // =========================================================================
    // Helper Function Tests
    // =========================================================================

    #[test]
    fn test_word_at_position() {
        let text = "Hello World Test";

        assert_eq!(word_at_position(text, 0), "Hello");
        assert_eq!(word_at_position(text, 2), "Hello");
        assert_eq!(word_at_position(text, 5), "Hello");
        assert_eq!(word_at_position(text, 6), "World");
        assert_eq!(word_at_position(text, 12), "Test");
    }

    #[test]
    fn test_line_at_position() {
        let text = "Line 1\nLine 2\nLine 3";

        assert_eq!(line_at_position(text, 0), "Line 1");
        assert_eq!(line_at_position(text, 3), "Line 1");
        assert_eq!(line_at_position(text, 7), "Line 2");
        assert_eq!(line_at_position(text, 14), "Line 3");
    }
}
