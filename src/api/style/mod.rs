//! Declarative styling for views.
//!
//! This module provides the styling system for Lumina's View API:
//!
//! - [`Style`] - The main style struct with layout, visual, and transform properties
//! - [`StyleOverride`] - Partial overrides for interactive states (hover, pressed, etc.)
//! - Layout enums: [`FlexDirection`], [`JustifyContent`], [`AlignItems`], [`Dimension`], [`Position`]
//! - Visual enums: [`BlendMode`], [`Overflow`], [`TextureId`]

mod enums;
#[allow(clippy::module_inception)]
mod style;
mod style_override;

pub use enums::{
    AlignItems, BlendMode, Dimension, FlexDirection, ImageFit, ImageFitTransform, JustifyContent,
    Overflow, Position, TextureId,
};
pub use style::Style;
pub use style_override::StyleOverride;
