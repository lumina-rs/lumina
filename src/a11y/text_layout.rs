//! An edited text as a frame drew it, in the terms assistive technology reads
//! text in: runs of selectable characters, and where the selection sits among
//! them.
//!
//! Recorded by the frame's edit-decoration pass from the shaped buffer the
//! caret is drawn from, so a screen reader is told the line breaks and
//! character positions on screen rather than a second layout's guess.

use std::ops::Range;

use crate::layout::Rect;

/// An edited text as one frame drew it.
#[derive(Debug, Clone, PartialEq)]
pub struct EditTextLayout {
    /// The text as shaped — for a masked field, its mask.
    pub text: String,
    /// Runs in reading order: rows top to bottom, and a row's runs in logical
    /// order. Together they cover every byte of `text` once.
    pub runs: Vec<EditTextRun>,
    /// The selection as byte offsets into `text`: the end it started from,
    /// then the end the caret is at. Equal for a bare caret; `None` when the
    /// text shows neither.
    pub selection: Option<(usize, usize)>,
}

/// One direction's stretch of one visual row.
#[derive(Debug, Clone, PartialEq)]
pub struct EditTextRun {
    /// The visual row, counted from the top; a row's runs share it.
    pub row: usize,
    /// Whether the run reads right to left.
    pub rtl: bool,
    /// Where the run is drawn, in window space and logical pixels.
    pub bounds: Rect,
    /// The run's bytes in the text, its line break included.
    pub bytes: Range<usize>,
    /// The characters in logical order, each a unit the caret steps over (a
    /// grapheme cluster).
    pub chars: Vec<EditTextChar>,
    /// Whether the last character is the hard break that ends the line.
    pub ends_in_break: bool,
}

/// A character of a run.
#[derive(Debug, Clone, PartialEq)]
pub struct EditTextChar {
    /// The character's bytes in the text.
    pub bytes: Range<usize>,
    /// Where it starts, measured from the run's leading edge (the left for
    /// left-to-right, the right for right-to-left), in logical pixels.
    pub offset: f32,
    /// How far it advances along the run, in logical pixels.
    pub advance: f32,
    /// Whether a glyph draws it. The space a wrap swallows is drawn by none,
    /// and sits, empty, at the end of its row; so does a line's break.
    pub drawn: bool,
}

impl EditTextLayout {
    /// Where a caret at `byte` stands: the run, and the index of the
    /// character it stands before — or the run's length, at the end of a row.
    ///
    /// A row that wraps ends where the next begins, and the caret there is
    /// placed where `TextRenderer::get_cursor_pos` draws it: at the end of the
    /// earlier row when a glyph ends there (a word broken mid-way), at the
    /// start of the next when the wrap swallowed the space before it. At the
    /// end of a line that ends in a hard break the caret stands before the
    /// break, as AccessKit asks. An offset inside a character takes that
    /// character. `None` past the text's end.
    pub fn position_of(&self, byte: usize) -> Option<(usize, usize)> {
        let mut containing = None;
        for (run_index, run) in self.runs.iter().enumerate() {
            for (char_index, ch) in run.chars.iter().enumerate() {
                if ch.bytes.start == byte {
                    return Some((run_index, char_index));
                }
                if containing.is_none() && ch.bytes.contains(&byte) {
                    containing = Some((run_index, char_index));
                }
            }
            let ends_drawn = run.chars.last().is_none_or(|ch| ch.drawn);
            if run.bytes.end == byte && !run.ends_in_break && ends_drawn && self.ends_row(run_index)
            {
                return Some((run_index, run.chars.len()));
            }
        }
        containing
    }

    /// The characters of run `run` that start a word, by index.
    ///
    /// A word starts where text follows whitespace, as the editor's word
    /// steps (`next_word`/`prev_word`) see it, and at the start of each
    /// paragraph, whatever it begins with — a line's leading whitespace is
    /// its own word. Whitespace that follows text belongs to the word before
    /// it.
    pub fn word_starts(&self, run: usize) -> Vec<usize> {
        let Some(run) = self.runs.get(run) else {
            return Vec::new();
        };
        run.chars
            .iter()
            .enumerate()
            .filter(|(_, ch)| {
                let bytes = self.text.as_bytes();
                let before = bytes.get(..ch.bytes.start).and_then(<[u8]>::last);
                let paragraph_start = matches!(before, None | Some(b'\n' | b'\r'));
                let after_space = before.is_some_and(u8::is_ascii_whitespace);
                let is_space = bytes
                    .get(ch.bytes.start)
                    .is_some_and(u8::is_ascii_whitespace);
                paragraph_start || (after_space && !is_space)
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// Moves the layout by `(dx, dy)` logical pixels: where a cached texture's
    /// blit puts the text it drew.
    #[cfg(feature = "text")]
    pub(crate) fn translate(&mut self, dx: f32, dy: f32) {
        for run in &mut self.runs {
            run.bounds.x += dx;
            run.bounds.y += dy;
        }
    }

    /// Whether run `run` is the logically last of its row.
    fn ends_row(&self, run: usize) -> bool {
        match (self.runs.get(run), self.runs.get(run + 1)) {
            (Some(this), Some(next)) => next.row != this.row,
            (Some(_), None) => true,
            (None, _) => false,
        }
    }
}

#[cfg(feature = "text")]
impl EditTextLayout {
    /// Reads the layout of `buffer`, drawn with its origin at `origin` (window
    /// space, logical pixels); `inv_scale` turns the buffer's physical pixels
    /// into logical ones. `selection` is the drawn selection, as
    /// [`selection`](Self::selection) describes it.
    pub(crate) fn from_buffer(
        buffer: &crate::text::TextBuffer,
        origin: [f32; 2],
        inv_scale: f32,
        selection: Option<(usize, usize)>,
    ) -> Self {
        let text = buffer.text.clone();
        let mut runs = Vec::new();
        let mut row = 0usize;

        for line in buffer.layout.lines() {
            let line_range = line.text_range();
            let raw_slice = text.get(line_range.clone()).unwrap_or("");
            let (content_end, line_break) = split_trailing_hard_break(raw_slice, line_range.start);
            let metrics = line.metrics();
            let is_soft_hanging = line.break_reason() == parley::BreakReason::Regular
                && metrics.hanging_advance > 0.0;
            let drawn_end = if is_soft_hanging {
                let content_slice = text.get(line_range.start..content_end).unwrap_or("");
                line_range.start + content_slice.trim_end_matches(char::is_whitespace).len()
            } else {
                content_end
            };

            let mut cluster_spans: Vec<ClusterSpan> = Vec::new();
            let mut pen_x = metrics.inline_min_coord + metrics.offset;
            for run in line.runs() {
                let rtl = run.is_rtl();
                for cluster in run.visual_clusters() {
                    let adv = cluster.advance();
                    let range = cluster.text_range();
                    let x_min = pen_x;
                    let x_max = pen_x + adv;
                    pen_x = x_max;
                    if cluster.is_hard_line_break() || range.is_empty() || range.start >= drawn_end
                    {
                        continue;
                    }
                    let clamped_end = range.end.min(drawn_end);
                    if clamped_end > range.start {
                        cluster_spans.push(ClusterSpan {
                            start: range.start,
                            end: clamped_end,
                            left: origin[0] + x_min * inv_scale,
                            right: origin[0] + x_max * inv_scale,
                            rtl,
                        });
                    }
                }
            }

            let empty_x = crate::text::bidi::empty_line_cursor_x(
                &line,
                &buffer.layout,
                buffer.align,
                buffer.max_width_phys,
                inv_scale,
            );
            let row_layout = RowLayout {
                row,
                line_rtl: buffer.layout.is_rtl(),
                line_top: origin[1] + metrics.block_min_coord * inv_scale,
                line_height: metrics.line_height * inv_scale,
                empty_x: origin[0] + empty_x,
                clusters: &cluster_spans,
            };
            row_layout.push_runs(&mut runs, &text, line_range.start..content_end, line_break);
            row += 1;
        }

        if runs.is_empty() {
            let line_height = buffer.line_height();
            runs.push(EditTextRun {
                row: 0,
                rtl: buffer.layout.is_rtl(),
                bounds: Rect::new(origin[0], origin[1], 0.0, line_height),
                bytes: 0..0,
                chars: Vec::new(),
                ends_in_break: false,
            });
        }

        Self {
            text: text.to_string(),
            runs,
            selection,
        }
    }
}

/// Splits a trailing hard line break (`\r\n`, `\n`, `\r`, `\u{2028}`, `\u{2029}`)
/// off `raw_slice`, matching `parley`'s hard line-break set, returning
/// `(content_end_byte, Option<break_byte_range>)` in whole-text byte offsets.
#[cfg(feature = "text")]
fn split_trailing_hard_break(raw_slice: &str, line_start: usize) -> (usize, Option<Range<usize>>) {
    let line_end = line_start + raw_slice.len();
    if raw_slice.ends_with("\r\n") {
        let content_end = line_end - 2;
        return (content_end, Some(content_end..line_end));
    }
    if let Some(last) = raw_slice.chars().next_back()
        && matches!(last, '\n' | '\r' | '\u{2028}' | '\u{2029}')
    {
        let content_end = line_end - last.len_utf8();
        return (content_end, Some(content_end..line_end));
    }
    (line_end, None)
}

/// One drawn cluster on a visual row in window space.
#[cfg(feature = "text")]
struct ClusterSpan {
    start: usize,
    end: usize,
    left: f32,
    right: f32,
    rtl: bool,
}

/// One visual row being read into runs.
#[cfg(feature = "text")]
struct RowLayout<'a> {
    row: usize,
    line_rtl: bool,
    line_top: f32,
    line_height: f32,
    empty_x: f32,
    clusters: &'a [ClusterSpan],
}

/// A character placed on its row: its bytes in the whole text, its extent in
/// window space, its direction, and whether a glyph draws it.
#[cfg(feature = "text")]
struct Placed {
    bytes: Range<usize>,
    left: f32,
    right: f32,
    rtl: bool,
    drawn: bool,
}

#[cfg(feature = "text")]
impl RowLayout<'_> {
    /// Splits the row's bytes `bytes` (whole-text offsets) into characters,
    /// places each, and pushes one run per stretch of one direction.
    fn push_runs(
        &self,
        runs: &mut Vec<EditTextRun>,
        full_text: &str,
        bytes: Range<usize>,
        line_break: Option<Range<usize>>,
    ) {
        use unicode_segmentation::UnicodeSegmentation;

        let mut placed: Vec<Placed> = Vec::new();
        let Some(row_text) = full_text.get(bytes.clone()) else {
            return;
        };
        for (offset, grapheme) in row_text.grapheme_indices(true) {
            let start = bytes.start + offset;
            let end = start + grapheme.len();
            let extent = self.extent(full_text, start..end);
            let (left, right, rtl) = extent.unwrap_or_else(|| {
                let edge = self.trailing_edge(placed.last());
                (edge, edge, placed.last().map_or(self.line_rtl, |p| p.rtl))
            });
            placed.push(Placed {
                bytes: start..end,
                left,
                right,
                rtl,
                drawn: extent.is_some(),
            });
        }
        if let Some(line_break) = line_break.clone() {
            let edge = self.trailing_edge(placed.last());
            let rtl = placed.last().map_or(self.line_rtl, |p| p.rtl);
            placed.push(Placed {
                bytes: line_break,
                left: edge,
                right: edge,
                rtl,
                drawn: false,
            });
        }

        let top = self.line_top;
        let height = self.line_height;
        if placed.is_empty() {
            let at = bytes.start;
            let edge = self.trailing_edge(None);
            runs.push(EditTextRun {
                row: self.row,
                rtl: self.line_rtl,
                bounds: Rect::new(edge, top, 0.0, height),
                bytes: at..at,
                chars: Vec::new(),
                ends_in_break: false,
            });
            return;
        }
        let group_count = placed.chunk_by(|a, b| a.rtl == b.rtl).count();
        for (index, group) in placed.chunk_by(|a, b| a.rtl == b.rtl).enumerate() {
            let rtl = group[0].rtl;
            let left = group.iter().map(|p| p.left).fold(f32::INFINITY, f32::min);
            let right = group
                .iter()
                .map(|p| p.right)
                .fold(f32::NEG_INFINITY, f32::max);
            let chars = group
                .iter()
                .map(|p| EditTextChar {
                    bytes: p.bytes.clone(),
                    offset: if rtl { right - p.right } else { p.left - left },
                    advance: p.right - p.left,
                    drawn: p.drawn,
                })
                .collect();
            runs.push(EditTextRun {
                row: self.row,
                rtl,
                bounds: Rect::new(left, top, right - left, height),
                bytes: group[0].bytes.start..group[group.len() - 1].bytes.end,
                chars,
                ends_in_break: line_break.is_some() && index + 1 == group_count,
            });
        }
    }

    /// The extent of the character at `bytes` (whole-text offsets) in window
    /// space, and its direction; `None` if no glyph draws it.
    ///
    /// A cluster that draws several characters — a ligature — is shared among
    /// them evenly, in reading order; a character drawn by several clusters
    /// spans them all.
    fn extent(&self, full_text: &str, bytes: Range<usize>) -> Option<(f32, f32, bool)> {
        use unicode_segmentation::UnicodeSegmentation;

        let mut extent: Option<(f32, f32, bool)> = None;
        for c in self.clusters {
            if c.start >= bytes.end || c.end <= bytes.start || c.start >= c.end {
                continue;
            }
            let Some(cluster) = full_text.get(c.start..c.end) else {
                continue;
            };
            let starts: Vec<usize> = cluster
                .grapheme_indices(true)
                .map(|(i, _)| c.start + i)
                .collect();
            let shares = starts.len().max(1) as f32;
            let first = starts
                .iter()
                .filter(|&&s| s < bytes.start.max(c.start))
                .count();
            let last = starts
                .iter()
                .filter(|&&s| s < bytes.end.min(c.end))
                .count()
                .max(first + 1);
            let w = c.right - c.left;
            let (near, far) = (first as f32 / shares * w, last as f32 / shares * w);
            let (left, right) = if c.rtl {
                (c.left + w - far, c.left + w - near)
            } else {
                (c.left + near, c.left + far)
            };
            extent = Some(match extent {
                Some((l, r, d)) => (l.min(left), r.max(right), d),
                None => (left, right, c.rtl),
            });
        }
        extent
    }

    /// Where the character after `last` would start: its trailing edge, or
    /// the row's leading edge when the row has no characters yet.
    fn trailing_edge(&self, last: Option<&Placed>) -> f32 {
        match last {
            Some(p) if p.rtl => p.left,
            Some(p) => p.right,
            None => {
                let cluster_edges = self
                    .clusters
                    .iter()
                    .map(|c| if self.line_rtl { c.right } else { c.left });
                let edge = if self.line_rtl {
                    cluster_edges.fold(f32::NEG_INFINITY, f32::max)
                } else {
                    cluster_edges.fold(f32::INFINITY, f32::min)
                };
                if edge.is_finite() { edge } else { self.empty_x }
            }
        }
    }
}

#[cfg(all(test, feature = "text"))]
mod tests {
    use super::*;
    use crate::text::TextRenderer;

    const FONT_SIZE: f32 = 16.0;
    const LINE_HEIGHT: f32 = 20.0;
    const ORIGIN: [f32; 2] = [10.0, 40.0];
    /// Wide enough that nothing wraps.
    const UNBOUNDED: f32 = 100_000.0;

    fn shaped(
        renderer: &mut TextRenderer,
        text: &str,
        width: f32,
    ) -> (EditTextLayout, crate::text::TextBuffer) {
        let buffer = renderer.create_buffer_with_width(text, FONT_SIZE, LINE_HEIGHT, width);
        let layout =
            EditTextLayout::from_buffer(&buffer, ORIGIN, 1.0 / renderer.scale_factor(), None);
        (layout, buffer)
    }

    fn layout_of(text: &str, width: f32) -> EditTextLayout {
        shaped(&mut TextRenderer::new(), text, width).0
    }

    /// Every byte of the text is in exactly one character, in order, and
    /// each run holds exactly its characters' bytes.
    fn assert_partitions(layout: &EditTextLayout) {
        let mut next = 0;
        for run in &layout.runs {
            assert_eq!(run.bytes.start, next, "run starts where the last ended");
            for ch in &run.chars {
                assert_eq!(ch.bytes.start, next, "{:?}", layout.text);
                assert!(ch.bytes.end > ch.bytes.start);
                next = ch.bytes.end;
            }
            assert_eq!(run.bytes.end, next, "run ends with its last character");
        }
        assert_eq!(next, layout.text.len());
    }

    /// The window x of a caret at `(run, index)`.
    fn caret_x(layout: &EditTextLayout, (run, index): (usize, usize)) -> f32 {
        let run = &layout.runs[run];
        let along = match run.chars.get(index) {
            Some(ch) => ch.offset,
            None => run.chars.last().map_or(0.0, |ch| ch.offset + ch.advance),
        };
        if run.rtl {
            run.bounds.x + run.bounds.width - along
        } else {
            run.bounds.x + along
        }
    }

    fn boundaries(text: &str) -> Vec<usize> {
        use unicode_segmentation::UnicodeSegmentation;
        text.grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .collect()
    }

    #[test]
    fn every_byte_is_in_one_character() {
        for text in [
            "hello world",
            "",
            "ab\ncd",
            "ab\n",
            "\n\n",
            "ab\r\ncd",
            "e\u{301}\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}x",
        ] {
            let layout = layout_of(text, UNBOUNDED);
            assert_eq!(layout.text, text);
            assert_partitions(&layout);
        }
        let wrapped = layout_of("one two three four five six seven", 60.0);
        assert!(
            wrapped.runs.len() > 2,
            "{} runs at 60 px",
            wrapped.runs.len()
        );
        assert_partitions(&wrapped);
    }

    #[test]
    fn a_caret_is_told_where_it_is_drawn() {
        let mut renderer = TextRenderer::new();
        for (text, width) in [
            ("one two three four five six seven", 60.0),
            ("ab\ncd\n\nef", UNBOUNDED),
            ("well-known-hyphenated-words", 60.0),
            ("", UNBOUNDED),
        ] {
            let (layout, buffer) = shaped(&mut renderer, text, width);
            for byte in boundaries(text) {
                let Some((x, y, _)) = renderer.get_cursor_pos(&buffer, byte) else {
                    continue;
                };
                let position = layout.position_of(byte).expect("a boundary has a position");
                let run = &layout.runs[position.0];
                assert_eq!(
                    run.bounds.y,
                    ORIGIN[1] + y,
                    "{text:?} at {byte}: told row {}, drawn at y {y}",
                    run.row
                );
                let told = caret_x(&layout, position);
                assert!(
                    (told - (ORIGIN[0] + x)).abs() < 0.01,
                    "{text:?} at {byte}: told x {told}, drawn at {}",
                    ORIGIN[0] + x
                );
            }
        }
    }

    #[test]
    fn a_wrap_after_a_hyphen_keeps_its_caret_on_the_earlier_row() {
        let text = "well-known-hyphenated-words";
        let layout = layout_of(text, 60.0);
        assert!(layout.runs.len() > 1, "the text wraps at a hyphen at 60 px");
        assert_eq!(
            layout.text[layout.runs[0].bytes.clone()].chars().last(),
            Some('-')
        );
        let first_end = layout.runs[0].bytes.end;
        assert!(layout.runs[0].chars.last().is_some_and(|ch| ch.drawn));
        assert_eq!(
            layout.position_of(first_end),
            Some((0, layout.runs[0].chars.len())),
            "the end of the first row, not the start of the second"
        );
    }

    #[test]
    fn a_space_swallowed_by_a_wrap_moves_the_caret_after_it_to_the_next_row() {
        let layout = layout_of("one two three four five six seven", 60.0);
        let first = &layout.runs[0];
        let swallowed = first.chars.last().expect("the first row has characters");
        assert_eq!(&layout.text[swallowed.bytes.clone()], " ");
        assert!(!swallowed.drawn);
        assert_eq!(swallowed.advance, 0.0);
        assert_eq!(layout.position_of(first.bytes.end), Some((1, 0)));
        assert_eq!(
            layout.position_of(swallowed.bytes.start),
            Some((0, first.chars.len() - 1)),
            "before the space is still the first row"
        );
    }

    #[test]
    fn a_hard_break_ends_its_line_and_the_caret_stands_before_it() {
        let layout = layout_of("ab\ncd", UNBOUNDED);
        assert_eq!(layout.runs.len(), 2);
        assert!(layout.runs[0].ends_in_break);
        assert_eq!(
            layout.runs[0].chars.last().map(|c| c.bytes.clone()),
            Some(2..3)
        );
        assert!(!layout.runs[1].ends_in_break);
        assert_eq!(layout.position_of(2), Some((0, 2)));
        assert_eq!(layout.position_of(3), Some((1, 0)));
        assert_eq!(layout.position_of(5), Some((1, 2)));
        assert_eq!(layout.position_of(6), None);
    }

    #[test]
    fn crlf_is_one_character() {
        let layout = layout_of("ab\r\ncd", UNBOUNDED);
        assert_eq!(
            layout.runs[0].chars.last().map(|c| c.bytes.clone()),
            Some(2..4)
        );
        assert_eq!(layout.position_of(4), Some((1, 0)));
    }

    #[test]
    fn an_empty_text_is_one_empty_run() {
        let layout = layout_of("", UNBOUNDED);
        assert_eq!(layout.runs.len(), 1);
        assert!(layout.runs[0].chars.is_empty());
        assert_eq!(layout.position_of(0), Some((0, 0)));
        assert_eq!(layout.position_of(1), None);
    }

    #[test]
    fn text_ending_in_a_break_ends_on_an_empty_row() {
        let layout = layout_of("ab\n", UNBOUNDED);
        assert_eq!(layout.runs.len(), 2);
        assert_eq!(layout.runs[1].row, 1);
        assert_eq!(layout.runs[1].bytes, 3..3);
        assert_eq!(layout.position_of(3), Some((1, 0)));
    }

    #[test]
    fn a_grapheme_cluster_is_one_character() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        let text = format!("e\u{301}{family}x");
        let layout = layout_of(&text, UNBOUNDED);
        let lengths: Vec<usize> = layout.runs[0].chars.iter().map(|c| c.bytes.len()).collect();
        assert_eq!(lengths, vec![3, family.len(), 1]);
        // Inside a cluster, the caret takes the cluster.
        assert_eq!(layout.position_of(1), Some((0, 0)));
        assert_eq!(layout.position_of(4), Some((0, 1)));
    }

    #[test]
    fn right_to_left_text_is_its_own_run_measured_from_the_right() {
        let layout = layout_of("abc \u{5E9}\u{5DC}\u{5D5}\u{5DD}", UNBOUNDED);
        assert_eq!(layout.runs.len(), 2, "{:#?}", layout.runs);
        let (ltr, rtl) = (&layout.runs[0], &layout.runs[1]);
        assert!(!ltr.rtl && rtl.rtl);
        assert_eq!(ltr.row, rtl.row);
        assert_eq!(rtl.chars.len(), 4);
        assert_eq!(
            rtl.chars[0].offset, 0.0,
            "the first letter is at the right edge"
        );
        for pair in rtl.chars.windows(2) {
            assert!(pair[1].offset >= pair[0].offset + pair[0].advance - 0.01);
        }
    }

    #[test]
    fn words_start_where_the_editor_steps_to_them() {
        let text = "  hello  world x";
        let layout = layout_of(text, UNBOUNDED);
        assert_eq!(layout.word_starts(0), vec![0, 2, 9, 15]);
        for start in [2, 9, 15] {
            let end = crate::text::next_word(text, start);
            assert_eq!(crate::text::prev_word(text, end), start);
        }
        assert!(layout.word_starts(1).is_empty(), "no such run");
    }

    #[test]
    fn a_wrapped_row_opens_with_a_word() {
        let layout = layout_of("one two three four five six seven", 60.0);
        for (index, _) in layout.runs.iter().enumerate() {
            assert_eq!(layout.word_starts(index).first(), Some(&0), "run {index}");
        }
    }

    #[test]
    fn a_new_paragraph_starts_a_word_even_on_whitespace() {
        let layout = layout_of("ab\n  cd", UNBOUNDED);
        assert_eq!(layout.word_starts(1), vec![0, 2]);
    }

    #[test]
    fn the_selection_is_kept() {
        let mut renderer = TextRenderer::new();
        let buffer = renderer.create_buffer_with_width("abc", FONT_SIZE, LINE_HEIGHT, UNBOUNDED);
        let layout = EditTextLayout::from_buffer(&buffer, ORIGIN, 1.0, Some((3, 1)));
        assert_eq!(layout.selection, Some((3, 1)));
    }
}
