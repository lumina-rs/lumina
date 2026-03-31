//! Text editing interaction state machine.
//!
//! Provides [`TextEditInteraction`], a framework-agnostic state machine that maps
//! pointer gestures (click, drag, shift-click, double-click, triple-click) to
//! text selection state. Any widget system built on lumina uses this instead of
//! reimplementing selection logic.
//!
//! Also provides [`word_boundary_at`] and [`line_boundary_at`] for Unicode-aware
//! boundary detection used by double-click (word select) and triple-click (line select).

/// Maps pointer gestures to text selection state.
///
/// Framework-agnostic — any widget system built on lumina uses this
/// instead of reimplementing click-to-place, drag-to-extend, shift-click,
/// and double-click word selection.
///
/// # Example
///
/// ```rust
/// use lumina::TextEditInteraction;
///
/// let mut interaction = TextEditInteraction::new();
///
/// // Click at byte offset 5
/// interaction.pointer_down(5, false);
/// assert_eq!(interaction.active(), 5);
/// assert!(!interaction.has_selection());
///
/// // Shift-click to extend selection to byte 10
/// interaction.pointer_down(10, true);
/// assert_eq!(interaction.anchor(), 5);
/// assert_eq!(interaction.active(), 10);
/// assert!(interaction.has_selection());
/// ```
#[derive(Debug, Clone, Default)]
pub struct TextEditInteraction {
    /// Whether a drag selection is in progress (pointer captured).
    dragging: bool,
    /// Selection anchor byte offset.
    anchor: usize,
    /// Selection active (cursor) byte offset.
    active: usize,
}

impl TextEditInteraction {
    /// Creates a new interaction state with cursor at position 0.
    pub fn new() -> Self {
        Self::default()
    }

    /// Pointer down at a resolved byte offset.
    ///
    /// - Plain click: collapses selection (anchor = active = offset).
    /// - Shift-click: extends selection (moves active to offset, anchor unchanged).
    ///
    /// Returns `true` if the caller should capture the pointer.
    pub fn pointer_down(&mut self, byte_offset: usize, shift: bool) -> bool {
        self.dragging = true;
        if shift {
            self.active = byte_offset;
        } else {
            self.anchor = byte_offset;
            self.active = byte_offset;
        }
        true
    }

    /// Pointer moved while dragging. Updates the active end of the selection.
    pub fn pointer_move(&mut self, byte_offset: usize) {
        if self.dragging {
            self.active = byte_offset;
        }
    }

    /// Pointer released. Ends the drag but preserves the selection.
    pub fn pointer_up(&mut self) {
        self.dragging = false;
    }

    /// Double-click: select the word containing `byte_offset`.
    pub fn double_click(&mut self, text: &str, byte_offset: usize) {
        let (start, end) = word_boundary_at(text, byte_offset);
        self.anchor = start;
        self.active = end;
        self.dragging = true;
    }

    /// Triple-click: select the entire line containing `byte_offset`.
    pub fn triple_click(&mut self, text: &str, byte_offset: usize) {
        let (start, end) = line_boundary_at(text, byte_offset);
        self.anchor = start;
        self.active = end;
        self.dragging = true;
    }

    /// Set cursor to a specific position (e.g., from arrow key navigation).
    pub fn set_cursor(&mut self, byte_offset: usize) {
        self.anchor = byte_offset;
        self.active = byte_offset;
        self.dragging = false;
    }

    /// Set selection range explicitly (e.g., Ctrl+A select-all).
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        self.anchor = anchor;
        self.active = active;
        self.dragging = false;
    }

    /// Returns the anchor byte offset.
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// Returns the active (cursor) byte offset.
    pub fn active(&self) -> usize {
        self.active
    }

    /// Returns whether a drag is in progress.
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// Returns whether there is a non-empty selection.
    pub fn has_selection(&self) -> bool {
        self.anchor != self.active
    }

    /// Ordered selection range: `(start, end)` where `start <= end`.
    pub fn selection_range(&self) -> (usize, usize) {
        let lo = self.anchor.min(self.active);
        let hi = self.anchor.max(self.active);
        (lo, hi)
    }
}

/// Find the word boundaries around `byte_offset`.
///
/// A "word" is a contiguous run of alphanumeric/underscore characters,
/// or a contiguous run of non-whitespace punctuation. Whitespace is
/// its own boundary class.
///
/// Returns `(start, end)` byte offsets. Both are clamped to valid
/// char boundaries in `text`.
pub fn word_boundary_at(text: &str, byte_offset: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }

    // Clamp to valid position
    let offset = byte_offset.min(text.len());

    // Find the char at this position (or the last char if at end)
    let char_at = if offset == text.len() {
        // At end of string — select the last word
        text.chars().next_back()
    } else {
        text[offset..].chars().next()
    };

    let class = match char_at {
        Some(c) => char_class(c),
        None => return (0, 0),
    };

    // Scan backward to find word start
    let start = {
        let mut pos = offset;
        for (idx, ch) in text[..offset].char_indices().rev() {
            if char_class(ch) != class {
                pos = idx + ch.len_utf8();
                break;
            }
            pos = idx;
        }
        pos
    };

    // Scan forward to find word end
    let end = {
        let search_start = if offset == text.len() {
            // At end — start from the start position we found
            start
        } else {
            offset
        };
        let mut pos = text.len();
        for (idx, ch) in text[search_start..].char_indices() {
            if char_class(ch) != class {
                pos = search_start + idx;
                break;
            }
        }
        pos
    };

    (start, end)
}

/// Find the line boundaries around `byte_offset`.
///
/// Returns `(start, end)` where `start` is the byte after the
/// preceding newline (or 0) and `end` is the byte of the next
/// newline (or `text.len()`).
pub fn line_boundary_at(text: &str, byte_offset: usize) -> (usize, usize) {
    if text.is_empty() {
        return (0, 0);
    }

    let offset = byte_offset.min(text.len());

    // Find line start: byte after the preceding newline, or 0
    let start = text[..offset]
        .rfind('\n')
        .map(|i| i + 1)
        .unwrap_or(0);

    // Find line end: byte of the next newline, or text.len()
    let end = text[offset..]
        .find('\n')
        .map(|i| offset + i)
        .unwrap_or(text.len());

    (start, end)
}

/// Character classification for word boundary detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    /// Alphanumeric characters and underscore.
    Word,
    /// Whitespace characters.
    Whitespace,
    /// Everything else (punctuation, symbols).
    Punctuation,
}

fn char_class(c: char) -> CharClass {
    if c.is_alphanumeric() || c == '_' {
        CharClass::Word
    } else if c.is_whitespace() {
        CharClass::Whitespace
    } else {
        CharClass::Punctuation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // TextEditInteraction tests
    // =========================================================================

    #[test]
    fn new_starts_at_zero() {
        let i = TextEditInteraction::new();
        assert_eq!(i.anchor(), 0);
        assert_eq!(i.active(), 0);
        assert!(!i.has_selection());
        assert!(!i.is_dragging());
    }

    #[test]
    fn pointer_down_sets_cursor() {
        let mut i = TextEditInteraction::new();
        let capture = i.pointer_down(5, false);
        assert!(capture);
        assert_eq!(i.anchor(), 5);
        assert_eq!(i.active(), 5);
        assert!(i.is_dragging());
        assert!(!i.has_selection());
    }

    #[test]
    fn pointer_down_shift_extends_selection() {
        let mut i = TextEditInteraction::new();
        i.pointer_down(5, false);
        i.pointer_down(10, true);
        assert_eq!(i.anchor(), 5);
        assert_eq!(i.active(), 10);
        assert!(i.has_selection());
        assert_eq!(i.selection_range(), (5, 10));
    }

    #[test]
    fn pointer_down_shift_backwards() {
        let mut i = TextEditInteraction::new();
        i.pointer_down(10, false);
        i.pointer_down(3, true);
        assert_eq!(i.anchor(), 10);
        assert_eq!(i.active(), 3);
        assert_eq!(i.selection_range(), (3, 10));
    }

    #[test]
    fn pointer_move_during_drag() {
        let mut i = TextEditInteraction::new();
        i.pointer_down(5, false);
        i.pointer_move(8);
        assert_eq!(i.anchor(), 5);
        assert_eq!(i.active(), 8);
        assert!(i.has_selection());
    }

    #[test]
    fn pointer_move_without_drag_is_noop() {
        let mut i = TextEditInteraction::new();
        i.set_cursor(5);
        i.pointer_move(10);
        assert_eq!(i.active(), 5);
    }

    #[test]
    fn pointer_up_ends_drag() {
        let mut i = TextEditInteraction::new();
        i.pointer_down(5, false);
        i.pointer_move(10);
        i.pointer_up();
        assert!(!i.is_dragging());
        assert!(i.has_selection());
        assert_eq!(i.selection_range(), (5, 10));
    }

    #[test]
    fn set_cursor_collapses_selection() {
        let mut i = TextEditInteraction::new();
        i.set_selection(0, 10);
        assert!(i.has_selection());
        i.set_cursor(5);
        assert!(!i.has_selection());
        assert_eq!(i.anchor(), 5);
        assert_eq!(i.active(), 5);
    }

    #[test]
    fn set_selection() {
        let mut i = TextEditInteraction::new();
        i.set_selection(3, 7);
        assert_eq!(i.anchor(), 3);
        assert_eq!(i.active(), 7);
        assert_eq!(i.selection_range(), (3, 7));
    }

    #[test]
    fn double_click_selects_word() {
        let mut i = TextEditInteraction::new();
        i.double_click("hello world", 2);
        assert_eq!(i.anchor(), 0);
        assert_eq!(i.active(), 5);
        assert!(i.is_dragging());
    }

    #[test]
    fn double_click_on_space() {
        let mut i = TextEditInteraction::new();
        i.double_click("hello world", 5);
        assert_eq!(i.anchor(), 5);
        assert_eq!(i.active(), 6);
    }

    #[test]
    fn triple_click_selects_line() {
        let mut i = TextEditInteraction::new();
        i.triple_click("line one\nline two\nline three", 10);
        assert_eq!(i.anchor(), 9);
        assert_eq!(i.active(), 17);
        assert!(i.is_dragging());
    }

    #[test]
    fn triple_click_first_line() {
        let mut i = TextEditInteraction::new();
        i.triple_click("first\nsecond", 2);
        assert_eq!(i.anchor(), 0);
        assert_eq!(i.active(), 5);
    }

    #[test]
    fn triple_click_last_line() {
        let mut i = TextEditInteraction::new();
        i.triple_click("first\nsecond", 8);
        assert_eq!(i.anchor(), 6);
        assert_eq!(i.active(), 12);
    }

    // =========================================================================
    // word_boundary_at tests
    // =========================================================================

    #[test]
    fn word_boundary_simple() {
        assert_eq!(word_boundary_at("hello world", 0), (0, 5));
        assert_eq!(word_boundary_at("hello world", 2), (0, 5));
        assert_eq!(word_boundary_at("hello world", 5), (5, 6));
        assert_eq!(word_boundary_at("hello world", 6), (6, 11));
    }

    #[test]
    fn word_boundary_punctuation() {
        assert_eq!(word_boundary_at("foo::bar", 3), (3, 5));
        assert_eq!(word_boundary_at("foo::bar", 4), (3, 5));
        assert_eq!(word_boundary_at("foo::bar", 5), (5, 8));
    }

    #[test]
    fn word_boundary_underscore() {
        assert_eq!(word_boundary_at("snake_case", 5), (0, 10));
        assert_eq!(word_boundary_at("_leading", 0), (0, 8));
    }

    #[test]
    fn word_boundary_empty() {
        assert_eq!(word_boundary_at("", 0), (0, 0));
    }

    #[test]
    fn word_boundary_end_of_string() {
        assert_eq!(word_boundary_at("hello", 5), (0, 5));
        assert_eq!(word_boundary_at("hello world", 11), (6, 11));
    }

    #[test]
    fn word_boundary_unicode() {
        let text = "hello 世界 test";
        let (start, end) = word_boundary_at(text, 6);
        assert_eq!(&text[start..end], "世界");
    }

    #[test]
    fn word_boundary_mixed_punctuation() {
        assert_eq!(word_boundary_at("a + b", 2), (2, 3));
    }

    // =========================================================================
    // line_boundary_at tests
    // =========================================================================

    #[test]
    fn line_boundary_single_line() {
        assert_eq!(line_boundary_at("hello world", 5), (0, 11));
    }

    #[test]
    fn line_boundary_multiline() {
        let text = "line one\nline two\nline three";
        assert_eq!(line_boundary_at(text, 0), (0, 8));
        assert_eq!(line_boundary_at(text, 5), (0, 8));
        assert_eq!(line_boundary_at(text, 9), (9, 17));
        assert_eq!(line_boundary_at(text, 18), (18, 28));
    }

    #[test]
    fn line_boundary_empty() {
        assert_eq!(line_boundary_at("", 0), (0, 0));
    }

    #[test]
    fn line_boundary_trailing_newline() {
        let text = "hello\n";
        assert_eq!(line_boundary_at(text, 0), (0, 5));
        assert_eq!(line_boundary_at(text, 6), (6, 6));
    }

    #[test]
    fn line_boundary_at_newline() {
        let text = "a\nb";
        assert_eq!(line_boundary_at(text, 1), (0, 1));
    }

    #[test]
    fn line_boundary_end_of_string() {
        assert_eq!(line_boundary_at("hello", 5), (0, 5));
    }
}
