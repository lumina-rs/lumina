//! Edit commands for undoable text operations.
//!
//! This module provides a closed, statically-typed command enum for text editing,
//! enabling undo/redo support with command merging for natural typing behavior.
//!
//! # Design
//!
//! Each edit operation (insert, delete, replace) is a variant of [`EditCommand`] that:
//! - Can be applied to a text buffer
//! - Returns an inverse [`EditCommand`] for undo
//! - Can optionally merge with similar consecutive commands
//!
//! # Command Merging
//!
//! Consecutive character insertions are merged into a single undo step:
//! - Typing "hello" creates one `InsertText` command, not five
//! - Space/newline/punctuation breaks the merge
//! - Backspace deletions also merge when consecutive
//!
//! # Example
//!
//! ```rust
//! use lumina::text::{EditCommand, InsertText};
//!
//! let mut text = String::from("Hello");
//! let mut cursor = 5;
//!
//! // Insert " World"
//! let cmd = EditCommand::from(InsertText::new(5, " World"));
//! let inverse = cmd.apply(&mut text, &mut cursor);
//!
//! assert_eq!(text, "Hello World");
//! assert_eq!(cursor, 11);
//!
//! // Undo (inverse is a DeleteText)
//! let _ = inverse.apply(&mut text, &mut cursor);
//! assert_eq!(text, "Hello");
//! ```

/// A reversible edit command for text operations.
///
/// Each command can be applied to a text buffer and returns an inverse
/// command that undoes the operation.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EditCommand {
    /// Insert text at a byte offset.
    Insert(InsertText),
    /// Delete a byte range of text.
    Delete(DeleteText),
    /// Atomically replace a byte range with new text.
    Replace(ReplaceSelection),
}

impl EditCommand {
    /// Apply this command to the text buffer.
    ///
    /// Updates the text and cursor position, returning a command that
    /// reverses this operation (for undo).
    pub fn apply(&self, text: &mut String, cursor: &mut usize) -> EditCommand {
        match self {
            Self::Insert(cmd) => cmd.apply(text, cursor),
            Self::Delete(cmd) => cmd.apply(text, cursor),
            Self::Replace(cmd) => cmd.apply(text, cursor),
        }
    }

    /// Create the inverse of this command without applying it.
    ///
    /// Used by `UndoManager` to compute the undo command after merging.
    pub fn to_inverse(&self) -> EditCommand {
        match self {
            Self::Insert(cmd) => cmd.to_inverse(),
            Self::Delete(cmd) => cmd.to_inverse(),
            Self::Replace(cmd) => cmd.to_inverse(),
        }
    }

    /// Check if this command can merge with another command.
    ///
    /// Commands merge to create natural undo grouping (e.g., consecutive
    /// character typing becomes one undo step).
    pub fn can_merge(&self, other: &EditCommand) -> bool {
        match (self, other) {
            (Self::Insert(a), Self::Insert(b)) => a.can_merge(b),
            (Self::Delete(a), Self::Delete(b)) => a.can_merge(b),
            (Self::Replace(_), _) | (Self::Insert(_), _) | (Self::Delete(_), _) => false,
        }
    }

    /// Merge another command into this one.
    ///
    /// Called when `can_merge` returns true. The other command's effect
    /// is incorporated into this command.
    pub fn merge(&mut self, other: EditCommand) {
        match (self, other) {
            (Self::Insert(a), Self::Insert(b)) => a.merge(b),
            (Self::Delete(a), Self::Delete(b)) => a.merge(b),
            (Self::Replace(_), _) | (Self::Insert(_), _) | (Self::Delete(_), _) => {}
        }
    }
}

impl From<InsertText> for EditCommand {
    fn from(cmd: InsertText) -> Self {
        Self::Insert(cmd)
    }
}

impl From<DeleteText> for EditCommand {
    fn from(cmd: DeleteText) -> Self {
        Self::Delete(cmd)
    }
}

impl From<ReplaceSelection> for EditCommand {
    fn from(cmd: ReplaceSelection) -> Self {
        Self::Replace(cmd)
    }
}

/// Insert text at a position.
///
/// This command inserts a string at the specified byte offset and moves
/// the cursor to the end of the inserted text.
///
/// # Merging
///
/// Consecutive `InsertText` commands merge if:
/// - They are adjacent (new position == old position + old text length)
/// - The new text doesn't start with whitespace or punctuation
///
/// This creates natural undo grouping where typing "hello" is one undo step.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Apply this insertion to `text` and update `cursor`, returning the inverse command.
    pub fn apply(&self, text: &mut String, cursor: &mut usize) -> EditCommand {
        text.insert_str(self.position, &self.text);
        *cursor = self.position + self.text.len();
        self.to_inverse()
    }

    /// Create the inverse delete command without applying it.
    pub fn to_inverse(&self) -> EditCommand {
        EditCommand::Delete(DeleteText {
            start: self.position,
            end: self.position + self.text.len(),
            deleted: self.text.clone(),
        })
    }

    /// Check whether `other` can merge into this insertion.
    pub fn can_merge(&self, other: &InsertText) -> bool {
        if other.position != self.position + self.text.len() {
            return false;
        }
        if let Some(ch) = other.text.chars().next()
            && Self::is_merge_breaker(ch)
        {
            return false;
        }
        true
    }

    /// Merge an adjacent insertion into this command.
    pub fn merge(&mut self, other: InsertText) {
        self.text.push_str(&other.text);
    }
}

/// Delete a range of text.
///
/// This command removes text between `start` and `end` byte offsets and
/// moves the cursor to the start of the deleted range.
///
/// # Merging
///
/// Consecutive `DeleteText` commands merge if:
/// - Backspace: new end == old start (deleting backwards)
/// - Delete key: new start == old start (deleting forwards at same position)
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Apply this deletion to `text` and update `cursor`, returning the inverse command.
    pub fn apply(&self, text: &mut String, cursor: &mut usize) -> EditCommand {
        text.replace_range(self.start..self.end, "");
        *cursor = self.start;
        self.to_inverse()
    }

    /// Create the inverse insert command without applying it.
    pub fn to_inverse(&self) -> EditCommand {
        EditCommand::Insert(InsertText {
            position: self.start,
            text: self.deleted.clone(),
        })
    }

    /// Check whether `other` can merge into this deletion.
    pub fn can_merge(&self, other: &DeleteText) -> bool {
        // Backspace (deleting backwards) or Delete key (deleting forwards at same offset).
        other.end == self.start || other.start == self.start
    }

    /// Merge an adjacent deletion into this command.
    pub fn merge(&mut self, other: DeleteText) {
        if other.end == self.start {
            self.deleted = format!("{}{}", other.deleted, self.deleted);
            self.start = other.start;
        } else if other.start == self.start {
            self.deleted.push_str(&other.deleted);
            self.end = self.start + self.deleted.len();
        }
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
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Apply this replacement to `text` and update `cursor`, returning the inverse command.
    pub fn apply(&self, text: &mut String, cursor: &mut usize) -> EditCommand {
        text.replace_range(self.start..self.end, &self.new_text);
        *cursor = self.start + self.new_text.len();
        self.to_inverse()
    }

    /// Create the inverse replace command without applying it.
    pub fn to_inverse(&self) -> EditCommand {
        EditCommand::Replace(ReplaceSelection {
            start: self.start,
            end: self.start + self.new_text.len(),
            old_text: self.new_text.clone(),
            new_text: self.old_text.clone(),
        })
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
        let cmd1 = EditCommand::from(InsertText::new(0, "H"));
        let cmd2 = EditCommand::from(InsertText::new(1, "e"));
        let cmd3 = EditCommand::from(InsertText::new(2, "l"));

        assert!(cmd1.can_merge(&cmd2));
        assert!(cmd2.can_merge(&cmd3));
    }

    #[test]
    fn insert_text_no_merge_space() {
        let cmd1 = InsertText::new(0, "Hello");
        let cmd2 = InsertText::new(5, " ");

        assert!(!cmd1.can_merge(&cmd2));
    }

    #[test]
    fn insert_text_no_merge_non_adjacent() {
        let cmd1 = InsertText::new(0, "Hello");
        let cmd2 = InsertText::new(10, "World");

        assert!(!cmd1.can_merge(&cmd2));
    }

    #[test]
    fn insert_text_merge_execution() {
        let mut cmd1 = EditCommand::from(InsertText::new(0, "He"));
        let cmd2 = EditCommand::from(InsertText::new(2, "llo"));

        assert!(cmd1.can_merge(&cmd2));
        cmd1.merge(cmd2);

        assert_eq!(cmd1, EditCommand::Insert(InsertText::new(0, "Hello")));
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
        let cmd1 = DeleteText::new(4, 5, "o");
        let cmd2 = DeleteText::new(3, 4, "l");

        assert!(cmd1.can_merge(&cmd2));
    }

    #[test]
    fn delete_text_merge_delete_key() {
        let cmd1 = DeleteText::new(3, 4, "l");
        let cmd2 = DeleteText::new(3, 4, "o");

        assert!(cmd1.can_merge(&cmd2));
    }

    #[test]
    fn delete_text_merge_backspace_execution() {
        let mut cmd1 = DeleteText::new(4, 5, "o");
        let cmd2 = DeleteText::new(3, 4, "l");

        cmd1.merge(cmd2);

        assert_eq!(cmd1.start, 3);
        assert_eq!(cmd1.deleted, "lo");
    }

    #[test]
    fn delete_text_merge_delete_key_execution() {
        let mut cmd1 = DeleteText::new(3, 4, "l");
        let cmd2 = DeleteText::new(3, 4, "o");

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

        let cmd = ReplaceSelection::new(5, 5, "", " World");
        let _ = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello World");
    }

    #[test]
    fn replace_selection_text_to_empty() {
        let mut text = String::from("Hello World");
        let mut cursor = 0;

        let cmd = ReplaceSelection::new(5, 11, " World", "");
        let _ = cmd.apply(&mut text, &mut cursor);

        assert_eq!(text, "Hello");
    }

    #[test]
    fn replace_selection_no_merge() {
        let cmd1 = EditCommand::from(ReplaceSelection::new(0, 5, "Hello", "Hi"));
        let cmd2 = EditCommand::from(ReplaceSelection::new(0, 2, "Hi", "Hey"));

        assert!(!cmd1.can_merge(&cmd2));
    }

    #[test]
    fn mismatched_variants_never_merge() {
        let ins = EditCommand::from(InsertText::new(0, "a"));
        let del = EditCommand::from(DeleteText::new(0, 1, "a"));
        let rep = EditCommand::from(ReplaceSelection::new(0, 1, "a", "b"));

        assert!(!ins.can_merge(&del));
        assert!(!ins.can_merge(&rep));
        assert!(!del.can_merge(&ins));
        assert!(!del.can_merge(&rep));
    }

    // =========================================================================
    // Undo Chain Tests
    // =========================================================================

    #[test]
    fn undo_chain_insert_delete() {
        let mut text = String::from("Hello");
        let mut cursor = 5;

        let cmd1 = InsertText::new(5, " World");
        let undo1 = cmd1.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");

        let cmd2 = DeleteText::new(5, 11, " World");
        let undo2 = cmd2.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello");

        let _ = undo2.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello World");

        let _ = undo1.apply(&mut text, &mut cursor);
        assert_eq!(text, "Hello");
    }
}
