//! WGPU backend management.
//!
//! This module handles all GPU-related operations:
//! - Device and surface initialization
//! - Render pipeline management
//! - Buffer and texture handling
//! - Render target management for multi-pass effects
//! - Headless rendering for testing
//! - Late-latching cursor input for low-latency rendering
//!
//! # Platform Support
//!
//! - **Desktop**: Uses [`Renderer`] with winit window integration
//! - **Web/WASM**: Uses [`WebContext`] with HTML canvas integration
//! - **Custom platforms**: Implement [`PlatformBackend`] trait (requires `platform-trait` feature)

pub mod blue_noise;
pub mod buffers;
pub mod cursors;
pub mod gradients;
pub mod headless;
pub mod materials;
pub mod pipelines;
pub mod polygon_buffer;
pub mod readback;
pub mod render_targets;
pub mod textures;

mod renderer;

// Platform backend trait for external integrations
#[cfg(feature = "platform-trait")]
pub mod platform_trait;

// Web-specific backend (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub mod web;

pub use cursors::{CursorPosition, LateUniforms};
pub use headless::{HeadlessConfig, HeadlessContext, HeadlessError};
#[cfg(feature = "text")]
pub use headless::HeadlessTextRenderer;
pub use readback::{ReadbackError, TextureReadback};
pub use render_targets::{
    DepthStencilBuffer, DepthStencilMode, DepthStencilModeError, RenderTarget, RenderTargetManager, TexturePool,
};
pub use renderer::{Frame, PresentationMode, RenderError, Renderer};
pub use textures::{
    CompressedFormat, StreamingTexture, TextureArray, TextureError, TextureInfo, TextureManager,
    TextureOptions, TextureStagingBuffer,
};
pub use materials::{DisplacementShape, LightingMode, Material, MaterialBuffer, MaterialCache, MaterialError, QuadMaterial, SurfaceEffect};
pub use polygon_buffer::{PolygonBuffer, PolygonData, PolygonError};
pub use gradients::{
    ColorSpace, Gradient, GradientBuffer, GradientDefinition, GradientError, GradientTile,
    GradientType, MAX_GRADIENT_STOPS,
};

// Web-specific exports (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub use web::{WebContext, WebError};

// Platform trait exports (requires platform-trait feature)
#[cfg(feature = "platform-trait")]
pub use platform_trait::{
    PlatformBackend, PlatformError, PlatformEvent, PlatformKey, PlatformModifiers,
};
