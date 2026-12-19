//! Paragraph base-direction forcing and bidirectional cursor/selection helpers.
//!
//! `cosmic-text 0.19` always infers paragraph base direction from each line's
//! first strong character (`BidiInfo::new(line, None)`), which breaks strings
//! like `"42 items"`, `"(123)"`, `"Hello!"`, or empty lines inside an explicit
//! RTL container — and breaks Arabic/Hebrew text inside an explicit LTR
//! container.
//!
//! When a line's natural UAX #9 base direction differs from the requested
//! [`ResolvedDirection`], this module prepends a single directional mark
//! (`U+200F RLM` for RTL, `U+200E LRM` for LTR) to that line and tags the
//! resulting [`cosmic_text::BufferLine`] via [`cosmic_text::BufferLine::set_metadata`].
//! Unlike directional isolates (`RLI`/`LRI`..`PDI`), `RLM`/`LRM` are strong
//! characters that UAX #9 Rule P2 actually reads, setting `ShapeLine::rtl`
//! accurately while matching paragraph `sos` (`R`/`L`) without converting
//! European digits to Arabic-Indic (since `RLM` has class `R`, not `AL`).
//!
//! Lines whose natural direction already matches the requested direction —
//! including all ASCII/Latin text in LTR and all Arabic/Hebrew-leading text in
//! RTL — receive no prefix and take a zero-allocation fast path. Every buffer
//! consumer (rendering, hit-testing, caret geometry, selection rects, and
//! `EditTextLayout`) reads the line metadata through the helpers here so raw
//! UTF-8 byte offsets stay transparent to callers.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ops::Range;

use cosmic_text::{Align, Buffer, BufferLine, LayoutGlyph, LayoutRun, LineEnding, LineIter};

use crate::api::text_content::{StyledSpan, TextAlign};
use crate::api::{ResolvedDirection, detect_first_strong_direction};

/// U+200E LEFT-TO-RIGHT MARK (`BidiClass::L`), 3 bytes in UTF-8.
const LRM: char = '\u{200E}';
/// U+200F RIGHT-TO-LEFT MARK (`BidiClass::R`), 3 bytes in UTF-8.
const RLM: char = '\u{200F}';
/// UTF-8 byte length of both `LRM` and `RLM`.
pub(crate) const DIRECTION_MARK_LEN: usize = 3;

/// `BufferLine::metadata` tag indicating Lumina prepended `U+200E LRM` to the line.
pub(crate) const LINE_META_PREFIX_LTR: usize = 1;
/// `BufferLine::metadata` tag indicating Lumina prepended `U+200F RLM` to the line.
pub(crate) const LINE_META_PREFIX_RTL: usize = 2;

/// Resolves logical [`TextAlign`] against a view's [`ResolvedDirection`] to a
/// physical `cosmic_text::Align` (`Left`, `Center`, or `Right`).
#[inline]
pub(crate) fn physical_cosmic_align(align: TextAlign, direction: ResolvedDirection) -> Align {
    match (align, direction) {
        (TextAlign::Start, ResolvedDirection::Ltr) | (TextAlign::End, ResolvedDirection::Rtl) => {
            Align::Left
        }
        (TextAlign::End, ResolvedDirection::Ltr) | (TextAlign::Start, ResolvedDirection::Rtl) => {
            Align::Right
        }
        (TextAlign::Center, _) => Align::Center,
    }
}

/// Number of injected directional-prefix bytes at the start of `line` (`0` or `3`).
#[inline]
pub(crate) fn line_prefix_bytes(line: &BufferLine) -> usize {
    match line.metadata() {
        Some(LINE_META_PREFIX_LTR | LINE_META_PREFIX_RTL) => DIRECTION_MARK_LEN,
        _ => 0,
    }
}

/// Explicit direction forced on `line` via an injected prefix, if any.
#[inline]
pub(crate) fn line_forced_direction(line: &BufferLine) -> Option<ResolvedDirection> {
    match line.metadata() {
        Some(LINE_META_PREFIX_LTR) => Some(ResolvedDirection::Ltr),
        Some(LINE_META_PREFIX_RTL) => Some(ResolvedDirection::Rtl),
        _ => None,
    }
}

/// Returns `true` when `glyph` represents the invisible directional prefix mark
/// injected by Lumina at byte `0..3` of `line`.
#[inline]
pub(crate) fn is_prefix_glyph(line: &BufferLine, glyph: &LayoutGlyph) -> bool {
    let prefix = line_prefix_bytes(line);
    prefix > 0 && glyph.end <= prefix
}

/// Returns `glyph`'s byte range within `line` in **raw** (prefix-stripped) coordinates.
#[inline]
pub(crate) fn glyph_raw_range(line: &BufferLine, glyph: &LayoutGlyph) -> Range<usize> {
    let prefix = line_prefix_bytes(line);
    glyph.start.saturating_sub(prefix)..glyph.end.saturating_sub(prefix)
}

/// Physical x coordinate (in buffer space) of a glyph's logical leading edge
/// (where a caret before the glyph sits: left edge for LTR, right edge for RTL).
#[inline]
pub(crate) fn glyph_leading_x(glyph: &LayoutGlyph) -> f32 {
    if glyph.level.is_rtl() {
        glyph.x + glyph.w
    } else {
        glyph.x
    }
}

/// Physical x coordinate (in buffer space) of a glyph's logical trailing edge
/// (where a caret after the glyph sits: right edge for LTR, left edge for RTL).
#[inline]
pub(crate) fn glyph_trailing_x(glyph: &LayoutGlyph) -> f32 {
    if glyph.level.is_rtl() {
        glyph.x
    } else {
        glyph.x + glyph.w
    }
}

/// Returns whether paragraph `line_i` in `buffer` has an RTL base direction.
pub(crate) fn line_is_rtl(buffer: &Buffer, line_i: usize) -> bool {
    let Some(line) = buffer.lines.get(line_i) else {
        return false;
    };
    if let Some(shape) = line.shape_opt() {
        return shape.rtl;
    }
    line_forced_direction(line).is_some_and(ResolvedDirection::is_rtl)
}

/// Returns the logical x coordinate for a caret on an empty visual line `line_i`
/// (relative to the buffer origin).
pub(crate) fn empty_line_cursor_x(buffer: &Buffer, line_i: usize, inv_scale: f32) -> f32 {
    let Some(phys_width) = buffer.size().0 else {
        return 0.0;
    };
    let rtl = line_is_rtl(buffer, line_i);
    let align = buffer
        .lines
        .get(line_i)
        .and_then(|line| line.align())
        .unwrap_or(if rtl { Align::Right } else { Align::Left });
    let phys_x = match align {
        Align::Left | Align::Justified => 0.0,
        Align::Center => phys_width * 0.5,
        Align::Right => phys_width,
        Align::End => {
            if rtl {
                0.0
            } else {
                phys_width
            }
        }
    };
    phys_x * inv_scale
}

/// Computes the raw (prefix-stripped) absolute UTF-8 byte offset of each logical
/// line in `buffer` plus the total raw byte length, counting each line's actual
/// line ending (`\n`, `\r\n`, `\r`, `\n\r`, or none).
pub(crate) fn raw_line_byte_offsets(buffer: &Buffer) -> (Vec<usize>, usize) {
    let mut offsets = Vec::with_capacity(buffer.lines.len());
    let mut cumulative = 0usize;
    for line in &buffer.lines {
        offsets.push(cumulative);
        let raw_len = line.text().len().saturating_sub(line_prefix_bytes(line));
        cumulative += raw_len + line.ending().as_str().len();
    }
    (offsets, cumulative)
}

/// Line-mapping metadata for remapping raw `StyledSpan` byte ranges into a
/// direction-prefixed buffer string.
#[derive(Debug, Clone, Copy)]
struct LinePrefixEntry {
    /// Start byte of this line in the raw input text.
    raw_start: usize,
    /// Cumulative prefix bytes inserted strictly before this line's own prefix.
    prefix_before: usize,
    /// Cumulative prefix bytes inserted up to and including this line's prefix.
    prefix_after: usize,
}

/// Input text prepared for shaping with optional per-line directional marks.
pub(crate) struct PreparedDirectionalText<'a> {
    /// Text to hand to `cosmic-text` (`Cow::Borrowed` on the zero-allocation fast path).
    pub(crate) text: Cow<'a, str>,
    /// Per-`BufferLine` metadata tags (`None` when the line was not prefixed).
    /// Empty when no line in the buffer needed a prefix.
    line_tags: Vec<Option<usize>>,
    /// Per-line raw-to-shaped byte offset entries (populated iff `!line_tags.is_empty()`).
    entries: Vec<LinePrefixEntry>,
}

impl<'a> PreparedDirectionalText<'a> {
    /// Returns a zero-allocation passthrough wrapper around `text`.
    fn borrowed(text: &'a str) -> Self {
        Self {
            text: Cow::Borrowed(text),
            line_tags: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// Writes Lumina's per-line directional prefix tags onto `buffer.lines`.
    pub(crate) fn apply_line_metadata(&self, buffer: &mut Buffer) {
        if self.line_tags.is_empty() {
            return;
        }
        for (line, tag) in buffer.lines.iter_mut().zip(&self.line_tags) {
            if let Some(meta) = *tag {
                line.set_metadata(meta);
            }
        }
    }

    /// Maps raw byte-range [`StyledSpan`]s into the prepared text's byte space.
    /// Zero-allocation passthrough when no directional prefix was injected.
    pub(crate) fn remap_spans<'s>(&self, spans: &'s [StyledSpan]) -> Cow<'s, [StyledSpan]> {
        if self.entries.is_empty() || spans.is_empty() {
            return Cow::Borrowed(spans);
        }
        let remapped = spans
            .iter()
            .map(|span| StyledSpan {
                range: self.remap_start(span.range.start)..self.remap_end(span.range.end),
                style: span.style.clone(),
            })
            .collect();
        Cow::Owned(remapped)
    }

    fn remap_start(&self, raw_offset: usize) -> usize {
        // Find the last line whose raw_start <= raw_offset; its content starts
        // after its own directional prefix (`prefix_after`).
        let idx = self
            .entries
            .partition_point(|entry| entry.raw_start <= raw_offset)
            .saturating_sub(1);
        let shift = self.entries.get(idx).map_or(0, |entry| entry.prefix_after);
        raw_offset + shift
    }

    fn remap_end(&self, raw_offset: usize) -> usize {
        // If `raw_offset` lands exactly on the start of line `k > 0`, the span
        // ended at the preceding line's ending — stop *before* line `k`'s prefix.
        let idx = self
            .entries
            .partition_point(|entry| entry.raw_start < raw_offset);
        if let Some(entry) = self.entries.get(idx)
            && entry.raw_start == raw_offset
        {
            return raw_offset + entry.prefix_before;
        }
        let prev_idx = idx.saturating_sub(1);
        let shift = self
            .entries
            .get(prev_idx)
            .map_or(0, |entry| entry.prefix_after);
        raw_offset + shift
    }
}

/// Returns whether a line slice requires an injected directional mark to force
/// `target` as its UAX #9 paragraph base direction.
#[inline]
fn line_needs_prefix(line_str: &str, target: ResolvedDirection) -> bool {
    let natural = detect_first_strong_direction(line_str);
    match target {
        ResolvedDirection::Ltr => natural == Some(ResolvedDirection::Rtl),
        ResolvedDirection::Rtl => natural != Some(ResolvedDirection::Rtl),
    }
}

/// Returns `direction` only when shaping `text` under it actually differs from
/// UAX #9 auto-detection (so ASCII-in-LTR and Arabic-in-RTL share cache keys
/// with directionless measurement calls).
pub(crate) fn effective_shaping_direction(
    text: &str,
    direction: Option<ResolvedDirection>,
) -> Option<ResolvedDirection> {
    let target = direction?;
    if target == ResolvedDirection::Ltr && text.is_ascii() {
        return None;
    }
    let mut had_any = false;
    let mut last_ending = LineEnding::None;
    for (range, ending) in LineIter::new(text) {
        had_any = true;
        last_ending = ending;
        if line_needs_prefix(&text[range], target) {
            return Some(target);
        }
    }
    if (!had_any || last_ending != LineEnding::None) && line_needs_prefix("", target) {
        return Some(target);
    }
    None
}

/// Prepares `text` for shaping under an optional explicit paragraph `direction`.
///
/// Matches `cosmic-text`'s `LineIter` + trailing-empty-line splitting 1-to-1 so
/// `apply_line_metadata` tags the exact `BufferLine`s that received a mark.
pub(crate) fn prepare_directional_text<'a>(
    text: &'a str,
    direction: Option<ResolvedDirection>,
) -> PreparedDirectionalText<'a> {
    let Some(target) = direction else {
        return PreparedDirectionalText::borrowed(text);
    };

    // Fast path: pure ASCII text in LTR can never have an RTL first strong char.
    if target == ResolvedDirection::Ltr && text.is_ascii() {
        return PreparedDirectionalText::borrowed(text);
    }

    // Collect logical lines matching `cosmic_text::Buffer::set_text_impl`.
    let mut raw_lines: Vec<(Range<usize>, LineEnding)> = LineIter::new(text).collect();
    let needs_trailing_empty = raw_lines
        .last()
        .is_none_or(|(_, ending)| *ending != LineEnding::None);
    if needs_trailing_empty {
        raw_lines.push((text.len()..text.len(), LineEnding::None));
    }

    let any_needs_prefix = raw_lines
        .iter()
        .any(|(range, _)| line_needs_prefix(&text[range.clone()], target));
    if !any_needs_prefix {
        return PreparedDirectionalText::borrowed(text);
    }

    let (mark, tag) = match target {
        ResolvedDirection::Ltr => (LRM, LINE_META_PREFIX_LTR),
        ResolvedDirection::Rtl => (RLM, LINE_META_PREFIX_RTL),
    };

    let mut out = String::with_capacity(text.len() + raw_lines.len() * DIRECTION_MARK_LEN);
    let mut line_tags = Vec::with_capacity(raw_lines.len());
    let mut entries = Vec::with_capacity(raw_lines.len());
    let mut cumulative_prefix = 0usize;

    for (range, ending) in raw_lines {
        let line_slice = &text[range.clone()];
        let prefix_before = cumulative_prefix;
        if line_needs_prefix(line_slice, target) {
            out.push(mark);
            cumulative_prefix += DIRECTION_MARK_LEN;
            line_tags.push(Some(tag));
        } else {
            line_tags.push(None);
        }
        entries.push(LinePrefixEntry {
            raw_start: range.start,
            prefix_before,
            prefix_after: cumulative_prefix,
        });
        out.push_str(line_slice);
        out.push_str(ending.as_str());
    }

    PreparedDirectionalText {
        text: Cow::Owned(out),
        line_tags,
        entries,
    }
}

/// One caret stop along a visual row, in strictly left-to-right visual order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct VisualStop {
    /// Logical x coordinate relative to the text buffer origin.
    pub(crate) x: f32,
    /// Raw absolute UTF-8 byte offset in the source text.
    pub(crate) byte: usize,
    /// Visual-to-logical affinity at this stop (meaningful at bidi run seams).
    pub(crate) affinity: crate::text::CursorAffinity,
}

/// A collapsed visual glyph cluster on a row (merging zero-width combining
/// marks that share the same byte range and bidi level with their base glyph).
#[derive(Debug, Clone, Copy)]
struct VisualCluster {
    x_min: f32,
    x_max: f32,
    abs_start: usize,
    abs_end: usize,
    level: unicode_bidi::Level,
}

impl VisualCluster {
    #[inline]
    fn left_byte(self) -> usize {
        if self.level.is_rtl() {
            self.abs_end
        } else {
            self.abs_start
        }
    }

    #[inline]
    fn right_byte(self) -> usize {
        if self.level.is_rtl() {
            self.abs_start
        } else {
            self.abs_end
        }
    }
}

/// Builds the strictly left-to-right sequence of visual caret stops for `run`.
///
/// Serves as the single source of truth for caret geometry (`get_cursor_pos`),
/// click hit-testing (`hit_rows_with_bounds`), and visual Left/Right navigation
/// so all three agree on every pure LTR, pure RTL, and mixed-bidi row.
///
/// At a bidi seam between two adjacent visual clusters of different levels, two
/// logical byte offsets share the same visual x coordinate. Resolving each seam
/// to one unique byte offset — preferring a byte that does not already appear at
/// an unambiguous edge, and breaking ties in favor of the outer (lower bidi
/// level) run — ensures every visual stop on a row maps to a distinct byte
/// offset and visual arrow stepping never loops or stalls.
pub(crate) fn visual_stops_for_run(
    buffer: &Buffer,
    run: &LayoutRun<'_>,
    line_offset: usize,
    inv_scale: f32,
) -> Vec<VisualStop> {
    let line = buffer.lines.get(run.line_i);
    let mut clusters: Vec<VisualCluster> = Vec::with_capacity(run.glyphs.len());

    for glyph in run.glyphs {
        if line.is_some_and(|l| is_prefix_glyph(l, glyph)) {
            continue;
        }
        let raw = line.map_or(glyph.start..glyph.end, |l| glyph_raw_range(l, glyph));
        let abs_start = line_offset + raw.start;
        let abs_end = line_offset + raw.end;
        let g_min = glyph.x;
        let g_max = glyph.x + glyph.w;
        if let Some(last) = clusters.last_mut()
            && last.abs_start == abs_start
            && last.abs_end == abs_end
            && last.level == glyph.level
        {
            last.x_min = last.x_min.min(g_min);
            last.x_max = last.x_max.max(g_max);
            continue;
        }
        clusters.push(VisualCluster {
            x_min: g_min,
            x_max: g_max,
            abs_start,
            abs_end,
            level: glyph.level,
        });
    }

    if clusters.is_empty() {
        let empty_x = empty_line_cursor_x(buffer, run.line_i, inv_scale);
        return vec![VisualStop {
            x: empty_x,
            byte: line_offset,
            affinity: crate::text::CursorAffinity::After,
        }];
    }

    // `cosmic-text` emits RTL paragraphs in visual right-to-left order.
    if line_is_rtl(buffer, run.line_i) {
        clusters.reverse();
    }
    clusters.sort_by(|a, b| a.x_min.total_cmp(&b.x_min));

    // Collect candidates at each of the `clusters.len() + 1` visual boundary
    // positions from leftmost to rightmost.
    #[derive(Clone, Copy)]
    enum Slot {
        Single {
            x: f32,
            byte: usize,
            affinity: crate::text::CursorAffinity,
        },
        Seam {
            x: f32,
            left: (usize, unicode_bidi::Level, crate::text::CursorAffinity),
            right: (usize, unicode_bidi::Level, crate::text::CursorAffinity),
        },
    }

    let mut slots: Vec<Slot> = Vec::with_capacity(clusters.len() + 1);
    let mut used_bytes: HashSet<usize> = HashSet::with_capacity(clusters.len() + 1);

    let first = clusters[0];
    let first_byte = first.left_byte();
    let first_aff = if first.level.is_rtl() {
        crate::text::CursorAffinity::Before
    } else {
        crate::text::CursorAffinity::After
    };
    used_bytes.insert(first_byte);
    slots.push(Slot::Single {
        x: first.x_min * inv_scale,
        byte: first_byte,
        affinity: first_aff,
    });

    for pair in clusters.windows(2) {
        let left_c = pair[0];
        let right_c = pair[1];
        let x = ((left_c.x_max + right_c.x_min) * 0.5) * inv_scale;
        let l_byte = left_c.right_byte();
        let r_byte = right_c.left_byte();
        if l_byte == r_byte {
            used_bytes.insert(l_byte);
            slots.push(Slot::Single {
                x,
                byte: l_byte,
                affinity: crate::text::CursorAffinity::After,
            });
        } else {
            let l_aff = if left_c.level.is_rtl() {
                crate::text::CursorAffinity::After
            } else {
                crate::text::CursorAffinity::Before
            };
            let r_aff = if right_c.level.is_rtl() {
                crate::text::CursorAffinity::Before
            } else {
                crate::text::CursorAffinity::After
            };
            slots.push(Slot::Seam {
                x,
                left: (l_byte, left_c.level, l_aff),
                right: (r_byte, right_c.level, r_aff),
            });
        }
    }

    let last = clusters[clusters.len() - 1];
    let last_byte = last.right_byte();
    let last_aff = if last.level.is_rtl() {
        crate::text::CursorAffinity::After
    } else {
        crate::text::CursorAffinity::Before
    };
    used_bytes.insert(last_byte);
    slots.push(Slot::Single {
        x: last.x_max * inv_scale,
        byte: last_byte,
        affinity: last_aff,
    });

    let mut stops = Vec::with_capacity(slots.len());
    for slot in slots {
        match slot {
            Slot::Single { x, byte, affinity } => {
                stops.push(VisualStop { x, byte, affinity });
            }
            Slot::Seam {
                x,
                left: (lb, ll, la),
                right: (rb, rl, ra),
            } => {
                let l_used = used_bytes.contains(&lb);
                let r_used = used_bytes.contains(&rb);
                let (byte, affinity) = match (l_used, r_used) {
                    (false, true) => (lb, la),
                    (true, false) => (rb, ra),
                    // Prefer the outer (lower bidi level) run when both or neither are fresh.
                    _ if ll <= rl => (lb, la),
                    _ => (rb, ra),
                };
                used_bytes.insert(byte);
                stops.push(VisualStop { x, byte, affinity });
            }
        }
    }

    stops
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_ltr_takes_zero_allocation_fast_path() {
        let prepared =
            prepare_directional_text("Hello, world!\nLine 2", Some(ResolvedDirection::Ltr));
        assert!(matches!(prepared.text, Cow::Borrowed(_)));
        assert!(prepared.line_tags.is_empty());
    }

    #[test]
    fn pure_arabic_rtl_takes_zero_allocation_fast_path() {
        let prepared = prepare_directional_text("مرحبا بالعالم", Some(ResolvedDirection::Rtl));
        assert!(matches!(prepared.text, Cow::Borrowed(_)));
        assert!(prepared.line_tags.is_empty());
    }

    #[test]
    fn rtl_forces_prefix_on_neutral_numeric_latin_and_empty_lines() {
        for sample in ["", "42 items", "(123)", "Hello!"] {
            let prepared = prepare_directional_text(sample, Some(ResolvedDirection::Rtl));
            assert!(
                prepared.text.starts_with(RLM),
                "expected RLM prefix for {sample:?}, got {:?}",
                prepared.text
            );
            assert_eq!(prepared.line_tags, vec![Some(LINE_META_PREFIX_RTL)]);
        }
    }

    #[test]
    fn ltr_forces_prefix_on_arabic_line() {
        let prepared = prepare_directional_text("مرحبا!", Some(ResolvedDirection::Ltr));
        assert!(prepared.text.starts_with(LRM));
        assert_eq!(prepared.line_tags, vec![Some(LINE_META_PREFIX_LTR)]);
    }

    #[test]
    fn multiline_selective_prefix_and_span_remapping() {
        // Line 0 ("Hello"): needs RLM (+3)
        // Line 1 ("مرحبا"): already RTL (+0)
        // Line 2 ("42"): needs RLM (+3)
        let raw = "Hello\nمرحبا\n42";
        let prepared = prepare_directional_text(raw, Some(ResolvedDirection::Rtl));
        assert_eq!(prepared.text.as_ref(), "\u{200F}Hello\nمرحبا\n\u{200F}42");
        assert_eq!(
            prepared.line_tags,
            vec![Some(LINE_META_PREFIX_RTL), None, Some(LINE_META_PREFIX_RTL),]
        );

        let line1_start = "Hello\n".len();
        let line1_end = line1_start + "مرحبا".len();
        let line2_start = line1_end + 1;
        let spans = vec![
            StyledSpan::new(0..5, crate::api::SpanStyle::new()),
            StyledSpan::new(line1_start..line1_end, crate::api::SpanStyle::new()),
            StyledSpan::new(line2_start..raw.len(), crate::api::SpanStyle::new()),
        ];
        let remapped = prepared.remap_spans(&spans);
        assert_eq!(&prepared.text[remapped[0].range.clone()], "Hello");
        assert_eq!(&prepared.text[remapped[1].range.clone()], "مرحبا");
        assert_eq!(&prepared.text[remapped[2].range.clone()], "42");
    }

    #[test]
    fn trailing_newline_prefixes_trailing_empty_line_in_rtl() {
        let prepared = prepare_directional_text("مرحبا\n", Some(ResolvedDirection::Rtl));
        assert_eq!(prepared.text.as_ref(), "مرحبا\n\u{200F}");
        assert_eq!(prepared.line_tags, vec![None, Some(LINE_META_PREFIX_RTL)]);
    }
}
