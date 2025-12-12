//! Public user-facing API for building UIs.
//!
//! This module contains the core abstractions that users interact with:
//! - [`View`]: The fundamental building block of UI composition
//! - [`Style`]: Declarative styling for views
//! - [`Color`]: Color representation with HDR support
//! - [`TextureId`]: Reference to textures in the material system

mod color;
mod style;
mod view;

pub use color::Color;
pub use style::{AlignItems, Dimension, FlexDirection, JustifyContent, Style, TextureId};
pub use view::{View, ViewId};
