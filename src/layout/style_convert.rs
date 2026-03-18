//! Style conversion utilities for Taffy layout.
//!
//! This module provides functions to convert Lumina's style types to Taffy's style types.

use taffy::prelude::*;

use crate::api::{AlignItems, Dimension, FlexDirection, JustifyContent, Overflow, Position};

/// Converts a Lumina Style to a Taffy Style.
pub fn convert_style_to_taffy(style: &crate::api::Style) -> Style {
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
        flex_shrink: style.flex_shrink,
        gap: Size {
            width: LengthPercentage::length(style.gap),
            height: LengthPercentage::length(style.gap),
        },
        padding: taffy::Rect {
            top: LengthPercentage::length(style.padding[0]),
            right: LengthPercentage::length(style.padding[1]),
            bottom: LengthPercentage::length(style.padding[2]),
            left: LengthPercentage::length(style.padding[3]),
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
        JustifyContent::Start => taffy::JustifyContent::Start,
        JustifyContent::End => taffy::JustifyContent::End,
        JustifyContent::Center => taffy::JustifyContent::Center,
        JustifyContent::SpaceBetween => taffy::JustifyContent::SpaceBetween,
        JustifyContent::SpaceAround => taffy::JustifyContent::SpaceAround,
        JustifyContent::SpaceEvenly => taffy::JustifyContent::SpaceEvenly,
    }
}

/// Converts Lumina AlignItems to Taffy AlignItems.
pub fn convert_align_items(ai: AlignItems) -> taffy::AlignItems {
    match ai {
        AlignItems::Stretch => taffy::AlignItems::Stretch,
        AlignItems::Start => taffy::AlignItems::Start,
        AlignItems::End => taffy::AlignItems::End,
        AlignItems::Center => taffy::AlignItems::Center,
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
        assert_eq!(convert_overflow(Overflow::Visible), taffy::Overflow::Visible);
        assert_eq!(convert_overflow(Overflow::Hidden), taffy::Overflow::Hidden);
        assert_eq!(convert_overflow(Overflow::Scroll), taffy::Overflow::Scroll);
    }

    #[test]
    fn convert_style_includes_overflow() {
        let style = crate::api::Style::new().overflow(Overflow::Scroll);
        let taffy_style = convert_style_to_taffy(&style);
        assert_eq!(taffy_style.overflow.x, taffy::Overflow::Scroll);
        assert_eq!(taffy_style.overflow.y, taffy::Overflow::Scroll);
    }

    #[test]
    fn convert_style_default_overflow_is_visible() {
        let style = crate::api::Style::new();
        let taffy_style = convert_style_to_taffy(&style);
        assert_eq!(taffy_style.overflow.x, taffy::Overflow::Visible);
        assert_eq!(taffy_style.overflow.y, taffy::Overflow::Visible);
    }
}
