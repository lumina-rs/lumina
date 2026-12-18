//! CSS Grid track sizing and placement vocabulary.
//!
//! These types describe grid layout on [`Style`](super::Style): track lists
//! for `grid_template_columns`/`grid_template_rows`, implicit track sizing
//! for `grid_auto_rows`/`grid_auto_columns`, auto-placement flow, and
//! per-child line/span placement.
//!
//! The vocabulary extends [`Dimension`](super::Dimension)'s `Auto`/`Px`/
//! `Percent` naming with the grid-specific sizes: `Fr`, `MinContent`,
//! `MaxContent`, `FitContent`, `MinMax`, and `Repeat`.

/// One column or row track in a grid template.
///
/// # Example
///
/// ```ignore
/// // A fixed sidebar, a fluid main column, and a double-width fluid column:
/// Style::new().grid_columns([GridTrack::Px(240.0), GridTrack::Fr(1.0), GridTrack::Fr(2.0)])
///
/// // The responsive card grid — as many ≥280px equal columns as fit:
/// Style::new().grid_columns([GridTrack::repeat(
///     RepeatCount::AutoFill,
///     vec![GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0))],
/// )])
/// ```
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum GridTrack {
    /// Sized by content (CSS `auto`).
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of the container's content box (100.0 = 100%).
    Percent(f32),
    /// Fraction of the remaining space (CSS `fr`). `Fr(1.0)` ≡ `1fr`.
    Fr(f32),
    /// CSS `min-content` — the smallest size that fits the content.
    MinContent,
    /// CSS `max-content` — the size the content takes with no wrapping.
    MaxContent,
    /// CSS `fit-content(<px>)` — grows with content up to the given pixel limit.
    FitContent(f32),
    /// CSS `minmax(min, max)` — sized within the given bounds.
    ///
    /// A [`TrackBound::Fr`] minimum is not valid CSS; the layout engine
    /// resolves it to `Auto` (debug builds assert first).
    MinMax {
        /// Lower bound of the track size.
        min: TrackBound,
        /// Upper bound of the track size.
        max: TrackBound,
    },
    /// CSS `repeat(count, tracks)` — repeats the track list.
    ///
    /// With [`RepeatCount::AutoFill`] or [`RepeatCount::AutoFit`], the
    /// repetition count is computed from the container's laid-out size at
    /// layout time — this is what makes column counts respond to the
    /// container rather than the viewport. Nesting a `Repeat` inside a
    /// `Repeat` is not valid CSS; the inner repetition is dropped during
    /// conversion (debug builds assert first).
    Repeat {
        /// How many times the track list repeats.
        count: RepeatCount,
        /// The tracks to repeat.
        tracks: Vec<GridTrack>,
    },
}

impl GridTrack {
    /// CSS `minmax(min, max)`.
    #[inline]
    pub const fn minmax(min: TrackBound, max: TrackBound) -> Self {
        Self::MinMax { min, max }
    }

    /// CSS `repeat(count, tracks)`.
    ///
    /// `count` accepts a plain `u16` (exact repetition) or a [`RepeatCount`]:
    ///
    /// ```ignore
    /// GridTrack::repeat(3, vec![GridTrack::Fr(1.0)])                 // repeat(3, 1fr)
    /// GridTrack::repeat(RepeatCount::AutoFill, vec![/* ... */])      // repeat(auto-fill, ...)
    /// ```
    #[inline]
    pub fn repeat(count: impl Into<RepeatCount>, tracks: impl Into<Vec<GridTrack>>) -> Self {
        Self::Repeat {
            count: count.into(),
            tracks: tracks.into(),
        }
    }

    /// Feeds this track's layout-relevant data into the given hasher.
    ///
    /// Mirrors [`Dimension::layout_hash`](super::Dimension::layout_hash):
    /// discriminant tag plus `f32::to_bits` payloads, recursing through
    /// `MinMax` and `Repeat`.
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match self {
            GridTrack::Auto => 0u8.hash(hasher),
            GridTrack::Px(px) => {
                1u8.hash(hasher);
                px.to_bits().hash(hasher);
            }
            GridTrack::Percent(p) => {
                2u8.hash(hasher);
                p.to_bits().hash(hasher);
            }
            GridTrack::Fr(f) => {
                3u8.hash(hasher);
                f.to_bits().hash(hasher);
            }
            GridTrack::MinContent => 4u8.hash(hasher),
            GridTrack::MaxContent => 5u8.hash(hasher),
            GridTrack::FitContent(px) => {
                6u8.hash(hasher);
                px.to_bits().hash(hasher);
            }
            GridTrack::MinMax { min, max } => {
                7u8.hash(hasher);
                min.layout_hash(hasher);
                max.layout_hash(hasher);
            }
            GridTrack::Repeat { count, tracks } => {
                8u8.hash(hasher);
                count.layout_hash(hasher);
                tracks.len().hash(hasher);
                for track in tracks {
                    track.layout_hash(hasher);
                }
            }
        }
    }
}

impl From<f32> for GridTrack {
    /// Converts a float to a pixel track, matching `Dimension: From<f32>`.
    fn from(px: f32) -> Self {
        Self::Px(px)
    }
}

/// Formats a track length minimally: whole values print without a decimal
/// point (`280px`, not `280.0px`), fractional values keep their digits.
fn fmt_len(f: &mut std::fmt::Formatter<'_>, value: f32, unit: &str) -> std::fmt::Result {
    if value.fract() == 0.0 {
        write!(f, "{}{unit}", value as i64)
    } else {
        write!(f, "{value}{unit}")
    }
}

impl std::fmt::Display for GridTrack {
    /// Formats as CSS grid-template syntax: `280px`, `1fr`, `auto`,
    /// `minmax(280px, 1fr)`, `repeat(auto-fill, minmax(280px, 1fr))`.
    /// Track lists join with single spaces.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GridTrack::Auto => f.write_str("auto"),
            GridTrack::Px(px) => fmt_len(f, *px, "px"),
            GridTrack::Percent(p) => fmt_len(f, *p, "%"),
            GridTrack::Fr(fr) => fmt_len(f, *fr, "fr"),
            GridTrack::MinContent => f.write_str("min-content"),
            GridTrack::MaxContent => f.write_str("max-content"),
            GridTrack::FitContent(px) => {
                f.write_str("fit-content(")?;
                fmt_len(f, *px, "px")?;
                f.write_str(")")
            }
            GridTrack::MinMax { min, max } => write!(f, "minmax({min}, {max})"),
            GridTrack::Repeat { count, tracks } => {
                write!(f, "repeat({count},")?;
                for track in tracks {
                    write!(f, " {track}")?;
                }
                f.write_str(")")
            }
        }
    }
}

impl std::fmt::Display for TrackBound {
    /// Formats as CSS grid syntax: `280px`, `1fr`, `auto`, `min-content`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TrackBound::Auto => f.write_str("auto"),
            TrackBound::Px(px) => fmt_len(f, *px, "px"),
            TrackBound::Percent(p) => fmt_len(f, *p, "%"),
            TrackBound::Fr(fr) => fmt_len(f, *fr, "fr"),
            TrackBound::MinContent => f.write_str("min-content"),
            TrackBound::MaxContent => f.write_str("max-content"),
        }
    }
}

impl std::fmt::Display for RepeatCount {
    /// Formats as the CSS `repeat()` count argument: `3`, `auto-fill`, `auto-fit`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RepeatCount::Count(n) => write!(f, "{n}"),
            RepeatCount::AutoFill => f.write_str("auto-fill"),
            RepeatCount::AutoFit => f.write_str("auto-fit"),
        }
    }
}

/// A scalar bound inside [`GridTrack::MinMax`].
///
/// Covers every [`GridTrack`] variant except `FitContent`, `MinMax`, and
/// `Repeat`, which CSS does not allow inside `minmax()`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum TrackBound {
    /// Sized by content (CSS `auto`).
    Auto,
    /// Fixed size in pixels.
    Px(f32),
    /// Percentage of the container's content box (100.0 = 100%).
    Percent(f32),
    /// Fraction of the remaining space (CSS `fr`). Only valid as a
    /// `minmax` **maximum**; as a minimum it resolves to `Auto`.
    Fr(f32),
    /// CSS `min-content`.
    MinContent,
    /// CSS `max-content`.
    MaxContent,
}

impl TrackBound {
    /// Feeds this bound's layout-relevant data into the given hasher.
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match self {
            TrackBound::Auto => 0u8.hash(hasher),
            TrackBound::Px(px) => {
                1u8.hash(hasher);
                px.to_bits().hash(hasher);
            }
            TrackBound::Percent(p) => {
                2u8.hash(hasher);
                p.to_bits().hash(hasher);
            }
            TrackBound::Fr(f) => {
                3u8.hash(hasher);
                f.to_bits().hash(hasher);
            }
            TrackBound::MinContent => 4u8.hash(hasher),
            TrackBound::MaxContent => 5u8.hash(hasher),
        }
    }
}

impl From<f32> for TrackBound {
    /// Converts a float to a pixel bound, matching `Dimension: From<f32>`.
    fn from(px: f32) -> Self {
        Self::Px(px)
    }
}

/// The count argument of [`GridTrack::Repeat`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum RepeatCount {
    /// Repeat exactly N times.
    Count(u16),
    /// As many repetitions as fit the container. Tracks left without items
    /// keep their size (CSS `auto-fill`).
    AutoFill,
    /// As many repetitions as fit the container. Tracks left without items
    /// collapse to zero, letting the occupied tracks stretch (CSS `auto-fit`).
    AutoFit,
}

impl RepeatCount {
    /// Feeds this count's layout-relevant data into the given hasher.
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match self {
            RepeatCount::Count(n) => {
                0u8.hash(hasher);
                n.hash(hasher);
            }
            RepeatCount::AutoFill => 1u8.hash(hasher),
            RepeatCount::AutoFit => 2u8.hash(hasher),
        }
    }
}

impl From<u16> for RepeatCount {
    /// Converts a plain count to an exact repetition, matching taffy.
    fn from(count: u16) -> Self {
        Self::Count(count)
    }
}

/// Where a grid item is placed on one axis (column or row).
///
/// Set on the **child**'s style via
/// [`Style::grid_column`](super::Style::grid_column) /
/// [`Style::grid_row`](super::Style::grid_row); the parent's
/// [`display`](super::Style::display) decides whether it applies. Grid lines
/// are 1-based; negative indices count from the end (CSS convention).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum GridPlacement {
    /// Auto-placement (default) — the parent's
    /// [`GridAutoFlow`] decides where the item lands.
    #[default]
    Auto,
    /// Span N tracks from wherever auto-placement lands.
    Span(u16),
    /// Start at the given grid line.
    Line(i16),
    /// Start at the given grid line and span the given number of tracks.
    LineSpan(i16, u16),
    /// Explicit start and end grid lines.
    LineRange(i16, i16),
}

impl GridPlacement {
    /// Feeds this placement's layout-relevant data into the given hasher.
    pub fn layout_hash(&self, hasher: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        match self {
            GridPlacement::Auto => 0u8.hash(hasher),
            GridPlacement::Span(n) => {
                1u8.hash(hasher);
                n.hash(hasher);
            }
            GridPlacement::Line(line) => {
                2u8.hash(hasher);
                line.hash(hasher);
            }
            GridPlacement::LineSpan(line, span) => {
                3u8.hash(hasher);
                line.hash(hasher);
                span.hash(hasher);
            }
            GridPlacement::LineRange(start, end) => {
                4u8.hash(hasher);
                start.hash(hasher);
                end.hash(hasher);
            }
        }
    }
}

impl std::fmt::Display for GridPlacement {
    /// Formats as CSS grid-line placement syntax: `auto`, `span 2`, `3`,
    /// `2 / span 3`, `2 / 4`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GridPlacement::Auto => f.write_str("auto"),
            GridPlacement::Span(n) => write!(f, "span {n}"),
            GridPlacement::Line(line) => write!(f, "{line}"),
            GridPlacement::LineSpan(line, span) => write!(f, "{line} / span {span}"),
            GridPlacement::LineRange(start, end) => write!(f, "{start} / {end}"),
        }
    }
}

/// How auto-placed grid items flow into tracks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum GridAutoFlow {
    /// Fill each row in turn, adding rows as needed (default).
    #[default]
    Row,
    /// Fill each column in turn, adding columns as needed.
    Column,
}

impl std::fmt::Display for GridAutoFlow {
    /// Formats as CSS `grid-auto-flow` syntax: `row` or `column`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GridAutoFlow::Row => f.write_str("row"),
            GridAutoFlow::Column => f.write_str("column"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hash_of(track: &GridTrack) -> u64 {
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        track.layout_hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn grid_track_from_f32_is_px() {
        let track: GridTrack = 240.0.into();
        assert_eq!(track, GridTrack::Px(240.0));
    }

    #[test]
    fn track_bound_from_f32_is_px() {
        let bound: TrackBound = 280.0.into();
        assert_eq!(bound, TrackBound::Px(280.0));
    }

    #[test]
    fn repeat_count_from_u16_is_exact() {
        assert_eq!(RepeatCount::from(3u16), RepeatCount::Count(3));
    }

    #[test]
    fn repeat_constructor_accepts_u16_and_repeat_count() {
        let exact = GridTrack::repeat(3u16, vec![GridTrack::Fr(1.0)]);
        assert_eq!(
            exact,
            GridTrack::Repeat {
                count: RepeatCount::Count(3),
                tracks: vec![GridTrack::Fr(1.0)],
            }
        );

        let auto = GridTrack::repeat(RepeatCount::AutoFill, [GridTrack::Auto]);
        assert_eq!(
            auto,
            GridTrack::Repeat {
                count: RepeatCount::AutoFill,
                tracks: vec![GridTrack::Auto],
            }
        );
    }

    #[test]
    fn minmax_constructor_builds_variant() {
        assert_eq!(
            GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0)),
            GridTrack::MinMax {
                min: TrackBound::Px(280.0),
                max: TrackBound::Fr(1.0),
            }
        );
    }

    #[test]
    fn grid_placement_default_is_auto() {
        assert_eq!(GridPlacement::default(), GridPlacement::Auto);
    }

    #[test]
    fn grid_auto_flow_default_is_row() {
        assert_eq!(GridAutoFlow::default(), GridAutoFlow::Row);
    }

    #[test]
    fn layout_hash_equal_tracks_hash_equal() {
        let a = GridTrack::repeat(
            RepeatCount::AutoFill,
            vec![GridTrack::minmax(
                TrackBound::Px(280.0),
                TrackBound::Fr(1.0),
            )],
        );
        let b = GridTrack::repeat(
            RepeatCount::AutoFill,
            vec![GridTrack::minmax(
                TrackBound::Px(280.0),
                TrackBound::Fr(1.0),
            )],
        );
        assert_eq!(hash_of(&a), hash_of(&b));
    }

    #[test]
    fn layout_hash_distinguishes_payload_values() {
        assert_ne!(
            hash_of(&GridTrack::Px(100.0)),
            hash_of(&GridTrack::Px(200.0))
        );
        assert_ne!(hash_of(&GridTrack::Fr(1.0)), hash_of(&GridTrack::Fr(2.0)));
    }

    #[test]
    fn layout_hash_distinguishes_variants_with_same_payload() {
        // Px(1.0) vs Percent(1.0) vs Fr(1.0): same bits, different tags.
        let px = hash_of(&GridTrack::Px(1.0));
        let percent = hash_of(&GridTrack::Percent(1.0));
        let fr = hash_of(&GridTrack::Fr(1.0));
        assert_ne!(px, percent);
        assert_ne!(percent, fr);
        assert_ne!(px, fr);
    }

    #[test]
    fn layout_hash_recurses_into_repeat() {
        let fill = GridTrack::repeat(RepeatCount::AutoFill, vec![GridTrack::Px(280.0)]);
        let fit = GridTrack::repeat(RepeatCount::AutoFit, vec![GridTrack::Px(280.0)]);
        let wider = GridTrack::repeat(RepeatCount::AutoFill, vec![GridTrack::Px(320.0)]);
        assert_ne!(hash_of(&fill), hash_of(&fit));
        assert_ne!(hash_of(&fill), hash_of(&wider));
    }

    #[test]
    fn display_formats_scalar_tracks_as_css() {
        assert_eq!(GridTrack::Auto.to_string(), "auto");
        assert_eq!(GridTrack::Px(280.0).to_string(), "280px");
        assert_eq!(GridTrack::Px(12.5).to_string(), "12.5px");
        assert_eq!(GridTrack::Percent(50.0).to_string(), "50%");
        assert_eq!(GridTrack::Fr(1.0).to_string(), "1fr");
        assert_eq!(GridTrack::MinContent.to_string(), "min-content");
        assert_eq!(GridTrack::MaxContent.to_string(), "max-content");
        assert_eq!(
            GridTrack::FitContent(200.0).to_string(),
            "fit-content(200px)"
        );
    }

    #[test]
    fn display_formats_composite_tracks_as_css() {
        let card = GridTrack::minmax(TrackBound::Px(280.0), TrackBound::Fr(1.0));
        assert_eq!(card.to_string(), "minmax(280px, 1fr)");

        let grid = GridTrack::repeat(RepeatCount::AutoFill, vec![card]);
        assert_eq!(grid.to_string(), "repeat(auto-fill, minmax(280px, 1fr))");

        let exact = GridTrack::repeat(3u16, vec![GridTrack::Px(100.0), GridTrack::Fr(1.0)]);
        assert_eq!(exact.to_string(), "repeat(3, 100px 1fr)");
    }

    #[test]
    fn display_formats_placements_as_css() {
        assert_eq!(GridPlacement::Auto.to_string(), "auto");
        assert_eq!(GridPlacement::Span(2).to_string(), "span 2");
        assert_eq!(GridPlacement::Line(3).to_string(), "3");
        assert_eq!(GridPlacement::Line(-1).to_string(), "-1");
        assert_eq!(GridPlacement::LineSpan(2, 3).to_string(), "2 / span 3");
        assert_eq!(GridPlacement::LineRange(2, 4).to_string(), "2 / 4");
    }

    #[test]
    fn display_formats_auto_flow_as_css() {
        assert_eq!(GridAutoFlow::Row.to_string(), "row");
        assert_eq!(GridAutoFlow::Column.to_string(), "column");
    }

    #[test]
    fn placement_hash_distinguishes_span_counts() {
        use std::hash::Hasher;
        let hash = |p: &GridPlacement| {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            p.layout_hash(&mut hasher);
            hasher.finish()
        };
        assert_ne!(hash(&GridPlacement::Span(2)), hash(&GridPlacement::Span(3)));
        assert_ne!(hash(&GridPlacement::Line(2)), hash(&GridPlacement::Span(2)));
        assert_ne!(
            hash(&GridPlacement::LineSpan(1, 2)),
            hash(&GridPlacement::LineRange(1, 2))
        );
    }
}
