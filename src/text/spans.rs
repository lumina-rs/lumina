//! Normalization and palette lookup for styled text spans.
//!
//! Arbitrary caller-supplied [`StyledSpan`] lists — potentially unsorted,
//! overlapping, out-of-bounds, or pointing inside multi-byte UTF-8 characters —
//! are normalized into a sorted, disjoint sequence of non-empty segments and a
//! deduplicated style palette. Each segment carries a `style_index` passed to
//! `cosmic_text::Attrs::metadata` (`0` = inherit base text style, `k >= 1` =
//! `palette[k - 1]`), letting glyph preparation look up exact linear `Color`
//! values without losing precision through 8-bit sRGB `cosmic_text::Color`.

use std::ops::Range;

use crate::api::Color;
use crate::api::text_content::{SpanStyle, StyledSpan};

/// A contiguous, non-empty UTF-8 byte slice of the text with one resolved
/// palette slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SpanSegment {
    /// Valid UTF-8 byte range into the text string (`start < end`).
    pub range: Range<usize>,
    /// Metadata index passed to `cosmic_text::Attrs::metadata`:
    /// `0` inherits the base text style; `k >= 1` indexes `palette[k - 1]`.
    pub style_index: usize,
}

/// Normalized, disjoint styled spans plus their deduplicated style palette.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct ResolvedSpans {
    /// Disjoint segments covering `0..text.len()` in ascending order.
    /// Empty when no span overrides any byte of the text.
    pub segments: Vec<SpanSegment>,
    /// Distinct non-default styles referenced by `style_index >= 1`.
    pub palette: Vec<SpanStyle>,
}

impl ResolvedSpans {
    /// Returns true if no span overrides any part of the text.
    #[inline]
    pub(crate) fn is_empty(&self) -> bool {
        self.palette.is_empty()
    }

    /// Returns the resolved [`SpanStyle`] for `metadata` (`0` -> `None`).
    #[inline]
    pub(crate) fn style_for(&self, metadata: usize) -> Option<&SpanStyle> {
        metadata
            .checked_sub(1)
            .and_then(|idx| self.palette.get(idx))
    }

    /// Resolves linear text fill color `[r, g, b, a]` for `metadata`,
    /// falling back to `base`.
    #[inline]
    pub(crate) fn color_for(&self, metadata: usize, base: [f32; 4]) -> [f32; 4] {
        self.style_for(metadata)
            .and_then(|s| s.color)
            .map_or(base, Into::into)
    }

    /// Resolves background highlight color for `metadata`, if any.
    #[inline]
    pub(crate) fn background_for(&self, metadata: usize) -> Option<Color> {
        self.style_for(metadata).and_then(|s| s.background)
    }

    /// Resolves linear underline color `[r, g, b, a]` for `metadata`,
    /// falling back to the span's text color and then `base`.
    #[inline]
    pub(crate) fn underline_color_for(&self, metadata: usize, base: [f32; 4]) -> [f32; 4] {
        if let Some(style) = self.style_for(metadata) {
            if let Some(c) = style.underline_color {
                return c.into();
            }
            if let Some(c) = style.color {
                return c.into();
            }
        }
        base
    }

    /// Resolves linear strikethrough color `[r, g, b, a]` for `metadata`,
    /// falling back to the span's text color and then `base`.
    #[inline]
    pub(crate) fn strikethrough_color_for(&self, metadata: usize, base: [f32; 4]) -> [f32; 4] {
        if let Some(style) = self.style_for(metadata) {
            if let Some(c) = style.strikethrough_color {
                return c.into();
            }
            if let Some(c) = style.color {
                return c.into();
            }
        }
        base
    }
}

/// Normalizes `spans` against `text` into disjoint, sorted, UTF-8-valid
/// segments covering `0..text.len()` and a deduplicated style palette.
///
/// Never panics on out-of-bounds, reversed, empty, or mid-codepoint ranges.
/// Overlapping spans merge in input order: later spans override earlier ones
/// field by field.
pub(crate) fn resolve_spans(text: &str, spans: &[StyledSpan]) -> ResolvedSpans {
    if text.is_empty() || spans.is_empty() {
        return ResolvedSpans::default();
    }

    let len = text.len();
    let mut active: Vec<(Range<usize>, &SpanStyle)> = Vec::with_capacity(spans.len());
    for span in spans {
        if !span.style.has_overrides() || span.range.start >= span.range.end {
            continue;
        }
        let raw_start = span.range.start.min(len);
        let raw_end = span.range.end.min(len);
        if raw_start >= raw_end {
            continue;
        }
        let start = text.floor_char_boundary(raw_start);
        let end = text.ceil_char_boundary(raw_end);
        if start < end {
            active.push((start..end, &span.style));
        }
    }

    if active.is_empty() {
        return ResolvedSpans::default();
    }

    let mut boundaries: Vec<usize> = Vec::with_capacity(active.len() * 2 + 2);
    boundaries.push(0);
    boundaries.push(len);
    for (range, _) in &active {
        boundaries.push(range.start);
        boundaries.push(range.end);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut palette: Vec<SpanStyle> = Vec::new();
    let mut segments: Vec<SpanSegment> = Vec::with_capacity(boundaries.len().saturating_sub(1));

    for window in boundaries.windows(2) {
        let seg_start = window[0];
        let seg_end = window[1];
        if seg_start >= seg_end {
            continue;
        }

        let mut merged = SpanStyle::default();
        let mut any = false;
        for (range, style) in &active {
            if range.start <= seg_start && range.end >= seg_end {
                merged.merge_from(style);
                any = true;
            }
        }

        let style_index = if any && merged.has_overrides() {
            if let Some(pos) = palette.iter().position(|existing| existing == &merged) {
                pos + 1
            } else {
                palette.push(merged);
                palette.len()
            }
        } else {
            0
        };

        if let Some(last) = segments.last_mut()
            && last.style_index == style_index
            && last.range.end == seg_start
        {
            last.range.end = seg_end;
        } else {
            segments.push(SpanSegment {
                range: seg_start..seg_end,
                style_index,
            });
        }
    }

    if palette.is_empty() {
        return ResolvedSpans::default();
    }

    ResolvedSpans { segments, palette }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{FontStyle, FontWeight};

    #[test]
    fn empty_text_or_empty_spans_returns_empty() {
        assert!(resolve_spans("", &[StyledSpan::bold(0..5)]).is_empty());
        assert!(resolve_spans("hello", &[]).is_empty());
        assert!(resolve_spans("hello", &[StyledSpan::new(0..5, SpanStyle::new())]).is_empty());
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)]
    fn clamps_and_ignores_invalid_or_reversed_ranges_without_panicking() {
        let text = "hello";
        let resolved = resolve_spans(
            text,
            &[
                StyledSpan::bold(4..2),   // reversed
                StyledSpan::bold(3..3),   // empty
                StyledSpan::bold(10..20), // entirely past end
                StyledSpan::bold(2..100), // clamped to 2..5
            ],
        );
        assert_eq!(resolved.palette.len(), 1);
        assert_eq!(
            resolved.segments,
            vec![
                SpanSegment {
                    range: 0..2,
                    style_index: 0,
                },
                SpanSegment {
                    range: 2..5,
                    style_index: 1,
                },
            ]
        );
    }

    #[test]
    fn snaps_non_utf8_boundaries_outward_safely() {
        // "aé" = [0x61, 0xC3, 0xA9] (len 3); 'é' is bytes 1..3
        let text = "a\u{00E9}b";
        let resolved = resolve_spans(text, &[StyledSpan::bold(2..2 + 1)]);
        assert_eq!(resolved.segments.len(), 3);
        assert_eq!(resolved.segments[0].range, 0..1);
        assert_eq!(resolved.segments[0].style_index, 0);
        assert_eq!(resolved.segments[1].range, 1..3);
        assert_eq!(resolved.segments[1].style_index, 1);
        assert_eq!(resolved.segments[2].range, 3..4);
        assert_eq!(resolved.segments[2].style_index, 0);
    }

    #[test]
    fn overlapping_spans_merge_field_by_field_with_later_winning() {
        let text = "fn main()";
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let resolved = resolve_spans(
            text,
            &[
                StyledSpan::new(0..7, SpanStyle::new().bold().color(red)),
                StyledSpan::new(3..9, SpanStyle::new().italic().color(blue).underline()),
            ],
        );
        // 0..3: bold + red
        // 3..7: bold + italic + blue + underline
        // 7..9: italic + blue + underline
        assert_eq!(resolved.segments.len(), 3);
        assert_eq!(resolved.segments[0].range, 0..3);
        assert_eq!(resolved.segments[1].range, 3..7);
        assert_eq!(resolved.segments[2].range, 7..9);

        let s0 = resolved
            .style_for(resolved.segments[0].style_index)
            .unwrap();
        assert_eq!(s0.weight, Some(FontWeight::Bold));
        assert_eq!(s0.style, None);
        assert_eq!(s0.color, Some(red));
        assert!(!s0.underline);

        let s1 = resolved
            .style_for(resolved.segments[1].style_index)
            .unwrap();
        assert_eq!(s1.weight, Some(FontWeight::Bold));
        assert_eq!(s1.style, Some(FontStyle::Italic));
        assert_eq!(s1.color, Some(blue));
        assert!(s1.underline);

        let s2 = resolved
            .style_for(resolved.segments[2].style_index)
            .unwrap();
        assert_eq!(s2.weight, None);
        assert_eq!(s2.style, Some(FontStyle::Italic));
        assert_eq!(s2.color, Some(blue));
        assert!(s2.underline);
    }

    #[test]
    fn identical_styles_share_palette_entry_and_adjacent_segments_coalesce() {
        let text = "abcdef";
        let resolved = resolve_spans(
            text,
            &[
                StyledSpan::bold(0..2),
                StyledSpan::bold(2..4),
                StyledSpan::bold(5..6),
            ],
        );
        assert_eq!(resolved.palette.len(), 1);
        assert_eq!(
            resolved.segments,
            vec![
                SpanSegment {
                    range: 0..4,
                    style_index: 1,
                },
                SpanSegment {
                    range: 4..5,
                    style_index: 0,
                },
                SpanSegment {
                    range: 5..6,
                    style_index: 1,
                },
            ]
        );
    }

    #[test]
    fn color_and_decoration_color_fallbacks() {
        let base = [0.1, 0.2, 0.3, 1.0];
        let red = Color::rgb(255, 0, 0);
        let green = Color::rgb(0, 255, 0);
        let yellow = Color::rgb(255, 255, 0);
        let resolved = resolve_spans(
            "ab",
            &[
                StyledSpan::new(0..1, SpanStyle::new().color(red).underline()),
                StyledSpan::new(
                    1..2,
                    SpanStyle::new()
                        .color(red)
                        .underline_color(green)
                        .strikethrough_color(yellow),
                ),
            ],
        );
        assert_eq!(resolved.color_for(0, base), base);
        assert_eq!(resolved.color_for(1, base), <[f32; 4]>::from(red));
        assert_eq!(resolved.underline_color_for(1, base), <[f32; 4]>::from(red));
        assert_eq!(
            resolved.underline_color_for(2, base),
            <[f32; 4]>::from(green)
        );
        assert_eq!(
            resolved.strikethrough_color_for(2, base),
            <[f32; 4]>::from(yellow)
        );
    }
}
