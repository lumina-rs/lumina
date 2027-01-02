//! Public user-facing API for building UIs.
//!
//! This module contains the core abstractions that users interact with:
//! - [`View`]: The fundamental building block of UI composition
//! - [`Style`]: Declarative styling for views
//! - [`Color`]: Color representation with HDR support
//! - [`design`]: Design tokens — type ramp, spacing and radius scales, density, motion
//! - [`TextureId`]: Reference to textures in the material system
//! - [`TextContent`], [`TextAlign`], [`TextOverflow`]: Text content for views
//! - [`Signal`], [`Effect`], [`Computed`]: Reactive state management
//! - [`DisplayConfig`]: HiDPI display configuration and coordinate conversion
//! - [`Shortcut`], [`ShortcutRegistry`]: Platform-aware keyboard shortcuts
//! - [`DragData`], [`DragState`]: Internal view-to-view drag and drop
//! - [`FileDropHandler`], [`FileDropState`]: OS-level file drag and drop
//! - [`PointerEvent`], [`KeyEvent`], [`ScrollEvent`], [`ImeEvent`]: Input event types
//! - [`EventResult`]: Event propagation control
//! - [`SystemPreferences`]: The user's colour scheme, motion, transparency, contrast, text scale, and accent colour preferences

mod child_animation;
mod color;
mod cursor;
pub mod design;
mod display;
pub mod drag;
pub mod events;
pub mod file_drop;
mod filter;
mod foreign_texture;
pub mod gesture;
mod gpu_canvas;
pub mod ime;
#[doc(hidden)]
pub mod ime_driver;
mod macos_chrome;
mod mask;
mod os_services;
mod path;
mod perspective;
mod platform_keys;
mod platform_output;
mod preferences;
mod quad;
mod rotation3d;
mod safe_area;
mod scroll_timeline;
mod shape;
pub mod shortcuts;
mod state;
mod style;
#[cfg(feature = "devtools")]
pub(crate) use style::Resolved;
pub mod text_content;
pub mod text_decoration;
pub mod text_edit;
mod transition;
mod view;
mod view_pool;
mod view_transition;

#[cfg(feature = "hdr")]
mod bloom;
#[cfg(feature = "hdr")]
mod hdr;

pub use child_animation::{ChildAnimation, ExitMode};
pub(crate) use child_animation::{SizeAxes, SizeTransition, ViewPresence};
pub use color::{Color, ColorGamut, srgb_u8_to_linear};
pub(crate) use color::{linear_to_srgb_f32, srgb_f32_to_linear};
pub use cursor::CursorStyle;
pub use design::{
    Density, DesignTokens, MotionProfile, Radius, RadiusScale, Space, SpacingScale, TextDensity,
    TextMetrics, TextTier, TextTierStyle, TextWeightRole, TypeRamp, TypeScale,
    font_weight_from_u16,
};
pub use display::DisplayConfig;
pub use drag::{DEFAULT_DRAG_THRESHOLD, DragConfig, DragData, DragSource, DragState, DropTarget};
pub use events::{
    Event, EventResult, FilterResult, GesturePhase, KeyEvent, MagnifyEvent, Modifiers,
    PointerEvent, PointerEventKind, PointerType, ScrollEvent, ScrollPhase, StandardCommand,
};
pub use file_drop::{FileDropFilter, FileDropHandler, FileDropState};
pub use filter::{
    BlurRamp, ColorMatrix, Filter, FilterChain, FilterSegment, MAX_PROGRESSIVE_SIGMA,
};
pub use foreign_texture::{ForeignTextureError, ForeignTextureId};
pub use gesture::{DEFAULT_PAN_EDGE_WIDTH, PanAxis, PanEdge, PanGesture, PanPhase};
pub use gpu_canvas::{CanvasContext, CanvasFormat, GpuCanvas, GpuCanvasId};
pub use ime::{
    ImeAction, ImeContentKind, ImeContentType, ImeEvent, ImeFieldIdentity, ImeState,
    ImeSurroundingText, PreeditStyle,
};
pub use ime_driver::{TextEditOp, TextInputEvent};
pub use macos_chrome::{
    MacosTitlebarStyle, MacosUtilityWindow, MacosVibrancy, MacosVibrancyMaterial,
    MacosVibrancyState, MacosWindowChrome, MacosWindowLevel,
};
pub(crate) use mask::ViewMask;
pub use mask::{
    MAX_MASK_BLUR_RADIUS, MAX_STENCIL_MASK_DEPTH, MaskFit, MaskMode, TextureMaskConfig,
    ViewMaskConfig,
};
pub use os_services::{
    DragOperation, Notification, NotificationError, OutboundDragItem, OutboundDragPayload,
    RichClipboardPayload, SpellChecker, SpellRange, send_notification,
};
pub use path::{
    FillRule, PATH_MAX_SEGMENTS, PathError, PathMode, PathStroke, VectorPath, VectorPathBuilder,
};
pub use perspective::{BackfaceVisibility, PerspectiveCamera, TransformStyle};
pub use platform_output::PlatformOutput;
pub(crate) use preferences::sanitize_text_scale;
pub use preferences::{
    ColorScheme, ContrastPreference, MAX_TEXT_SCALE, MIN_TEXT_SCALE, MotionPreference,
    PreferenceOverrides, SystemPreferences, TransparencyPreference,
};
pub use quad::{OUTLINE_Z_LIFT, Quad};
pub use rotation3d::Rotation3D;
pub use safe_area::SafeAreaInsets;
pub use scroll_timeline::{
    ScrollKeyframes, ScrollSource, ScrollTimeline, TimelineAxis, TimelineGeometry, TimelineKind,
    ViewRange,
};
pub use shape::{
    CALLOUT_POINTER_HEIGHT_MIN, CALLOUT_POINTER_WIDTH_MIN, CALLOUT_POSITION_MAX,
    CALLOUT_POSITION_MIN, CLASSIC_STAR_RATIO, CalloutConfig, CapStyle, DeferredShape, Edge,
    JoinStyle, POLYLINE_MITER_LIMIT, PolygonShape, PolylineShape, Shape, ShapeError, StrokePattern,
    TriangleDirection,
};
pub use shortcuts::{Key, Modifier, Shortcut, ShortcutRegistry};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use state::pending_applier_count;
#[cfg(all(
    not(target_arch = "wasm32"),
    any(
        test,
        all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "desktop"
        )
    )
))]
pub(crate) use state::spawn_ui_task;
#[cfg(not(target_arch = "wasm32"))]
pub use state::{BoxFuture, set_task_spawner, set_task_waker};
pub use state::{
    Computed, Effect, LinkedSignal, OptionField, Owner, PathSegment, Resource, ResourceState,
    Signal, SignalId, Store, StoreField, StorePath, batch, create_root, drain_async_tasks, effect,
    linked_signal, memo, on_cleanup, untrack,
};
pub(crate) use style::{Adjustments, VisualStyleSnapshot};
pub use style::{
    AlignContent, AlignItems, BlendMode, BoxSizing, ContentFit, Dimension, Direction, Display,
    EdgeBorders, FlexDirection, FlexWrap, GridAutoFlow, GridPlacement, GridStyle, GridTrack,
    ImageFit, JustifyContent, Overflow, Position, RepeatCount, ResolvedDirection, Style,
    StyleEffects, StyleOverride, TextureId, TrackBound,
};
pub use text_content::{
    CaretInfo, FontFeature, FontFeatures, FontStyle, FontVariation, FontVariations, FontWeight,
    RichText, SelectionInfo, SpanStyle, StyledSpan, TextAlign, TextBody, TextContent, TextEditInfo,
    TextMetricOverrides, TextOutline, TextOverflow, TextShadow, TextSpan, TextValign,
    UnderlineStyle, VariationTag, VibrantTextConfig,
};
pub use text_decoration::TextDecoration;
pub use text_edit::{TextEditInteraction, line_boundary_at, word_boundary_at};
pub use transition::{StateTransitions, Transition};
#[cfg(feature = "raster-images")]
pub use view::RasterImageSource;
#[cfg(feature = "svg")]
pub use view::SvgImageSource;
pub use view::{
    CommandHandler, ContinuousAnimation, EventFilterHandler, EventHandlers, FocusHandler,
    ImeHandler, InteractionState, InteractionStateSet, InteractiveStyles, KeyHandler,
    MagnifyHandler, PointerHandler, ScrollHandler, TransitionContent, View, ViewId,
};
pub use view_pool::{SharedViewPool, ViewPool, ViewPoolMetrics};
pub use view_transition::ViewTransition;

#[cfg(feature = "hdr")]
pub use bloom::BloomConfig;
#[cfg(feature = "hdr")]
pub use hdr::{DisplayEncoding, DisplayTarget, HdrConfig, ToneMapOperator};
