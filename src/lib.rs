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
//! - **Foreign Texture Compositing**: Embed content from external GPU renderers
//!   (web engines, terminals, game viewports) via shared `wgpu::Device` — zero-copy
//!   compositing with a single draw call per viewport

#![warn(missing_docs)]
#![warn(clippy::all)]
#![cfg_attr(not(test), deny(clippy::unwrap_used))]
#![cfg_attr(not(test), deny(clippy::expect_used))]
#![cfg_attr(not(test), deny(clippy::panic))]

// Core modules (always available)
pub mod api;
/// Native, occlusion-aware event-loop runner ([`app_loop::AppLoop`]).
///
/// Web apps use [`web::LuminaApp`] instead — the browser drives rendering
/// via `requestAnimationFrame`, not a winit event loop.
#[cfg(not(target_arch = "wasm32"))]
pub mod app_loop;
pub mod backend;
pub mod compositor;
pub mod engine;
pub(crate) mod hash;
pub mod layout;
pub mod math;
pub mod memory;
pub mod ripple;

// Accessibility: declarative types (Role, attrs) are always available so
// widgets can state their semantics unconditionally; the `a11y` feature gates
// the AccessKit backend that consumes them.
pub mod a11y;

// Text rendering module (requires text feature)
#[cfg(feature = "text")]
pub mod text;

// Pure logic extracted from web module (testable on all platforms).
// Items are consumed by web/bridge.rs on wasm32 but appear unused on native.
#[allow(dead_code)]
pub(crate) mod web_interop;

// Web-specific module (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub mod web;

// Platform integration module
// Always available: provides ColorScheme and winit helpers needed by Renderer.
// Feature-gated sub-modules: desktop (file dialogs, tray, etc.), DRM/KMS.
pub mod platform;

// Developer tooling module (requires devtools feature)
#[cfg(feature = "devtools")]
pub mod tools;

// Test utilities (available in tests and with testing feature)
#[cfg(any(test, feature = "testing"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub mod testing;

// Accessibility re-exports (requires a11y feature)
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
pub use a11y::AccessibilityBridge;
#[cfg(feature = "a11y")]
pub use a11y::AccessibilityTreeBuilder;
pub use a11y::{AccessibilityAttrs, Live, Role};

// Core API re-exports (always available)
pub use api::{
    AlignItems,
    BlendMode,
    BlurRamp,
    CALLOUT_POINTER_HEIGHT_MIN,
    CALLOUT_POINTER_WIDTH_MIN,
    CALLOUT_POSITION_MAX,
    CALLOUT_POSITION_MIN,
    CLASSIC_STAR_RATIO,
    // Shape primitives
    CalloutConfig,
    CapStyle,
    // Text content types
    CaretInfo,
    ChildAnimation,
    Color,
    ColorMatrix,
    Computed,
    ContinuousAnimation,
    CursorStyle,
    DEFAULT_DRAG_THRESHOLD,
    DEFAULT_FONT_SIZE,
    DEFAULT_LINE_HEIGHT_RATIO,
    DEFAULT_PAN_EDGE_WIDTH,
    DeferredShape,
    Dimension,
    Display,
    DisplayConfig,
    DragConfig,
    DragData,
    DragEffect,
    DragEvent,
    DragSource,
    DragState,
    DropResult,
    DropTarget,
    Edge,
    Effect,
    Event,
    EventFilterHandler,
    EventHandlers,
    EventResult,
    ExitMode,
    FileDropHandler,
    FileDropState,
    Filter,
    FilterChain,
    FilterResult,
    FilterSegment,
    FlexDirection,
    FontFeature,
    FontFeatures,
    FontStyle,
    FontWeight,
    ForeignComposite,
    ForeignTextureError,
    ForeignTextureId,
    GesturePhase,
    GridAutoFlow,
    GridPlacement,
    GridTrack,
    ImageFit,
    // IME (Input Method Editor) types
    ImeAction,
    ImeContentKind,
    ImeContentType,
    ImeEvent,
    ImeHandler,
    ImeState,
    ImeSurroundingText,
    InteractionState,
    InteractiveStyles,
    JoinStyle,
    JustifyContent,
    Key,
    KeyEvent,
    MAX_POLYGON_VERTICES,
    MagnifyEvent,
    MagnifyHandler,
    Modifier,
    Modifiers,
    MotionPreference,
    // Quad (direct GPU rendering with fluent API)
    OUTLINE_Z_LIFT,
    Overflow,
    PanAxis,
    PanEdge,
    PanGesture,
    PanPhase,
    PerspectiveCamera,
    PointerEvent,
    PointerEventKind,
    PointerType,
    Position,
    PreeditStyle,
    Quad,
    RasterImageSource,
    RepeatCount,
    RichText,
    Rotation3D,
    ScrollEvent,
    ScrollKeyframes,
    ScrollPhase,
    ScrollSource,
    ScrollTimeline,
    SelectionInfo,
    Shape,
    ShapeError,
    SharedViewPool,
    Shortcut,
    ShortcutRegistry,
    Signal,
    SignalId,
    SpanStyle,
    StateTransitions,
    StrokePattern,
    Style,
    StyleOverride,
    SvgImageSource,
    TextAlign,
    TextBody,
    TextContent,
    TextDecoration,
    TextEditInfo,
    // Text editing interaction
    TextEditInteraction,
    TextOutline,
    TextOverflow,
    TextShadow,
    TextSpan,
    TextValign,
    TextureId,
    TimelineAxis,
    TimelineGeometry,
    TimelineKind,
    TrackBound,
    Transition,
    TransitionContent,
    TriangleDirection,
    VibrantTextConfig,
    View,
    ViewId,
    ViewPool,
    ViewPoolMetrics,
    ViewRange,
    ViewTransition,
    batch,
    effect,
    line_boundary_at,
    memo,
    srgb_u8_to_linear,
    word_boundary_at,
};
// Design tokens
pub use api::{
    Density, DesignTokens, MotionProfile, Radius, RadiusScale, Space, SpacingScale, TextDensity,
    TextMetrics, TextTier, TextTierStyle, TextWeightRole, TypeRamp, TypeScale,
    font_weight_from_u16,
};

// Backend re-exports - buffer types
pub use backend::buffers::{CompactInstance, InstanceStyle, QuadInstance, RenderLayer};
// Backend re-exports - style buffer (Phase 15: style-indexed instancing)
#[cfg(feature = "text")]
pub use backend::buffers::{StyledTextInstance, TextInstance};
pub use backend::{StyleBuffer, StyleError};

// Backend re-exports - pipelines
#[cfg(feature = "text")]
pub use backend::pipelines::{StyledTextPipeline, TextPipeline, TextUniforms};

// Backend re-exports - core types
pub use backend::image_dimensions;
#[cfg(feature = "svg")]
pub use backend::rasterize_svg_to_straight_alpha;
pub use backend::{
    Frame, HeadlessAdapter, HeadlessConfig, HeadlessContext, HeadlessError, Mipmaps,
    PresentationMode, RedrawWaker, Renderer, RendererConfig, Screenshot, ScreenshotError,
    TextureError, TextureInfo, TextureManager, TextureOptions,
};
// Backend re-exports - advanced texture types
pub use backend::{CompressedFormat, StreamingTexture, TextureArray, TextureStagingBuffer};
// Backend re-exports - material system
pub use backend::{
    DisplacementShape, GlassVariant, LightingMode, Material, MaterialBuffer, MaterialCache,
    MaterialError, QuadMaterial, Shadow, ShadowMode, SurfaceEffect,
};
// Backend re-exports - polygon buffer
pub use backend::{PolygonBuffer, PolygonData, PolygonError};
// Backend re-exports - gradient system
pub use backend::{
    ColorSpace, Gradient, GradientBuffer, GradientDefinition, GradientError, GradientTile,
    GradientType, MAX_GRADIENT_STOPS,
};
// Backend re-exports - compositing/filter color space
pub use backend::BlendSpace;
// Platform trait re-exports (requires platform-trait feature)
#[cfg(feature = "platform-trait")]
pub use backend::{PlatformBackend, PlatformError, PlatformEvent, PlatformKey, PlatformModifiers};

// Memory utilities re-exports (always available)
pub use memory::{
    BufferFullError, FrameAllocation, FrameAllocator, ObjectPool, PoolHandle, StaticQuadBuffer,
};

// Web-specific re-exports (only on wasm32)
#[cfg(target_arch = "wasm32")]
pub use a11y::{
    DomFocusOwner, WebA11yError, WebA11yResult, WebAccessibilityBridge, live_to_aria_string,
    role_to_aria_string,
};
#[cfg(target_arch = "wasm32")]
pub use backend::{WebContext, WebError};
#[cfg(target_arch = "wasm32")]
pub use web::{
    BoolSignal, LuminaApp, NumberSignal, StringSignal, WebColorScheme, WebMotionPreference,
    WebPreferences, cancel_animation_frame, now, request_animation_frame,
};

// Compositor re-exports (always available)
#[cfg(feature = "debug-overlay")]
pub use compositor::DebugOverlayMode;
pub use compositor::{
    AdaptiveVibrancyConfig, AutoBackdropRequest, BackdropConfig, BackdropRegion, BackdropRequest,
    BlurAlgorithm, CapturePhase, ClipShape, Compositor, CompositorBuilder, CompositorError,
    FeedbackConfig, FrameCapture, FrameCaptureCallback, FrameCaptureTracker, OverlayCompositor,
    OverlayConfig, QuadUploadSummary, RenderRequest, RenderStats, TextUploadSummary,
    VibrancyBlendMode, WarpMode,
};
pub use compositor::{
    CpuSpan, FrameProfile, FrameSnapshot, ProfileHistory, ProfileSummary, Profiler, RollingStat,
};
#[cfg(feature = "gpu-profiler")]
pub use compositor::{GpuFrameTiming, GpuPassTiming, GpuTimestamps};
#[cfg(feature = "text")]
pub use compositor::{TextBuilder, TextHitCache};

// Pipeline pre-warming (always available)
pub use backend::pipelines::{Pipeline, PipelineSet, PipelineSetBuilder};

// HDR types (requires hdr feature)
#[cfg(feature = "hdr")]
pub use api::{BloomConfig, DisplayEncoding, DisplayTarget, HdrConfig, ToneMapOperator};

// Engine re-exports (always available)
pub use engine::{
    ActivityState, CursorPosition, DamageRegion, DamageTracker, DecideInputs, Engine, FramePacer,
    InterpolatedQuad, InterpolatedState, LateUniforms, Pace, QuadState,
};

// Layout re-exports (always available)
pub use layout::{
    AlphaMaskRegion, Backdrop, ClipRegion, ClippedQuadGroup, DECELERATION_FAST,
    DECELERATION_NORMAL, DEFAULT_RELEASE_THRESHOLD, DISMISS_THRESHOLD, FLING_DECISIVE,
    FocusDirection, FocusState, ForeignViewport, INPUT_GRACE_PERIOD, InteractionContext,
    InteractiveDismiss, LayerTransform, Layout, LayoutError, MAX_MOMENTUM_VELOCITY, NavDirection,
    NodeTransform, OverlayLayer, OverlayResolver, OverscrollMode, PositionedText,
    RUBBER_BAND_COEFFICIENT, RasterImageRequest, Rect, RenderTransform,
    SCREEN_TRANSITION_LAYER_SPAN, SCREEN_TRANSITION_Z, ScreenRole, ScreenTransition,
    ScreenTransitionResolution, ScreenTransitionStyle, Scroller, SvgImageRequest, TextMeasurer,
    TimerHandle, TransitionState, VELOCITY_THRESHOLD, VELOCITY_WINDOW, ViewAnimationState,
    ViewTree,
};

// Ripple re-exports (always available)
pub use ripple::{RevealState, RippleInstance, ViewRipples};

// Math re-exports (always available)
pub use math::{
    AnimationCallbacks, AnimationEvent, AnimationSignal, WithCallbacks, animation_signal,
};
pub use math::{CubicBezier, TimedAnimation, TimingFunction, lerp_with_timing};
pub use math::{Interpolate, Keyframe, KeyframeAnimation, RepeatMode, keyframes};
pub use math::{distance_scale, world_to_screen};

// Text re-exports (requires text feature)
#[cfg(feature = "text")]
pub use text::{AtlasStats, GlyphAtlas, TextField, TextRenderer, TextStyle, TextTransform};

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
    ConnectorHandle, ConnectorInfo, CrtcHandle, DisplayConfig as DrmDisplayConfig, DrmDevice,
    DrmError, DrmPresenter, DumbBuffer, InputError, InputEvent, InputProcessor, ModeInfo,
    TouchGesture, TouchState,
};

#[cfg(all(target_os = "linux", feature = "platform-gbm"))]
pub use platform::GbmBuffer;

// ColorScheme is always available (Renderer needs it on all platforms)
pub use platform::ColorScheme;

// Desktop integration re-exports (non-WASM with desktop feature)
#[cfg(all(not(target_arch = "wasm32"), feature = "clipboard"))]
pub use platform::{Clipboard, ClipboardError, ClipboardImage};
#[cfg(all(not(target_arch = "wasm32"), feature = "desktop"))]
pub use platform::{
    FileDialog, FileDialogConfig, FileFilter, SystemPreferences, SystemTray, TrayConfig, TrayError,
    TrayMenuEntry, TrayMenuItem,
};

// Developer tooling re-exports (requires devtools feature)
#[cfg(feature = "devtools")]
pub use tools::{
    ColorPalette, HotReloadError, HotReloader, Inspector, InspectorConfig, InspectorData,
    MAX_SPRINGS, PhysicsFrame, PhysicsRecorder, RecorderConfig, RecordingExport, SpringInfo,
    SpringSnapshot, StyleCache, StyleDef, ThemeFile, TimelineConfig, TimelineHit, TimelineOverlay,
};

// Testing utilities re-exports (requires testing feature)
#[cfg(feature = "testing")]
pub use testing::{ComparisonResult, GoldenTest, GoldenTestError, HeadlessTestHarness};

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
