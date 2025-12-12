//! Public user-facing API for building UIs.
//!
//! This module contains the core abstractions that users interact with:
//! - [`View`]: The fundamental building block of UI composition
//! - [`Style`]: Declarative styling for views
//! - [`Color`]: Color representation with HDR support
//! - [`TextureId`]: Reference to textures in the material system
//! - [`Signal`], [`Effect`], [`Computed`]: Reactive state management
//! - [`DisplayConfig`]: HiDPI display configuration and coordinate conversion

mod color;
mod display;
mod state;
mod style;
mod view;

pub use color::Color;
pub use display::DisplayConfig;
pub use state::{batch, effect, memo, Computed, Effect, Signal, SignalId};
pub use style::{AlignItems, BlendMode, Dimension, FlexDirection, JustifyContent, Style, TextureId};
pub use view::{View, ViewId};
