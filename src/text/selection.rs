//! Text selection and boundary detection.
//!
//! This module provides utilities for text selection operations including:
//! - Word boundary detection (for double-click selection)
//! - Line boundary detection (for triple-click selection)
//! - Paragraph boundary detection
//! - Grapheme cluster awareness (for proper cursor movement)
//!
//! # Example
//!
//! ```ignore
//! use lumina::text::{SelectionGranularity, expand_selection};
//!
//! let text = "Hello, World!";
//! // Double-click on "World" at index 7
//! let (start, end) = expand_selection(text, 7, SelectionGranularity::Word);
//! assert_eq!(&text[start..end], "World");
//! ```

use unicode_segmentation::UnicodeSegmentation;

/// Granularity for selection expansion.
///
/// Determines how far a selection should expand from a given position,
/// typically triggered by multi-click interactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectionGranularity {
    /// Select individual grapheme clusters (single characters).
    /// This is the default for single-click placement.
    #[default]
    Character,
    /// Select entire words (double-click behavior).
    Word,
    /// Select entire lines (triple-click behavior).
    Line,
    /// Select entire paragraphs (separated by newlines).
    Paragraph,
}

/// Expands a selection from a given index to the specified granularity.
///
/// # Arguments
/// * `text` - The source text
/// * `index` - The byte index to expand from
/// * `granularity` - How far to expand the selection
///
/// # Returns
/// A tuple `(start, end)` representing the byte indices of the expanded selection.
///
/// # Panics
/// Panics if `index` is not on a character boundary in `text`.
pub fn expand_selection(text: &str, index: usize, granularity: SelectionGranularity) -> (usize, usize) {
    match granularity {
        SelectionGranularity::Character => {
            // Find the grapheme containing this index
            let (start, end) = grapheme_at(text, index);
            (start, end)
        }
        SelectionGranularity::Word => {
            find_word_boundaries(text, index)
        }
        SelectionGranularity::Line => {
            find_line_boundaries(text, index)
        }
        SelectionGranularity::Paragraph => {
            find_paragraph_boundaries(text, index)
        }
    }
}

/// Finds the grapheme cluster containing the given byte index.
///
/// Returns the (start, end) byte indices of the grapheme.
pub fn grapheme_at(text: &str, index: usize) -> (usize, usize) {
    let mut current = 0;
    for grapheme in text.graphemes(true) {
        let grapheme_len = grapheme.len();
        if index >= current && index < current + grapheme_len {
            return (current, current + grapheme_len);
        }
        current += grapheme_len;
    }
    // Index at end of text
    (text.len(), text.len())
}

/// Finds the word boundaries around the given byte index.
///
/// Words are defined by Unicode word boundaries. Punctuation is typically
/// treated as its own "word".
pub fn find_word_boundaries(text: &str, index: usize) -> (usize, usize) {
    // Get word boundaries
    let mut word_start = 0;
    let mut word_end = text.len();

    // Find word containing index
    let mut current = 0;
    for word in text.split_word_bounds() {
        let word_len = word.len();
        let next = current + word_len;

        if index >= current && index < next {
            // Found the word containing the index
            word_start = current;
            word_end = next;

            // Skip leading/trailing whitespace - expand to actual word content
            let trimmed = word.trim();
            if trimmed.is_empty() {
                // Index is in whitespace, just return that whitespace
                return (word_start, word_end);
            }
            break;
        }
        current = next;
    }

    (word_start, word_end)
}

/// Finds the line boundaries around the given byte index.
///
/// A line is terminated by `\n`, `\r\n`, or end of text.
pub fn find_line_boundaries(text: &str, index: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let len = text.len();

    // Find line start (search backwards for newline)
    let mut start = index.min(len);
    while start > 0 {
        if bytes[start - 1] == b'\n' {
            break;
        }
        start -= 1;
    }

    // Find line end (search forwards for newline)
    let mut end = index.min(len);
    while end < len {
        if bytes[end] == b'\n' {
            break;
        }
        end += 1;
    }

    (start, end)
}

/// Finds the paragraph boundaries around the given byte index.
///
/// A paragraph is terminated by blank lines (multiple consecutive newlines)
/// or a single newline at end/start of text.
pub fn find_paragraph_boundaries(text: &str, index: usize) -> (usize, usize) {
    let bytes = text.as_bytes();
    let len = text.len();

    // Find paragraph start (search backwards for double newline)
    let mut start = index.min(len);
    while start > 0 {
        // Check for paragraph break (blank line)
        if start >= 2 && bytes[start - 1] == b'\n' && bytes[start - 2] == b'\n' {
            break;
        }
        // Check for start of text after newline
        if start == 1 && bytes[0] == b'\n' {
            break;
        }
        start -= 1;
    }

    // Find paragraph end (search forwards for double newline)
    let mut end = index.min(len);
    while end < len {
        // Check for paragraph break (blank line)
        if end + 1 < len && bytes[end] == b'\n' && bytes[end + 1] == b'\n' {
            break;
        }
        end += 1;
    }

    (start, end)
}

/// Moves a cursor forward by one grapheme cluster.
///
/// Returns the byte index after the next grapheme, or the same index if at end of text.
pub fn next_grapheme(text: &str, index: usize) -> usize {
    let mut current = 0;
    for grapheme in text.graphemes(true) {
        let next = current + grapheme.len();
        if current >= index {
            return next.min(text.len());
        }
        current = next;
    }
    text.len()
}

/// Moves a cursor backward by one grapheme cluster.
///
/// Returns the byte index of the start of the previous grapheme, or 0 if at start of text.
pub fn prev_grapheme(text: &str, index: usize) -> usize {
    // Collect all grapheme boundary positions
    let mut boundaries = vec![0usize];
    let mut current = 0;
    for grapheme in text.graphemes(true) {
        current += grapheme.len();
        boundaries.push(current);
    }

    // Find the largest boundary that is less than index
    for &boundary in boundaries.iter().rev() {
        if boundary < index {
            return boundary;
        }
    }
    0
}

/// Moves a cursor forward by one word.
///
/// If in a word, moves to the end of that word.
/// If in whitespace, skips whitespace and moves to the end of the next word.
pub fn next_word(text: &str, index: usize) -> usize {
    let bytes = text.as_bytes();
    let len = text.len();
    let mut current = index;

    // If in whitespace, skip to start of next word
    while current < len && bytes[current].is_ascii_whitespace() {
        current += 1;
    }

    // Skip to end of current/next word
    while current < len && !bytes[current].is_ascii_whitespace() {
        current += 1;
    }

    current
}

/// Moves a cursor backward by one word.
///
/// Skips any whitespace, then moves to the start of the previous word.
pub fn prev_word(text: &str, index: usize) -> usize {
    let bytes = text.as_bytes();
    let mut current = index;

    // Skip whitespace backwards
    while current > 0 && bytes[current - 1].is_ascii_whitespace() {
        current -= 1;
    }

    // Skip word backwards (non-whitespace)
    while current > 0 && !bytes[current - 1].is_ascii_whitespace() {
        current -= 1;
    }

    current
}

/// Returns the byte index at the start of the line containing `index`.
pub fn line_start(text: &str, index: usize) -> usize {
    find_line_boundaries(text, index).0
}

/// Returns the byte index at the end of the line containing `index`.
pub fn line_end(text: &str, index: usize) -> usize {
    find_line_boundaries(text, index).1
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // Grapheme Tests
    // =========================================================================

    #[test]
    fn grapheme_at_ascii() {
        let text = "Hello";
        assert_eq!(grapheme_at(text, 0), (0, 1)); // H
        assert_eq!(grapheme_at(text, 2), (2, 3)); // l
        assert_eq!(grapheme_at(text, 4), (4, 5)); // o
    }

    #[test]
    fn grapheme_at_emoji() {
        let text = "Hi👋!";
        assert_eq!(grapheme_at(text, 0), (0, 1)); // H
        assert_eq!(grapheme_at(text, 1), (1, 2)); // i
        assert_eq!(grapheme_at(text, 2), (2, 6)); // 👋 (4 bytes)
        assert_eq!(grapheme_at(text, 6), (6, 7)); // !
    }

    #[test]
    fn next_grapheme_basic() {
        let text = "abc";
        assert_eq!(next_grapheme(text, 0), 1);
        assert_eq!(next_grapheme(text, 1), 2);
        assert_eq!(next_grapheme(text, 2), 3);
        assert_eq!(next_grapheme(text, 3), 3);
    }

    #[test]
    fn prev_grapheme_basic() {
        let text = "abc";
        assert_eq!(prev_grapheme(text, 3), 2);
        assert_eq!(prev_grapheme(text, 2), 1);
        assert_eq!(prev_grapheme(text, 1), 0);
        assert_eq!(prev_grapheme(text, 0), 0);
    }

    // =========================================================================
    // Word Boundary Tests
    // =========================================================================

    #[test]
    fn word_boundaries_simple() {
        let text = "Hello World";
        let (start, end) = find_word_boundaries(text, 2); // "llo"
        assert_eq!(&text[start..end], "Hello");
    }

    #[test]
    fn word_boundaries_at_space() {
        let text = "Hello World";
        let (start, end) = find_word_boundaries(text, 5); // space
        assert_eq!(&text[start..end], " ");
    }

    #[test]
    fn word_boundaries_punctuation() {
        let text = "Hello, World!";
        let (start, end) = find_word_boundaries(text, 5); // comma
        assert_eq!(&text[start..end], ",");
    }

    #[test]
    fn next_word_basic() {
        let text = "one two three";
        assert_eq!(next_word(text, 0), 3); // end of "one"
        assert_eq!(next_word(text, 3), 7); // end of "two"
    }

    #[test]
    fn prev_word_basic() {
        let text = "one two three";
        assert_eq!(prev_word(text, 13), 8); // start of "three"
        assert_eq!(prev_word(text, 8), 4); // start of "two"
        assert_eq!(prev_word(text, 4), 0); // start of "one"
    }

    // =========================================================================
    // Line Boundary Tests
    // =========================================================================

    #[test]
    fn line_boundaries_single_line() {
        let text = "Hello World";
        assert_eq!(find_line_boundaries(text, 0), (0, 11));
        assert_eq!(find_line_boundaries(text, 5), (0, 11));
        assert_eq!(find_line_boundaries(text, 10), (0, 11));
    }

    #[test]
    fn line_boundaries_multi_line() {
        let text = "Line 1\nLine 2\nLine 3";
        assert_eq!(find_line_boundaries(text, 0), (0, 6));
        assert_eq!(find_line_boundaries(text, 7), (7, 13));
        assert_eq!(find_line_boundaries(text, 14), (14, 20));
    }

    #[test]
    fn line_start_end() {
        let text = "Line 1\nLine 2";
        assert_eq!(line_start(text, 8), 7);
        assert_eq!(line_end(text, 8), 13);
    }

    // =========================================================================
    // Paragraph Boundary Tests
    // =========================================================================

    #[test]
    fn paragraph_boundaries_single() {
        let text = "Just one paragraph.";
        assert_eq!(find_paragraph_boundaries(text, 5), (0, 19));
    }

    #[test]
    fn paragraph_boundaries_multi() {
        let text = "Para 1.\n\nPara 2.";
        assert_eq!(find_paragraph_boundaries(text, 2), (0, 7));
        assert_eq!(find_paragraph_boundaries(text, 10), (9, 16));
    }

    // =========================================================================
    // Selection Expansion Tests
    // =========================================================================

    #[test]
    fn expand_selection_character() {
        let text = "Hello";
        let (start, end) = expand_selection(text, 2, SelectionGranularity::Character);
        assert_eq!(&text[start..end], "l");
    }

    #[test]
    fn expand_selection_word() {
        let text = "Hello World";
        let (start, end) = expand_selection(text, 8, SelectionGranularity::Word);
        assert_eq!(&text[start..end], "World");
    }

    #[test]
    fn expand_selection_line() {
        let text = "Line 1\nLine 2";
        let (start, end) = expand_selection(text, 0, SelectionGranularity::Line);
        assert_eq!(&text[start..end], "Line 1");
    }

    #[test]
    fn expand_selection_paragraph() {
        let text = "Para 1.\n\nPara 2.";
        let (start, end) = expand_selection(text, 2, SelectionGranularity::Paragraph);
        assert_eq!(&text[start..end], "Para 1.");
    }
}
