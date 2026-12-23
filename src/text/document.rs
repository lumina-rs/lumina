//! Multi-cursor, undo-capable document buffer built on [`TextRope`].
//!
//! [`DocumentBuffer`] combines a persistent [`TextRope`] with a normalized
//! [`SelectionSet`], grouped transaction undo/redo history, line-ending
//! normalization, and [`EditDelta`] reporting for incremental syntax
//! highlighters, LSP clients, and virtualized viewports.

use std::ops::Range;

use super::rope::{EditDelta, RopeSnapshot, TextPosition, TextRope};
use super::selection_set::{SelectionRange, SelectionSet};
use super::undo::DEFAULT_MAX_HISTORY;

/// Preferred line-ending convention for a [`DocumentBuffer`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LineEnding {
    /// Unix newline (`\n`).
    #[default]
    Lf,
    /// Windows newline (`\r\n`).
    CrLf,
}

impl LineEnding {
    /// Returns the literal newline sequence for this convention.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    /// Detects the dominant line-ending convention from the first newline in `text`.
    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'\n' {
                return if i > 0 && bytes[i - 1] == b'\r' {
                    Self::CrLf
                } else {
                    Self::Lf
                };
            }
        }
        Self::Lf
    }
}

/// A programmatic replacement of a UTF-8 byte range in a [`DocumentBuffer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    /// Byte range to replace (clamped/snapped to UTF-8 char boundaries).
    pub range: Range<usize>,
    /// Replacement text.
    pub replacement: String,
}

impl TextEdit {
    /// Creates a new replacement edit.
    pub fn new(range: Range<usize>, replacement: impl Into<String>) -> Self {
        Self {
            range,
            replacement: replacement.into(),
        }
    }
}

/// A single atomic change inside an undo/redo transaction, stored with both its
/// forward replacement and its inverse text so undo and redo are symmetric.
#[derive(Clone, Debug)]
struct PatchOp {
    start_byte: usize,
    old_text: String,
    new_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EditGroupKind {
    Insert,
    Delete,
    Other,
}

#[derive(Clone, Debug)]
struct UndoTransaction {
    /// Ops recorded in the exact chronological order they were applied to the
    /// rope. Undo replays them in reverse; redo replays them forward.
    ops: Vec<PatchOp>,
    selections_before: SelectionSet,
    selections_after: SelectionSet,
    group_kind: EditGroupKind,
    timestamp_ms: Option<f64>,
}

/// Editor-scale mutable text document with multi-cursor selections, grouped
/// undo/redo transactions, and $O(1)$ snapshots.
#[derive(Clone, Debug)]
pub struct DocumentBuffer {
    rope: TextRope,
    selections: SelectionSet,
    line_ending: LineEnding,
    version: u64,
    undo_stack: Vec<UndoTransaction>,
    redo_stack: Vec<UndoTransaction>,
    history_limit: usize,
    group_timeout_ms: u64,
    group_closed: bool,
    open_tx: Option<UndoTransaction>,
    open_tx_depth: usize,
}

impl Default for DocumentBuffer {
    fn default() -> Self {
        Self::new("")
    }
}

impl DocumentBuffer {
    /// Creates a new document initialized with `text`, detecting its line
    /// ending and placing a single caret at byte `0`.
    pub fn new(text: &str) -> Self {
        let line_ending = LineEnding::detect(text);
        Self {
            rope: TextRope::from_str(text),
            selections: SelectionSet::caret(0),
            line_ending,
            version: 0,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            history_limit: DEFAULT_MAX_HISTORY,
            group_timeout_ms: super::undo::DEFAULT_GROUP_TIMEOUT_MS,
            group_closed: true,
            open_tx: None,
            open_tx_depth: 0,
        }
    }

    /// Configures the maximum number of undo transactions retained (`0` disables undo).
    pub fn with_undo_limit(mut self, max_transactions: usize) -> Self {
        self.history_limit = max_transactions;
        if self.undo_stack.len() > self.history_limit {
            let drain = self.undo_stack.len() - self.history_limit;
            self.undo_stack.drain(..drain);
        }
        self
    }

    /// Configures the pause threshold (milliseconds) after which typing starts
    /// a fresh undo group. Pass `0` to disable timeout-based splitting.
    pub fn with_group_timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.group_timeout_ms = timeout_ms;
        self
    }

    /// Returns an immutable, `Send + Sync` snapshot of the current text in $O(1)$ time.
    #[inline]
    pub fn snapshot(&self) -> RopeSnapshot {
        self.rope.snapshot()
    }

    /// Monotonically incremented on every text mutation.
    #[inline]
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Current line-ending convention used for inserted newlines.
    #[inline]
    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    /// Sets the line-ending convention for future newline insertions.
    pub fn set_line_ending(&mut self, ending: LineEnding) {
        self.line_ending = ending;
    }

    /// Total UTF-8 byte length.
    #[inline]
    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    /// Total number of logical lines (always `>= 1`).
    #[inline]
    pub fn line_count(&self) -> usize {
        self.rope.line_count()
    }

    /// Byte length (excluding `\n`) of the longest logical line, in $O(1)$ time.
    #[inline]
    pub fn longest_line_bytes(&self) -> usize {
        self.rope.longest_line_bytes()
    }

    /// Returns `true` when the document contains zero bytes.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.rope.is_empty()
    }

    /// Returns the active [`SelectionSet`].
    #[inline]
    pub fn selections(&self) -> &SelectionSet {
        &self.selections
    }

    /// Returns the primary [`SelectionRange`].
    #[inline]
    pub fn primary_selection(&self) -> SelectionRange {
        self.selections.primary()
    }

    /// Returns the primary caret byte offset.
    #[inline]
    pub fn cursor(&self) -> usize {
        self.selections.primary().active
    }

    /// Returns the primary caret [`TextPosition`].
    pub fn cursor_position(&self) -> TextPosition {
        self.rope.snapshot().byte_to_position(self.cursor())
    }

    /// Replaces all selections with a single collapsed cursor at `byte_offset`.
    pub fn set_cursor(&mut self, byte_offset: usize) {
        let clamped = self.rope.snapshot().floor_char_boundary(byte_offset);
        self.selections.set_single(SelectionRange::cursor(clamped));
        self.break_undo_group();
    }

    /// Replaces all selections with a single directed selection.
    pub fn set_selection(&mut self, anchor: usize, active: usize) {
        let snap = self.rope.snapshot();
        let a = snap.floor_char_boundary(anchor);
        let b = snap.floor_char_boundary(active);
        self.selections.set_single(SelectionRange::new(a, b));
        self.break_undo_group();
    }

    /// Replaces the entire [`SelectionSet`], clamping every offset to char boundaries.
    pub fn set_selections(&mut self, mut set: SelectionSet) {
        let snap = self.rope.snapshot();
        set.transform(|r| {
            SelectionRange::new(
                snap.floor_char_boundary(r.anchor),
                snap.floor_char_boundary(r.active),
            )
            .with_preferred_x(r.preferred_x())
        });
        self.selections = set;
        self.break_undo_group();
    }

    /// Adds a secondary cursor at `byte_offset` (making it primary).
    pub fn add_cursor(&mut self, byte_offset: usize) {
        let clamped = self.rope.snapshot().floor_char_boundary(byte_offset);
        self.selections.add(SelectionRange::cursor(clamped));
        self.break_undo_group();
    }

    /// Collapses multiple cursors down to the primary cursor.
    pub fn collapse_selections(&mut self) {
        self.selections.collapse_to_primary();
        self.break_undo_group();
    }

    /// Selects the entire document with a single selection.
    pub fn select_all(&mut self) {
        let len = self.len_bytes();
        self.selections.set_single(SelectionRange::new(0, len));
        self.break_undo_group();
    }

    /// Selects the word containing `byte_offset`.
    pub fn select_word_at(&mut self, byte_offset: usize) {
        let (lo, hi) = self.rope.snapshot().word_boundaries_at(byte_offset);
        self.selections.set_single(SelectionRange::new(lo, hi));
        self.break_undo_group();
    }

    /// Selects the entire logical line (including trailing newline if any)
    /// containing `byte_offset`.
    pub fn select_line_at(&mut self, byte_offset: usize) {
        let snap = self.rope.snapshot();
        let line = snap.byte_to_line(byte_offset);
        if let Some(range) = snap.line_byte_range(line) {
            self.selections
                .set_single(SelectionRange::new(range.start, range.end));
        }
        self.break_undo_group();
    }

    /// Adds the next occurrence of the primary selection (or selects the word
    /// under the primary cursor if empty), matching standard `Cmd/Ctrl+D`.
    ///
    /// Returns `true` if a new selection was created or added.
    pub fn add_next_occurrence(&mut self) -> bool {
        let snap = self.rope.snapshot();
        let primary = self.selections.primary();
        if primary.is_empty() {
            let (lo, hi) = snap.word_boundaries_at(primary.active);
            if lo < hi {
                self.selections.set_single(SelectionRange::new(lo, hi));
                self.break_undo_group();
                return true;
            }
            return false;
        }

        let needle = snap.slice_to_string(primary.range());
        if needle.is_empty() {
            return false;
        }
        let matches = snap.find_all(&needle, true);
        if matches.is_empty() {
            return false;
        }

        let after = primary.end();
        let candidate = matches
            .iter()
            .find(|m| m.start >= after && !self.has_range(m))
            .or_else(|| matches.iter().find(|m| !self.has_range(m)));

        if let Some(found) = candidate {
            self.selections
                .add(SelectionRange::new(found.start, found.end));
            self.break_undo_group();
            true
        } else {
            false
        }
    }

    fn has_range(&self, target: &Range<usize>) -> bool {
        self.selections
            .ranges()
            .iter()
            .any(|r| r.start() == target.start && r.end() == target.end)
    }

    /// Returns the concatenated text of all active selections (joined by `\n`
    /// when multiple cursors are active).
    pub fn selected_text(&self) -> String {
        let snap = self.rope.snapshot();
        let mut out = String::new();
        for (i, sel) in self.selections.ranges().iter().enumerate() {
            if i > 0 {
                out.push('\n');
            }
            for chunk in snap.chunks_in_range(sel.range()) {
                out.push_str(chunk);
            }
        }
        out
    }

    /// Replaces the entire buffer content, resetting cursors to `0` and clearing
    /// undo/redo history.
    pub fn reset(&mut self, text: &str) {
        self.line_ending = LineEnding::detect(text);
        self.rope = TextRope::from_str(text);
        self.selections = SelectionSet::caret(0);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.open_tx = None;
        self.open_tx_depth = 0;
        self.group_closed = true;
        self.version = self.version.saturating_add(1);
    }

    /// Closes the current typing/deletion undo group so the next edit starts a
    /// new undo transaction.
    pub fn break_undo_group(&mut self) {
        self.group_closed = true;
    }

    /// Begins an explicit compound undo transaction. Nested calls are
    /// reference-counted until matching [`commit_transaction`](Self::commit_transaction) calls.
    pub fn begin_transaction(&mut self) {
        if self.open_tx_depth == 0 {
            self.open_tx = Some(UndoTransaction {
                ops: Vec::new(),
                selections_before: self.selections.clone(),
                selections_after: self.selections.clone(),
                group_kind: EditGroupKind::Other,
                timestamp_ms: None,
            });
            self.group_closed = true;
        }
        self.open_tx_depth += 1;
    }

    /// Commits the current explicit undo transaction.
    pub fn commit_transaction(&mut self) {
        if self.open_tx_depth == 0 {
            return;
        }
        self.open_tx_depth -= 1;
        if self.open_tx_depth == 0
            && let Some(mut tx) = self.open_tx.take()
        {
            tx.selections_after = self.selections.clone();
            if !tx.ops.is_empty() && self.history_limit > 0 {
                self.push_undo_tx(tx);
            }
            self.group_closed = true;
        }
    }

    /// Returns `true` if there is at least one undo transaction available.
    #[inline]
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Returns `true` if there is at least one redo transaction available.
    #[inline]
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Inserts `text` at every active cursor (replacing any selected text).
    ///
    /// Newlines inside `text` are normalized to [`line_ending`](Self::line_ending).
    /// When multiple cursors are active and `text` has the exact same number of
    /// lines as cursors, each cursor receives its corresponding line.
    pub fn insert(&mut self, text: &str) -> Vec<EditDelta> {
        self.insert_with_timestamp(text, None)
    }

    /// Same as [`insert`](Self::insert), with an optional monotonic millisecond
    /// timestamp for timeout-based undo grouping.
    pub fn insert_with_timestamp(
        &mut self,
        text: &str,
        timestamp_ms: Option<f64>,
    ) -> Vec<EditDelta> {
        let normalized = normalize_line_endings(text, self.line_ending);
        let cursor_count = self.selections.len();
        let line_split: Option<Vec<&str>> = if cursor_count > 1 {
            let parts: Vec<&str> = text
                .split('\n')
                .map(|s| s.strip_suffix('\r').unwrap_or(s))
                .collect();
            (parts.len() == cursor_count).then_some(parts)
        } else {
            None
        };

        let group_kind = if cursor_count == 1
            && self.selections.primary().is_empty()
            && !normalized.is_empty()
            && normalized.chars().count() == 1
            && normalized
                .chars()
                .next()
                .is_some_and(|c| !c.is_whitespace() && !c.is_ascii_punctuation())
        {
            EditGroupKind::Insert
        } else {
            EditGroupKind::Other
        };

        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .enumerate()
            .map(|(i, sel)| {
                let piece = match &line_split {
                    Some(parts) => parts.get(i).copied().unwrap_or(""),
                    None => normalized.as_str(),
                };
                TextEdit::new(sel.range(), piece)
            })
            .collect();

        self.apply_edits_internal(&edits, group_kind, timestamp_ms, true)
    }

    /// Inserts a newline matching [`line_ending`](Self::line_ending) at every cursor.
    pub fn insert_newline(&mut self) -> Vec<EditDelta> {
        self.break_undo_group();
        self.insert(self.line_ending.as_str())
    }

    /// Deletes the active selection(s) or one grapheme cluster backward at each
    /// collapsed cursor.
    pub fn delete_backward(&mut self) -> Vec<EditDelta> {
        self.delete_backward_with_timestamp(None)
    }

    /// Same as [`delete_backward`](Self::delete_backward), with an optional
    /// timestamp for undo grouping.
    pub fn delete_backward_with_timestamp(&mut self, timestamp_ms: Option<f64>) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let single_collapsed = self.selections.len() == 1 && self.selections.primary().is_empty();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    let prev = snap.prev_grapheme(sel.active);
                    prev..sel.active
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();

        if edits.is_empty() {
            return Vec::new();
        }
        let kind = if single_collapsed {
            EditGroupKind::Delete
        } else {
            EditGroupKind::Other
        };
        self.apply_edits_internal(&edits, kind, timestamp_ms, true)
    }

    /// Deletes the active selection(s) or one grapheme cluster forward at each
    /// collapsed cursor.
    pub fn delete_forward(&mut self) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    let next = snap.next_grapheme(sel.active);
                    sel.active..next
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();

        if edits.is_empty() {
            return Vec::new();
        }
        self.apply_edits_internal(&edits, EditGroupKind::Other, None, true)
    }

    /// Deletes the active selection(s) or one word backward at each cursor.
    pub fn delete_word_backward(&mut self) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    snap.prev_word(sel.active)..sel.active
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();
        if edits.is_empty() {
            return Vec::new();
        }
        self.apply_edits_internal(&edits, EditGroupKind::Other, None, true)
    }

    /// Deletes the active selection(s) or one word forward at each cursor.
    pub fn delete_word_forward(&mut self) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    sel.active..snap.next_word(sel.active)
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();
        if edits.is_empty() {
            return Vec::new();
        }
        self.apply_edits_internal(&edits, EditGroupKind::Other, None, true)
    }

    /// Deletes from each cursor to the start of its logical line.
    pub fn delete_to_line_start(&mut self) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    let line = snap.byte_to_line(sel.active);
                    snap.line_to_byte(line)..sel.active
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();
        if edits.is_empty() {
            return Vec::new();
        }
        self.apply_edits_internal(&edits, EditGroupKind::Other, None, true)
    }

    /// Deletes from each cursor to the end of its logical line content.
    pub fn delete_to_line_end(&mut self) -> Vec<EditDelta> {
        let snap = self.rope.snapshot();
        let edits: Vec<TextEdit> = self
            .selections
            .ranges()
            .iter()
            .filter_map(|sel| {
                let range = if sel.is_empty() {
                    let line = snap.byte_to_line(sel.active);
                    let end = snap
                        .line_content_byte_range(line)
                        .map_or(sel.active, |r| r.end);
                    sel.active..end.max(sel.active)
                } else {
                    sel.range()
                };
                (!range.is_empty()).then(|| TextEdit::new(range, ""))
            })
            .collect();
        if edits.is_empty() {
            return Vec::new();
        }
        self.apply_edits_internal(&edits, EditGroupKind::Other, None, true)
    }

    /// Applies an arbitrary batch of non-overlapping programmatic [`TextEdit`]s
    /// (sorted internally from highest to lowest byte offset so offsets stay
    /// valid), updates selections through the resulting deltas, and records a
    /// single undo transaction.
    pub fn apply_edits(&mut self, edits: &[TextEdit]) -> Vec<EditDelta> {
        self.apply_edits_internal(edits, EditGroupKind::Other, None, false)
    }

    fn apply_edits_internal(
        &mut self,
        edits: &[TextEdit],
        group_kind: EditGroupKind,
        timestamp_ms: Option<f64>,
        place_cursors_at_edit_ends: bool,
    ) -> Vec<EditDelta> {
        if edits.is_empty() {
            return Vec::new();
        }

        let selections_before = self.selections.clone();
        let mut sorted: Vec<TextEdit> = edits.to_vec();
        // Sort descending by start offset so earlier offsets remain untouched as we edit.
        sorted.sort_by(|a, b| {
            b.range
                .start
                .cmp(&a.range.start)
                .then_with(|| b.range.end.cmp(&a.range.end))
        });

        let mut ops = Vec::with_capacity(sorted.len());
        let mut deltas = Vec::with_capacity(sorted.len());
        let mut edit_ends: Vec<usize> = Vec::with_capacity(sorted.len());

        // Track cumulative byte shift for ascending order cursor placement.
        for edit in &sorted {
            let snap = self.rope.snapshot();
            let len = snap.len_bytes();
            let start = snap.floor_char_boundary(edit.range.start.min(len));
            let end = if edit.range.end <= edit.range.start {
                start
            } else {
                snap.ceil_char_boundary(edit.range.end.min(len)).max(start)
            };
            if start == end && edit.replacement.is_empty() {
                edit_ends.push(start);
                continue;
            }
            let old_text = snap.slice_to_string(start..end);
            let delta = self.rope.replace_range(start..end, &edit.replacement);
            ops.push(PatchOp {
                start_byte: delta.start_byte,
                old_text,
                new_text: edit.replacement.clone(),
            });
            edit_ends.push(delta.new_end_byte);
            deltas.push(delta);
        }

        if deltas.is_empty() {
            return deltas;
        }

        if place_cursors_at_edit_ends {
            // Recompute final cursor positions in ascending order by summing
            // signed length deltas of all edits that occurred strictly earlier.
            let mut asc_ops: Vec<(usize, isize, usize)> = sorted
                .iter()
                .rev()
                .map(|e| {
                    let old_len = e.range.end.saturating_sub(e.range.start) as isize;
                    let new_len = e.replacement.len() as isize;
                    (e.range.start, new_len - old_len, e.replacement.len())
                })
                .collect();
            let mut shift: isize = 0;
            let mut new_ranges = Vec::with_capacity(asc_ops.len());
            for (orig_start, diff, rep_len) in asc_ops.drain(..) {
                let shifted_start = (orig_start as isize + shift).max(0) as usize;
                let end = (shifted_start + rep_len).min(self.len_bytes());
                new_ranges.push(SelectionRange::cursor(end));
                shift += diff;
            }
            let primary_idx = self.selections.primary_index();
            self.selections = SelectionSet::from_ranges(new_ranges, primary_idx);
        } else {
            self.selections.map_through_deltas(&deltas);
            self.selections.clamp(self.len_bytes());
        }

        self.version = self.version.saturating_add(1);
        self.redo_stack.clear();

        if let Some(tx) = self.open_tx.as_mut() {
            tx.ops.extend(ops);
            tx.selections_after = self.selections.clone();
        } else if self.history_limit > 0 {
            let can_merge = !self.group_closed
                && matches!(group_kind, EditGroupKind::Insert | EditGroupKind::Delete)
                && self.undo_stack.last().is_some_and(|prev| {
                    prev.group_kind == group_kind
                        && prev.selections_after == selections_before
                        && !timeout_exceeded(prev.timestamp_ms, timestamp_ms, self.group_timeout_ms)
                });

            if can_merge && let Some(prev) = self.undo_stack.last_mut() {
                prev.ops.extend(ops);
                prev.selections_after = self.selections.clone();
                prev.timestamp_ms = timestamp_ms;
            } else {
                self.push_undo_tx(UndoTransaction {
                    ops,
                    selections_before,
                    selections_after: self.selections.clone(),
                    group_kind,
                    timestamp_ms,
                });
                self.group_closed = matches!(group_kind, EditGroupKind::Other);
            }
        }

        deltas
    }

    fn push_undo_tx(&mut self, tx: UndoTransaction) {
        if self.history_limit == 0 {
            return;
        }
        if self.undo_stack.len() >= self.history_limit {
            let excess = self.undo_stack.len() + 1 - self.history_limit;
            self.undo_stack.drain(..excess);
        }
        self.undo_stack.push(tx);
    }

    /// Undoes the most recent transaction, returning the resulting [`EditDelta`]s.
    pub fn undo(&mut self) -> Option<Vec<EditDelta>> {
        let tx = self.undo_stack.pop()?;
        let mut deltas = Vec::with_capacity(tx.ops.len());
        for op in tx.ops.iter().rev() {
            let end = op.start_byte + op.new_text.len();
            deltas.push(self.rope.replace_range(op.start_byte..end, &op.old_text));
        }
        self.selections = tx.selections_before.clone();
        self.selections.clamp(self.len_bytes());
        self.version = self.version.saturating_add(1);
        self.group_closed = true;
        self.redo_stack.push(tx);
        Some(deltas)
    }

    /// Redoes the most recently undone transaction, returning the resulting [`EditDelta`]s.
    pub fn redo(&mut self) -> Option<Vec<EditDelta>> {
        let tx = self.redo_stack.pop()?;
        let mut deltas = Vec::with_capacity(tx.ops.len());
        for op in &tx.ops {
            let end = op.start_byte + op.old_text.len();
            deltas.push(self.rope.replace_range(op.start_byte..end, &op.new_text));
        }
        self.selections = tx.selections_after.clone();
        self.selections.clamp(self.len_bytes());
        self.version = self.version.saturating_add(1);
        self.group_closed = true;
        self.undo_stack.push(tx);
        Some(deltas)
    }

    // =========================================================================
    // Cursor navigation (single & multi-cursor)
    // =========================================================================

    /// Moves all cursors one grapheme left (or collapses selections to start).
    pub fn move_left(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            if extend {
                SelectionRange::new(sel.anchor, snap.prev_grapheme(sel.active))
            } else if !sel.is_empty() {
                SelectionRange::cursor(sel.start())
            } else {
                SelectionRange::cursor(snap.prev_grapheme(sel.active))
            }
        });
        self.break_undo_group();
    }

    /// Moves all cursors one grapheme right (or collapses selections to end).
    pub fn move_right(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            if extend {
                SelectionRange::new(sel.anchor, snap.next_grapheme(sel.active))
            } else if !sel.is_empty() {
                SelectionRange::cursor(sel.end())
            } else {
                SelectionRange::cursor(snap.next_grapheme(sel.active))
            }
        });
        self.break_undo_group();
    }

    /// Moves all cursors one word left.
    pub fn move_word_left(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            let next = snap.prev_word(sel.active);
            if extend {
                SelectionRange::new(sel.anchor, next)
            } else {
                SelectionRange::cursor(next)
            }
        });
        self.break_undo_group();
    }

    /// Moves all cursors one word right.
    pub fn move_word_right(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            let next = snap.next_word(sel.active);
            if extend {
                SelectionRange::new(sel.anchor, next)
            } else {
                SelectionRange::cursor(next)
            }
        });
        self.break_undo_group();
    }

    /// Moves all cursors to the start of their logical line (smart Home: toggles
    /// between first non-whitespace character and column 0).
    pub fn move_line_start(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            let line = snap.byte_to_line(sel.active);
            let line_start = snap.line_to_byte(line);
            let content = snap
                .line_content_byte_range(line)
                .unwrap_or(line_start..line_start);
            let text = snap.slice_to_string(content);
            let indent_bytes = text
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            let first_non_ws = line_start + indent_bytes;
            let target = if sel.active == first_non_ws || indent_bytes == 0 {
                line_start
            } else {
                first_non_ws
            };
            if extend {
                SelectionRange::new(sel.anchor, target)
            } else {
                SelectionRange::cursor(target)
            }
        });
        self.break_undo_group();
    }

    /// Moves all cursors to the end of their logical line content.
    pub fn move_line_end(&mut self, extend: bool) {
        let snap = self.rope.snapshot();
        self.selections.transform(|sel| {
            let line = snap.byte_to_line(sel.active);
            let end = snap
                .line_content_byte_range(line)
                .map_or(snap.len_bytes(), |r| r.end);
            if extend {
                SelectionRange::new(sel.anchor, end)
            } else {
                SelectionRange::cursor(end)
            }
        });
        self.break_undo_group();
    }

    /// Moves to document start (byte `0`).
    pub fn move_document_start(&mut self, extend: bool) {
        if extend {
            let anchor = self.selections.primary().anchor;
            self.selections.set_single(SelectionRange::new(anchor, 0));
        } else {
            self.selections.set_single(SelectionRange::cursor(0));
        }
        self.break_undo_group();
    }

    /// Moves to document end (`len_bytes()`).
    pub fn move_document_end(&mut self, extend: bool) {
        let len = self.len_bytes();
        if extend {
            let anchor = self.selections.primary().anchor;
            self.selections.set_single(SelectionRange::new(anchor, len));
        } else {
            self.selections.set_single(SelectionRange::cursor(len));
        }
        self.break_undo_group();
    }

    /// Moves all cursors vertically by `delta_lines` logical lines, preserving
    /// each cursor's column.
    pub fn move_vertical_logical(&mut self, delta_lines: isize, extend: bool) {
        let snap = self.rope.snapshot();
        let max_line = snap.line_count().saturating_sub(1);
        self.selections.transform(|sel| {
            let pos = snap.byte_to_position(sel.active);
            let target_line = if delta_lines < 0 {
                pos.line.saturating_sub(delta_lines.unsigned_abs())
            } else {
                pos.line.saturating_add(delta_lines as usize).min(max_line)
            };
            let target_col = sel.preferred_x().map_or(pos.col_utf8, |x| x as usize);
            let next = if target_line == pos.line && delta_lines < 0 {
                0
            } else if target_line == pos.line && delta_lines > 0 {
                snap.len_bytes()
            } else {
                snap.position_to_byte(TextPosition::new(target_line, target_col, 0))
            };
            let base = if extend {
                SelectionRange::new(sel.anchor, next)
            } else {
                SelectionRange::cursor(next)
            };
            base.with_preferred_x(Some(target_col as f32))
        });
        self.break_undo_group();
    }

    /// Adds a cursor one line above (`delta = -1`) or below (`delta = 1`) the
    /// primary cursor, matching standard `Cmd/Ctrl+Alt+Up/Down`.
    pub fn add_cursor_vertical(&mut self, delta_lines: isize) {
        let snap = self.rope.snapshot();
        let primary = self.selections.primary();
        let pos = snap.byte_to_position(primary.active);
        let max_line = snap.line_count().saturating_sub(1);
        let target_line = if delta_lines < 0 {
            if pos.line == 0 {
                return;
            }
            pos.line.saturating_sub(delta_lines.unsigned_abs())
        } else {
            if pos.line >= max_line {
                return;
            }
            pos.line.saturating_add(delta_lines as usize).min(max_line)
        };
        let target_byte = snap.position_to_byte(TextPosition::new(target_line, pos.col_utf8, 0));
        self.selections.add(SelectionRange::cursor(target_byte));
        self.break_undo_group();
    }
}

fn normalize_line_endings(text: &str, ending: LineEnding) -> String {
    match ending {
        LineEnding::Lf => {
            if text.contains('\r') {
                text.replace("\r\n", "\n").replace('\r', "\n")
            } else {
                text.to_string()
            }
        }
        LineEnding::CrLf => {
            let mut out = String::with_capacity(text.len());
            let mut chars = text.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '\r' {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    out.push_str("\r\n");
                } else if ch == '\n' {
                    out.push_str("\r\n");
                } else {
                    out.push(ch);
                }
            }
            out
        }
    }
}

fn timeout_exceeded(prev: Option<f64>, cur: Option<f64>, timeout_ms: u64) -> bool {
    if timeout_ms == 0 {
        return false;
    }
    match (prev, cur) {
        (Some(p), Some(c)) => c - p > timeout_ms as f64,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multi_cursor_insert_delete_and_undo() {
        let mut doc = DocumentBuffer::new("foo\nbar\nbaz");
        doc.set_cursor(3);
        doc.add_cursor(7);
        doc.add_cursor(11);

        doc.insert("!");
        assert_eq!(doc.snapshot().to_string(), "foo!\nbar!\nbaz!");
        assert_eq!(doc.selections().len(), 3);

        doc.delete_backward();
        assert_eq!(doc.snapshot().to_string(), "foo\nbar\nbaz");

        doc.undo();
        assert_eq!(doc.snapshot().to_string(), "foo!\nbar!\nbaz!");

        doc.undo();
        assert_eq!(doc.snapshot().to_string(), "foo\nbar\nbaz");

        doc.redo();
        assert_eq!(doc.snapshot().to_string(), "foo!\nbar!\nbaz!");
    }

    #[test]
    fn multi_cursor_line_paste_distribution() {
        let mut doc = DocumentBuffer::new("a\nb\nc");
        doc.set_cursor(1);
        doc.add_cursor(3);
        doc.add_cursor(5);
        doc.insert("1\n2\n3");
        assert_eq!(doc.snapshot().to_string(), "a1\nb2\nc3");
    }

    #[test]
    fn add_next_occurrence_and_replace() {
        let mut doc = DocumentBuffer::new("let x = x + x;");
        doc.set_cursor(4); // on first 'x'
        assert!(doc.add_next_occurrence()); // selects first 'x'
        assert!(doc.add_next_occurrence()); // adds second 'x'
        assert!(doc.add_next_occurrence()); // adds third 'x'
        assert!(!doc.add_next_occurrence()); // none left
        assert_eq!(doc.selections().len(), 3);
        doc.insert("value");
        assert_eq!(doc.snapshot().to_string(), "let value = value + value;");
    }

    #[test]
    fn grouped_typing_undo_and_explicit_transaction() {
        let mut doc = DocumentBuffer::new("");
        doc.insert_with_timestamp("h", Some(10.0));
        doc.insert_with_timestamp("i", Some(20.0));
        assert_eq!(doc.snapshot().to_string(), "hi");
        // Both characters merged into one undo step.
        doc.undo();
        assert_eq!(doc.snapshot().to_string(), "");
        doc.redo();
        assert_eq!(doc.snapshot().to_string(), "hi");

        // Explicit transaction groups disparate edits into one undo step.
        doc.begin_transaction();
        doc.insert(" ");
        doc.insert("world");
        doc.commit_transaction();
        assert_eq!(doc.snapshot().to_string(), "hi world");
        doc.undo();
        assert_eq!(doc.snapshot().to_string(), "hi");
    }

    #[test]
    fn crlf_detection_and_preservation() {
        let mut doc = DocumentBuffer::new("one\r\ntwo");
        assert_eq!(doc.line_ending(), LineEnding::CrLf);
        doc.set_cursor(3);
        doc.insert_newline();
        assert_eq!(doc.snapshot().to_string(), "one\r\n\r\ntwo");
    }

    #[test]
    fn smart_home_toggles_indent_and_col_zero() {
        let mut doc = DocumentBuffer::new("    let x = 1;");
        doc.set_cursor(10);
        doc.move_line_start(false);
        assert_eq!(doc.cursor(), 4);
        doc.move_line_start(false);
        assert_eq!(doc.cursor(), 0);
        doc.move_line_start(false);
        assert_eq!(doc.cursor(), 4);
    }
}
