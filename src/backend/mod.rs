//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling
//! - Render target management for multi-pass effects
//! - Headless rendering for testing
//!
//! # Platform Support
//!
//! - **Desktop**: Uses [`Renderer`] with winit window integration
//! - **Web/WASM**: Uses [`WebContext`] with HTML canvas integration

pub mod buffers;
pub mod headless;
pub mod pipelines;
pub mod readback;
pub mod render_targets;
pub mod textures;

mod renderer;

// Web-specific backend (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use headless::{HeadlessConfig, HeadlessContext, HeadlessError};
#[cfg(feature = "text")]
pub use headless::HeadlessTextRenderer;
pub use readback::TextureReadback;
pub use render_targets::{RenderTarget, RenderTargetManager};
pub use renderer::{PresentationMode, RenderError, Renderer};
pub use textures::{TextureError, TextureInfo, TextureManager};

// Web-specific exports (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub use web::{WebContext, WebError};
