//! Style conversion utilities for Taffy layout.
//!
//! This module provides functions to convert Lumina's style types to Taffy's style types.

use taffy::prelude::*;

use crate::api::{
    AlignContent, AlignItems, BoxSizing, DeferredShape, Dimension, Edge, FlexDirection, FlexWrap,
    GridTrack, JustifyContent, Overflow, Position, ResolvedDirection, TrackBound,
};

/// Maximum logical pixel magnitude forwarded to Taffy layout nodes.
///
/// Covers multi-hundred-thousand-row virtualized scroll containers while staying
/// far below `f32::MAX` so flex/grid sums and percentage multiplications can
/// never overflow to `Inf`/`NaN` and trip Taffy's layout assertions.
const MAX_TAFFY_LENGTH_PX: f32 = 1.0e7;

/// Maximum percentage magnitude forwarded to Taffy layout nodes (100,000% = 1000×).
const MAX_TAFFY_PERCENT: f32 = 1.0e5;

/// Sanitizes a signed pixel length for Taffy (`margin`, `inset`), mapping
/// non-finite values to `0.0` and clamping extreme magnitudes.
#[inline]
fn sanitize_signed_px(px: f32) -> f32 {
    if px.is_finite() {
        px.clamp(-MAX_TAFFY_LENGTH_PX, MAX_TAFFY_LENGTH_PX)
    } else {
        0.0
    }
}

/// Sanitizes a non-negative pixel length for Taffy (`padding`, `border`, `gap`,
/// `flex_grow`, `flex_shrink`), mapping non-finite or negative values to `0.0`.
#[inline]
fn sanitize_non_negative_px(px: f32) -> f32 {
    if px.is_finite() {
        px.clamp(0.0, MAX_TAFFY_LENGTH_PX)
    } else {
        0.0
    }
}

/// Sanitizes a percentage value (`0..=100` scale) before dividing by `100.0`
/// for Taffy.
#[inline]
fn sanitize_percent_ratio(p: f32) -> Option<f32> {
    p.is_finite()
        .then(|| p.clamp(-MAX_TAFFY_PERCENT, MAX_TAFFY_PERCENT) / 100.0)
}

/// Converts a Lumina Style to a Taffy Style using its standalone direction.
///
/// For styles inside a [`ViewTree`](super::ViewTree), prefer
/// [`convert_style_to_taffy_with_direction`] so inherited directions and
/// [`Direction::Auto`](crate::api::Direction::Auto) are respected.
#[cfg_attr(not(test), allow(dead_code))]
pub fn convert_style_to_taffy(style: &crate::api::Style, parent_overflow: Overflow) -> Style {
    convert_style_to_taffy_with_direction(style, parent_overflow, style.standalone_direction())
}

/// Converts a Lumina Style to a Taffy Style with an explicit resolved inline
/// direction.
///
/// `parent_overflow` controls flex_shrink behavior: when the parent has
/// `Overflow::Scroll`, children default to `flex_shrink: 0` so they maintain
/// their natural size and overflow rather than squeezing to fit.
///
/// `Overflow::Hidden` is NOT included — it's used for visual clipping (text
/// truncation, containment) where children should still respect flex shrink.
/// Only `Overflow::Scroll` semantically means "content overflows, scroll to see it."
pub fn convert_style_to_taffy_with_direction(
    style: &crate::api::Style,
    parent_overflow: Overflow,
    resolved_direction: ResolvedDirection,
) -> Style {
    // In a scroll container, children should not shrink — the whole point is
    // that content overflows. Override the default flex_shrink=1.0 to 0.0.
    let flex_shrink = if parent_overflow == Overflow::Scroll && style.flex_shrink == 1.0 {
        0.0
    } else {
        style.flex_shrink
    };

    Style {
        display: convert_display(style.display),
        direction: convert_direction(resolved_direction),
        box_sizing: convert_box_sizing(style.box_sizing),
        position: convert_position(style.position),
        inset: {
            let [top, right, bottom, left] = style.insets_for(resolved_direction);
            taffy::Rect {
                top: convert_inset(top),
                right: convert_inset(right),
                bottom: convert_inset(bottom),
                left: convert_inset(left),
            }
        },
        size: Size {
            width: convert_dimension(style.width),
            height: convert_dimension(style.height),
        },
        min_size: Size {
            width: convert_length_auto(style.min_width),
            height: convert_length_auto(style.min_height),
        },
        max_size: Size {
            width: convert_length_auto(style.max_width),
            height: convert_length_auto(style.max_height),
        },
        flex_direction: convert_flex_direction(style.flex_direction),
        flex_wrap: convert_flex_wrap(style.flex_wrap),
        justify_content: convert_justify_content(style.justify_content),
        align_items: convert_align_items(style.align_items),
        align_content: convert_align_content(style.align_content),
        align_self: style.align_self.map(convert_align_items),
        flex_grow: sanitize_non_negative_px(style.flex_grow),
        flex_shrink: sanitize_non_negative_px(flex_shrink),
        flex_basis: convert_dimension(style.flex_basis),
        gap: Size {
            width: LengthPercentage::length(sanitize_non_negative_px(style.column_gap_px())),
            height: LengthPercentage::length(sanitize_non_negative_px(style.row_gap_px())),
        },
        grid_template_columns: convert_track_list(style.grid_template_columns()),
        grid_template_rows: convert_track_list(style.grid_template_rows()),
        grid_auto_rows: convert_auto_tracks(style.grid_auto_rows_tracks()),
        grid_auto_columns: convert_auto_tracks(style.grid_auto_columns_tracks()),
        grid_auto_flow: convert_grid_auto_flow(style.grid_auto_flow_value()),
        grid_column: convert_grid_placement(style.grid_column_placement()),
        grid_row: convert_grid_placement(style.grid_row_placement()),
        padding: {
            let (pt, pr, pb, pl) = callout_padding_offsets(style);
            let [top, right, bottom, left] = style.padding_px_for(resolved_direction);
            taffy::Rect {
                top: LengthPercentage::length(sanitize_non_negative_px(top + pt)),
                right: LengthPercentage::length(sanitize_non_negative_px(right + pr)),
                bottom: LengthPercentage::length(sanitize_non_negative_px(bottom + pb)),
                left: LengthPercentage::length(sanitize_non_negative_px(left + pl)),
            }
        },
        border: {
            let [top, right, bottom, left] = style.border_widths_for(resolved_direction);
            taffy::Rect {
                top: LengthPercentage::length(sanitize_non_negative_px(top)),
                right: LengthPercentage::length(sanitize_non_negative_px(right)),
                bottom: LengthPercentage::length(sanitize_non_negative_px(bottom)),
                left: LengthPercentage::length(sanitize_non_negative_px(left)),
            }
        },
        margin: {
            let [top, right, bottom, left] = style.margin_px_for(resolved_direction);
            taffy::Rect {
                top: LengthPercentageAuto::length(sanitize_signed_px(top)),
                right: LengthPercentageAuto::length(sanitize_signed_px(right)),
                bottom: LengthPercentageAuto::length(sanitize_signed_px(bottom)),
                left: LengthPercentageAuto::length(sanitize_signed_px(left)),
            }
        },
        overflow: {
            let o = convert_overflow(style.overflow);
            taffy::Point { x: o, y: o }
        },
        ..Default::default()
    }
}

/// Positions a direct child of a [`Style::content_fit`](crate::api::Style::content_fit)
/// container at its own natural size at the container's origin, detached from
/// the container's intrinsic sizing. The post-layout fit pass computes the
/// centering offset and uniform scale from the container's content box and
/// this child's laid-out box.
#[inline]
pub(super) fn apply_content_fit_child_layout(taffy_style: &mut Style) {
    taffy_style.position = taffy::Position::Absolute;
    taffy_style.inset = taffy::Rect {
        top: LengthPercentageAuto::length(0.0),
        left: LengthPercentageAuto::length(0.0),
        right: LengthPercentageAuto::auto(),
        bottom: LengthPercentageAuto::auto(),
    };
}

/// Converts a Lumina [`ResolvedDirection`] to a Taffy [`taffy::Direction`].
pub fn convert_direction(dir: ResolvedDirection) -> taffy::Direction {
    match dir {
        ResolvedDirection::Ltr => taffy::Direction::Ltr,
        ResolvedDirection::Rtl => taffy::Direction::Rtl,
    }
}

/// Converts Lumina BoxSizing to Taffy BoxSizing.
pub fn convert_box_sizing(box_sizing: BoxSizing) -> taffy::BoxSizing {
    match box_sizing {
        BoxSizing::BorderBox => taffy::BoxSizing::BorderBox,
        BoxSizing::ContentBox => taffy::BoxSizing::ContentBox,
    }
}

/// Converts Lumina Display to Taffy Display.
pub fn convert_display(display: crate::api::Display) -> taffy::Display {
    match display {
        crate::api::Display::Flex => taffy::Display::Flex,
        crate::api::Display::Grid => taffy::Display::Grid,
    }
}

/// Converts a `minmax()` minimum bound to Taffy's min track sizing function.
///
/// `fr` is not a valid minimum in CSS; it resolves to `auto`, matching
/// taffy's own coercion (debug builds assert first so the mistake is caught
/// in development).
fn convert_track_bound_min(bound: TrackBound) -> taffy::style::MinTrackSizingFunction {
    use taffy::style::MinTrackSizingFunction as Min;
    match bound {
        TrackBound::Auto => Min::auto(),
        TrackBound::Px(px) => Min::length(px),
        TrackBound::Percent(p) => Min::percent(p / 100.0),
        TrackBound::Fr(_) => {
            debug_assert!(
                false,
                "fr is not a valid minmax() minimum; it resolves to auto"
            );
            Min::auto()
        }
        TrackBound::MinContent => Min::min_content(),
        TrackBound::MaxContent => Min::max_content(),
    }
}

/// Converts a `minmax()` maximum bound to Taffy's max track sizing function.
fn convert_track_bound_max(bound: TrackBound) -> taffy::style::MaxTrackSizingFunction {
    use taffy::style::MaxTrackSizingFunction as Max;
    match bound {
        TrackBound::Auto => Max::auto(),
        TrackBound::Px(px) => Max::length(px),
        TrackBound::Percent(p) => Max::percent(p / 100.0),
        TrackBound::Fr(f) => Max::fr(f),
        TrackBound::MinContent => Max::min_content(),
        TrackBound::MaxContent => Max::max_content(),
    }
}

/// Converts a scalar (non-`Repeat`) track to Taffy's track sizing function.
///
/// Returns `None` for [`GridTrack::Repeat`], which has no scalar equivalent —
/// callers decide whether a repetition is legal in their position.
fn convert_track_size(track: &GridTrack) -> Option<TrackSizingFunction> {
    Some(match track {
        GridTrack::Auto => TrackSizingFunction::AUTO,
        GridTrack::Px(px) => TrackSizingFunction::from_length(*px),
        GridTrack::Percent(p) => TrackSizingFunction::from_percent(*p / 100.0),
        GridTrack::Fr(f) => TrackSizingFunction::from_fr(*f),
        GridTrack::MinContent => TrackSizingFunction::MIN_CONTENT,
        GridTrack::MaxContent => TrackSizingFunction::MAX_CONTENT,
        GridTrack::FitContent(px) => {
            TrackSizingFunction::fit_content(LengthPercentage::length(*px))
        }
        GridTrack::MinMax { min, max } => TrackSizingFunction {
            min: convert_track_bound_min(*min),
            max: convert_track_bound_max(*max),
        },
        GridTrack::Repeat { .. } => return None,
    })
}

/// Converts a Lumina track list to Taffy's `grid-template-*` component list.
pub fn convert_track_list<S: taffy::style::CheapCloneStr>(
    tracks: &[GridTrack],
) -> Vec<taffy::style::GridTemplateComponent<S>> {
    let mut components = Vec::with_capacity(tracks.len());
    for track in tracks {
        match track {
            GridTrack::Repeat {
                count,
                tracks: repeated,
            } => {
                let repeated: Vec<TrackSizingFunction> = repeated
                    .iter()
                    .filter_map(|inner| {
                        let converted = convert_track_size(inner);
                        debug_assert!(
                            converted.is_some(),
                            "repeat() cannot be nested inside repeat(); the inner repetition is dropped"
                        );
                        converted
                    })
                    .collect();
                components.push(taffy::style::GridTemplateComponent::Repeat(
                    taffy::style::GridTemplateRepetition {
                        count: convert_repeat_count(*count),
                        tracks: repeated,
                        line_names: Vec::new(),
                    },
                ));
            }
            single => {
                if let Some(size) = convert_track_size(single) {
                    components.push(taffy::style::GridTemplateComponent::Single(size));
                }
            }
        }
    }
    components
}

/// Converts a Lumina track list to Taffy's `grid-auto-*` sizing list.
///
/// `repeat()` is not valid in `grid-auto-rows`/`grid-auto-columns`; such
/// entries are dropped (debug builds assert first).
pub fn convert_auto_tracks(tracks: &[GridTrack]) -> Vec<TrackSizingFunction> {
    tracks
        .iter()
        .filter_map(|track| {
            let converted = convert_track_size(track);
            debug_assert!(
                converted.is_some(),
                "repeat() is not valid in grid_auto_rows/grid_auto_columns; the entry is dropped"
            );
            converted
        })
        .collect()
}

/// Converts a Lumina repeat count to Taffy's repetition count.
pub fn convert_repeat_count(count: crate::api::RepeatCount) -> taffy::style::RepetitionCount {
    match count {
        crate::api::RepeatCount::Count(n) => taffy::style::RepetitionCount::Count(n),
        crate::api::RepeatCount::AutoFill => taffy::style::RepetitionCount::AutoFill,
        crate::api::RepeatCount::AutoFit => taffy::style::RepetitionCount::AutoFit,
    }
}

/// Converts a Lumina grid placement to Taffy's start/end line pair.
pub fn convert_grid_placement(
    placement: crate::api::GridPlacement,
) -> taffy::geometry::Line<taffy::style::GridPlacement> {
    use taffy::style::GridPlacement as TaffyPlacement;
    let (start, end) = match placement {
        crate::api::GridPlacement::Auto => (TaffyPlacement::Auto, TaffyPlacement::Auto),
        crate::api::GridPlacement::Span(n) => (TaffyPlacement::Span(n), TaffyPlacement::Auto),
        crate::api::GridPlacement::Line(line) => {
            (TaffyPlacement::Line(line.into()), TaffyPlacement::Auto)
        }
        crate::api::GridPlacement::LineSpan(line, span) => (
            TaffyPlacement::Line(line.into()),
            TaffyPlacement::Span(span),
        ),
        crate::api::GridPlacement::LineRange(start, end) => (
            TaffyPlacement::Line(start.into()),
            TaffyPlacement::Line(end.into()),
        ),
    };
    taffy::geometry::Line { start, end }
}

/// Converts a Lumina grid auto-flow to Taffy's.
pub fn convert_grid_auto_flow(flow: crate::api::GridAutoFlow) -> taffy::style::GridAutoFlow {
    match flow {
        crate::api::GridAutoFlow::Row => taffy::style::GridAutoFlow::Row,
        crate::api::GridAutoFlow::Column => taffy::style::GridAutoFlow::Column,
    }
}

/// Converts Lumina Position to Taffy Position.
pub fn convert_position(pos: Position) -> taffy::style::Position {
    match pos {
        Position::Relative => taffy::style::Position::Relative,
        Position::Absolute => taffy::style::Position::Absolute,
    }
}

/// Converts an inset Dimension to Taffy's LengthPercentageAuto.
pub fn convert_inset(inset: crate::api::Dimension) -> LengthPercentageAuto {
    match inset {
        crate::api::Dimension::Px(px) if px.is_finite() => {
            LengthPercentageAuto::length(sanitize_signed_px(px))
        }
        crate::api::Dimension::Percent(p) => sanitize_percent_ratio(p)
            .map_or_else(LengthPercentageAuto::auto, LengthPercentageAuto::percent),
        crate::api::Dimension::Px(_)
        | crate::api::Dimension::Auto
        | crate::api::Dimension::MinContent
        | crate::api::Dimension::MaxContent
        | crate::api::Dimension::FitContent => LengthPercentageAuto::auto(),
    }
}

/// Converts Lumina Dimension to Taffy Dimension.
pub fn convert_dimension(dim: Dimension) -> taffy::Dimension {
    match dim {
        Dimension::Auto => taffy::Dimension::auto(),
        Dimension::Px(px) if px.is_finite() => {
            taffy::Dimension::length(sanitize_non_negative_px(px))
        }
        Dimension::Percent(p) => {
            sanitize_percent_ratio(p).map_or_else(taffy::Dimension::auto, taffy::Dimension::percent)
        }
        Dimension::MinContent => taffy::Dimension::min_content(),
        Dimension::MaxContent => taffy::Dimension::max_content(),
        Dimension::FitContent => taffy::Dimension::fit_content(),
        Dimension::Px(_) => taffy::Dimension::auto(),
    }
}

/// Converts a Lumina Dimension for taffy's `min_size` / `max_size`, which
/// take [`taffy::LengthPercentageAuto`] (no sizing keywords) rather than
/// [`taffy::Dimension`].
pub fn convert_length_auto(dim: Dimension) -> taffy::LengthPercentageAuto {
    match dim {
        Dimension::Auto | Dimension::MinContent | Dimension::MaxContent | Dimension::FitContent => {
            taffy::LengthPercentageAuto::auto()
        }
        Dimension::Px(px) if px.is_finite() => {
            taffy::LengthPercentageAuto::length(sanitize_non_negative_px(px))
        }
        Dimension::Percent(p) => sanitize_percent_ratio(p).map_or_else(
            taffy::LengthPercentageAuto::auto,
            taffy::LengthPercentageAuto::percent,
        ),
        Dimension::Px(_) => taffy::LengthPercentageAuto::auto(),
    }
}

/// Converts Lumina FlexDirection to Taffy FlexDirection.
pub fn convert_flex_direction(dir: FlexDirection) -> taffy::FlexDirection {
    match dir {
        FlexDirection::Row => taffy::FlexDirection::Row,
        FlexDirection::Column => taffy::FlexDirection::Column,
        FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
        FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
    }
}

/// Converts Lumina FlexWrap to Taffy FlexWrap.
pub fn convert_flex_wrap(wrap: FlexWrap) -> taffy::FlexWrap {
    match wrap {
        FlexWrap::NoWrap => taffy::FlexWrap::NoWrap,
        FlexWrap::Wrap => taffy::FlexWrap::Wrap,
        FlexWrap::WrapReverse => taffy::FlexWrap::WrapReverse,
        FlexWrap::Balance => taffy::FlexWrap::Balance,
        FlexWrap::BalanceReverse => taffy::FlexWrap::BalanceReverse,
    }
}

/// Converts Lumina JustifyContent to Taffy JustifyContent.
pub fn convert_justify_content(jc: JustifyContent) -> taffy::JustifyContent {
    match jc {
        JustifyContent::Start => taffy::JustifyContent::START,
        JustifyContent::End => taffy::JustifyContent::END,
        JustifyContent::Center => taffy::JustifyContent::CENTER,
        JustifyContent::SpaceBetween => taffy::JustifyContent::SPACE_BETWEEN,
        JustifyContent::SpaceAround => taffy::JustifyContent::SPACE_AROUND,
        JustifyContent::SpaceEvenly => taffy::JustifyContent::SPACE_EVENLY,
    }
}

/// Converts Lumina AlignItems to Taffy AlignItems.
pub fn convert_align_items(ai: AlignItems) -> taffy::AlignItems {
    match ai {
        AlignItems::Stretch => taffy::AlignItems::STRETCH,
        AlignItems::Start => taffy::AlignItems::START,
        AlignItems::End => taffy::AlignItems::END,
        AlignItems::Center => taffy::AlignItems::CENTER,
    }
}

/// Converts Lumina AlignContent to Taffy AlignContent.
pub fn convert_align_content(ac: AlignContent) -> taffy::AlignContent {
    match ac {
        AlignContent::Stretch => taffy::AlignContent::STRETCH,
        AlignContent::Start => taffy::AlignContent::START,
        AlignContent::End => taffy::AlignContent::END,
        AlignContent::Center => taffy::AlignContent::CENTER,
        AlignContent::SpaceBetween => taffy::AlignContent::SPACE_BETWEEN,
        AlignContent::SpaceAround => taffy::AlignContent::SPACE_AROUND,
        AlignContent::SpaceEvenly => taffy::AlignContent::SPACE_EVENLY,
    }
}

/// Returns extra padding (top, right, bottom, left) needed for a callout pointer.
///
/// When a style has a callout deferred shape, the pointer region is part of the
/// rendered polygon but should not contain content. This adds implicit padding
/// on the pointer's edge so content centers in the body, not body+pointer.
pub(super) fn callout_padding_offsets(style: &crate::api::Style) -> (f32, f32, f32, f32) {
    match style.deferred_shape_ref() {
        Some(DeferredShape::Callout(config)) => match config.edge {
            Edge::Top => (config.pointer_height, 0.0, 0.0, 0.0),
            Edge::Right => (0.0, config.pointer_height, 0.0, 0.0),
            Edge::Bottom => (0.0, 0.0, config.pointer_height, 0.0),
            Edge::Left => (0.0, 0.0, 0.0, config.pointer_height),
        },
        _ => (0.0, 0.0, 0.0, 0.0),
    }
}

/// Converts Lumina Overflow to Taffy Overflow.
pub fn convert_overflow(overflow: Overflow) -> taffy::Overflow {
    match overflow {
        Overflow::Visible => taffy::Overflow::Visible,
        Overflow::Hidden => taffy::Overflow::Hidden,
        Overflow::Scroll => taffy::Overflow::Scroll,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;

    #[test]
    fn convert_overflow_maps_all_variants() {
        assert_eq!(
            convert_overflow(Overflow::Visible),
            taffy::Overflow::Visible
        );
        assert_eq!(convert_overflow(Overflow::Hidden), taffy::Overflow::Hidden);
        assert_eq!(convert_overflow(Overflow::Scroll), taffy::Overflow::Scroll);
    }

    #[test]
    fn convert_style_includes_overflow() {
        let style = crate::api::Style::new().overflow(Overflow::Scroll);
        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);
        assert_eq!(taffy_style.overflow.x, taffy::Overflow::Scroll);
        assert_eq!(taffy_style.overflow.y, taffy::Overflow::Scroll);
    }

    #[test]
    fn convert_style_default_overflow_is_visible() {
        let style = crate::api::Style::new();
        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);
        assert_eq!(taffy_style.overflow.x, taffy::Overflow::Visible);
        assert_eq!(taffy_style.overflow.y, taffy::Overflow::Visible);
    }

    /// Reproduces the split_view pane configuration to check whether taffy
    /// redistributes space when a flex item hits max_width.
    ///
    /// Setup: row container 1200px wide, two children:
    ///   - first:  flex_grow=0.75, flex_shrink=1, min_width=0, no max
    ///   - second: flex_grow=0.25, flex_shrink=1, min_width=0, max_width=300
    ///
    /// Without max_width, sizes would be 900 + 300 = 1200. The max_width of 300
    /// doesn't constrain anything here. But at 1400px parent, sizes would be
    /// 1050 + 350, and max_width should cap the second at 300, leaving 100px
    /// that should be redistributed to the first child → 1100 + 300.
    #[test]
    fn taffy_flex_grow_with_max_width_redistribution() {
        use taffy::prelude::*;

        let mut tree: TaffyTree<()> = TaffyTree::new();

        let first = tree
            .new_leaf(Style {
                flex_grow: 0.75,
                flex_shrink: 1.0,
                min_size: Size {
                    width: length(0.0),
                    height: length(0.0),
                },
                ..Default::default()
            })
            .unwrap();

        let second = tree
            .new_leaf(Style {
                flex_grow: 0.25,
                flex_shrink: 1.0,
                min_size: Size {
                    width: length(0.0),
                    height: length(0.0),
                },
                max_size: Size {
                    width: length(300.0),
                    height: auto(),
                },
                ..Default::default()
            })
            .unwrap();

        let container = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: length(1400.0),
                        height: length(800.0),
                    },
                    ..Default::default()
                },
                &[first, second],
            )
            .unwrap();

        tree.compute_layout(container, Size::MAX_CONTENT).unwrap();

        let first_layout = tree.layout(first).unwrap();
        let second_layout = tree.layout(second).unwrap();

        println!(
            "first: {}x{}",
            first_layout.size.width, first_layout.size.height
        );
        println!(
            "second: {}x{}",
            second_layout.size.width, second_layout.size.height
        );

        // Taffy does NOT redistribute when using flex_grow-only (no explicit basis).
        // The capped item's excess is lost, creating dead space.
        assert_eq!(
            second_layout.size.width, 300.0,
            "second should be capped at max_width"
        );
        assert_eq!(
            first_layout.size.width, 1050.0,
            "first keeps its proportional share"
        );
        let total = first_layout.size.width + second_layout.size.width;
        assert_eq!(
            total, 1350.0,
            "50px dead space — taffy does not redistribute"
        );
    }

    /// Same scenario but using percentage widths as the flex basis.
    /// Tests whether explicit sizes change taffy's redistribution behavior.
    #[test]
    fn taffy_width_percent_with_max_width_redistribution() {
        use taffy::prelude::*;

        let mut tree: TaffyTree<()> = TaffyTree::new();

        let first = tree
            .new_leaf(Style {
                flex_grow: 1.0,
                flex_shrink: 1.0,
                size: Size {
                    width: percent(0.75),
                    height: auto(),
                },
                min_size: Size {
                    width: length(0.0),
                    height: length(0.0),
                },
                ..Default::default()
            })
            .unwrap();

        let second = tree
            .new_leaf(Style {
                flex_grow: 1.0,
                flex_shrink: 1.0,
                size: Size {
                    width: percent(0.25),
                    height: auto(),
                },
                min_size: Size {
                    width: length(0.0),
                    height: length(0.0),
                },
                max_size: Size {
                    width: length(300.0),
                    height: auto(),
                },
                ..Default::default()
            })
            .unwrap();

        let container = tree
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: Size {
                        width: length(1400.0),
                        height: length(800.0),
                    },
                    ..Default::default()
                },
                &[first, second],
            )
            .unwrap();

        tree.compute_layout(container, Size::MAX_CONTENT).unwrap();

        let first_layout = tree.layout(first).unwrap();
        let second_layout = tree.layout(second).unwrap();

        println!(
            "width_percent: first={}x{}",
            first_layout.size.width, first_layout.size.height
        );
        println!(
            "width_percent: second={}x{}",
            second_layout.size.width, second_layout.size.height
        );

        // With explicit percentage widths, taffy DOES redistribute the freed space.
        assert_eq!(
            second_layout.size.width, 300.0,
            "second should be capped at max_width"
        );
        assert_eq!(
            first_layout.size.width, 1100.0,
            "first absorbs the freed 50px"
        );
        let total = first_layout.size.width + second_layout.size.width;
        assert_eq!(total, 1400.0, "no dead space — children fill the container");
    }

    #[test]
    fn convert_style_maps_flex_basis() {
        let px = convert_style_to_taffy(
            &crate::api::Style::new().flex_basis(120.0),
            Overflow::Visible,
        );
        assert_eq!(px.flex_basis, taffy::Dimension::length(120.0));

        let pct = convert_style_to_taffy(
            &crate::api::Style::new().flex_basis_percent(25.0),
            Overflow::Visible,
        );
        assert_eq!(pct.flex_basis, taffy::Dimension::percent(0.25));

        let auto = convert_style_to_taffy(&crate::api::Style::new(), Overflow::Visible);
        assert_eq!(auto.flex_basis, taffy::Dimension::auto());
    }

    /// The basis is axis-agnostic: it sizes the main axis of the *parent's*
    /// flex direction. The same `flex_basis(200)` child must start at 200px
    /// wide in a row container and 200px tall in a column container.
    #[test]
    fn flex_basis_follows_parent_main_axis() {
        use taffy::prelude::*;

        for (direction, is_row) in [
            (crate::api::FlexDirection::Row, true),
            (crate::api::FlexDirection::Column, false),
        ] {
            let mut tree: TaffyTree<()> = TaffyTree::new();

            let child_style = convert_style_to_taffy(
                &crate::api::Style::new().flex_basis(200.0).flex_shrink(0.0),
                Overflow::Visible,
            );
            let child = tree.new_leaf(child_style).unwrap();

            let container_style = convert_style_to_taffy(
                &crate::api::Style::new()
                    .width(600.0)
                    .height(400.0)
                    .flex_direction(direction),
                Overflow::Visible,
            );
            let container = tree.new_with_children(container_style, &[child]).unwrap();

            tree.compute_layout(container, Size::MAX_CONTENT).unwrap();
            let layout = tree.layout(child).unwrap();

            if is_row {
                assert_eq!(layout.size.width, 200.0, "row: basis is the width");
                assert_eq!(layout.size.height, 400.0, "row: cross axis stretches");
            } else {
                assert_eq!(layout.size.height, 200.0, "column: basis is the height");
                assert_eq!(layout.size.width, 600.0, "column: cross axis stretches");
            }
        }
    }

    /// Contrast case for `taffy_flex_grow_with_max_width_redistribution` above:
    /// with `flex(n)` and whole-number factors, the space freed by the
    /// max_width cap is redistributed — the dead space is gone.
    ///
    /// Same 3:1 ratio as that test's 0.75:0.25, but the factors matter beyond
    /// the ratio: CSS gives a flex line whose grow factors sum below 1 only
    /// that *fraction* of the free space, so fractional factors leave dead
    /// space by spec even after a sibling freezes at its max. Whole-number
    /// factors (the `flex: n` idiom) consume all of it.
    #[test]
    fn flex_shorthand_absorbs_space_freed_by_max_width() {
        use taffy::prelude::*;

        let mut tree: TaffyTree<()> = TaffyTree::new();

        let first_style =
            convert_style_to_taffy(&crate::api::Style::new().flex(3.0), Overflow::Visible);
        let first = tree.new_leaf(first_style).unwrap();

        let second_style = convert_style_to_taffy(
            &crate::api::Style::new().flex(1.0).max_width(300.0),
            Overflow::Visible,
        );
        let second = tree.new_leaf(second_style).unwrap();

        let container_style = convert_style_to_taffy(
            &crate::api::Style::new()
                .width(1400.0)
                .height(800.0)
                .row()
                .gap(Space::Px(0.0)),
            Overflow::Visible,
        );
        let container = tree
            .new_with_children(container_style, &[first, second])
            .unwrap();

        tree.compute_layout(container, Size::MAX_CONTENT).unwrap();

        let first_layout = tree.layout(first).unwrap();
        let second_layout = tree.layout(second).unwrap();

        assert_eq!(
            second_layout.size.width, 300.0,
            "second is capped at max_width"
        );
        assert_eq!(
            first_layout.size.width, 1100.0,
            "first absorbs the freed 50px"
        );
        let total = first_layout.size.width + second_layout.size.width;
        assert_eq!(total, 1400.0, "no dead space — children fill the container");
    }

    #[test]
    fn callout_adds_implicit_padding_on_pointer_edge() {
        use crate::api::{CalloutConfig, Edge};

        let style = crate::api::Style::new()
            .callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 8.0))
            .padding(Space::Px(4.0));

        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);

        // Top/left/right should be unchanged (4.0)
        assert_eq!(taffy_style.padding.top, LengthPercentage::length(4.0));
        assert_eq!(taffy_style.padding.left, LengthPercentage::length(4.0));
        assert_eq!(taffy_style.padding.right, LengthPercentage::length(4.0));
        // Bottom should include pointer height (4.0 + 8.0 = 12.0)
        assert_eq!(taffy_style.padding.bottom, LengthPercentage::length(12.0));
    }

    #[test]
    fn borders_and_box_sizing_convert_to_taffy() {
        let style = crate::api::Style::new()
            .border_top(1.0, crate::api::Color::RED)
            .border_right(2.0, crate::api::Color::TRANSPARENT)
            .border_bottom(3.0, crate::api::Color::BLUE)
            .border_left(-4.0, crate::api::Color::GREEN)
            .box_sizing(BoxSizing::ContentBox);

        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);
        assert_eq!(taffy_style.box_sizing, taffy::BoxSizing::ContentBox);
        assert_eq!(taffy_style.border.top, LengthPercentage::length(1.0));
        assert_eq!(taffy_style.border.right, LengthPercentage::length(2.0));
        assert_eq!(taffy_style.border.bottom, LengthPercentage::length(3.0));
        assert_eq!(taffy_style.border.left, LengthPercentage::length(0.0));

        let default_taffy = convert_style_to_taffy(&crate::api::Style::new(), Overflow::Visible);
        assert_eq!(default_taffy.box_sizing, taffy::BoxSizing::BorderBox);
    }

    // ==================== Grid conversion tests ====================

    use crate::api::{
        GridAutoFlow, GridPlacement, GridTrack, RepeatCount, Style as ApiStyle, TrackBound,
    };

    #[test]
    fn convert_display_maps_both_variants() {
        assert_eq!(
            convert_display(crate::api::Display::Flex),
            taffy::Display::Flex
        );
        assert_eq!(
            convert_display(crate::api::Display::Grid),
            taffy::Display::Grid
        );
    }

    #[test]
    fn default_style_still_converts_to_flex_with_uniform_gap() {
        let taffy_style =
            convert_style_to_taffy(&ApiStyle::new().gap(Space::Px(10.0)), Overflow::Visible);
        assert_eq!(taffy_style.display, taffy::Display::Flex);
        assert_eq!(taffy_style.gap.width, LengthPercentage::length(10.0));
        assert_eq!(taffy_style.gap.height, LengthPercentage::length(10.0));
        assert!(taffy_style.grid_template_columns.is_empty());
        assert!(taffy_style.grid_auto_rows.is_empty());
    }

    #[test]
    fn per_axis_gaps_override_the_shorthand() {
        let style = ApiStyle::new()
            .gap(Space::Px(10.0))
            .column_gap(Space::Px(4.0));
        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);
        // taffy gap.width is the column gap, gap.height the row gap.
        assert_eq!(taffy_style.gap.width, LengthPercentage::length(4.0));
        assert_eq!(taffy_style.gap.height, LengthPercentage::length(10.0));
    }

    #[test]
    fn convert_track_size_maps_scalar_variants() {
        assert_eq!(
            convert_track_size(&GridTrack::Auto).unwrap(),
            TrackSizingFunction::AUTO
        );
        assert_eq!(
            convert_track_size(&GridTrack::Px(240.0)).unwrap(),
            TrackSizingFunction::from_length(240.0)
        );
        // Lumina percent convention: 100.0 = 100%, taffy's: 1.0 = 100%.
        assert_eq!(
            convert_track_size(&GridTrack::Percent(50.0)).unwrap(),
            TrackSizingFunction::from_percent(0.5)
        );
        // fr sets {min: auto, max: fr} — taffy's own FromFr convention.
        assert_eq!(
            convert_track_size(&GridTrack::Fr(2.0)).unwrap(),
            TrackSizingFunction::from_fr(2.0)
        );
        assert_eq!(
            convert_track_size(&GridTrack::MinContent).unwrap(),
            TrackSizingFunction::MIN_CONTENT
        );
        assert_eq!(
            convert_track_size(&GridTrack::MaxContent).unwrap(),
            TrackSizingFunction::MAX_CONTENT
        );
        assert_eq!(
            convert_track_size(&GridTrack::FitContent(200.0)).unwrap(),
            TrackSizingFunction::fit_content(LengthPercentage::length(200.0))
        );
        assert_eq!(
            convert_track_size(&GridTrack::minmax(
                TrackBound::Px(280.0),
                TrackBound::Fr(1.0)
            ))
            .unwrap(),
            TrackSizingFunction {
                min: taffy::style::MinTrackSizingFunction::length(280.0),
                max: taffy::style::MaxTrackSizingFunction::fr(1.0),
            }
        );
        assert!(convert_track_size(&GridTrack::repeat(2u16, vec![GridTrack::Auto])).is_none());
    }

    #[test]
    fn convert_track_list_maps_repeat() {
        let components: Vec<taffy::style::GridTemplateComponent<String>> =
            convert_track_list(&[GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(280.0),
                    TrackBound::Fr(1.0),
                )],
            )]);
        assert_eq!(components.len(), 1);
        match &components[0] {
            taffy::style::GridTemplateComponent::Repeat(repetition) => {
                assert_eq!(repetition.count, taffy::style::RepetitionCount::AutoFill);
                assert_eq!(repetition.tracks.len(), 1);
                assert!(repetition.line_names.is_empty());
            }
            other => panic!("expected Repeat, got {other:?}"),
        }
    }

    #[test]
    fn convert_grid_placement_covers_the_full_table() {
        use taffy::style::GridPlacement as TP;
        let line = |i: i16| TP::Line(i.into());

        let cases = [
            (GridPlacement::Auto, TP::Auto, TP::Auto),
            (GridPlacement::Span(2), TP::Span(2), TP::Auto),
            (GridPlacement::Line(3), line(3), TP::Auto),
            (GridPlacement::Line(-1), line(-1), TP::Auto),
            (GridPlacement::LineSpan(2, 3), line(2), TP::Span(3)),
            (GridPlacement::LineRange(1, -1), line(1), line(-1)),
        ];
        for (input, start, end) in cases {
            let converted = convert_grid_placement(input);
            assert_eq!(converted.start, start, "start of {input:?}");
            assert_eq!(converted.end, end, "end of {input:?}");
        }
    }

    #[test]
    fn convert_grid_auto_flow_maps_both_variants() {
        assert_eq!(
            convert_grid_auto_flow(GridAutoFlow::Row),
            taffy::style::GridAutoFlow::Row
        );
        assert_eq!(
            convert_grid_auto_flow(GridAutoFlow::Column),
            taffy::style::GridAutoFlow::Column
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "fr is not a valid minmax() minimum")]
    fn fr_minimum_asserts_in_debug() {
        let _ = convert_track_size(&GridTrack::minmax(TrackBound::Fr(1.0), TrackBound::Fr(1.0)));
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn fr_minimum_coerces_to_auto_in_release() {
        let converted =
            convert_track_size(&GridTrack::minmax(TrackBound::Fr(1.0), TrackBound::Fr(1.0)))
                .unwrap();
        assert_eq!(
            converted.min_sizing_function(),
            taffy::style::MinTrackSizingFunction::auto()
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "repeat() cannot be nested")]
    fn nested_repeat_asserts_in_debug() {
        let _: Vec<taffy::style::GridTemplateComponent<String>> =
            convert_track_list(&[GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::repeat(2u16, vec![GridTrack::Auto])],
            )]);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "repeat() is not valid in grid_auto_rows")]
    fn repeat_in_auto_tracks_asserts_in_debug() {
        let _ = convert_auto_tracks(&[GridTrack::repeat(2u16, vec![GridTrack::Auto])]);
    }

    // ==================== Taffy grid behavior pins ====================
    //
    // Like `taffy_width_percent_with_max_width_redistribution` above, these
    // document the layout engine's behavior for the grid features lumina
    // exposes, so an engine upgrade that changes them fails loudly here
    // rather than silently in application layouts.

    /// Builds a grid container with the given children and returns
    /// `(child_rects, container_layout)` where each rect is (x, y, w, h).
    fn compute_grid(
        container: crate::api::Style,
        children: Vec<crate::api::Style>,
        parent_overflow: Overflow,
    ) -> (Vec<(f32, f32, f32, f32)>, taffy::Layout) {
        let mut tree: TaffyTree<()> = TaffyTree::new();
        let child_nodes: Vec<NodeId> = children
            .iter()
            .map(|style| {
                tree.new_leaf(convert_style_to_taffy(style, container.overflow))
                    .unwrap()
            })
            .collect();
        let root = tree
            .new_with_children(
                convert_style_to_taffy(&container, parent_overflow),
                &child_nodes,
            )
            .unwrap();
        tree.compute_layout(root, Size::MAX_CONTENT).unwrap();
        let rects = child_nodes
            .iter()
            .map(|&node| {
                let layout = tree.layout(node).unwrap();
                (
                    layout.location.x,
                    layout.location.y,
                    layout.size.width,
                    layout.size.height,
                )
            })
            .collect();
        (rects, *tree.layout(root).unwrap())
    }

    /// Two 20 px items in a 300 px grid with auto rows.
    fn rows_in_a_tall_grid(align: AlignContent) -> Vec<(f32, f32, f32, f32)> {
        let container = ApiStyle::new()
            .size(100.0, 300.0)
            .grid_columns([GridTrack::Fr(1.0)])
            .gap(Space::Px(0.0))
            .align_content(align);
        let item = || ApiStyle::new().height(20.0);
        compute_grid(container, vec![item(), item()], Overflow::Visible).0
    }

    /// Lumina's default is taffy's own (`unwrap_or(STRETCH)` in both the
    /// grid and flex algorithms), so exposing the property moves no layout:
    /// the auto rows split the free height between them.
    #[test]
    fn taffy_auto_rows_share_a_tall_grids_free_space() {
        assert_eq!(
            convert_align_content(AlignContent::default()),
            taffy::AlignContent::STRETCH
        );
        let rows = rows_in_a_tall_grid(AlignContent::Stretch);
        assert_eq!(rows[0].1, 0.0);
        assert_eq!(rows[1].1, 150.0, "each auto row takes half of 300 px");
    }

    /// `Start` keeps every row at its content's height, packed at the top:
    /// the free space stays below the last row, as in a form.
    #[test]
    fn align_content_start_keeps_a_tall_grids_rows_at_content_height() {
        let rows = rows_in_a_tall_grid(AlignContent::Start);
        assert_eq!(rows[0].1, 0.0);
        assert_eq!(rows[1].1, 20.0, "the second row follows the first");
    }

    /// A 20 px tall item in a 100 px row that centres its items, aligning
    /// itself by `align`.
    fn item_in_a_centring_row(align: Option<AlignItems>) -> (f32, f32, f32, f32) {
        let container = ApiStyle::new().size(300.0, 100.0).align(AlignItems::Center);
        let mut item = ApiStyle::new().width(20.0);
        item.align_self = align;
        compute_grid(container, vec![item], Overflow::Visible).0[0]
    }

    /// With no `align_self` an item follows its row: centred, its height its
    /// content's.
    #[test]
    fn an_item_follows_its_rows_alignment_by_default() {
        let (_, y, _, height) = item_in_a_centring_row(None);
        assert_eq!((y, height), (50.0, 0.0));
    }

    /// `align_self: Stretch` fills the row's height whatever the row's
    /// `align_items`, as a sidebar beside centred content does.
    #[test]
    fn align_self_stretch_fills_a_centring_rows_height() {
        let (_, y, _, height) = item_in_a_centring_row(Some(AlignItems::Stretch));
        assert_eq!((y, height), (0.0, 100.0));
    }

    /// `align_self` overrides a stretching parent the other way too.
    #[test]
    fn align_self_end_packs_an_item_at_a_columns_end() {
        let container = ApiStyle::new()
            .size(300.0, 100.0)
            .column()
            .align(AlignItems::Stretch);
        let item = ApiStyle::new()
            .height(20.0)
            .width(40.0)
            .align_self(AlignItems::End);
        let (x, _, width, _) = compute_grid(container, vec![item], Overflow::Visible).0[0];
        assert_eq!((x, width), (260.0, 40.0));
    }

    fn auto_fill_cards(container_width: f32, count: usize) -> Vec<(f32, f32, f32, f32)> {
        let container = ApiStyle::new()
            .size(container_width, 800.0)
            .grid_columns([GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::minmax(
                    TrackBound::Px(280.0),
                    TrackBound::Fr(1.0),
                )],
            )])
            .grid_auto_rows([GridTrack::Px(100.0)])
            .gap(Space::Px(16.0));
        let children = (0..count).map(|_| ApiStyle::new()).collect();
        compute_grid(container, children, Overflow::Visible).0
    }

    /// The motivating behavior: the column count comes from the container's
    /// laid-out width — `floor((width + gap) / (min + gap))` — recomputed
    /// every layout pass. This is the math `responsive_grid()` in lumina-ui
    /// approximates at build time from the viewport.
    #[test]
    fn taffy_auto_fill_column_count() {
        // 1200px: floor((1200 + 16) / (280 + 16)) = 4 columns of (1200 - 3*16)/4 = 288.
        let rects = auto_fill_cards(1200.0, 8);
        assert_eq!(rects[0], (0.0, 0.0, 288.0, 100.0));
        assert_eq!(
            rects[1].0,
            288.0 + 16.0,
            "second column starts after track + gap"
        );
        assert_eq!(rects[3].1, 0.0, "fourth card still in the first row");
        assert_eq!(rects[4].1, 116.0, "fifth card wraps to the second row");

        // 600px: floor((600 + 16) / (280 + 16)) = 2 columns of (600 - 16)/2 = 292.
        let rects = auto_fill_cards(600.0, 8);
        assert_eq!(rects[0].2, 292.0);
        assert_eq!(rects[1].1, 0.0, "second card in the first row");
        assert_eq!(rects[2].1, 116.0, "third card wraps to the second row");
    }

    /// auto-fit collapses unoccupied repetitions (and their gaps), so two
    /// items stretch across the container; auto-fill keeps the ghost tracks.
    #[test]
    fn taffy_auto_fit_collapses_empty_tracks() {
        let template = |count: RepeatCount| {
            ApiStyle::new()
                .size(1200.0, 200.0)
                .grid_columns([GridTrack::repeat(
                    count,
                    vec![GridTrack::minmax(
                        TrackBound::Px(280.0),
                        TrackBound::Fr(1.0),
                    )],
                )])
                .gap(Space::Px(16.0))
        };
        let two_children = || vec![ApiStyle::new(), ApiStyle::new()];

        let (fit, _) = compute_grid(
            template(RepeatCount::AutoFit),
            two_children(),
            Overflow::Visible,
        );
        assert_eq!(fit[0].2, 592.0, "two occupied tracks share (1200 - 16) / 2");

        let (fill, _) = compute_grid(
            template(RepeatCount::AutoFill),
            two_children(),
            Overflow::Visible,
        );
        assert_eq!(
            fill[0].2, 288.0,
            "ghost tracks keep auto-fill items at 4-column width"
        );
    }

    /// CSS requires a definite size somewhere in an auto-repeated track;
    /// `repeat(auto-fill, 1fr)` is invalid. Document what taffy does with it
    /// instead of assuming.
    #[test]
    fn taffy_auto_repeat_with_pure_fr_track() {
        let container = ApiStyle::new()
            .size(600.0, 200.0)
            .grid_columns([GridTrack::repeat(
                RepeatCount::AutoFill,
                vec![GridTrack::Fr(1.0)],
            )])
            .grid_auto_rows([GridTrack::Px(100.0)])
            .gap(Space::Px(0.0));
        let (rects, _) = compute_grid(
            container,
            vec![ApiStyle::new(), ApiStyle::new()],
            Overflow::Visible,
        );
        // Taffy generates a single repetition whose track collapses to zero
        // width: items land in one invisible column, stacked into implicit
        // rows. Auto-repeated tracks need a definite size (use minmax with a
        // px/percent bound), or the grid silently vanishes.
        assert_eq!(rects[0], (0.0, 0.0, 0.0, 100.0));
        assert_eq!(rects[1], (0.0, 100.0, 0.0, 100.0));
    }

    /// Percent tracks resolve against the container's content box (inside
    /// padding), not its border box.
    #[test]
    fn taffy_percent_track_resolves_against_content_box() {
        let container = ApiStyle::new()
            .size(1000.0, 200.0)
            .padding(Space::Px(50.0))
            .gap(Space::Px(0.0))
            .grid_columns([GridTrack::Percent(50.0), GridTrack::Fr(1.0)]);
        let (rects, _) = compute_grid(
            container,
            vec![ApiStyle::new(), ApiStyle::new()],
            Overflow::Visible,
        );
        assert_eq!(rects[0].2, 450.0, "50% of the 900px content box");
        assert_eq!(rects[1].2, 450.0, "1fr takes the remaining content box");
    }

    /// An item's min-content floor wins over `1fr`: an unshrinkable child
    /// (e.g. text min_size injected by tree_helpers) forces the track wider
    /// than the container, overflowing — CSS-consistent, not a clipping bug.
    #[test]
    fn taffy_min_content_floor_beats_fr() {
        let container = ApiStyle::new()
            .size(300.0, 200.0)
            .grid_columns([GridTrack::Fr(1.0)]);
        let child = ApiStyle::new().min_width(500.0);
        let (rects, _) = compute_grid(container, vec![child], Overflow::Visible);
        assert_eq!(
            rects[0].2, 500.0,
            "track grows to the item's min-content floor"
        );
    }

    /// A span reaching past the explicit template creates implicit tracks,
    /// sized by grid_auto_columns.
    #[test]
    fn taffy_span_creates_implicit_tracks() {
        let container = ApiStyle::new()
            .size(600.0, 200.0)
            .grid_columns([GridTrack::Px(100.0), GridTrack::Px(100.0)])
            .grid_auto_columns([GridTrack::Px(50.0)])
            .gap(Space::Px(10.0));
        let child = ApiStyle::new().grid_column_span(3);
        let (rects, _) = compute_grid(container, vec![child], Overflow::Visible);
        // 100 + 10 + 100 + 10 + 50 = two explicit tracks, one implicit, two gaps.
        assert_eq!(rects[0].2, 270.0);
    }

    /// Grid items ignore flex_shrink entirely, so the scroll-container
    /// flex_shrink override (`parent_overflow == Scroll` → shrink 0) cannot
    /// affect a grid child either way.
    #[test]
    fn taffy_grid_item_ignores_flex_shrink() {
        let container = || {
            ApiStyle::new()
                .size(200.0, 200.0)
                .grid_columns([GridTrack::Px(300.0)])
        };
        let (shrinkable, _) = compute_grid(
            container(),
            vec![ApiStyle::new().flex_shrink(1.0)],
            Overflow::Visible,
        );
        let (unshrinkable, _) = compute_grid(
            container(),
            vec![ApiStyle::new().flex_shrink(0.0)],
            Overflow::Visible,
        );
        let (in_scroll_parent, _) = compute_grid(
            container().overflow(Overflow::Scroll),
            vec![ApiStyle::new().flex_shrink(1.0)],
            Overflow::Scroll,
        );
        assert_eq!(shrinkable[0].2, 300.0, "track width wins over shrink");
        assert_eq!(shrinkable[0], unshrinkable[0]);
        assert_eq!(shrinkable[0].2, in_scroll_parent[0].2);
    }

    /// A grid whose implicit rows overflow its scroll viewport reports the
    /// full extent the items occupy, so `ViewTree::content_size` can hand
    /// scroll views the true scrollable height straight from taffy.
    #[test]
    fn grid_scrollable_overflow_covers_implicit_tracks() {
        let container = ApiStyle::new()
            .size(200.0, 100.0)
            .overflow(Overflow::Scroll)
            .grid_columns([GridTrack::Fr(1.0)])
            .grid_auto_rows([GridTrack::Px(60.0)])
            .gap(Space::Px(0.0));
        let children = (0..4).map(|_| ApiStyle::new()).collect();
        let (rects, container_layout) = compute_grid(container, children, Overflow::Visible);
        assert_eq!(
            rects[3],
            (0.0, 180.0, 200.0, 60.0),
            "items truly extend to 240"
        );
        assert_eq!(container_layout.size.height, 100.0);
        assert_eq!(
            container_layout.scrollable_overflow_rect.bottom(),
            240.0,
            "scrollable extent covers every implicit row"
        );
    }

    #[test]
    fn fit_content_width_shrink_wraps_in_column_and_centers_in_row() {
        use taffy::TaffyTree;

        assert_eq!(
            convert_dimension(Dimension::MinContent),
            taffy::Dimension::min_content()
        );
        assert_eq!(
            convert_dimension(Dimension::MaxContent),
            taffy::Dimension::max_content()
        );
        assert_eq!(
            convert_dimension(Dimension::FitContent),
            taffy::Dimension::fit_content()
        );

        let build_track = |tree: &mut TaffyTree<()>| {
            let seg_a = tree
                .new_leaf(convert_style_to_taffy(
                    &ApiStyle::new().size(40.0, 20.0),
                    Overflow::Visible,
                ))
                .unwrap();
            let seg_b = tree
                .new_leaf(convert_style_to_taffy(
                    &ApiStyle::new().size(50.0, 20.0),
                    Overflow::Visible,
                ))
                .unwrap();
            let track_style = ApiStyle::new()
                .row()
                .width_fit_content()
                .height(24.0)
                .padding(Space::Px(2.0))
                .gap(Space::Px(2.0));
            tree.new_with_children(
                convert_style_to_taffy(&track_style, Overflow::Visible),
                &[seg_a, seg_b],
            )
            .unwrap()
        };

        // 1. Default column (AlignItems::Stretch): shrink-wraps horizontally to 96px instead of 300px.
        {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let track = build_track(&mut tree);
            let col = tree
                .new_with_children(
                    convert_style_to_taffy(
                        &ApiStyle::new()
                            .column()
                            .align(AlignItems::Stretch)
                            .size(300.0, 100.0),
                        Overflow::Visible,
                    ),
                    &[track],
                )
                .unwrap();
            tree.compute_layout(col, Size::MAX_CONTENT).unwrap();
            let l = tree.layout(track).unwrap();
            assert_eq!(l.size.width, 96.0);
            assert_eq!(l.location.x, 0.0);
        }

        // 2. Centered column (AlignItems::Center): horizontally centered at (300 - 96) / 2 = 102px.
        {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let track = build_track(&mut tree);
            let col = tree
                .new_with_children(
                    convert_style_to_taffy(
                        &ApiStyle::new()
                            .column()
                            .align(AlignItems::Center)
                            .size(300.0, 100.0),
                        Overflow::Visible,
                    ),
                    &[track],
                )
                .unwrap();
            tree.compute_layout(col, Size::MAX_CONTENT).unwrap();
            let l = tree.layout(track).unwrap();
            assert_eq!(l.size.width, 96.0);
            assert_eq!(l.location.x, 102.0);
        }

        // 3. Centered row (toolbar / hstack): vertically centered at (44 - 24) / 2 = 10px.
        {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let track = build_track(&mut tree);
            let row = tree
                .new_with_children(
                    convert_style_to_taffy(
                        &ApiStyle::new()
                            .row()
                            .align(AlignItems::Center)
                            .size(300.0, 44.0),
                        Overflow::Visible,
                    ),
                    &[track],
                )
                .unwrap();
            tree.compute_layout(row, Size::MAX_CONTENT).unwrap();
            let l = tree.layout(track).unwrap();
            assert_eq!(l.size.width, 96.0);
            assert_eq!(l.location.y, 10.0);
        }
    }

    #[test]
    fn flex_wrap_wraps_and_balances_lines() {
        use taffy::TaffyTree;

        let layout_four = |wrap: FlexWrap| {
            let mut tree: TaffyTree<()> = TaffyTree::new();
            let children: Vec<_> = (0..4)
                .map(|_| {
                    tree.new_leaf(convert_style_to_taffy(
                        &ApiStyle::new().size(60.0, 20.0).flex_shrink(0.0),
                        Overflow::Visible,
                    ))
                    .unwrap()
                })
                .collect();
            let container = tree
                .new_with_children(
                    convert_style_to_taffy(
                        &ApiStyle::new()
                            .row()
                            .flex_wrap(wrap)
                            .align_content(AlignContent::Start)
                            .size(200.0, 100.0),
                        Overflow::Visible,
                    ),
                    &children,
                )
                .unwrap();
            tree.compute_layout(container, Size::MAX_CONTENT).unwrap();
            children
                .into_iter()
                .map(|id| {
                    let l = tree.layout(id).unwrap();
                    (l.location.x, l.location.y)
                })
                .collect::<Vec<_>>()
        };

        // NoWrap keeps all 4 items on y = 0.
        let nowrap = layout_four(FlexWrap::NoWrap);
        assert!(nowrap.iter().all(|&(_, y)| y == 0.0));

        // Wrap packs greedily: 3 items (180px <= 200px) on row 0, 1 orphan on row 1.
        let wrapped = layout_four(FlexWrap::Wrap);
        assert_eq!(wrapped[0], (0.0, 0.0));
        assert_eq!(wrapped[1], (60.0, 0.0));
        assert_eq!(wrapped[2], (120.0, 0.0));
        assert_eq!(wrapped[3], (0.0, 20.0));

        // Balance splits 4 items evenly: 2 on row 0, 2 on row 1.
        let balanced = layout_four(FlexWrap::Balance);
        assert_eq!(balanced[0], (0.0, 0.0));
        assert_eq!(balanced[1], (60.0, 0.0));
        assert_eq!(balanced[2], (0.0, 20.0));
        assert_eq!(balanced[3], (60.0, 20.0));
    }
}
