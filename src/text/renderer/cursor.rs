//! Hit testing, cursor navigation, selection rects, and IME preedit helpers.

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

    /// Returns the selection as an ordered range (`start..end`).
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

/// Computes visual line bounds `(top, height)` in logical pixels from a `parley::Line`.
fn line_top_and_height(line: &parley::Line<'_, usize>, inv_scale: f32) -> (f32, f32) {
    let m = line.metrics();
    (m.block_min_coord * inv_scale, m.line_height * inv_scale)
}

impl TextRenderer {
    // =========================================================================
    // Hit Testing & Cursor Positioning
    // =========================================================================

    /// Maps a screen position to a text cursor location.
    ///
    /// Given a position in **logical pixels** relative to the text origin,
    /// returns the cursor position within the text buffer.
    pub fn hit_test(&self, buffer: &TextBuffer, x: f32, y: f32) -> Option<TextCursor> {
        if buffer.layout.is_empty() {
            return None;
        }
        let inv_scale = 1.0 / buffer.scale_factor;

        // Reject clicks outside vertical layout bounds (matches prior contract
        // where negative y or y past the last line returns None when outside).
        let total_height = buffer.layout.height() * inv_scale;
        if y < 0.0 || (total_height > 0.0 && y > total_height) {
            return None;
        }

        // Find the visual line containing `y`.
        let mut target_line_idx = 0usize;
        for (idx, line) in buffer.layout.lines().enumerate() {
            let (top, height) = line_top_and_height(&line, inv_scale);
            target_line_idx = idx;
            if y < top + height {
                break;
            }
        }
        let line = buffer.layout.get(target_line_idx)?;
        let stops = bidi::visual_stops_for_line(
            &line,
            &buffer.layout,
            buffer.align,
            buffer.max_width_phys,
            inv_scale,
        );
        if stops.is_empty() {
            return Some(TextCursor::with_line(
                line.text_range().start,
                target_line_idx,
                CursorAffinity::After,
            ));
        }

        // Pick the nearest visual stop horizontally.
        let mut best = stops[0];
        let mut best_dist = (x - best.x).abs();
        for &stop in &stops[1..] {
            let dist = (x - stop.x).abs();
            if dist < best_dist {
                best = stop;
                best_dist = dist;
            }
        }

        Some(TextCursor {
            index: best.byte,
            line: target_line_idx,
            affinity: best.affinity,
        })
    }

    /// Gets the visual position of a cursor for caret rendering.
    ///
    /// Returns `(x, y, height)` in **logical pixels** for drawing the caret,
    /// or `None` if the buffer has no visual lines.
    pub fn get_cursor_pos(&self, buffer: &TextBuffer, index: usize) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / buffer.scale_factor;
        let line_count = buffer.layout.len();
        if line_count == 0 {
            return None;
        }

        for (line_idx, line) in buffer.layout.lines().enumerate() {
            let stops = bidi::visual_stops_for_line(
                &line,
                &buffer.layout,
                buffer.align,
                buffer.max_width_phys,
                inv_scale,
            );
            let (y, height) = line_top_and_height(&line, inv_scale);

            // If this line ends in a soft wrap that swallowed a trailing space,
            // a cursor positioned right after that space belongs at the start
            // of the next visual line rather than hanging off the end of this line.
            let next_starts_here = buffer
                .layout
                .get(line_idx + 1)
                .is_some_and(|next| next.text_range().start == index);
            let ends_with_hanging_space = next_starts_here && line.metrics().hanging_advance > 0.0;

            if !ends_with_hanging_space && let Some(stop) = stops.iter().find(|s| s.byte == index) {
                return Some((stop.x, y, height));
            }

            // Index strictly inside a multi-byte cluster / ligature on this
            // line: place the caret at that cluster's logical trailing edge.
            // Using strict `<` avoids matching the byte right after a soft-wrap
            // hanging space, which belongs at the start of the next visual line.
            let mut pen_x = line.metrics().inline_min_coord + line.metrics().offset;
            for run in line.runs() {
                let rtl = run.is_rtl();
                for cluster in run.visual_clusters() {
                    let adv = cluster.advance();
                    let range = cluster.text_range();
                    if index > range.start && index < range.end && !cluster.is_hard_line_break() {
                        let trailing = if rtl { pen_x } else { pen_x + adv };
                        return Some((trailing * inv_scale, y, height));
                    }
                    pen_x += adv;
                }
            }
        }

        // Fallback: cursor past the end of text — place on the last visual line.
        let last_line = buffer.layout.lines().next_back()?;
        let (y, height) = line_top_and_height(&last_line, inv_scale);
        let stops = bidi::visual_stops_for_line(
            &last_line,
            &buffer.layout,
            buffer.align,
            buffer.max_width_phys,
            inv_scale,
        );
        let x = stops
            .iter()
            .max_by_key(|s| s.byte)
            .map(|s| s.x)
            .unwrap_or_else(|| {
                bidi::empty_line_cursor_x(
                    &last_line,
                    &buffer.layout,
                    buffer.align,
                    buffer.max_width_phys,
                    inv_scale,
                )
            });
        Some((x, y, height))
    }

    /// Gets the visual caret position for `index` disambiguating bidi run seams
    /// and line-wrap boundaries using [`CursorAffinity`].
    pub fn get_cursor_pos_with_affinity(
        &self,
        buffer: &TextBuffer,
        index: usize,
        affinity: CursorAffinity,
    ) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / buffer.scale_factor;
        let mut fallback: Option<(f32, f32, f32)> = None;

        for line in buffer.layout.lines() {
            let (y, height) = line_top_and_height(&line, inv_scale);
            let mut matched_start: Option<f32> = None;
            let mut matched_end: Option<f32> = None;

            let mut pen_x = line.metrics().inline_min_coord + line.metrics().offset;
            for run in line.runs() {
                let rtl = run.is_rtl();
                for cluster in run.visual_clusters() {
                    let adv = cluster.advance();
                    let range = cluster.text_range();
                    if !cluster.is_hard_line_break() && !range.is_empty() {
                        let leading = if rtl { pen_x + adv } else { pen_x };
                        let trailing = if rtl { pen_x } else { pen_x + adv };
                        if range.start == index && matched_start.is_none() {
                            matched_start = Some(leading * inv_scale);
                        }
                        if range.end == index && matched_end.is_none() {
                            matched_end = Some(trailing * inv_scale);
                        }
                    }
                    pen_x += adv;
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
    pub fn move_cursor_visual_left(&self, buffer: &TextBuffer, index: usize) -> Option<usize> {
        self.move_cursor_visual(buffer, TextCursor::new(index), -1)
            .map(|c| c.index)
    }

    /// Moves the cursor one grapheme/cluster visually to the right, crossing
    /// bidirectional run boundaries in visual order.
    pub fn move_cursor_visual_right(&self, buffer: &TextBuffer, index: usize) -> Option<usize> {
        self.move_cursor_visual(buffer, TextCursor::new(index), 1)
            .map(|c| c.index)
    }

    /// Moves `cursor` visually left (`delta < 0`) or right (`delta > 0`) by
    /// one visual stop, preserving line and affinity metadata.
    pub fn move_cursor_visual(
        &self,
        buffer: &TextBuffer,
        cursor: TextCursor,
        delta: isize,
    ) -> Option<TextCursor> {
        if delta == 0 {
            return Some(cursor);
        }
        let inv_scale = 1.0 / buffer.scale_factor;
        let rtl = buffer.layout.is_rtl();

        let rows: Vec<(usize, bool, Vec<bidi::VisualStop>)> = buffer
            .layout
            .lines()
            .enumerate()
            .map(|(line_i, line)| {
                let stops = bidi::visual_stops_for_line(
                    &line,
                    &buffer.layout,
                    buffer.align,
                    buffer.max_width_phys,
                    inv_scale,
                );
                (line_i, rtl, stops)
            })
            .collect();

        if rows.is_empty() {
            return None;
        }

        let mut found: Option<(usize, usize)> = None;
        for (row_idx, (_, _, stops)) in rows.iter().enumerate() {
            if let Some(stop_idx) = stops.iter().position(|s| s.byte == cursor.index) {
                found = Some((row_idx, stop_idx));
                break;
            }
        }
        let (row_idx, stop_idx) = found.unwrap_or_else(|| {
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
    pub fn cursor_up(&self, buffer: &TextBuffer, index: usize, preferred_x: f32) -> Option<usize> {
        self.move_cursor_vertical(buffer, index, preferred_x, -1)
    }

    /// Moves the cursor down one visual line, preserving horizontal position.
    pub fn cursor_down(
        &self,
        buffer: &TextBuffer,
        index: usize,
        preferred_x: f32,
    ) -> Option<usize> {
        self.move_cursor_vertical(buffer, index, preferred_x, 1)
    }

    fn move_cursor_vertical(
        &self,
        buffer: &TextBuffer,
        index: usize,
        preferred_x: f32,
        delta: isize,
    ) -> Option<usize> {
        let inv_scale = 1.0 / buffer.scale_factor;
        let total_text_len = buffer.text.len();

        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();
        for line in buffer.layout.lines() {
            let (top, height) = line_top_and_height(&line, inv_scale);
            let range = line.text_range();
            visual_lines.push((top, height, range.start, range.end));
        }

        if visual_lines.is_empty() {
            return Some(if delta < 0 { 0 } else { total_text_len });
        }

        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            let is_last = i + 1 == visual_lines.len();
            if index >= *first_byte && (index < *last_byte || (is_last && index <= *last_byte)) {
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
        let target_y_center = target_y + target_height / 2.0;
        self.hit_test(buffer, preferred_x, target_y_center)
            .map(|cursor| cursor.index)
    }

    /// Moves the cursor up one visual line — convenience method with buffer creation.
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

    /// Moves the cursor down one visual line — convenience method with buffer creation.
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

    /// Gets cursor position — convenience method with buffer creation.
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

    /// Gets the visual bounds of a text selection for highlight rendering.
    ///
    /// Returns a vector of `(x, y, width, height)` rectangles in logical pixels.
    pub fn get_selection_rects(
        &self,
        buffer: &TextBuffer,
        start: usize,
        end: usize,
    ) -> Vec<(f32, f32, f32, f32)> {
        let mut rects = Vec::new();
        let inv_scale = 1.0 / buffer.scale_factor;

        let (sel_start, sel_end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        if sel_start == sel_end {
            return rects;
        }

        for line in buffer.layout.lines() {
            let (line_top, line_height) = line_top_and_height(&line, inv_scale);
            let mut line_spans: Vec<(f32, f32)> = Vec::new();
            let mut current_span: Option<(f32, f32)> = None;

            let mut pen_x = line.metrics().inline_min_coord + line.metrics().offset;
            for run in line.runs() {
                for cluster in run.visual_clusters() {
                    let adv = cluster.advance();
                    let range = cluster.text_range();
                    let g_left = pen_x;
                    let g_right = pen_x + adv;
                    pen_x = g_right;

                    if cluster.is_hard_line_break() || range.is_empty() {
                        if let Some(span) = current_span.take() {
                            line_spans.push(span);
                        }
                        continue;
                    }

                    let in_sel = range.start < sel_end && range.end > sel_start;
                    if in_sel {
                        current_span = Some(match current_span {
                            Some((min_x, max_x)) => (min_x.min(g_left), max_x.max(g_right)),
                            None => (g_left, g_right),
                        });
                    } else if let Some(span) = current_span.take() {
                        line_spans.push(span);
                    }
                }
            }
            if let Some(span) = current_span.take() {
                line_spans.push(span);
            }

            line_spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            for (min_x, max_x) in line_spans {
                let w = (max_x - min_x) * inv_scale;
                if w > 0.0 {
                    rects.push((min_x * inv_scale, line_top, w, line_height));
                }
            }
        }

        rects
    }

    // =========================================================================
    // IME / Preedit Support
    // =========================================================================

    /// Creates a buffer with preedit text inserted at the cursor position.
    pub fn create_buffer_with_preedit(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
    ) -> (TextBuffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer = self.create_buffer(&display_text, font_size, line_height);
        (buffer, preedit_start, preedit_end)
    }

    /// Creates a buffer with preedit text, constrained to a width.
    pub fn create_buffer_with_preedit_and_width(
        &mut self,
        text: &str,
        cursor: usize,
        preedit: &str,
        font_size: f32,
        line_height: f32,
        max_width: f32,
    ) -> (TextBuffer, usize, usize) {
        let cursor = text.floor_char_boundary(cursor.min(text.len()));
        let preedit_start = cursor;
        let preedit_end = cursor + preedit.len();

        let mut display_text = String::with_capacity(text.len() + preedit.len());
        display_text.push_str(&text[..cursor]);
        display_text.push_str(preedit);
        display_text.push_str(&text[cursor..]);

        let buffer =
            self.create_buffer_with_width(&display_text, font_size, line_height, max_width);
        (buffer, preedit_start, preedit_end)
    }

    /// Gets underline rectangles for IME preedit text.
    ///
    /// Returns `(x, y, width, height)` in **logical pixels**, positioned at
    /// `y + line_height + underline_offset` with thickness `underline_thickness`.
    pub fn get_preedit_underline_rects(
        &self,
        buffer: &TextBuffer,
        preedit_start: usize,
        preedit_end: usize,
        underline_offset: f32,
        underline_thickness: f32,
    ) -> Vec<(f32, f32, f32, f32)> {
        if preedit_start >= preedit_end {
            return Vec::new();
        }
        let selection_rects = self.get_selection_rects(buffer, preedit_start, preedit_end);
        selection_rects
            .into_iter()
            .map(|(x, y, width, height)| {
                let underline_y = y + height + underline_offset;
                (x, underline_y, width, underline_thickness)
            })
            .collect()
    }

    /// Gets the cursor position within IME preedit text for candidate window
    /// placement, where `preedit_cursor` is the `(start, end)` byte offset
    /// range inside the preedit string.
    pub fn get_preedit_cursor_pos(
        &self,
        buffer: &TextBuffer,
        preedit_start: usize,
        preedit_cursor: (usize, usize),
    ) -> Option<(f32, f32, f32)> {
        let (cursor_offset, _) = preedit_cursor;
        let absolute_index = preedit_start + cursor_offset;
        self.get_cursor_pos(buffer, absolute_index)
    }
}
