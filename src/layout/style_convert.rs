//! Style conversion utilities for Taffy layout.
//!
//! This module provides functions to convert Lumina's style types to Taffy's style types.

use taffy::prelude::*;

use crate::api::{
    AlignItems, DeferredShape, Dimension, Edge, FlexDirection, JustifyContent, Overflow, Position,
};

/// Converts a Lumina Style to a Taffy Style.
///
/// `parent_overflow` controls flex_shrink behavior: when the parent has
/// `Overflow::Scroll`, children default to `flex_shrink: 0` so they maintain
/// their natural size and overflow rather than squeezing to fit.
///
/// `Overflow::Hidden` is NOT included — it's used for visual clipping (text
/// truncation, containment) where children should still respect flex shrink.
/// Only `Overflow::Scroll` semantically means "content overflows, scroll to see it."
pub fn convert_style_to_taffy(style: &crate::api::Style, parent_overflow: Overflow) -> Style {
    // In a scroll container, children should not shrink — the whole point is
    // that content overflows. Override the default flex_shrink=1.0 to 0.0.
    let flex_shrink = if parent_overflow == Overflow::Scroll && style.flex_shrink == 1.0 {
        0.0
    } else {
        style.flex_shrink
    };

    Style {
        display: Display::Flex,
        position: convert_position(style.position),
        inset: taffy::Rect {
            top: convert_inset(style.inset_top),
            right: convert_inset(style.inset_right),
            bottom: convert_inset(style.inset_bottom),
            left: convert_inset(style.inset_left),
        },
        size: Size {
            width: convert_dimension(style.width),
            height: convert_dimension(style.height),
        },
        min_size: Size {
            width: convert_dimension(style.min_width),
            height: convert_dimension(style.min_height),
        },
        max_size: Size {
            width: convert_dimension(style.max_width),
            height: convert_dimension(style.max_height),
        },
        flex_direction: convert_flex_direction(style.flex_direction),
        justify_content: Some(convert_justify_content(style.justify_content)),
        align_items: Some(convert_align_items(style.align_items)),
        flex_grow: style.flex_grow,
        flex_shrink,
        gap: Size {
            width: LengthPercentage::length(style.gap),
            height: LengthPercentage::length(style.gap),
        },
        padding: {
            let (pt, pr, pb, pl) = callout_padding_offsets(style);
            taffy::Rect {
                top: LengthPercentage::length(style.padding[0] + pt),
                right: LengthPercentage::length(style.padding[1] + pr),
                bottom: LengthPercentage::length(style.padding[2] + pb),
                left: LengthPercentage::length(style.padding[3] + pl),
            }
        },
        margin: taffy::Rect {
            top: LengthPercentageAuto::length(style.margin[0]),
            right: LengthPercentageAuto::length(style.margin[1]),
            bottom: LengthPercentageAuto::length(style.margin[2]),
            left: LengthPercentageAuto::length(style.margin[3]),
        },
        overflow: {
            let o = convert_overflow(style.overflow);
            taffy::Point { x: o, y: o }
        },
        ..Default::default()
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
        crate::api::Dimension::Px(px) => LengthPercentageAuto::length(px),
        crate::api::Dimension::Percent(p) => LengthPercentageAuto::percent(p / 100.0),
        crate::api::Dimension::Auto => LengthPercentageAuto::auto(),
    }
}

/// Converts Lumina Dimension to Taffy Dimension.
pub fn convert_dimension(dim: Dimension) -> taffy::Dimension {
    match dim {
        Dimension::Auto => taffy::Dimension::auto(),
        Dimension::Px(px) => taffy::Dimension::length(px),
        Dimension::Percent(p) => taffy::Dimension::percent(p / 100.0),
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

/// Returns extra padding (top, right, bottom, left) needed for a callout pointer.
///
/// When a style has a callout deferred shape, the pointer region is part of the
/// rendered polygon but should not contain content. This adds implicit padding
/// on the pointer's edge so content centers in the body, not body+pointer.
pub(super) fn callout_padding_offsets(style: &crate::api::Style) -> (f32, f32, f32, f32) {
    match style.deferred_shape {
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
    fn callout_adds_implicit_padding_on_pointer_edge() {
        use crate::api::{CalloutConfig, Edge};

        let style = crate::api::Style::new()
            .callout(CalloutConfig::new(Edge::Bottom).pointer_size(12.0, 8.0))
            .padding(4.0);

        let taffy_style = convert_style_to_taffy(&style, Overflow::Visible);

        // Top/left/right should be unchanged (4.0)
        assert_eq!(taffy_style.padding.top, LengthPercentage::length(4.0));
        assert_eq!(taffy_style.padding.left, LengthPercentage::length(4.0));
        assert_eq!(taffy_style.padding.right, LengthPercentage::length(4.0));
        // Bottom should include pointer height (4.0 + 8.0 = 12.0)
        assert_eq!(taffy_style.padding.bottom, LengthPercentage::length(12.0));
    }
}
