//! ViewTree: A tree of views with computed layout and event handling.
//!
//! ViewTree manages the synchronization between the View hierarchy and
//! the Taffy layout engine, providing methods to compute layout, handle
//! events, and generate render instances.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use web_time::Instant;

use glam::Vec2;
use taffy::prelude::*;

use super::overlay::{DISMISS_THRESHOLD, InteractiveDismiss, OverlayLayer, OverlayResolver};
use super::screen_transition::{
    DEFAULT_RELEASE_THRESHOLD, FLING_DECISIVE, ScreenTransition, ScreenTransitionResolution,
};
use super::shared_element::SharedElementTransition;
use super::taffy_layout::Layout;
use super::text_measurer::TextMeasurer;
use super::tree_helpers::{
    DiffStats, PersistentNode, build_node_recursive_with_reuse,
    build_node_with_text_recursive_with_reuse, measure_text_runs, measure_wrapped_runs,
};
use super::types::{
    ClippedQuadGroup, LayoutError, LayoutNodeId, NodeTransform, PositionedText, Rect,
    RenderTransform,
};
use super::view_tree_hit_test;
use crate::api::events::{Modifiers, ScrollPhase};
use crate::api::{
    Adjustments, MotionPreference, Overflow, Quad, ResolvedDirection, Style, View, ViewId,
};

// ==========================================================================
// Platform Defaults
// ==========================================================================

/// Default pixels per line for mouse wheel scroll conversion.
///
/// Platform-specific values tuned to match native scroll feel.
#[cfg(target_os = "macos")]
const DEFAULT_LINE_DELTA_MULTIPLIER: f32 = 36.0;

/// Default pixels per line for mouse wheel scroll conversion.
#[cfg(target_os = "windows")]
const DEFAULT_LINE_DELTA_MULTIPLIER: f32 = 60.0;

/// Default pixels per line for mouse wheel scroll conversion.
#[cfg(target_arch = "wasm32")]
const DEFAULT_LINE_DELTA_MULTIPLIER: f32 = 100.0;

/// Default pixels per line for mouse wheel scroll conversion.
#[cfg(not(any(target_os = "macos", target_os = "windows", target_arch = "wasm32")))]
const DEFAULT_LINE_DELTA_MULTIPLIER: f32 = 48.0;

// ==========================================================================
// Type Aliases
// ==========================================================================

/// Metadata for focusable views used in tab navigation.
/// Fields: (ViewId, tab_index, tree_order, focus_group, bounds)
pub(super) type FocusableViewInfo = (ViewId, Option<i32>, usize, Option<String>, Rect);

// ==========================================================================
// Scroll Offset Interpolation
// ==========================================================================

/// Interpolated scroll offset for smooth scrolling.
///
/// Stores both the previous and current scroll positions, allowing linear
/// interpolation between them based on the engine's alpha value. This decouples
/// physics updates (fixed timestep) from rendering (variable frame rate).
#[derive(Clone, Copy)]
pub(super) struct InterpolatedOffset {
    pub(super) prev: (f32, f32),
    pub(super) current: (f32, f32),
    /// The interpolated offset the last generated scene positioned this
    /// container's content with. Scene fragments bake absolute positions, so
    /// they are only valid while the offset a frame wants equals this one.
    /// In-motion renders happen at `lerp(prev, current, alpha)` with
    /// `alpha < 1`, leaving content `(1 - alpha) × (current - prev)` short of
    /// its rest position — comparing against this value on the next frame is
    /// what triggers the one-time settle re-render at the exact rest offset.
    pub(super) baked: Option<(f32, f32)>,
}

impl InterpolatedOffset {
    /// Creates a new interpolated offset, initializing both prev and current
    /// to the same value to avoid stutter on first frame.
    fn new(x: f32, y: f32) -> Self {
        Self {
            prev: (x, y),
            current: (x, y),
            baked: None,
        }
    }

    /// Advances the state: prev becomes current, current becomes the new value.
    /// Call this once per physics tick.
    fn advance(&mut self, x: f32, y: f32) {
        self.prev = self.current;
        self.current = (x, y);
    }

    /// Linearly interpolates between prev and current based on alpha (0.0-1.0).
    fn interpolate(&self, alpha: f32) -> (f32, f32) {
        (
            self.prev.0 + (self.current.0 - self.prev.0) * alpha,
            self.prev.1 + (self.current.1 - self.prev.1) * alpha,
        )
    }
}

/// Maximum number of inactive (unmounted) text-measurement entries retained
/// across tree rebuilds so switching workspaces or toggling panels avoids
/// re-shaping unchanged text runs while bounding memory growth.
pub(super) const TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES: usize = 2_048;

/// Cached text measurement for a keyed view.
///
/// Stores the measurement inputs and output so that unchanged text
/// can skip re-measurement across tree rebuilds.
#[derive(Clone, Debug)]
pub(super) struct CachedTextMeasurement {
    /// The text content that was measured.
    pub text: String,
    /// Styled spans that were measured (empty for uniform plain text).
    pub spans: Vec<crate::api::StyledSpan>,
    /// Font size used for measurement.
    pub font_size: f32,
    /// Line height used for measurement.
    pub line_height: f32,
    /// Letter spacing used for measurement.
    pub letter_spacing: f32,
    /// Font weight used for measurement.
    pub font_weight: Option<u16>,
    /// Font family used for measurement.
    pub font_family: Option<String>,
    /// Font style used for measurement.
    pub font_style: Option<crate::api::FontStyle>,
    /// OpenType font features used for measurement.
    pub font_features: Option<crate::api::FontFeatures>,
    /// The measured result: (width, height).
    pub size: (f32, f32),
    /// The run's size at zero width (its longest word), measured for
    /// wrapping runs so a rebuild never re-asks.
    pub min_content: Option<(f32, f32)>,
    /// Rebuild counter when this entry was last matched or measured, used to
    /// evict the oldest inactive entries once retained count exceeds
    /// [`TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES`].
    pub last_used_rebuild: u64,
}

/// What the sizing pre-pass records for one text run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TextRunSize {
    /// The unbounded single-line size.
    pub intrinsic: (f32, f32),
    /// The size at zero width; only a wrapping run measures it.
    pub min_content: Option<(f32, f32)>,
}

impl CachedTextMeasurement {
    /// Returns true if the cached measurement inputs match the given parameters.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn matches(
        &self,
        text: &str,
        spans: &[crate::api::StyledSpan],
        font_size: f32,
        line_height: f32,
        letter_spacing: f32,
        font_weight: Option<u16>,
        font_family: Option<&str>,
        font_style: Option<crate::api::FontStyle>,
        font_features: Option<&crate::api::FontFeatures>,
    ) -> bool {
        self.text == text
            && self.spans == spans
            && (self.font_size - font_size).abs() < f32::EPSILON
            && (self.line_height - line_height).abs() < f32::EPSILON
            && (self.letter_spacing - letter_spacing).abs() < f32::EPSILON
            && self.font_weight == font_weight
            && self.font_family.as_deref() == font_family
            && self.font_style == font_style
            && self.font_features.as_ref() == font_features
    }
}

/// A tree of views with computed layout and event handling.
///
/// ViewTree manages the synchronization between the View hierarchy and
/// the Taffy layout engine, providing methods to compute layout, handle
/// events, and generate render instances.
/// Identifies a computed natural text-layout state:
/// `(rebuild_counter, viewport_width_bits, viewport_height_bits, scale_factor_bits)`.
pub(super) type LayoutStamp = (u64, u32, u32, u32);

///
/// # Text Content Support
///
/// Views can have associated text content that affects intrinsic sizing.
/// Use [`compute_layout_with_text`](Self::compute_layout_with_text) instead of
/// [`compute_layout`](Self::compute_layout) to enable text measurement, then
/// use [`generate_positioned_text`](Self::generate_positioned_text) to produce text instances.
pub struct ViewTree {
    /// The root view
    pub(super) root: View,
    /// Taffy layout engine
    pub(super) layout: Layout,
    /// Mapping from ViewId to Taffy NodeId
    pub(super) view_to_node: HashMap<ViewId, NodeId>,
    /// Cascaded concrete inline direction (`Ltr` / `Rtl`) per ViewId, computed
    /// top-down during layout tree construction and subtree patching.
    pub(super) resolved_directions: HashMap<ViewId, ResolvedDirection>,
    /// The anonymous leaf each view with both text and children lays its
    /// text out in, from the last text layout. Taffy measures leaves only, so
    /// such a view's text needs a node of its own; it is the view node's
    /// first child and appears in no other map.
    pub(super) view_to_text_node: HashMap<ViewId, NodeId>,
    /// Mapping from stable key to ViewId (for O(1) lookup by key)
    pub(super) key_to_id: HashMap<Cow<'static, str>, ViewId>,
    /// Mapping from ViewId to its path from the root as a sequence of child
    /// indices.
    ///
    /// Provides O(depth) access from ViewId to the corresponding `View` slot
    /// without walking the entire tree. Used by `view_at` / `view_at_mut` /
    /// `parent_of` and by `patch_subtree` to avoid linear DFS scans.
    ///
    /// Invariant: for every `(id, path)` entry, descending from `self.root`
    /// by `path[0]`, `path[1]`, … yields a `View` whose `id() == id`. The
    /// root view is stored as `id → vec![]`. Maintained by `build_layout_tree`
    /// (full repopulation) and `patch_subtree` (targeted descendant update).
    pub(super) view_paths: HashMap<ViewId, Vec<usize>>,
    /// Layout findings already warned about, keyed by node path, so each
    /// collapse is reported once for the life of the tree (debug builds).
    #[cfg(debug_assertions)]
    pub(super) reported_layout_findings: HashSet<(Vec<usize>, super::layout_lint::Finding)>,
    /// Text views already warned about for falling back to black, keyed by
    /// node path; the scene walk runs on `&self`, hence the cell.
    #[cfg(debug_assertions)]
    pub(super) reported_black_text: std::cell::RefCell<HashSet<Vec<usize>>>,
    /// Root node ID
    pub(super) root_node: Option<NodeId>,
    /// Intrinsic (unbounded-width) size of every non-empty text run, by
    /// view. Written by the sizing pre-pass whenever the tree changes; stable
    /// across relayout-only frames.
    text_measurements: HashMap<ViewId, TextRunSize>,
    /// Runs that wrapped inside their laid-out box, re-measured at that
    /// width. Rebuilt every layout (the box changes with the viewport) and
    /// consulted before `text_measurements` so alignment sees the wrapped
    /// extent. Kept apart from the intrinsic map so a run that wraps at one
    /// width and fits at the next falls back to its intrinsic size.
    wrapped_text_measurements: HashMap<ViewId, (f32, f32)>,

    // === Keyed Subtree Reuse ===
    /// Maps keys to their Taffy NodeIds from the previous frame.
    /// Used during rebuild to find reusable nodes. Holds auto-keys ("__"
    /// prefix) as well as user keys: both reuse their node by key, and the
    /// entries left after the rebuild are the nodes to free.
    pub(super) old_key_to_node: HashMap<Cow<'static, str>, NodeId>,
    /// Cached text measurements keyed by stable user keys.
    /// Survives across rebuilds — entries are validated against current text content.
    pub(super) text_measurement_cache: HashMap<Cow<'static, str>, CachedTextMeasurement>,

    // === Incremental Layout ===
    /// Persistent node state from the previous frame, keyed by user-provided keys.
    /// Stores style hashes and child lists to skip unnecessary Taffy invalidation.
    persistent_nodes: HashMap<Cow<'static, str>, PersistentNode>,
    /// Stats from the most recent layout diff. Useful for debugging and testing.
    last_diff_stats: DiffStats,

    // === Transient Pointer State (for click/drag detection) ===
    /// The view that owns the current press: it receives the release and the
    /// synthesized click. See `handle_pointer_down`.
    pub(super) press_owner: Option<super::view_tree_events::PressOwner>,
    /// The pressed state and ripples the current press set.
    pub(super) press_feedback: super::view_tree_events::PressFeedback,
    /// Focus change deferred from a touch press until lift or long-press so
    /// touch-scrolling over an input never focuses it or summons the keyboard.
    pub(super) pending_touch_focus: Option<super::view_tree_events::PendingTouchFocus>,
    /// View that has captured all pointer events (for drag operations)
    pub(super) captured_view: Option<ViewId>,
    /// Non-blocking overlays already open when a main-tree press landed outside
    /// their bounds. If that press captures the pointer (`ConsumeAndCapture`,
    /// `draggable`, or a `PanGesture`), capture bypasses the `PointerUp`
    /// overlay loop, so these overlays are dismissed explicitly instead of
    /// staying stuck open. Overlays opened *during* the gesture are absent here
    /// and are never dismissed by the gesture's own release.
    pub(super) outside_press_overlays: Vec<String>,
    /// The key of the scroller the current scroll gesture latched onto. Held
    /// by key so it survives the rebuilds scrolling causes.
    pub(super) scroll_latch: Option<Cow<'static, str>>,
    /// Active drag-and-drop interaction, if any.
    pub(super) drag_interaction: Option<super::drag::DragInteraction>,
    /// The armed or active pan gesture, if any. Armed on pointer-down by the
    /// ancestor scan in `handle_pointer_down`; drives `PanPhase` delivery from
    /// `handle_pointer_move`/`up`/`cancel`. One pointer sequence, one pan.
    pub(super) pan_interaction: Option<super::pan::PanInteraction>,
    /// Bitmask of currently held mouse buttons (bit 0 = left, 1 = right, 2 = middle)
    pub(super) buttons_down: u8,
    /// The in-flight touch sequence (single-pointer touch model).
    ///
    /// Touch input is translated to pointer events by
    /// [`handle_touch`](Self::handle_touch); this tracks which finger owns the
    /// pointer stream and whether the sequence is still a potential tap, owned
    /// by a capturing widget, or stolen for scrolling.
    pub(super) active_touch: Option<super::view_tree_winit::TouchSequence>,

    // === Render Transform ===
    /// Transform applied during render data generation (for overlays, modals, etc.)
    pub(super) render_transform: Option<RenderTransform>,
    /// Optional scope prefix for unanchored auto-keys (e.g. overlay trees),
    /// ensuring unkeyed views inside an overlay never alias main-tree auto-keys
    /// in the shared [`InteractionContext`](super::InteractionContext).
    auto_key_scope: Option<String>,
    /// Cached bounds of the root view (computed during layout)
    pub(super) cached_root_bounds: Option<Rect>,

    // === Scroll Transform ===
    /// Per-view scroll offsets applied at render time (for efficient scrolling).
    ///
    /// When a view has a scroll offset, its children are shifted by that amount
    /// during quad/text generation without requiring a layout rebuild.
    pub(super) scroll_offsets: HashMap<ViewId, InterpolatedOffset>,

    // === Node Transforms ===
    /// Per-node render transforms (offset + scale + opacity) applied at render
    /// time without a rebuild. Unlike `scroll_offsets` (which shift a node's
    /// *children*), a `NodeTransform` moves/scales/fades the node *itself* and
    /// cascades to its subtree. This is the substrate the per-view presence and
    /// layout-animation primitive writes each frame from its springs; it is also
    /// directly useful for pan/zoom and drag positioning.
    pub(super) node_transforms: HashMap<ViewId, NodeTransform>,
    /// Per-child render transforms computed after layout for containers with
    /// [`Style::content_fit`](crate::api::Style::content_fit). Kept apart from
    /// `node_transforms` so app/presence transforms and container fits never
    /// overwrite each other; [`render_node_transform`](Self::render_node_transform)
    /// composes them with fit outer and `node_transforms` inner.
    pub(super) content_fit_transforms: HashMap<ViewId, NodeTransform>,
    /// Keys whose live copy an in-flight shared-element morph hides. Kept
    /// apart from `node_transforms` so the app's own transform on the key —
    /// a pan, a spring — stays intact and keeps composing; the walks read
    /// the two together through [`render_node_transform`](Self::render_node_transform).
    /// Keyed by stable key, so a rebuild leaves it alone.
    pub(super) morph_hidden: HashSet<Cow<'static, str>>,

    // === Double-click Tracking ===
    /// When the last click occurred
    pub(super) last_click_time: Instant,
    /// Position of the last click
    pub(super) last_click_pos: (f32, f32),
    /// Current click count (1, 2, or 3)
    pub(super) click_count: u8,
    /// System double-click interval (default 500ms)
    pub(super) double_click_interval: Duration,
    /// Max movement for multi-click (default 4.0 pixels)
    pub(super) double_click_distance: f32,
    /// Button of the last click (for multi-click detection)
    pub(super) last_click_button: u8,

    // === Winit Integration ===
    /// Current keyboard modifier state (for handle_window_event)
    pub(super) modifiers: Modifiers,
    /// Current scale factor for physical-to-logical coordinate conversion
    pub(super) scale_factor: f32,
    /// Current cursor position in logical coordinates
    pub(super) cursor_position: (f32, f32),
    /// Whether `cursor_position` reflects a live pointer inside the window.
    ///
    /// Prevents post-layout overlay hover reconciliation from treating the
    /// initial `(0.0, 0.0)` default as a hovered coordinate before any move
    /// arrives or after `CursorLeft` / touch lift.
    pub(super) has_cursor_position: bool,
    /// Modifier keys held on evdev keyboards, which report no modifier state
    /// of their own.
    #[cfg(all(target_os = "linux", feature = "platform-drm"))]
    pub(super) evdev_modifiers: crate::platform::input::keymap::HeldModifiers,
    /// Pixels per line for mouse wheel `LineDelta` conversion.
    ///
    /// Mouse wheels report scroll in discrete "lines." This multiplier converts
    /// lines to pixels. Platform-specific defaults:
    /// - macOS: 36.0 (3 lines × 12px per line)
    /// - Windows: 60.0 (3 lines × 20px, matching `SPI_GETWHEELSCROLLLINES` default)
    /// - Linux: 48.0 (3 lines × 16px)
    /// - WASM: 100.0 (browsers handle most conversion, but wheel events may still
    ///   arrive as LineDelta in some configurations; 100px matches Chrome's default)
    ///
    /// Override with [`set_line_delta_multiplier`](Self::set_line_delta_multiplier).
    pub(super) line_delta_multiplier: f32,
    /// Whether the in-flight scroll gesture is OS-provided momentum.
    ///
    /// winit collapses macOS `NSEvent.momentumPhase` into plain `TouchPhase`, so
    /// momentum is reconstructed from the event lifecycle (a `Started` that trails
    /// a finger-lift `Ended` within [`MOMENTUM_BEGIN_GAP`]). Carried into
    /// [`ScrollEvent::momentum`](crate::api::events::ScrollEvent::momentum).
    pub(super) scroll_momentum: bool,
    /// Phase of the previous scroll event (for momentum reconstruction).
    pub(super) last_scroll_phase: ScrollPhase,
    /// Timestamp of the previous scroll event (for momentum reconstruction).
    pub(super) last_scroll_at: Instant,

    /// Monotonically increasing counter, incremented on each `set_root()`.
    /// Used by content layer caching to detect when scroll container content
    /// has changed (any Signal-driven rebuild increments this).
    pub(super) rebuild_counter: u64,
    /// Rebuild counter of the most recent whole-tree invalidation (`set_root`,
    /// token update, or live override). `patch_subtree` leaves this unchanged
    /// and stamps only affected keys in `key_content_epochs` so untouched
    /// sibling scroll containers keep their cached content layers.
    pub(super) global_content_epoch: u64,
    /// Per-key content epochs stamped by `patch_subtree` for ancestors and
    /// descendants of the patched subtree.
    pub(super) key_content_epochs: HashMap<Cow<'static, str>, u64>,
    /// The key of a view assistive technology asked to have brought into
    /// view, until the frame loop takes it (see
    /// [`take_reveal_request`](Self::take_reveal_request)).
    pub(super) reveal_request: Option<std::borrow::Cow<'static, str>>,
    /// The `rebuild_counter` value the taffy tree's text-measured styles
    /// reflect, or `None` when the next text layout must rebuild it.
    ///
    /// A frame whose tree is unchanged since the last text layout (resize,
    /// animation, scroll) needs only a taffy relayout: the sizing pre-pass
    /// and the keyed diff would re-derive exactly what the taffy tree
    /// already holds. Set by `compute_layout_with_text_internal`; cleared
    /// where a view's layout style changes without a rebuild.
    layout_synced_at: Option<u64>,
    /// The `(rebuild_counter, width_bits, height_bits, scale_factor_bits)` stamp
    /// for which Taffy layout and wrapped text measurements are already computed,
    /// or `None` when the next text layout must re-run Taffy.
    pub(super) layout_computed_at: Option<LayoutStamp>,
    /// The `layout_computed_at` stamp at which size springs last settled with
    /// no springs in flight; avoids walking the tree in `animate_sizes` on
    /// unchanged frames.
    pub(super) size_springs_synced_at: Option<LayoutStamp>,
    /// `(rebuild_counter, interaction_epoch, ambient_transition, motion)` last
    /// synced by `init_animations_from_tree`.
    pub(super) animations_synced_at:
        Option<(u64, u64, crate::api::Transition, crate::MotionPreference)>,
    /// `(layout_computed_at, interaction_epoch, motion)` last synced by
    /// `reconcile_presence_against` when no ghosts were active.
    pub(super) presence_synced_at: Option<(LayoutStamp, u64, crate::MotionPreference)>,
    /// The measurer's [`font_generation`](TextMeasurer::font_generation) at
    /// the latest text layout: the fonts every cached text size, and every
    /// scene fragment positioned by one, was measured against.
    measured_with_fonts: Option<u64>,

    /// The viewport of the latest main-tree layout, and whether it differed
    /// from the one before. Size transitions read it: a size that changed
    /// because the window did tracks the window edge instead of springing.
    layout_viewport: Option<(f32, f32)>,
    pub(super) viewport_changed: bool,
    /// True when `layout_viewport` changed from a previously laid-out size
    /// (`false` on initial layout), suppressing dead `3×` scroll-RTT overscan
    /// during live window resize frames.
    pub(super) viewport_resized: bool,

    /// Size-transition springs for views that opted in with
    /// [`View::animate_size`](crate::View::animate_size), by key (see
    /// `size_transition`).
    pub(super) size_springs: HashMap<Cow<'static, str>, super::size_transition::SizeSpring>,

    /// Whether a size spring moved this frame's layout, including the frame
    /// it landed on.
    pub(super) sizes_in_motion: bool,

    /// The design tokens text tiers resolve against. Views are resolved as
    /// they enter the tree, and all of them again when the tokens change.
    pub(super) design_tokens: crate::api::design::DesignTokens,

    /// Set when a token change or devtools live override mutated styles in
    /// place; the next layout rebuilds the node styles.
    pub(super) layout_styles_stale: bool,

    // === Scene Fragment Cache ===
    /// Caches the scene output (quads + text) of keyed subtrees across frames.
    /// Clean subtrees reuse cached output, skipping full subtree traversal.
    pub(super) scene_cache: super::scene_cache::SceneCache,

    /// Views carrying a scroll timeline or scroll keyframes, rebuilt with
    /// `key_to_id`, so the per-frame timeline drive touches only them.
    pub(super) scroll_timeline_views: Vec<ViewId>,

    /// Views carrying any `user_data` payload, in depth-first pre-order.
    ///
    /// Maintained alongside `view_paths` so `query_user_data` and
    /// `query_user_data_views` touch only views that carry user data instead
    /// of scanning the entire tree on every frame.
    pub(super) user_data_views: Vec<ViewId>,
    /// Views whose style declares [`Style::content_fit`](crate::api::Style::content_fit),
    /// in depth-first pre-order, so the post-layout fit pass skips trees
    /// without `content_fit` and visits only fit containers otherwise.
    pub(super) content_fit_views: Vec<ViewId>,

    /// How many views draw pixels that change without a rebuild.
    ///
    /// Maintained incrementally: initialized by `ViewTree::new` and `set_root`
    /// from a single full walk, then adjusted by `patch_subtree` via the
    /// (new − old) counts of the patched subtree. This avoids the
    /// O(total tree) walk that would otherwise run on every partial update.
    live_content: LiveContent,

    /// Set when any scroll offset changes this frame. Cleared after scene
    /// generation. Used by the renderer to bypass content layer caches so
    /// the RTT is re-rendered at the new scroll position.
    scroll_offsets_changed: bool,

    /// Set when the runner changed rendered content between the rebuild and
    /// the frame. Cleared after scene generation. Written only by
    /// [`ViewTree::record_content_change_after_rebuild`] — see it for why a
    /// cached content layer cannot see these changes on its own.
    pub(super) content_changed_after_rebuild: bool,

    /// Keys changed after rebuild via [`record_content_change_after_rebuild`],
    /// used for per-subtree content-layer quiescence.
    pub(super) content_changed_keys: HashSet<String>,

    /// Subset of `content_changed_keys` whose `NodeTransform::scale` changed
    /// since the last generated scene, suppressing dead `3×` scroll-RTT
    /// overscan during active zoom gestures while leaving hover/fade in-place
    /// RTT updates intact.
    pub(super) scale_changed_keys: HashSet<String>,

    /// Subset of `content_changed_keys` whose only mutation since the last
    /// generated scene was an `offset`-only `NodeTransform` change (`scale` and
    /// `opacity` unchanged), allowing descendant cached scroll containers to
    /// pan rigid-body via Phase 0c blit without re-rendering their RTTs.
    pub(super) offset_only_transform_keys: HashSet<String>,

    /// True when a post-rebuild content change cannot be scoped to specific keys.
    pub(super) content_changed_global: bool,

    // === DevTools Live Overrides ===
    /// Keyed runtime style/text overrides applied by DevTools live editing.
    /// Persists across `set_root` and `patch_subtree` rebuilds; zero-cost fast
    /// path when empty.
    #[cfg(feature = "devtools")]
    pub(super) live_overrides: super::live_override::LiveOverrideMap,

    // === Presence Animation ===
    /// Exit ghosts: frozen subtrees of presence-managed children whose keys
    /// left the tree, still animating out. Captured by `set_root` /
    /// `patch_subtree` from the scene cache, ticked by `update_presence_ghosts`,
    /// rendered by the ghost pass. They live here (not on [`InteractionContext`])
    /// because they have no key in the live tree for the prune to see.
    pub(super) presence_ghosts: Vec<super::presence::Ghost>,

    /// Presence keys whose views left this tree in a rebuild, not yet released
    /// from the [`InteractionContext`]. Exit detection runs where the context
    /// isn't reachable (`set_root`, `patch_subtree`, `set_overlay`, overlay
    /// removal), so the keys are recorded here and drained by the context's
    /// next presence tick. Without the release, a key removed mid-enter would
    /// hold its frozen spring — and the redraw loop — open forever.
    pub(super) presence_exited_keys: Vec<Cow<'static, str>>,

    /// The user's motion preference, honored by presence animation (under
    /// [`Reduce`](MotionPreference::Reduce): enters appear in place, exits
    /// snap without ghosts, moves reflow without a glide). It lives on the
    /// tree — not the interaction context — because exit suppression must
    /// reach `set_root`'s ghost capture, which the context never sees.
    /// Propagated to overlay trees. Defaults to `NoPreference`.
    pub(super) motion_preference: MotionPreference,

    // === Overlay System ===
    /// Overlay layers rendered above the main tree.
    ///
    /// Layers are ordered back-to-front (first = bottom, last = top).
    pub(super) overlays: Vec<OverlayLayer>,
    /// Companion layout trees for views that carry a [`View::mask`](crate::View::mask)
    /// subtree, keyed by the masked host's [`ViewId`]. Each mask tree is laid
    /// out into its host's local `[0..w, 0..h]` box and never participates in
    /// hit testing, focus traversal, or accessibility.
    pub(super) mask_trees: HashMap<ViewId, ViewTree>,
    /// Resolver for discovering overlay registrations during layout.
    ///
    /// When set, `compute_layout_with_text` automatically discovers overlays
    /// via `query_user_data` and creates corresponding layers.
    pub(super) overlay_resolver: Option<Box<dyn OverlayResolver>>,
    /// Keys of overlays managed by the resolver (so cleanup doesn't remove manual overlays).
    resolver_overlay_keys: HashSet<String>,
    /// Set when `set_overlay` installs or replaces an overlay after layout so
    /// the host can run text measurement on it before rendering the frame.
    pub(super) overlays_need_text_layout: bool,

    // === Screen Transition ===
    /// The in-flight screen transition, if any.
    ///
    /// A transient two-tree cross-animation (push/pop/fade between whole
    /// screens) composited above the main tree but below overlays. Installed via
    /// [`begin_screen_transition`](Self::begin_screen_transition), advanced by
    /// [`update_screen_transition`](Self::update_screen_transition), and cleared
    /// once the consumer commits the destination.
    ///
    /// Boxed to break the type cycle: a `ScreenTransition` owns two `ViewTree`s,
    /// so storing it inline would make `ViewTree` recursively infinite. Boxing
    /// also keeps the common (no-transition) `ViewTree` small — the heap
    /// allocation only exists for the ~250 ms a transition is in flight.
    pub(super) screen_transition: Option<Box<ScreenTransition>>,
    /// Keys belonging to recently cleared or replaced screen transitions,
    /// drained on the next `InteractionContext::layout_frame` to purge stale
    /// per-key interaction state (style transitions, springs, values, etc.).
    pub(super) retired_screen_transition_keys: Vec<Cow<'static, str>>,
    /// An in-flight shared-element transition: per-element morphs between two
    /// laid-out geometries (see [`shared_element`](super::shared_element)),
    /// composited in the band above the screen-transition layers and below
    /// overlays. Installed by an armed rebuild resolving its matches (or by
    /// [`begin_screen_transition`](Self::begin_screen_transition)'s
    /// auto-match), advanced by
    /// [`update_shared_transition`](Self::update_shared_transition), cleared
    /// once the consumer observes completion. Boxed for the same reason as
    /// the screen slot: the allocation exists only while a morph is in
    /// flight.
    pub(super) shared_element_transition: Option<Box<SharedElementTransition>>,
    /// Armed by [`begin_shared_transition`](Self::begin_shared_transition)
    /// (or its interactive variant): the next `set_root` captures old-side
    /// shared-element snapshots.
    pub(super) shared_armed: Option<super::shared_element::SharedArm>,
    /// Spring state recorded when an arm snap-committed a mid-flight
    /// transition, consumed by the next `set_root` (any `set_root` — an
    /// unarmed one drops it) so a reverse navigation continues the motion
    /// instead of starting from rest.
    pub(super) shared_carry: Option<super::shared_element::SharedReversalCarry>,
    /// Old-side snapshots captured during an armed `set_root`, awaiting
    /// new-endpoint resolution at the next layout.
    pub(super) shared_pending: Option<super::shared_element::PendingSharedCapture>,
}

impl ViewTree {
    // ==========================================================================
    // Construction
    // ==========================================================================

    /// Creates a new ViewTree with the given root view.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the layout tree cannot be built (e.g., node
    /// creation fails due to capacity limits).
    pub fn new(root: View) -> Result<Self, LayoutError> {
        Self::new_inner(root, None)
    }

    /// Creates a new [`ViewTree`] whose unanchored auto-keys are scoped under
    /// `scope` (for example, `"overlay:<layer-key>"`).
    ///
    /// Overlay trees share a single [`InteractionContext`](super::InteractionContext)
    /// with the main tree; scoping prevents unkeyed views inside an overlay
    /// from aliasing unkeyed views at the same structural position in the main
    /// tree or in sibling overlays.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the layout tree cannot be built.
    pub fn new_in_scope(root: View, scope: impl Into<String>) -> Result<Self, LayoutError> {
        Self::new_inner(root, Some(scope.into()))
    }

    fn new_inner(root: View, auto_key_scope: Option<String>) -> Result<Self, LayoutError> {
        let _span = tracing::debug_span!("ViewTree::new").entered();
        let now = Instant::now();
        let initial_live_content = LiveContent::of(&root);
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
            resolved_directions: HashMap::new(),
            view_to_text_node: HashMap::new(),
            key_to_id: HashMap::new(),
            view_paths: HashMap::new(),
            #[cfg(debug_assertions)]
            reported_layout_findings: HashSet::new(),
            #[cfg(debug_assertions)]
            reported_black_text: std::cell::RefCell::new(HashSet::new()),
            root_node: None,
            text_measurements: HashMap::new(),
            wrapped_text_measurements: HashMap::new(),
            // Keyed subtree reuse
            old_key_to_node: HashMap::new(),
            text_measurement_cache: HashMap::new(),
            // Incremental layout
            persistent_nodes: HashMap::new(),
            last_diff_stats: DiffStats::default(),
            // Transient pointer state
            press_owner: None,
            press_feedback: Default::default(),
            pending_touch_focus: None,
            captured_view: None,
            outside_press_overlays: Vec::new(),
            scroll_latch: None,
            drag_interaction: None,
            pan_interaction: None,
            buttons_down: 0,
            active_touch: None,
            // Render transform
            render_transform: None,
            auto_key_scope,
            cached_root_bounds: None,
            // Scroll transform
            scroll_offsets: HashMap::new(),
            node_transforms: HashMap::new(),
            content_fit_transforms: HashMap::new(),
            morph_hidden: HashSet::new(),
            // Double-click tracking
            last_click_time: now,
            last_click_pos: (0.0, 0.0),
            click_count: 0,
            double_click_interval: Duration::from_millis(500),
            double_click_distance: 4.0,
            last_click_button: 0,
            // Winit integration
            modifiers: Modifiers::default(),
            scale_factor: 1.0,
            cursor_position: (0.0, 0.0),
            has_cursor_position: false,
            #[cfg(all(target_os = "linux", feature = "platform-drm"))]
            evdev_modifiers: Default::default(),
            line_delta_multiplier: DEFAULT_LINE_DELTA_MULTIPLIER,
            scroll_momentum: false,
            last_scroll_phase: ScrollPhase::Unknown,
            last_scroll_at: now,
            rebuild_counter: 0,
            global_content_epoch: 0,
            key_content_epochs: HashMap::new(),
            reveal_request: None,
            layout_synced_at: None,
            layout_computed_at: None,
            size_springs_synced_at: None,
            animations_synced_at: None,
            presence_synced_at: None,
            measured_with_fonts: None,
            layout_viewport: None,
            viewport_changed: false,
            viewport_resized: false,
            size_springs: HashMap::new(),
            sizes_in_motion: false,
            design_tokens: crate::api::design::DesignTokens::default(),
            layout_styles_stale: false,
            scene_cache: super::scene_cache::SceneCache::new(),
            scroll_timeline_views: Vec::new(),
            user_data_views: Vec::new(),
            content_fit_views: Vec::new(),
            live_content: initial_live_content,
            scroll_offsets_changed: false,
            content_changed_after_rebuild: false,
            content_changed_keys: HashSet::new(),
            scale_changed_keys: HashSet::new(),
            offset_only_transform_keys: HashSet::new(),
            content_changed_global: false,
            #[cfg(feature = "devtools")]
            live_overrides: super::live_override::LiveOverrideMap::default(),
            presence_ghosts: Vec::new(),
            presence_exited_keys: Vec::new(),
            motion_preference: MotionPreference::default(),
            // Overlay system
            overlays: Vec::new(),
            mask_trees: HashMap::new(),
            overlay_resolver: None,
            resolver_overlay_keys: HashSet::new(),
            overlays_need_text_layout: false,
            // Screen transition
            screen_transition: None,
            retired_screen_transition_keys: Vec::new(),
            shared_element_transition: None,
            shared_armed: None,
            shared_carry: None,
            shared_pending: None,
        };
        tree.build_layout_tree()?;
        Ok(tree)
    }

    /// Rebuilds the layout tree from the view hierarchy.
    ///
    /// Uses keyed subtree reuse: views with user-provided keys reuse their
    /// existing Taffy layout nodes instead of creating new ones. This avoids
    /// allocation churn and preserves Taffy's internal layout cache.
    fn build_layout_tree(&mut self) -> Result<(), LayoutError> {
        self.build_layout_tree_inner(true)
    }

    pub(super) fn rebuild_layout_tree_in_place(&mut self) -> Result<(), LayoutError> {
        self.build_layout_tree_inner(false)
    }

    fn build_layout_tree_inner(&mut self, refresh_live_overrides: bool) -> Result<(), LayoutError> {
        let _span = tracing::debug_span!("view_tree_diff").entered();
        self.layout_styles_stale = false;

        // Phase 1: Capture ALL old NodeIds for orphan cleanup.
        let old_all_nodes = self.take_layout_nodes();
        self.key_to_id.clear();
        self.view_paths.clear();
        self.user_data_views.clear();
        self.content_fit_views.clear();
        self.resolved_directions.clear();

        // Phase 2: Auto-key assignment
        let mut initial_path = match &self.auto_key_scope {
            Some(scope) => format!("@{scope}"),
            None => String::new(),
        };
        Self::assign_auto_keys(&mut self.root, &mut initial_path);
        #[cfg(feature = "devtools")]
        if refresh_live_overrides {
            self.reapply_live_overrides();
        }
        #[cfg(not(feature = "devtools"))]
        let _ = refresh_live_overrides;

        // Phase 3: Build with reuse + incremental layout
        let old_persistent = std::mem::take(&mut self.persistent_nodes);
        let mut new_persistent = HashMap::with_capacity(old_persistent.len());
        let mut stats = DiffStats::default();
        let root_node = build_node_recursive_with_reuse(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &mut self.resolved_directions,
            &mut self.old_key_to_node,
            &old_persistent,
            &mut new_persistent,
            &mut stats,
            Overflow::Visible,
            ResolvedDirection::Ltr,
            false,
        )?;
        self.root_node = Some(root_node);
        self.persistent_nodes = new_persistent;
        self.old_key_to_node.clear();
        stats.nodes_removed = old_persistent
            .len()
            .saturating_sub(self.persistent_nodes.len());

        tracing::debug!(
            created = stats.nodes_created,
            removed = stats.nodes_removed,
            style_updated = stats.styles_changed,
            children_updated = stats.children_changed,
            fully_reused = stats.fully_reused,
            "layout diff complete"
        );
        self.last_diff_stats = stats;

        // Phase 4: Remove orphaned taffy nodes.
        self.remove_orphaned_nodes(old_all_nodes);

        // Phase 5: Populate key_to_id mapping
        let keys = Self::collect_keys_from_view(&self.root);
        for (key, id) in keys {
            self.key_to_id.insert(key, id);
        }
        self.reindex_scroll_timelines();

        // Phase 5b: Populate view_paths, user_data_views, and content_fit_views
        // in one DFS pass.
        {
            let mut path = Vec::new();
            populate_view_indices(
                &self.root,
                &mut path,
                &mut self.view_paths,
                &mut self.user_data_views,
                &mut self.content_fit_views,
            );
        }

        // Phase 5c: Mount/sync companion mask ViewTrees for views carrying `View::mask`.
        self.sync_mask_trees()?;

        // Phase 6: Record visual hashes for scene fragment caching
        self.scene_cache.begin_rebuild();
        super::tree_helpers::record_visual_hashes(
            &self.root,
            &mut self.scene_cache,
            &self.resolved_directions,
            None,
        );
        self.scene_cache.propagate_rebuild_dirty();

        // Collect live keys and finalize the rebuild phase
        let live_keys: HashSet<Cow<'static, str>> = self.key_to_id.keys().cloned().collect();
        self.scene_cache.finish_rebuild(&live_keys);

        #[cfg(debug_assertions)]
        self.debug_verify_view_paths();

        Ok(())
    }

    /// Returns the mounted mask root [`View`] for the masked view identified by
    /// `id`, if that view carries a [`View::mask`](crate::View::mask).
    pub fn mask_view_of(&self, id: ViewId) -> Option<&View> {
        self.mask_trees.get(&id).map(ViewTree::root)
    }

    /// Mounts newly attached [`View::mask`] subtrees into `self.mask_trees` and
    /// drops mask trees for views no longer present in `self.view_to_node`.
    pub(super) fn sync_mask_trees(&mut self) -> Result<(), LayoutError> {
        let tokens = self.design_tokens;
        let scale = self.scale_factor;
        let mut mounted: Vec<(ViewId, ViewTree)> = Vec::new();
        extract_mask_views_recursive(&mut self.root, tokens, scale, &mut mounted)?;
        for (id, tree) in mounted {
            self.mask_trees.insert(id, tree);
        }
        if !self.mask_trees.is_empty() {
            self.mask_trees
                .retain(|id, _| self.view_to_node.contains_key(id));
        }
        Ok(())
    }

    /// Snapshots view-to-node mappings for reuse and cleanup during rebuild.
    ///
    /// Every key participates in structural reuse: the rebuild looks it up in
    /// `old_key_to_node` and reuses the taffy node. That includes auto-keys
    /// (starting with "__"), which are positional, so inserting a sibling
    /// hands later siblings each other's nodes.
    ///
    /// Capturing auto-keys also lets their unclaimed nodes be freed after the
    /// rebuild. Without this, auto-key nodes leak on every `set_root()` call —
    /// harmless on 64-bit but causes a slotmap capacity overflow on wasm32.
    ///
    /// Called by `set_root()` BEFORE `key_to_id` is cleared.
    fn snapshot_keyed_nodes(&mut self) {
        self.old_key_to_node.clear();
        for (key, view_id) in &self.key_to_id {
            if let Some(&node_id) = self.view_to_node.get(view_id) {
                self.old_key_to_node.insert(key.clone(), node_id);
            }
        }
    }

    /// Empties the maps of the taffy nodes this tree's views own — their own
    /// and their text leaves — returning every node they held: the
    /// candidates for orphan cleanup once the tree is rebuilt.
    fn take_layout_nodes(&mut self) -> Vec<NodeId> {
        self.view_to_node
            .drain()
            .map(|(_, node)| node)
            .chain(self.view_to_text_node.drain().map(|(_, leaf)| leaf))
            .collect()
    }

    /// Frees every node in `candidates` that neither a view nor a text leaf
    /// holds any more.
    ///
    /// Parents go first: taffy's `remove` clears its children's parent
    /// references, which panics on a child that was already removed.
    fn remove_orphaned_nodes(&mut self, candidates: impl IntoIterator<Item = NodeId>) {
        let live: HashSet<NodeId> = self
            .view_to_node
            .values()
            .chain(self.view_to_text_node.values())
            .copied()
            .collect();
        let mut orphans: Vec<NodeId> = candidates
            .into_iter()
            .filter(|n| !live.contains(n))
            .collect();
        while !orphans.is_empty() {
            let orphan_set: HashSet<NodeId> = orphans.iter().copied().collect();
            let mut deferred = Vec::new();
            for node in orphans {
                let parent_is_orphan = self
                    .layout
                    .parent(node)
                    .is_some_and(|p| orphan_set.contains(&p));
                if parent_is_orphan {
                    deferred.push(node);
                } else {
                    let _ = self.layout.remove_node(node);
                }
            }
            orphans = deferred;
        }
    }

    /// Same as `snapshot_keyed_nodes` but called during `rebuild_layout_tree_with_text`
    /// to snapshot the nodes from the most recent `build_layout_tree()` call.
    fn snapshot_keyed_nodes_from_current(&mut self) {
        self.old_key_to_node.clear();
        for (key, view_id) in &self.key_to_id {
            if let Some(&node_id) = self.view_to_node.get(view_id) {
                self.old_key_to_node.insert(key.clone(), node_id);
            }
        }
    }

    /// Returns `true` if `key` should anchor a fresh structural auto-key path
    /// for its descendants: any explicit user key (`!starts_with("__")`) or
    /// named internal key (`"__split_first_..."`) that is not itself a
    /// positional auto-key (`"__"`, `"__0/1"`, `"__@..."`).
    fn is_anchor_key(key: &str) -> bool {
        match key.strip_prefix("__") {
            None => !key.is_empty(),
            Some("") => false,
            Some(rest) => {
                !rest.starts_with('@') && !rest.bytes().all(|b| b.is_ascii_digit() || b == b'/')
            }
        }
    }

    /// Assigns structural path-based keys to views that don't already have one.
    ///
    /// This ensures hover, cursor, pressed, and animation state works
    /// automatically without requiring widget authors to manually call `.key()`.
    /// Paths restart at every declared (or named internal) key
    /// (`"__@card/0/1"`), so adding wrappers or conditional siblings outside a
    /// keyed subtree never renames views inside it, and full `set_root` agrees
    /// with partial `patch_subtree`. Views with no keyed ancestor receive
    /// root-relative paths (`"__0/2/1"`), or `"__@<scope>/0/1"` when the tree
    /// was constructed with [`Self::new_in_scope`].
    fn assign_auto_keys(view: &mut View, path: &mut String) {
        if let Some(ref existing) = view.key {
            if Self::is_anchor_key(existing) {
                let mut anchored = format!("@{existing}");
                let base_len = anchored.len();
                for (i, child) in view.children.iter_mut().enumerate() {
                    anchored.push('/');
                    let _ = std::fmt::Write::write_fmt(&mut anchored, format_args!("{i}"));
                    Self::assign_auto_keys(child, &mut anchored);
                    anchored.truncate(base_len);
                }
                return;
            }
        } else {
            view.key = Some(Cow::Owned(format!("__{path}")));
        }

        let path_len = path.len();
        for (i, child) in view.children.iter_mut().enumerate() {
            if !path.is_empty() {
                path.push('/');
            }
            let _ = std::fmt::Write::write_fmt(path, format_args!("{i}"));
            Self::assign_auto_keys(child, path);
            path.truncate(path_len);
        }
    }

    /// Recursively collects stable keys from a view tree.
    fn collect_keys_from_view(view: &View) -> Vec<(Cow<'static, str>, ViewId)> {
        let mut keys = Vec::new();
        Self::collect_keys_recursive(view, &mut keys);
        keys
    }

    /// Helper to recursively collect keys.
    fn collect_keys_recursive(view: &View, keys: &mut Vec<(Cow<'static, str>, ViewId)>) {
        if let Some(ref key) = view.key {
            keys.push((key.clone(), view.id()));
        }
        for child in &view.children {
            Self::collect_keys_recursive(child, keys);
        }
    }

    /// Returns a reference to the root view.
    pub fn root(&self) -> &View {
        &self.root
    }

    /// Mutable access to the root view for post-layout resolve passes that
    /// write derived data into styles (e.g. resolved SVG textures). Kept
    /// crate-private: arbitrary mutation would desynchronize views from the
    /// built layout tree.
    pub(crate) fn root_mut(&mut self) -> &mut View {
        &mut self.root
    }

    /// The design tokens this tree's text tiers, spacing and radii resolve
    /// against.
    pub fn design_tokens(&self) -> &crate::api::design::DesignTokens {
        &self.design_tokens
    }

    /// Sets the design tokens text tiers, spacing and radii resolve against.
    ///
    /// Views entering the tree afterwards resolve as they arrive. When the
    /// tokens differ from the current ones, every view already in the tree
    /// and its overlays re-resolves, its cached scene fragments are marked
    /// dirty, and the next layout picks up the new spacing and re-measures
    /// text; the same tokens again are free.
    pub fn set_design_tokens(&mut self, tokens: crate::api::design::DesignTokens) {
        if tokens == self.design_tokens {
            return;
        }
        self.design_tokens = tokens;
        resolve_design_tokens(&mut self.root, &tokens);
        for overlay in &mut self.overlays {
            overlay.tree.set_design_tokens(tokens);
        }
        for mask_tree in self.mask_trees.values_mut() {
            mask_tree.set_design_tokens(tokens);
        }
        // The views' structure is unchanged, but the spacing their layout
        // nodes were built from moved: the next layout rebuilds the node
        // styles, reusing every node, and re-records the visual hashes so
        // every fragment whose metrics or radii moved is dirty. A new rebuild
        // generation makes the next text layout re-measure.
        self.layout_styles_stale = true;
        self.rebuild_counter += 1;
        self.global_content_epoch = self.rebuild_counter;
        self.key_content_epochs.clear();
    }

    /// Re-records every view's visual hash against the previous frame's,
    /// dirtying the scene fragments whose appearance changed in place.
    fn rerecord_visual_hashes(&mut self) {
        self.scene_cache.begin_rebuild();
        super::tree_helpers::record_visual_hashes(
            &self.root,
            &mut self.scene_cache,
            &self.resolved_directions,
            None,
        );
        self.scene_cache.propagate_rebuild_dirty();
        let live_keys: HashSet<Cow<'static, str>> = self.key_to_id.keys().cloned().collect();
        self.scene_cache.finish_rebuild(&live_keys);
    }

    /// Updates the root view and rebuilds the layout tree.
    ///
    /// Interaction state (hover, focus, pressed, selected, disabled, animations)
    /// is managed externally via [`InteractionContext`](super::InteractionContext) - it persists across
    /// rebuilds automatically since it's keyed by stable strings, not `ViewId`s.
    ///
    /// Pointer capture state is preserved for drag operations across rebuilds.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the layout tree cannot be rebuilt.
    pub fn set_root(&mut self, root: View) -> Result<(), LayoutError> {
        self.rebuild_counter += 1;
        self.global_content_epoch = self.rebuild_counter;
        self.key_content_epochs.clear();

        // Snapshot keyed nodes for reuse BEFORE clearing key_to_id
        self.snapshot_keyed_nodes();

        // Preserve captured_view, press_owner, and drag_interaction by key across rebuilds
        let old_key_to_id = std::mem::take(&mut self.key_to_id);
        let old_captured_key = self
            .captured_view
            .and_then(|id| Self::find_key_for_id(&old_key_to_id, id));
        let old_owner = self.press_owner.and_then(|owner| {
            Self::find_key_for_id(&old_key_to_id, owner.view).map(|key| (key, owner))
        });

        // Save scroll offsets keyed by stable key before clearing
        let old_scroll_offsets: Vec<_> = self
            .scroll_offsets
            .iter()
            .filter_map(|(id, offset)| {
                let key = Self::find_key_for_id(&old_key_to_id, *id)?;
                Some((key, *offset))
            })
            .collect();

        // Save node transforms keyed by stable key before clearing (same as
        // scroll offsets — a live view keeps its transform across the rebuild).
        let old_node_transforms: Vec<_> = self
            .node_transforms
            .iter()
            .filter_map(|(id, nt)| {
                let key = Self::find_key_for_id(&old_key_to_id, *id)?;
                Some((key, *nt))
            })
            .collect();

        // Clear transient state (ViewIds are about to become invalid)
        self.captured_view = None;
        self.press_owner = None;
        self.scroll_offsets.clear();
        self.node_transforms.clear();
        self.content_fit_transforms.clear();

        // Swap in the new root, keeping the old one alive for exit capture
        let mut root = root;
        resolve_design_tokens(&mut root, &self.design_tokens);
        let old_root = std::mem::replace(&mut self.root, root);

        // Capture exit ghosts for presence-managed children that vanish in
        // this rebuild. Must run before build_layout_tree: its cache cleanup
        // evicts the removed keys' scene fragments — the very primitives the
        // ghosts freeze. The saved node transforms seed a mid-fade removal's
        // ghost from the opacity it actually had.
        self.capture_presence_exits(&old_root, &old_node_transforms);

        // Shared-element capture rides the same pre-build window for the same
        // reason: the snapshots freeze scene fragments the cache cleanup is
        // about to evict. Only runs when `begin_shared_transition` armed it.
        self.capture_shared_elements(&old_root, &old_node_transforms);

        self.live_content = LiveContent::of(&self.root);
        self.build_layout_tree()?;

        // Restore captured_view by key
        if let Some(ref key) = old_captured_key
            && let Some(&new_id) = self.key_to_id.get(key)
        {
            self.captured_view = Some(new_id);
        }

        // Restore press_owner by key
        if let Some((ref key, owner)) = old_owner
            && let Some(&view) = self.key_to_id.get(key)
        {
            self.press_owner = Some(super::view_tree_events::PressOwner { view, ..owner });
        }

        // Restore scroll offsets by key
        for (key, offset) in old_scroll_offsets {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.scroll_offsets.insert(new_id, offset);
            }
        }

        // Restore node transforms by key
        for (key, nt) in old_node_transforms {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.node_transforms.insert(new_id, nt);
            }
        }

        // Remap ViewIds in the active drag interaction
        if let Some(ref mut drag) = self.drag_interaction {
            let new_key_to_id = &self.key_to_id;
            drag.remap_view_ids(|old_id| {
                // Look up the old ViewId's key, then find the new ViewId for that key
                let key = Self::find_key_for_id(&old_key_to_id, old_id)?;
                let &new_id = new_key_to_id.get(&key)?;
                Some(new_id)
            });
        }

        // Remap the pan interaction the same way; a pan whose view vanished
        // has no handler left to fire and is dropped.
        if let Some(mut pan) = self.pan_interaction.take() {
            let survived = pan.remap_view_id(|old_id| {
                let key = Self::find_key_for_id(&old_key_to_id, old_id)?;
                let &new_id = self.key_to_id.get(&key)?;
                Some(new_id)
            });
            if survived {
                self.pan_interaction = Some(pan);
            }
        }

        Ok(())
    }

    /// Replaces the subtree rooted at `key` with a new View.
    ///
    /// Only the affected subtree is processed. The rest of the tree
    /// (Taffy nodes, scene cache, interaction state) is untouched.
    ///
    /// Returns `Ok(true)` if layout properties changed (caller should call
    /// `compute_layout`), `Ok(false)` if only visual properties changed
    /// (scene cache invalidation is sufficient).
    pub fn patch_subtree(&mut self, key: &str, new_view: View) -> Result<bool, LayoutError> {
        // 1. Resolve the target ViewId and its path from the root. The path
        //    is the load-bearing handle for the entire operation: every
        //    subsequent descent into `self.root` — read or mutate — walks
        //    this path in O(depth) instead of scanning the whole tree.
        let target_id = *self
            .key_to_id
            .get(key)
            .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;
        let target_path = self
            .view_paths
            .get(&target_id)
            .cloned()
            .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;

        // 2. Gather data from the old subtree. `view_at_in` is the free-fn
        //    variant of `view_at` that can be called while other ViewTree
        //    fields are mutably borrowed — the same borrow-splitting trick
        //    the legacy `find_in` DFS used, but O(depth).
        let old_view = view_at_in(&self.root, &self.view_paths, target_id)
            .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;
        let old_layout_hash = old_view.style.layout_hash();
        let old_resolved_dir = self.resolved_direction(target_id);
        let old_excluded_from_scroll_cache = old_view.style.exclude_from_scroll_cache;
        let old_children_count = old_view.children.len();
        let old_key = old_view.key.clone();
        let old_subtree_live_content = LiveContent::of(old_view);
        let old_subtree_has_user_data = subtree_has_user_data(old_view);
        let old_subtree_has_content_fit = subtree_has_content_fit(old_view);
        let mut old_presence_candidates = super::presence::collect_presence_children(old_view);
        let mut old_subtree_keys_vec = Vec::new();
        Self::collect_keys_recursive(old_view, &mut old_subtree_keys_vec);
        let old_subtree_key_set: HashSet<Cow<'static, str>> = old_subtree_keys_vec
            .iter()
            .map(|(k, _)| k.clone())
            .collect();

        // 3. Derive the parent and its overflow from `target_path`. If the
        //    path is empty, the target *is* the root and has no parent.
        let parent_id = if target_path.is_empty() {
            None
        } else {
            // Descend along all but the last index. O(depth).
            let mut node = &self.root;
            for &i in &target_path[..target_path.len() - 1] {
                node = node
                    .children
                    .get(i)
                    .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;
            }
            Some(node.id())
        };
        let parent_view = parent_id.and_then(|pid| view_at_in(&self.root, &self.view_paths, pid));
        if let Some(parent) = parent_view
            && let Some(spec) = parent.child_animation()
            && let Some(resolved) = super::presence::resolve_presence_child(spec, old_view, 0)
        {
            old_presence_candidates.push(resolved);
        }
        let parent_overflow = parent_view
            .map(|v| v.style.overflow)
            .unwrap_or(Overflow::Visible);
        let parent_has_content_fit =
            parent_view.is_some_and(|v| v.style.content_fit_val().is_some());
        let parent_direction = parent_id
            .map(|pid| self.resolved_direction(pid))
            .unwrap_or(ResolvedDirection::Ltr);

        // Extract the auto-key path prefix for re-keying the new subtree
        let subtree_path = old_key
            .as_deref()
            .and_then(|k| k.strip_prefix("__"))
            .map(|s| s.to_owned());

        // 4. Prepare the replacement in-place: assign the target id, restore
        //    the key, and auto-key all descendants. Doing this on the owned
        //    `replacement` *before* installing it into `self.root` means we
        //    only need a single mutable descent, and `find_view_mut_recursive`
        //    disappears entirely.
        let mut replacement = new_view;
        replacement.id = target_id;
        resolve_design_tokens(&mut replacement, &self.design_tokens);

        // Preserve the old key on the replacement if it doesn't have one
        if replacement.key.is_none() {
            if let Some(ref old_k) = old_key {
                replacement.key = Some(old_k.clone());
            } else if let Some(ref path) = subtree_path {
                replacement.key = Some(Cow::Owned(format!("__{}", path)));
            }
        }

        // Auto-key children of the replacement subtree using the same
        // anchoring rule as `assign_auto_keys` so `patch_subtree` and
        // `set_root` produce identical keys.
        {
            let mut path = match replacement.key.as_deref() {
                Some(k) if Self::is_anchor_key(k) => format!("@{k}"),
                Some(k) => k.strip_prefix("__").unwrap_or(k).to_owned(),
                None => String::new(),
            };
            let base_len = path.len();
            for (i, child) in replacement.children.iter_mut().enumerate() {
                if !path.is_empty() {
                    path.push('/');
                }
                let _ = std::fmt::Write::write_fmt(&mut path, format_args!("{i}"));
                Self::assign_auto_keys(child, &mut path);
                path.truncate(base_len);
            }
        }
        #[cfg(feature = "devtools")]
        self.reapply_live_overrides_in_subtree(&mut replacement);

        // 5. Install the replacement into the tree slot via `target_path`.
        //    One mutable descent; no tree-wide scan.
        if let Some((&last, parent_indices)) = target_path.split_last() {
            let mut node = &mut self.root;
            for &i in parent_indices {
                node = node
                    .children
                    .get_mut(i)
                    .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;
            }
            let slot = node
                .children
                .get_mut(last)
                .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;
            *slot = replacement;
        } else {
            // Target is the root view itself.
            self.root = replacement;
        }

        // 6. Drop stale indices for every id in the old subtree and refresh
        //    `view_paths` for the new subtree. `key_to_id` and `view_to_node`
        //    get the same treatment; `view_paths` is dropped here and
        //    repopulated in the next step so the invariant holds from this
        //    point forward.
        let mut stale_text_leaves = Vec::new();
        let mut old_node_transforms = Vec::new();
        let mut old_content_fit_transforms = Vec::new();
        let mut old_scroll_offsets = Vec::new();
        for (k, id) in &old_subtree_keys_vec {
            self.key_to_id.remove(k);
            self.view_to_node.remove(id);
            self.resolved_directions.remove(id);
            self.view_paths.remove(id);
            stale_text_leaves.extend(self.view_to_text_node.remove(id));
            if let Some(nt) = self.node_transforms.remove(id) {
                old_node_transforms.push((k.clone(), nt));
            }
            if let Some(fit) = self.content_fit_transforms.remove(id) {
                old_content_fit_transforms.push((k.clone(), fit));
            }
            if let Some(offset) = self.scroll_offsets.remove(id) {
                old_scroll_offsets.push((k.clone(), offset));
            }
        }

        // 7. Detect layout change, repopulate `view_paths` for the new
        //    subtree, and snapshot old key→node for Taffy reuse. We do one
        //    immutable descent to the installed subtree and reuse the
        //    reference for both the layout-change check and the walk.
        let (layout_changed, root_style_layout_unchanged, new_root_node) = {
            let subtree = view_at_path(&self.root, &target_path)
                .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;

            let new_resolved_dir =
                super::tree_helpers::resolve_view_direction(parent_direction, subtree);
            let root_style_layout_unchanged = subtree.style.layout_hash() == old_layout_hash
                && new_resolved_dir == old_resolved_dir;
            let layout_changed =
                !root_style_layout_unchanged || subtree.children.len() != old_children_count;

            // Populate view_paths for every id in the new subtree, with
            // target_path as the prefix. O(component size).
            let mut walk_path = target_path.clone();
            populate_view_paths(subtree, &mut walk_path, &mut self.view_paths);

            // 8. Snapshot old key→node for Taffy reuse, then build Taffy
            //    nodes for the new subtree. The shared borrow on
            //    `&self.root` (via `subtree`) coexists with the mutable
            //    borrows on `self.layout`, `self.view_to_node`,
            //    `self.old_key_to_node`, and `self.persistent_nodes` via
            //    disjoint-field borrow splitting.
            //
            //    Surgical extraction: drain only the patched subtree's
            //    persistent entries out of `self.persistent_nodes` into a
            //    local `reuse_persistent`. Everything else stays put. The
            //    builder reads `reuse_persistent` as the reuse source and
            //    writes new entries directly back into
            //    `self.persistent_nodes`, so the cost is O(component size),
            //    not O(total tree).
            self.old_key_to_node.clear();
            let mut reuse_persistent: HashMap<Cow<'static, str>, PersistentNode> =
                HashMap::with_capacity(old_subtree_keys_vec.len());
            for (k, _) in &old_subtree_keys_vec {
                if let Some(pn) = self.persistent_nodes.remove(k) {
                    self.old_key_to_node.insert(k.clone(), pn.taffy_node);
                    reuse_persistent.insert(k.clone(), pn);
                }
            }

            let mut stats = DiffStats::default();
            let new_root_node = build_node_recursive_with_reuse(
                subtree,
                &mut self.layout,
                &mut self.view_to_node,
                &mut self.resolved_directions,
                &mut self.old_key_to_node,
                &reuse_persistent,
                &mut self.persistent_nodes,
                &mut stats,
                parent_overflow,
                parent_direction,
                parent_has_content_fit,
            )?;

            (layout_changed, root_style_layout_unchanged, new_root_node)
        };

        // 9. Update parent's Taffy children list, its text leaf first if it
        //    has one (or install the new root if we replaced the root itself).
        if let Some(parent_vid) = parent_id {
            if let Some(&parent_node) = self.view_to_node.get(&parent_vid) {
                let child_nodes: Vec<NodeId> = view_at_in(&self.root, &self.view_paths, parent_vid)
                    .map(|pv| {
                        let children = pv
                            .children
                            .iter()
                            .filter_map(|c| self.view_to_node.get(&c.id()).copied());
                        self.view_to_text_node
                            .get(&parent_vid)
                            .copied()
                            .into_iter()
                            .chain(children)
                            .collect()
                    })
                    .unwrap_or_default();
                self.layout.set_children(parent_node, &child_nodes)?;
            }
        } else {
            self.root_node = Some(new_root_node);
        }

        // 10. Remove orphaned Taffy nodes.
        //
        //    What's left in `self.old_key_to_node` after the build is the set
        //    of keys the builder did not reuse — but a key going unreused does
        //    NOT mean its node is dead. Auto-keys are positional (`__<path>`),
        //    so when siblings reorder a node gets reused under a *different*
        //    key than it was registered under; its stale old key lingers here
        //    while the node is very much alive under the new one. Freeing such
        //    a node would corrupt a live view (and, before `Layout` guarded
        //    stale ids, panic taffy). So an orphan is an old node no view or
        //    text leaf holds any more — the same definition the full-rebuild
        //    paths (`build_layout_tree`, `rebuild_layout_tree_with_text`) use.
        //    The replaced views' text leaves are candidates too: this build
        //    sizes no text, so the next text layout gives them new ones.
        let candidates: Vec<NodeId> = self
            .old_key_to_node
            .drain()
            .map(|(_, n)| n)
            .chain(stale_text_leaves)
            .collect();
        self.remove_orphaned_nodes(candidates);

        // 11. Collect new keys from the patched subtree
        if let Some(new_sub) = view_at_in(&self.root, &self.view_paths, target_id) {
            let new_keys = Self::collect_keys_from_view(new_sub);
            for (k, id) in new_keys {
                self.key_to_id.insert(k, id);
            }
        }
        self.reindex_scroll_timelines();
        let new_subtree_has_user_data =
            view_at_in(&self.root, &self.view_paths, target_id).is_some_and(subtree_has_user_data);
        if old_subtree_has_user_data || new_subtree_has_user_data {
            self.user_data_views.clear();
            collect_user_data_views(&self.root, &mut self.user_data_views);
        }
        let new_subtree_has_content_fit = view_at_in(&self.root, &self.view_paths, target_id)
            .is_some_and(subtree_has_content_fit);
        if old_subtree_has_content_fit || new_subtree_has_content_fit {
            self.content_fit_views.clear();
            collect_content_fit_views(&self.root, &mut self.content_fit_views);
        }

        // 11b. Heal transient pointer state. Step 6 invalidated every ViewId
        //      in the replaced subtree; captured_view / press_owner / an
        //      active drag may still reference one. A reactive widget that
        //      rebuilds mid-gesture (e.g. a color picker patching its keyless
        //      drag-capture layer as you drag) would otherwise strand capture
        //      on a dead view — and every subsequent pointer move dispatches
        //      to it and is silently dropped, so the drag freezes. set_root
        //      preserves these ids across full rebuilds; do the same here.
        self.captured_view = self.captured_view.and_then(|id| {
            Self::remap_patched_id(id, &self.view_paths, &old_subtree_keys_vec, &self.key_to_id)
        });
        self.press_owner = self.press_owner.and_then(|owner| {
            Self::remap_patched_id(
                owner.view,
                &self.view_paths,
                &old_subtree_keys_vec,
                &self.key_to_id,
            )
            .map(|view| super::view_tree_events::PressOwner { view, ..owner })
        });
        if let Some(mut drag) = self.drag_interaction.take() {
            drag.remap_view_ids(|id| {
                Self::remap_patched_id(id, &self.view_paths, &old_subtree_keys_vec, &self.key_to_id)
            });
            self.drag_interaction = Some(drag);
        }
        if let Some(mut pan) = self.pan_interaction.take() {
            let survived = pan.remap_view_id(|id| {
                Self::remap_patched_id(id, &self.view_paths, &old_subtree_keys_vec, &self.key_to_id)
            });
            if survived {
                self.pan_interaction = Some(pan);
            }
        }

        for (k, offset) in old_scroll_offsets {
            if let Some(&new_id) = self.key_to_id.get(&k) {
                self.scroll_offsets.insert(new_id, offset);
            }
        }
        for (k, nt) in &old_node_transforms {
            if let Some(&new_id) = self.key_to_id.get(k) {
                self.node_transforms.insert(new_id, *nt);
            }
        }
        for (k, fit) in &old_content_fit_transforms {
            if let Some(&new_id) = self.key_to_id.get(k) {
                self.content_fit_transforms.insert(new_id, *fit);
            }
        }

        // Capture exit ghosts before scene_cache evicts the vanished keys'
        // fragments. `key_to_id` already holds the patched tree's live keys.
        self.capture_patched_presence_exits(old_presence_candidates, &old_node_transforms);

        // 12. Update scene cache for the patched subtree
        let stale_keys: Vec<Cow<'static, str>> = old_subtree_key_set
            .iter()
            .filter(|k| !self.key_to_id.contains_key(k.as_ref()))
            .cloned()
            .collect();
        self.scene_cache.remove_stale_keys(&stale_keys);

        let parent_key_for_cache =
            parent_id.and_then(|pid| Self::find_key_for_id(&self.key_to_id, pid));

        self.sync_mask_trees()?;

        if let Some(subtree_view) = view_at_in(&self.root, &self.view_paths, target_id) {
            self.scene_cache.record_subtree_visual_hashes(
                subtree_view,
                &self.resolved_directions,
                parent_key_for_cache.as_ref(),
            );
        }
        self.scene_cache.propagate_rebuild_dirty();

        // 13. Update the live-content counts via subtree delta and bump
        //     the rebuild counter. The old subtree's counts were captured in
        //     step 2 from `old_view`; here we walk only the replacement
        //     subtree (O(component size)) and apply the delta to the cached
        //     counts, avoiding the O(total tree) walk that was on the
        //     partial-update hot path.
        let new_subtree_live_content = view_at_in(&self.root, &self.view_paths, target_id)
            .map(LiveContent::of)
            .unwrap_or_default();
        self.live_content
            .apply_patch(old_subtree_live_content, new_subtree_live_content);
        self.rebuild_counter += 1;
        let epoch = self.rebuild_counter;
        // Stamp ancestors along `target_path` (including the patched target)
        // plus all old and new descendant keys so untouched sibling scroll
        // containers keep their cached content-layer textures. When an
        // out-of-flow (`Position::Absolute`) `exclude_from_scroll_cache`
        // boundary lies along the path, neither visual content nor layout can
        // escape upward into an enclosing cached scroll container, so stamping
        // starts at that boundary instead of invalidating outer RTTs.
        {
            let mut ancestor_keys: Vec<Cow<'static, str>> = Vec::new();
            let mut cursor = &self.root;
            if let Some(ref k) = cursor.key {
                ancestor_keys.push(k.clone());
            }
            for (depth, &idx) in target_path.iter().enumerate() {
                if let Some(child) = cursor.children.get(idx) {
                    cursor = child;
                    let is_target = depth + 1 == target_path.len();
                    let isolates_outer_scroll = cursor.style.exclude_from_scroll_cache
                        && cursor.style.position == crate::api::Position::Absolute
                        && (!is_target
                            || (old_excluded_from_scroll_cache && root_style_layout_unchanged));
                    if isolates_outer_scroll {
                        ancestor_keys.clear();
                    }
                    if let Some(ref k) = cursor.key {
                        ancestor_keys.push(k.clone());
                    }
                } else {
                    break;
                }
            }
            for k in ancestor_keys {
                self.key_content_epochs.insert(k, epoch);
            }
            let mut new_subtree_keys = Vec::new();
            Self::collect_keys_recursive(cursor, &mut new_subtree_keys);
            for (k, _) in new_subtree_keys {
                self.key_content_epochs.insert(k, epoch);
            }
        }
        for k in old_subtree_key_set {
            self.key_content_epochs.insert(k, epoch);
        }

        #[cfg(debug_assertions)]
        {
            self.debug_verify_view_paths();
            debug_assert_eq!(
                self.live_content,
                LiveContent::of(&self.root),
                "live_content out of sync with tree after patch_subtree",
            );
        }

        Ok(layout_changed)
    }

    /// Finds the key for a ViewId by reverse lookup in a key→id map.
    pub(super) fn find_key_for_id(
        key_to_id: &HashMap<Cow<'static, str>, ViewId>,
        id: ViewId,
    ) -> Option<Cow<'static, str>> {
        key_to_id
            .iter()
            .find(|(_, v)| **v == id)
            .map(|(k, _)| k.clone())
    }

    /// Re-resolves a transient pointer-state ViewId after a subtree patch.
    ///
    /// A patch invalidates every ViewId that lived in the replaced subtree
    /// (see [`patch_subtree`](Self::patch_subtree) step 6). `captured_view`,
    /// `press_owner`, and the active drag may still point at one. This
    /// maps such an id forward:
    ///
    /// - Still in `view_paths` → it lived outside the patched subtree (or is
    ///   the patch target, whose id is reused), so it stays valid as-is.
    /// - Otherwise it pointed into the old subtree. If the view persisted
    ///   under a stable key, return its new id; if not (e.g. a keyless
    ///   capture layer), return `None` so pointer dispatch falls back to
    ///   hit-testing the live tree.
    ///
    /// Mirrors how `set_root` preserves these ids by key across full rebuilds.
    fn remap_patched_id(
        id: ViewId,
        view_paths: &HashMap<ViewId, Vec<usize>>,
        old_subtree_keys: &[(Cow<'static, str>, ViewId)],
        key_to_id: &HashMap<Cow<'static, str>, ViewId>,
    ) -> Option<ViewId> {
        if view_paths.contains_key(&id) {
            return Some(id);
        }
        old_subtree_keys
            .iter()
            .find(|(_, old_id)| *old_id == id)
            .and_then(|(k, _)| key_to_id.get(k).copied())
    }

    /// Debug-only integrity check for the `view_paths` index.
    ///
    /// Rewalks `self.root` canonically and asserts that the stored
    /// `view_paths` map matches. Catches any mismatch — stale entries,
    /// wrong paths, missing ids, extra ids — at the call site that
    /// introduced it.
    ///
    /// Called from `build_layout_tree` (after full population) and
    /// `patch_subtree` (after targeted update) under `#[cfg(debug_assertions)]`
    /// so release builds pay nothing for it.
    #[cfg(debug_assertions)]
    fn debug_verify_view_paths(&self) {
        let mut expected: HashMap<ViewId, Vec<usize>> = HashMap::new();
        let mut expected_user_data: Vec<ViewId> = Vec::new();
        let mut expected_content_fit: Vec<ViewId> = Vec::new();
        let mut path = Vec::new();
        populate_view_indices(
            &self.root,
            &mut path,
            &mut expected,
            &mut expected_user_data,
            &mut expected_content_fit,
        );
        debug_assert_eq!(
            self.view_paths, expected,
            "view_paths out of sync with tree structure",
        );
        debug_assert_eq!(
            self.user_data_views, expected_user_data,
            "user_data_views out of sync with tree structure",
        );
        debug_assert_eq!(
            self.content_fit_views, expected_content_fit,
            "content_fit_views out of sync with tree structure",
        );
    }

    /// Returns the stats from the most recent layout diff.
    ///
    /// Useful for diagnosing performance: `fully_reused` indicates how many keyed
    /// nodes avoided any Taffy calls, while `styles_changed` and `children_changed`
    /// show how much work was necessary.
    pub fn last_diff_stats(&self) -> &DiffStats {
        &self.last_diff_stats
    }

    // ==========================================================================
    // Internal Accessors (for submodules)
    // ==========================================================================

    /// Returns true if the root node has been created.
    pub(crate) fn has_root_node(&self) -> bool {
        self.root_node.is_some()
    }

    /// Gets the Taffy node for a view ID.
    pub(crate) fn get_node_for_view(&self, id: ViewId) -> Option<NodeId> {
        self.view_to_node.get(&id).copied()
    }

    /// Gets the layout for a Taffy node.
    pub(crate) fn get_layout(&self, node: NodeId) -> Result<&taffy::Layout, LayoutError> {
        self.layout.get_layout(node)
    }

    /// Gets a view's parent-relative unrounded layout box (`location` and
    /// `size` within its layout parent).
    ///
    /// Used by FLIP presence detection so ancestor scroll offsets, ancestor
    /// shifts (e.g. a disclosure group expanding above a bar), and cumulative
    /// pixel rounding never register as a child moving inside its container.
    pub(crate) fn get_local_bounds(&self, id: ViewId) -> Option<Rect> {
        let layout = self
            .layout
            .get_unrounded_layout(self.get_node_for_view(id)?)
            .ok()?;
        Some(Rect::new(
            layout.location.x,
            layout.location.y,
            layout.size.width,
            layout.size.height,
        ))
    }

    /// Returns the render transform if set.
    pub(crate) fn render_transform(&self) -> Option<&RenderTransform> {
        self.render_transform.as_ref()
    }

    /// Returns the cached root bounds.
    pub(crate) fn cached_root_bounds(&self) -> Option<Rect> {
        self.cached_root_bounds
    }

    /// Gets the current (non-interpolated) scroll offset for a view.
    pub(crate) fn get_scroll_offset_current(&self, id: ViewId) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&id).map(|o| o.current)
    }

    /// Gets the interpolated scroll offset for a view.
    pub(crate) fn get_scroll_offset_interpolated(
        &self,
        id: ViewId,
        alpha: f32,
    ) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&id).map(|o| o.interpolate(alpha))
    }

    /// A run's unbounded single-line measurement from the pre-pass, whether
    /// or not it wrapped inside its box.
    pub(crate) fn get_intrinsic_text_measurement(&self, id: ViewId) -> Option<(f32, f32)> {
        self.text_measurements.get(&id).map(|m| m.intrinsic)
    }

    /// The text measurement (width, height) a view's run is drawn against:
    /// its wrapped extent when it wrapped inside its box, else its intrinsic
    /// single-line size.
    pub(crate) fn get_text_measurement(&self, id: ViewId) -> Option<(f32, f32)> {
        self.wrapped_text_measurements
            .get(&id)
            .copied()
            .or_else(|| self.text_measurements.get(&id).map(|m| m.intrinsic))
    }

    /// Where a view's text is laid out, aligned and clipped, as insets from
    /// `layout` (the view's own laid-out box): its padding, or on a view with
    /// children the rectangle of its text leaf.
    pub(super) fn text_insets(&self, id: ViewId, layout: &taffy::Layout) -> taffy::Rect<f32> {
        let leaf = self
            .view_to_text_node
            .get(&id)
            .and_then(|&leaf| self.layout.get_layout(leaf).ok());
        super::tree_helpers::text_insets(layout, leaf)
    }

    /// Returns the content size of a view after layout.
    ///
    /// For views with `Overflow::Scroll`, this reports the total extent of
    /// child content (which may exceed the view's own size), making it
    /// suitable for computing scroll bounds. For `Overflow::Hidden` or
    /// `Overflow::Visible`, behavior depends on Taffy's layout algorithm.
    ///
    /// Returns `None` if the view is not found or layout hasn't been computed.
    pub fn content_size(&self, id: ViewId) -> Option<(f32, f32)> {
        let node = self.view_to_node.get(&id)?;
        let layout = self.layout.get_layout(*node).ok()?;
        let rect = layout.scrollable_overflow_rect;
        let width = if rect.is_reversed().x {
            layout.size.width + (-rect.left()).max(0.0)
        } else {
            rect.right()
        };
        let height = if rect.is_reversed().y {
            layout.size.height + (-rect.top()).max(0.0)
        } else {
            rect.bottom()
        };

        Some((width, height))
    }

    /// Returns the reachable `(horizontal, vertical)` scroll range of a view
    /// after layout, accounting for RTL reversed horizontal origins, borders,
    /// and scrollbar gutters via Taffy's `scroll_width`/`scroll_height`.
    pub fn scroll_range(&self, id: ViewId) -> Option<(f32, f32)> {
        let node = self.view_to_node.get(&id)?;
        let layout = self.layout.get_layout(*node).ok()?;
        Some((
            layout.scroll_width().max(0.0),
            layout.scroll_height().max(0.0),
        ))
    }

    /// Key-based equivalent of [`scroll_range`](Self::scroll_range).
    pub fn scroll_range_by_key(&self, key: &str) -> Option<(f32, f32)> {
        let id = self.key_to_id.get(key)?;
        self.scroll_range(*id)
    }

    /// Returns the content size of a view identified by its stable key.
    ///
    /// This is the key-based equivalent of [`content_size()`](Self::content_size).
    pub fn content_size_by_key(&self, key: &str) -> Option<(f32, f32)> {
        let id = self.key_to_id.get(key)?;
        self.content_size(*id)
    }
}

mod animated_scene;
pub(crate) use animated_scene::ContentCacheQuiescence;
mod layers;
mod layout_and_transforms;
mod queries;

/// Iterator over views with user data of a specific type, including computed bounds.
///
/// Created by [`ViewTree::query_user_data`].
pub struct QueryUserDataIter<'a, T> {
    tree: &'a ViewTree,
    ids: std::slice::Iter<'a, ViewId>,
    _phantom: std::marker::PhantomData<T>,
}

impl<'a, T: 'static> Iterator for QueryUserDataIter<'a, T> {
    type Item = (ViewId, Option<&'a str>, &'a T, Rect);

    fn next(&mut self) -> Option<Self::Item> {
        for &id in self.ids.by_ref() {
            let Some(view) = self.tree.view_at(id) else {
                continue;
            };
            if let Some(data) = view.get_user_data::<T>() {
                let bounds = self.tree.get_bounds(id).unwrap_or_default();
                return Some((id, view.get_key(), data, bounds));
            }
        }
        None
    }
}

/// Iterator over views with user data of a specific type, without computing layout bounds.
///
/// Created by [`ViewTree::query_user_data_views`]. Call [`ViewTree::get_bounds`]
/// lazily for matching views that need layout geometry.
pub struct QueryUserDataViewsIter<'a, T> {
    tree: &'a ViewTree,
    ids: std::slice::Iter<'a, ViewId>,
    _phantom: std::marker::PhantomData<T>,
}

impl<'a, T: 'static> Iterator for QueryUserDataViewsIter<'a, T> {
    type Item = (ViewId, Option<&'a str>, &'a T);

    fn next(&mut self) -> Option<Self::Item> {
        for &id in self.ids.by_ref() {
            let Some(view) = self.tree.view_at(id) else {
                continue;
            };
            if let Some(data) = view.get_user_data::<T>() {
                return Some((id, view.get_key(), data));
            }
        }
        None
    }
}

/// Resolves the design-token steps of `view` and every descendant against
/// `tokens`.
fn resolve_design_tokens(view: &mut View, tokens: &crate::api::design::DesignTokens) {
    view.resolve_design_tokens(tokens);
    for child in &mut view.children {
        resolve_design_tokens(child, tokens);
    }
}

/// Finds a view by ViewId using the `view_paths` index without borrowing
/// ViewTree.
///
/// This is a free function (not a method) so it can be called while holding
/// mutable borrows on other ViewTree fields — the same pattern that the
/// legacy `find_in` DFS used, but in O(depth) instead of O(tree).
pub(super) fn view_at_in<'a>(
    root: &'a View,
    view_paths: &HashMap<ViewId, Vec<usize>>,
    target_id: ViewId,
) -> Option<&'a View> {
    let path = view_paths.get(&target_id)?;
    view_at_path(root, path)
}

/// Mutable counterpart of [`view_at_in`] for in-place O(depth) updates while
/// other `ViewTree` fields are borrowed separately.
#[cfg(feature = "devtools")]
pub(super) fn view_at_mut_in<'a>(
    root: &'a mut View,
    view_paths: &HashMap<ViewId, Vec<usize>>,
    target_id: ViewId,
) -> Option<&'a mut View> {
    let path = view_paths.get(&target_id)?;
    let mut node = root;
    for &i in path {
        node = node.children.get_mut(i)?;
    }
    Some(node)
}

/// Descends `root` by the given child indices and returns the resulting view.
///
/// Pure path-based descent — no index lookup. Used by `patch_subtree` when
/// the path is already known (either from `view_paths` or from a split
/// `(parent_path, last)`). Returns `None` if any index is out of bounds.
pub(super) fn view_at_path<'a>(root: &'a View, path: &[usize]) -> Option<&'a View> {
    let mut node = root;
    for &i in path {
        node = node.children.get(i)?;
    }
    Some(node)
}

/// Walks `view` and inserts `(view_id → path)` entries into `out` for every
/// view in the subtree. `path` is the path *to* `view` from the caller's
/// frame of reference (typically `self.root`).
///
/// Used by `build_layout_tree` (full rebuild, starting from `[]`) and
/// `patch_subtree` (targeted update, starting from the patched subtree's
/// path). `path` is threaded mutably as scratch space — the recursion
/// pushes each child index, recurses, then pops.
pub(super) fn populate_view_paths(
    view: &View,
    path: &mut Vec<usize>,
    out: &mut HashMap<ViewId, Vec<usize>>,
) {
    out.insert(view.id(), path.clone());
    for (i, child) in view.children.iter().enumerate() {
        path.push(i);
        populate_view_paths(child, path, out);
        path.pop();
    }
}

/// Walks `view` in depth-first pre-order, recording every view's path in
/// `paths`, every view carrying `user_data` in `user_data_views`, and every
/// `Style::content_fit` container in `content_fit_views`.
fn populate_view_indices(
    view: &View,
    path: &mut Vec<usize>,
    paths: &mut HashMap<ViewId, Vec<usize>>,
    user_data_views: &mut Vec<ViewId>,
    content_fit_views: &mut Vec<ViewId>,
) {
    paths.insert(view.id(), path.clone());
    if view.user_data.is_some() {
        user_data_views.push(view.id());
    }
    if view.style.content_fit_val().is_some() {
        content_fit_views.push(view.id());
    }
    for (i, child) in view.children.iter().enumerate() {
        path.push(i);
        populate_view_indices(child, path, paths, user_data_views, content_fit_views);
        path.pop();
    }
}

/// Returns whether `view` or any descendant carries `user_data`.
fn subtree_has_user_data(view: &View) -> bool {
    if view.user_data.is_some() {
        return true;
    }
    view.children.iter().any(subtree_has_user_data)
}

/// Collects every `ViewId` carrying `user_data` under `view` in depth-first pre-order.
fn collect_user_data_views(view: &View, out: &mut Vec<ViewId>) {
    if view.user_data.is_some() {
        out.push(view.id());
    }
    for child in &view.children {
        collect_user_data_views(child, out);
    }
}

/// Returns whether `view` or any descendant declares `Style::content_fit`.
fn subtree_has_content_fit(view: &View) -> bool {
    if view.style.content_fit_val().is_some() {
        return true;
    }
    view.children.iter().any(subtree_has_content_fit)
}

/// Collects every `Style::content_fit` container under `view` in depth-first pre-order.
fn collect_content_fit_views(view: &View, out: &mut Vec<ViewId>) {
    if view.style.content_fit_val().is_some() {
        out.push(view.id());
    }
    for child in &view.children {
        collect_content_fit_views(child, out);
    }
}

/// Views in a subtree whose pixels change from frame to frame without a
/// rebuild — what content caches must not hold.
///
/// Maintained incrementally by `ViewTree::new`, `set_root`, and
/// `patch_subtree` (via old/new subtree deltas) so per-container quiescence
/// can map each live view to only the scroll container(s) that enclose or sit
/// inside it, instead of disabling every scroll cache in the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LiveContent {
    /// Views running a [`ContinuousAnimation`](crate::api::ContinuousAnimation)
    /// or continuous [`GpuCanvas`](crate::api::GpuCanvas).
    continuous_animations: HashSet<ViewId>,
    /// Views showing a foreign texture or [`GpuCanvas`](crate::api::GpuCanvas).
    foreign_textures: HashSet<ViewId>,
}

impl LiveContent {
    /// Collects live views in `view` and its descendants.
    fn of(view: &View) -> Self {
        let mut live = Self::default();
        live.collect_into(view);
        live
    }

    fn collect_into(&mut self, view: &View) {
        if view.animation.is_some()
            || view
                .gpu_canvas
                .as_ref()
                .is_some_and(crate::api::GpuCanvas::is_continuous)
        {
            self.continuous_animations.insert(view.id());
        }
        if view.foreign_texture_id.is_some() || view.gpu_canvas.is_some() {
            self.foreign_textures.insert(view.id());
        }
        for child in &view.children {
            self.collect_into(child);
        }
    }

    /// Replaces a patched subtree's `old` live views with `new` in place.
    fn apply_patch(&mut self, old: Self, new: Self) {
        for id in &old.continuous_animations {
            self.continuous_animations.remove(id);
        }
        for id in &old.foreign_textures {
            self.foreign_textures.remove(id);
        }
        self.continuous_animations.extend(new.continuous_animations);
        self.foreign_textures.extend(new.foreign_textures);
    }
}

/// Walks `view` recursively, moving any unmounted [`View::mask`] subtrees into
/// freshly constructed companion [`ViewTree`]s configured with `tokens` and
/// `scale`.
fn extract_mask_views_recursive(
    view: &mut View,
    tokens: crate::api::design::DesignTokens,
    scale: f32,
    out: &mut Vec<(ViewId, ViewTree)>,
) -> Result<(), LayoutError> {
    if let Some(mask_view) = view.view_mask.as_deref_mut().and_then(|m| m.view.take()) {
        let mut mask_tree = ViewTree::new(mask_view)?;
        mask_tree.set_design_tokens(tokens);
        mask_tree.set_scale_factor(scale);
        out.push((view.id(), mask_tree));
    }
    for child in &mut view.children {
        extract_mask_views_recursive(child, tokens, scale, out)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "view_tree_tests/mod.rs"]
mod view_tree_tests;
