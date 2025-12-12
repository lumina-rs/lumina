//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling
//! - Render target management for multi-pass effects
//! - Headless rendering for testing

pub mod buffers;
pub mod headless;
pub mod pipelines;
pub mod readback;
pub mod render_targets;
pub mod textures;

mod renderer;

pub use headless::{HeadlessConfig, HeadlessContext, HeadlessError};
pub use readback::TextureReadback;
pub use render_targets::{RenderTarget, RenderTargetManager};
pub use renderer::{PresentationMode, RenderError, Renderer};
pub use textures::{TextureError, TextureManager};
