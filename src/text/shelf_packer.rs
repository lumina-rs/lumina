//! Shelf packing for the glyph atlases, apart from their textures.
//!
//! A packer places glyph rectangles in rows ("shelves") across a square
//! `side` texels wide, and finds each again by key. It is the cache policy of
//! both atlases, kept free of the GPU so it can be tested here:
//!
//! - **Growth.** A glyph that fits nowhere doubles the square, up to its
//!   maximum. Placements are texel positions, so growth moves none of them.
//! - **Frames.** A frame runs from one [`end_frame`](ShelfPacker::end_frame)
//!   to the next. A glyph looked up, placed or [kept](ShelfPacker::keep) in a
//!   frame pins its shelf until the frame ends: the frame's draws are recorded
//!   but not yet submitted, and a texel write lands before them.
//! - **Eviction.** At its maximum, the packer frees whole shelves the frame
//!   has not used, least recently used first, until the glyph fits.
//! - **Refusals.** A glyph is refused only when the frame's own glyphs fill the
//!   largest square, or it is larger than the square. Its size is remembered
//!   while frames keep asking for it, so [`refuses`](ShelfPacker::refuses)
//!   answers the next request without the glyph's texels being made again.
//!
//! Every glyph has `padding` blank texels on all four sides, the square's edges
//! included: a sampler clamps to the texture's edge, so a glyph touching it
//! would read its own edge texels again past them. Texels nothing occupies are
//! blank — a new texture is zeroed, and the rows of an evicted shelf are
//! [handed back](ShelfPacker::take_freed_rows) for the atlas to clear — so a
//! glyph's padding samples as nothing, wherever it lands.

use std::collections::HashMap;
use std::hash::Hash;
use std::ops::Range;

use super::atlas::{AtlasStats, GlyphLocation, grown_size};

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

/// The shelves a run's glyphs sit on, by top edge: what drawing the run again
/// from cached placements must [keep](ShelfPacker::keep) resident.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AtlasRows(Vec<u32>);

impl AtlasRows {
    /// The rows under glyph rectangles `[x0, y0, x1, y1]`, in texels.
    ///
    /// Every glyph on a shelf is placed at the shelf's top edge, so `y0` names
    /// the shelf.
    pub(crate) fn of(rects: impl IntoIterator<Item = [f32; 4]>) -> Self {
        let mut rows: Vec<u32> = rects.into_iter().map(|rect| rect[1] as u32).collect();
        rows.sort_unstable();
        rows.dedup();
        Self(rows)
    }
}

/// Places glyphs in shelves and decides what to grow and what to evict; the
/// atlas that owns it moves the texels. See the [module docs](self).
pub(crate) struct ShelfPacker<K, V> {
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
    /// An empty square `side` texels wide that may grow to `max_side`, with
    /// `padding` texels around every glyph.
    pub(crate) fn new(side: u32, max_side: u32, padding: u32) -> Self {
        Self {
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

    /// The square's side, in texels.
    pub(crate) fn side(&self) -> u32 {
        self.side
    }

    /// The side the square may grow to, in texels.
    pub(crate) fn max_side(&self) -> u32 {
        self.max_side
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

    /// Pins the shelves under `rows` for the current frame.
    ///
    /// Rows read before the [generation](Self::generation) last changed may
    /// name shelves that have since been freed; those pin nothing.
    pub(crate) fn keep(&mut self, rows: &AtlasRows) {
        for &y in &rows.0 {
            if let Ok(index) = self.shelves.binary_search_by_key(&y, |shelf| shelf.y)
                && let Some(shelf) = self.shelves.get_mut(index)
                && !shelf.is_empty()
            {
                shelf.last_used = self.frame;
                shelf.kept_frame = Some(self.frame);
            }
        }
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
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.refused.retain(|_, refusal| refusal.frame == frame);
        self.frame += 1;
    }

    /// Counts for monitoring.
    pub(crate) fn stats(&self) -> AtlasStats {
        AtlasStats {
            current_size: self.side,
            max_size: self.max_side,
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
    fn has_room(&self, width: u32, height: u32) -> bool {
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
        // Shelves tile the square from its top padding down, so a band of free
        // shelves runs from where the last used shelf ended.
        let mut used_end = self.padding;
        for shelf in &self.shelves {
            let end = shelf.y.saturating_add(shelf.height);
            if shelf.is_empty() || shelf.last_used < self.frame {
                if end.saturating_sub(used_end) >= padded_height {
                    return true;
                }
            } else {
                if shelf.height >= padded_height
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
            .find_pinned_shelf_gap(padded_width, padded_height, self.max_side, u32::MAX)
            .is_some()
        {
            return true;
        }
        // Check if any pinned shelf with horizontal room (either past
        // `x_cursor` or in a reclaimable dead gap when not bulk-kept) can grow
        // downward into contiguous free/unpinned space immediately below it.
        for (i, shelf) in self.shelves.iter().enumerate() {
            if shelf.is_empty() || shelf.last_used < self.frame || shelf.height >= padded_height {
                continue;
            }
            let fits_horizontally = self
                .padding
                .saturating_add(shelf.x_cursor)
                .saturating_add(padded_width)
                <= self.max_side
                || self
                    .find_gap_on_shelf(i, padded_width, self.max_side)
                    .is_some();
            if !fits_horizontally {
                continue;
            }
            let mut free_end = shelf.y.saturating_add(shelf.height);
            let mut reached_bottom = true;
            for next in &self.shelves[i + 1..] {
                if next.is_empty() || next.last_used < self.frame {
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

    /// Grows an existing current-frame shelf downward into an immediately
    /// following empty shelf (or, when `!tight_only`, open bottom space) so a
    /// slightly taller glyph joins the shelf instead of carving a redundant
    /// nearly-empty shelf. Existing glyphs on the shelf are top-anchored at
    /// `shelf.y` and never move.
    ///
    /// When `!tight_only` (after all unpinned shelves have been evicted), a
    /// non-bulk-kept shelf whose tail lacks room may also reclaim a dead
    /// horizontal gap while growing downward; this keeps `has_room` monotonic
    /// within a frame when a narrower tall glyph later grows the same shelf.
    fn try_grow_shelf_downward(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
        tight_only: bool,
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
                self.find_gap_on_shelf(i, padded_width, side)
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
            return self.place_in_pinned_shelf_gap(index, x, width, height, padded_width);
        }
        let y = self.shelves[index].y;
        self.shelves[index].x_cursor += padded_width;
        self.shelves[index].last_used = frame;
        Some(GlyphLocation {
            x,
            y,
            width,
            height,
        })
    }

    /// Finds the leftmost horizontal position `x` of at least `padded_width`
    /// texels between live (`last_used == self.frame`) glyphs on `index` (up to
    /// `limit`), returning `None` if the shelf is empty, unpinned, or bulk-kept.
    fn find_gap_on_shelf(&self, index: usize, padded_width: u32, limit: u32) -> Option<u32> {
        let frame = self.frame;
        let padding = self.padding;
        let shelf = self.shelves.get(index)?;
        if shelf.is_empty() || shelf.last_used != frame || shelf.kept_frame == Some(frame) {
            return None;
        }
        let y = shelf.y;
        let mut live: Vec<(u32, u32)> = self
            .entries
            .values()
            .filter_map(|entry| {
                let loc = entry.location;
                (!loc.is_empty() && loc.y == y && entry.last_used == frame).then_some((
                    loc.x,
                    loc.x.saturating_add(loc.width).saturating_add(padding),
                ))
            })
            .collect();
        live.sort_unstable_by_key(|&(x, _)| x);
        let mut cursor = padding;
        for &(lx, lx_end) in &live {
            if cursor.saturating_add(padded_width) <= lx {
                return Some(cursor);
            }
            cursor = cursor.max(lx_end);
        }
        (cursor.saturating_add(padded_width) <= limit).then_some(cursor)
    }

    /// Finds the best-fit horizontal gap of at least `padded_width` texels
    /// between live (`last_used == self.frame`) glyphs on a pinned shelf that
    /// is tall enough for `padded_height` and was not bulk-pinned by `keep()`.
    fn find_pinned_shelf_gap(
        &self,
        padded_width: u32,
        padded_height: u32,
        limit: u32,
        max_shelf_height: u32,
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
            if let Some(x) = self.find_gap_on_shelf(index, padded_width, limit) {
                return Some((index, x));
            }
        }
        None
    }

    /// Reclaims dead (`last_used < self.frame`) entries overlapping a horizontal
    /// gap on a pinned shelf when every shelf is pinned at `max_side`, so stale
    /// glyphs from earlier frames sharing a shelf with live hits cannot exhaust
    /// the atlas.
    fn reclaim_on_pinned_shelf(
        &mut self,
        width: u32,
        height: u32,
        (padded_width, padded_height): (u32, u32),
        max_shelf_height: u32,
    ) -> Option<GlyphLocation> {
        let (index, x) =
            self.find_pinned_shelf_gap(padded_width, padded_height, self.side, max_shelf_height)?;
        self.place_in_pinned_shelf_gap(index, x, width, height, padded_width)
    }

    /// Places a glyph at `(x, self.shelves[index].y)`, evicting any dead
    /// (`last_used < self.frame`) entries on that shelf overlapping
    /// `[x, x + padded_width)`.
    fn place_in_pinned_shelf_gap(
        &mut self,
        index: usize,
        x: u32,
        width: u32,
        height: u32,
        padded_width: u32,
    ) -> Option<GlyphLocation> {
        let frame = self.frame;
        let padding = self.padding;
        let y = self.shelves.get(index)?.y;
        let slot_end = x.saturating_add(padded_width);

        let mut evicted_glyphs = 0u64;
        let mut evicted_texels = 0u64;
        self.entries.retain(|_, entry| {
            let loc = entry.location;
            if loc.is_empty() || loc.y != y || entry.last_used == frame {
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
        })
    }

    /// Room for a glyph without growing or evicting: on the shelf it wastes the
    /// least height on, else on a new shelf at the bottom.
    ///
    /// At the maximum a glyph joins only shelves the frame already uses. A gap
    /// on any other shelf would pin that shelf's glyphs from earlier frames for
    /// this one, and since shelves are evicted whole, a frame's glyphs spread
    /// across such gaps leave nothing to evict for the rest of it.
    fn allocate(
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

        // At max_side, before burning vertical space by splitting an empty
        // shelf or opening a brand-new shelf, prefer (1) reclaiming dead glyph
        // slots on an already-pinned shelf of matching height (within 2×), or
        // (2) growing a pinned shelf slightly downward (+<=25%) into an
        // adjacent empty shelf instead of carving a staircase of nearly-empty
        // shelves (e.g. 447 -> 466 -> 490 px).
        if !can_grow && fit.is_none_or(|idx| self.shelves[idx].is_empty()) {
            if let Some(location) = self.reclaim_on_pinned_shelf(
                width,
                height,
                (padded_width, padded_height),
                padded_height.saturating_mul(2),
            ) {
                return Some(location);
            }
            if let Some(location) =
                self.try_grow_shelf_downward(width, height, (padded_width, padded_height), true)
            {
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

    /// Frees the least recently used shelf the current frame has not used.
    /// Returns `false` when every shelf holding glyphs is pinned.
    fn evict_least_recent(&mut self) -> bool {
        let frame = self.frame;
        let Some(index) = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, shelf)| !shelf.is_empty() && shelf.last_used < frame)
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
        let rows = AtlasRows::of([[1.0, kept.y as f32, 31.0, 15.0]]);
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
            [0.0, 12.0, 4.0, 20.0],
            [5.0, 0.0, 9.0, 8.0],
            [10.0, 12.0, 14.0, 19.0],
        ]);
        assert_eq!(rows, AtlasRows(vec![0, 12]));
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
        let rows = AtlasRows::of([[1.0, g1.y as f32, 15.0, 15.0]]);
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
    }
}
