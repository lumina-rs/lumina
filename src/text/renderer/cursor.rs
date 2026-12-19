//! Hit testing, cursor navigation, selection rects, and IME preedit helpers.

use cosmic_text::{Buffer, FontSystem};

use crate::text::bidi;

use super::*;

/// Cursor affinity indicates which side of a grapheme boundary the cursor prefers.
///
/// This is important at line wraps where a cursor position could visually appear
/// at the end of one line or the beginning of the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CursorAffinity {
    /// Cursor prefers the position before/upstream of the grapheme.
    Before,
    /// Cursor prefers the position after/downstream of the grapheme.
    #[default]
    After,
}

/// A cursor position within text content.
///
/// Represents a position in the text buffer with enough information
/// to both edit text and render a visual caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextCursor {
    /// Byte index in the source text string.
    pub index: usize,
    /// Line index (0-based).
    pub line: usize,
    /// Cursor affinity for ambiguous positions (e.g., at line wrap).
    pub affinity: CursorAffinity,
}

impl TextCursor {
    /// Creates a new cursor at the given byte index.
    pub fn new(index: usize) -> Self {
        Self {
            index,
            line: 0,
            affinity: CursorAffinity::After,
        }
    }

    /// Creates a cursor with full positioning information.
    pub fn with_line(index: usize, line: usize, affinity: CursorAffinity) -> Self {
        Self {
            index,
            line,
            affinity,
        }
    }
}

/// A text selection represented as a range of byte indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSelection {
    /// The anchor point (where selection started).
    pub anchor: usize,
    /// The active point (where cursor currently is).
    pub active: usize,
}

impl TextSelection {
    /// Creates a new selection (or cursor if anchor == active).
    pub fn new(anchor: usize, active: usize) -> Self {
        Self { anchor, active }
    }

    /// Creates a collapsed selection (cursor with no selection).
    pub fn cursor(index: usize) -> Self {
        Self {
            anchor: index,
            active: index,
        }
    }

    /// Returns true if this is a collapsed cursor (no selection).
    pub fn is_cursor(&self) -> bool {
        self.anchor == self.active
    }

    /// Returns true if there is an active selection.
    pub fn is_selection(&self) -> bool {
        self.anchor != self.active
    }

    /// Returns the selection as an ordered range (start..end).
    pub fn range(&self) -> Range<usize> {
        if self.anchor <= self.active {
            self.anchor..self.active
        } else {
            self.active..self.anchor
        }
    }

    /// Returns the start of the selection (minimum of anchor/active).
    pub fn start(&self) -> usize {
        self.anchor.min(self.active)
    }

    /// Returns the end of the selection (maximum of anchor/active).
    pub fn end(&self) -> usize {
        self.anchor.max(self.active)
    }

    /// Returns the length of the selection.
    pub fn len(&self) -> usize {
        self.end() - self.start()
    }

    /// Returns true if the selection is empty (no characters selected).
    pub fn is_empty(&self) -> bool {
        self.anchor == self.active
    }
}

/// Computes the raw (prefix-stripped) absolute UTF-8 byte offset of the start
/// of each logical line in `buffer` plus the total raw byte length.
fn line_byte_offsets(buffer: &Buffer) -> (Vec<usize>, usize) {
    bidi::raw_line_byte_offsets(buffer)
}

impl TextRenderer {
    // =========================================================================
    // Hit Testing & Cursor Positioning
    // =========================================================================

    /// Maps a screen position to a text cursor location.
    ///
    /// Given a position in **logical pixels** relative to the text origin,
    /// returns the cursor position within the text buffer. This is the foundation
    /// for click-to-position cursor placement.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `x` - X position relative to text origin, in logical pixels
    /// * `y` - Y position relative to text origin, in logical pixels
    ///
    /// # Returns
    /// A [`TextCursor`] containing the byte index, line, and affinity,
    /// or `None` if the position is outside all text content.
    ///
    /// # Example
    /// ```ignore
    /// // On mouse click at (local_x, local_y) relative to text origin
    /// if let Some(cursor) = text_renderer.hit_test(&buffer, local_x, local_y) {
    ///     text_state.cursor_index = cursor.index;
    /// }
    /// ```
    pub fn hit_test(&self, buffer: &Buffer, x: f32, y: f32) -> Option<TextCursor> {
        let scale = self.scale_factor;

        // Convert logical to physical for cosmic_text
        let phys_x = x * scale;
        let phys_y = y * scale;

        // cosmic_text::Buffer::hit returns a Cursor with line/index/affinity
        // NOTE: hit.index is line-relative in the shaped line; strip any
        // injected directional prefix before converting to a raw offset.
        let hit = buffer.hit(phys_x, phys_y)?;

        let (offsets, _) = line_byte_offsets(buffer);
        let absolute_offset = offsets.get(hit.line).copied().unwrap_or(0);
        let prefix = buffer
            .lines
            .get(hit.line)
            .map_or(0, bidi::line_prefix_bytes);
        let absolute_index = absolute_offset + hit.index.saturating_sub(prefix);

        let affinity = match hit.affinity {
            cosmic_text::Affinity::Before => CursorAffinity::Before,
            cosmic_text::Affinity::After => CursorAffinity::After,
        };

        Some(TextCursor {
            index: absolute_index,
            line: hit.line,
            affinity,
        })
    }

    /// Gets the visual position of a cursor for caret rendering.
    ///
    /// Given a byte index in the text, returns the position and height
    /// for drawing a blinking caret in **logical pixels**.
    ///
    /// Handles LTR, RTL, and mixed bidirectional runs: for RTL glyphs, logical
    /// start sits at the right edge (`glyph.x + glyph.w`) and logical end at
    /// the left edge (`glyph.x`); empty lines place the caret at the line's
    /// alignment/direction origin.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Byte index in the source text
    ///
    /// # Returns
    /// `(x, y, height)` in logical pixels for drawing the caret,
    /// or `None` if the buffer has no layout runs.
    ///
    /// # Example
    /// ```ignore
    /// if let Some((x, y, height)) = text_renderer.get_cursor_pos(&buffer, cursor_index) {
    ///     draw_caret(text_origin_x + x, text_origin_y + y, height);
    /// }
    /// ```
    pub fn get_cursor_pos(&self, buffer: &Buffer, index: usize) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / self.scale_factor;
        let (line_byte_offsets, _) = line_byte_offsets(buffer);

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);
            let stops = bidi::visual_stops_for_run(buffer, &run, line_offset, inv_scale);
            let y = run.line_top * inv_scale;
            let height = run.line_height * inv_scale;

            if let Some(stop) = stops.iter().find(|s| s.byte == index) {
                return Some((stop.x, y, height));
            }

            // Index inside a multi-byte cluster / ligature on this run: place
            // the caret at that glyph's logical trailing edge.
            let line = buffer.lines.get(run.line_i);
            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let raw = line.map_or(glyph.start..glyph.end, |l| bidi::glyph_raw_range(l, glyph));
                let abs_start = line_offset + raw.start;
                let abs_end = line_offset + raw.end;
                if index > abs_start && index <= abs_end {
                    let x = bidi::glyph_trailing_x(glyph) * inv_scale;
                    return Some((x, y, height));
                }
            }
        }

        // Fallback: cursor past the end of text — use the logically last glyph
        // on the last visual run, or the empty-line origin if the last run has
        // no visible glyphs.
        if let Some(run) = buffer.layout_runs().last() {
            let line = buffer.lines.get(run.line_i);
            let y = run.line_top * inv_scale;
            let height = run.line_height * inv_scale;
            let last_logical = run
                .glyphs
                .iter()
                .filter(|g| !line.is_some_and(|l| bidi::is_prefix_glyph(l, g)))
                .max_by_key(|g| line.map_or(g.end, |l| bidi::glyph_raw_range(l, g).end));
            let x = match last_logical {
                Some(glyph) => bidi::glyph_trailing_x(glyph) * inv_scale,
                None => bidi::empty_line_cursor_x(buffer, run.line_i, inv_scale),
            };
            return Some((x, y, height));
        }

        None
    }

    /// Gets the visual caret position for `index` disambiguating bidi run seams
    /// and line-wrap boundaries using [`CursorAffinity`].
    ///
    /// - [`CursorAffinity::Before`] attaches the caret to the character ending
    ///   at `index` (its logical trailing edge).
    /// - [`CursorAffinity::After`] attaches the caret to the character starting
    ///   at `index` (its logical leading edge).
    pub fn get_cursor_pos_with_affinity(
        &self,
        buffer: &Buffer,
        index: usize,
        affinity: CursorAffinity,
    ) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / self.scale_factor;
        let (line_byte_offsets, _) = line_byte_offsets(buffer);
        let mut fallback: Option<(f32, f32, f32)> = None;

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);
            let line = buffer.lines.get(run.line_i);
            let y = run.line_top * inv_scale;
            let height = run.line_height * inv_scale;

            let mut matched_start: Option<f32> = None;
            let mut matched_end: Option<f32> = None;

            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let raw = line.map_or(glyph.start..glyph.end, |l| bidi::glyph_raw_range(l, glyph));
                let abs_start = line_offset + raw.start;
                let abs_end = line_offset + raw.end;
                if abs_start == index && matched_start.is_none() {
                    matched_start = Some(bidi::glyph_leading_x(glyph) * inv_scale);
                }
                if abs_end == index && matched_end.is_none() {
                    matched_end = Some(bidi::glyph_trailing_x(glyph) * inv_scale);
                }
            }

            let (preferred, secondary) = match affinity {
                CursorAffinity::Before => (matched_end, matched_start),
                CursorAffinity::After => (matched_start, matched_end),
            };
            if let Some(x) = preferred {
                return Some((x, y, height));
            }
            if fallback.is_none()
                && let Some(x) = secondary
            {
                fallback = Some((x, y, height));
            }
        }

        fallback.or_else(|| self.get_cursor_pos(buffer, index))
    }

    /// Moves the cursor one grapheme/cluster visually to the left, crossing
    /// bidirectional run boundaries in visual order.
    ///
    /// At the leftmost edge of a visual row, wraps to the adjacent row in
    /// reading order (previous row in LTR paragraphs, next row in RTL
    /// paragraphs). Returns `None` when the buffer has no visual rows.
    pub fn move_cursor_visual_left(&self, buffer: &Buffer, index: usize) -> Option<usize> {
        self.move_cursor_visual(buffer, TextCursor::new(index), -1)
            .map(|c| c.index)
    }

    /// Moves the cursor one grapheme/cluster visually to the right, crossing
    /// bidirectional run boundaries in visual order.
    ///
    /// At the rightmost edge of a visual row, wraps to the adjacent row in
    /// reading order (next row in LTR paragraphs, previous row in RTL
    /// paragraphs). Returns `None` when the buffer has no visual rows.
    pub fn move_cursor_visual_right(&self, buffer: &Buffer, index: usize) -> Option<usize> {
        self.move_cursor_visual(buffer, TextCursor::new(index), 1)
            .map(|c| c.index)
    }

    /// Moves `cursor` visually left (`delta < 0`) or right (`delta > 0`) by
    /// one visual stop, preserving line and affinity metadata.
    pub fn move_cursor_visual(
        &self,
        buffer: &Buffer,
        cursor: TextCursor,
        delta: isize,
    ) -> Option<TextCursor> {
        if delta == 0 {
            return Some(cursor);
        }
        let inv_scale = 1.0 / self.scale_factor;
        let (line_byte_offsets, _) = line_byte_offsets(buffer);

        let rows: Vec<(usize, bool, Vec<bidi::VisualStop>)> = buffer
            .layout_runs()
            .map(|run| {
                let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);
                let rtl = bidi::line_is_rtl(buffer, run.line_i);
                let stops = bidi::visual_stops_for_run(buffer, &run, line_offset, inv_scale);
                (run.line_i, rtl, stops)
            })
            .collect();

        if rows.is_empty() {
            return None;
        }

        // Locate the current visual stop matching `cursor.index`.
        let mut found: Option<(usize, usize)> = None;
        for (row_idx, (_, _, stops)) in rows.iter().enumerate() {
            if let Some(stop_idx) = stops.iter().position(|s| s.byte == cursor.index) {
                found = Some((row_idx, stop_idx));
                break;
            }
        }
        let (row_idx, stop_idx) = found.unwrap_or_else(|| {
            // Clamp unknown/mid-cluster byte offsets to the nearest stop <= index.
            let mut best = (0usize, 0usize, 0usize);
            for (r, (_, _, stops)) in rows.iter().enumerate() {
                for (s, stop) in stops.iter().enumerate() {
                    if stop.byte <= cursor.index && stop.byte >= best.2 {
                        best = (r, s, stop.byte);
                    }
                }
            }
            (best.0, best.1)
        });

        let (line_i, row_rtl, stops) = &rows[row_idx];
        if delta < 0 {
            if let Some(prev_stop) = stop_idx.checked_sub(1) {
                let stop = stops[prev_stop];
                return Some(TextCursor::with_line(stop.byte, *line_i, stop.affinity));
            }
            // Past leftmost stop of this row: advance to next row in RTL, or
            // previous row in LTR.
            let target_row = if *row_rtl {
                row_idx + 1
            } else {
                row_idx.checked_sub(1)?
            };
            let (target_line, _, target_stops) = rows.get(target_row)?;
            let stop = *target_stops.last()?;
            Some(TextCursor::with_line(
                stop.byte,
                *target_line,
                stop.affinity,
            ))
        } else {
            if let Some(stop) = stops.get(stop_idx + 1) {
                return Some(TextCursor::with_line(stop.byte, *line_i, stop.affinity));
            }
            // Past rightmost stop of this row: advance to previous row in RTL,
            // or next row in LTR.
            let target_row = if *row_rtl {
                row_idx.checked_sub(1)?
            } else {
                row_idx + 1
            };
            let (target_line, _, target_stops) = rows.get(target_row)?;
            let stop = *target_stops.first()?;
            Some(TextCursor::with_line(
                stop.byte,
                *target_line,
                stop.affinity,
            ))
        }
    }

    /// Moves the cursor up one visual line, preserving horizontal position.
    ///
    /// This implements native-style vertical cursor navigation where the cursor
    /// maintains its horizontal "affinity" position as it moves between lines.
    /// If a target line is shorter than the preferred X position, the cursor
    /// moves to the end of that line but remembers the original X for subsequent
    /// vertical movements.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain (in logical pixels)
    ///
    /// # Returns
    /// The new cursor byte index on the line above, or the document start
    /// if already on the first line.
    ///
    /// # Example
    /// ```ignore
    /// // Track preferred_x in your editor state
    /// let preferred_x = state.preferred_x.unwrap_or_else(|| {
    ///     text_renderer.get_cursor_pos(&buffer, state.cursor).map(|(x, _, _)| x).unwrap_or(0.0)
    /// });
    /// let new_index = text_renderer.cursor_up(&buffer, state.cursor, preferred_x);
    /// state.cursor = new_index;
    /// ```
    pub fn cursor_up(&self, buffer: &Buffer, index: usize, preferred_x: f32) -> Option<usize> {
        self.move_cursor_vertical(buffer, index, preferred_x, -1)
    }

    /// Moves the cursor up (`delta < 0`) or down (`delta > 0`) by one visual
    /// line, preserving `preferred_x`.
    fn move_cursor_vertical(
        &self,
        buffer: &Buffer,
        index: usize,
        preferred_x: f32,
        delta: isize,
    ) -> Option<usize> {
        let inv_scale = 1.0 / self.scale_factor;
        let (line_byte_offsets, total_text_len) = line_byte_offsets(buffer);

        // Each layout run is one visual line (handles soft wrapping). Compute
        // logical `(min_start, max_end)` across all non-prefix glyphs rather
        // than `.first()`/`.last()`, which are visually reversed in RTL runs.
        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();
        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);
            let line = buffer.lines.get(run.line_i);
            let mut min_start = usize::MAX;
            let mut max_end = 0usize;
            let mut has_visible = false;
            for glyph in run.glyphs {
                if line.is_some_and(|l| bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let raw = line.map_or(glyph.start..glyph.end, |l| bidi::glyph_raw_range(l, glyph));
                min_start = min_start.min(line_offset + raw.start);
                max_end = max_end.max(line_offset + raw.end);
                has_visible = true;
            }
            let (first_byte, last_byte) = if has_visible {
                (min_start, max_end)
            } else {
                (line_offset, line_offset)
            };
            visual_lines.push((run.line_top, run.line_height, first_byte, last_byte));
        }

        if visual_lines.is_empty() {
            return Some(if delta < 0 { 0 } else { total_text_len });
        }

        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            if index >= *first_byte && index <= *last_byte {
                current_visual_line = i;
                break;
            }
            if let Some((_, _, next_first, _)) = visual_lines.get(i + 1)
                && index > *last_byte
                && index < *next_first
            {
                current_visual_line = i;
                break;
            }
            if index >= *first_byte {
                current_visual_line = i;
            }
        }

        let target_visual_line = if delta < 0 {
            if current_visual_line == 0 {
                return Some(0);
            }
            current_visual_line - 1
        } else {
            if current_visual_line >= visual_lines.len() - 1 {
                return Some(total_text_len);
            }
            current_visual_line + 1
        };

        let (target_y, target_height, _, _) = visual_lines[target_visual_line];
        let target_y_center = (target_y + target_height / 2.0) * inv_scale;
        self.hit_test(buffer, preferred_x, target_y_center)
            .map(|cursor| cursor.index)
    }

    /// Moves the cursor up one visual line - convenience method with buffer creation.
    ///
    /// This is the ergonomic version that handles buffer creation internally.
    /// Use this when you don't already have a buffer for other operations.
    ///
    /// # Arguments
    /// * `text` - The source text
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width for text wrapping
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain
    ///
    /// # Example
    /// ```ignore
    /// let new_index = text_renderer.cursor_up_in_text(
    ///     &text, 16.0, 24.0, 400.0,
    ///     cursor_index, preferred_x,
    /// );
    /// ```
    pub fn cursor_up_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
        preferred_x: f32,
    ) -> Option<usize> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.cursor_up(&buffer, index, preferred_x)
    }

    /// Moves the cursor down one visual line - convenience method with buffer creation.
    ///
    /// This is the ergonomic version that handles buffer creation internally.
    /// Use this when you don't already have a buffer for other operations.
    ///
    /// # Arguments
    /// * `text` - The source text
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `max_width` - Maximum width for text wrapping
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain
    pub fn cursor_down_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
        preferred_x: f32,
    ) -> Option<usize> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.cursor_down(&buffer, index, preferred_x)
    }

    /// Gets cursor position - convenience method with buffer creation.
    ///
    /// Use this when you don't already have a buffer for other operations.
    pub fn cursor_pos_in_text(
        &mut self,
        text: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
        index: usize,
    ) -> Option<(f32, f32, f32)> {
        let buffer = self.create_buffer_with_width(text, font_size, line_height, max_width);
        self.get_cursor_pos(&buffer, index)
    }

    /// Moves the cursor down one visual line, preserving horizontal position.
    ///
    /// This implements native-style vertical cursor navigation where the cursor
    /// maintains its horizontal "affinity" position as it moves between lines.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Current cursor byte index
    /// * `preferred_x` - The horizontal position to try to maintain (in logical pixels)
    ///
    /// # Returns
    /// The new cursor byte index on the line below, or the document end
    /// if already on the last line.
    ///
    /// # Example
    /// ```ignore
    /// let preferred_x = state.preferred_x.unwrap_or_else(|| {
    ///     text_renderer.get_cursor_pos(&buffer, state.cursor).map(|(x, _, _)| x).unwrap_or(0.0)
    /// });
    /// let new_index = text_renderer.cursor_down(&buffer, state.cursor, preferred_x);
    /// state.cursor = new_index;
    /// ```
    pub fn cursor_down(&self, buffer: &Buffer, index: usize, preferred_x: f32) -> Option<usize> {
        self.move_cursor_vertical(buffer, index, preferred_x, 1)
    }

    /// Gets the visual bounds of a text selection for highlight rendering.
    ///
    /// Given a selection range (start, end) as byte indices, returns a list
    /// of rectangles covering the selected text. Multiple rectangles are
    /// returned when the selection spans multiple lines.
    ///
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `start` - Start byte index of selection
    /// * `end` - End byte index of selection
    ///
    /// # Returns
    /// A vector of `(x, y, width, height)` rectangles in logical pixels.
    ///
    /// # Example
    /// ```ignore
    /// let rects = text_renderer.get_selection_rects(&buffer, selection.start, selection.end);
    /// for (x, y, w, h) in rects {
    ///     draw_selection_highlight(text_origin_x + x, text_origin_y + y, w, h);
    /// }
    /// ```
    pub fn get_selection_rects(
        &self,
        buffer: &Buffer,
        start: usize,
        end: usize,
    ) -> Vec<(f32, f32, f32, f32)> {
        let mut rects = Vec::new();
        let inv_scale = 1.0 / self.scale_factor;

        let (sel_start, sel_end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };

        let (line_byte_offsets, _) = line_byte_offsets(buffer);

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);
            let line = buffer.lines.get(run.line_i);

            // Group selected glyphs into visually contiguous spans so a
            // logical range spanning mixed LTR+RTL runs emits disjoint rects
            // without highlighting unselected gaps between them. `run.glyphs`
            // is strictly in visual order (L→R for LTR lines, R→L for RTL
            // lines), so tracking `(min_x, max_x)` handles both directions with
            // positive rect widths.
            let mut line_spans: Vec<(f32, f32)> = Vec::new();
            let mut current_span: Option<(f32, f32)> = None;

            for glyph in run.glyphs.iter() {
                if line.is_some_and(|l| bidi::is_prefix_glyph(l, glyph)) {
                    continue;
                }
                let raw = line.map_or(glyph.start..glyph.end, |l| bidi::glyph_raw_range(l, glyph));
                let abs_glyph_start = line_offset + raw.start;
                let abs_glyph_end = line_offset + raw.end;
                let glyph_in_selection = abs_glyph_start < sel_end && abs_glyph_end > sel_start;

                if glyph_in_selection {
                    let g_left = glyph.x;
                    let g_right = glyph.x + glyph.w;
                    current_span = Some(match current_span {
                        Some((min_x, max_x)) => (min_x.min(g_left), max_x.max(g_right)),
                        None => (g_left, g_right),
                    });
                } else if let Some(span) = current_span.take() {
                    line_spans.push(span);
                }
            }
            if let Some(span) = current_span.take() {
                line_spans.push(span);
            }

            line_spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (min_x, max_x) in line_spans {
                rects.push((
                    min_x * inv_scale,
                    run.line_top * inv_scale,
                    (max_x - min_x) * inv_scale,
                    run.line_height * inv_scale,
                ));
            }
        }

        rects
    }

    /// Returns a mutable reference to the font system.
    pub fn font_system_mut(&mut self) -> &mut FontSystem {
        &mut self.font_system
    }

    /// Returns a reference to the font system.
    pub fn font_system(&self) -> &FontSystem {
        &self.font_system
    }

    // =========================================================================
    // IME / Preedit Support
    // =========================================================================

    /// Creates a buffer with preedit text inserted at the cursor position.
    ///
    /// This is used for IME (Input Method Editor) rendering where provisional
    /// composition text needs to be displayed before being committed.
    ///
    /// # Arguments
    /// * `text` - The committed text content
    /// * `cursor` - Byte position where preedit should be inserted
    /// * `preedit` - The IME composition text to insert
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    ///
    /// # Returns
    /// A tuple of `(Buffer, preedit_start, preedit_end)` where:
    /// - `Buffer` contains the display text (text + preedit)
    /// - `preedit_start` is the byte offset where preedit begins in the display text
    /// - `preedit_end` is the byte offset where preedit ends
    ///
    /// # Example
    /// ```ignore
    /// let (buffer, preedit_start, preedit_end) = text_renderer.create_buffer_with_preedit(
    ///     "Hello ",
    ///     6, // Cursor after "Hello "
    ///     "とうきょう",
    ///     16.0,
    ///     24.0,
    /// );
    /// // buffer contains "Hello とうきょう"
    /// // preedit_start = 6, preedit_end = 6 + "とうきょう".len()
    /// ```
    pub fn create_buffer_with_preedit(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
    ) -> (Buffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        // Build display text: text[..cursor] + preedit + text[cursor..]
        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer = self.create_buffer(&display_text, font_size, line_height);
        (buffer, preedit_start, preedit_end)
    }

    /// Creates a buffer with preedit text, constrained to a width.
    ///
    /// Like [`create_buffer_with_preedit`](Self::create_buffer_with_preedit) but
    /// with text wrapping at the specified width.
    ///
    /// # Arguments
    /// * `text` - The committed text content
    /// * `cursor` - Byte position where preedit should be inserted
    /// * `preedit` - The IME composition text to insert
    /// * `font_size` - Font size in logical pixels
    /// * `line_height` - Line height in logical pixels
    /// * `width` - Maximum width for text wrapping
    pub fn create_buffer_with_preedit_and_width(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
        width: f32,
    ) -> (Buffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        // Build display text
        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer = self.create_buffer_with_width(&display_text, font_size, line_height, width);
        (buffer, preedit_start, preedit_end)
    }

    /// Gets the underline rectangle for preedit text.
    ///
    /// Returns rectangles for rendering an underline beneath the preedit region.
    /// The underline indicates provisional (uncommitted) IME composition text.
    ///
    /// # Arguments
    /// * `buffer` - The shaped buffer containing preedit text
    /// * `preedit_start` - Start byte offset of preedit in the buffer
    /// * `preedit_end` - End byte offset of preedit in the buffer
    /// * `underline_offset` - Vertical offset from baseline (positive = down)
    /// * `underline_thickness` - Thickness of the underline
    ///
    /// # Returns
    /// Vector of `(x, y, width, height)` rectangles in logical pixels.
    /// Multiple rectangles are returned if preedit spans multiple lines.
    ///
    /// # Example
    /// ```ignore
    /// let (buffer, start, end) = text_renderer.create_buffer_with_preedit(
    ///     "Hello ", 6, "とうきょう", 16.0, 24.0
    /// );
    /// let underlines = text_renderer.get_preedit_underline_rects(
    ///     &buffer, start, end, 2.0, 1.0
    /// );
    /// for (x, y, w, h) in underlines {
    ///     draw_rect(text_origin_x + x, text_origin_y + y, w, h, underline_color);
    /// }
    /// ```
    pub fn get_preedit_underline_rects(
        &self,
        buffer: &Buffer,
        preedit_start: usize,
        preedit_end: usize,
        underline_offset: f32,
        underline_thickness: f32,
    ) -> Vec<(f32, f32, f32, f32)> {
        // Get selection rects for the preedit range
        let sel_rects = self.get_selection_rects(buffer, preedit_start, preedit_end);

        // Convert selection rects to underline rects
        // Selection rect: (x, y, width, height) where y is top of line
        // Underline: positioned at bottom of line + offset
        sel_rects
            .into_iter()
            .map(|(x, y, w, line_height)| {
                let underline_y = y + line_height + underline_offset;
                (x, underline_y, w, underline_thickness)
            })
            .collect()
    }

    /// Gets the cursor position within preedit text for IME window placement.
    ///
    /// This returns the screen position where the IME candidate window should
    /// appear, based on the cursor position within the preedit text.
    ///
    /// # Arguments
    /// * `buffer` - The shaped buffer containing preedit text
    /// * `preedit_start` - Start byte offset of preedit in the buffer
    /// * `preedit_cursor` - Cursor position within preedit as (start, end)
    ///
    /// # Returns
    /// `(x, y, height)` in logical pixels for IME window placement,
    /// or `None` if position cannot be determined.
    ///
    /// # Example
    /// ```ignore
    /// // preedit_cursor from ImeEvent::Preedit { cursor: Some((6, 6)), .. }
    /// if let Some((x, y, h)) = text_renderer.get_preedit_cursor_pos(
    ///     &buffer, preedit_start, (6, 6)
    /// ) {
    ///     // Convert to physical coordinates and set IME cursor area
    ///     window.set_ime_cursor_area(
    ///         PhysicalPosition::new(x * scale, y * scale),
    ///         PhysicalSize::new(1, h * scale),
    ///     );
    /// }
    /// ```
    pub fn get_preedit_cursor_pos(
        &self,
        buffer: &Buffer,
        preedit_start: usize,
        preedit_cursor: (usize, usize),
    ) -> Option<(f32, f32, f32)> {
        // The cursor position within the preedit is relative to preedit start
        let (cursor_offset, _) = preedit_cursor;
        let absolute_cursor = preedit_start + cursor_offset;
        self.get_cursor_pos(buffer, absolute_cursor)
    }
}
