//! # Lumina
//!
//! A high-performance, pure Rust UI compositor for the post-C++ era.
//!
//! Lumina provides a type-safe, memory-safe, and highly performant UI rendering
//! foundation built on modern graphics APIs through `wgpu`.
//!
//! ## Features
//!
//! - **Performance**: Targets 120fps+ on 4K/High-DPI displays with instance batching
//!   and efficient GPU utilization
//! - **Visual Effects**: Supports complex effects like real-time blur, SDF shadows,
//!   and layered compositing
//! - **Portability**: Desktop (Vulkan/Metal/DX12), Web (WebGL2/WebGPU), and
//!   embedded game engine overlays
//! - **Future Proofing**: Built on Signed Distance Fields for infinite resolution
//!   scaling and Ray Tracing compatibility

#![warn(missing_docs)]
#![warn(clippy::all)]
#![deny(unsafe_code)]

pub mod a11y;
pub mod api;
pub mod backend;
pub mod compositor;
pub mod engine;
pub mod layout;
pub mod math;
pub mod text;

// Web-specific module (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub mod web;

// Platform integration module (DRM/KMS, evdev input)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub mod platform;

// Test utilities (only available in tests)
#[cfg(test)]
pub mod testing;

pub use a11y::{AccessibilityAttrs, AccessibilityTreeBuilder, Live, Role};
pub use api::{
    batch, effect, memo, AlignItems, BlendMode, Color, Computed, Dimension, DisplayConfig, Effect,
    FlexDirection, JustifyContent, Signal, SignalId, Style, TextureId, View, ViewId,
};
pub use backend::buffers::{QuadInstance, StyledTextInstance, TextInstance};
pub use backend::pipelines::{StyledTextPipeline, TextPipeline, TextUniforms};
pub use backend::{
    HeadlessConfig, HeadlessContext, HeadlessError, PresentationMode, Renderer, TextureError,
    TextureManager,
};

// Web-specific re-exports (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub use backend::{WebContext, WebError};
#[cfg(target_arch = "wasm32")]
pub use a11y::{
    live_to_aria_string, role_to_aria_string, WebA11yError, WebA11yResult, WebAccessibilityBridge,
};
#[cfg(target_arch = "wasm32")]
pub use web::{
    cancel_animation_frame, now, request_animation_frame, BoolSignal, LuminaApp, NumberSignal,
    StringSignal,
};
pub use compositor::{Compositor, CompositorError, GlassConfig};
pub use engine::{DamageRegion, DamageTracker, Engine, InterpolatedQuad, InterpolatedState, QuadState};
pub use layout::{Layout, LayoutError, ViewTree};
pub use text::{GlyphAtlas, TextRenderer, TextStyle, TextTransform};

// Platform integration re-exports (Linux DRM/KMS only)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use platform::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig as DrmDisplayConfig,
    DrmDevice, DrmError, DumbBuffer, InputError, InputEvent, InputProcessor,
    ModeInfo, TouchGesture, TouchState,
};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use platform::GbmBuffer;

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
