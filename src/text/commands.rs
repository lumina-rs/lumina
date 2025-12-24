//! Edit commands for undoable text operations.
//!
//! This module provides a command pattern implementation for text editing,
//! enabling undo/redo support with proper command merging for natural typing behavior.
//!
//! # Design
//!
//! Each edit operation (insert, delete, replace) is represented as a command that:
//! - Can be applied to a text buffer
//! - Returns an inverse command for undo
//! - Can optionally merge with similar consecutive commands
//!
//! # Command Merging
//!
//! Consecutive character insertions are merged into a single undo step:
//! - Typing "hello" creates one InsertText command, not five
//! - Space/newline/punctuation breaks the merge
//! - Backspace deletions also merge when consecutive
//!
//! # Example
//!
//! ```rust
//! use lumina::text::{InsertText, DeleteText, EditCommand};
//!
//! let mut text = String::from("Hello");
//! let mut cursor = 5;
//!
//! // Insert " World"
//! let cmd = InsertText::new(5, " World");
//! let inverse = cmd.apply(&mut text, &mut cursor);
//!
//! assert_eq!(text, "Hello World");
//! assert_eq!(cursor, 11);
//!
//! // Undo (inverse is a DeleteText)
//! let _ = inverse.apply(&mut text, &mut cursor);
//! assert_eq!(text, "Hello");
//! ```

use std::any::Any;
use std::fmt::Debug;

/// A reversible edit command for text operations.
///
/// Each command can be applied to a text buffer and returns an inverse
/// command that undoes the operation.
pub trait EditCommand: Debug + Send + Sync {
    /// Apply this command to the text buffer.
    ///
    /// Updates the text and cursor position, returning a command that
    /// reverses this operation (for undo).
    fn apply(&self, text: &mut String, cursor: &mut usize) -> Box<dyn EditCommand>;

    /// Create the inverse of this command without applying it.
    ///
    /// Used by UndoManager to compute the undo command after merging.
    fn to_inverse(&self) -> Box<dyn EditCommand>;

    /// Check if this command can merge with another command.
    ///
    /// Commands merge to create natural undo grouping (e.g., consecutive
    /// character typing becomes one undo step).
    fn can_merge(&self, other: &dyn EditCommand) -> bool;

    /// Merge another command into this one.
    ///
    /// Called when `can_merge` returns true. The other command's effect
    /// should be incorporated into this command.
    fn merge(&mut self, other: Box<dyn EditCommand>);

    /// Downcast to a concrete type for merging.
    fn as_any(&self) -> &dyn Any;

    /// Downcast to a mutable concrete type for merging.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Insert text at a position.
///
/// This command inserts a string at the specified byte offset and moves
/// the cursor to the end of the inserted text.
///
/// # Merging
///
/// Consecutive InsertText commands merge if:
/// - They are adjacent (new position == old position + old text length)
/// - The new text doesn't start with whitespace or punctuation
///
/// This creates natural undo grouping where typing "hello" is one undo step.
#[derive(Debug, Clone)]
pub struct InsertText {
    /// Byte offset where text was inserted.
    pub position: usize,
    /// The text that was inserted.
    pub text: String,
}

impl InsertText {
    /// Create a new insert command.
    pub fn new(position: usize, text: impl Into<String>) -> Self {
        Self {
            position,
            text: text.into(),
        }
    }

    /// Check if a character is a merge-breaking character.
    fn is_merge_breaker(ch: char) -> bool {
        ch.is_whitespace() || ch.is_ascii_punctuation()
    }
}

impl EditCommand for InsertText {
    fn apply(&self, text: &mut String, cursor: &mut usize) -> Box<dyn EditCommand> {
        text.insert_str(self.position, &self.text);
        *cursor = self.position + self.text.len();

        // Inverse: delete what we inserted
        self.to_inverse()
    }

    fn to_inverse(&self) -> Box<dyn EditCommand> {
        Box::new(DeleteText {
            start: self.position,
            end: self.position + self.text.len(),
            deleted: self.text.clone(),
        })
    }

    fn can_merge(&self, other: &dyn EditCommand) -> bool {
        let Some(other) = other.as_any().downcast_ref::<InsertText>() else {
            return false;
        };

        // Must be adjacent (typing at the end of previous insert)
        if other.position != self.position + self.text.len() {
            return false;
        }

        // Don't merge if new text starts with whitespace/punctuation
        if let Some(ch) = other.text.chars().next() {
            if Self::is_merge_breaker(ch) {
                return false;
            }
        }

        true
    }

    fn merge(&mut self, other: Box<dyn EditCommand>) {
        if let Some(other) = other.as_any().downcast_ref::<InsertText>() {
            self.text.push_str(&other.text);
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Delete a range of text.
///
/// This command removes text between `start` and `end` byte offsets and
/// moves the cursor to the start of the deleted range.
///
/// # Merging
///
/// Consecutive DeleteText commands merge if:
/// - Backspace: new end == old start (deleting backwards)
/// - Delete key: new start == old start (deleting forwards at same position)
#[derive(Debug, Clone)]
pub struct DeleteText {
    /// Start byte offset (inclusive).
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
    /// The deleted text (stored for undo).
    pub deleted: String,
}

impl DeleteText {
    /// Create a new delete command.
    ///
    /// The `deleted` string must match `text[start..end]` for proper undo.
    pub fn new(start: usize, end: usize, deleted: impl Into<String>) -> Self {
        Self {
            start,
            end,
            deleted: deleted.into(),
        }
    }
}

impl EditCommand for DeleteText {
    fn apply(&self, text: &mut String, cursor: &mut usize) -> Box<dyn EditCommand> {
        text.replace_range(self.start..self.end, "");
        *cursor = self.start;

        // Inverse: insert what we deleted
        self.to_inverse()
    }

    fn to_inverse(&self) -> Box<dyn EditCommand> {
        Box::new(InsertText {
            position: self.start,
            text: self.deleted.clone(),
        })
    }

    fn can_merge(&self, other: &dyn EditCommand) -> bool {
        let Some(other) = other.as_any().downcast_ref::<DeleteText>() else {
            return false;
        };

        // Backspace merging: new deletion ends where old one started
        // e.g., delete [4,5) then delete [3,4) -> delete [3,5)
        if other.end == self.start {
            return true;
        }

        // Delete key merging: new deletion starts where old one starts
        // e.g., delete [3,4) then delete [3,4) -> delete [3,5)
        if other.start == self.start {
            return true;
        }

        false
    }

    fn merge(&mut self, other: Box<dyn EditCommand>) {
        if let Some(other) = other.as_any().downcast_ref::<DeleteText>() {
            if other.end == self.start {
                // Backspace: prepend the newly deleted text
                self.deleted = format!("{}{}", other.deleted, self.deleted);
                self.start = other.start;
            } else if other.start == self.start {
                // Delete key: append the newly deleted text
                self.deleted.push_str(&other.deleted);
                self.end = self.start + self.deleted.len();
            }
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// Replace a selection with new text.
///
/// This command replaces text in a range with new text, handling both
/// the deletion of the old text and insertion of the new text atomically.
///
/// # Use Case
///
/// Used when pasting over a selection or typing while text is selected.
/// Unlike separate delete + insert, this preserves the old text for
/// proper undo behavior.
#[derive(Debug, Clone)]
pub struct ReplaceSelection {
    /// Start byte offset of the replaced range.
    pub start: usize,
    /// End byte offset of the replaced range.
    pub end: usize,
    /// The text that was replaced (stored for undo).
    pub old_text: String,
    /// The new text that was inserted.
    pub new_text: String,
}

impl ReplaceSelection {
    /// Create a new replace command.
    pub fn new(
        start: usize,
        end: usize,
        old_text: impl Into<String>,
        new_text: impl Into<String>,
    ) -> Self {
        Self {
            start,
            end,
            old_text: old_text.into(),
            new_text: new_text.into(),
        }
    }
}

impl EditCommand for ReplaceSelection {
    fn apply(&self, text: &mut String, cursor: &mut usize) -> Box<dyn EditCommand> {
        text.replace_range(self.start..self.end, &self.new_text);
        *cursor = self.start + self.new_text.len();

        // Inverse: replace with the old text
        self.to_inverse()
    }

    fn to_inverse(&self) -> Box<dyn EditCommand> {
        Box::new(ReplaceSelection {
            start: self.start,
            end: self.start + self.new_text.len(),
            old_text: self.new_text.clone(),
            new_text: self.old_text.clone(),
        })
    }

    fn can_merge(&self, _other: &dyn EditCommand) -> bool {
        // Replace commands don't merge - each selection replacement is atomic
        false
    }

    fn merge(&mut self, _other: Box<dyn EditCommand>) {
        // No-op since we don't merge
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // =========================================================================
    // InsertText Tests
    // =========================================================================

    #[test]
    fn insert_text_apply() {
        let mut text = String::from("Hello");
        let mut cursor = 0;

        let cmd = InsertText::new(5, " World");
        let inverse = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello World");
        assert_eq!(cursor, 11);

        // Undo
        let _ = inverse.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello");
        assert_eq!(cursor, 5);
    }

    #[test]
    fn insert_text_at_start() {
        let mut text = String::from("World");
        let mut cursor = 5;

        let cmd = InsertText::new(0, "Hello ");
        let _ = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello World");
        assert_eq!(cursor, 6);
    }

    #[test]
    fn insert_text_merge_consecutive() {
        let cmd1 = InsertText::new(0, "H");
        let cmd2 = InsertText::new(1, "e");
        let cmd3 = InsertText::new(2, "l");

        assert!(cmd1.can_merge(&cmd2));
        assert!(cmd2.can_merge(&cmd3));
    }

    #[test]
    fn insert_text_no_merge_space() {
        let cmd1 = InsertText::new(0, "Hello");
        let cmd2 = InsertText::new(5, " ");

        assert!(!cmd1.can_merge(&cmd2)); // Space breaks merge
    }

    #[test]
    fn insert_text_no_merge_non_adjacent() {
        let cmd1 = InsertText::new(0, "Hello");
        let cmd2 = InsertText::new(10, "World"); // Gap between insertions

        assert!(!cmd1.can_merge(&cmd2));
    }

    #[test]
    fn insert_text_merge_execution() {
        let mut cmd1 = InsertText::new(0, "He");
        let cmd2 = Box::new(InsertText::new(2, "llo"));

        assert!(cmd1.can_merge(cmd2.as_ref()));
        cmd1.merge(cmd2);

        assert_eq!(cmd1.text, "Hello");
        assert_eq!(cmd1.position, 0);
    }

    // =========================================================================
    // DeleteText Tests
    // =========================================================================

    #[test]
    fn delete_text_apply() {
        let mut text = String::from("Hello World");
        let mut cursor = 11;

        let cmd = DeleteText::new(5, 11, " World");
        let inverse = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello");
        assert_eq!(cursor, 5);

        // Undo
        let _ = inverse.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");
        assert_eq!(cursor, 11);
    }

    #[test]
    fn delete_text_merge_backspace() {
        let cmd1 = DeleteText::new(4, 5, "o"); // Delete 'o' at position 4
        let cmd2 = DeleteText::new(3, 4, "l"); // Then backspace deletes 'l' at 3

        assert!(cmd1.can_merge(&cmd2)); // Backspace: cmd2.end == cmd1.start
    }

    #[test]
    fn delete_text_merge_delete_key() {
        let cmd1 = DeleteText::new(3, 4, "l"); // Delete 'l' at position 3
        let cmd2 = DeleteText::new(3, 4, "o"); // Delete key at same position deletes 'o'

        assert!(cmd1.can_merge(&cmd2)); // Delete key: same start
    }

    #[test]
    fn delete_text_merge_backspace_execution() {
        let mut cmd1 = DeleteText::new(4, 5, "o");
        let cmd2 = Box::new(DeleteText::new(3, 4, "l"));

        cmd1.merge(cmd2);

        assert_eq!(cmd1.start, 3);
        assert_eq!(cmd1.deleted, "lo");
    }

    #[test]
    fn delete_text_merge_delete_key_execution() {
        let mut cmd1 = DeleteText::new(3, 4, "l");
        let cmd2 = Box::new(DeleteText::new(3, 4, "o"));

        cmd1.merge(cmd2);

        assert_eq!(cmd1.start, 3);
        assert_eq!(cmd1.deleted, "lo");
    }

    // =========================================================================
    // ReplaceSelection Tests
    // =========================================================================

    #[test]
    fn replace_selection_apply() {
        let mut text = String::from("Hello World");
        let mut cursor = 0;

        let cmd = ReplaceSelection::new(6, 11, "World", "Universe");
        let inverse = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello Universe");
        assert_eq!(cursor, 14);

        // Undo
        let _ = inverse.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");
        assert_eq!(cursor, 11);
    }

    #[test]
    fn replace_selection_empty_to_text() {
        let mut text = String::from("Hello");
        let mut cursor = 5;

        // No selection, just insert
        let cmd = ReplaceSelection::new(5, 5, "", " World");
        let _ = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello World");
    }

    #[test]
    fn replace_selection_text_to_empty() {
        let mut text = String::from("Hello World");
        let mut cursor = 0;

        // Delete selection
        let cmd = ReplaceSelection::new(5, 11, " World", "");
        let _ = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello");
    }

    #[test]
    fn replace_selection_no_merge() {
        let cmd1 = ReplaceSelection::new(0, 5, "Hello", "Hi");
        let cmd2 = ReplaceSelection::new(0, 2, "Hi", "Hey");

        assert!(!cmd1.can_merge(&cmd2)); // Replace commands don't merge
    }

    // =========================================================================
    // Undo Chain Tests
    // =========================================================================

    #[test]
    fn undo_chain_insert_delete() {
        let mut text = String::from("Hello");
        let mut cursor = 5;

        // Insert
        let cmd1 = InsertText::new(5, " World");
        let undo1 = cmd1.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");

        // Delete part
        let cmd2 = DeleteText::new(5, 11, " World");
        let undo2 = cmd2.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello");

        // Undo delete
        let _ = undo2.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");

        // Undo insert
        let _ = undo1.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello");
    }
}
