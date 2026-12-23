//! Normalized, non-overlapping multi-cursor selection sets.
//!
//! [`SelectionSet`] maintains one or more [`SelectionRange`] entries sorted by
//! document byte offset with a designated primary cursor (used for IME,
//! AccessKit, and scroll-to-caret anchoring).

use std::ops::Range;

use super::rope::EditDelta;

/// A single directed cursor or selection in document UTF-8 byte coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SelectionRange {
    /// Fixed end of the selection (where the selection started).
    pub anchor: usize,
    /// Moving end of the selection (where the caret sits).
    pub active: usize,
    /// Optional preferred visual x-offset (logical px, stored as `f32::to_bits`)
    /// preserved across vertical `Up`/`Down` movement.
    preferred_x_bits: Option<u32>,
}

impl SelectionRange {
    /// Creates a collapsed cursor at `byte_offset`.
    #[inline]
    pub const fn cursor(byte_offset: usize) -> Self {
        Self {
            anchor: byte_offset,
            active: byte_offset,
            preferred_x_bits: None,
        }
    }

    /// Creates a directed selection from `anchor` to `active`.
    #[inline]
    pub const fn new(anchor: usize, active: usize) -> Self {
        Self {
            anchor,
            active,
            preferred_x_bits: None,
        }
    }

    /// Returns a copy carrying `preferred_x` (logical px) for vertical motion.
    #[inline]
    pub fn with_preferred_x(mut self, x: Option<f32>) -> Self {
        self.preferred_x_bits = x.filter(|v| v.is_finite()).map(f32::to_bits);
        self
    }

    /// Returns the stored preferred visual x-offset, if any.
    #[inline]
    pub fn preferred_x(&self) -> Option<f32> {
        self.preferred_x_bits.map(f32::from_bits)
    }

    /// Returns the lower byte offset of the range.
    #[inline]
    pub const fn start(&self) -> usize {
        if self.anchor <= self.active {
            self.anchor
        } else {
            self.active
        }
    }

    /// Returns the upper byte offset of the range.
    #[inline]
    pub const fn end(&self) -> usize {
        if self.anchor >= self.active {
            self.anchor
        } else {
            self.active
        }
    }

    /// Returns `true` when this selection is a collapsed caret (`anchor == active`).
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.anchor == self.active
    }

    /// Returns `true` when `active < anchor`.
    #[inline]
    pub const fn is_reversed(&self) -> bool {
        self.active < self.anchor
    }

    /// Returns the normalized `start..end` byte range.
    #[inline]
    pub const fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    /// Clamps both endpoints to `max_byte`.
    #[inline]
    pub fn clamped(self, max_byte: usize) -> Self {
        Self {
            anchor: self.anchor.min(max_byte),
            active: self.active.min(max_byte),
            preferred_x_bits: self.preferred_x_bits,
        }
    }
}

/// Ordered, non-overlapping collection of one or more [`SelectionRange`]s.
///
/// Invariants maintained by every mutating method:
/// - `ranges` is never empty (`len() >= 1`).
/// - `ranges` is strictly sorted by `(start(), end())` with no overlaps;
///   adjacent carets at identical offsets merge into one.
/// - `primary_index < ranges.len()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectionSet {
    ranges: Vec<SelectionRange>,
    primary_index: usize,
}

impl Default for SelectionSet {
    fn default() -> Self {
        Self::caret(0)
    }
}

impl SelectionSet {
    /// Creates a selection set with a single collapsed caret at `byte_offset`.
    pub fn caret(byte_offset: usize) -> Self {
        Self {
            ranges: vec![SelectionRange::cursor(byte_offset)],
            primary_index: 0,
        }
    }

    /// Creates a selection set containing a single [`SelectionRange`].
    pub fn single(range: SelectionRange) -> Self {
        Self {
            ranges: vec![range],
            primary_index: 0,
        }
    }

    /// Creates a normalized selection set from an iterator of ranges, selecting
    /// `primary_index` (clamped if needed) as the primary cursor.
    pub fn from_ranges(
        ranges: impl IntoIterator<Item = SelectionRange>,
        primary_index: usize,
    ) -> Self {
        let collected: Vec<SelectionRange> = ranges.into_iter().collect();
        if collected.is_empty() {
            return Self::caret(0);
        }
        let clamped_primary = primary_index.min(collected.len() - 1);
        let mut set = Self {
            ranges: collected,
            primary_index: clamped_primary,
        };
        set.normalize();
        set
    }

    /// Returns all selections in ascending document byte order.
    #[inline]
    pub fn ranges(&self) -> &[SelectionRange] {
        &self.ranges
    }

    /// Returns the number of active cursors/selections (always `>= 1`).
    #[inline]
    pub fn len(&self) -> usize {
        self.ranges.len()
    }

    /// Always `false` since a `SelectionSet` always holds at least one cursor.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Returns `true` when more than one cursor is active.
    #[inline]
    pub fn is_multi(&self) -> bool {
        self.ranges.len() > 1
    }

    /// Returns the index of the primary selection within [`ranges`](Self::ranges).
    #[inline]
    pub fn primary_index(&self) -> usize {
        self.primary_index
    }

    /// Returns the primary selection.
    #[inline]
    pub fn primary(&self) -> SelectionRange {
        self.ranges
            .get(self.primary_index)
            .copied()
            .unwrap_or_default()
    }

    /// Replaces the selection set with a single selection.
    pub fn set_single(&mut self, range: SelectionRange) {
        self.ranges.clear();
        self.ranges.push(range);
        self.primary_index = 0;
    }

    /// Adds a new selection and makes it the primary cursor, merging if it
    /// overlaps an existing selection.
    pub fn add(&mut self, range: SelectionRange) {
        self.ranges.push(range);
        self.primary_index = self.ranges.len() - 1;
        self.normalize();
    }

    /// Collapses all cursors down to just the primary cursor.
    pub fn collapse_to_primary(&mut self) {
        let primary = self.primary();
        self.ranges.clear();
        self.ranges.push(primary);
        self.primary_index = 0;
    }

    /// Transforms every selection with `f` and re-normalizes (sorting and
    /// merging any newly overlapping ranges).
    pub fn transform(&mut self, mut f: impl FnMut(SelectionRange) -> SelectionRange) {
        for r in &mut self.ranges {
            *r = f(*r);
        }
        self.normalize();
    }

    /// Clamps every selection endpoint to `max_byte` and re-normalizes.
    pub fn clamp(&mut self, max_byte: usize) {
        self.transform(|r| r.clamped(max_byte));
    }

    /// Adjusts all selections for a sequence of edits applied in order.
    pub fn map_through_deltas(&mut self, deltas: &[EditDelta]) {
        for delta in deltas {
            for r in &mut self.ranges {
                r.anchor = map_offset_through_delta(r.anchor, delta);
                r.active = map_offset_through_delta(r.active, delta);
            }
        }
        self.normalize();
    }

    /// Sorts ranges by start offset and merges overlapping selections while
    /// tracking the primary selection index.
    pub fn normalize(&mut self) {
        if self.ranges.is_empty() {
            self.ranges.push(SelectionRange::cursor(0));
            self.primary_index = 0;
            return;
        }
        let primary_idx = self.primary_index.min(self.ranges.len() - 1);
        let mut tagged: Vec<(SelectionRange, bool)> = self
            .ranges
            .iter()
            .enumerate()
            .map(|(i, &r)| (r, i == primary_idx))
            .collect();

        tagged.sort_by_key(|(r, _)| (r.start(), r.end()));

        let mut merged: Vec<(SelectionRange, bool)> = Vec::with_capacity(tagged.len());
        for (cur, is_primary) in tagged {
            if let Some((prev, prev_primary)) = merged.last_mut() {
                let overlaps = if prev.is_empty() && cur.is_empty() {
                    prev.start() == cur.start()
                } else {
                    cur.start() < prev.end()
                        || (cur.is_empty() && cur.start() == prev.end())
                        || (prev.is_empty() && prev.end() == cur.start())
                };
                if overlaps {
                    let lo = prev.start().min(cur.start());
                    let hi = prev.end().max(cur.end());
                    let reversed = if is_primary {
                        cur.is_reversed()
                    } else {
                        prev.is_reversed()
                    };
                    *prev = if reversed {
                        SelectionRange::new(hi, lo)
                    } else {
                        SelectionRange::new(lo, hi)
                    };
                    *prev_primary |= is_primary;
                    continue;
                }
            }
            merged.push((cur, is_primary));
        }

        self.ranges.clear();
        self.primary_index = 0;
        for (i, (r, is_primary)) in merged.into_iter().enumerate() {
            self.ranges.push(r);
            if is_primary {
                self.primary_index = i;
            }
        }
    }
}

fn map_offset_through_delta(offset: usize, delta: &EditDelta) -> usize {
    if offset <= delta.start_byte {
        offset
    } else if offset <= delta.old_end_byte {
        delta.new_end_byte
    } else {
        offset - (delta.old_end_byte - delta.start_byte) + (delta.new_end_byte - delta.start_byte)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_ranges_merge_and_preserve_primary() {
        let mut set = SelectionSet::single(SelectionRange::new(10, 20));
        set.add(SelectionRange::new(15, 25));
        assert_eq!(set.len(), 1);
        assert_eq!(set.primary(), SelectionRange::new(10, 25));

        set.add(SelectionRange::cursor(2));
        assert_eq!(set.len(), 2);
        assert_eq!(set.primary_index(), 0);
        assert_eq!(set.primary(), SelectionRange::cursor(2));
        assert_eq!(set.ranges()[1], SelectionRange::new(10, 25));
    }

    #[test]
    fn duplicate_carets_deduplicate() {
        let mut set = SelectionSet::caret(5);
        set.add(SelectionRange::cursor(5));
        assert_eq!(set.len(), 1);
        assert_eq!(set.primary(), SelectionRange::cursor(5));
    }
}
