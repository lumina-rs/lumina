//! The polygon table's rows on the CPU, apart from the GPU buffer that
//! mirrors them.

use super::PolygonData;

/// The 64-bit content hash a row is interned under.
fn content_hash(data: &PolygonData) -> u64 {
    use std::hash::Hasher;
    let mut hasher = crate::hash::FastHasher::default();
    hasher.write(bytemuck::bytes_of(data));
    hasher.finish()
}

/// Whether a table row is in use, and by what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// No live row: a new row may take the id.
    Free,
    /// A row the table keeps.
    Live {
        /// The row's [`content_hash`].
        hash: u64,
        /// The last render call that interned or drew the row.
        last_used: u64,
        /// Added through the public API: kept until unpinned, drawn or not.
        pinned: bool,
    },
}

/// The polygon table's rows on the CPU: what each id holds, and whether
/// anything still needs it.
///
/// Identical rows share an id, so a shape drawn every frame keeps one row
/// instead of adding one per frame. A row lives while the render call interns
/// or draws it, or while it is pinned; when the call ends every other row is
/// freed, and the next new row takes the lowest free id. Nothing is kept for
/// content that may come back, because making a row again costs one 288-byte
/// write, so the table holds one render call's rows plus the pinned ones.
#[derive(Debug)]
pub(super) struct PolygonRows {
    /// The table as the GPU sees it. A freed row keeps its bytes until a new
    /// row takes its id.
    rows: Vec<PolygonData>,
    /// One per row.
    slots: Vec<Slot>,
    /// Content hash → id, for every live row but the default.
    lookup: crate::hash::FastHashMap<u64, u32>,
    /// Freed ids below `rows.len()`, lowest first so the table stays packed.
    free: std::collections::BTreeSet<u32>,
    /// The current render call, which stamps the rows it uses.
    call: u64,
    /// Rows written since the last upload.
    written: Option<std::ops::Range<usize>>,
    /// The most rows the device binds; past it a new row has no id.
    max_rows: usize,
}

impl PolygonRows {
    /// A table holding only the default row, pinned at id 0, that grows to
    /// at most `max_rows` rows.
    pub(super) fn new(max_rows: usize) -> Self {
        Self {
            rows: vec![PolygonData::DEFAULT],
            slots: vec![Slot::Live {
                hash: content_hash(&PolygonData::DEFAULT),
                last_used: 0,
                pinned: true,
            }],
            lookup: crate::hash::FastHashMap::default(),
            free: std::collections::BTreeSet::new(),
            call: 0,
            written: Some(0..1),
            max_rows: max_rows.max(1),
        }
    }

    /// The id of a row holding `data`, live for the current render call and
    /// pinned if `pin`: an identical live row if there is one, otherwise a new
    /// row in the lowest free id or at the end. `None` when a new row is
    /// needed and the table is as long as the device binds, with none free.
    pub(super) fn intern(&mut self, data: PolygonData, pin: bool) -> Option<u32> {
        let hash = content_hash(&data);
        if let Some(&id) = self.lookup.get(&hash)
            && let Some(Slot::Live {
                last_used, pinned, ..
            }) = self.slots.get_mut(id as usize)
            && self
                .rows
                .get(id as usize)
                .is_some_and(|row| bytemuck::bytes_of(row) == bytemuck::bytes_of(&data))
        {
            *last_used = self.call;
            *pinned |= pin;
            return Some(id);
        }

        let index = match self.free.pop_first() {
            Some(id) if (id as usize) < self.rows.len() => id as usize,
            _ if self.rows.len() >= self.max_rows => return None,
            _ => {
                self.rows.push(PolygonData::DEFAULT);
                self.slots.push(Slot::Free);
                self.rows.len() - 1
            }
        };
        if let (Some(row), Some(slot)) = (self.rows.get_mut(index), self.slots.get_mut(index)) {
            *row = data;
            *slot = Slot::Live {
                hash,
                last_used: self.call,
                pinned: pin,
            };
        }
        let id = index as u32;
        // A colliding hash keeps the row it already names; this one is then
        // found by no later intern and only costs a duplicate if it recurs.
        self.lookup.entry(hash).or_insert(id);
        self.written = Some(match self.written.take() {
            Some(range) => range.start.min(index)..range.end.max(index + 1),
            None => index..index + 1,
        });
        Some(id)
    }

    /// Stamps the rows `ids` name as used by the current render call.
    pub(super) fn mark_drawn(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if let Some(Slot::Live { last_used, .. }) = self.slots.get_mut(id as usize) {
                *last_used = self.call;
            }
        }
    }

    /// Ends the current render call: frees every unpinned row it neither
    /// interned nor drew, drops free rows from the end of the table, and
    /// starts the next call.
    pub(super) fn end_call(&mut self) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Slot::Live {
                hash,
                last_used,
                pinned: false,
            } = *slot
                && last_used < self.call
            {
                if self.lookup.get(&hash) == Some(&(index as u32)) {
                    self.lookup.remove(&hash);
                }
                *slot = Slot::Free;
                self.free.insert(index as u32);
            }
        }
        while self.slots.len() > 1 && self.slots.last() == Some(&Slot::Free) {
            self.slots.pop();
            self.rows.pop();
            self.free.remove(&(self.rows.len() as u32));
        }
        self.call += 1;
    }

    /// Unpins every row but the default; each is then kept only while render
    /// calls intern or draw it.
    pub(super) fn unpin_all(&mut self) {
        for slot in self.slots.iter_mut().skip(1) {
            if let Slot::Live { pinned, .. } = slot {
                *pinned = false;
            }
        }
    }

    /// The live row `id` names.
    pub(super) fn get(&self, id: u32) -> Option<&PolygonData> {
        match self.slots.get(id as usize) {
            Some(Slot::Live { .. }) => self.rows.get(id as usize),
            _ => None,
        }
    }

    /// Live rows, the default included.
    pub(super) fn live(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| matches!(slot, Slot::Live { .. }))
            .count()
    }

    /// Takes the rows written since the last call, within the table.
    pub(super) fn take_written(&mut self) -> Option<std::ops::Range<usize>> {
        let range = self.written.take()?;
        let end = range.end.min(self.rows.len());
        (range.start < end).then_some(range.start..end)
    }

    /// The table as the GPU sees it.
    pub(super) fn rows(&self) -> &[PolygonData] {
        &self.rows
    }

    /// Whether rows were written since the last upload.
    pub(super) fn has_written(&self) -> bool {
        self.written.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Shape;

    /// A distinct row per `n`: an arc whose sweep is `n` hundredths of a turn.
    /// The row `data` interns to, in a table with room for it.
    fn held(rows: &mut PolygonRows, data: PolygonData, pin: bool) -> u32 {
        rows.intern(data, pin).expect("a table with room")
    }

    fn arc(n: u32) -> PolygonData {
        PolygonData::from_shape(&Shape::progress_ring(n as f32 / 100.0)).unwrap()
    }

    fn same(a: &PolygonData, b: &PolygonData) -> bool {
        bytemuck::bytes_of(a) == bytemuck::bytes_of(b)
    }

    #[test]
    fn a_shape_registered_every_call_keeps_one_row() {
        let mut rows = PolygonRows::new(usize::MAX);
        let id = held(&mut rows, arc(30), false);
        rows.end_call();
        for _ in 0..100 {
            assert_eq!(held(&mut rows, arc(30), false), id);
            rows.end_call();
        }
        assert_eq!(rows.live(), 2, "the default and the arc");
        assert_eq!(rows.rows.len(), 2);
    }

    /// An animated shape registers a new row every call; the row the last
    /// call drew is freed and the next one takes its id, so the table stays
    /// at the rows one call uses.
    #[test]
    fn an_animated_shape_keeps_the_table_at_one_calls_rows() {
        let mut rows = PolygonRows::new(usize::MAX);
        for n in 0..1000 {
            let id = held(&mut rows, arc(n % 100 + 1), false);
            assert!(id <= 2, "call {n} took id {id}");
            rows.end_call();
            assert!(
                rows.rows.len() <= 3,
                "call {n} left {} rows",
                rows.rows.len()
            );
        }
    }

    #[test]
    fn a_row_drawn_without_being_registered_again_is_kept() {
        let mut rows = PolygonRows::new(usize::MAX);
        let id = held(&mut rows, arc(30), false);
        rows.end_call();
        for n in 0..10 {
            held(&mut rows, arc(n + 40), false);
            rows.mark_drawn([id]);
            rows.end_call();
        }
        assert!(rows.get(id).is_some_and(|row| same(row, &arc(30))));
    }

    #[test]
    fn a_row_a_call_neither_registers_nor_draws_is_freed_and_its_id_reused() {
        let mut rows = PolygonRows::new(usize::MAX);
        let first = held(&mut rows, arc(30), false);
        let second = held(&mut rows, arc(40), false);
        rows.end_call();
        held(&mut rows, arc(40), false);
        rows.end_call();
        assert!(rows.get(first).is_none(), "the arc no call drew is freed");

        let next = held(&mut rows, arc(50), false);
        assert_eq!(next, first, "the lowest free id is taken first");
        assert!(rows.get(next).is_some_and(|row| same(row, &arc(50))));
        assert!(rows.get(second).is_some_and(|row| same(row, &arc(40))));
    }

    #[test]
    fn free_rows_at_the_end_of_the_table_are_dropped() {
        let mut rows = PolygonRows::new(usize::MAX);
        held(&mut rows, arc(30), false);
        held(&mut rows, arc(40), false);
        rows.end_call();
        rows.end_call();
        assert_eq!(rows.rows.len(), 1, "only the default is left");
        assert!(rows.free.is_empty());
        assert_eq!(held(&mut rows, arc(50), false), 1);
    }

    #[test]
    fn a_pinned_row_outlives_calls_that_neither_register_nor_draw_it() {
        let mut rows = PolygonRows::new(usize::MAX);
        let id = held(&mut rows, arc(30), true);
        for _ in 0..10 {
            rows.end_call();
        }
        assert!(rows.get(id).is_some());

        rows.unpin_all();
        rows.end_call();
        assert!(
            rows.get(id).is_none(),
            "unpinned, it lives only while drawn"
        );
        assert!(rows.get(0).is_some(), "the default stays");
    }

    #[test]
    fn a_registered_shape_resolves_to_the_pinned_row_of_the_same_shape() {
        let mut rows = PolygonRows::new(usize::MAX);
        let pinned = held(&mut rows, arc(30), true);
        assert_eq!(held(&mut rows, arc(30), false), pinned);
        rows.end_call();
        rows.end_call();
        assert!(
            rows.get(pinned).is_some(),
            "registering it did not unpin it"
        );

        let registered = held(&mut rows, arc(40), false);
        assert_eq!(
            held(&mut rows, arc(40), true),
            registered,
            "pinning finds it"
        );
        rows.end_call();
        rows.end_call();
        assert!(rows.get(registered).is_some(), "and keeps it");
    }

    #[test]
    fn only_rows_written_since_the_last_upload_are_uploaded() {
        let mut rows = PolygonRows::new(usize::MAX);
        assert_eq!(rows.take_written(), Some(0..1), "the default, once");
        assert_eq!(rows.take_written(), None);

        held(&mut rows, arc(30), false);
        held(&mut rows, arc(40), false);
        assert_eq!(rows.take_written(), Some(1..3));
        rows.end_call();

        held(&mut rows, arc(30), false);
        held(&mut rows, arc(40), false);
        assert_eq!(
            rows.take_written(),
            None,
            "rows the table holds are not rewritten"
        );
    }

    #[test]
    fn rows_written_and_then_dropped_from_the_end_are_not_uploaded() {
        let mut rows = PolygonRows::new(usize::MAX);
        rows.take_written();
        held(&mut rows, arc(30), false);
        rows.end_call();
        rows.end_call();
        assert_eq!(rows.take_written(), None);
    }

    /// A table as long as the device binds gives a new row no id, until a
    /// render call frees one; a row it holds is still found.
    #[test]
    fn a_full_table_has_no_row_for_new_content_until_one_is_freed() {
        let mut rows = PolygonRows::new(3);
        let (first, second) = (
            held(&mut rows, arc(30), false),
            held(&mut rows, arc(40), false),
        );
        assert_eq!(rows.intern(arc(50), false), None);
        assert_eq!(rows.intern(arc(30), false), Some(first));
        rows.end_call();

        held(&mut rows, arc(30), false);
        rows.end_call();
        assert_eq!(rows.intern(arc(50), false), Some(second), "the freed id");
    }
}
