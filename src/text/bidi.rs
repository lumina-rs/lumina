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

use cosmic_text::{Align, Buffer, BufferLine, LayoutGlyph, LayoutRun};

use crate::api::text_content::{StyledSpan, TextAlign};
use crate::api::{ResolvedDirection, detect_first_strong_direction};

/// U+200E LEFT-TO-RIGHT MARK (`BidiClass::L`), 3 bytes in UTF-8.
const LRM: char = '\u{200E}';
/// U+200F RIGHT-TO-LEFT MARK (`BidiClass::R`), 3 bytes in UTF-8.
const RLM: char = '\u{200F}';
/// UTF-8 byte length of both `LRM` and `RLM`.
pub(crate) const DIRECTION_MARK_LEN: usize = 3;

/// Low 2 bits of `BufferLine::metadata` store Lumina's directional prefix tag.
const LINE_META_PREFIX_MASK: usize = 0b11;
/// `BufferLine::metadata` bits above `LINE_META_ENDING_SHIFT` optionally record
/// the original paragraph separator when a line ending was normalized to `'\n'`.
const LINE_META_ENDING_SHIFT: u32 = 2;

/// `BufferLine::metadata` tag indicating Lumina prepended `U+200E LRM` to the line.
pub(crate) const LINE_META_PREFIX_LTR: usize = 1;
/// `BufferLine::metadata` tag indicating Lumina prepended `U+200F RLM` to the line.
pub(crate) const LINE_META_PREFIX_RTL: usize = 2;

/// Paragraph separator kinds recognized by `LineIter` (`\r`/`\n`) plus the
/// non-CRLF Unicode `BidiClass::B` separators (`U+001C..=U+001E`, `U+0085`,
/// `U+2029`).
///
/// `cosmic-text 0.19`'s `Buffer::set_text` splits lines only on `\r`/`\n`,
/// whereas `ShapeLine::build` splits paragraphs via `unicode_bidi::BidiInfo`,
/// which treats every `BidiClass::B` scalar as a paragraph break and panics
/// with `assert_eq!(line_rtl, rtl)` whenever a single `BufferLine` contains
/// multiple paragraphs with differing base directions. Splitting on all
/// `BidiClass::B` separators before handing text to `Buffer::set_text` makes
/// that invariant hold for arbitrary UTF-8 while preserving raw byte offsets
/// via `BufferLine::metadata`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ParagraphEnding {
    None,
    Lf,
    CrLf,
    LfCr,
    Cr,
    Fs,
    Gs,
    Rs,
    Nel,
    Ps,
}

impl ParagraphEnding {
    const fn raw_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::LfCr => "\n\r",
            Self::Cr => "\r",
            Self::Fs => "\u{001C}",
            Self::Gs => "\u{001D}",
            Self::Rs => "\u{001E}",
            Self::Nel => "\u{0085}",
            Self::Ps => "\u{2029}",
        }
    }

    const fn raw_len(self) -> usize {
        self.raw_str().len()
    }

    /// Non-zero override code stored in `BufferLine::metadata >> LINE_META_ENDING_SHIFT`
    /// whenever this ending was emitted as `'\n'` to `cosmic-text`.
    const fn meta_override_code(self) -> usize {
        match self {
            Self::None | Self::Lf => 0,
            Self::CrLf => 1,
            Self::LfCr => 2,
            Self::Cr => 3,
            Self::Fs => 4,
            Self::Gs => 5,
            Self::Rs => 6,
            Self::Nel => 7,
            Self::Ps => 8,
        }
    }

    const fn from_meta_override_code(code: usize) -> Option<&'static str> {
        match code {
            1 => Some("\r\n"),
            2 => Some("\n\r"),
            3 => Some("\r"),
            4 => Some("\u{001C}"),
            5 => Some("\u{001D}"),
            6 => Some("\u{001E}"),
            7 => Some("\u{0085}"),
            8 => Some("\u{2029}"),
            _ => None,
        }
    }
}

/// Returns `true` for Unicode `BidiClass::B` paragraph separators that
/// `cosmic_text::LineIter` does not split on.
#[inline]
const fn is_non_crlf_bidi_paragraph_sep(c: char) -> bool {
    matches!(
        c,
        '\u{001C}' | '\u{001D}' | '\u{001E}' | '\u{0085}' | '\u{2029}'
    )
}

#[inline]
fn has_non_crlf_bidi_paragraph_sep(text: &str) -> bool {
    if text.is_ascii() {
        text.bytes().any(|b| matches!(b, 0x1C..=0x1E))
    } else {
        text.chars().any(is_non_crlf_bidi_paragraph_sep)
    }
}

/// Splits `text` on `\r\n`, `\n\r`, `\n`, `\r`, and every non-CRLF Unicode
/// `BidiClass::B` paragraph separator (`U+001C..=U+001E`, `U+0085`, `U+2029`).
struct ParagraphLineIter<'a> {
    string: &'a str,
    start: usize,
}

impl<'a> ParagraphLineIter<'a> {
    const fn new(string: &'a str) -> Self {
        Self { string, start: 0 }
    }
}

impl Iterator for ParagraphLineIter<'_> {
    type Item = (Range<usize>, ParagraphEnding);

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.start;
        let rest = &self.string[start..];
        let sep_rel = rest.find(|c: char| {
            matches!(
                c,
                '\r' | '\n' | '\u{001C}' | '\u{001D}' | '\u{001E}' | '\u{0085}' | '\u{2029}'
            )
        });
        match sep_rel {
            Some(i) => {
                let end = start + i;
                let after = &self.string[end..];
                let ending = if after.starts_with("\r\n") {
                    ParagraphEnding::CrLf
                } else if after.starts_with("\n\r") {
                    ParagraphEnding::LfCr
                } else if after.starts_with('\n') {
                    ParagraphEnding::Lf
                } else if after.starts_with('\r') {
                    ParagraphEnding::Cr
                } else if after.starts_with('\u{001C}') {
                    ParagraphEnding::Fs
                } else if after.starts_with('\u{001D}') {
                    ParagraphEnding::Gs
                } else if after.starts_with('\u{001E}') {
                    ParagraphEnding::Rs
                } else if after.starts_with('\u{0085}') {
                    ParagraphEnding::Nel
                } else {
                    ParagraphEnding::Ps
                };
                self.start = end + ending.raw_len();
                Some((start..end, ending))
            }
            None => {
                if self.start < self.string.len() {
                    self.start = self.string.len();
                    Some((start..self.string.len(), ParagraphEnding::None))
                } else {
                    None
                }
            }
        }
    }
}

#[inline]
const fn encode_line_metadata(prefix_tag: usize, ending_override_code: usize) -> Option<usize> {
    let combined =
        (prefix_tag & LINE_META_PREFIX_MASK) | (ending_override_code << LINE_META_ENDING_SHIFT);
    if combined == 0 { None } else { Some(combined) }
}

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
    match line.metadata().map(|m| m & LINE_META_PREFIX_MASK) {
        Some(LINE_META_PREFIX_LTR | LINE_META_PREFIX_RTL) => DIRECTION_MARK_LEN,
        _ => 0,
    }
}

/// Explicit direction forced on `line` via an injected prefix, if any.
#[inline]
pub(crate) fn line_forced_direction(line: &BufferLine) -> Option<ResolvedDirection> {
    match line.metadata().map(|m| m & LINE_META_PREFIX_MASK) {
        Some(LINE_META_PREFIX_LTR) => Some(ResolvedDirection::Ltr),
        Some(LINE_META_PREFIX_RTL) => Some(ResolvedDirection::Rtl),
        _ => None,
    }
}

/// Original raw line ending string for `line`, recovering any non-CRLF Unicode
/// `BidiClass::B` separator or `\r`-bearing ending that was normalized to `'\n'`
/// before shaping.
#[inline]
pub(crate) fn line_raw_ending_str(line: &BufferLine) -> &'static str {
    if let Some(meta) = line.metadata()
        && let Some(raw) = ParagraphEnding::from_meta_override_code(meta >> LINE_META_ENDING_SHIFT)
    {
        return raw;
    }
    line.ending().as_str()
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
/// raw paragraph separator (`\n`, `\r\n`, `\r`, `\n\r`, `\u{001C..=001E}`,
/// `\u{0085}`, `\u{2029}`, or none).
pub(crate) fn raw_line_byte_offsets(buffer: &Buffer) -> (Vec<usize>, usize) {
    let mut offsets = Vec::with_capacity(buffer.lines.len());
    let mut cumulative = 0usize;
    for line in &buffer.lines {
        offsets.push(cumulative);
        let raw_len = line.text().len().saturating_sub(line_prefix_bytes(line));
        cumulative += raw_len + line_raw_ending_str(line).len();
    }
    (offsets, cumulative)
}

/// Per-line raw-to-shaped byte mapping for remapping raw `StyledSpan` ranges
/// across injected directional marks and normalized paragraph separators.
#[derive(Debug, Clone, Copy)]
struct LineOffsetEntry {
    /// Start byte of this line in the raw input text.
    raw_start: usize,
    /// End byte of this line's content (excluding its paragraph separator) in raw text.
    raw_content_end: usize,
    /// Start byte of this line in the shaped text, strictly before its optional prefix.
    shaped_before_prefix: usize,
    /// Start byte of this line's content in the shaped text, after its optional prefix.
    shaped_content_start: usize,
}

/// Input text prepared for shaping with optional per-line directional marks and
/// normalized non-CRLF `BidiClass::B` paragraph separators.
pub(crate) struct PreparedDirectionalText<'a> {
    /// Text to hand to `cosmic-text` (`Cow::Borrowed` on the zero-allocation fast path).
    pub(crate) text: Cow<'a, str>,
    /// Per-`BufferLine` metadata tags (`None` when neither prefixed nor ending-overridden).
    /// Empty when no line in the buffer needed metadata.
    line_tags: Vec<Option<usize>>,
    /// Per-line raw-to-shaped byte offset entries (populated iff text was rewritten).
    entries: Vec<LineOffsetEntry>,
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

    /// Writes Lumina's per-line directional prefix and raw-ending metadata onto `buffer.lines`.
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
    /// Zero-allocation passthrough when the input text was not rewritten.
    pub(crate) fn remap_spans<'s>(&self, spans: &'s [StyledSpan]) -> Cow<'s, [StyledSpan]> {
        if self.entries.is_empty() || spans.is_empty() {
            return Cow::Borrowed(spans);
        }
        let remapped = spans
            .iter()
            .map(|span| {
                let start = self.remap_start(span.range.start);
                let end = if span.range.is_empty() {
                    start
                } else {
                    self.remap_end(span.range.end).max(start)
                };
                StyledSpan {
                    range: start..end,
                    style: span.style.clone(),
                }
            })
            .collect();
        Cow::Owned(remapped)
    }

    fn remap_start(&self, raw_offset: usize) -> usize {
        let idx = self
            .entries
            .partition_point(|entry| entry.raw_start <= raw_offset)
            .saturating_sub(1);
        let Some(entry) = self.entries.get(idx) else {
            return raw_offset;
        };
        let within_line = raw_offset
            .saturating_sub(entry.raw_start)
            .min(entry.raw_content_end.saturating_sub(entry.raw_start));
        entry.shaped_content_start + within_line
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
            return entry.shaped_before_prefix;
        }
        let prev_idx = idx.saturating_sub(1);
        let Some(entry) = self.entries.get(prev_idx) else {
            return raw_offset;
        };
        let within_line = raw_offset
            .saturating_sub(entry.raw_start)
            .min(entry.raw_content_end.saturating_sub(entry.raw_start));
        entry.shaped_content_start + within_line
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
    let mut last_ending = ParagraphEnding::None;
    for (range, ending) in ParagraphLineIter::new(text) {
        had_any = true;
        last_ending = ending;
        if line_needs_prefix(&text[range], target) {
            return Some(target);
        }
    }
    if (!had_any || last_ending != ParagraphEnding::None) && line_needs_prefix("", target) {
        return Some(target);
    }
    None
}

/// Prepares `text` for shaping under an optional explicit paragraph `direction`,
/// normalizing any non-CRLF Unicode `BidiClass::B` paragraph separators so
/// `cosmic-text 0.19` never receives multiple bidi paragraphs inside one
/// `BufferLine`.
///
/// Matches `cosmic-text`'s `LineIter` + trailing-empty-line splitting 1-to-1 so
/// `apply_line_metadata` tags the exact `BufferLine`s that received a mark or
/// normalized separator.
pub(crate) fn prepare_directional_text<'a>(
    text: &'a str,
    direction: Option<ResolvedDirection>,
) -> PreparedDirectionalText<'a> {
    let has_non_crlf_sep = has_non_crlf_bidi_paragraph_sep(text);
    if !has_non_crlf_sep
        && (direction.is_none() || (direction == Some(ResolvedDirection::Ltr) && text.is_ascii()))
    {
        return PreparedDirectionalText::borrowed(text);
    }

    // Collect logical paragraphs matching `cosmic_text::Buffer::set_text_impl`
    // plus non-CRLF `BidiClass::B` separators.
    let mut raw_lines: Vec<(Range<usize>, ParagraphEnding)> =
        ParagraphLineIter::new(text).collect();
    let needs_trailing_empty = raw_lines
        .last()
        .is_none_or(|(_, ending)| *ending != ParagraphEnding::None);
    if needs_trailing_empty {
        raw_lines.push((text.len()..text.len(), ParagraphEnding::None));
    }

    let any_needs_prefix = direction.is_some_and(|target| {
        raw_lines
            .iter()
            .any(|(range, _)| line_needs_prefix(&text[range.clone()], target))
    });
    if !has_non_crlf_sep && !any_needs_prefix {
        return PreparedDirectionalText::borrowed(text);
    }

    let mut out = String::with_capacity(text.len() + raw_lines.len() * DIRECTION_MARK_LEN);
    let mut line_tags = Vec::with_capacity(raw_lines.len());
    let mut entries = Vec::with_capacity(raw_lines.len());

    for (range, ending) in raw_lines {
        let line_slice = &text[range.clone()];
        let shaped_before_prefix = out.len();
        let prefix_tag = if let Some(target) = direction
            && line_needs_prefix(line_slice, target)
        {
            match target {
                ResolvedDirection::Ltr => {
                    out.push(LRM);
                    LINE_META_PREFIX_LTR
                }
                ResolvedDirection::Rtl => {
                    out.push(RLM);
                    LINE_META_PREFIX_RTL
                }
            }
        } else {
            0
        };
        let shaped_content_start = out.len();
        entries.push(LineOffsetEntry {
            raw_start: range.start,
            raw_content_end: range.end,
            shaped_before_prefix,
            shaped_content_start,
        });
        out.push_str(line_slice);

        // When normalizing non-CRLF `BidiClass::B` separators, emit every
        // non-empty ending as `'\n'` so a normalized separator adjacent to
        // `'\r'` cannot accidentally merge into `"\r\n"` or `"\n\r"` inside
        // `cosmic_text::LineIter`.
        let ending_override = if has_non_crlf_sep {
            if ending != ParagraphEnding::None {
                out.push('\n');
            }
            ending.meta_override_code()
        } else {
            out.push_str(ending.raw_str());
            0
        };
        line_tags.push(encode_line_metadata(prefix_tag, ending_override));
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

    #[test]
    fn non_crlf_bidi_paragraph_sep_matches_unicode_bidi_table_exhaustively() {
        for c in '\u{0}'..=char::MAX {
            let is_bidi_b = unicode_bidi::bidi_class(c) == unicode_bidi::BidiClass::B;
            let handled = matches!(c, '\n' | '\r') || is_non_crlf_bidi_paragraph_sep(c);
            assert_eq!(
                is_bidi_b, handled,
                "BidiClass::B mismatch for scalar U+{:04X}",
                c as u32
            );
        }
    }

    #[test]
    fn paragraph_separators_adjacent_to_cr_do_not_merge_and_preserve_raw_endings() {
        let raw = "a\u{2029}\rb\r\u{2029}c\r\nd\n\re\u{0085}f";
        let prepared = prepare_directional_text(raw, None);
        assert_eq!(prepared.text.as_ref(), "a\n\nb\n\nc\nd\ne\nf");
        assert_eq!(prepared.line_tags.len(), 8);

        let mut buffer = Buffer::new_empty(cosmic_text::Metrics::new(16.0, 20.0));
        buffer.set_text(
            prepared.text.as_ref(),
            &cosmic_text::Attrs::new(),
            cosmic_text::Shaping::Advanced,
            None,
        );
        prepared.apply_line_metadata(&mut buffer);
        assert_eq!(buffer.lines.len(), 8);

        let mut reconstructed = String::new();
        for line in &buffer.lines {
            reconstructed.push_str(line.text());
            reconstructed.push_str(line_raw_ending_str(line));
        }
        assert_eq!(reconstructed, raw);

        let (offsets, total) = raw_line_byte_offsets(&buffer);
        assert_eq!(total, raw.len());
        assert_eq!(offsets[0], 0);
        assert_eq!(offsets[1], "a\u{2029}".len());
        assert_eq!(offsets[2], "a\u{2029}\r".len());
        assert_eq!(offsets[3], "a\u{2029}\rb\r".len());
        assert_eq!(offsets[4], "a\u{2029}\rb\r\u{2029}".len());
        assert_eq!(offsets[5], "a\u{2029}\rb\r\u{2029}c\r\n".len());
        assert_eq!(offsets[6], "a\u{2029}\rb\r\u{2029}c\r\nd\n\r".len());
        assert_eq!(
            offsets[7],
            "a\u{2029}\rb\r\u{2029}c\r\nd\n\re\u{0085}".len()
        );
    }

    #[test]
    fn span_remapping_across_multibyte_paragraph_separators_and_prefixes() {
        let raw = "Hello\u{2029}مرحبا\u{0085}42";
        let prepared = prepare_directional_text(raw, Some(ResolvedDirection::Rtl));
        assert_eq!(prepared.text.as_ref(), "\u{200F}Hello\nمرحبا\n\u{200F}42");

        let line1_start = "Hello\u{2029}".len();
        let line1_end = line1_start + "مرحبا".len();
        let line2_start = line1_end + "\u{0085}".len();

        let spans = vec![
            StyledSpan::new(0..5, crate::api::SpanStyle::new()),
            StyledSpan::new(line1_start..line1_end, crate::api::SpanStyle::new()),
            StyledSpan::new(line2_start..raw.len(), crate::api::SpanStyle::new()),
            // Spanning through the separator right up to line 1's start.
            StyledSpan::new(0..line1_start, crate::api::SpanStyle::new()),
            // Empty span at EOF must not invert.
            StyledSpan::new(raw.len()..raw.len(), crate::api::SpanStyle::new()),
        ];
        let remapped = prepared.remap_spans(&spans);
        assert_eq!(&prepared.text[remapped[0].range.clone()], "Hello");
        assert_eq!(&prepared.text[remapped[1].range.clone()], "مرحبا");
        assert_eq!(&prepared.text[remapped[2].range.clone()], "42");
        assert_eq!(&prepared.text[remapped[3].range.clone()], "Hello\n");
        assert!(remapped[4].range.is_empty());
    }

    #[test]
    fn effective_shaping_direction_sees_non_crlf_paragraph_breaks() {
        assert_eq!(
            effective_shaping_direction("مرحبا\u{2029}hello", Some(ResolvedDirection::Rtl)),
            Some(ResolvedDirection::Rtl)
        );
        assert_eq!(
            effective_shaping_direction("hello\u{2029}مرحبا", Some(ResolvedDirection::Ltr)),
            Some(ResolvedDirection::Ltr)
        );
        assert_eq!(
            effective_shaping_direction("hello\u{001E}world", Some(ResolvedDirection::Ltr)),
            None
        );
    }
}
