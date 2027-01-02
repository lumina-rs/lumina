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

// Core modules (always available)
pub mod api;
#[cfg(not(target_arch = "wasm32"))]
pub mod app_loop;
pub mod backend;
#[cfg(any(feature = "text", feature = "svg", feature = "raster-images"))]
pub(crate) mod cache_budget;
pub mod clipboard;
pub mod compositor;
pub mod continuity;
pub mod engine;
pub(crate) mod hash;
pub mod layout;
pub mod math;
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

// Pure-Rust vector PDF export (requires pdf feature)
#[cfg(feature = "pdf")]
pub mod pdf;

// Platform integration module
// Always available: winit helpers and the system preference readers the
// Renderer needs. Feature-gated sub-modules: desktop (file dialogs, tray,
// etc.), DRM/KMS.
pub mod platform;

// Developer tooling module (requires devtools feature)
#[cfg(feature = "devtools")]
pub mod tools;

// Test utilities (available in tests and with testing feature)
#[cfg(any(test, feature = "testing"))]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[doc(hidden)]
pub mod testing;

// Accessibility re-exports (requires a11y feature)
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
pub use a11y::AccessibilityBridge;
pub use a11y::{AccessibilityAttrs, Live, Role};

// Core API re-exports (always available)
pub use api::{
    AlignContent,
    AlignItems,
    BackfaceVisibility,
    BlendMode,
    BlurRamp,
    BoxSizing,
    CALLOUT_POINTER_HEIGHT_MIN,
    CALLOUT_POINTER_WIDTH_MIN,
    CALLOUT_POSITION_MAX,
    CALLOUT_POSITION_MIN,
    CLASSIC_STAR_RATIO,
    // Shape primitives
    CalloutConfig,
    CanvasContext,
    CanvasFormat,
    CapStyle,
    // Text content types
    CaretInfo,
    ChildAnimation,
    Color,
    ColorGamut,
    ColorMatrix,
    CommandHandler,
    Computed,
    ContentFit,
    ContinuousAnimation,
    CursorStyle,
    DEFAULT_DRAG_THRESHOLD,
    DEFAULT_PAN_EDGE_WIDTH,
    DeferredShape,
    Dimension,
    Direction,
    Display,
    DisplayConfig,
    DragConfig,
    DragData,
    DragOperation,
    DragSource,
    DragState,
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
    FillRule,
    Filter,
    FilterChain,
    FilterResult,
    FilterSegment,
    FlexDirection,
    FlexWrap,
    FontFeature,
    FontFeatures,
    FontStyle,
    FontVariation,
    FontVariations,
    FontWeight,
    ForeignTextureError,
    ForeignTextureId,
    GesturePhase,
    GpuCanvas,
    GpuCanvasId,
    GridAutoFlow,
    GridPlacement,
    GridTrack,
    ImageFit,
    // IME (Input Method Editor) types
    ImeAction,
    ImeContentKind,
    ImeContentType,
    ImeEvent,
    ImeFieldIdentity,
    ImeHandler,
    ImeState,
    ImeSurroundingText,
    InteractionState,
    InteractionStateSet,
    InteractiveStyles,
    JoinStyle,
    JustifyContent,
    Key,
    KeyEvent,
    LinkedSignal,
    MAX_MASK_BLUR_RADIUS,
    MAX_STENCIL_MASK_DEPTH,
    MacosTitlebarStyle,
    MacosUtilityWindow,
    MacosVibrancy,
    MacosVibrancyMaterial,
    MacosVibrancyState,
    MacosWindowChrome,
    MacosWindowLevel,
    MagnifyEvent,
    MagnifyHandler,
    MaskFit,
    MaskMode,
    Modifier,
    Modifiers,
    MotionPreference,
    Notification,
    NotificationError,
    // Quad (direct GPU rendering with fluent API)
    OUTLINE_Z_LIFT,
    OptionField,
    OutboundDragItem,
    OutboundDragPayload,
    Overflow,
    Owner,
    PATH_MAX_SEGMENTS,
    POLYLINE_MITER_LIMIT,
    PanAxis,
    PanEdge,
    PanGesture,
    PanPhase,
    PathError,
    PathMode,
    PathSegment,
    PathStroke,
    PerspectiveCamera,
    PointerEvent,
    PointerEventKind,
    PointerType,
    PolygonShape,
    PolylineShape,
    Position,
    PreeditStyle,
    Quad,
    RepeatCount,
    ResolvedDirection,
    Resource,
    ResourceState,
    RichClipboardPayload,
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
    SpellChecker,
    SpellRange,
    StandardCommand,
    StateTransitions,
    Store,
    StoreField,
    StorePath,
    StrokePattern,
    Style,
    StyleOverride,
    StyledSpan,
    TextAlign,
    TextBody,
    TextContent,
    TextDecoration,
    TextEditInfo,
    // Text editing interaction
    TextEditInteraction,
    TextMetricOverrides,
    TextOutline,
    TextOverflow,
    TextShadow,
    TextSpan,
    TextValign,
    TextureId,
    TextureMaskConfig,
    TimelineAxis,
    TimelineGeometry,
    TimelineKind,
    TrackBound,
    TransformStyle,
    Transition,
    TransitionContent,
    TriangleDirection,
    UnderlineStyle,
    VariationTag,
    VectorPath,
    VectorPathBuilder,
    VibrantTextConfig,
    View,
    ViewId,
    ViewMaskConfig,
    ViewPool,
    ViewPoolMetrics,
    ViewRange,
    ViewTransition,
    batch,
    create_root,
    drain_async_tasks,
    effect,
    line_boundary_at,
    linked_signal,
    memo,
    on_cleanup,
    send_notification,
    srgb_u8_to_linear,
    untrack,
    word_boundary_at,
};
#[cfg(not(target_arch = "wasm32"))]
pub use api::{BoxFuture, set_task_spawner, set_task_waker};
// The user's display preferences
pub use api::{
    ColorScheme, ContrastPreference, MAX_TEXT_SCALE, MIN_TEXT_SCALE, PreferenceOverrides,
    SystemPreferences, TransparencyPreference,
};
// Design tokens
pub use api::{
    Density, DesignTokens, MotionProfile, Radius, RadiusScale, Space, SpacingScale, TextDensity,
    TextMetrics, TextTier, TextTierStyle, TextWeightRole, TypeRamp, TypeScale,
    font_weight_from_u16,
};

// Procedural derive macros (e.g. `#[derive(Store)]`).
// Note: in Rust, a derive macro and a struct of the same name live in separate
// namespaces (macro vs type), so `use lumina::Store;` imports both!
#[cfg(feature = "macros")]
pub use lumina_macros::Store;

// Backend re-exports - buffer types
pub use backend::buffers::{QuadInstance, RenderLayer};
#[cfg(feature = "text")]
pub use backend::buffers::{StyledTextInstance, TextInstance};

// Backend re-exports - core types
#[cfg(feature = "raster-images")]
pub use backend::image_dimensions;
#[cfg(feature = "svg")]
pub use backend::rasterize_svg_to_straight_alpha;
pub use backend::{
    Frame, HeadlessAdapter, HeadlessConfig, HeadlessContext, HeadlessError, HeadlessFrame, Mipmaps,
    PlatformBackend, PlatformCapabilities, PlatformError, PlatformOutputReport, PresentationMode,
    RedrawWaker, Renderer, RendererConfig, Screenshot, ScreenshotError, TextureError, TextureInfo,
    TextureManager, TextureOptions,
};
// Backend re-exports - advanced texture types
pub use backend::{CompressedFormat, StreamingTexture, TextureArray, TextureStagingBuffer};
// Backend re-exports - material system
pub use backend::{
    DisplacementShape, GlassVariant, LightingMode, Material, MaterialBorder, MaterialCache,
    MaterialConfig, MaterialError, MaterialGradient, MaterialGradientKind, QuadMaterial, Shadow,
    ShadowMode, SurfaceEffect,
};
// Backend re-exports - polygon buffer
pub use backend::{DeviceLimit, OverDeviceLimit, PolygonBuffer, PolygonData, PolygonError};
// Backend re-exports - gradient system
pub use backend::{
    ColorSpace, Gradient, GradientBuffer, GradientDefinition, GradientError, GradientStop,
    GradientTile, GradientType,
};
// Backend re-exports - compositing/filter color space
pub use backend::BlendSpace;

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
    BoolSignal, LuminaApp, NumberSignal, StringSignal, cancel_animation_frame, now,
    request_animation_frame,
};

// Compositor re-exports (always available)
#[cfg(feature = "debug-overlay")]
pub use compositor::DebugOverlayMode;
pub use compositor::profiler::overlay as profiler_overlay;
pub use compositor::{
    AdaptiveVibrancyConfig, BackdropConfig, BlurAlgorithm, CapturePhase, Compositor,
    CompositorBuilder, CompositorError, Degraded, Dropped, FeedbackConfig, FidelityReport,
    FrameCapture, FrameCaptureCallback, FrameCaptureTracker, OverlayConfig, QuadUploadSummary,
    RenderRequest, RenderStats, SharedFrameBatch, SharedGpuResources, SharedGpuResourcesBuilder,
    SharedGpuResourcesStats, TextUploadSummary, VibrancyBlendMode, WarpMode,
};
pub use compositor::{
    CpuSpan, FrameProfile, FrameSnapshot, ProfileHistory, ProfileSummary, Profiler, RollingStat,
};
#[cfg(feature = "gpu-profiler")]
pub use compositor::{GpuFrameTiming, GpuPassTiming, GpuTimestamps, GpuTimestampsError};
#[cfg(feature = "text")]
pub use compositor::{TextBuilder, TextHitCache};

// Pipeline pre-warming (always available)
pub use backend::pipelines::{Pipeline, PipelineSet, PipelineSetBuilder};

// HDR types (requires hdr feature)
#[cfg(feature = "hdr")]
pub use api::{BloomConfig, DisplayEncoding, DisplayTarget, HdrConfig, ToneMapOperator};

// Engine re-exports (always available)
pub use engine::{
    ActivityState, CursorPosition, DamageRegion, DamageStats, DamageTracker, DecideInputs, Engine,
    FramePacer, InterpolatedQuad, InterpolatedState, LateUniforms, Pace, QuadState,
    TRACE_FRAME_SPAN_NAME, trace_frame_span,
};

#[cfg(feature = "raster-images")]
pub use api::RasterImageSource;
#[cfg(feature = "svg")]
pub use api::SvgImageSource;
pub use backend::textures::{AnimatedFrame, AnimatedImageData, AnimatedTextureInfo, LoopMode};
#[cfg(feature = "raster-images")]
pub use backend::textures::{decode_animated_image, is_animated_image};
#[cfg(feature = "raster-images")]
pub use layout::RasterImageRequest;
#[cfg(feature = "svg")]
pub use layout::SvgImageRequest;
// Layout re-exports (always available)
pub use layout::{
    AlphaMaskRegion, Backdrop, ClipRegion, ClippedQuadGroup, DECELERATION_FAST,
    DECELERATION_NORMAL, DEFAULT_RELEASE_THRESHOLD, DISMISS_THRESHOLD, FLING_DECISIVE,
    FocusDirection, FocusState, GpuCanvasRequest, INPUT_GRACE_PERIOD, InteractionContext,
    InteractiveDismiss, LayerTransform, LayoutError, LayoutNodeId, MAX_MOMENTUM_VELOCITY,
    NavDirection, NodeTransform, OverlayFocus, OverlayLayer, OverlayResolver, OverscrollMode,
    PositionedText, RUBBER_BAND_COEFFICIENT, Rect, RenderTransform, ResolvedOverlay,
    SCREEN_TRANSITION_LAYER_SPAN, SCREEN_TRANSITION_Z, ScreenRole, ScreenTransition,
    ScreenTransitionResolution, ScreenTransitionStyle, Scroller, TextMeasurer, TimerHandle,
    TransitionState, VELOCITY_THRESHOLD, VELOCITY_WINDOW, ViewAnimationState, ViewTree,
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
pub use text::{
    AtlasStats, FontId, GlyphAtlas, GlyphContrast, GlyphDilation, GlyphHinting, GlyphKey,
    GlyphPlacement, ShapedGlyphInfo, TextBuffer, TextField, TextPrepareOptions, TextRenderer,
    TextRun, TextStyle, TextTransform,
};

// SDF text re-exports (requires text-sdf feature)
#[cfg(feature = "text-sdf")]
pub use backend::buffers::SdfTextInstance;
#[cfg(feature = "text-sdf")]
pub use text::{
    GeneratedSdfGlyph, GlyphPlaneBounds, SdfAtlas, SdfCacheKey, SdfGenerator, SdfGeneratorConfig,
    SdfGlyphLocation, SdfGlyphMetrics,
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

// Desktop integration re-exports (desktop only — not wasm32, Android, or iOS)
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "clipboard"
))]
pub use platform::{Clipboard, ClipboardError, ClipboardImage};
#[cfg(all(
    not(any(target_arch = "wasm32", target_os = "android", target_os = "ios")),
    feature = "desktop"
))]
pub use platform::{
    FileDialog, FileDialogConfig, FileFilter, RevealError, SystemTray, TrayConfig, TrayError,
    TrayMenuEntry, TrayMenuItem, reveal_in_file_manager,
};

// Mobile platform service re-exports (iOS + Android; cross-platform-safe no-ops off mobile)
pub use platform::android::{AndroidAccessibilityStatus, AndroidSharePayload};
pub use platform::ios::{
    HapticKind, MobileDocumentPickerConfig, MobilePhotoResult, MobilePickerResult, ShareItem,
};
pub use platform::trigger_haptic;

// Pure-Rust vector PDF export (requires `pdf` feature)
#[cfg(all(feature = "pdf", not(target_arch = "wasm32")))]
pub use pdf::write_view_tree_to_pdf;
#[cfg(feature = "pdf")]
pub use pdf::{
    DEFAULT_PDF_SCALE, PdfDocument, PdfExportError, PdfExportOptions, PdfFitMode, PdfMargins,
    PdfMetadata, PdfPageSize, export_view, export_view_tree,
};

// Developer tooling re-exports (requires devtools feature)
#[cfg(feature = "devtools")]
pub use tools::{
    ColorPalette, HotReloadError, HotReloader, Inspector, InspectorConfig, InspectorData,
    MAX_SPRINGS, PhysicsFrame, PhysicsRecorder, RecorderConfig, RecordingExport, SpringInfo,
    SpringSnapshot, StyleCache, StyleDef, ThemeFile, TimelineConfig, TimelineHit, TimelineOverlay,
};

/// Library version
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Clones captured bindings into a block before evaluating an expression (typically a `move` closure).
///
/// Reduces boilerplate when attaching reactive signals, handles, or `Rc`/`Arc` state
/// to multiple event handlers. Supports both bare identifiers (`[a, b]`) and renamed
/// expressions (`[a, state.count => count]`).
///
/// # Examples
///
/// ```rust
/// use std::rc::Rc;
///
/// let a = Rc::new(10);
/// let b = Rc::new(20);
/// let f = lumina::clone!([a, b], move || *a + *b);
/// assert_eq!(f(), 30);
/// assert_eq!(*a + *b, 30);
/// ```
///
/// Renaming an identifier or cloning a field expression with `=>`:
///
/// ```rust
/// use std::rc::Rc;
///
/// struct State { value: Rc<i32> }
/// let state = State { value: Rc::new(42) };
/// let extra = Rc::new(8);
/// let f = lumina::clone!([extra, state.value => val], move || *extra + *val);
/// assert_eq!(f(), 50);
/// ```
#[macro_export]
macro_rules! clone {
    (@bind [$($bindings:tt)*] $body:expr;) => {{
        $($bindings)*
        $body
    }};
    (@bind [$($bindings:tt)*] $body:expr; $ident:ident , $($rest:tt)*) => {
        $crate::clone!(
            @bind [$($bindings)* let $ident = ($ident).clone();]
            $body;
            $($rest)*
        )
    };
    (@bind [$($bindings:tt)*] $body:expr; $ident:ident) => {
        $crate::clone!(
            @bind [$($bindings)* let $ident = ($ident).clone();]
            $body;
        )
    };
    (@bind [$($bindings:tt)*] $body:expr; $src:expr => $alias:ident $(, $($rest:tt)*)?) => {
        $crate::clone!(
            @bind [$($bindings)* let $alias = ($src).clone();]
            $body;
            $($($rest)*)?
        )
    };
    ([$($captures:tt)*], $body:expr $(,)?) => {
        $crate::clone!(@bind [] $body; $($captures)*)
    };
}

#[cfg(test)]
mod clone_macro_tests {
    use std::rc::Rc;

    #[test]
    fn clone_bare_and_aliased_captures() {
        let a = Rc::new(3);
        let b = Rc::new(4);
        let pair = (Rc::new(5), Rc::new(6));

        let f = crate::clone!([a, b => renamed, pair.0 => first,], move || {
            *a + *renamed + *first
        });
        assert_eq!(f(), 12);
        // Originals remain usable.
        assert_eq!(*a + *b + *pair.0, 12);
    }

    #[test]
    fn clone_auto_derefs_references_and_self() {
        #[derive(Clone)]
        struct Handle(Rc<i32>);
        impl Handle {
            fn make_reader(&self, extra: &Rc<i32>) -> Box<dyn Fn() -> i32> {
                Box::new(crate::clone!([self => h, extra], move || *h.0 + *extra))
            }
        }

        let handle = Handle(Rc::new(10));
        let extra = Rc::new(7);
        let f = handle.make_reader(&extra);
        drop(handle);
        drop(extra);
        assert_eq!(f(), 17);
    }

    #[test]
    fn clone_empty_list() {
        let f = crate::clone!([], move || 99);
        assert_eq!(f(), 99);
    }
}
