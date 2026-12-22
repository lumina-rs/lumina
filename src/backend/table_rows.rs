//! A GPU table's rows on the CPU, apart from the GPU buffer that mirrors
//! them: the polygon, material and gradient tables.
//!
//! Identical rows share an id, so content drawn every frame keeps one row
//! instead of adding one per frame. A row lives while the render call interns
//! or draws it, or while it is pinned; when the call ends every other row is
//! freed, and the next new row takes the lowest free id. Nothing is kept for
//! content that may come back, because making a row again costs one row's
//! write, so a table holds one render call's rows plus the pinned ones.

/// A row of a table: content the table interns.
pub(crate) trait TableRow: Clone {
    /// The key a row is interned under; rows alike in content share it.
    fn key(&self) -> u64;

    /// Whether two rows hold the same content: what a shared key is checked
    /// against, since two contents may hash alike.
    fn same(&self, other: &Self) -> bool;
}

/// Whether a table row is in use, and by what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// No live row: a new row may take the id.
    Free,
    /// A row the table keeps.
    Live {
        /// The key it is interned under; `None` for a row added without
        /// interning, which no later content resolves to.
        key: Option<u64>,
        /// The last render call that interned or drew the row.
        last_used: u64,
        /// Added through a public API: kept until unpinned, drawn or not.
        pinned: bool,
    },
}

/// A table's rows on the CPU: what each id holds, and whether anything still
/// needs it.
#[derive(Debug)]
pub(crate) struct TableRows<T> {
    /// The table as the GPU sees it. A freed row keeps its content until a
    /// new row takes its id.
    rows: Vec<T>,
    /// One per row.
    slots: Vec<Slot>,
    /// Key → id, for every interned live row but the default.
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

impl<T: TableRow> TableRows<T> {
    /// A table holding only `default`, pinned at id 0, that grows to at most
    /// `max_rows` rows.
    pub(crate) fn new(default: T, max_rows: usize) -> Self {
        Self {
            slots: vec![Slot::Live {
                key: Some(default.key()),
                last_used: 0,
                pinned: true,
            }],
            rows: vec![default],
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
    pub(crate) fn intern(&mut self, data: T, pin: bool) -> Option<u32> {
        let key = data.key();
        if let Some(id) = self.find_and_touch_keyed(&data, key, pin) {
            return Some(id);
        }
        self.insert_keyed(data, key, pin)
    }

    /// Looks up a live row matching `data` under pre-computed `key`, bumping
    /// its liveness timestamp and pin flag on hit without cloning `data`.
    pub(crate) fn find_and_touch_keyed(&mut self, data: &T, key: u64, pin: bool) -> Option<u32> {
        let id = self.find_keyed(data, key)?;
        if let Some(Slot::Live {
            last_used, pinned, ..
        }) = self.slots.get_mut(id as usize)
        {
            *last_used = self.call;
            *pinned |= pin;
            return Some(id);
        }
        None
    }

    /// Inserts a new row under pre-computed `key` (caller already checked
    /// [`find_and_touch_keyed`](Self::find_and_touch_keyed)).
    pub(crate) fn insert_keyed(&mut self, data: T, key: u64, pin: bool) -> Option<u32> {
        let id = self.insert(data, Some(key), pin)?;
        // A colliding key keeps the row it already names; this one is then
        // found by no later intern and only costs a duplicate if it recurs.
        self.lookup.entry(key).or_insert(id);
        Some(id)
    }

    /// The live row holding `data`, if the table interned one.
    pub(crate) fn find(&self, data: &T) -> Option<u32> {
        self.find_keyed(data, data.key())
    }

    fn find_keyed(&self, data: &T, key: u64) -> Option<u32> {
        let &id = self.lookup.get(&key)?;
        let live = matches!(self.slots.get(id as usize), Some(Slot::Live { .. }));
        (live && self.rows.get(id as usize).is_some_and(|row| row.same(data))).then_some(id)
    }

    /// A new row holding `data` that no later content resolves to, live for
    /// the current render call and pinned if `pin`, for content updated in
    /// place ([`set`](Self::set)). `None` as for [`intern`](Self::intern).
    pub(crate) fn insert_unique(&mut self, data: T, pin: bool) -> Option<u32> {
        self.insert(data, None, pin)
    }

    fn insert(&mut self, data: T, key: Option<u64>, pin: bool) -> Option<u32> {
        let index = match self.free.pop_first() {
            Some(id) if (id as usize) < self.rows.len() => id as usize,
            _ if self.rows.len() >= self.max_rows => return None,
            _ => {
                self.rows.push(data.clone());
                self.slots.push(Slot::Free);
                self.rows.len() - 1
            }
        };
        if let (Some(row), Some(slot)) = (self.rows.get_mut(index), self.slots.get_mut(index)) {
            *row = data;
            *slot = Slot::Live {
                key,
                last_used: self.call,
                pinned: pin,
            };
        }
        self.touch(index as u32);
        Some(index as u32)
    }

    /// Replaces the content of live row `id`, which keeps its id and its
    /// pin; it is found by no later intern. Returns whether `id` is live.
    pub(crate) fn set(&mut self, id: u32, data: T) -> bool {
        let Some(Slot::Live { key, .. }) = self.slots.get_mut(id as usize) else {
            return false;
        };
        if let Some(old) = key.take()
            && self.lookup.get(&old) == Some(&id)
        {
            self.lookup.remove(&old);
        }
        if let Some(row) = self.rows.get_mut(id as usize) {
            *row = data;
        }
        self.touch(id);
        true
    }

    /// Marks row `id` for the next upload, as after a write.
    pub(crate) fn touch(&mut self, id: u32) {
        let index = id as usize;
        self.written = Some(match self.written.take() {
            Some(range) => range.start.min(index)..range.end.max(index + 1),
            None => index..index + 1,
        });
    }

    /// Stamps the rows `ids` name as used by the current render call.
    pub(crate) fn mark_drawn(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if let Some(Slot::Live { last_used, .. }) = self.slots.get_mut(id as usize) {
                *last_used = self.call;
            }
        }
    }

    /// Ends the current render call: frees every unpinned row it neither
    /// interned nor drew, handing each to `freed` first, drops free rows from
    /// the end of the table, and starts the next call.
    pub(crate) fn end_call(&mut self, mut freed: impl FnMut(&T)) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if let Slot::Live {
                key,
                last_used,
                pinned: false,
            } = *slot
                && last_used < self.call
            {
                if let Some(key) = key
                    && self.lookup.get(&key) == Some(&(index as u32))
                {
                    self.lookup.remove(&key);
                }
                if let Some(row) = self.rows.get(index) {
                    freed(row);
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
    pub(crate) fn unpin_all(&mut self) {
        for slot in self.slots.iter_mut().skip(1) {
            if let Slot::Live { pinned, .. } = slot {
                *pinned = false;
            }
        }
    }

    /// The live row `id` names.
    pub(crate) fn get(&self, id: u32) -> Option<&T> {
        match self.slots.get(id as usize) {
            Some(Slot::Live { .. }) => self.rows.get(id as usize),
            _ => None,
        }
    }

    /// Content hash of the live row `id` names, using the cached interning key
    /// when available and computing `T::key` on the fly for in-place rows.
    pub(crate) fn content_key(&self, id: u32) -> Option<u64> {
        match self.slots.get(id as usize)? {
            Slot::Live { key: Some(k), .. } => Some(*k),
            Slot::Live { key: None, .. } => self.rows.get(id as usize).map(T::key),
            Slot::Free => None,
        }
    }

    /// Every live row, the default included, with its id.
    pub(crate) fn live_rows(&self) -> impl Iterator<Item = (u32, &T)> + '_ {
        self.rows
            .iter()
            .zip(&self.slots)
            .enumerate()
            .filter(|(_, (_, slot))| matches!(slot, Slot::Live { .. }))
            .map(|(id, (row, _))| (id as u32, row))
    }

    /// Live rows, the default included.
    pub(crate) fn live(&self) -> usize {
        self.slots
            .iter()
            .filter(|slot| matches!(slot, Slot::Live { .. }))
            .count()
    }

    /// Takes the rows written since the last call, within the table.
    pub(crate) fn take_written(&mut self) -> Option<std::ops::Range<usize>> {
        let range = self.written.take()?;
        let end = range.end.min(self.rows.len());
        (range.start < end).then_some(range.start..end)
    }

    /// The table as the GPU sees it.
    pub(crate) fn rows(&self) -> &[T] {
        &self.rows
    }

    /// Whether rows were written since the last upload.
    pub(crate) fn has_written(&self) -> bool {
        self.written.is_some()
    }

    /// The most rows the table holds: what the device binds.
    pub(crate) fn max_rows(&self) -> usize {
        self.max_rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Shape;
    use crate::backend::PolygonData;

    type PolygonRows = TableRows<PolygonData>;

    fn table(max_rows: usize) -> PolygonRows {
        TableRows::new(PolygonData::default(), max_rows)
    }

    /// A distinct row per `n`: an arc whose sweep is `n` hundredths of a turn.
    fn arc(n: u32) -> PolygonData {
        PolygonData::from_shape(&Shape::progress_ring(n as f32 / 100.0)).unwrap()
    }

    /// The row `data` interns to, in a table with room for it.
    fn held(rows: &mut PolygonRows, data: PolygonData, pin: bool) -> u32 {
        rows.intern(data, pin).expect("a table with room")
    }

    #[test]
    fn a_shape_registered_every_call_keeps_one_row() {
        let mut rows = table(usize::MAX);
        let id = held(&mut rows, arc(30), false);
        rows.end_call(|_| {});
        for _ in 0..100 {
            assert_eq!(held(&mut rows, arc(30), false), id);
            rows.end_call(|_| {});
        }
        assert_eq!(rows.live(), 2, "the default and the arc");
        assert_eq!(rows.rows.len(), 2);
    }

    /// An animated shape registers a new row every call; the row the last
    /// call drew is freed and the next one takes its id, so the table stays
    /// at the rows one call uses.
    #[test]
    fn an_animated_shape_keeps_the_table_at_one_calls_rows() {
        let mut rows = table(usize::MAX);
        for n in 0..1000 {
            let id = held(&mut rows, arc(n % 100 + 1), false);
            assert!(id <= 2, "call {n} took id {id}");
            rows.end_call(|_| {});
            assert!(
                rows.rows.len() <= 3,
                "call {n} left {} rows",
                rows.rows.len()
            );
        }
    }

    #[test]
    fn a_row_drawn_without_being_registered_again_is_kept() {
        let mut rows = table(usize::MAX);
        let id = held(&mut rows, arc(30), false);
        rows.end_call(|_| {});
        for n in 0..10 {
            held(&mut rows, arc(n + 40), false);
            rows.mark_drawn([id]);
            rows.end_call(|_| {});
        }
        assert!(rows.get(id).is_some_and(|row| row.same(&arc(30))));
    }

    #[test]
    fn a_row_a_call_neither_registers_nor_draws_is_freed_and_its_id_reused() {
        let mut rows = table(usize::MAX);
        let first = held(&mut rows, arc(30), false);
        let second = held(&mut rows, arc(40), false);
        let mut freed = Vec::new();
        rows.end_call(|row| freed.push(row.clone()));
        assert!(freed.is_empty(), "both were registered");
        held(&mut rows, arc(40), false);
        rows.end_call(|row| freed.push(row.clone()));
        assert!(
            freed.len() == 1 && freed[0].same(&arc(30)),
            "the arc of 30 was not"
        );
        assert!(rows.get(first).is_none(), "the arc no call drew is freed");

        let next = held(&mut rows, arc(50), false);
        assert_eq!(next, first, "the lowest free id is taken first");
        assert!(rows.get(next).is_some_and(|row| row.same(&arc(50))));
        assert!(rows.get(second).is_some_and(|row| row.same(&arc(40))));
    }

    #[test]
    fn free_rows_at_the_end_of_the_table_are_dropped() {
        let mut rows = table(usize::MAX);
        held(&mut rows, arc(30), false);
        held(&mut rows, arc(40), false);
        rows.end_call(|_| {});
        rows.end_call(|_| {});
        assert_eq!(rows.rows.len(), 1, "only the default is left");
        assert!(rows.free.is_empty());
        assert_eq!(held(&mut rows, arc(50), false), 1);
    }

    #[test]
    fn a_pinned_row_outlives_calls_that_neither_register_nor_draw_it() {
        let mut rows = table(usize::MAX);
        let id = held(&mut rows, arc(30), true);
        for _ in 0..10 {
            rows.end_call(|_| {});
        }
        assert!(rows.get(id).is_some());

        rows.unpin_all();
        rows.end_call(|_| {});
        assert!(
            rows.get(id).is_none(),
            "unpinned, it lives only while drawn"
        );
        assert!(rows.get(0).is_some(), "the default stays");
    }

    #[test]
    fn a_registered_shape_resolves_to_the_pinned_row_of_the_same_shape() {
        let mut rows = table(usize::MAX);
        let pinned = held(&mut rows, arc(30), true);
        assert_eq!(held(&mut rows, arc(30), false), pinned);
        rows.end_call(|_| {});
        rows.end_call(|_| {});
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
        rows.end_call(|_| {});
        rows.end_call(|_| {});
        assert!(rows.get(registered).is_some(), "and keeps it");
    }

    #[test]
    fn only_rows_written_since_the_last_upload_are_uploaded() {
        let mut rows = table(usize::MAX);
        assert_eq!(rows.take_written(), Some(0..1), "the default, once");
        assert_eq!(rows.take_written(), None);

        held(&mut rows, arc(30), false);
        held(&mut rows, arc(40), false);
        assert_eq!(rows.take_written(), Some(1..3));
        rows.end_call(|_| {});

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
        let mut rows = table(usize::MAX);
        rows.take_written();
        held(&mut rows, arc(30), false);
        rows.end_call(|_| {});
        rows.end_call(|_| {});
        assert_eq!(rows.take_written(), None);
    }

    /// A table as long as the device binds gives a new row no id, until a
    /// render call frees one; a row it holds is still found.
    #[test]
    fn a_full_table_has_no_row_for_new_content_until_one_is_freed() {
        let mut rows = table(3);
        let (first, second) = (
            held(&mut rows, arc(30), false),
            held(&mut rows, arc(40), false),
        );
        assert_eq!(rows.intern(arc(50), false), None);
        assert_eq!(rows.intern(arc(30), false), Some(first));
        rows.end_call(|_| {});

        held(&mut rows, arc(30), false);
        rows.end_call(|_| {});
        assert_eq!(rows.intern(arc(50), false), Some(second), "the freed id");
    }

    /// A unique row is never found by interning its content, and set in
    /// place it keeps its id; a set interned row is found no more.
    #[test]
    fn unique_and_set_rows_keep_their_ids_and_leave_interning() {
        let mut rows = table(usize::MAX);
        let unique = rows.insert_unique(arc(30), true).expect("room");
        assert_eq!(rows.find(&arc(30)), None, "a unique row is not found");
        let interned = held(&mut rows, arc(30), false);
        assert_ne!(unique, interned);
        assert_eq!(rows.find(&arc(30)), Some(interned));

        assert!(rows.set(unique, arc(60)));
        assert!(rows.get(unique).is_some_and(|row| row.same(&arc(60))));
        assert!(rows.set(interned, arc(70)));
        assert_ne!(held(&mut rows, arc(30), false), interned);
        assert!(!rows.set(99, arc(80)), "no such row");
    }

    #[test]
    fn live_rows_are_listed_with_their_ids() {
        let mut rows = table(usize::MAX);
        held(&mut rows, arc(30), false);
        let kept = held(&mut rows, arc(40), true);
        rows.end_call(|_| {});
        rows.end_call(|_| {});
        let ids: Vec<u32> = rows.live_rows().map(|(id, _)| id).collect();
        assert_eq!(ids, [0, kept]);
    }
}
