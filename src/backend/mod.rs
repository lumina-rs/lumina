//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling
//! - Render target management for multi-pass effects

pub mod buffers;
pub mod pipelines;
pub mod render_targets;

mod renderer;

pub use render_targets::{RenderTarget, RenderTargetManager};
pub use renderer::{RenderError, Renderer};
