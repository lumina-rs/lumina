//! Declarative styling for views.
//!
//! This module provides the styling system for Lumina's View API:
//!
//! - [`Style`] - The main style struct with layout, visual, and transform properties
//! - [`StyleOverride`] - Partial overrides for interactive states (hover, pressed, etc.)
//! - Layout enums: [`Display`], [`FlexDirection`], [`JustifyContent`], [`AlignItems`], [`AlignContent`], [`Dimension`], [`Position`]
//! - Grid types: [`GridTrack`], [`TrackBound`], [`RepeatCount`], [`GridPlacement`], [`GridAutoFlow`]
//! - Visual enums: [`BlendMode`], [`Overflow`], [`TextureId`]

mod enums;
mod grid;
mod resolved;
#[allow(clippy::module_inception)]
mod style;
mod style_override;

#[cfg(feature = "text")]
pub(crate) use enums::detect_first_strong_direction;
pub use enums::{
    AlignContent, AlignItems, BlendMode, BoxSizing, ContentFit, Dimension, Direction, Display,
    FlexDirection, ImageFit, JustifyContent, Overflow, Position, ResolvedDirection, TextureId,
};
pub use grid::{GridAutoFlow, GridPlacement, GridTrack, RepeatCount, TrackBound};
#[cfg(feature = "devtools")]
pub(crate) use resolved::Resolved;
pub(crate) use style::{Adjustments, VisualStyleSnapshot};
pub use style::{EdgeBorders, GridStyle, Style, StyleEffects};
pub use style_override::StyleOverride;
