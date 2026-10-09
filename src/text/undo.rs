//! Undo/redo management for text editing.
//!
//! This module provides [`UndoManager`], a history manager that tracks edit commands
//! and enables undo/redo operations with intelligent command grouping.
//!
//! # Features
//!
//! - **Command merging**: Consecutive character typing becomes one undo step
//! - **Configurable history limit**: Balance memory usage with undo depth
//! - **Optional timeout-based grouping**: Break undo groups after typing pauses
//! - **WASM compatible**: Works without system time APIs
//!
//! # Example
//!
//! ```rust
//! use lumina::text::{UndoManager, InsertText};
//!
//! let mut text = String::from("Hello");
//! let mut cursor = 5;
//! let mut undo = UndoManager::new(100);
//!
//! // Type " World"
//! let cmd = InsertText::new(5, " World");
//! undo.execute(cmd, &mut text, &mut cursor);
//! assert_eq!(text, "Hello World");
//!
//! // Undo
//! undo.undo(&mut text, &mut cursor);
//! assert_eq!(text, "Hello");
//!
//! // Redo
//! undo.redo(&mut text, &mut cursor);
//! assert_eq!(text, "Hello World");
//! ```
//!
//! # Undo Grouping
//!
//! Commands are automatically grouped to create natural undo behavior:
//!
//! 1. **Consecutive typing**: "hello" typed as 5 keystrokes = 1 undo step
//! 2. **Whitespace/punctuation**: Breaks the current group immediately
//! 3. **Cursor movement**: Use [`UndoManager::break_group()`] when cursor moves
//! 4. **Optional timeout**: Use [`UndoManager::check_timeout()`] with elapsed time
//!
//! # Memory Management
//!
//! The undo history is limited to prevent unbounded memory growth:
//!
//! ```rust
//! use lumina::text::UndoManager;
//!
//! // Keep at most 50 undo steps (good for embedded/mobile)
//! let undo = UndoManager::new(50);
//!
//! // Default: 100 undo steps
//! let undo = UndoManager::default();
//! ```

use super::commands::EditCommand;

/// The default group timeout in milliseconds.
///
/// After 500ms of no edits, the current undo group is closed.
pub const DEFAULT_GROUP_TIMEOUT_MS: u64 = 500;

/// Default maximum history size.
pub const DEFAULT_MAX_HISTORY: usize = 100;

/// Undo/redo manager for text editing.
///
/// Tracks edit commands with intelligent grouping to create natural undo behavior.
/// Consecutive character insertions merge into single undo steps, while whitespace,
/// punctuation, and cursor movement create group boundaries.
///
/// # Group Boundaries
///
/// Commands are grouped together unless:
/// - The command type changes (insert vs delete)
/// - Whitespace or punctuation is typed
/// - [`break_group()`](Self::break_group) is called (e.g., on cursor movement)
/// - [`check_timeout()`](Self::check_timeout) is called with elapsed time > threshold
pub struct UndoManager {
    /// Stack of inverse commands for undoing actions.
    undo_stack: Vec<Box<dyn EditCommand>>,
    /// Stack of inverse commands for redoing actions.
    redo_stack: Vec<Box<dyn EditCommand>>,
    /// Current accumulating action for merging (not yet on undo stack).
    /// This is the ORIGINAL command that we're building up through merges.
    pending_action: Option<Box<dyn EditCommand>>,
    /// Maximum number of undo steps to keep.
    max_history: usize,
    /// Whether the current group should be closed on next edit.
    group_closed: bool,
    /// Group timeout in milliseconds (0 = disabled).
    group_timeout_ms: u64,
    /// Timestamp of last edit in milliseconds (for timeout checking).
    last_edit_ms: Option<f64>,
}

impl UndoManager {
    /// Create a new undo manager with the specified history limit.
    ///
    /// # Arguments
    ///
    /// * `max_history` - Maximum number of undo steps to keep. Older commands
    ///   are discarded when this limit is exceeded; 0 keeps none.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::UndoManager;
    ///
    /// // For embedded systems with limited memory
    /// let undo = UndoManager::new(25);
    ///
    /// // For desktop apps with generous undo
    /// let undo = UndoManager::new(500);
    /// ```
    pub fn new(max_history: usize) -> Self {
        Self {
            undo_stack: Vec::with_capacity(max_history.min(64)),
            redo_stack: Vec::with_capacity(16),
            pending_action: None,
            max_history,
            group_closed: true,
            group_timeout_ms: DEFAULT_GROUP_TIMEOUT_MS,
            last_edit_ms: None,
        }
    }

    /// Create an undo manager with custom timeout.
    ///
    /// # Arguments
    ///
    /// * `max_history` - Maximum number of undo steps
    /// * `group_timeout_ms` - Milliseconds before group auto-closes (0 = disabled)
    pub fn with_timeout(max_history: usize, group_timeout_ms: u64) -> Self {
        let mut manager = Self::new(max_history);
        manager.group_timeout_ms = group_timeout_ms;
        manager
    }

    /// Execute a command, adding it to the undo history.
    ///
    /// The command is applied to the text and cursor, and stored for undo.
    /// The redo stack is cleared.
    ///
    /// # Arguments
    ///
    /// * `command` - The edit command to execute
    /// * `text` - The text buffer to modify
    /// * `cursor` - The cursor position to update
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::{UndoManager, InsertText};
    ///
    /// let mut text = String::from("Hello");
    /// let mut cursor = 5;
    /// let mut undo = UndoManager::new(100);
    ///
    /// undo.execute(InsertText::new(5, "!"), &mut text, &mut cursor);
    /// assert_eq!(text, "Hello!");
    /// ```
    pub fn execute<C: EditCommand + 'static>(
        &mut self,
        command: C,
        text: &mut String,
        cursor: &mut usize,
    ) {
        // Clear redo stack on new edit
        self.redo_stack.clear();

        let inverse = command.apply(text, cursor);

        // The pending action counts as a step, so a history of zero cannot
        // hold even that.
        if self.max_history == 0 {
            return;
        }

        // Try to merge with pending action if group is open
        if !self.group_closed
            && let Some(ref mut pending) = self.pending_action
            && pending.can_merge(&command)
        {
            // Merge the new command into the pending action
            pending.merge(Box::new(command));
            return;
        }

        // Can't merge - flush any pending action to the undo stack
        self.flush_pending();

        self.pending_action = Some(Box::new(command));
        self.group_closed = false;

        // Ensure total (stack + pending) doesn't exceed max_history
        // The pending counts as 1, so stack must be < max_history
        while self.undo_stack.len() >= self.max_history {
            self.undo_stack.remove(0);
        }

        // Drop the inverse - we'll recompute from pending_action when flushing
        let _ = inverse;
    }

    /// Flush any pending action to the undo stack.
    fn flush_pending(&mut self) {
        if let Some(pending) = self.pending_action.take() {
            // The pending action is the original command that was merged.
            // We need to compute its inverse and push that to the undo stack.
            let inverse = pending.to_inverse();
            self.push_undo(inverse);
        }
    }

    /// Execute a command with a timestamp for timeout-based grouping.
    ///
    /// This variant checks if enough time has passed since the last edit
    /// to close the current group before executing.
    ///
    /// # Arguments
    ///
    /// * `command` - The edit command to execute
    /// * `text` - The text buffer to modify
    /// * `cursor` - The cursor position to update
    /// * `now_ms` - Current timestamp in milliseconds (e.g., from `performance.now()`)
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::{UndoManager, InsertText};
    ///
    /// let mut text = String::new();
    /// let mut cursor = 0;
    /// let mut undo = UndoManager::new(100);
    ///
    /// // Rapid typing at 0ms, 50ms, 100ms - all merge
    /// undo.execute_at(InsertText::new(0, "a"), &mut text, &mut cursor, 0.0);
    /// undo.execute_at(InsertText::new(1, "b"), &mut text, &mut cursor, 50.0);
    /// undo.execute_at(InsertText::new(2, "c"), &mut text, &mut cursor, 100.0);
    /// assert_eq!(text, "abc");
    ///
    /// // Pause, then continue at 700ms - new group
    /// undo.execute_at(InsertText::new(3, "d"), &mut text, &mut cursor, 700.0);
    /// ```
    pub fn execute_at<C: EditCommand + 'static>(
        &mut self,
        command: C,
        text: &mut String,
        cursor: &mut usize,
        now_ms: f64,
    ) {
        // Check timeout before executing
        self.check_timeout(now_ms);
        self.last_edit_ms = Some(now_ms);
        self.execute(command, text, cursor);
    }

    /// Undo the last command.
    ///
    /// Returns `true` if an undo was performed, `false` if the undo stack is empty.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::{UndoManager, InsertText};
    ///
    /// let mut text = String::from("Hello");
    /// let mut cursor = 5;
    /// let mut undo = UndoManager::new(100);
    ///
    /// undo.execute(InsertText::new(5, " World"), &mut text, &mut cursor);
    /// assert_eq!(text, "Hello World");
    ///
    /// assert!(undo.undo(&mut text, &mut cursor));
    /// assert_eq!(text, "Hello");
    ///
    /// // Nothing left to undo
    /// assert!(!undo.undo(&mut text, &mut cursor));
    /// ```
    pub fn undo(&mut self, text: &mut String, cursor: &mut usize) -> bool {
        // Flush any pending action first - it becomes the most recent undo step
        self.flush_pending();
        self.group_closed = true;

        let Some(command) = self.undo_stack.pop() else {
            return false;
        };

        // Apply the inverse command to undo the original action.
        // The undo stack contains inverses, so applying them reverses the edit.
        // apply() returns the inverse of the inverse, which is the original command.
        let redo_command = command.apply(text, cursor);

        // Push to redo stack - this is now the command to redo the action
        self.redo_stack.push(redo_command);

        true
    }

    /// Redo the last undone command.
    ///
    /// Returns `true` if a redo was performed, `false` if the redo stack is empty.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::{UndoManager, InsertText};
    ///
    /// let mut text = String::from("Hello");
    /// let mut cursor = 5;
    /// let mut undo = UndoManager::new(100);
    ///
    /// undo.execute(InsertText::new(5, " World"), &mut text, &mut cursor);
    /// undo.undo(&mut text, &mut cursor);
    /// assert_eq!(text, "Hello");
    ///
    /// assert!(undo.redo(&mut text, &mut cursor));
    /// assert_eq!(text, "Hello World");
    ///
    /// // Nothing left to redo
    /// assert!(!undo.redo(&mut text, &mut cursor));
    /// ```
    pub fn redo(&mut self, text: &mut String, cursor: &mut usize) -> bool {
        // Flush any pending action first
        self.flush_pending();
        self.group_closed = true;

        let Some(command) = self.redo_stack.pop() else {
            return false;
        };

        // Apply the redo command (which is the original action).
        // apply() returns the inverse, which goes back on the undo stack.
        let undo_command = command.apply(text, cursor);

        // Push the inverse back to undo stack
        self.undo_stack.push(undo_command);

        true
    }

    /// Check if undo is available.
    ///
    /// Returns true if there's a pending action or items on the undo stack.
    pub fn can_undo(&self) -> bool {
        self.pending_action.is_some() || !self.undo_stack.is_empty()
    }

    /// Check if redo is available.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Get the number of undo steps available.
    ///
    /// Includes both committed history and any pending action.
    pub fn undo_count(&self) -> usize {
        self.undo_stack.len() + if self.pending_action.is_some() { 1 } else { 0 }
    }

    /// Get the number of redo steps available.
    pub fn redo_count(&self) -> usize {
        self.redo_stack.len()
    }

    /// Break the current undo group.
    ///
    /// Call this when the cursor moves (arrow keys, mouse click) to ensure
    /// the next edit starts a new undo group.
    ///
    /// # Example
    ///
    /// ```rust
    /// use lumina::text::{UndoManager, InsertText};
    ///
    /// let mut text = String::new();
    /// let mut cursor = 0;
    /// let mut undo = UndoManager::new(100);
    ///
    /// // Type "ab"
    /// undo.execute(InsertText::new(0, "a"), &mut text, &mut cursor);
    /// undo.execute(InsertText::new(1, "b"), &mut text, &mut cursor);
    ///
    /// // User moves cursor
    /// undo.break_group();
    ///
    /// // Type "c" - starts new group
    /// undo.execute(InsertText::new(2, "c"), &mut text, &mut cursor);
    ///
    /// // Undo only removes "c", not "ab"
    /// undo.undo(&mut text, &mut cursor);
    /// assert_eq!(text, "ab");
    /// ```
    pub fn break_group(&mut self) {
        self.flush_pending();
        self.group_closed = true;
    }

    /// Check if enough time has passed to close the current group.
    ///
    /// Call this periodically (e.g., each frame) with the current timestamp.
    /// If `group_timeout_ms` milliseconds have passed since the last edit,
    /// the current group is closed.
    ///
    /// # Arguments
    ///
    /// * `now_ms` - Current timestamp in milliseconds
    ///
    /// # Returns
    ///
    /// `true` if the group was closed due to timeout, `false` otherwise.
    pub fn check_timeout(&mut self, now_ms: f64) -> bool {
        if self.group_timeout_ms == 0 {
            return false;
        }

        // If we have a pending action but no timestamp, set it now.
        // This handles edits done via execute() without timestamps -
        // the first tick() after an edit establishes the baseline.
        if self.last_edit_ms.is_none() && self.pending_action.is_some() {
            self.last_edit_ms = Some(now_ms);
            return false; // Just started tracking, no timeout yet
        }

        if let Some(last_ms) = self.last_edit_ms {
            let elapsed = now_ms - last_ms;
            if elapsed >= self.group_timeout_ms as f64 {
                self.flush_pending();
                self.group_closed = true;
                return true;
            }
        }

        false
    }

    /// Clear all undo and redo history.
    pub fn clear(&mut self) {
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.pending_action = None;
        self.group_closed = true;
        self.last_edit_ms = None;
    }

    /// Set the group timeout in milliseconds.
    ///
    /// Set to 0 to disable timeout-based grouping.
    pub fn set_group_timeout(&mut self, timeout_ms: u64) {
        self.group_timeout_ms = timeout_ms;
    }

    /// Get the current group timeout in milliseconds.
    pub fn group_timeout(&self) -> u64 {
        self.group_timeout_ms
    }

    /// Get the maximum history size.
    pub fn max_history(&self) -> usize {
        self.max_history
    }

    /// Push a command to the undo stack, trimming if needed.
    fn push_undo(&mut self, command: Box<dyn EditCommand>) {
        self.undo_stack.push(command);

        // Trim oldest entries if over limit
        while self.undo_stack.len() > self.max_history {
            self.undo_stack.remove(0);
        }
    }
}

impl Default for UndoManager {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_HISTORY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::commands::{DeleteText, InsertText, ReplaceSelection};

    #[test]
    fn test_execute_and_undo() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(5, " World"), &mut text, &mut cursor);
        assert_eq!(text, "Hello World");

        assert!(undo.undo(&mut text, &mut cursor));
        assert_eq!(text, "Hello");
    }

    #[test]
    fn test_redo() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(5, "!"), &mut text, &mut cursor);
        undo.undo(&mut text, &mut cursor);

        assert!(undo.redo(&mut text, &mut cursor));
        assert_eq!(text, "Hello!");
    }

    #[test]
    fn test_redo_cleared_on_new_edit() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(5, "!"), &mut text, &mut cursor);
        undo.undo(&mut text, &mut cursor);
        assert!(undo.can_redo());

        // New edit clears redo
        undo.execute(InsertText::new(5, "?"), &mut text, &mut cursor);
        assert!(!undo.can_redo());
    }

    #[test]
    fn test_multiple_undo_redo() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(0, "a"), &mut text, &mut cursor);
        undo.break_group();
        undo.execute(InsertText::new(1, "b"), &mut text, &mut cursor);
        undo.break_group();
        undo.execute(InsertText::new(2, "c"), &mut text, &mut cursor);

        assert_eq!(text, "abc");

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "ab");

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "a");

        undo.redo(&mut text, &mut cursor);
        assert_eq!(text, "ab");

        undo.redo(&mut text, &mut cursor);
        assert_eq!(text, "abc");
    }

    #[test]
    fn test_command_merging() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::new(100);

        // Type "Hello" - should merge into one undo step
        undo.execute(InsertText::new(0, "H"), &mut text, &mut cursor);
        undo.execute(InsertText::new(1, "e"), &mut text, &mut cursor);
        undo.execute(InsertText::new(2, "l"), &mut text, &mut cursor);
        undo.execute(InsertText::new(3, "l"), &mut text, &mut cursor);
        undo.execute(InsertText::new(4, "o"), &mut text, &mut cursor);

        assert_eq!(text, "Hello");
        assert_eq!(undo.undo_count(), 1); // All merged

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "");
    }

    #[test]
    fn test_group_break() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(0, "a"), &mut text, &mut cursor);
        undo.execute(InsertText::new(1, "b"), &mut text, &mut cursor);
        undo.break_group();
        undo.execute(InsertText::new(2, "c"), &mut text, &mut cursor);

        assert_eq!(undo.undo_count(), 2);

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "ab");

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "");
    }

    #[test]
    fn test_delete_merging() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        // Backspace "o", "l", "l"
        undo.execute(DeleteText::new(4, 5, "o"), &mut text, &mut cursor);
        undo.execute(DeleteText::new(3, 4, "l"), &mut text, &mut cursor);
        undo.execute(DeleteText::new(2, 3, "l"), &mut text, &mut cursor);

        assert_eq!(text, "He");
        assert_eq!(undo.undo_count(), 1); // All merged

        undo.undo(&mut text, &mut cursor);
        assert_eq!(text, "Hello");
    }

    #[test]
    fn test_replace_no_merge() {
        let mut text = String::from("Hello World");
        let mut cursor = 0;
        let mut undo = UndoManager::new(100);

        undo.execute(
            ReplaceSelection::new(0, 5, "Hello", "Hi"),
            &mut text,
            &mut cursor,
        );
        undo.execute(
            ReplaceSelection::new(0, 2, "Hi", "Hey"),
            &mut text,
            &mut cursor,
        );

        // Replace commands don't merge
        assert_eq!(undo.undo_count(), 2);
    }

    #[test]
    fn test_history_limit() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::new(3);

        for i in 0..5 {
            undo.break_group();
            undo.execute(InsertText::new(i, "x"), &mut text, &mut cursor);
        }

        // Only last 3 kept
        assert_eq!(undo.undo_count(), 3);
    }

    #[test]
    fn zero_history_applies_edits_and_keeps_no_steps() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::new(0);

        undo.execute(InsertText::new(0, "a"), &mut text, &mut cursor);
        undo.break_group();
        undo.execute(InsertText::new(1, "b"), &mut text, &mut cursor);

        assert_eq!(text, "ab");
        assert_eq!(undo.undo_count(), 0);
        assert!(!undo.can_undo());
        assert!(!undo.undo(&mut text, &mut cursor));
        assert_eq!(text, "ab");
    }

    #[test]
    fn test_timeout_grouping() {
        let mut text = String::new();
        let mut cursor = 0;
        let mut undo = UndoManager::with_timeout(100, 500);

        // Rapid typing
        undo.execute_at(InsertText::new(0, "a"), &mut text, &mut cursor, 0.0);
        undo.execute_at(InsertText::new(1, "b"), &mut text, &mut cursor, 100.0);
        undo.execute_at(InsertText::new(2, "c"), &mut text, &mut cursor, 200.0);

        // Pause, then continue
        undo.execute_at(InsertText::new(3, "d"), &mut text, &mut cursor, 800.0);

        assert_eq!(text, "abcd");
        assert_eq!(undo.undo_count(), 2); // "abc" + "d"
    }

    #[test]
    fn test_can_undo_redo() {
        let mut text = String::from("x");
        let mut cursor = 1;
        let mut undo = UndoManager::new(100);

        assert!(!undo.can_undo());
        assert!(!undo.can_redo());

        undo.execute(InsertText::new(1, "y"), &mut text, &mut cursor);
        assert!(undo.can_undo());
        assert!(!undo.can_redo());

        undo.undo(&mut text, &mut cursor);
        assert!(!undo.can_undo());
        assert!(undo.can_redo());
    }

    #[test]
    fn test_clear() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        undo.execute(InsertText::new(5, "!"), &mut text, &mut cursor);
        undo.undo(&mut text, &mut cursor);

        undo.clear();

        assert!(!undo.can_undo());
        assert!(!undo.can_redo());
    }

    #[test]
    fn test_empty_undo_redo() {
        let mut text = String::from("Hello");
        let mut cursor = 5;
        let mut undo = UndoManager::new(100);

        assert!(!undo.undo(&mut text, &mut cursor));
        assert!(!undo.redo(&mut text, &mut cursor));
        assert_eq!(text, "Hello"); // Unchanged
    }
}
