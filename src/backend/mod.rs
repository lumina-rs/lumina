//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling

pub mod buffers;
pub mod pipelines;

mod renderer;

pub use renderer::{RenderError, Renderer};
