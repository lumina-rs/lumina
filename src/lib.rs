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

// Platform integration module
// Available when:
// - Linux with platform-drm feature (DRM/KMS + evdev + optional desktop)
// - Linux with desktop feature but no platform-drm (desktop only)
// - Non-Linux, non-WASM with desktop feature (desktop only)
#[cfg(any(
    all(target_os = "linux", feature = "platform-drm"),
    all(target_os = "linux", not(feature = "platform-drm"), feature = "desktop"),
    all(not(target_os = "linux"), not(target_arch = "wasm32"), feature = "desktop")
))]
pub mod platform;

// Developer tooling module (requires dev-tools feature)
#[cfg(feature = "dev-tools")]
pub mod tools;

// Test utilities (available in tests and with testing feature)
#[cfg(any(test, feature = "testing"))]
pub mod testing;

pub use a11y::{AccessibilityAttrs, AccessibilityTreeBuilder, Live, Role};
pub use api::{
    batch, effect, memo, AlignItems, BlendMode, Color, Computed, Dimension, DisplayConfig,
    DragDropHandler, DragState, Effect, EventHandlers, EventResult, FlexDirection, JustifyContent,
    Key, KeyEvent, Modifier, Modifiers, PointerEvent, PointerEventKind, PointerType, Position,
    ScrollEvent, Shortcut, ShortcutRegistry, Signal, SignalId, Style, TextureId, View, ViewId,
};
pub use backend::buffers::{QuadInstance, StyledTextInstance, TextInstance};
pub use backend::pipelines::{StyledTextPipeline, TextPipeline, TextUniforms};
pub use backend::{
    HeadlessConfig, HeadlessContext, HeadlessError, HeadlessTextRenderer, PresentationMode,
    Renderer, TextureError, TextureManager,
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
pub use compositor::{BackdropConfig, Compositor, CompositorError, OverlayCompositor, OverlayConfig};
pub use engine::{DamageRegion, DamageTracker, Engine, InterpolatedQuad, InterpolatedState, QuadState};
pub use layout::{FocusState, Layout, LayoutError, Rect, ViewTree};
pub use math::{distance_scale, world_to_screen};
pub use text::{GlyphAtlas, TextRenderer, TextStyle, TextTransform};

// SDF text re-exports (requires text-sdf feature)
#[cfg(feature = "text-sdf")]
pub use backend::buffers::SdfTextInstance;
#[cfg(feature = "text-sdf")]
pub use backend::pipelines::{SdfTextPipeline, SdfTextUniforms};
#[cfg(feature = "text-sdf")]
pub use text::{
    GeneratedSdfGlyph, SdfAtlas, SdfCacheKey, SdfGenerator, SdfGeneratorConfig, SdfGlyphLocation,
    SdfGlyphMetrics, SdfGlyphUv,
};

// Platform integration re-exports (Linux DRM/KMS only)
#[cfg(all(target_os = "linux", feature = "platform-drm"))]
pub use platform::{
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig as DrmDisplayConfig,
    DrmDevice, DrmError, DumbBuffer, InputError, InputEvent, InputProcessor,
    ModeInfo, TouchGesture, TouchState,
};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use platform::GbmBuffer;

// Desktop integration re-exports (non-WASM with desktop feature)
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use platform::{
    AppMenuBar, Clipboard, ClipboardError, ClipboardImage, FileDialog, FileDialogConfig,
    FileFilter, MenuEntry, MenuError, MenuItemDef, SubmenuDef, SystemTray, TrayConfig, TrayError,
    TrayMenuEntry, TrayMenuItem,
};

// Developer tooling re-exports (requires dev-tools feature)
#[cfg(feature = "dev-tools")]
pub use tools::{
    ColorPalette, HotReloadError, HotReloader, Inspector, InspectorConfig, InspectorData,
    PhysicsFrame, PhysicsRecorder, RecorderConfig, RecordingExport, SpringInfo, SpringSnapshot,
    StyleCache, StyleDef, ThemeFile, TimelineConfig, TimelineHit, TimelineOverlay, MAX_SPRINGS,
};

// Testing utilities re-exports (requires testing feature)
#[cfg(feature = "testing")]
pub use testing::{ComparisonResult, GoldenTest, GoldenTestError, HeadlessTestHarness};

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
