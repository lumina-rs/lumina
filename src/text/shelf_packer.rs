//! Shelf packing for the glyph atlases, apart from their textures.
//!
//! A packer places glyph rectangles in rows ("shelves") across a square
//! `side` texels wide, and finds each again by key. It is the cache policy of
//! both atlases, kept free of the GPU so it can be tested here:
//!
//! - **Growth.** A glyph that fits nowhere doubles the square, up to its
//!   maximum. Placements are texel positions, so growth moves none of them.
//! - **Frames.** A frame runs from one [`end_frame`](PagedShelfPacker::end_frame)
//!   to the next. A glyph looked up, placed or [kept](PagedShelfPacker::keep) in a
//!   frame pins its shelf until the frame ends: the frame's draws are recorded
//!   but not yet submitted, and a texel write lands before them.
//! - **Eviction.** At its maximum, the packer frees whole shelves the frame
//!   has not used, least recently used first, until the glyph fits.
//! - **Refusals.** A glyph is refused only when the frame's own glyphs fill the
//!   largest square, or it is larger than the square. Its size is remembered
//!   while frames keep asking for it, so [`refuses`](PagedShelfPacker::refuses)
//!   answers the next request without the glyph's texels being made again.
//!
//! Every glyph has `padding` blank texels on all four sides, the square's edges
//! included: a sampler clamps to the texture's edge, so a glyph touching it
//! would read its own edge texels again past them. Texels nothing occupies are
//! blank — a new texture is zeroed, and the rows of an evicted shelf are
//! [handed back](PagedShelfPacker::take_freed_rows) for the atlas to clear — so a
//! glyph's padding samples as nothing, wherever it lands.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use super::atlas::{AtlasStats, GlyphLocation, grown_size};

/// Number of frames a recently used shelf stays protected ("hot") from
/// eviction before spilling to a new atlas page (when page budget allows).
///
/// Matches [`MAX_IDLE_FRAMES`](crate::compositor::MAX_IDLE_FRAMES) (4 frames):
/// spans double/triple-buffered frames in flight plus one frame of transient
/// UI flicker so competing glyphs spill cleanly instead of thrashing, while
/// shelves untouched for 4+ frames are reclaimed on existing pages before
/// allocating a new GPU texture layer.
pub(crate) const HOT_SHELF_GRACE_FRAMES: u64 = 4;

/// Consecutive idle frames after which trailing spill pages (`page > 0`) are
/// released and compacted out of the backing `texture_2d_array`.
///
/// Matches `IDLE_SCROLL_CACHE_FRAMES` / `IDLE_BLUR_POOL_FRAMES` (300 frames ≈
/// 2.5 s at 120 Hz / 5 s at 60 Hz), keeping spill pages warm across transient
/// document scrolls or tab switches while deterministically reclaiming GPU
/// memory once peak text pressure subsides. Page 0 always stays resident.
pub(crate) const IDLE_ATLAS_PAGE_FRAMES: u64 = 300;

/// A row of glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shelf {
    /// Top edge, in texels.
    y: u32,
    /// Height in texels, padding included.
    height: u32,
    /// Where the next glyph starts; 0 on a shelf that holds none.
    x_cursor: u32,
    /// The last frame that used a glyph on this shelf.
    last_used: u64,
    /// The last frame that pinned the whole shelf via [`ShelfPacker::keep`]
    /// (cached instance runs do not name individual keys, so a kept shelf is
    /// never reclaimed mid-frame).
    kept_frame: Option<u64>,
}

impl Shelf {
    fn is_empty(&self) -> bool {
        self.x_cursor == 0
    }
}

struct Entry<V> {
    location: GlyphLocation,
    value: V,
    /// The last frame that inserted or looked up this entry.
    last_used: u64,
}

/// No room for a glyph: the glyphs the current frame uses fill the largest
/// square, or the glyph is larger than it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Full;

/// A glyph that was asked for and had no room.
#[derive(Debug, Clone, Copy)]
struct Refusal {
    width: u32,
    height: u32,
    /// The last frame that asked for the glyph and found no room.
    frame: u64,
}

/// The shelves a run's glyphs sit on, by `(page, top_y)`: what drawing the run
/// again from cached placements must [keep](PagedShelfPacker::keep) resident.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AtlasRows(Vec<(u32, u32)>);

impl AtlasRows {
    /// The `(page, y)` rows under glyph rectangles `(page, [x0, y0, x1, y1])`,
    /// in texels.
    ///
    /// Every glyph on a shelf is placed at the shelf's top edge, so `(page, y0)`
    /// uniquely names the shelf.
    pub(crate) fn of(rects: impl IntoIterator<Item = (u32, [f32; 4])>) -> Self {
        let mut rows: Vec<(u32, u32)> = rects
            .into_iter()
            .map(|(page, rect)| (page, rect[1] as u32))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        Self(rows)
    }
}

/// Places glyphs in shelves on a single square page and decides what to grow
/// and what to evict; the atlas (via [`PagedShelfPacker`]) owns the GPU
/// texels. See the [module docs](self).
pub(crate) struct ShelfPacker<K, V> {
    page: u32,
    side: u32,
    max_side: u32,
    /// Texels between neighbouring glyphs, and between a glyph and the
    /// square's edges, so sampling one never reads the next or, through the
    /// sampler's clamp to the edge, itself again. Each glyph's padding lies
    /// to its right and below it; a band of it runs along the top and left
    /// edges for the first shelf and the first column.
    padding: u32,
    /// Ordered by `y`: shelves are added at the bottom, and splits and merges
    /// keep the order.
    shelves: Vec<Shelf>,
    entries: HashMap<K, Entry<V>>,
    /// Glyphs refused, each kept while every frame asks for it.
    refused: HashMap<K, Refusal>,
    /// Rows of evicted shelves the atlas has not cleared yet.
    freed_rows: Vec<Range<u32>>,
    /// Individual glyph rectangles reclaimed from pinned shelves that the atlas
    /// has not cleared yet.
    freed_rects: Vec<GlyphLocation>,
    frame: u64,
    texels_used: u64,
    generation: u64,
    growth_events: u32,
    eviction_events: u32,
    glyphs_evicted_total: u64,
}

impl<K: Eq + Hash, V> ShelfPacker<K, V> {
    /// An empty square `side` texels wide on page 0 that may grow to
    /// `max_side`, with `padding` texels around every glyph.
    #[cfg(test)]
    pub(crate) fn new(side: u32, max_side: u32, padding: u32) -> Self {
        Self::new_on_page(side, max_side, padding, 0)
    }

    /// An empty square `side` texels wide on array layer `page`.
    pub(crate) fn new_on_page(side: u32, max_side: u32, padding: u32, page: u32) -> Self {
        Self {
            page,
            side,
            max_side: max_side.max(side),
            padding,
            shelves: Vec::new(),
            entries: HashMap::new(),
            refused: HashMap::new(),
            freed_rows: Vec::new(),
            freed_rects: Vec::new(),
            frame: 0,
            texels_used: 0,
            generation: 0,
            growth_events: 0,
            eviction_events: 0,
            glyphs_evicted_total: 0,
        }
    }

    /// Advances this page's frame clock to `frame` (used by [`PagedShelfPacker`]).
    pub(crate) fn set_frame(&mut self, frame: u64) {
        self.frame = frame;
    }

    /// Number of shelves on this page.
    pub(crate) fn shelf_count(&self) -> usize {
        self.shelves.len()
    }

    /// Lifetime eviction events on this page.
    pub(crate) fn eviction_events(&self) -> u32 {
        self.eviction_events
    }

    /// Lifetime evicted glyphs on this page.
    pub(crate) fn glyphs_evicted_total(&self) -> u64 {
        self.glyphs_evicted_total
    }

    /// The square's side, in texels.
    pub(crate) fn side(&self) -> u32 {
        self.side
    }

    /// Changes whenever a placed glyph is freed: a location read before it may
    /// now hold another glyph. Growth leaves it alone.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// How many glyphs are placed.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Texels covered by glyphs, padding excluded.
    pub(crate) fn texels_used(&self) -> u64 {
        self.texels_used
    }

    /// A placed glyph and its value, its shelf pinned for the current frame.
    pub(crate) fn get(&mut self, key: &K) -> Option<(GlyphLocation, &V)> {
        let frame = self.frame;
        let entry = self.entries.get_mut(key)?;
        entry.last_used = frame;
        let location = entry.location;
        pin(&mut self.shelves, location, frame);
        Some((location, &entry.value))
    }

    /// Pins a single shelf at top edge `y` for the current frame, returning
    /// `true` if a non-empty shelf was pinned.
    pub(crate) fn keep_row(&mut self, y: u32) -> bool {
        if let Ok(index) = self.shelves.binary_search_by_key(&y, |shelf| shelf.y)
            && let Some(shelf) = self.shelves.get_mut(index)
            && !shelf.is_empty()
        {
            shelf.last_used = self.frame;
            shelf.kept_frame = Some(self.frame);
            return true;
        }
        false
    }

    /// Pins the shelves under `rows` matching this page for the current frame.
    ///
    /// Rows read before the [generation](Self::generation) last changed may
    /// name shelves that have since been freed; those pin nothing.
    #[cfg(test)]
    pub(crate) fn keep(&mut self, rows: &AtlasRows) {
        for &(page, y) in &rows.0 {
            if page == self.page {
                self.keep_row(y);
            }
        }
    }

    /// Attempts to place `(width, height)` on this page without growing or
    /// evicting any existing glyph. Returns `None` if no free/current-frame
    /// space fits.
    pub(crate) fn try_insert_free(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        value: V,
    ) -> Result<GlyphLocation, (K, V)> {
        let padded = (
            width.saturating_add(self.padding),
            height.saturating_add(self.padding),
        );
        if let Some(location) = self.allocate_free(width, height, padded) {
            self.texels_used += u64::from(width) * u64::from(height);
            self.entries.insert(
                key,
                Entry {
                    location,
                    value,
                    last_used: self.frame,
                },
            );
            Ok(location)
        } else {
            Err((key, value))
        }
    }

    /// Grows this page by doubling up to `max_side` until `(width, height)`
    /// fits without evicting. Returns the number of growth steps performed.
    pub(crate) fn try_grow_and_insert(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        value: V,
    ) -> Result<(GlyphLocation, u32), (K, V, u32)> {
        let padded = (
            width.saturating_add(self.padding),
            height.saturating_add(self.padding),
        );
        let mut growths = 0u32;
        while self.side < self.max_side {
            self.side = grown_size(self.side, self.max_side);
            self.growth_events += 1;
            growths += 1;
            if let Some(location) = self.allocate_free(width, height, padded) {
                self.texels_used += u64::from(width) * u64::from(height);
                self.entries.insert(
                    key,
                    Entry {
                        location,
                        value,
                        last_used: self.frame,
                    },
                );
                return Ok((location, growths));
            }
        }
        Err((key, value, growths))
    }

    /// Places `(width, height)` on this page (already at `max_side`), evicting
    /// only shelves or dead pinned-shelf glyphs with age `>= min_evict_age`.
    pub(crate) fn insert_evicting_at_least(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        value: V,
        min_evict_age: u64,
    ) -> Result<GlyphLocation, Full> {
        let padded = (
            width.saturating_add(self.padding),
            height.saturating_add(self.padding),
        );
        let location = loop {
            if let Some(location) = self.allocate_with_age(width, height, padded, min_evict_age) {
                break location;
            }
            if let Some(location) = self.reclaim_on_pinned_shelf_with_age(
                width,
                height,
                padded,
                u32::MAX,
                min_evict_age,
            ) {
                break location;
            }
            if !self.evict_least_recent_with_age(min_evict_age) {
                if let Some(location) = self.try_grow_shelf_downward_with_age(
                    width,
                    height,
                    padded,
                    false,
                    min_evict_age,
                ) {
                    break location;
                }
                return Err(Full);
            }
        };
        self.texels_used += u64::from(width) * u64::from(height);
        self.entries.insert(
            key,
            Entry {
                location,
                value,
                last_used: self.frame,
            },
        );
        Ok(location)
    }

    /// Oldest `last_used` timestamp among non-empty shelves (or dead entries on
    /// pinned shelves) eligible for eviction at `min_evict_age`, for choosing
    /// the global LRU page in [`PagedShelfPacker`].
    pub(crate) fn oldest_evictable_frame(&self, min_evict_age: u64) -> Option<u64> {
        let frame = self.frame;
        let oldest_shelf = self
            .shelves
            .iter()
            .filter(|shelf| {
                !shelf.is_empty() && frame.saturating_sub(shelf.last_used) >= min_evict_age
            })
            .map(|shelf| shelf.last_used)
            .min();
        if oldest_shelf.is_some() {
            return oldest_shelf;
        }
        self.entries
            .values()
            .filter(|entry| {
                !entry.location.is_empty() && frame.saturating_sub(entry.last_used) >= min_evict_age
            })
            .map(|entry| entry.last_used)
            .min()
    }

    /// Places a glyph `width` × `height` texels under `key`, pinned for the
    /// current frame.
    ///
    /// Nothing fitting, the square doubles toward its maximum; at the maximum,
    /// shelves the frame has not used are freed, least recently used first,
    /// until the glyph fits. A key already placed returns its location.
    ///
    /// The [side](Self::side) may have grown even when the glyph is refused.
    /// A refused glyph is remembered: [`refuses`](Self::refuses) answers for
    /// it from then on.
    pub(crate) fn insert(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        value: V,
    ) -> Result<GlyphLocation, Full> {
        if let Some((location, _)) = self.get(&key) {
            return Ok(location);
        }
        if width == 0 || height == 0 {
            // No texels to hold: a zero-sized glyph sits on no shelf.
            let location = GlyphLocation::empty();
            self.entries.insert(
                key,
                Entry {
                    location,
                    value,
                    last_used: self.frame,
                },
            );
            return Ok(location);
        }
        let padded = (
            width.saturating_add(self.padding),
            height.saturating_add(self.padding),
        );
        if self.padding.saturating_add(padded.0) > self.max_side
            || self.padding.saturating_add(padded.1) > self.max_side
        {
            return Err(self.refuse(key, width, height));
        }
        let location = loop {
            if let Some(location) = self.allocate(width, height, padded) {
                break location;
            }
            if self.side < self.max_side {
                self.side = grown_size(self.side, self.max_side);
                self.growth_events += 1;
            } else if let Some(location) =
                self.reclaim_on_pinned_shelf(width, height, padded, u32::MAX)
            {
                break location;
            } else if !self.evict_least_recent() {
                if let Some(location) = self.try_grow_shelf_downward(width, height, padded, false) {
                    break location;
                }
                return Err(self.refuse(key, width, height));
            }
        };
        self.texels_used += u64::from(width) * u64::from(height);
        if !self.refused.is_empty() {
            self.refused.remove(&key);
        }
        self.entries.insert(
            key,
            Entry {
                location,
                value,
                last_used: self.frame,
            },
        );
        Ok(location)
    }

    /// Whether `key` was refused and still has no room, so that making its
    /// texels would only have them refused again. `false` for a glyph never
    /// refused, and for one that now fits, which [`insert`](Self::insert)
    /// will place.
    ///
    /// Nothing a frame has used is evicted, so room only shrinks while it
    /// runs: a glyph refused in the current frame stays refused to its end.
    /// In a later frame its size is tried against what that frame has used so
    /// far, as `insert` would try it, without growing or evicting.
    #[cfg(test)]
    pub(crate) fn refuses(&mut self, key: &K) -> bool {
        let Some(&Refusal {
            width,
            height,
            frame,
        }) = self.refused.get(key)
        else {
            return false;
        };
        if frame == self.frame {
            return true;
        }
        if self.has_room(width, height) {
            self.refused.remove(key);
            return false;
        }
        if let Some(refusal) = self.refused.get_mut(key) {
            refusal.frame = self.frame;
        }
        true
    }

    /// The rows of shelves evicted since the last call, which still hold the
    /// evicted glyphs' texels.
    ///
    /// Clear them before writing the glyph whose insert evicted them: it may
    /// land in them, and its padding must sample as blank.
    pub(crate) fn take_freed_rows(&mut self) -> Vec<Range<u32>> {
        std::mem::take(&mut self.freed_rows)
    }

    /// Individual glyph rectangles evicted from pinned shelves since the last
    /// call. Clear each before writing the replacement glyph so its padding
    /// samples as blank without touching live neighbours on the same shelf.
    pub(crate) fn take_freed_rects(&mut self) -> Vec<GlyphLocation> {
        std::mem::take(&mut self.freed_rects)
    }

    /// Ends the frame: from the next one on, what this frame used may be
    /// evicted. A refusal the frame did not ask about is forgotten, so the
    /// refusals held are never more than the glyphs one frame asked for.
    #[cfg(test)]
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.refused.retain(|_, refusal| refusal.frame == frame);
        self.frame += 1;
    }

    /// Counts for monitoring.
    #[cfg(test)]
    pub(crate) fn stats(&self) -> AtlasStats {
        AtlasStats {
            current_size: self.side,
            max_size: self.max_side,
            page_count: 1,
            max_pages: 1,
            glyph_count: self.entries.len(),
            shelf_count: self.shelves.len(),
            fill_percentage: self.fill_percentage(),
            growth_events: self.growth_events,
            eviction_events: self.eviction_events,
            generation: self.generation,
            shelves_evicted_total: u64::from(self.eviction_events),
            glyphs_evicted_total: self.glyphs_evicted_total,
        }
    }

    /// Texels covered by glyphs, as a percentage of the square.
    #[cfg(test)]
    pub(crate) fn fill_percentage(&self) -> f32 {
        let total = u64::from(self.side) * u64::from(self.side);
        if total == 0 {
            return 0.0;
        }
        (self.texels_used as f64 / total as f64 * 100.0) as f32
    }

    /// Records that `key`, `width` × `height` texels, has no room in the
    /// current frame.
    fn refuse(&mut self, key: K, width: u32, height: u32) -> Full {
        let frame = self.frame;
        self.refused.insert(
            key,
            Refusal {
                width,
                height,
                frame,
            },
        );
        Full
    }

    /// Whether [`insert`](Self::insert) would place a glyph `width` × `height`
    /// texels under a key not yet placed.
    ///
    /// Growing and evicting only ever add room, so the answer is read off the
    /// square at its maximum with every shelf the frame has not used freed: the
    /// glyph fits beside the glyphs of a shelf the frame uses, in a band of
    /// freed and empty shelves, or below the last shelf the frame uses.
    #[cfg(test)]
    fn has_room(&self, width: u32, height: u32) -> bool {
        self.has_room_with_min_age(width, height, 1)
    }

    /// Whether this page has room for `(width, height)` when only shelves and
    /// pinned-shelf dead glyphs with age `>= min_evict_age` may be evicted.
    pub(crate) fn has_room_with_min_age(
        &self,
        width: u32,
        height: u32,
        min_evict_age: u64,
    ) -> bool {
        if width == 0 || height == 0 {
            return true;
        }
        let padded_width = width.saturating_add(self.padding);
        let padded_height = height.saturating_add(self.padding);
        if self.padding.saturating_add(padded_width) > self.max_side
            || self.padding.saturating_add(padded_height) > self.max_side
        {
            return false;
        }
        let frame = self.frame;
        let is_evictable = |shelf: &Shelf| {
            shelf.is_empty() || frame.saturating_sub(shelf.last_used) >= min_evict_age
        };
        // Shelves tile the square from its top padding down, so a band of free
        // shelves runs from where the last protected shelf ended.
        let mut used_end = self.padding;
        for shelf in &self.shelves {
            let end = shelf.y.saturating_add(shelf.height);
            if is_evictable(shelf) {
                if end.saturating_sub(used_end) >= padded_height {
                    return true;
                }
            } else {
                // Only current-frame shelves can be joined at their tail once
                // at max_side (a hot non-current-frame shelf is kept intact and
                // not joined so we don't pin it).
                if shelf.last_used == frame
                    && shelf.height >= padded_height
                    && self
                        .padding
                        .saturating_add(shelf.x_cursor)
                        .saturating_add(padded_width)
                        <= self.max_side
                {
                    return true;
                }
                used_end = end;
            }
        }
        if used_end.saturating_add(padded_height) <= self.max_side {
            return true;
        }
        if self
            .find_pinned_shelf_gap(
                padded_width,
                padded_height,
                self.max_side,
                u32::MAX,
                min_evict_age,
            )
            .is_some()
        {
            return true;
        }
        // Check if any current-frame shelf with horizontal room (either past
        // `x_cursor` or in a reclaimable dead gap when not bulk-kept) can grow
        // downward into contiguous free/evictable space immediately below it.
        for (i, shelf) in self.shelves.iter().enumerate() {
            if shelf.is_empty() || shelf.last_used != frame || shelf.height >= padded_height {
                continue;
            }
            let fits_horizontally = self
                .padding
                .saturating_add(shelf.x_cursor)
                .saturating_add(padded_width)
                <= self.max_side
                || self
                    .find_gap_on_shelf(i, padded_width, self.max_side, min_evict_age)
                    .is_some();
            if !fits_horizontally {
                continue;
            }
            let mut free_end = shelf.y.saturating_add(shelf.height);
            let mut reached_bottom = true;
            for next in &self.shelves[i + 1..] {
                if is_evictable(next) {
                    free_end = next.y.saturating_add(next.height);
                } else {
                    reached_bottom = false;
                    break;
                }
            }
            if reached_bottom {
                free_end = self.max_side;
            }
            if free_end.saturating_sub(shelf.y) >= padded_height {
                return true;
            }
        }
        false
    }

    fn try_grow_shelf_downward(
        &mut self,
        width: u32,
        height: u32,
        padded: (u32, u32),
        tight_only: bool,
    ) -> Option<GlyphLocation> {
        self.try_grow_shelf_downward_with_age(width, height, padded, tight_only, 1)
    }

    /// Grows an existing current-frame shelf downward into an immediately
    /// following empty shelf (or, when `!tight_only`, open bottom space) so a
    /// slightly taller glyph joins the shelf instead of carving a redundant
    /// nearly-empty shelf. Existing glyphs on the shelf are top-anchored at
    /// `shelf.y` and never move.
    ///
    /// When `!tight_only` (after all evictable shelves have been evicted), a
    /// non-bulk-kept shelf whose tail lacks room may also reclaim a dead
    /// horizontal gap (with age `>= min_evict_age`) while growing downward;
    /// this keeps `has_room` monotonic within a frame when a narrower tall
    /// glyph later grows the same shelf.
    fn try_grow_shelf_downward_with_age(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
        tight_only: bool,
        min_evict_age: u64,
    ) -> Option<GlyphLocation> {
        let side = self.side;
        let padding = self.padding;
        let frame = self.frame;
        let mut best: Option<(u32, bool, usize, u32)> = None;
        for (i, shelf) in self.shelves.iter().enumerate() {
            if shelf.is_empty() || shelf.last_used != frame || shelf.height >= padded_height {
                continue;
            }
            let delta = padded_height - shelf.height;
            if tight_only && delta > shelf.height / 4 {
                continue;
            }
            let available_below = if let Some(next) = self.shelves.get(i + 1) {
                if next.is_empty() { next.height } else { 0 }
            } else if !tight_only {
                side.saturating_sub(shelf.y.saturating_add(shelf.height))
            } else {
                0
            };
            if delta > available_below {
                continue;
            }
            let tail_x = padding.saturating_add(shelf.x_cursor);
            let placement = if tail_x.saturating_add(padded_width) <= side {
                Some((false, tail_x))
            } else if !tight_only {
                self.find_gap_on_shelf(i, padded_width, side, min_evict_age)
                    .map(|gap_x| (true, gap_x))
            } else {
                None
            };
            let Some((needs_reclaim, x)) = placement else {
                continue;
            };
            if best.is_none_or(|(best_d, best_reclaim, _, _)| {
                (delta, needs_reclaim) < (best_d, best_reclaim)
            }) {
                best = Some((delta, needs_reclaim, i, x));
            }
        }
        let (delta, needs_reclaim, index, x) = best?;
        self.shelves[index].height += delta;
        if let Some(next) = self.shelves.get_mut(index + 1) {
            if next.height == delta {
                self.shelves.remove(index + 1);
            } else {
                next.y += delta;
                next.height -= delta;
            }
        }
        if needs_reclaim {
            return self.place_in_pinned_shelf_gap(
                index,
                x,
                width,
                height,
                padded_width,
                min_evict_age,
            );
        }
        let y = self.shelves[index].y;
        self.shelves[index].x_cursor += padded_width;
        self.shelves[index].last_used = frame;
        Some(GlyphLocation {
            x,
            y,
            width,
            height,
            page: self.page,
        })
    }

    /// Finds the leftmost horizontal position `x` of at least `padded_width`
    /// texels between protected (`age < min_evict_age`) glyphs on `index` (up to
    /// `limit`), returning `None` if the shelf is empty, unpinned, or bulk-kept.
    fn find_gap_on_shelf(
        &self,
        index: usize,
        padded_width: u32,
        limit: u32,
        min_evict_age: u64,
    ) -> Option<u32> {
        let frame = self.frame;
        let padding = self.padding;
        let shelf = self.shelves.get(index)?;
        if shelf.is_empty() || shelf.last_used != frame || shelf.kept_frame == Some(frame) {
            return None;
        }
        let y = shelf.y;
        let mut protected: Vec<(u32, u32)> = self
            .entries
            .values()
            .filter_map(|entry| {
                let loc = entry.location;
                (!loc.is_empty()
                    && loc.y == y
                    && frame.saturating_sub(entry.last_used) < min_evict_age)
                    .then_some((
                        loc.x,
                        loc.x.saturating_add(loc.width).saturating_add(padding),
                    ))
            })
            .collect();
        protected.sort_unstable_by_key(|&(x, _)| x);
        let mut cursor = padding;
        for &(lx, lx_end) in &protected {
            if cursor.saturating_add(padded_width) <= lx {
                return Some(cursor);
            }
            cursor = cursor.max(lx_end);
        }
        (cursor.saturating_add(padded_width) <= limit).then_some(cursor)
    }

    /// Finds the best-fit horizontal gap of at least `padded_width` texels
    /// between protected glyphs on a pinned shelf that is tall enough for
    /// `padded_height` and was not bulk-pinned by `keep()`.
    fn find_pinned_shelf_gap(
        &self,
        padded_width: u32,
        padded_height: u32,
        limit: u32,
        max_shelf_height: u32,
        min_evict_age: u64,
    ) -> Option<(usize, u32)> {
        let frame = self.frame;
        let mut candidates: Vec<(u32, usize)> = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| {
                !shelf.is_empty()
                    && shelf.last_used == frame
                    && shelf.kept_frame != Some(frame)
                    && shelf.height >= padded_height
                    && shelf.height <= max_shelf_height
            })
            .map(|(index, shelf)| (shelf.height - padded_height, index))
            .collect();
        candidates.sort_unstable();

        for (_, index) in candidates {
            if let Some(x) = self.find_gap_on_shelf(index, padded_width, limit, min_evict_age) {
                return Some((index, x));
            }
        }
        None
    }

    fn reclaim_on_pinned_shelf(
        &mut self,
        width: u32,
        height: u32,
        padded: (u32, u32),
        max_shelf_height: u32,
    ) -> Option<GlyphLocation> {
        self.reclaim_on_pinned_shelf_with_age(width, height, padded, max_shelf_height, 1)
    }

    /// Reclaims dead (`age >= min_evict_age`) entries overlapping a horizontal
    /// gap on a pinned shelf when every shelf is pinned at `max_side`, so stale
    /// glyphs from earlier frames sharing a shelf with live hits cannot exhaust
    /// the atlas.
    fn reclaim_on_pinned_shelf_with_age(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
        max_shelf_height: u32,
        min_evict_age: u64,
    ) -> Option<GlyphLocation> {
        let (index, x) = self.find_pinned_shelf_gap(
            padded_width,
            padded_height,
            self.side,
            max_shelf_height,
            min_evict_age,
        )?;
        self.place_in_pinned_shelf_gap(index, x, width, height, padded_width, min_evict_age)
    }

    /// Places a glyph at `(x, self.shelves[index].y)`, evicting any dead
    /// (`age >= min_evict_age`) entries on that shelf overlapping
    /// `[x, x + padded_width)`.
    fn place_in_pinned_shelf_gap(
        &mut self,
        index: usize,
        x: u32,
        width: u32,
        height: u32,
        padded_width: u32,
        min_evict_age: u64,
    ) -> Option<GlyphLocation> {
        let frame = self.frame;
        let padding = self.padding;
        let y = self.shelves.get(index)?.y;
        let slot_end = x.saturating_add(padded_width);

        let mut evicted_glyphs = 0u64;
        let mut evicted_texels = 0u64;
        self.entries.retain(|_, entry| {
            let loc = entry.location;
            if loc.is_empty() || loc.y != y || frame.saturating_sub(entry.last_used) < min_evict_age
            {
                return true;
            }
            let entry_end = loc.x.saturating_add(loc.width).saturating_add(padding);
            let overlaps = loc.x < slot_end && x < entry_end;
            if overlaps {
                evicted_glyphs += 1;
                evicted_texels += u64::from(loc.width) * u64::from(loc.height);
                self.freed_rects.push(loc);
            }
            !overlaps
        });

        self.texels_used = self.texels_used.saturating_sub(evicted_texels);
        if evicted_glyphs > 0 {
            self.generation += 1;
            self.eviction_events += 1;
            self.glyphs_evicted_total += evicted_glyphs;
            tracing::debug!(
                page = self.page,
                y,
                x,
                evicted_glyphs,
                "Reclaimed stale glyph space on pinned atlas shelf"
            );
        }

        let shelf = self.shelves.get_mut(index)?;
        shelf.x_cursor = shelf
            .x_cursor
            .max(x.saturating_sub(padding).saturating_add(padded_width));
        shelf.last_used = frame;
        Some(GlyphLocation {
            x,
            y,
            width,
            height,
            page: self.page,
        })
    }

    /// Room for a glyph without growing or evicting any glyph.
    fn allocate_free(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
    ) -> Option<GlyphLocation> {
        let side = self.side;
        let padding = self.padding;
        let frame = self.frame;
        let can_grow = side < self.max_side;
        let fit = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| {
                shelf.height >= padded_height
                    && padding
                        .saturating_add(shelf.x_cursor)
                        .saturating_add(padded_width)
                        <= side
                    && (can_grow || shelf.is_empty() || shelf.last_used == frame)
            })
            .min_by_key(|(index, shelf)| (shelf.height - padded_height, *index))
            .map(|(index, _)| index);

        if !can_grow
            && fit.is_none_or(|idx| self.shelves[idx].is_empty())
            && let Some(location) = self.try_grow_shelf_downward_with_age(
                width,
                height,
                (padded_width, padded_height),
                true,
                u64::MAX,
            )
        {
            return Some(location);
        }

        let index = match fit {
            Some(index) => {
                self.split_if_empty(index, padded_height);
                index
            }
            None => {
                let y = self
                    .shelves
                    .last()
                    .map_or(padding, |shelf| shelf.y.saturating_add(shelf.height));
                if y.saturating_add(padded_height) > side
                    || padding.saturating_add(padded_width) > side
                {
                    return None;
                }
                self.shelves.push(Shelf {
                    y,
                    height: padded_height,
                    x_cursor: 0,
                    last_used: self.frame,
                    kept_frame: None,
                });
                self.shelves.len() - 1
            }
        };
        let shelf = self.shelves.get_mut(index)?;
        let location = GlyphLocation {
            x: padding + shelf.x_cursor,
            y: shelf.y,
            width,
            height,
            page: self.page,
        };
        shelf.x_cursor += padded_width;
        shelf.last_used = self.frame;
        Some(location)
    }

    fn allocate(&mut self, width: u32, height: u32, padded: (u32, u32)) -> Option<GlyphLocation> {
        self.allocate_with_age(width, height, padded, 1)
    }

    /// Room for a glyph without growing or whole-shelf evicting: on the shelf
    /// it wastes the least height on, reclaiming dead (`age >= min_evict_age`)
    /// gaps on a pinned shelf of matching height before splitting empty bands,
    /// else on a new shelf at the bottom.
    fn allocate_with_age(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
        min_evict_age: u64,
    ) -> Option<GlyphLocation> {
        let side = self.side;
        let padding = self.padding;
        let frame = self.frame;
        let can_grow = side < self.max_side;
        let fit = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| {
                shelf.height >= padded_height
                    && padding
                        .saturating_add(shelf.x_cursor)
                        .saturating_add(padded_width)
                        <= side
                    && (can_grow || shelf.is_empty() || shelf.last_used == frame)
            })
            .min_by_key(|(index, shelf)| (shelf.height - padded_height, *index))
            .map(|(index, _)| index);

        if !can_grow && fit.is_none_or(|idx| self.shelves[idx].is_empty()) {
            if let Some(location) = self.reclaim_on_pinned_shelf_with_age(
                width,
                height,
                (padded_width, padded_height),
                padded_height.saturating_mul(2),
                min_evict_age,
            ) {
                return Some(location);
            }
            if let Some(location) = self.try_grow_shelf_downward_with_age(
                width,
                height,
                (padded_width, padded_height),
                true,
                min_evict_age,
            ) {
                return Some(location);
            }
        }

        let index = match fit {
            Some(index) => {
                self.split_if_empty(index, padded_height);
                index
            }
            None => {
                let y = self
                    .shelves
                    .last()
                    .map_or(padding, |shelf| shelf.y.saturating_add(shelf.height));
                if y.saturating_add(padded_height) > side
                    || padding.saturating_add(padded_width) > side
                {
                    return None;
                }
                self.shelves.push(Shelf {
                    y,
                    height: padded_height,
                    x_cursor: 0,
                    last_used: self.frame,
                    kept_frame: None,
                });
                self.shelves.len() - 1
            }
        };
        let shelf = self.shelves.get_mut(index)?;
        let location = GlyphLocation {
            x: padding + shelf.x_cursor,
            y: shelf.y,
            width,
            height,
            page: self.page,
        };
        shelf.x_cursor += padded_width;
        shelf.last_used = self.frame;
        Some(location)
    }

    /// Cuts an empty shelf down to `height`, leaving the rest an empty shelf
    /// below it, so a short glyph does not claim a band freed by a tall one.
    fn split_if_empty(&mut self, index: usize, height: u32) {
        let Some(shelf) = self.shelves.get_mut(index) else {
            return;
        };
        if !shelf.is_empty() || shelf.height <= height {
            return;
        }
        let rest = Shelf {
            y: shelf.y + height,
            height: shelf.height - height,
            x_cursor: 0,
            last_used: shelf.last_used,
            kept_frame: None,
        };
        shelf.height = height;
        self.shelves.insert(index + 1, rest);
    }

    fn evict_least_recent(&mut self) -> bool {
        self.evict_least_recent_with_age(1)
    }

    /// Frees the least recently used shelf with age `>= min_evict_age`.
    /// Returns `false` when no shelf holding glyphs qualifies.
    fn evict_least_recent_with_age(&mut self, min_evict_age: u64) -> bool {
        let frame = self.frame;
        let Some(index) = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| {
                !shelf.is_empty() && frame.saturating_sub(shelf.last_used) >= min_evict_age
            })
            .min_by_key(|(index, shelf)| (shelf.last_used, *index))
            .map(|(index, _)| index)
        else {
            return false;
        };
        let Some(shelf) = self.shelves.get_mut(index) else {
            return false;
        };
        shelf.x_cursor = 0;
        let y = shelf.y;
        self.freed_rows.push(y..y + shelf.height);

        let mut glyphs = 0;
        let mut texels = 0;
        self.entries.retain(|_, entry| {
            let location = entry.location;
            let on_shelf = !location.is_empty() && location.y == y;
            if on_shelf {
                glyphs += 1;
                texels += u64::from(location.width) * u64::from(location.height);
            }
            !on_shelf
        });
        self.texels_used = self.texels_used.saturating_sub(texels);
        self.coalesce_empty_shelves();

        self.generation += 1;
        self.eviction_events += 1;
        self.glyphs_evicted_total += glyphs;
        tracing::debug!(y, glyphs, "Evicted a glyph atlas shelf");
        true
    }

    /// Merges neighbouring empty shelves, so a glyph taller than either fits
    /// their band, and returns empty shelves at the bottom to open space.
    fn coalesce_empty_shelves(&mut self) {
        let mut index = 0;
        while index + 1 < self.shelves.len() {
            match (self.shelves.get(index), self.shelves.get(index + 1)) {
                (Some(upper), Some(lower)) if upper.is_empty() && lower.is_empty() => {
                    let height = lower.height;
                    self.shelves.remove(index + 1);
                    if let Some(upper) = self.shelves.get_mut(index) {
                        upper.height += height;
                    }
                }
                _ => index += 1,
            }
        }
        while self.shelves.last().is_some_and(Shelf::is_empty) {
            self.shelves.pop();
        }
    }
}

/// One page in a [`PagedShelfPacker`].
struct AtlasPage<K, V> {
    packer: ShelfPacker<K, V>,
    /// Last frame that placed, looked up, or kept a glyph on this page.
    last_used: u64,
}

/// Multi-page shelf packer managing `1..=max_pages` square layers of a
/// `texture_2d_array<f32>` glyph atlas.
///
/// - **Page 0 growth:** page 0 starts at `side` and doubles up to `max_side`
///   before any spill page is allocated, keeping all active array layers the
///   same dimensions.
/// - **Hot-shelf grace ([`HOT_SHELF_GRACE_FRAMES`]):** shelves untouched for
///   at least 4 frames are reclaimed on existing pages before allocating a
///   spill page; shelves touched within the last 4 frames are protected by
///   spilling to a new page while `page_count < max_pages`.
/// - **Global LRU at cap:** once `page_count == max_pages`, any shelf not
///   used in the current frame is evicted least-recently-used first across all
///   pages.
/// - **Idle spill-page release ([`IDLE_ATLAS_PAGE_FRAMES`]):** trailing spill
///   pages (`page > 0`) untouched for 300+ frames are popped at
///   [`end_frame`](Self::end_frame) so the atlas can compact its GPU texture
///   array back down. Page 0 always stays resident.
pub(crate) struct PagedShelfPacker<K, V> {
    pages: Vec<AtlasPage<K, V>>,
    max_side: u32,
    max_pages: u32,
    padding: u32,
    frame: u64,
    refused: HashMap<K, Refusal>,
    generation: u64,
    growth_events: u32,
    eviction_events: u32,
    shelves_evicted_total: u64,
    glyphs_evicted_total: u64,
}

impl<K: Eq + Hash, V> PagedShelfPacker<K, V> {
    /// Creates a paged packer starting with 1 page (`side`, growing up to
    /// `max_side`) and allowing up to `max_pages` (at least 1) total pages.
    pub(crate) fn new(side: u32, max_side: u32, padding: u32, max_pages: u32) -> Self {
        let max_side = max_side.max(side);
        let max_pages = max_pages.max(1);
        Self {
            pages: vec![AtlasPage {
                packer: ShelfPacker::new_on_page(side, max_side, padding, 0),
                last_used: 0,
            }],
            max_side,
            max_pages,
            padding,
            frame: 0,
            refused: HashMap::new(),
            generation: 0,
            growth_events: 0,
            eviction_events: 0,
            shelves_evicted_total: 0,
            glyphs_evicted_total: 0,
        }
    }

    /// Current page side length, in texels (all layers share this extent).
    pub(crate) fn side(&self) -> u32 {
        self.pages[0].packer.side()
    }

    /// Maximum page side length, in texels.
    pub(crate) fn max_side(&self) -> u32 {
        self.max_side
    }

    /// Number of active pages (`1..=max_pages`).
    pub(crate) fn page_count(&self) -> u32 {
        self.pages.len() as u32
    }

    /// Maximum number of pages this packer may allocate.
    pub(crate) fn max_pages(&self) -> u32 {
        self.max_pages
    }

    /// Monotonic generation counter; increments whenever any cached glyph is
    /// evicted or dropped with an idle spill page.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    /// Total number of glyphs currently cached across all active pages.
    pub(crate) fn len(&self) -> usize {
        self.pages.iter().map(|p| p.packer.len()).sum()
    }

    /// Total texels covered by cached glyphs across all active pages.
    pub(crate) fn texels_used(&self) -> u64 {
        self.pages.iter().map(|p| p.packer.texels_used()).sum()
    }

    /// Looks up a cached glyph across all active pages, pinning its shelf and
    /// marking its page active for the current frame.
    pub(crate) fn get(&mut self, key: &K) -> Option<(GlyphLocation, &V)> {
        let frame = self.frame;
        for page in &mut self.pages {
            if let Some((location, value)) = page.packer.get(key) {
                page.last_used = frame;
                return Some((location, value));
            }
        }
        None
    }

    /// Pins every `(page, y)` shelf in `rows` and marks their pages active for
    /// the current frame so cached-instance draws protect spill pages from
    /// eviction and idle release.
    pub(crate) fn keep(&mut self, rows: &AtlasRows) {
        let frame = self.frame;
        for &(page_idx, y) in &rows.0 {
            if let Some(page) = self.pages.get_mut(page_idx as usize)
                && page.packer.keep_row(y)
            {
                page.last_used = frame;
            }
        }
    }

    /// Places a glyph `width` × `height` texels under `key`, pinned for the
    /// current frame.
    pub(crate) fn insert(
        &mut self,
        key: K,
        width: u32,
        height: u32,
        value: V,
    ) -> Result<GlyphLocation, Full> {
        if let Some((location, _)) = self.get(&key) {
            return Ok(location);
        }
        if width == 0 || height == 0 {
            let location = GlyphLocation::empty();
            let _ = self.pages[0].packer.insert(key, 0, 0, value);
            self.pages[0].last_used = self.frame;
            return Ok(location);
        }
        let padded_w = width.saturating_add(self.padding);
        let padded_h = height.saturating_add(self.padding);
        if self.padding.saturating_add(padded_w) > self.max_side
            || self.padding.saturating_add(padded_h) > self.max_side
        {
            return Err(self.refuse(key, width, height));
        }

        if !self.refused.is_empty() {
            self.refused.remove(&key);
        }

        // Phase 1: Pure allocation without growth, eviction, or spilling.
        let mut pending = (key, value);
        for page in &mut self.pages {
            let (k, v) = pending;
            match page.packer.try_insert_free(k, width, height, v) {
                Ok(location) => {
                    page.last_used = self.frame;
                    return Ok(location);
                }
                Err(returned) => pending = returned,
            }
        }

        // Phase 2: Grow page 0 toward max_side before spilling any new page.
        if self.pages.len() == 1 && self.pages[0].packer.side() < self.max_side {
            let (k, v) = pending;
            match self.pages[0]
                .packer
                .try_grow_and_insert(k, width, height, v)
            {
                Ok((location, growths)) => {
                    self.growth_events += growths;
                    self.pages[0].last_used = self.frame;
                    return Ok(location);
                }
                Err((k, v, growths)) => {
                    self.growth_events += growths;
                    pending = (k, v);
                }
            }
        }

        let (key, value) = pending;

        // Phase 3: Reclaim cold shelves/gaps (age >= HOT_SHELF_GRACE_FRAMES) on
        // existing pages before allocating a spill page.
        if (self.pages.len() as u32) < self.max_pages {
            if let Some(page_idx) = self.best_eviction_page(width, height, HOT_SHELF_GRACE_FRAMES) {
                if let Ok(location) = self.evict_and_insert_on_page(
                    page_idx,
                    key,
                    width,
                    height,
                    value,
                    HOT_SHELF_GRACE_FRAMES,
                ) {
                    return Ok(location);
                }
                // `has_room_with_min_age` guaranteed fit; unreachable in practice.
                return Err(Full);
            }

            // Phase 4: Every existing page's occupied shelves are hot or pinned
            // — allocate a new spill page at `max_side`.
            let new_page_idx = self.pages.len() as u32;
            let mut packer =
                ShelfPacker::new_on_page(self.max_side, self.max_side, self.padding, new_page_idx);
            packer.set_frame(self.frame);
            match packer.try_insert_free(key, width, height, value) {
                Ok(location) => {
                    self.pages.push(AtlasPage {
                        packer,
                        last_used: self.frame,
                    });
                    self.growth_events += 1;
                    tracing::debug!(
                        page = new_page_idx,
                        page_count = self.pages.len(),
                        side = self.max_side,
                        "Allocated glyph atlas spill page"
                    );
                    return Ok(location);
                }
                Err((k, _)) => return Err(self.refuse(k, width, height)),
            }
        }

        // Phase 5: At max_pages — global LRU eviction across all pages for any
        // shelf/gap not used in the current frame (`min_evict_age = 1`).
        if let Some(page_idx) = self.best_eviction_page(width, height, 1) {
            return self.evict_and_insert_on_page(page_idx, key, width, height, value, 1);
        }

        Err(self.refuse(key, width, height))
    }

    /// Selects the page with room at `min_evict_age` that holds the oldest
    /// evictable shelf/entry (tie-breaking toward page 0).
    fn best_eviction_page(&self, width: u32, height: u32, min_evict_age: u64) -> Option<usize> {
        self.pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.packer.has_room_with_min_age(width, height, min_evict_age))
            .min_by_key(|(idx, p)| {
                (
                    p.packer
                        .oldest_evictable_frame(min_evict_age)
                        .unwrap_or(u64::MAX),
                    *idx,
                )
            })
            .map(|(idx, _)| idx)
    }

    fn evict_and_insert_on_page(
        &mut self,
        page_idx: usize,
        key: K,
        width: u32,
        height: u32,
        value: V,
        min_evict_age: u64,
    ) -> Result<GlyphLocation, Full> {
        let page = &mut self.pages[page_idx];
        let prev_gen = page.packer.generation();
        let prev_evictions = page.packer.eviction_events();
        let prev_glyphs = page.packer.glyphs_evicted_total();
        let res = page
            .packer
            .insert_evicting_at_least(key, width, height, value, min_evict_age);
        let gen_delta = page.packer.generation() - prev_gen;
        let evict_delta = page.packer.eviction_events() - prev_evictions;
        let glyph_delta = page.packer.glyphs_evicted_total() - prev_glyphs;
        if gen_delta > 0 {
            self.generation += gen_delta;
        }
        if evict_delta > 0 {
            self.eviction_events += evict_delta;
            self.shelves_evicted_total += u64::from(evict_delta);
        }
        self.glyphs_evicted_total += glyph_delta;
        if let Ok(location) = res {
            page.last_used = self.frame;
            return Ok(location);
        }
        Err(Full)
    }

    /// Whether `key` was refused and still has no room across any page.
    pub(crate) fn refuses(&mut self, key: &K) -> bool {
        let Some(&Refusal {
            width,
            height,
            frame,
        }) = self.refused.get(key)
        else {
            return false;
        };
        if frame == self.frame {
            return true;
        }
        if self.has_room(width, height) {
            self.refused.remove(key);
            return false;
        }
        if let Some(refusal) = self.refused.get_mut(key) {
            refusal.frame = self.frame;
        }
        true
    }

    /// Whether an uncached glyph `width` × `height` can currently be placed.
    pub(crate) fn has_room(&self, width: u32, height: u32) -> bool {
        if width == 0 || height == 0 {
            return true;
        }
        let padded_w = width.saturating_add(self.padding);
        let padded_h = height.saturating_add(self.padding);
        if self.padding.saturating_add(padded_w) > self.max_side
            || self.padding.saturating_add(padded_h) > self.max_side
        {
            return false;
        }
        if (self.pages.len() as u32) < self.max_pages {
            return true;
        }
        self.pages
            .iter()
            .any(|p| p.packer.has_room_with_min_age(width, height, 1))
    }

    /// Evicted shelf rows `(page, row_range)` across all pages since the last
    /// call.
    pub(crate) fn take_freed_rows(&mut self) -> Vec<(u32, Range<u32>)> {
        let mut out = Vec::new();
        for (idx, page) in self.pages.iter_mut().enumerate() {
            let page_id = idx as u32;
            for range in page.packer.take_freed_rows() {
                out.push((page_id, range));
            }
        }
        out
    }

    /// Evicted individual glyph rectangles (each tagged with `.page`) across
    /// all pages since the last call.
    pub(crate) fn take_freed_rects(&mut self) -> Vec<GlyphLocation> {
        let mut out = Vec::new();
        for page in &mut self.pages {
            out.extend(page.packer.take_freed_rects());
        }
        out
    }

    /// Ends the frame: unpins current-frame shelves, drops forgotten refusals,
    /// and releases trailing spill pages (`page > 0`) that have been idle for
    /// at least [`IDLE_ATLAS_PAGE_FRAMES`] frames.
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.refused.retain(|_, refusal| refusal.frame == frame);
        let mut released_glyphs = 0u64;
        while self.pages.len() > 1 {
            let idle = self
                .pages
                .last()
                .is_some_and(|p| frame.saturating_sub(p.last_used) >= IDLE_ATLAS_PAGE_FRAMES);
            if !idle {
                break;
            }
            if let Some(dropped) = self.pages.pop() {
                let count = dropped.packer.len() as u64;
                released_glyphs += count;
                self.glyphs_evicted_total += count;
                tracing::debug!(
                    page = self.pages.len(),
                    dropped_glyphs = count,
                    "Released idle glyph atlas spill page"
                );
            }
        }
        if released_glyphs > 0 {
            self.generation += 1;
        }
        self.frame += 1;
        for page in &mut self.pages {
            page.packer.set_frame(self.frame);
        }
    }

    /// Fill percentage across all active pages.
    pub(crate) fn fill_percentage(&self) -> f32 {
        let side = u64::from(self.side());
        let total = side * side * u64::from(self.page_count());
        if total == 0 {
            return 0.0;
        }
        (self.texels_used() as f64 / total as f64 * 100.0) as f32
    }

    /// Monitoring snapshot across all active pages.
    pub(crate) fn stats(&self) -> AtlasStats {
        AtlasStats {
            current_size: self.side(),
            max_size: self.max_side,
            page_count: self.page_count(),
            max_pages: self.max_pages,
            glyph_count: self.len(),
            shelf_count: self.pages.iter().map(|p| p.packer.shelf_count()).sum(),
            fill_percentage: self.fill_percentage(),
            growth_events: self.growth_events,
            eviction_events: self.eviction_events,
            generation: self.generation,
            shelves_evicted_total: self.shelves_evicted_total,
            glyphs_evicted_total: self.glyphs_evicted_total,
        }
    }

    fn refuse(&mut self, key: K, width: u32, height: u32) -> Full {
        let frame = self.frame;
        self.refused.insert(
            key,
            Refusal {
                width,
                height,
                frame,
            },
        );
        Full
    }
}

/// Pins the shelf a glyph sits on for `frame`.
fn pin(shelves: &mut [Shelf], location: GlyphLocation, frame: u64) {
    if location.is_empty() {
        return;
    }
    if let Ok(index) = shelves.binary_search_by_key(&location.y, |shelf| shelf.y)
        && let Some(shelf) = shelves.get_mut(index)
    {
        shelf.last_used = frame;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of `side` texels that cannot grow, glyphs one texel apart and
    /// one from its edges.
    fn packer(side: u32) -> ShelfPacker<u32, ()> {
        ShelfPacker::new(side, side, 1)
    }

    fn place(packer: &mut ShelfPacker<u32, ()>, key: u32, size: (u32, u32)) -> GlyphLocation {
        packer
            .insert(key, size.0, size.1, ())
            .unwrap_or_else(|Full| panic!("glyph {key} must fit"))
    }

    fn at(location: GlyphLocation) -> (u32, u32) {
        (location.x, location.y)
    }

    #[test]
    fn glyphs_fill_a_shelf_left_to_right() {
        let mut packer = packer(64);
        assert_eq!(at(place(&mut packer, 1, (10, 10))), (1, 1));
        assert_eq!(at(place(&mut packer, 2, (10, 8))), (12, 1));
        assert_eq!(at(place(&mut packer, 3, (10, 10))), (23, 1));
    }

    #[test]
    fn a_taller_glyph_opens_a_shelf_below() {
        let mut packer = packer(64);
        place(&mut packer, 1, (10, 10));
        assert_eq!(at(place(&mut packer, 2, (10, 20))), (1, 12));
    }

    #[test]
    fn a_glyph_takes_the_shelf_it_wastes_least_height_on() {
        let mut packer = packer(64);
        place(&mut packer, 1, (59, 30));
        place(&mut packer, 2, (10, 10));
        // Both shelves have room for it; the 11-texel one wastes one row, the
        // 31-texel one twenty-one.
        assert_eq!(at(place(&mut packer, 3, (2, 9))), (12, 32));
    }

    #[test]
    fn a_placed_key_keeps_its_location() {
        let mut packer = packer(64);
        let first = place(&mut packer, 1, (10, 10));
        assert_eq!(place(&mut packer, 1, (10, 10)), first);
        assert_eq!(packer.len(), 1);
    }

    #[test]
    fn zero_sized_glyphs_take_no_space() {
        let mut packer = packer(16);
        let space = place(&mut packer, 1, (0, 12));
        assert!(space.is_empty());
        assert_eq!(packer.texels_used(), 0);
        assert_eq!(at(place(&mut packer, 2, (14, 14))), (1, 1));
    }

    #[test]
    fn a_glyph_keeps_its_gutter_at_the_squares_edges() {
        // The sampler clamps to the texture's edge: a glyph touching it would
        // read its own edge texels again past them.
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 16, 2);
        assert_eq!(at(place(&mut packer, 1, (12, 12))), (2, 2));
        assert_eq!(packer.insert(2, 13, 1, ()), Err(Full));
        assert_eq!(packer.insert(3, 1, 13, ()), Err(Full));
    }

    #[test]
    fn a_full_square_doubles_and_keeps_every_placement() {
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 64, 1);
        let first = place(&mut packer, 1, (14, 14));
        let second = place(&mut packer, 2, (14, 14));
        assert_eq!(packer.side(), 32);
        assert_eq!(packer.get(&1).map(|(location, _)| location), Some(first));
        assert_eq!(at(second), (16, 1));
        assert_eq!(packer.generation(), 0, "growth frees no glyph");
    }

    #[test]
    fn a_glyph_wider_than_the_square_grows_it() {
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(32, 128, 1);
        assert_eq!(at(place(&mut packer, 1, (33, 1))), (1, 1));
        assert_eq!(packer.side(), 64);
    }

    #[test]
    fn a_glyph_past_the_maximum_is_refused_without_evicting() {
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 32, 1);
        place(&mut packer, 1, (8, 8));
        packer.end_frame();
        assert_eq!(packer.insert(2, 32, 4, ()), Err(Full));
        assert_eq!(packer.len(), 1);
        assert_eq!(packer.stats().eviction_events, 0);
    }

    #[test]
    fn a_full_square_evicts_a_shelf_only_last_frame_used() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        packer.end_frame();
        assert_eq!(at(place(&mut packer, 3, (30, 14))), (1, 1));
        assert!(
            packer.get(&1).is_none(),
            "the evicted shelf's glyph is gone"
        );
        assert!(packer.get(&2).is_some());
        assert_eq!(packer.generation(), 1);
    }

    #[test]
    fn an_evicted_shelf_hands_back_its_rows_once() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        packer.end_frame();
        packer.get(&1);
        place(&mut packer, 3, (30, 14));
        assert_eq!(packer.take_freed_rows(), vec![16..31]);
        assert!(packer.take_freed_rows().is_empty());
    }

    #[test]
    fn the_least_recently_used_shelf_goes_first() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        packer.end_frame();
        packer.get(&1);
        packer.end_frame();
        place(&mut packer, 3, (30, 14));
        assert!(packer.get(&1).is_some());
        assert!(packer.get(&2).is_none());
    }

    #[test]
    fn at_the_maximum_a_glyph_leaves_gaps_in_old_shelves_alone() {
        let mut packer = packer(32);
        place(&mut packer, 1, (14, 14));
        place(&mut packer, 2, (30, 14));
        packer.end_frame();
        // The first shelf has room beside the first glyph, but a gap in an old
        // shelf is left alone: the shelf is evicted whole, first glyph and all,
        // and the new glyph starts it again.
        assert_eq!(at(place(&mut packer, 3, (14, 14))), (1, 1));
        assert!(packer.get(&1).is_none());
        assert!(packer.get(&2).is_some());
    }

    #[test]
    fn below_the_maximum_a_glyph_fills_gaps_in_old_shelves() {
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(32, 64, 1);
        place(&mut packer, 1, (14, 14));
        packer.end_frame();
        assert_eq!(at(place(&mut packer, 2, (14, 14))), (16, 1));
    }

    #[test]
    fn a_shelf_the_frame_uses_is_never_evicted() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        packer.end_frame();
        packer.get(&1);
        packer.get(&2);
        assert_eq!(packer.insert(3, 30, 14, ()), Err(Full));
        assert_eq!(packer.generation(), 0);
        assert_eq!(packer.len(), 2);
    }

    /// Two glyphs that fill a 32-texel square, and a third refused beside them.
    fn full_with_one_refused() -> ShelfPacker<u32, ()> {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        assert_eq!(packer.insert(3, 30, 14, ()), Err(Full));
        packer
    }

    #[test]
    fn a_glyph_never_refused_is_not_refused() {
        let mut packer = full_with_one_refused();
        assert!(!packer.refuses(&1), "a placed glyph");
        assert!(!packer.refuses(&4), "a glyph never asked for");
    }

    #[test]
    fn a_refusal_lasts_the_frame() {
        let mut packer = full_with_one_refused();
        assert!(packer.refuses(&3));
        assert!(packer.refuses(&3));
    }

    #[test]
    fn a_refusal_holds_in_a_frame_whose_own_glyphs_leave_no_room() {
        let mut packer = full_with_one_refused();
        for _ in 0..3 {
            packer.end_frame();
            packer.get(&1);
            packer.get(&2);
            assert!(packer.refuses(&3));
        }
        assert_eq!(packer.generation(), 0, "asking evicts nothing");
        assert_eq!(packer.len(), 2);
    }

    #[test]
    fn a_refusal_ends_once_a_frame_has_room() {
        let mut packer = full_with_one_refused();
        packer.end_frame();
        packer.get(&1);
        assert!(!packer.refuses(&3), "the second glyph's shelf can go");
        assert_eq!(
            (packer.generation(), packer.len()),
            (0, 2),
            "asking evicts nothing"
        );
        assert_eq!(at(place(&mut packer, 3, (30, 14))), (1, 16));
    }

    #[test]
    fn a_refused_glyph_is_tried_against_what_the_frame_has_used_so_far() {
        let mut packer = full_with_one_refused();
        packer.end_frame();
        packer.get(&1);
        packer.get(&2);
        assert!(packer.refuses(&3));
        packer.end_frame();
        // Asked first this time, before the frame has used either shelf.
        assert!(!packer.refuses(&3));
    }

    #[test]
    fn a_glyph_larger_than_the_square_stays_refused_in_an_empty_one() {
        let mut packer = packer(32);
        assert_eq!(packer.insert(1, 31, 4, ()), Err(Full));
        for _ in 0..3 {
            assert!(packer.refuses(&1));
            packer.end_frame();
        }
    }

    #[test]
    fn a_refusal_no_frame_asks_about_is_forgotten() {
        let mut packer = full_with_one_refused();
        packer.end_frame();
        assert_eq!(packer.refused.len(), 1, "the frame that refused it asked");
        packer.end_frame();
        assert!(packer.refused.is_empty());
        assert!(!packer.refuses(&3));
    }

    #[test]
    fn a_placed_glyph_is_no_longer_refused() {
        let mut packer = full_with_one_refused();
        packer.end_frame();
        place(&mut packer, 3, (30, 14));
        assert!(packer.refused.is_empty());
    }

    #[test]
    fn kept_rows_pin_their_shelves() {
        let mut packer = packer(32);
        let kept = place(&mut packer, 1, (30, 14));
        place(&mut packer, 2, (30, 14));
        let rows = AtlasRows::of([(0, [1.0, kept.y as f32, 31.0, 15.0])]);
        packer.end_frame();
        packer.keep(&rows);
        place(&mut packer, 3, (30, 14));
        assert!(packer.get(&1).is_some(), "the kept shelf survives");
        assert!(packer.get(&2).is_none());
    }

    #[test]
    fn neighbouring_freed_shelves_merge_to_fit_a_taller_glyph() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 9));
        place(&mut packer, 2, (30, 9));
        place(&mut packer, 3, (30, 9));
        packer.end_frame();
        packer.get(&3);
        // Twenty texels tall: neither ten-texel shelf alone holds it.
        assert_eq!(at(place(&mut packer, 4, (30, 19))), (1, 1));
        assert!(packer.get(&3).is_some());
    }

    #[test]
    fn a_freed_band_splits_to_the_glyph_it_takes() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 19));
        place(&mut packer, 2, (30, 9));
        packer.end_frame();
        packer.get(&2);
        assert_eq!(at(place(&mut packer, 3, (30, 4))), (1, 1));
        // The fifteen texels below it are a shelf of their own.
        assert_eq!(at(place(&mut packer, 4, (30, 14))), (1, 6));
    }

    #[test]
    fn a_freed_bottom_shelf_reopens_the_space_below() {
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 9));
        place(&mut packer, 2, (30, 9));
        packer.end_frame();
        packer.get(&1);
        // The bottom shelf is ten texels; with it returned, the twenty-one
        // below the first shelf hold a taller glyph.
        assert_eq!(at(place(&mut packer, 3, (30, 20))), (1, 11));
    }

    #[test]
    fn rows_name_each_shelf_once() {
        let rows = AtlasRows::of([
            (0, [0.0, 12.0, 4.0, 20.0]),
            (0, [5.0, 0.0, 9.0, 8.0]),
            (0, [10.0, 12.0, 14.0, 19.0]),
            (1, [0.0, 12.0, 4.0, 20.0]),
        ]);
        assert_eq!(rows, AtlasRows(vec![(0, 0), (0, 12), (1, 12)]));
    }

    #[test]
    fn stats_count_what_happened() {
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 32, 1);
        place(&mut packer, 1, (14, 14));
        place(&mut packer, 2, (14, 14));
        place(&mut packer, 3, (14, 14));
        place(&mut packer, 4, (14, 14));
        packer.end_frame();
        place(&mut packer, 5, (30, 14));
        let stats = packer.stats();
        assert_eq!(stats.current_size, 32);
        assert_eq!(stats.growth_events, 1);
        assert_eq!(stats.eviction_events, 1);
        assert_eq!(stats.glyphs_evicted_total, 2);
        assert_eq!(stats.glyph_count, 3);
        assert_eq!(packer.texels_used(), 30 * 14 + 2 * 14 * 14);
    }

    #[test]
    fn pinned_shelf_reclaims_dead_glyph_space_without_moving_live_glyphs() {
        // 32x32 square (padding 1) holds two 14-tall shelves, each fitting two
        // 14-wide glyphs (1+15+15 = 31 <= 32).
        let mut packer = packer(32);
        let live_top = place(&mut packer, 1, (14, 14));
        let dead_top = place(&mut packer, 2, (14, 14));
        let live_bot = place(&mut packer, 3, (14, 14));
        let dead_bot = place(&mut packer, 4, (14, 14));
        packer.end_frame();

        // Next frame hits 1 glyph on EACH shelf, pinning both shelves even
        // though keys 2 and 4 are dead.
        assert_eq!(packer.get(&1).map(|(l, _)| l), Some(live_top));
        assert_eq!(packer.get(&3).map(|(l, _)| l), Some(live_bot));

        // New keys 5 and 6 reclaim keys 2 and 4's slots without evicting 1 or 3.
        assert!(packer.has_room(14, 14));
        let placed5 = place(&mut packer, 5, (14, 14));
        assert_eq!(placed5, dead_top);
        assert_eq!(packer.take_freed_rects(), vec![dead_top]);

        assert!(packer.has_room(14, 14));
        let placed6 = place(&mut packer, 6, (14, 14));
        assert_eq!(placed6, dead_bot);
        assert_eq!(packer.take_freed_rects(), vec![dead_bot]);

        // Both live glyphs stayed put; now all four slots are live so key 7 fails.
        assert_eq!(packer.get(&1).map(|(l, _)| l), Some(live_top));
        assert_eq!(packer.get(&3).map(|(l, _)| l), Some(live_bot));
        assert!(!packer.has_room(14, 14));
        assert_eq!(packer.insert(7, 14, 14, ()), Err(Full));
    }

    #[test]
    fn kept_shelf_is_not_reclaimed_mid_frame() {
        let mut packer = packer(32);
        let g1 = place(&mut packer, 1, (14, 14));
        place(&mut packer, 2, (14, 14));
        place(&mut packer, 3, (30, 14));
        let rows = AtlasRows::of([(0, [1.0, g1.y as f32, 15.0, 15.0])]);
        packer.end_frame();

        // Bulk-keeping the top shelf protects both key 1 and key 2 even without
        // individual get() lookups, while pinning the bottom shelf via key 3.
        packer.keep(&rows);
        packer.get(&3);
        assert!(!packer.has_room(14, 14));
        assert_eq!(packer.insert(4, 14, 14, ()), Err(Full));
        assert!(packer.get(&2).is_some());
    }

    #[test]
    fn a_shelf_grows_downward_into_adjacent_empty_space_without_moving_glyphs() {
        // 32x32 (padding 1) holds a 20-tall shelf (y=1..22) and a 9-tall shelf (y=22..32).
        let mut packer = packer(32);
        place(&mut packer, 1, (30, 20));
        let pinned_bottom = place(&mut packer, 2, (30, 9));
        packer.end_frame();
        assert_eq!(packer.get(&2).map(|(l, _)| l), Some(pinned_bottom));

        // Evict top 21-tall shelf via a 12-tall glyph (splits into 13 + 8 empty),
        // then place a 15-tall glyph (within +25% of 13): extends shelf 0 from
        // 13 -> 16 (+3 px) into the adjacent 8-tall empty shelf instead of opening
        // a second shelf.
        let g3 = place(&mut packer, 3, (10, 12));
        assert_eq!(at(g3), (1, 1));
        assert!(packer.has_room(10, 15));
        let g4 = place(&mut packer, 4, (10, 15));
        assert_eq!(at(g4), (12, 1));
        assert_eq!(packer.get(&3).map(|(l, _)| l), Some(g3));
        assert_eq!(packer.get(&2).map(|(l, _)| l), Some(pinned_bottom));
    }

    #[test]
    fn a_pinned_shelf_grows_downward_and_reclaims_a_dead_gap() {
        // Minimal regression for proptest seed f3e35071: shelf 1 (y=15..40,
        // h=25, x_cursor=36) holds live key 36 plus dead keys 1 and 8, with 24
        // free rows below it. A 27x25 glyph (padded 28x26) is too wide for the
        // tail (1+36+28=65 > 64) and 1 px too tall for the shelf, so it must
        // both grow shelf 1 downward and reclaim dead key 8's gap.
        let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 64, 1);
        place(&mut packer, 7, (11, 13));
        place(&mut packer, 6, (1, 1));
        place(&mut packer, 1, (1, 24));
        let live = place(&mut packer, 36, (1, 14));
        let dead = place(&mut packer, 8, (31, 14));
        packer.end_frame();

        assert_eq!(packer.get(&36).map(|(l, _)| l), Some(live));
        assert!(packer.has_room(27, 25));
        let placed = place(&mut packer, 2, (27, 25));
        assert_eq!(at(placed), (dead.x, live.y));
        assert_eq!(packer.get(&36).map(|(l, _)| l), Some(live));
        assert!(packer.get(&8).is_none());
        assert!(packer.take_freed_rects().contains(&dead));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug, Clone)]
    enum Op {
        Insert(u32, u32, u32),
        Get(u32),
        EndFrame,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            6 => (0_u32..64, 0_u32..40, 0_u32..40).prop_map(|(k, w, h)| Op::Insert(k, w, h)),
            3 => (0_u32..64).prop_map(Op::Get),
            1 => Just(Op::EndFrame),
        ]
    }

    /// Whether two padded placements share a texel.
    fn overlap(a: GlyphLocation, b: GlyphLocation, padding: u32) -> bool {
        a.x < b.x + b.width + padding
            && b.x < a.x + a.width + padding
            && a.y < b.y + b.height + padding
            && b.y < a.y + a.height + padding
    }

    proptest! {
        /// Whatever the sequence, placed glyphs stay inside the square, apart
        /// and clear of its edges, and a glyph used in the current frame keeps
        /// its place until the frame ends.
        #[test]
        fn placements_stay_apart_and_pinned_glyphs_stay_put(
            ops in proptest::collection::vec(op(), 1..300),
        ) {
            const PADDING: u32 = 1;
            let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(32, 128, PADDING);
            let mut pinned: HashMap<u32, GlyphLocation> = HashMap::new();
            for op in ops {
                match op {
                    Op::Insert(key, width, height) => {
                        if let Ok(location) = packer.insert(key, width, height, ()) {
                            pinned.insert(key, location);
                        }
                    }
                    Op::Get(key) => {
                        if let Some((location, _)) = packer.get(&key) {
                            pinned.insert(key, location);
                        }
                    }
                    Op::EndFrame => {
                        packer.end_frame();
                        pinned.clear();
                    }
                }
                for (key, location) in &pinned {
                    let held = packer.entries.get(key).map(|entry| entry.location);
                    prop_assert_eq!(held, Some(*location), "glyph {} moved mid-frame", key);
                }
                let side = packer.side();
                let placed: Vec<GlyphLocation> = packer
                    .entries
                    .values()
                    .map(|entry| entry.location)
                    .filter(|location| !location.is_empty())
                    .collect();
                for (i, a) in placed.iter().enumerate() {
                    prop_assert!(
                        a.x >= PADDING
                            && a.y >= PADDING
                            && a.x + a.width + PADDING <= side
                            && a.y + a.height + PADDING <= side,
                        "{:?} reaches within {} texels of the {}-texel square's edge",
                        a,
                        PADDING,
                        side
                    );
                    for b in &placed[i + 1..] {
                        prop_assert!(!overlap(*a, *b, PADDING), "{:?} overlaps {:?}", a, b);
                    }
                }
            }
        }

        /// `has_room` answers what `insert` then does, whatever came before,
        /// and a size refused in a frame has no room until the frame ends:
        /// the two facts `refuses` answers from.
        #[test]
        fn room_is_foretold_and_only_shrinks_within_a_frame(
            ops in proptest::collection::vec(op(), 1..300),
        ) {
            let mut packer: ShelfPacker<u32, ()> = ShelfPacker::new(16, 64, 1);
            let mut refused: Vec<(u32, u32)> = Vec::new();
            for op in ops {
                match op {
                    Op::Insert(key, width, height) => {
                        if !packer.entries.contains_key(&key) {
                            let room = packer.has_room(width, height);
                            let placed = packer.insert(key, width, height, ()).is_ok();
                            prop_assert_eq!(room, placed, "{}x{} under key {}", width, height, key);
                            if !placed {
                                refused.push((width, height));
                            }
                        }
                    }
                    Op::Get(key) => {
                        packer.get(&key);
                    }
                    Op::EndFrame => {
                        packer.end_frame();
                        refused.clear();
                    }
                }
                for &(width, height) in &refused {
                    prop_assert!(
                        !packer.has_room(width, height),
                        "{}x{} was refused this frame and now has room",
                        width,
                        height
                    );
                }
            }
        }

        /// Multi-page invariant: across arbitrary sequences of inserts, gets,
        /// and frame ends, placed glyphs stay inside their page's bounds,
        /// never overlap on the same page, pinned glyphs never move mid-frame,
        /// and `has_room` matches `insert` exactly.
        #[test]
        fn paged_placements_stay_apart_and_has_room_is_exact(
            ops in proptest::collection::vec(op(), 1..350),
        ) {
            const PADDING: u32 = 1;
            const MAX_PAGES: u32 = 3;
            let mut packer: PagedShelfPacker<u32, ()> =
                PagedShelfPacker::new(16, 32, PADDING, MAX_PAGES);
            let mut pinned: HashMap<u32, GlyphLocation> = HashMap::new();
            let mut refused: Vec<(u32, u32)> = Vec::new();

            for op in ops {
                match op {
                    Op::Insert(key, width, height) => {
                        let already_present = packer.pages.iter().any(|p| p.packer.entries.contains_key(&key));
                        if !already_present {
                            let room = packer.has_room(width, height);
                            let res = packer.insert(key, width, height, ());
                            prop_assert_eq!(room, res.is_ok(), "{}x{} under key {}", width, height, key);
                            match res {
                                Ok(loc) => {
                                    pinned.insert(key, loc);
                                }
                                Err(Full) => {
                                    refused.push((width, height));
                                }
                            }
                        } else if let Ok(loc) = packer.insert(key, width, height, ()) {
                            pinned.insert(key, loc);
                        }
                    }
                    Op::Get(key) => {
                        if let Some((loc, _)) = packer.get(&key) {
                            pinned.insert(key, loc);
                        }
                    }
                    Op::EndFrame => {
                        packer.end_frame();
                        pinned.clear();
                        refused.clear();
                    }
                }

                prop_assert!(packer.page_count() >= 1 && packer.page_count() <= MAX_PAGES);
                for (key, loc) in &pinned {
                    let held = packer
                        .pages
                        .get(loc.page as usize)
                        .and_then(|p| p.packer.entries.get(key))
                        .map(|e| e.location);
                    prop_assert_eq!(held, Some(*loc), "glyph {} moved mid-frame", key);
                }
                for &(w, h) in &refused {
                    prop_assert!(!packer.has_room(w, h));
                }
                for (page_idx, page) in packer.pages.iter().enumerate() {
                    let side = page.packer.side();
                    let placed: Vec<GlyphLocation> = page
                        .packer
                        .entries
                        .values()
                        .map(|e| e.location)
                        .filter(|l| !l.is_empty())
                        .collect();
                    for (i, a) in placed.iter().enumerate() {
                        prop_assert_eq!(a.page, page_idx as u32);
                        prop_assert!(
                            a.x >= PADDING
                                && a.y >= PADDING
                                && a.x + a.width + PADDING <= side
                                && a.y + a.height + PADDING <= side
                        );
                        for b in &placed[i + 1..] {
                            prop_assert!(!overlap(*a, *b, PADDING), "{:?} overlaps {:?}", a, b);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn page_zero_grows_to_max_side_before_spilling() {
        let mut packer: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(16, 32, 1, 4);
        assert_eq!(packer.side(), 16);
        assert_eq!(packer.page_count(), 1);

        // Two 14x14 glyphs don't fit in 16x16 (padding 1 -> 15x15 per glyph),
        // so page 0 must grow to 32x32 before allocating page 1.
        let a = packer.insert(1, 14, 14, ()).unwrap();
        let b = packer.insert(2, 14, 14, ()).unwrap();
        assert_eq!(a.page, 0);
        assert_eq!(b.page, 0);
        assert_eq!(packer.side(), 32);
        assert_eq!(packer.page_count(), 1);

        // Filling 32x32 (four 14x14 glyphs = 2x2) stays on page 0.
        let c = packer.insert(3, 14, 14, ()).unwrap();
        let d = packer.insert(4, 14, 14, ()).unwrap();
        assert_eq!((c.page, d.page), (0, 0));
        assert_eq!(packer.page_count(), 1);

        // Fifth 14x14 glyph in the same frame spills to page 1 at max_side (32).
        let e = packer.insert(5, 14, 14, ()).unwrap();
        assert_eq!(e.page, 1);
        assert_eq!(packer.page_count(), 2);
        assert_eq!(packer.side(), 32);
        // All four glyphs on page 0 are still resident and intact.
        for k in 1..=4 {
            assert_eq!(packer.get(&k).unwrap().0.page, 0);
        }
    }

    #[test]
    fn hot_shelf_grace_protects_recent_shelves_and_reclaims_cold_before_spilling() {
        // Page size 32x32 (fits four 14x14 glyphs across two shelves), up to 3 pages.
        let mut packer: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(32, 32, 1, 3);
        for k in 1..=4 {
            assert_eq!(packer.insert(k, 14, 14, ()).unwrap().page, 0);
        }
        assert_eq!(packer.page_count(), 1);

        // Advance HOT_SHELF_GRACE_FRAMES - 1 frames: page 0's shelves are still
        // hot (age < HOT_SHELF_GRACE_FRAMES), so inserting a 5th glyph must
        // spill to page 1 rather than evicting page 0's hot shelves.
        for _ in 0..(HOT_SHELF_GRACE_FRAMES - 1) {
            packer.end_frame();
        }
        let gen_before = packer.generation();
        let spilled = packer.insert(5, 14, 14, ()).unwrap();
        assert_eq!(
            spilled.page, 1,
            "hot shelves must trigger spill instead of eviction"
        );
        assert_eq!(packer.page_count(), 2);
        assert_eq!(
            packer.generation(),
            gen_before,
            "spilling must not evict hot glyphs"
        );
        assert_eq!(packer.stats().eviction_events, 0);
        // Original glyphs on page 0 are still present.
        for k in 1..=4 {
            assert!(packer.get(&k).is_some());
        }

        // Now test cold reclamation BEFORE spilling: fresh packer, fill page 0,
        // advance HOT_SHELF_GRACE_FRAMES frames so all shelves on page 0 are
        // cold (age >= HOT_SHELF_GRACE_FRAMES). Inserting a new glyph must
        // reclaim a cold shelf on page 0 without allocating page 1.
        let mut cold: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(32, 32, 1, 3);
        for k in 1..=4 {
            assert_eq!(cold.insert(k, 14, 14, ()).unwrap().page, 0);
        }
        for _ in 0..HOT_SHELF_GRACE_FRAMES {
            cold.end_frame();
        }
        let gen_before = cold.generation();
        let reclaimed = cold.insert(5, 14, 14, ()).unwrap();
        assert_eq!(
            reclaimed.page, 0,
            "cold shelves must be reclaimed before spilling"
        );
        assert_eq!(
            cold.page_count(),
            1,
            "no spill page should be allocated when cold shelves exist"
        );
        assert!(cold.generation() > gen_before);
        assert!(cold.stats().eviction_events >= 1);
        assert!(!cold.take_freed_rows().is_empty());
    }

    #[test]
    fn global_lru_evicts_across_pages_at_page_cap_and_refuses_when_all_pinned() {
        // 2 pages of 32x32, each holds four 14x14 glyphs (8 total).
        let mut packer: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(32, 32, 1, 2);
        for k in 1..=4 {
            assert_eq!(packer.insert(k, 14, 14, ()).unwrap().page, 0);
        }
        for k in 5..=8 {
            assert_eq!(packer.insert(k, 14, 14, ()).unwrap().page, 1);
        }
        assert_eq!(packer.page_count(), 2);

        // Same frame: all shelves across both pages are pinned -> 9th glyph is refused.
        assert_eq!(packer.insert(9, 14, 14, ()), Err(Full));
        assert!(packer.refuses(&9));
        assert!(!packer.has_room(14, 14));

        // Next frame (age = 1 < HOT_SHELF_GRACE_FRAMES, but we are at max_pages):
        // Phase 5 global LRU must evict from page 0/1 to make room.
        packer.end_frame();
        assert!(!packer.refuses(&9));
        assert!(packer.has_room(14, 14));
        let placed = packer.insert(9, 14, 14, ()).unwrap();
        assert!(placed.page < 2);
        assert_eq!(packer.page_count(), 2);
        assert!(packer.stats().eviction_events >= 1);
    }

    #[test]
    fn idle_spill_pages_release_after_grace_and_keep_pins_them() {
        // 3 pages of 32x32, each holds four 14x14 glyphs.
        let mut packer: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(32, 32, 1, 3);
        let mut page1_locs = Vec::new();
        let mut page2_locs = Vec::new();

        for k in 1..=4 {
            let loc = packer.insert(k, 14, 14, ()).unwrap();
            assert_eq!(loc.page, 0);
        }
        for k in 5..=8 {
            let loc = packer.insert(k, 14, 14, ()).unwrap();
            assert_eq!(loc.page, 1);
            page1_locs.push(loc);
        }
        for k in 9..=12 {
            let loc = packer.insert(k, 14, 14, ()).unwrap();
            assert_eq!(loc.page, 2);
            page2_locs.push(loc);
        }
        let page1_rows = AtlasRows::of(page1_locs.iter().map(|l| (l.page, l.uv())));
        let _page2_rows = AtlasRows::of(page2_locs.iter().map(|l| (l.page, l.uv())));
        assert_eq!(packer.page_count(), 3);

        // Keep page 1 alive via `keep(&AtlasRows)` (simulating TextInstanceCache hits)
        // while letting page 2 sit idle.
        for frame_idx in 0..IDLE_ATLAS_PAGE_FRAMES {
            packer.keep(&page1_rows);
            packer.end_frame();
            assert_eq!(
                packer.page_count(),
                3,
                "page 2 must stay alive before frame {IDLE_ATLAS_PAGE_FRAMES} (at {frame_idx})"
            );
        }

        // One more frame completes IDLE_ATLAS_PAGE_FRAMES idle frames for page 2
        // (touched on frame 0, checked at end_frame of frame IDLE_ATLAS_PAGE_FRAMES).
        let gen_before = packer.generation();
        packer.keep(&page1_rows);
        packer.end_frame();
        assert_eq!(
            packer.page_count(),
            2,
            "trailing idle page 2 must be released after IDLE_ATLAS_PAGE_FRAMES"
        );
        assert!(
            packer.generation() > gen_before,
            "releasing a non-empty spill page must bump generation"
        );
        // Page 1 stayed alive because `keep(&page1_rows)` updated its last_used.
        assert!(packer.get(&5).is_some());
        // Page 2 glyphs are gone.
        assert!(packer.get(&9).is_none());

        // Now let page 1 go completely idle for IDLE_ATLAS_PAGE_FRAMES + 1 frames.
        for _ in 0..=IDLE_ATLAS_PAGE_FRAMES {
            packer.end_frame();
        }
        assert_eq!(
            packer.page_count(),
            1,
            "page 1 must release once idle, while page 0 stays resident"
        );
        // Page 0 remains resident even after 500 more idle frames.
        for _ in 0..500 {
            packer.end_frame();
        }
        assert_eq!(packer.page_count(), 1);
        assert!(packer.get(&1).is_some());

        // Verify a middle idle page is NOT released while a higher page is active.
        let mut mid: PagedShelfPacker<u32, ()> = PagedShelfPacker::new(32, 32, 1, 3);
        let mut p2_locs = Vec::new();
        for k in 1..=12 {
            let loc = mid.insert(k, 14, 14, ()).unwrap();
            if loc.page == 2 {
                p2_locs.push(loc);
            }
        }
        let p2_rows = AtlasRows::of(p2_locs.iter().map(|l| (l.page, l.uv())));
        assert_eq!(mid.page_count(), 3);
        for _ in 0..(IDLE_ATLAS_PAGE_FRAMES + 10) {
            mid.keep(&p2_rows);
            mid.end_frame();
        }
        assert_eq!(
            mid.page_count(),
            3,
            "non-trailing idle page 1 must not be popped while page 2 is active"
        );
    }
}
