//! Hit testing, cursor navigation, selection rects, and IME preedit helpers.

use cosmic_text::{Buffer, FontSystem};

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
        // NOTE: hit.index is line-relative, we need to convert to absolute
        let hit = buffer.hit(phys_x, phys_y)?;

        // Calculate absolute byte offset by summing lengths of previous lines
        let mut absolute_offset = 0usize;
        for (i, line) in buffer.lines.iter().enumerate() {
            if i == hit.line {
                break;
            }
            absolute_offset += line.text().len() + 1; // +1 for newline
        }
        let absolute_index = absolute_offset + hit.index;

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
    /// # Arguments
    /// * `buffer` - The shaped text buffer
    /// * `index` - Byte index in the source text
    ///
    /// # Returns
    /// `(x, y, height)` in logical pixels for drawing the caret,
    /// or `None` if the index is invalid.
    ///
    /// # Example
    /// ```ignore
    /// if let Some((x, y, height)) = text_renderer.get_cursor_pos(&buffer, cursor_index) {
    ///     draw_caret(text_origin_x + x, text_origin_y + y, height);
    /// }
    /// ```
    pub fn get_cursor_pos(&self, buffer: &Buffer, index: usize) -> Option<(f32, f32, f32)> {
        let inv_scale = 1.0 / self.scale_factor;

        // Build line byte offset map (glyph indices are line-relative)
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1; // +1 for newline
        }

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Check if cursor is at the start of this line
            if run.glyphs.is_empty() {
                // Empty line - cursor at line start
                if index == line_offset {
                    let x = 0.0;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
                continue;
            }

            for glyph in run.glyphs.iter() {
                let abs_start = line_offset + glyph.start;
                let abs_end = line_offset + glyph.end;

                // Cursor before this glyph
                if index == abs_start {
                    let x = glyph.x * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }

                // Cursor after this glyph (at end of glyph)
                if index == abs_end {
                    let x = (glyph.x + glyph.w) * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
            }

            // Check if cursor is within this run's range
            if let Some(last_glyph) = run.glyphs.last() {
                let abs_start = line_offset + last_glyph.start;
                let abs_end = line_offset + last_glyph.end;
                if index > abs_start && index <= abs_end {
                    let x = (last_glyph.x + last_glyph.w) * inv_scale;
                    let y = run.line_top * inv_scale;
                    let height = run.line_height * inv_scale;
                    return Some((x, y, height));
                }
            }
        }

        // Fallback: cursor at end of text
        if let Some(run) = buffer.layout_runs().last() {
            if let Some(last_glyph) = run.glyphs.last() {
                let x = (last_glyph.x + last_glyph.w) * inv_scale;
                let y = run.line_top * inv_scale;
                let height = run.line_height * inv_scale;
                return Some((x, y, height));
            }
            // Empty last run
            let y = run.line_top * inv_scale;
            let height = run.line_height * inv_scale;
            return Some((0.0, y, height));
        }

        None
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
        let inv_scale = 1.0 / self.scale_factor;

        // Build logical line byte offset map
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1;
        }

        // Build visual line info from layout runs
        // Each layout run IS a visual line (handles wrapping correctly)
        // Store: (line_top, line_height, first_byte, last_byte)
        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Calculate byte range for this visual line from its glyphs
            let (first_byte, last_byte) = if run.glyphs.is_empty() {
                (line_offset, line_offset)
            } else {
                let first = line_offset + run.glyphs.first().map(|g| g.start).unwrap_or(0);
                let last = line_offset + run.glyphs.last().map(|g| g.end).unwrap_or(0);
                (first, last)
            };

            visual_lines.push((run.line_top, run.line_height, first_byte, last_byte));
        }

        if visual_lines.is_empty() {
            return Some(0);
        }

        // Find current visual line based on cursor index
        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            // Cursor is on this line if it's within or at the boundaries
            if index >= *first_byte && index <= *last_byte {
                current_visual_line = i;
                break;
            }
            // Also handle cursor at start of next line (between lines)
            if let Some((_, _, next_first, _)) = visual_lines.get(i + 1)
                && index > *last_byte
                && index < *next_first
            {
                current_visual_line = i;
                break;
            }
            // Fallback: cursor is past this line
            if index >= *first_byte {
                current_visual_line = i;
            }
        }

        // If on first line, move to document start
        if current_visual_line == 0 {
            return Some(0);
        }

        // Get target line (one above)
        let target_visual_line = current_visual_line - 1;
        let (target_y, target_height, _, _) = visual_lines[target_visual_line];

        // Hit test at preferred_x on the target line's vertical center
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
        let inv_scale = 1.0 / self.scale_factor;

        // Build logical line byte offset map
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            cumulative_offset += line.text().len() + 1;
        }

        let total_text_len = cumulative_offset.saturating_sub(1); // Subtract final newline

        // Build visual line info from layout runs
        // Each layout run IS a visual line (handles wrapping correctly)
        // Store: (line_top, line_height, first_byte, last_byte)
        let mut visual_lines: Vec<(f32, f32, usize, usize)> = Vec::new();

        for run in buffer.layout_runs() {
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Calculate byte range for this visual line from its glyphs
            let (first_byte, last_byte) = if run.glyphs.is_empty() {
                (line_offset, line_offset)
            } else {
                let first = line_offset + run.glyphs.first().map(|g| g.start).unwrap_or(0);
                let last = line_offset + run.glyphs.last().map(|g| g.end).unwrap_or(0);
                (first, last)
            };

            visual_lines.push((run.line_top, run.line_height, first_byte, last_byte));
        }

        if visual_lines.is_empty() {
            return Some(total_text_len);
        }

        // Find current visual line based on cursor index
        let mut current_visual_line = 0;
        for (i, (_, _, first_byte, last_byte)) in visual_lines.iter().enumerate() {
            // Cursor is on this line if it's within or at the boundaries
            if index >= *first_byte && index <= *last_byte {
                current_visual_line = i;
                break;
            }
            // Also handle cursor at start of next line (between lines)
            if let Some((_, _, next_first, _)) = visual_lines.get(i + 1)
                && index > *last_byte
                && index < *next_first
            {
                current_visual_line = i;
                break;
            }
            // Fallback: cursor is past this line
            if index >= *first_byte {
                current_visual_line = i;
            }
        }

        // If on last line, move to document end
        if current_visual_line >= visual_lines.len() - 1 {
            return Some(total_text_len);
        }

        // Get target line (one below)
        let target_visual_line = current_visual_line + 1;
        let (target_y, target_height, _, _) = visual_lines[target_visual_line];

        // Hit test at preferred_x on the target line's vertical center
        let target_y_center = (target_y + target_height / 2.0) * inv_scale;
        self.hit_test(buffer, preferred_x, target_y_center)
            .map(|cursor| cursor.index)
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

        // Build a map of line index -> byte offset in the source text.
        // cosmic_text glyph.start/end are relative to the line, not absolute.
        let mut line_byte_offsets: Vec<usize> = Vec::new();
        let mut cumulative_offset = 0usize;
        for line in buffer.lines.iter() {
            line_byte_offsets.push(cumulative_offset);
            // Add line text length + 1 for the newline character
            cumulative_offset += line.text().len() + 1;
        }

        for run in buffer.layout_runs() {
            // Get the byte offset for this run's source line
            let line_offset = line_byte_offsets.get(run.line_i).copied().unwrap_or(0);

            // Track the selection region on this line
            let mut line_start_x: Option<f32> = None;
            let mut line_end_x: f32 = 0.0;

            for glyph in run.glyphs.iter() {
                // Convert line-relative glyph indices to absolute
                let abs_glyph_start = line_offset + glyph.start;
                let abs_glyph_end = line_offset + glyph.end;

                // Check if this glyph overlaps the selection
                let glyph_in_selection = abs_glyph_start < sel_end && abs_glyph_end > sel_start;

                if glyph_in_selection {
                    if line_start_x.is_none() {
                        line_start_x = Some(glyph.x);
                    }
                    line_end_x = glyph.x + glyph.w;
                }
            }

            // If we found selected text on this line, add a rect
            if let Some(start_x) = line_start_x {
                rects.push((
                    start_x * inv_scale,
                    run.line_top * inv_scale,
                    (line_end_x - start_x) * inv_scale,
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
