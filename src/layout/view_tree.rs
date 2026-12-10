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
    ClippedQuadGroup, LayoutError, NodeTransform, PositionedText, Rect, RenderTransform,
};
use super::view_tree_hit_test;
use crate::api::events::{Modifiers, ScrollPhase};
use crate::api::{Adjustments, MotionPreference, Overflow, Quad, Style, View, ViewId};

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
///
/// # Text Content Support
///
/// Views can have associated text content that affects intrinsic sizing.
/// Use [`compute_layout_with_text`](Self::compute_layout_with_text) instead of
/// [`compute_layout`](Self::compute_layout) to enable text measurement, then
/// use [`generate_text`](Self::generate_text) to produce text instances.
pub struct ViewTree {
    /// The root view
    pub(super) root: View,
    /// Taffy layout engine
    pub(super) layout: Layout,
    /// Mapping from ViewId to Taffy NodeId
    pub(super) view_to_node: HashMap<ViewId, NodeId>,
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
    /// View that has captured all pointer events (for drag operations)
    pub(super) captured_view: Option<ViewId>,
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
    rebuild_counter: u64,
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
    /// The measurer's [`font_generation`](TextMeasurer::font_generation) at
    /// the latest text layout: the fonts every cached text size, and every
    /// scene fragment positioned by one, was measured against.
    measured_with_fonts: Option<u64>,

    /// The viewport of the latest main-tree layout, and whether it differed
    /// from the one before. Size transitions read it: a size that changed
    /// because the window did tracks the window edge instead of springing.
    layout_viewport: Option<(f32, f32)>,
    pub(super) viewport_changed: bool,

    /// Size-transition springs for views that opted in with
    /// [`View::animate_size`](crate::View::animate_size), by key (see
    /// `size_transition`).
    pub(super) size_springs: HashMap<Cow<'static, str>, super::size_transition::SizeSpring>,

    /// Whether a size spring moved this frame's layout, including the frame
    /// it landed on.
    pub(super) sizes_in_motion: bool,

    /// The design tokens text tiers resolve against. Views are resolved as
    /// they enter the tree, and all of them again when the tokens change.
    design_tokens: crate::api::design::DesignTokens,

    /// Set when a token change re-resolved spacing the layout tree's node
    /// styles were built from; the next layout rebuilds them.
    layout_styles_stale: bool,

    // === Scene Fragment Cache ===
    /// Caches the scene output (quads + text) of keyed subtrees across frames.
    /// Clean subtrees reuse cached output, skipping full subtree traversal.
    pub(super) scene_cache: super::scene_cache::SceneCache,

    /// Views carrying a scroll timeline or scroll keyframes, rebuilt with
    /// `key_to_id`, so the per-frame timeline drive touches only them.
    pub(super) scroll_timeline_views: Vec<ViewId>,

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

    // === Presence Animation ===
    /// Exit ghosts: frozen subtrees of presence-managed children whose keys
    /// left the tree, still animating out. Captured by `set_root` from the
    /// scene cache, ticked by `update_presence_ghosts`, rendered by the ghost
    /// pass. They live here (not on [`InteractionContext`]) because they have
    /// no key in the live tree for the prune to see.
    pub(super) presence_ghosts: Vec<super::presence::Ghost>,

    /// Presence keys whose views left this tree in a rebuild, not yet released
    /// from the [`InteractionContext`]. Exit detection runs where the context
    /// isn't reachable (`set_root`, `set_overlay`, overlay removal), so the
    /// keys are recorded here and drained by the context's next presence tick.
    /// Without the release, a key removed mid-enter would hold its frozen
    /// spring — and the redraw loop — open forever.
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
    /// Resolver for discovering overlay registrations during layout.
    ///
    /// When set, `compute_layout_with_text` automatically discovers overlays
    /// via `query_user_data` and creates corresponding layers.
    pub(super) overlay_resolver: Option<Box<dyn OverlayResolver>>,
    /// Keys of overlays managed by the resolver (so cleanup doesn't remove manual overlays).
    resolver_overlay_keys: HashSet<String>,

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
        let _span = tracing::debug_span!("ViewTree::new").entered();
        let now = Instant::now();
        let initial_live_content = LiveContent::of(&root);
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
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
            captured_view: None,
            scroll_latch: None,
            drag_interaction: None,
            pan_interaction: None,
            buttons_down: 0,
            active_touch: None,
            // Render transform
            render_transform: None,
            cached_root_bounds: None,
            // Scroll transform
            scroll_offsets: HashMap::new(),
            node_transforms: HashMap::new(),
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
            #[cfg(all(target_os = "linux", feature = "platform-drm"))]
            evdev_modifiers: Default::default(),
            line_delta_multiplier: DEFAULT_LINE_DELTA_MULTIPLIER,
            scroll_momentum: false,
            last_scroll_phase: ScrollPhase::Unknown,
            last_scroll_at: now,
            rebuild_counter: 0,
            reveal_request: None,
            layout_synced_at: None,
            measured_with_fonts: None,
            layout_viewport: None,
            viewport_changed: false,
            size_springs: HashMap::new(),
            sizes_in_motion: false,
            design_tokens: crate::api::design::DesignTokens::default(),
            layout_styles_stale: false,
            scene_cache: super::scene_cache::SceneCache::new(),
            scroll_timeline_views: Vec::new(),
            live_content: initial_live_content,
            scroll_offsets_changed: false,
            content_changed_after_rebuild: false,
            presence_ghosts: Vec::new(),
            presence_exited_keys: Vec::new(),
            motion_preference: MotionPreference::default(),
            // Overlay system
            overlays: Vec::new(),
            overlay_resolver: None,
            resolver_overlay_keys: HashSet::new(),
            // Screen transition
            screen_transition: None,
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
        let _span = tracing::debug_span!("view_tree_diff").entered();
        self.layout_styles_stale = false;

        // Phase 1: Capture ALL old NodeIds for orphan cleanup.
        let old_all_nodes = self.take_layout_nodes();
        self.key_to_id.clear();
        self.view_paths.clear();

        // Phase 2: Auto-key assignment
        Self::assign_auto_keys(&mut self.root, &mut String::new());

        // Phase 3: Build with reuse + incremental layout
        let old_persistent = std::mem::take(&mut self.persistent_nodes);
        let mut new_persistent = HashMap::with_capacity(old_persistent.len());
        let mut stats = DiffStats::default();
        let root_node = build_node_recursive_with_reuse(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &mut self.old_key_to_node,
            &old_persistent,
            &mut new_persistent,
            &mut stats,
            Overflow::Visible,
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

        // Phase 5b: Populate view_paths — maps every ViewId in the tree to
        // its path (a sequence of child indices) from self.root. Gives
        // O(depth) id→&View access via `view_at` / `view_at_in` and powers
        // the O(depth) `patch_subtree` and `find_parent` implementations.
        {
            let mut path = Vec::new();
            populate_view_paths(&self.root, &mut path, &mut self.view_paths);
        }

        // Phase 6: Record visual hashes for scene fragment caching
        self.scene_cache.begin_rebuild();
        super::tree_helpers::record_visual_hashes(&self.root, &mut self.scene_cache, None);
        self.scene_cache.propagate_rebuild_dirty();

        // Collect live keys and finalize the rebuild phase
        let live_keys: HashSet<Cow<'static, str>> = self.key_to_id.keys().cloned().collect();
        self.scene_cache.finish_rebuild(&live_keys);

        #[cfg(debug_assertions)]
        self.debug_verify_view_paths();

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

    /// Assigns path-based keys to interactive views that don't already have one.
    ///
    /// This ensures hover, cursor, pressed, and animation state works automatically
    /// without requiring widget authors to manually call `.key()`. Keys are derived
    /// from tree position (e.g., `"__0/2/1"`) so they're stable across rebuilds
    /// as long as the tree structure doesn't change.
    fn assign_auto_keys(view: &mut View, path: &mut String) {
        if view.key.is_none() {
            view.key = Some(Cow::Owned(format!("__{}", path)));
        }

        let path_len = path.len();
        for (i, child) in view.children.iter_mut().enumerate() {
            if !path.is_empty() {
                path.push('/');
            }
            // Use itoa-style formatting for speed, but format! is fine for correctness
            path.push_str(&i.to_string());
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
        // The views' structure is unchanged, but the spacing their layout
        // nodes were built from moved: the next layout rebuilds the node
        // styles, reusing every node, and re-records the visual hashes so
        // every fragment whose metrics or radii moved is dirty. A new rebuild
        // generation makes the next text layout re-measure.
        self.layout_styles_stale = true;
        self.rebuild_counter += 1;
    }

    /// Re-records every view's visual hash against the previous frame's,
    /// dirtying the scene fragments whose appearance changed in place.
    fn rerecord_visual_hashes(&mut self) {
        self.scene_cache.begin_rebuild();
        super::tree_helpers::record_visual_hashes(&self.root, &mut self.scene_cache, None);
        self.scene_cache.propagate_rebuild_dirty();
        let live_keys: HashSet<Cow<'static, str>> = self.key_to_id.keys().cloned().collect();
        self.scene_cache.finish_rebuild(&live_keys);
    }

    /// Updates the root view and rebuilds the layout tree.
    ///
    /// Interaction state (hover, focus, pressed, selected, disabled, animations)
    /// is managed externally via [`InteractionContext`] - it persists across
    /// rebuilds automatically since it's keyed by stable strings, not `ViewId`s.
    ///
    /// Pointer capture state is preserved for drag operations across rebuilds.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the layout tree cannot be rebuilt.
    pub fn set_root(&mut self, root: View) -> Result<(), LayoutError> {
        self.rebuild_counter += 1;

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
        let old_children_count = old_view.children.len();
        let old_key = old_view.key.clone();
        let old_subtree_live_content = LiveContent::of(old_view);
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
        let parent_overflow = parent_id
            .and_then(|pid| view_at_in(&self.root, &self.view_paths, pid))
            .map(|v| v.style.overflow)
            .unwrap_or(Overflow::Visible);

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

        // Auto-key children of the replacement subtree
        {
            let child_path_prefix = if let Some(ref k) = replacement.key {
                k.strip_prefix("__").unwrap_or(k.as_ref()).to_owned()
            } else {
                String::new()
            };
            for (i, child) in replacement.children.iter_mut().enumerate() {
                let mut path = child_path_prefix.clone();
                if !path.is_empty() {
                    path.push('/');
                }
                path.push_str(&i.to_string());
                Self::assign_auto_keys(child, &mut path);
            }
        }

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
        for (k, id) in &old_subtree_keys_vec {
            self.key_to_id.remove(k);
            self.view_to_node.remove(id);
            self.view_paths.remove(id);
            stale_text_leaves.extend(self.view_to_text_node.remove(id));
        }

        // 7. Detect layout change, repopulate `view_paths` for the new
        //    subtree, and snapshot old key→node for Taffy reuse. We do one
        //    immutable descent to the installed subtree and reuse the
        //    reference for both the layout-change check and the walk.
        let (layout_changed, new_root_node) = {
            let subtree = view_at_path(&self.root, &target_path)
                .ok_or_else(|| LayoutError::KeyNotFound(key.to_owned()))?;

            let layout_changed = subtree.style.layout_hash() != old_layout_hash
                || subtree.children.len() != old_children_count;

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
                &mut self.old_key_to_node,
                &reuse_persistent,
                &mut self.persistent_nodes,
                &mut stats,
                parent_overflow,
            )?;

            (layout_changed, new_root_node)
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

        // 12. Update scene cache for the patched subtree
        let stale_keys: Vec<Cow<'static, str>> = old_subtree_key_set
            .iter()
            .filter(|k| !self.key_to_id.contains_key(k.as_ref()))
            .cloned()
            .collect();
        self.scene_cache.remove_stale_keys(&stale_keys);

        let parent_key_for_cache =
            parent_id.and_then(|pid| Self::find_key_for_id(&self.key_to_id, pid));

        if let Some(subtree_view) = view_at_in(&self.root, &self.view_paths, target_id) {
            self.scene_cache
                .record_subtree_visual_hashes(subtree_view, parent_key_for_cache.as_ref());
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
        self.live_content = self
            .live_content
            .patched(old_subtree_live_content, new_subtree_live_content);
        self.rebuild_counter += 1;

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
    fn find_key_for_id(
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
        let mut path = Vec::new();
        populate_view_paths(&self.root, &mut path, &mut expected);
        debug_assert_eq!(
            self.view_paths, expected,
            "view_paths out of sync with tree structure",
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

        Some((
            layout.scrollable_overflow_rect.right(),
            layout.scrollable_overflow_rect.bottom(),
        ))
    }

    /// Returns the content size of a view identified by its stable key.
    ///
    /// This is the key-based equivalent of [`content_size()`](Self::content_size).
    pub fn content_size_by_key(&self, key: &str) -> Option<(f32, f32)> {
        let id = self.key_to_id.get(key)?;
        self.content_size(*id)
    }

    // ==========================================================================
    // Layout Computation
    // ==========================================================================

    /// Computes the layout for the given available space.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if layout computation fails.
    pub fn compute_layout(&mut self, width: f32, height: f32) -> Result<(), LayoutError> {
        let _span = tracing::trace_span!("ViewTree::compute_layout", width, height).entered();
        // Auto-invalidate scene cache when viewport dimensions change (resize).
        // Cached fragments have baked-in clip rects from the old viewport.
        self.scene_cache
            .invalidate_if_viewport_changed(width, height);
        if self.layout_styles_stale {
            self.snapshot_keyed_nodes_from_current();
            self.build_layout_tree()?;
        }
        if let Some(root) = self.root_node {
            self.layout.compute(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
            )?;
        }
        self.update_cached_bounds();
        #[cfg(debug_assertions)]
        self.lint_layout();

        // An armed rebuild's shared-element matches resolve here — the first
        // point the new tree's bounds exist (text-free layout path).
        self.resolve_shared_pending();
        Ok(())
    }

    /// Computes layout with text measurement support.
    ///
    /// This method extends [`compute_layout`](Self::compute_layout) by measuring
    /// text content to determine intrinsic sizes for Views with text.
    ///
    /// # Arguments
    ///
    /// * `width` - Available width in logical pixels
    /// * `height` - Available height in logical pixels
    /// * `text_measurer` - Implementation of [`TextMeasurer`] for measuring text
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if layout computation fails.
    pub fn compute_layout_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        let _span =
            tracing::trace_span!("ViewTree::compute_layout_with_text", width, height).entered();
        self.compute_layout_with_text_internal(width, height, text_measurer)?;
        self.layout_overlays_with_text(width, height, text_measurer)
    }

    /// Resolves the overlay layers against the main tree's current bounds,
    /// reconciles the open and closing set, and lays every overlay tree out.
    pub(super) fn layout_overlays_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        if let Some(resolver) = self.overlay_resolver.take() {
            // Call resolver with shared reference to self
            let layers = resolver.resolve(self, text_measurer, (width, height));

            // Discover/advance a screen transition through the same shared
            // reference, before any slot mutation so it sees the live state.
            let screen_resolution =
                resolver.resolve_screen_transition(self, text_measurer, (width, height));

            // Put resolver back
            self.overlay_resolver = Some(resolver);

            // Apply the screen-transition resolution.
            match screen_resolution {
                ScreenTransitionResolution::Begin(transition) => {
                    self.begin_screen_transition(*transition);
                }
                ScreenTransitionResolution::Drive(progress) => {
                    self.set_screen_transition_progress(progress);
                }
                ScreenTransitionResolution::Release(velocity) => {
                    self.release_screen_transition(velocity);
                }
                ScreenTransitionResolution::Keep => {}
                ScreenTransitionResolution::Clear => {
                    self.screen_transition = None;
                }
            }

            // Track which overlays the resolver still declares this frame.
            let active_keys: HashSet<String> = layers.iter().map(|l| l.key.clone()).collect();

            // Reconcile the closing set. A resolver-owned overlay that just went
            // undeclared begins its exit animation — kept, with its last-built
            // tree frozen (its content closure can't re-run once undeclared) —
            // instead of being dropped the same frame. One that re-appears
            // mid-exit cancels its close and springs back open from its current
            // progress. Disjoint field borrows: `was_resolver` borrows
            // `resolver_overlay_keys`, the loop borrows `overlays`.
            let was_resolver = &self.resolver_overlay_keys;
            for o in self.overlays.iter_mut() {
                let declared = active_keys.contains(&o.key);
                if was_resolver.contains(&o.key) && !declared && !o.is_closing {
                    o.is_closing = true; // undeclared → exit-animate
                } else if o.is_closing && declared {
                    o.is_closing = false; // re-shown mid-exit → reverse to open
                }
            }

            // A child closes with its parent even while the resolver still
            // declares it.
            let closing: HashSet<String> = self
                .overlays
                .iter()
                .filter(|o| o.is_closing)
                .map(|o| o.key.clone())
                .collect();
            for o in self.overlays.iter_mut() {
                if !o.is_closing && o.parent.as_ref().is_some_and(|p| closing.contains(p)) {
                    o.is_closing = true;
                }
            }

            // Keep declared overlays, in-flight exits, and manually-managed
            // overlays. Settled exits are removed by `update_overlay_animations`
            // once `is_closing && animation_progress < 0.01`.
            self.overlays.retain(|o| {
                active_keys.contains(&o.key) || o.is_closing || !was_resolver.contains(&o.key)
            });
            self.drop_orphaned_overlays();

            // Update the set of resolver-managed keys.
            self.resolver_overlay_keys = active_keys;

            // Add/update active overlays (set_overlay migrates spring / progress /
            // is_closing across the rebuild).
            for layer in layers {
                self.set_overlay(layer);
            }
        }

        // Manually-set overlays are laid out here too, so they get text
        // measurement. Each lays out at its own box — an edge-anchored drawer is
        // `size`-wide, a sheet is `detent`-tall — so width/height-percent content
        // fills that box rather than stretching to the whole window. Manual
        // overlays without a declared box default to the viewport.
        for overlay in &mut self.overlays {
            let (ow, oh) = overlay.layout_size.unwrap_or((width, height));
            overlay
                .tree
                .compute_layout_with_text_internal(ow, oh, text_measurer)?;
        }

        Ok(())
    }

    /// Internal layout computation without overlay resolution.
    ///
    /// This is called by `compute_layout_with_text` and can be used directly
    /// when you don't want automatic overlay discovery.
    fn compute_layout_with_text_internal<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        self.layout_main_with_text(width, height, text_measurer)?;
        self.finish_layout_with_text(text_measurer);
        Ok(())
    }

    /// Lays this tree out as written, rebuilding the layout tree first if the
    /// views changed since it was last synced.
    pub(super) fn layout_main_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        self.viewport_changed =
            self.layout_viewport.replace((width, height)) != Some((width, height));
        // Auto-invalidate scene cache when viewport dimensions change (resize).
        self.scene_cache
            .invalidate_if_viewport_changed(width, height);
        // New fonts (a fallback font arriving) reshape text the tree has not
        // changed: every cached size, the sizes baked into taffy, and the
        // positions fragments baked from them are the old fonts'.
        let fonts = text_measurer.font_generation();
        if self
            .measured_with_fonts
            .replace(fonts)
            .is_some_and(|measured| measured != fonts)
        {
            self.text_measurement_cache.clear();
            self.scene_cache.clear_fragments();
            self.layout_synced_at = None;
        }
        // A tree unchanged since the last text layout already has every
        // intrinsic size baked into its taffy styles: this frame is a
        // relayout (resize, animation, scroll), not a rebuild.
        if self.layout_synced_at == Some(self.rebuild_counter) {
            tracing::trace!(
                rebuild = self.rebuild_counter,
                "layout tree unchanged; relayout only"
            );
        } else {
            // `build_layout_tree` records visual hashes itself; the text
            // rebuild does not, so a token change re-records them here.
            let tokens_changed = self.layout_styles_stale;
            self.measure_text_runs(text_measurer);
            self.rebuild_layout_tree_with_text()?;
            self.layout_synced_at = Some(self.rebuild_counter);
            if tokens_changed {
                self.rerecord_visual_hashes();
            }
        }

        self.run_layout_with_text(width, height, text_measurer)?;
        #[cfg(debug_assertions)]
        self.lint_layout();
        Ok(())
    }

    /// Runs the layout algorithm over the synced layout tree, measuring
    /// wrapping text, and refreshes everything read from its result.
    pub(super) fn run_layout_with_text<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        if let Some(root) = self.root_node {
            self.layout.compute_with_text_measurer(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
                text_measurer,
            )?;
        }
        self.refresh_wrapped_text_measurements(text_measurer);
        self.update_cached_bounds();
        Ok(())
    }

    /// The tail of a main-tree layout that reads its final bounds.
    pub(super) fn finish_layout_with_text<M: TextMeasurer>(&mut self, text_measurer: &mut M) {
        // An armed rebuild's shared-element matches resolve here — the first
        // point the new tree's bounds exist.
        self.resolve_shared_pending();
        // Opted heroes reflow their scratch subtrees at this frame's
        // interpolated box, now that a text measurer is in hand (the text-free
        // `compute_layout` tail cannot, and leaves them on the cross-fade
        // substrate).
        self.reflow_shared_morphs(text_measurer);
    }

    /// Re-lays every [`Relayout`](crate::api::TransitionContent::Relayout)
    /// endpoint of the in-flight shared-element transition out at this frame's
    /// interpolated box, regenerating its frozen fragment so text reflows and
    /// children track the box.
    ///
    /// Runs only where a text measurer exists — the text-layout tail — because
    /// reflow *is* text shaping. Each opted endpoint owns a standalone scratch
    /// [`ViewTree`](Self) (see
    /// [`MorphScratch`](super::shared_element::MorphScratch)); this drives it
    /// through one layout + scene generation at neutral interaction state (the
    /// screen-freeze rule) and installs the result as the endpoint's fragment.
    /// The morph then composites it with an identity-scale rect-map (no
    /// anisotropic stretch), cross-fading against the other endpoint exactly as
    /// a frozen fragment would.
    fn reflow_shared_morphs<M: TextMeasurer>(&mut self, text_measurer: &mut M) {
        let Some(transition) = self.shared_element_transition.as_deref_mut() else {
            return;
        };
        if transition.relayout.is_empty() {
            return;
        }
        let progress = transition.progress;
        let neutral = super::InteractionContext::new();
        for (morph, scratch) in transition
            .morphs
            .iter_mut()
            .zip(transition.relayout.iter_mut())
        {
            if !scratch.is_active() {
                continue;
            }
            let rect = morph.sample(progress).rect;
            if let Some(tree) = scratch.to.as_deref_mut()
                && let Some(fragment) = tree.reflow_endpoint_fragment(rect, &neutral, text_measurer)
            {
                morph.to.fragment = fragment;
                morph.to_content_bound = true;
            }
            if let Some(tree) = scratch.from.as_deref_mut()
                && let Some(fragment) = tree.reflow_endpoint_fragment(rect, &neutral, text_measurer)
            {
                morph.from.fragment = fragment;
            }
        }
    }

    /// Lays this (scratch) tree's hero root out at `rect`'s size and freezes
    /// its scene into a [`FrozenFragment`](super::shared_element::FrozenFragment).
    ///
    /// The hero's own declared width/height are overridden to the interpolated
    /// box so its *children* reflow within it; the tree lays out at the origin,
    /// so the fragment is in `(0, 0, w, h)` space and the morph places it with a
    /// unit-scale rect-map. Returns `None` if layout fails (the endpoint keeps
    /// its previous fragment for the frame).
    fn reflow_endpoint_fragment<M: TextMeasurer>(
        &mut self,
        rect: Rect,
        state: &super::InteractionContext,
        text_measurer: &mut M,
    ) -> Option<super::shared_element::FrozenFragment> {
        let w = rect.width.max(0.0);
        let h = rect.height.max(0.0);
        self.root.style.width = crate::api::Dimension::Px(w);
        self.root.style.height = crate::api::Dimension::Px(h);
        // The root's layout style just changed under the built taffy tree.
        self.layout_synced_at = None;
        self.compute_layout_with_text_internal(w, h, text_measurer)
            .ok()?;
        // Uncached: the scratch tree's layout positions change every frame as
        // the box interpolates, so a fragment-cache replay would bake stale
        // positions. The subtree is one hero — regenerating it whole is cheap.
        let scene = self.generate_clipped_scene_uncached(state, 1.0);
        Some(super::shared_element::FrozenFragment::from_scene(
            scene,
            Rect::new(0.0, 0.0, w, h),
        ))
    }

    /// The sizing pre-pass: measures every non-empty text run unbounded — the
    /// intrinsic size flex sizing wants — and records it by view. Runs whose
    /// text and font are unchanged reuse their keyed cache entry; entries for
    /// runs the tree no longer has are dropped with the old cache.
    fn measure_text_runs<M: TextMeasurer>(&mut self, text_measurer: &mut M) {
        self.text_measurements.clear();
        let mut stale = std::mem::take(&mut self.text_measurement_cache);
        let mut live = HashMap::with_capacity(stale.len());
        measure_text_runs(
            &self.root,
            text_measurer,
            &mut stale,
            &mut live,
            &mut self.text_measurements,
        );
        self.text_measurement_cache = live;
    }

    /// Re-measures wrapping text at its final laid-out content width.
    ///
    /// The pre-pass measures every text run unbounded and stores that in
    /// `text_measurements`. Taffy then wraps the run inside its resolved box
    /// via the measure closure, so the *box* is right, but the intrinsic
    /// measurement still describes a single line. The renderer aligns
    /// against the stored value ([`TextAlign`] / [`TextValign`]), so a
    /// message that wraps to two lines would be centered as if it were one —
    /// drawn half a line too low. Measuring at the final width into
    /// `wrapped_text_measurements` keeps alignment true. Runs that fit their
    /// box get no entry (no extra measure calls) and read as intrinsic.
    ///
    /// [`TextAlign`]: crate::api::text_content::TextAlign
    /// [`TextValign`]: crate::api::text_content::TextValign
    fn refresh_wrapped_text_measurements<M: TextMeasurer>(&mut self, text_measurer: &mut M) {
        self.wrapped_text_measurements.clear();
        measure_wrapped_runs(
            &self.root,
            text_measurer,
            &self.layout,
            &self.view_to_node,
            &self.view_to_text_node,
            &self.text_measurements,
            &mut self.wrapped_text_measurements,
        );
    }

    /// Rebuilds the layout tree, applying text measurements as intrinsic sizes.
    ///
    /// Uses keyed subtree reuse when user-provided keys are present.
    fn rebuild_layout_tree_with_text(&mut self) -> Result<(), LayoutError> {
        let _span = tracing::debug_span!("view_tree_diff_with_text").entered();
        self.layout_styles_stale = false;

        // Phase 1: Snapshot old state for reuse + capture all old NodeIds for cleanup
        self.snapshot_keyed_nodes_from_current();
        let old_all_nodes = self.take_layout_nodes();
        self.key_to_id.clear();

        // Phase 2: Build with reuse + text measurements + incremental layout
        let old_persistent = std::mem::take(&mut self.persistent_nodes);
        let mut new_persistent = HashMap::with_capacity(old_persistent.len());
        let mut stats = DiffStats::default();
        let root_node = build_node_with_text_recursive_with_reuse(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &mut self.view_to_text_node,
            &self.text_measurements,
            &mut self.old_key_to_node,
            &old_persistent,
            &mut new_persistent,
            &mut stats,
            Overflow::Visible,
        )?;
        self.root_node = Some(root_node);
        self.persistent_nodes = new_persistent;
        self.old_key_to_node.clear();

        tracing::debug!(
            created = stats.nodes_created,
            style_updated = stats.styles_changed,
            children_updated = stats.children_changed,
            fully_reused = stats.fully_reused,
            "layout diff with text complete"
        );
        self.last_diff_stats = stats;

        // Phase 3: Remove orphaned taffy nodes.
        self.remove_orphaned_nodes(old_all_nodes);

        // Phase 4: Populate key_to_id mapping
        let keys = Self::collect_keys_from_view(&self.root);
        for (key, id) in keys {
            self.key_to_id.insert(key, id);
        }
        self.reindex_scroll_timelines();

        Ok(())
    }

    // ==========================================================================
    // Render Transform
    // ==========================================================================

    /// Sets a transform to apply when generating render data.
    ///
    /// The transform affects all output from [`generate_quads`], [`generate_positioned_text`],
    /// [`generate_clipped_quads`], and their animated variants. It also affects hit testing
    /// via [`node_at`] (pointer coordinates are inverse-transformed).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Animate a modal opening
    /// let progress = animation.value(); // 0.0 → 1.0
    ///
    /// modal_tree.set_transform(RenderTransform {
    ///     offset: (center_x, center_y),
    ///     scale: 0.95 + 0.05 * progress,
    ///     opacity: progress,
    ///     pivot: None, // Scale from center
    /// });
    ///
    /// renderer.frame(clear, time)?
    ///     .view_tree(&mut main_tree)
    ///     .view_tree(&mut modal_tree) // Transform applied automatically
    ///     .present()?;
    /// ```
    pub fn set_transform(&mut self, transform: RenderTransform) {
        // Set force_rtt based on whether THIS transform needs RTT.
        // RTT is needed when scale != 1.0 or opacity < 1.0.
        //
        // When an animation completes (scale=1.0, opacity=1.0), force_rtt
        // becomes false, allowing direct rendering for sharp text.
        let mut transform = transform;
        if !transform.force_rtt {
            transform.force_rtt =
                (transform.scale - 1.0).abs() > 0.001 || transform.opacity < 0.999;
        }
        self.render_transform = Some(transform);
    }

    /// Clears any render transform, returning to identity.
    pub fn clear_transform(&mut self) {
        self.render_transform = None;
    }

    /// Returns the current render transform, if any.
    pub fn transform(&self) -> Option<&RenderTransform> {
        self.render_transform.as_ref()
    }

    /// The render transform as rendering should apply it: a pure translation
    /// (see [`RenderTransform::is_pure_translation`]) has its offset snapped
    /// to the device-pixel grid.
    ///
    /// A resting offset is positioning, not motion — an overlay centered at
    /// `(vw - w) / 2` lands on a fractional device pixel whenever that
    /// division doesn't come out even, which pushes every edge in the
    /// subtree off the grid and washes out 1px borders. Snapping here keeps
    /// the whole subtree on the grid it was laid out for. Animating
    /// transforms (non-unit scale, partial opacity, `force_rtt`) pass
    /// through untouched so motion stays sub-pixel; overlay enter/exit
    /// springs ride a separate per-quad `LayerTransform` downstream and
    /// never see this snap.
    pub(crate) fn effective_render_transform(&self) -> Option<RenderTransform> {
        let t = self.render_transform?;
        if t.is_pure_translation() && self.scale_factor > 0.0 {
            let s = self.scale_factor;
            return Some(RenderTransform {
                offset: ((t.offset.0 * s).round() / s, (t.offset.1 * s).round() / s),
                ..t
            });
        }
        Some(t)
    }

    /// Returns the cached bounds of the root view.
    ///
    /// This is computed during layout and used as the default pivot point
    /// for scaling transforms. Returns `None` if layout hasn't been computed.
    pub fn cached_bounds(&self) -> Option<Rect> {
        self.cached_root_bounds
    }

    /// Returns true if the scene cache has no cached fragments.
    ///
    /// Used in tests to verify that resize properly invalidates stale
    /// fragments with baked-in clip rects from the old viewport.
    pub fn scene_cache_is_empty(&self) -> bool {
        self.scene_cache.fragments.is_empty()
    }

    /// Returns a reference to the scene cache for test inspection.
    #[cfg(test)]
    pub fn scene_cache(&self) -> &super::scene_cache::SceneCache {
        &self.scene_cache
    }

    /// The cached scene fragment for a keyed subtree, if one was generated.
    /// Exit-ghost capture freezes an exiting view's last frame from this.
    pub(super) fn scene_cache_fragment(
        &self,
        key: &str,
    ) -> Option<&super::scene_cache::CachedSceneFragment> {
        self.scene_cache.get(key)
    }

    /// The scene cache's current write counter — the shared-element
    /// resolution records it as the destination bind gate.
    pub(super) fn scene_cache_generation(&self) -> u64 {
        self.scene_cache.current_generation()
    }

    /// Clears all cached scene fragments.
    ///
    /// Call after window resize: layout positions change but visual hashes
    /// stay the same, so the scene cache would replay stale fragments with
    /// baked-in clip rects from the old layout.
    ///
    /// Note: `compute_layout` auto-invalidates when the viewport dimensions
    /// change, so manual clearing is only needed when bypassing `compute_layout`.
    pub fn clear_scene_cache(&mut self) {
        self.scene_cache.clear_fragments();
    }

    // ==========================================================================
    // Scroll Offsets
    // ==========================================================================

    /// Updates the scroll offset without invalidating the scene cache.
    ///
    /// Returns `true` if this specific offset actually changed. Also sets the
    /// global `scroll_offsets_changed` flag for content layer cache bypass.
    fn set_scroll_offset_raw(&mut self, view_id: ViewId, x: f32, y: f32) -> bool {
        if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            // (0,0) is an offset like any other: the entry advances normally
            // so the final step of a scroll-to-top interpolates instead of
            // snapping. Entries resting at the origin are garbage-collected
            // by `tick_scroll_offsets`.
            let (prev_x, prev_y) = offset.current;
            if prev_x != x || prev_y != y {
                offset.advance(x, y);
                self.scroll_offsets_changed = true;
                return true;
            }
        } else if x != 0.0 || y != 0.0 {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
            self.scroll_offsets_changed = true;
            return true;
        }
        // No entry and offset (0,0): the view already renders at the origin —
        // don't grow the map for never-scrolled views.
        false
    }

    /// Updates the current scroll offset without invalidating the scene cache.
    ///
    /// Returns `true` if this specific offset actually changed.
    fn set_scroll_offset_current_raw(&mut self, view_id: ViewId, x: f32, y: f32) -> bool {
        if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            // Same zero-offset rule as `set_scroll_offset_raw`: keep the
            // entry so `prev` survives and the step to (0,0) interpolates.
            if offset.current.0 != x || offset.current.1 != y {
                offset.current = (x, y);
                self.scroll_offsets_changed = true;
                return true;
            }
        } else if x != 0.0 || y != 0.0 {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
            self.scroll_offsets_changed = true;
            return true;
        }
        false
    }

    /// Invalidates the scene cache for the view with the given id.
    ///
    /// Performs a reverse lookup from ViewId → key. O(n) in the number of
    /// keyed views, but called at most once per scroll offset update per frame.
    fn invalidate_scene_cache_for_view(&mut self, view_id: ViewId) {
        // Find the key for this ViewId (reverse lookup)
        let key = self
            .key_to_id
            .iter()
            .find(|&(_, &id)| id == view_id)
            .map(|(k, _)| k.clone());
        if let Some(key) = key {
            self.scene_cache.invalidate_key(&key);
        }
    }

    /// Sets a scroll offset for a view that will be applied to its children at render time.
    ///
    /// This allows scroll containers to update their visual scroll position without
    /// rebuilding the entire ViewTree. The offset is applied during quad and text
    /// generation, shifting all children of the specified view.
    ///
    /// # Arguments
    ///
    /// * `view_id` - The ViewId of the scroll container (typically the content wrapper)
    /// * `x` - Horizontal scroll offset (positive = content shifts right)
    /// * `y` - Vertical scroll offset (negative = content shifts up for scroll down)
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Scroll content up by 100 pixels
    /// tree.set_scroll_offset(content_view_id, 0.0, -100.0);
    /// ```
    pub fn set_scroll_offset(&mut self, view_id: ViewId, x: f32, y: f32) {
        if self.set_scroll_offset_raw(view_id, x, y) {
            self.invalidate_scene_cache_for_view(view_id);
        }
    }

    /// Sets a scroll offset by the view's stable key.
    ///
    /// This is the preferred method for scroll containers that assign stable keys
    /// to their content views (e.g., "scroll-content").
    ///
    /// # Arguments
    ///
    /// * `key` - The stable key of the scroll container
    /// * `x` - Horizontal scroll offset
    /// * `y` - Vertical scroll offset
    ///
    /// # Returns
    ///
    /// `true` if the key was found and offset was set, `false` otherwise.
    pub fn set_scroll_offset_by_key(&mut self, key: &str, x: f32, y: f32) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            if self.set_scroll_offset_raw(id, x, y) {
                self.scene_cache.invalidate_key(key);
            }
            true
        } else {
            false
        }
    }

    /// Updates only the `current` scroll offset without advancing `prev`.
    ///
    /// Use this during physics ticks after calling [`tick_scroll_offsets`] once
    /// at frame start. This ensures correct interpolation:
    /// - `prev` stays at frame-start position (set by `tick_scroll_offsets`)
    /// - `current` updates with each physics tick
    /// - Rendering interpolates between them based on alpha
    ///
    /// # Example
    ///
    /// ```ignore
    /// engine.update_timing();
    ///
    /// // Advance prev=current ONCE at frame start
    /// tree.tick_scroll_offsets();
    ///
    /// // Run physics, only updating current
    /// while engine.consume_tick() {
    ///     tick_physics();
    ///     tree.set_scroll_offset_current(content_id, 0.0, -offset);
    /// }
    ///
    /// // Render with interpolation
    /// let alpha = engine.interpolation_alpha();
    /// // alpha≈0 renders near prev, alpha≈1 renders near current
    /// ```
    pub fn set_scroll_offset_current(&mut self, view_id: ViewId, x: f32, y: f32) {
        if self.set_scroll_offset_current_raw(view_id, x, y) {
            self.invalidate_scene_cache_for_view(view_id);
        }
    }

    /// Updates only the `current` scroll offset by stable key.
    ///
    /// See [`set_scroll_offset_current`] for usage details.
    pub fn set_scroll_offset_current_by_key(&mut self, key: &str, x: f32, y: f32) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            if self.set_scroll_offset_current_raw(id, x, y) {
                self.scene_cache.invalidate_key(key);
            }
            true
        } else {
            false
        }
    }

    /// Clears the scroll offset for a view.
    pub fn clear_scroll_offset(&mut self, view_id: ViewId) {
        self.scroll_offsets.remove(&view_id);
    }

    /// Clears all scroll offsets.
    pub fn clear_all_scroll_offsets(&mut self) {
        self.scroll_offsets.clear();
    }

    // ======================================================================
    // Post-Rebuild Content Changes
    // ======================================================================

    /// Records a change to rendered content made *after* the rebuild that
    /// produced this tree: drops the cached scene fragments `dirtied_keys`
    /// would otherwise replay, and marks the frame as one no content layer
    /// may be served on.
    ///
    /// Every such change goes through here, because dropping the fragments
    /// alone is not enough and the shortfall is invisible. A scroll
    /// container that caches its content renders it once into a texture and
    /// blits that texture every frame after, never walking its subtree — so
    /// a fragment invalidation *inside* a served container reaches nothing,
    /// and the container goes on painting content from before the change for
    /// the life of the window. That cache epochs on the rebuild counter, on
    /// the premise that all content changes flow through a Signal-driven
    /// rebuild; these are the exceptions, so they have to say so themselves.
    ///
    /// Scroll offsets are deliberately *not* routed here: content layer
    /// validity is per container at the current offset
    /// (`ContentLayerCache::valid_keys_for_frame`), so scrolling one
    /// container must not cost every other container its texture.
    pub(super) fn record_content_change_after_rebuild<'a>(
        &mut self,
        dirtied_keys: impl IntoIterator<Item = &'a str>,
    ) {
        for key in dirtied_keys {
            self.scene_cache.invalidate_key(key);
        }
        self.content_changed_after_rebuild = true;
    }

    // ======================================================================
    // Node Transforms
    // ======================================================================

    /// Sets a per-node render transform (offset + scale + opacity) on a keyed
    /// node. No rebuild required — the transform is applied during the next
    /// scene generation and cascades to the node's descendants.
    ///
    /// Returns `true` if the key resolved to a live node, `false` otherwise.
    pub fn set_node_transform_by_key(&mut self, key: &str, transform: NodeTransform) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            self.node_transforms.insert(id, transform);
            // The transform changes the subtree's rendered position/scale/opacity,
            // none of which are part of the scene-cache validity key beyond
            // position.
            self.record_content_change_after_rebuild([key]);
            true
        } else {
            false
        }
    }

    /// Clears the render transform on a keyed node.
    ///
    /// Returns `true` if the key resolved to a live node, `false` otherwise.
    pub fn clear_node_transform_by_key(&mut self, key: &str) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            if self.node_transforms.remove(&id).is_some() {
                self.record_content_change_after_rebuild([key]);
            }
            true
        } else {
            false
        }
    }

    /// Gets the current render transform for a node, if one is set.
    pub fn get_node_transform(&self, id: ViewId) -> Option<&NodeTransform> {
        self.node_transforms.get(&id)
    }

    /// The transform a walk renders `view` with: its own
    /// [`NodeTransform`], at opacity 0 while an in-flight shared-element
    /// morph hides the view's live copy. The app's transform is never
    /// replaced by the hide, so a pan driver that rewrites it every frame
    /// cannot un-hide the destination.
    pub fn render_node_transform(&self, view: &View) -> Option<NodeTransform> {
        let own = self.node_transforms.get(&view.id()).copied();
        if view
            .get_key()
            .is_some_and(|key| self.morph_hidden.contains(key))
        {
            return Some(NodeTransform {
                opacity: 0.0,
                ..own.unwrap_or_default()
            });
        }
        own
    }

    /// Hides `key`'s live copy for the duration of a shared-element morph.
    pub(super) fn hide_for_morph(&mut self, key: &str) {
        if self.morph_hidden.insert(Cow::Owned(key.to_owned())) {
            self.record_content_change_after_rebuild([key]);
        }
    }

    /// Shows `key`'s live copy again once its morph has landed.
    pub(super) fn reveal_after_morph(&mut self, key: &str) {
        if self.morph_hidden.remove(key) {
            self.record_content_change_after_rebuild([key]);
        }
    }

    /// Clears all node transforms.
    pub fn clear_all_node_transforms(&mut self) {
        self.node_transforms.clear();
    }

    /// Returns the current scroll offset for a view, if any.
    ///
    /// Returns the `current` value (not interpolated). For interpolated values,
    /// the quads from [`generate_clipped_scene`](Self::generate_clipped_scene)
    /// bake in the alpha-interpolated offset.
    pub fn scroll_offset(&self, view_id: ViewId) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&view_id).map(|o| o.current)
    }

    /// Advances all scroll offsets: `prev = current` for each.
    ///
    /// Call this **once at frame start**, before the physics loop. This captures
    /// the starting position for interpolation. Then use [`set_scroll_offset_current`]
    /// during physics ticks to update only `current`.
    ///
    /// # Correct Pattern
    ///
    /// ```ignore
    /// engine.update_timing();
    ///
    /// // ONCE at frame start: save prev state
    /// tree.tick_scroll_offsets();
    ///
    /// // Physics loop: only update current
    /// while engine.consume_tick() {
    ///     tick_physics();
    ///     tree.set_scroll_offset_current_by_key("content", 0.0, -offset);
    /// }
    ///
    /// // Render with interpolation
    /// let alpha = engine.interpolation_alpha();
    /// renderer.frame(...)
    ///     .animated_clipped_view_tree(&mut tree, alpha)
    ///     .present()?;
    /// ```
    ///
    /// # Why This Pattern?
    ///
    /// After draining the accumulator, `alpha ≈ 0`. With correct timing:
    /// - `prev` = position at frame start
    /// - `current` = position after all physics ticks
    /// - `lerp(prev, current, 0)` = prev = frame start position (correct!)
    ///
    /// As time passes and alpha increases toward 1.0, we smoothly interpolate
    /// toward the next physics state.
    pub fn tick_scroll_offsets(&mut self) {
        // Garbage-collect entries fully at rest on the origin. `prev ==
        // current == (0,0)` means the interpolated offset is exactly (0,0)
        // with nothing left to animate — indistinguishable from having no
        // entry — so the map doesn't accumulate one entry per view that ever
        // scrolled back to the top. Entries still approaching (0,0)
        // (`prev != current`) survive to finish interpolating.
        self.scroll_offsets
            .retain(|_, offset| offset.prev != (0.0, 0.0) || offset.current != (0.0, 0.0));
        for offset in self.scroll_offsets.values_mut() {
            // Advance with current value (prev = current, current = current)
            let (x, y) = offset.current;
            offset.advance(x, y);
        }
    }

    /// Returns true if this ViewTree should use render-to-texture.
    ///
    /// RTT is needed when the transform would cause font atlas exhaustion
    /// (scale animations) or opacity changes. We skip RTT for transforms
    /// very close to identity to avoid overhead for negligible differences.
    ///
    /// # Thresholds
    ///
    /// - Scale: RTT if `|scale - 1.0| > 0.001`
    /// - Opacity: RTT if `opacity < 0.999`
    /// - Force: RTT if `force_rtt` is set (locked at animation start)
    ///
    /// The `force_rtt` flag is set automatically when `set_transform()` is
    /// called with a transform that needs RTT. This locks the rendering mode
    /// for the entire animation, matching standard compositor/browser behavior.
    pub fn needs_rtt(&self) -> bool {
        self.render_transform
            .as_ref()
            .map(|t| t.force_rtt || (t.scale - 1.0).abs() > 0.001 || t.opacity < 0.999)
            .unwrap_or(false)
    }

    /// Updates the cached root bounds from the current layout.
    fn update_cached_bounds(&mut self) {
        if let Some(root_node) = self.root_node
            && let Ok(layout) = self.layout.get_layout(root_node)
        {
            self.cached_root_bounds = Some(Rect::new(
                layout.location.x,
                layout.location.y,
                layout.size.width,
                layout.size.height,
            ));
        }
    }

    // ==========================================================================
    // Quad Generation
    // ==========================================================================

    /// Generates Quads for rendering the view tree.
    ///
    /// Returns a vector of Quads positioned according to the computed layout.
    /// Pass these to `compositor.render()` for rendering.
    ///
    /// Z-indices are cumulative: a child's effective z-index is its own z_index
    /// plus its parent's effective z-index. This ensures that all descendants of
    /// a high-z container render above lower layers without requiring explicit
    /// z_index on each nested element.
    pub fn generate_quads(&self) -> Vec<Quad> {
        self.generate_render_data().0
    }

    /// Generates Quads grouped by clip rect for scissor clipping.
    ///
    /// This method respects the `overflow` property on views. Views with
    /// `Overflow::Hidden` will clip their children to their bounds.
    ///
    /// Z-indices are cumulative (see [`generate_quads`](Self::generate_quads)).
    ///
    /// This is a thin wrapper over the single scene traversal with no interaction
    /// state, discarding the text it also produces — the clipped-quad derivation
    /// lives in exactly one place ([`generate_clipped_scene`](Self::generate_clipped_scene)).
    pub fn generate_clipped_quads(&self) -> Vec<ClippedQuadGroup> {
        self.generate_clipped_scene_uncached(&super::InteractionContext::new(), 1.0)
            .quad_groups
    }

    // ==========================================================================
    // Text Generation
    // ==========================================================================

    /// Generates positioned text data for all Views with text content.
    ///
    /// When `state` is provided, text color overrides from `hover_style`,
    /// `pressed_style`, etc. are applied via the animation system.
    pub fn generate_positioned_text(
        &self,
        state: Option<&super::InteractionContext>,
    ) -> Vec<PositionedText> {
        super::view_tree_scene::generate_flat_scene(self, state, true).text
    }

    /// The quads and text a flat frame draws for this tree: everything in z
    /// order, with nothing clipped — the clipped scene's walk, flattened.
    pub fn generate_render_data(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = super::view_tree_scene::generate_flat_scene(self, None, true);
        (scene.quads, scene.text)
    }

    /// Generates render data as [`generate_render_data`](Self::generate_render_data)
    /// does — with the interaction styles and animations of `state`, if given —
    /// ignoring the tree's render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    /// This avoids font atlas exhaustion during scale animations.
    pub fn generate_render_data_untransformed(
        &self,
        state: Option<&super::InteractionContext>,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = super::view_tree_scene::generate_flat_scene(self, state, false);
        (scene.quads, scene.text)
    }

    /// Generates render data as [`generate_render_data`](Self::generate_render_data)
    /// does, with the hover, press and focus styles, continuous animations and
    /// ripples held in `state`.
    pub fn generate_animated_render_data(
        &self,
        state: &super::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let scene = super::view_tree_scene::generate_flat_scene(self, Some(state), true);
        (scene.quads, scene.text)
    }

    /// The flat scene [`generate_render_data`](Self::generate_render_data)
    /// and [`generate_animated_render_data`](Self::generate_animated_render_data)
    /// draw from, with the filters the walk could not apply.
    pub(crate) fn flat_scene(
        &self,
        state: Option<&super::InteractionContext>,
    ) -> super::view_tree_scene::FlatScene {
        super::view_tree_scene::generate_flat_scene(self, state, true)
    }

    /// Merges render data from multiple trees into a single batch.
    ///
    /// Quads and text are combined and sorted by z-index. Later trees in the slice
    /// have higher implicit z-order for equal z-indices (stable sort preserves order).
    ///
    /// Use this when you need explicit control over z-ordering or want to pre-merge
    /// trees before rendering. For simple layer stacking, prefer
    /// [`Frame::view_tree`](crate::Renderer::frame) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let (quads, text) = ViewTree::merge_render_data(&[&main_tree, &modal_tree]);
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    pub fn merge_render_data(trees: &[&ViewTree]) -> (Vec<Quad>, Vec<PositionedText>) {
        let mut all_quads = Vec::new();
        let mut all_text = Vec::new();

        for tree in trees {
            let (quads, text) = tree.generate_render_data();
            all_quads.extend(quads);
            all_text.extend(text);
        }

        // Stable sort by z-index preserves tree order for equal z values
        all_quads.sort_by(|a, b| {
            a.position[2]
                .partial_cmp(&b.position[2])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        (all_quads, all_text)
    }

    /// Merges animated render data from multiple trees into a single batch.
    ///
    /// Like [`merge_render_data`](Self::merge_render_data), but applies interactive
    /// style transitions (hover, focus, pressed, etc.) to the quads.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let state = InteractionContext::new();
    /// let (quads, text) = ViewTree::merge_animated_render_data(&[&main_tree, &modal_tree], &state);
    /// compositor.queue_positioned_text(&text);
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    pub fn merge_animated_render_data(
        trees: &[&ViewTree],
        state: &super::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        let mut all_quads = Vec::new();
        let mut all_text = Vec::new();

        for tree in trees {
            let (quads, text) = tree.generate_animated_render_data(state);
            all_quads.extend(quads);
            all_text.extend(text);
        }

        // Stable sort by z-index preserves tree order for equal z values
        all_quads.sort_by(|a, b| {
            a.position[2]
                .partial_cmp(&b.position[2])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        (all_quads, all_text)
    }

    /// Generates GPU-ready QuadInstances with materials auto-registered.
    ///
    /// This is the recommended method for the complete ViewTree → GPU flow.
    /// It generates quads and converts them to QuadInstances, automatically
    /// registering any materials (shadows, borders, gradients) with the compositor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut tree = ViewTree::new(root)?;
    /// tree.compute_layout(800.0, 600.0)?;
    ///
    /// // One-liner to get GPU-ready instances
    /// let instances = tree.generate_instances(&mut compositor);
    ///
    /// compositor.render(&device, &queue, RenderRequest {
    ///     quads: &instances,
    ///     ..Default::default()
    /// })?;
    /// ```
    pub fn generate_instances(
        &self,
        compositor: &mut crate::compositor::Compositor,
    ) -> Vec<crate::backend::buffers::QuadInstance> {
        self.generate_quads()
            .iter()
            .map(|q| q.to_instance(compositor))
            .collect()
    }

    /// Generates GPU-ready QuadInstances with animated styles.
    ///
    /// Like [`generate_instances`](Self::generate_instances), but applies
    /// interactive style transitions (hover, focus, pressed, etc.) before
    /// converting to GPU instances.
    ///
    /// Use this when your UI has interactive elements with style overrides.
    pub fn generate_animated_instances(
        &self,
        compositor: &mut crate::compositor::Compositor,
        state: &super::InteractionContext,
    ) -> Vec<crate::backend::buffers::QuadInstance> {
        self.generate_animated_quads(state)
            .iter()
            .map(|q| q.to_instance(compositor))
            .collect()
    }

    // ==========================================================================
    // Hit Testing & Bounds Queries
    // ==========================================================================

    /// Finds the deepest view at the given point.
    ///
    /// Returns the `ViewId` of the deepest (most nested) view that contains
    /// the point, or `None` if no view is at that location.
    ///
    /// If a render transform is set, the input coordinates are inverse-transformed
    /// before hit testing, so clicks on a scaled/offset tree work correctly.
    pub fn node_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::node_at(self, x, y)
    }

    /// Finds the deepest view at the given point (Vec2 variant).
    pub fn node_at_pos(&self, pos: Vec2) -> Option<ViewId> {
        self.node_at(pos.x, pos.y)
    }

    /// Checks if a point is over any UI element.
    pub fn is_point_over_ui(&self, pos: Vec2) -> bool {
        self.node_at_pos(pos).is_some()
    }

    /// Looks up a view by its stable key.
    ///
    /// Returns the `ViewId` and computed layout bounds for the view with the
    /// given key, or `None` if no view has that key.
    ///
    /// This is O(1) lookup via internal HashMap, suitable for per-frame queries.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Position a tooltip relative to a trigger
    /// if let Some((view_id, bounds)) = tree.view_by_key("settings-button") {
    ///     tooltip.position_relative_to(bounds);
    /// }
    /// ```
    pub fn view_by_key(&self, key: &str) -> Option<(ViewId, Rect)> {
        let view_id = *self.key_to_id.get(key)?;
        let bounds = self.get_bounds(view_id)?;
        Some((view_id, bounds))
    }

    /// Returns the ViewId for a stable key, if it exists.
    ///
    /// Use this when you only need the ID, not the bounds.
    pub fn id_for_key(&self, key: &str) -> Option<ViewId> {
        self.key_to_id.get(key).copied()
    }

    /// Returns the scroll containers enclosing the view with the given key,
    /// nearest first, as `(container_key, on-screen bounds)`.
    ///
    /// A scroll container is an explicitly keyed ancestor with
    /// [`Overflow::Scroll`](crate::api::Overflow::Scroll). Ancestors carrying
    /// only auto-assigned path keys (`"__…"`) are skipped — callers route
    /// scroll adjustments by key, and a position-derived key can't be
    /// addressed stably. Bounds are absolute logical coordinates with
    /// ancestor scroll offsets applied (each container's current viewport
    /// rectangle on screen).
    ///
    /// This is the ancestor walk of platform reveal behavior: runners use it
    /// with [`reveal_delta`](crate::layout::reveal_delta) to scroll a focused
    /// view clear of the on-screen keyboard, bubbling outward while the view
    /// is still obscured.
    pub fn scroll_ancestors_of_key(&self, key: &str) -> Vec<(String, Rect)> {
        let Some(&target_id) = self.key_to_id.get(key) else {
            return Vec::new();
        };
        let Some(path) = self.view_paths.get(&target_id) else {
            return Vec::new();
        };

        // Walk root → target along the child-index path, collecting keyed
        // scroll containers. The final path step is the target itself —
        // proper ancestors only.
        let mut ancestors = Vec::new();
        let mut view = &self.root;
        let collect = |view: &View, ancestors: &mut Vec<(String, Rect)>| {
            if view.style.overflow == crate::api::Overflow::Scroll
                && let Some(view_key) = view.key.as_ref()
                && !view_key.starts_with("__")
                && let Some(bounds) = self.get_bounds(view.id())
            {
                ancestors.push((view_key.to_string(), bounds));
            }
        };
        collect(view, &mut ancestors);
        for &index in path.iter().take(path.len().saturating_sub(1)) {
            let Some(child) = view.children.get(index) else {
                return Vec::new();
            };
            view = child;
            collect(view, &mut ancestors);
        }

        ancestors.reverse();
        ancestors
    }

    /// Alias for [`id_for_key`](Self::id_for_key).
    ///
    /// Provided for API consistency with [`InteractionContext`](super::InteractionContext).
    #[inline]
    pub fn find_view_by_key(&self, key: &str) -> Option<ViewId> {
        self.id_for_key(key)
    }

    /// Iterates over all views in the tree, calling the provided function for each.
    ///
    /// Views are visited in depth-first pre-order (parent before children).
    /// This is useful for initializing state or collecting information about
    /// all views in the tree.
    ///
    /// # Example
    ///
    /// ```ignore
    /// tree.for_each_view(|view| {
    ///     if view.has_interactive_styles() {
    ///         println!("Interactive view: {:?}", view.key());
    ///     }
    /// });
    /// ```
    pub fn for_each_view<F>(&self, f: F)
    where
        F: FnMut(&View),
    {
        view_tree_hit_test::for_each_view(&self.root, f);
    }

    /// Iterates over views with user data of type T.
    ///
    /// Yields (ViewId, &T, Rect) for each view with matching user data.
    /// The Rect contains computed layout bounds.
    ///
    /// # Performance
    ///
    /// This walks the entire view tree and attempts downcasts. For frequent
    /// queries, consider caching results or using stable keys for direct lookup.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In lumina-ui overlay sync
    /// for (view_id, key, registration, bounds) in tree.query_user_data::<TooltipRegistration>() {
    ///     // key is the stable identity across rebuilds (from View::key())
    ///     if let Some(key) = key {
    ///         self.update_overlay(key, bounds, registration);
    ///     }
    /// }
    /// ```
    pub fn query_user_data<T: 'static>(&self) -> QueryUserDataIter<'_, T> {
        QueryUserDataIter {
            tree: self,
            stack: vec![&self.root],
            _phantom: std::marker::PhantomData,
        }
    }

    /// Finds the nearest interactive ancestor of a view (including itself).
    ///
    /// This is the view hover resolves to: a label inside a button hovers the
    /// button. Pointer dispatch does not use it — presses, clicks and moves
    /// walk the whole hit path, so a view that is interactive only for hover
    /// (a tooltip trigger, a hover-styled box) never takes an event from the
    /// ancestor that handles it.
    pub fn find_interactive_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_interactive_ancestor(self, view_id)
    }

    /// Finds the nearest scrollable ancestor of a view (including itself).
    ///
    /// This is useful for scroll event bubbling. When a scroll event lands on
    /// a child view (like a list item), this finds the parent container that
    /// has an `on_scroll` handler.
    ///
    /// Returns the view itself if it has a scroll handler, otherwise walks up
    /// the tree to find the nearest scrollable ancestor.
    pub fn find_scrollable_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_scrollable_ancestor(self, view_id)
    }

    /// Hit tests and returns the nearest scrollable view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest scrollable ancestor, making it suitable for
    /// scroll event dispatch when scrolling over child elements.
    pub fn scrollable_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::scrollable_view_at(self, x, y)
    }

    /// Finds the nearest magnifiable ancestor of a view (including itself).
    ///
    /// This is used for magnify (pinch-to-zoom) event bubbling. When a pinch
    /// gesture lands on a child view, this finds the parent that has an
    /// `on_magnify` handler.
    pub fn find_magnifiable_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        view_tree_hit_test::find_magnifiable_ancestor(self, view_id)
    }

    /// Hit tests and returns the nearest magnifiable view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest ancestor with an `on_magnify` handler, suitable
    /// for pinch-to-zoom event dispatch.
    pub fn magnifiable_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::magnifiable_view_at(self, x, y)
    }

    /// Hit tests and returns the nearest interactive view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view, this
    /// returns the view hover resolves to (see
    /// [`find_interactive_ancestor`](Self::find_interactive_ancestor)). It is
    /// not where a click goes: that is decided by walking the hit path.
    pub fn interactive_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        view_tree_hit_test::interactive_view_at(self, x, y)
    }

    /// Hit tests and returns the stable key of the nearest interactive view.
    ///
    /// This is designed for use with [`InteractionContext`](super::InteractionContext).
    /// Returns the stable key of the interactive view at the given position,
    /// or `None` if no interactive view was hit or it has no key.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Update external interaction state on pointer move
    /// let key = tree.interactive_key_at(event.x, event.y);
    /// state.set_hovered(key);
    /// ```
    pub fn interactive_key_at(&self, x: f32, y: f32) -> Option<&str> {
        view_tree_hit_test::interactive_key_at(self, x, y)
    }

    /// Gets the bounds of a view by its ID.
    pub fn get_bounds(&self, view_id: ViewId) -> Option<Rect> {
        view_tree_hit_test::get_bounds(self, view_id)
    }

    /// Gets the screen-space bounds of a view: layout folded through
    /// `subtree_scale`s, per-node transforms, and scaled scroll offsets —
    /// where the view is actually painted and hit-tested. Pointer-event
    /// local coordinates are derived from these bounds; see
    /// [`Self::get_bounds`] for the layout-space variant FLIP-style
    /// measurement diffs against.
    pub fn get_rendered_bounds(&self, view_id: ViewId) -> Option<Rect> {
        view_tree_hit_test::get_rendered_bounds(self, view_id)
    }

    /// Maps a window-space point into this tree's layout space (see
    /// [`view_tree_hit_test::window_to_tree`]).
    pub(crate) fn window_to_tree(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        view_tree_hit_test::window_to_tree(self, x, y)
    }

    /// Where a tree-local point is painted, in window space (see
    /// [`view_tree_hit_test::tree_to_window`]).
    pub(crate) fn tree_to_window(&self, x: f32, y: f32) -> (f32, f32) {
        view_tree_hit_test::tree_to_window(self, x, y)
    }

    /// Gets the padding values for a view by its ID.
    pub fn get_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style(view_id).map(|style| style.padding_px())
    }

    /// Gets the margin values for a view by its ID.
    pub fn get_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style(view_id).map(|style| style.margin_px())
    }

    /// Gets the computed padding from Taffy's layout for a view.
    pub fn get_computed_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ])
    }

    /// Gets the computed border widths `[top, right, bottom, left]` from
    /// Taffy's layout for a view.
    pub fn get_computed_border(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.border.top,
            layout.border.right,
            layout.border.bottom,
            layout.border.left,
        ])
    }

    /// Gets the computed margin from Taffy's layout for a view.
    pub fn get_computed_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        let node_id = self.view_to_node.get(&view_id)?;
        let layout = self.layout.get_layout(*node_id).ok()?;
        Some([
            layout.margin.top,
            layout.margin.right,
            layout.margin.bottom,
            layout.margin.left,
        ])
    }

    /// Returns the style for a view by its ID.
    pub fn get_style(&self, view_id: ViewId) -> Option<&crate::api::Style> {
        self.view_at(view_id).map(|v| &v.style)
    }

    /// Finds the parent view of a given view ID.
    ///
    /// Returns the parent's ViewId, or `None` if the view is the root or not found.
    ///
    /// O(depth) via the `view_paths` index: drops the last child index from
    /// the target's path and descends to read the parent's id.
    pub fn find_parent(&self, target_id: ViewId) -> Option<ViewId> {
        let path = self.view_paths.get(&target_id)?;
        if path.is_empty() {
            // target is the root — no parent
            return None;
        }
        let mut node = &self.root;
        for &i in &path[..path.len() - 1] {
            node = node.children.get(i)?;
        }
        Some(node.id())
    }

    /// Returns the view with the given id in O(depth) using the `view_paths`
    /// index.
    ///
    /// Returns `None` if the id is not present in the tree.
    pub fn view_at(&self, id: ViewId) -> Option<&View> {
        view_at_in(&self.root, &self.view_paths, id)
    }

    /// Mutable counterpart of [`view_at`]. O(depth).
    pub fn view_at_mut(&mut self, id: ViewId) -> Option<&mut View> {
        // Clone the path locally so we can release the `view_paths` borrow
        // before taking a mutable borrow on `self.root`.
        let path = self.view_paths.get(&id)?.clone();
        let mut node = &mut self.root;
        for &i in &path {
            node = node.children.get_mut(i)?;
        }
        Some(node)
    }

    /// Gets the NodeId for a ViewId.
    pub fn view_to_node_id(&self, view_id: ViewId) -> Option<NodeId> {
        self.view_to_node.get(&view_id).copied()
    }

    /// Returns an iterator over all (ViewId, NodeId) pairs in the tree.
    pub fn view_node_pairs(&self) -> impl Iterator<Item = (&ViewId, &NodeId)> {
        self.view_to_node.iter()
    }

    // ==========================================================================
    // Type Name and Label Inference for Inspector
    // ==========================================================================

    /// Gets the structural widget type name for a view.
    ///
    /// Returns the type derived from the accessibility role (e.g., "Button",
    /// "TextField") regardless of any user-provided labels. Falls back to
    /// "View" for generic containers or when accessibility is disabled.
    pub fn get_type_name(&self, view_id: ViewId) -> String {
        self.view_at(view_id)
            .map_or_else(|| "View".to_string(), Self::type_name_of)
    }

    /// [`get_type_name`](Self::get_type_name) for a view already in hand.
    pub(crate) fn type_name_of(view: &View) -> String {
        match view.a11y().role {
            crate::a11y::Role::Heading { level } => format!("Heading(h{level})"),
            role => role.name().unwrap_or("View").to_string(),
        }
    }

    /// Gets the display label for a view.
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        let view = self.view_at(view_id)?;
        Some(self.display_label_of(view, || self.get_view_path(view_id)))
    }

    /// The label a tool shows for `view`: its accessibility label, else its
    /// role, else `path` (where it sits, as [`get_view_path`](Self::get_view_path)
    /// spells it), else a summary of its style.
    ///
    /// `path` is only called for a view with no label and no role. A walk
    /// that tracks the path as it descends passes it in; a single lookup
    /// searches for it.
    pub(crate) fn display_label_of(
        &self,
        view: &View,
        path: impl FnOnce() -> Option<String>,
    ) -> String {
        let a11y = view.a11y();
        if let Some(label) = &a11y.label {
            return label.clone();
        }
        if let crate::a11y::Role::Heading { level } = a11y.role {
            return format!("Heading (h{level})");
        }
        if let Some(role) = a11y.role.name() {
            return role.to_string();
        }
        match path() {
            Some(path) if !path.is_empty() => path,
            _ => self.get_style_summary(view.id()),
        }
    }

    /// Gets the hierarchical path to a view.
    pub fn get_view_path(&self, view_id: ViewId) -> Option<String> {
        self.get_view_path_recursive(&self.root, view_id, &mut Vec::new())
    }

    #[allow(clippy::only_used_in_recursion)]
    fn get_view_path_recursive(
        &self,
        view: &View,
        target_id: ViewId,
        path_parts: &mut Vec<String>,
    ) -> Option<String> {
        if view.id() == target_id {
            if path_parts.is_empty() {
                return Some(String::new());
            }
            return Some(path_parts.join(" > "));
        }

        let label = view
            .a11y()
            .label
            .clone()
            .unwrap_or_else(|| format!("View({})", view.id().0));
        path_parts.push(label);

        for (index, child) in view.children.iter().enumerate() {
            let child_label = child
                .a11y()
                .label
                .clone()
                .unwrap_or_else(|| format!("child[{}]", index));

            let prev_len = path_parts.len();
            path_parts.push(child_label);

            if let Some(result) = self.get_view_path_recursive(child, target_id, path_parts) {
                return Some(result);
            }

            path_parts.truncate(prev_len);
        }

        path_parts.pop();
        None
    }

    /// Gets a summary of a view's style for display.
    pub fn get_style_summary(&self, view_id: ViewId) -> String {
        let Some(view) = self.view_at(view_id) else {
            return format!("View({})", view_id.0);
        };

        let bounds = self.get_bounds(view_id);
        let style = &view.style;

        let mut parts = Vec::new();

        if let Some(bounds) = bounds {
            parts.push(format!("{}×{}", bounds.width as i32, bounds.height as i32));
        }

        if style.background.a > 0.01 {
            let r = (style.background.r * 255.0) as u8;
            let g = (style.background.g * 255.0) as u8;
            let b = (style.background.b * 255.0) as u8;
            let a = (style.background.a * 255.0) as u8;
            if a == 255 {
                parts.push(format!("#{:02x}{:02x}{:02x}", r, g, b));
            } else {
                parts.push(format!("#{:02x}{:02x}{:02x}{:02x}", r, g, b, a));
            }
        }

        if parts.is_empty() {
            format!("View({})", view_id.0)
        } else {
            parts.join(" ")
        }
    }

    /// Gets the accessibility attributes for a view (requires `a11y` feature).
    pub fn get_a11y(&self, view_id: ViewId) -> Option<&crate::a11y::AccessibilityAttrs> {
        self.view_at(view_id).map(View::a11y)
    }

    // ==========================================================================
    // Overlay Animation Updates
    // ==========================================================================

    /// Updates overlay entry/exit animations.
    ///
    /// Call this once per frame. Interaction state animations are managed by
    /// [`InteractionContext::update_animations`] - this only handles overlay
    /// spring animations.
    ///
    /// Returns `true` if any overlay animations are in progress.
    pub fn update_overlay_animations(&mut self, dt: f32) -> bool {
        let mut any_animating = false;

        // Tick overlay entry/exit animations
        for overlay in &mut self.overlays {
            match overlay.interactive_dismiss {
                Some(InteractiveDismiss {
                    progress,
                    released: None,
                }) => {
                    // Finger-driven: pin progress and mirror it into the
                    // spring's position so a release springs from where the
                    // finger left it. Keep frames flowing while held.
                    overlay.animation_progress = progress.clamp(0.0, 1.0);
                    overlay
                        .animation_spring
                        .set_position(overlay.animation_progress);
                    any_animating = true;
                    continue;
                }
                Some(InteractiveDismiss {
                    progress,
                    released: Some(velocity),
                }) => {
                    // The record's progress is the finger's FINAL position —
                    // the lift may land past the last pinned frame — so pin it
                    // before deciding. A decisive fling wins in its own
                    // direction (negative = toward dismiss); only a slow
                    // release falls back to position vs threshold. The spring
                    // takes over below in this same frame.
                    overlay.animation_progress = progress.clamp(0.0, 1.0);
                    overlay
                        .animation_spring
                        .set_position(overlay.animation_progress);
                    overlay.is_closing = if velocity.abs() > FLING_DECISIVE {
                        velocity < 0.0
                    } else {
                        overlay.animation_progress < DISMISS_THRESHOLD
                    };
                    overlay.animation_spring.set_velocity(velocity);
                    overlay.interactive_dismiss = None;
                }
                None => {}
            }

            // Set spring target based on closing state
            if overlay.is_closing {
                overlay.animation_spring.set_target(0.0);
            } else {
                overlay.animation_spring.set_target(1.0);
            }

            // Update spring and track if animating
            if overlay.animation_spring.update(dt) {
                any_animating = true;
            }
            overlay.animation_progress = overlay.animation_spring.current;

            // Note: Overlay interaction state animations are managed separately by the
            // application's InteractionContext. This method only handles overlay entry/exit
            // spring animations.
        }

        // Remove overlays that finished closing. Their trees die with them, so
        // any presence state living under their keys is reported for release —
        // otherwise a toast still entering when its host overlay settles closed
        // would hold its frozen spring (and the redraw loop) open forever.
        let mut index = 0;
        while index < self.overlays.len() {
            let overlay = &self.overlays[index];
            if overlay.is_closing && overlay.animation_progress < 0.01 {
                let layer = self.overlays.remove(index);
                self.absorb_dropped_overlay_presence(&layer.tree);
            } else {
                index += 1;
            }
        }
        self.drop_orphaned_overlays();

        any_animating
    }

    // ==========================================================================
    // Animated Quad Generation
    // ==========================================================================

    /// Generates quads as [`generate_quads`](Self::generate_quads) does, with
    /// the hover, press and focus styles, continuous animations and ripples
    /// held in `state`.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // External state pattern
    /// let mut state = InteractionContext::new();
    /// state.update_animations(dt);
    ///
    /// let quads = view_tree.generate_animated_quads(&state);
    /// ```
    pub fn generate_animated_quads(&self, state: &super::InteractionContext) -> Vec<Quad> {
        self.generate_animated_render_data(state).0
    }

    /// Generates the complete scene (quads + text) for a tree borrowed
    /// immutably, without the persistent scene-fragment cache.
    ///
    /// This is the `&self` counterpart to
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache):
    /// it serves overlay layers and the two screens of a
    /// [`ScreenTransition`](super::ScreenTransition), which are read out of a
    /// parent tree as `&ViewTree` and so cannot reach the `&mut self` cached
    /// path. See the underlying free function for the caching / scroll-key
    /// contract.
    pub fn generate_clipped_scene_uncached(
        &self,
        state: &super::InteractionContext,
        alpha: f32,
    ) -> super::SceneOutput {
        super::view_tree_scene::generate_clipped_scene_uncached(self, state, alpha)
    }

    /// Generates the complete scene for this tree rendered as overlay content:
    /// the cached walk of
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache)
    /// (so exit-ghost capture has warm fragments to freeze when a rebuild
    /// removes a presence-managed child), with its scroll content inline:
    /// overlay trees never join the main tree's scroll content-layer cache.
    pub(crate) fn generate_clipped_scene_for_overlay(
        &mut self,
        state: &super::InteractionContext,
        alpha: f32,
    ) -> super::SceneOutput {
        self.generate_cached_scene(
            state,
            alpha,
            super::types::ScrollContent::Inline,
            &std::collections::HashSet::new(),
        )
    }

    /// Generates the complete scene (quads + text) from a single tree traversal.
    ///
    /// Producing both in one walk halves the tree traversals, layout lookups, and
    /// effective-style computations versus generating clipped quads and
    /// positioned text in two separate passes.
    pub fn generate_clipped_scene(
        &mut self,
        state: &super::InteractionContext,
        alpha: f32,
    ) -> super::SceneOutput {
        self.generate_clipped_scene_with_cache(state, alpha, &std::collections::HashSet::new())
    }

    /// Generates the complete scene, skipping scroll containers with valid caches.
    ///
    /// `cached_scroll_keys` contains keys of scroll containers whose content layer
    /// RTT is still valid. Their subtrees are skipped entirely — the compositor
    /// will blit the cached texture instead.
    ///
    /// Uses scene fragment caching: keyed subtrees whose style and interaction
    /// state haven't changed since the previous frame reuse their cached scene
    /// output, skipping subtree traversal entirely.
    pub fn generate_clipped_scene_with_cache(
        &mut self,
        state: &super::InteractionContext,
        alpha: f32,
        cached_scroll_keys: &std::collections::HashSet<String>,
    ) -> super::SceneOutput {
        self.generate_cached_scene(
            state,
            alpha,
            super::types::ScrollContent::Layered,
            cached_scroll_keys,
        )
    }

    /// The fragment-cached walk, drawing caching scroll containers' content
    /// as `scroll_content` says.
    fn generate_cached_scene(
        &mut self,
        state: &super::InteractionContext,
        alpha: f32,
        scroll_content: super::types::ScrollContent,
        cached_scroll_keys: &std::collections::HashSet<String>,
    ) -> super::SceneOutput {
        // Continuous animations are time-dependent: their cached output is stale
        // every frame. During rebuilds, `record_visual_hashes` calls `force_dirty`
        // for these keys — but on frames without a rebuild (no Signal change),
        // nothing marks them dirty. Re-dirty them here so animated subtrees
        // regenerate every frame regardless of whether a rebuild occurred.
        self.scene_cache.force_dirty_animated();

        // Detect interaction state changes since last frame
        self.scene_cache.detect_interaction_changes(state);

        // Settle re-render: fragments bake positions from the interpolated
        // scroll offset at generation time. When this frame's interpolated
        // offset differs from what a container's fragments were baked with —
        // during motion, and once more on the first frame after motion stops
        // (in-motion renders at alpha < 1 rest short of the final offset) —
        // those fragments must regenerate. Without this, the frame after a
        // scroll settles replays content frozen at the last in-motion
        // position, forever.
        //
        // Containers served from the content-layer cache this frame are left
        // untouched: their subtrees are skipped (fragments aren't consulted)
        // and their `baked` offset must keep describing what the fragments
        // actually hold — the canonical render offset — so that when the
        // container falls out of coverage, the mismatch regenerates them.
        let stale_scrolled: Vec<ViewId> = self
            .scroll_views_with_unbaked_offsets(alpha)
            .into_iter()
            .filter(|id| {
                !self
                    .key_for_view_id(*id)
                    .is_some_and(|key| cached_scroll_keys.contains(key))
            })
            .collect();
        for id in &stale_scrolled {
            self.invalidate_scene_cache_for_view(*id);
        }
        for id in stale_scrolled {
            if let Some(off) = self.scroll_offsets.get_mut(&id) {
                off.baked = Some(off.interpolate(alpha));
            }
        }

        // Take scene cache to avoid borrow conflicts (self is borrowed by
        // the scene generation which reads layout/style data from ViewTree)
        let mut scene_cache = std::mem::take(&mut self.scene_cache);

        let result = super::view_tree_scene::generate_clipped_scene(
            self,
            state,
            alpha,
            scroll_content,
            cached_scroll_keys,
            Some(&mut scene_cache),
        );

        // Dirty keys have been consumed — clear for the next frame
        scene_cache.clear_dirty();
        self.scene_cache = scene_cache;
        self.scroll_offsets_changed = false;
        self.content_changed_after_rebuild = false;
        result
    }

    /// Regenerates one keyed subtree's scene fragment in place — the
    /// subtree-scoped counterpart of
    /// [`generate_clipped_scene_with_cache`](Self::generate_clipped_scene_with_cache):
    /// the same walk and the same dirty bookkeeping, bounded to `key`.
    /// Ancestors on the root→target path contribute traversal context (clip
    /// chain, scale, opacity, camera, text color) but neither replay from nor
    /// write to the cache; off-path siblings are skipped entirely; the target
    /// subtree runs the normal cache gates and re-inserts its fragment with a
    /// fresh generation stamp. A clean (non-dirty) target replays and inserts
    /// nothing, so calling this on static content costs one path walk.
    ///
    /// Screen-synced shared-element morphs call this per tick to keep an
    /// animated hero's endpoint fragment live during the flight: screen trees
    /// render through the uncached path, which never rewrites their fragment
    /// caches, so without it both frozen endpoints stutter (§5.3). The
    /// per-frame scroll-settle bookkeeping of the tree-wide entry point is
    /// deliberately absent — this refreshes content in a laid-out, non-
    /// scrolling tree, it is not a frame pipeline.
    ///
    /// Returns `false` when `key` has no laid-out view in this tree.
    pub(super) fn generate_scoped_fragment(
        &mut self,
        key: &str,
        state: &super::InteractionContext,
        alpha: f32,
    ) -> bool {
        let Some(target) = self.find_view_by_key(key) else {
            return false;
        };
        let Some(indices) = self.view_paths.get(&target) else {
            return false;
        };
        let mut path = std::collections::HashSet::new();
        let mut view = &self.root;
        path.insert(view.id());
        for &i in indices {
            let Some(child) = view.children.get(i) else {
                return false;
            };
            view = child;
            path.insert(view.id());
        }
        self.scene_cache.force_dirty_animated();
        self.scene_cache.detect_interaction_changes(state);
        let mut scene_cache = std::mem::take(&mut self.scene_cache);
        let scope = super::view_tree_scene::ScopedTarget { path, target };
        super::view_tree_scene::generate_scoped_fragment(
            self,
            state,
            alpha,
            &scope,
            &mut scene_cache,
        );
        scene_cache.clear_dirty();
        self.scene_cache = scene_cache;
        true
    }

    /// Whether `key`'s subtree contains a continuous animation (see
    /// [`SceneCache::key_has_animated_content`](super::scene_cache::SceneCache::key_has_animated_content)).
    /// Screen-synced morphs use this to skip the scoped refresh for static
    /// heroes entirely.
    pub(super) fn key_has_animated_content(&self, key: &str) -> bool {
        self.scene_cache.key_has_animated_content(key)
    }

    /// Takes the pending request to bring a view into the visible region —
    /// the key of the view an assistive technology asked for
    /// ([`AccessibilityAction::Reveal`](crate::a11y::AccessibilityAction)).
    ///
    /// Scroll position belongs to whoever drives it: an app's own signals, or
    /// lumina-ui's scroll registry. So a reveal is a request rather than
    /// something the tree does, and the frame loop performs it — the geometry
    /// is [`reveal_delta`](super::reveal_delta) and the containers to adjust
    /// are [`scroll_ancestors_of_key`](Self::scroll_ancestors_of_key).
    /// Drain it once per frame; a request nobody takes is dropped on the next.
    pub fn take_reveal_request(&mut self) -> Option<std::borrow::Cow<'static, str>> {
        self.reveal_request.take()
    }

    /// Returns the rebuild counter, incremented on each `set_root()` call.
    ///
    /// Used by content layer caching to detect when scroll container content
    /// has changed. All content changes (style, children, text) flow through
    /// Signal-driven rebuilds that call `set_root()`.
    #[inline]
    pub fn rebuild_counter(&self) -> u64 {
        self.rebuild_counter
    }

    /// Returns true if any view in the current tree has a [`ContinuousAnimation`].
    ///
    /// Used by the renderer to bypass content layer caches when time-dependent
    /// animations (rotation, pulse, breathe) are present — these change every
    /// frame without triggering a view tree rebuild.
    #[inline]
    pub fn has_continuous_animations(&self) -> bool {
        self.live_content.continuous_animations > 0
    }

    /// Returns true if any view in the current tree shows a foreign texture.
    ///
    /// Its producer redraws it without the tree knowing, so a content cache
    /// holding it would freeze it: the renderer bypasses them all.
    #[inline]
    pub fn has_foreign_textures(&self) -> bool {
        self.live_content.foreign_textures > 0
    }

    /// Returns true if any overlay still owes frames to its entry or exit
    /// animation — i.e. its progress hasn't reached the resting target.
    ///
    /// This includes overlays that were just inserted this frame (progress
    /// starts at `0.0`, target will be `1.0` once `update_overlay_animations`
    /// runs). Without checking this from the frame scheduler, a newly-resolved
    /// overlay (e.g. a context menu opened by right-click) would render at
    /// opacity 0 on its first frame, and no further frame would be requested
    /// until the next external input event arrived. An overlay under an
    /// interactive dismiss drag always owes a frame — the pin (or the pending
    /// release decision) is applied by `update_overlay_animations`, even when
    /// progress happens to sit at a resting value.
    pub fn has_pending_overlay_animation(&self) -> bool {
        const EPSILON: f32 = 1e-3;
        self.overlays.iter().any(|o| {
            if o.interactive_dismiss.is_some() {
                return true;
            }
            if o.is_closing {
                o.animation_progress > EPSILON
            } else {
                o.animation_progress < 1.0 - EPSILON
            }
        })
    }

    /// Clears the scene cache's dirty key set.
    ///
    /// In production, this happens implicitly at the end of every frame
    /// when `generate_clipped_scene` consumes the dirty set for cache
    /// invalidation and then calls `clear_dirty`. Custom event loops or
    /// headless harnesses that call [`patch_subtree`](Self::patch_subtree)
    /// without rendering must call this explicitly once per simulated
    /// frame — otherwise `dirty_keys` accumulates entries from the
    /// initial build and `propagate_rebuild_dirty` walks the entire
    /// stale set on every subsequent patch, producing an O(tree)
    /// artifact that doesn't exist in real frame loops.
    pub fn clear_scene_cache_dirty(&mut self) {
        self.scene_cache.clear_dirty();
    }

    /// Returns true if any scroll offset has changed since the last scene
    /// generation.
    ///
    /// This is a *frame-scheduling* signal, not a cache-validity one: scroll
    /// frames served entirely from the content-layer cache (a moving blit,
    /// zero fresh quad groups) still need to be rendered and presented. OR
    /// this into your `ActivityState::needs_frame` inputs so a scroll that
    /// changes nothing but an offset still schedules a frame. Cache validity
    /// itself is per container — see
    /// [`Compositor::valid_content_layer_keys_for_frame`](crate::compositor::Compositor::valid_content_layer_keys_for_frame).
    #[inline]
    pub fn scroll_offsets_changed(&self) -> bool {
        self.scroll_offsets_changed
    }

    /// Returns true if cached scroll content layers must not be served this
    /// frame — some per-frame update would make the cached texture differ
    /// from a fresh render.
    ///
    /// This is the renderer's single bypass decision for the content-layer
    /// cache, combining every signal that changes effective styles or
    /// positions without a tree rebuild:
    ///
    /// * interaction springs in motion ([`InteractionContext::is_animating`])
    /// * a size transition moving the layout
    ///   ([`ViewTree::has_animating_sizes`])
    /// * an interaction state flip this frame
    ///   ([`InteractionContext::state_changed`]) — the only observable signal
    ///   for instant transitions, which snap before any spring is seen moving
    /// * ripples or reveals in flight
    ///   ([`InteractionContext::has_active_ripples_or_reveals`]) — time-driven,
    ///   never reported by `is_animating`
    /// * time-driven continuous animations (rotate/pulse/breathe) anywhere in
    ///   the tree
    /// * presence (enter/exit/FLIP) animations in progress
    /// * a content change made after the rebuild
    ///   ([`ViewTree::record_content_change_after_rebuild`]) — a resolved
    ///   image texture, a node transform, a scroll-timeline progress flip
    ///
    /// Scroll motion is deliberately absent: cache validity is per container
    /// (offset within recorded coverage — see
    /// `ContentLayerCache::valid_keys_for_frame`), so scrolling one container
    /// doesn't invalidate the others, and scrolling within coverage doesn't
    /// re-render at all.
    pub fn should_bypass_content_caches(&self, state: &super::InteractionContext) -> bool {
        state.is_animating()
            || self.sizes_in_motion
            || state.state_changed()
            || state.has_active_ripples_or_reveals()
            || self.has_continuous_animations()
            || self.has_foreign_textures()
            || self.has_active_presence(state)
            || self.content_changed_after_rebuild
    }

    /// Returns the views whose scroll offsets differ from what the last
    /// generated scene was baked with, at this frame's interpolation `alpha`.
    ///
    /// This is the level check behind both the settle re-render (fragments
    /// baked at a stale offset regenerate) and per-container cache validity
    /// (a cached container with a *descendant* in this set holds stale
    /// content — decision 5: descendant offsets are content). Empty at steady
    /// state.
    pub(crate) fn scroll_views_with_unbaked_offsets(&self, alpha: f32) -> Vec<ViewId> {
        self.scroll_offsets
            .iter()
            .filter(|(_, off)| off.baked != Some(off.interpolate(alpha)))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Returns true if the view's scroll offset is at rest — no
    /// interpolation in flight (`prev == current`, so the interpolated
    /// offset equals the target at any alpha). Views that never scrolled
    /// rest at the origin.
    pub(crate) fn scroll_offset_at_rest(&self, id: ViewId) -> bool {
        self.scroll_offsets
            .get(&id)
            .is_none_or(|o| o.prev == o.current)
    }

    /// Reverse lookup: the stable key of the view with this id, if any.
    pub(crate) fn key_for_view_id(&self, id: ViewId) -> Option<&str> {
        self.key_to_id
            .iter()
            .find(|&(_, &vid)| vid == id)
            .map(|(k, _)| k.as_ref())
    }

    /// Returns true if the view sits strictly inside the subtree of the view
    /// keyed `container_key` (the container itself doesn't count).
    ///
    /// Uses the keyed-ancestor chain recorded during the last scene
    /// generation; structural changes rebuild the tree and invalidate caches
    /// by epoch before anyone asks.
    pub(crate) fn view_is_strict_descendant_of(&self, id: ViewId, container_key: &str) -> bool {
        self.key_for_view_id(id)
            .is_some_and(|key| self.scene_cache.key_has_strict_ancestor(key, container_key))
    }

    /// Returns true if `key`'s keyed-ancestor chain passes through
    /// `ancestor_key` (strictly above it).
    pub(crate) fn key_has_strict_ancestor(&self, key: &str, ancestor_key: &str) -> bool {
        self.scene_cache.key_has_strict_ancestor(key, ancestor_key)
    }

    /// Computes the effective style for a view using external interaction state.
    ///
    /// This applies style overrides in precedence order:
    /// selected → hover → focused → pressed → disabled
    ///
    /// Each override is interpolated by its animation progress (0.0 to 1.0).
    /// Animation state is looked up from the provided [`InteractionContext`]
    /// using the view's stable key.
    ///
    /// Used by `generate_animated_quads` and related methods.
    pub(crate) fn compute_effective_style(
        &self,
        view: &View,
        state: &super::InteractionContext,
    ) -> Style {
        self.style_overrides(view, state)
            .unwrap_or_else(|| view.style.clone())
    }

    /// [`compute_effective_style`](Self::compute_effective_style), or `None`
    /// when no override applies to `view` and its own style is the effective
    /// one, so a caller that only reads the style can borrow it.
    pub(crate) fn style_overrides(
        &self,
        view: &View,
        state: &super::InteractionContext,
    ) -> Option<Style> {
        let mut style: Option<Style> = None;

        // Scroll keyframes sit at the lowest precedence: a hover highlight
        // still wins on a parallax card.
        if let Some(frames) = view.scroll_keyframes.as_deref()
            && let Some(key) = view.get_key()
            && let Some(t) = state.scroll_progress(key)
        {
            style = Some(frames.apply(style.as_ref().unwrap_or(&view.style), t));
        }

        // If view has interactive styles and a stable key, look up animation from external state
        if let Some(interactive) = &view.interactive
            && let Some(key) = view.get_key()
            && let Some(anim_state) = state.get_animation(key)
        {
            // Value-driven override first (lowest precedence), then the
            // states in CSS-specificity order: later overrides earlier. The
            // relative adjustments are overridden the same way, so they fold
            // as values and land once, on the style the states resolve.
            let overrides = [
                (&interactive.value, anim_state.value.position()),
                (&interactive.selected, anim_state.selected.position()),
                (&interactive.hover, anim_state.hover.position()),
                (&interactive.focused, anim_state.focused.position()),
                (&interactive.pressed, anim_state.pressed.position()),
                (&interactive.disabled, anim_state.disabled.position()),
            ];
            let mut adjustments = Adjustments::NONE;
            for (over, t) in overrides {
                if let Some(over) = over {
                    style = Some(
                        style
                            .as_ref()
                            .unwrap_or(&view.style)
                            .with_override_values(over, t),
                    );
                    adjustments = adjustments.then(over, t);
                }
            }
            if let Some(style) = style.as_mut() {
                adjustments.apply(style);
            }
        }

        // Apply drag_over_style when a valid drag is hovering over this drop target
        if let Some(key) = view.get_key()
            && state.is_drag_over(key)
            && let Some(dc) = view.drag_config()
            && let Some(ref drag_over_style) = dc.drag_over_style
        {
            style = Some(
                style
                    .as_ref()
                    .unwrap_or(&view.style)
                    .apply_override(drag_over_style, 1.0),
            );
        }

        style
    }

    // ==========================================================================
    // Overlay Management
    // ==========================================================================

    /// Sets the overlay resolver for automatic overlay discovery.
    ///
    /// Once set, overlays are managed automatically during layout:
    /// - [`compute_layout_with_text`](Self::compute_layout_with_text) calls the resolver
    ///   to discover overlay registrations in the view tree
    /// - The resolver creates [`OverlayLayer`]s for visible overlays
    /// - Overlay layers are stored and rendered above the main tree
    ///
    /// Pass `None` to disable automatic overlay management.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // One-time setup (typically in app initialization)
    /// tree.set_overlay_resolver(Some(Box::new(lumina_ui::StandardResolver)));
    ///
    /// // Now overlays work automatically
    /// tree.set_root(build_ui());  // Contains Modal::new().build()
    /// tree.compute_layout_with_text(w, h, &mut measurer)?;  // Discovers & creates overlays
    /// ```
    pub fn set_overlay_resolver(&mut self, resolver: Option<Box<dyn OverlayResolver>>) {
        self.overlay_resolver = resolver;
    }

    /// Returns a reference to the current overlay resolver, if any.
    pub fn overlay_resolver(&self) -> Option<&dyn OverlayResolver> {
        self.overlay_resolver.as_deref()
    }

    /// Adds or replaces an overlay layer.
    ///
    /// If a layer with the same key already exists, it is replaced.
    /// New layers are added at the end (rendered on top).
    ///
    /// # Example
    ///
    /// ```ignore
    /// let modal_tree = ViewTree::new(dialog_content)?;
    /// tree.set_overlay(OverlayLayer::new("my-modal", modal_tree).as_modal(0.5));
    /// ```
    pub fn set_overlay(&mut self, mut layer: OverlayLayer) {
        // An overlay's text resolves against the tokens of the tree it sits
        // over; resolvers build overlay trees fresh, at the default tokens.
        layer.tree.set_design_tokens(self.design_tokens);
        // A child cannot exist without its parent: a registration that
        // outlived the content it sat in still declares a layer, and that
        // layer must not come back on its own.
        if let Some(p) = layer.parent.as_deref()
            && !self.overlays.iter().any(|o| o.key == p)
        {
            if let Some(pos) = self.overlays.iter().position(|o| o.key == layer.key) {
                let stale = self.overlays.remove(pos);
                self.absorb_dropped_overlay_presence(&stale.tree);
            }
            return;
        }
        // Overlays render into the same framebuffer as this tree, so they
        // share its device pixel grid. Resolvers build overlay trees fresh
        // (scale factor at its 1.0 default), and without the real scale the
        // settled-offset snap in `effective_render_transform` and the
        // per-subtree device-pixel snap would round to the wrong grid.
        layer.tree.scale_factor = self.scale_factor;
        // Check if layer with this key exists
        if let Some(pos) = self.overlays.iter().position(|o| o.key == layer.key) {
            // Note: Interaction state is managed externally via InteractionContext,
            // so it persists automatically across overlay tree rebuilds.

            // Preserve overlay animation state
            layer.animation_spring = self.overlays[pos].animation_spring.clone();
            layer.animation_progress = self.overlays[pos].animation_progress;
            layer.is_closing = self.overlays[pos].is_closing;

            // Transfer pointer event state from old tree to new tree via key mapping.
            // Without this, press_owner is lost on rebuild and clicks never fire.
            let old_tree = &self.overlays[pos].tree;
            if let Some(owner) = old_tree.press_owner
                && let Some(key) = Self::find_key_for_id(&old_tree.key_to_id, owner.view)
                && let Some(&view) = layer.tree.key_to_id.get(&key)
            {
                layer.tree.press_owner =
                    Some(super::view_tree_events::PressOwner { view, ..owner });
            }
            layer.tree.press_feedback = old_tree.press_feedback.clone();
            layer.tree.scroll_latch = old_tree.scroll_latch.clone();
            if let Some(old_id) = old_tree.captured_view
                && let Some(key) = Self::find_key_for_id(&old_tree.key_to_id, old_id)
                && let Some(&new_id) = layer.tree.key_to_id.get(&key)
            {
                layer.tree.captured_view = Some(new_id);
            }

            // Transfer click counting state
            layer.tree.click_count = old_tree.click_count;
            layer.tree.last_click_time = old_tree.last_click_time;
            layer.tree.last_click_pos = old_tree.last_click_pos;
            layer.tree.last_click_button = old_tree.last_click_button;

            // Transfer the armed/active pan gesture the same way as
            // captured_view. Overlay trees are rebuilt every frame, so
            // without this a swipe on an overlay surface (sheet dismiss) is
            // disarmed one frame after it begins. A pan whose view has no key
            // in the new tree is dropped — its handler is unreachable.
            if let Some(mut pan) = self.overlays[pos].tree.pan_interaction.take() {
                let old_keys = &self.overlays[pos].tree.key_to_id;
                let survived = pan.remap_view_id(|old_id| {
                    let key = Self::find_key_for_id(old_keys, old_id)?;
                    let &new_id = layer.tree.key_to_id.get(&key)?;
                    Some(new_id)
                });
                if survived {
                    layer.tree.pan_interaction = Some(pan);
                }
            }

            // Migrate in-flight presence exit ghosts so a resolver rebuilding
            // the overlay tree each frame doesn't drop exits mid-animation,
            // along with any exit records the interaction context hasn't
            // drained yet.
            layer.tree.presence_ghosts =
                std::mem::take(&mut self.overlays[pos].tree.presence_ghosts);
            layer.tree.presence_exited_keys =
                std::mem::take(&mut self.overlays[pos].tree.presence_exited_keys);
            layer.tree.motion_preference = self.motion_preference;

            // A replacement tree is this overlay's rebuild — the resolver
            // builds fresh content every resolve, so `set_root` (where main
            // trees capture exits) never runs here. Detect presence children
            // that vanish across the swap and freeze their ghosts from the
            // outgoing tree's still-warm scene cache.
            layer
                .tree
                .capture_presence_exits_from(&self.overlays[pos].tree);

            self.overlays[pos] = layer;
        } else {
            layer.tree.motion_preference = self.motion_preference;
            // A child goes directly above its parent's subtree, so it paints
            // over the parent and under anything opened later; a top-level
            // layer sorts by z-index (stable: equal z keeps insertion order).
            let insert_pos = match layer
                .parent
                .as_deref()
                .and_then(|p| self.overlay_subtree_end(p))
            {
                Some(end) => end,
                None => {
                    let z = layer.z_index;
                    self.overlays
                        .iter()
                        .position(|o| o.z_index > z)
                        .unwrap_or(self.overlays.len())
                }
            };
            self.overlays.insert(insert_pos, layer);
        }
    }

    /// The index just past `parent_key` and every layer descending from it,
    /// or `None` when no such layer exists.
    fn overlay_subtree_end(&self, parent_key: &str) -> Option<usize> {
        let start = self.overlays.iter().position(|o| o.key == parent_key)?;
        let mut end = start + 1;
        while end < self.overlays.len()
            && self.overlay_descends_from(&self.overlays[end], parent_key)
        {
            end += 1;
        }
        Some(end)
    }

    fn overlay_descends_from(&self, layer: &OverlayLayer, ancestor: &str) -> bool {
        // Also ends the walk on a parent cycle.
        const MAX_OVERLAY_NESTING: usize = 16;
        let mut parent = layer.parent.as_deref();
        for _ in 0..MAX_OVERLAY_NESTING {
            match parent {
                Some(p) if p == ancestor => return true,
                Some(p) => {
                    parent = self
                        .overlays
                        .iter()
                        .find(|o| o.key == p)
                        .and_then(|o| o.parent.as_deref());
                }
                None => return false,
            }
        }
        false
    }

    /// Drops every layer whose parent layer is gone. A child rides its parent
    /// out and must not outlive it.
    fn drop_orphaned_overlays(&mut self) {
        loop {
            let keys: HashSet<String> = self.overlays.iter().map(|o| o.key.clone()).collect();
            let Some(index) = self
                .overlays
                .iter()
                .position(|o| o.parent.as_ref().is_some_and(|p| !keys.contains(p)))
            else {
                return;
            };
            let layer = self.overlays.remove(index);
            self.absorb_dropped_overlay_presence(&layer.tree);
        }
    }

    /// Starts the exit animation for an overlay.
    ///
    /// The overlay will animate out according to its exit transition (or entry
    /// transition reversed) and be automatically removed when the animation
    /// completes. Use this for smooth dismissals.
    ///
    /// Returns `true` if the overlay was found and closing started, `false` if
    /// not found or already closing.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Start smooth close animation
    /// tree.close_overlay("my-modal");
    /// // Overlay will be removed automatically after animation completes
    /// ```
    pub fn close_overlay(&mut self, key: &str) -> bool {
        if let Some(overlay) = self.overlays.iter_mut().find(|o| o.key == key)
            && !overlay.is_closing
        {
            overlay.is_closing = true;
            return true;
        }
        false
    }

    /// Removes an overlay immediately by key (no animation).
    ///
    /// Returns the removed layer if found, `None` otherwise.
    /// For animated removal, use [`close_overlay`](Self::close_overlay) instead.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(removed) = tree.remove_overlay("my-modal") {
    ///     println!("Removed overlay: {}", removed.key);
    /// }
    /// ```
    pub fn remove_overlay(&mut self, key: &str) -> Option<OverlayLayer> {
        if let Some(pos) = self.overlays.iter().position(|o| o.key == key) {
            let layer = self.overlays.remove(pos);
            self.absorb_dropped_overlay_presence(&layer.tree);
            self.drop_orphaned_overlays();
            Some(layer)
        } else {
            None
        }
    }

    /// Returns mutable access to an overlay's ViewTree by key.
    ///
    /// This allows updating the overlay's content or transform without
    /// removing and re-adding the layer.
    ///
    /// # Example
    ///
    /// ```ignore
    /// if let Some(tree) = tree.overlay_mut("my-modal") {
    ///     tree.set_root(updated_content)?;
    /// }
    /// ```
    pub fn overlay_mut(&mut self, key: &str) -> Option<&mut ViewTree> {
        self.overlays
            .iter_mut()
            .find(|o| o.key == key)
            .map(|o| &mut o.tree)
    }

    /// Returns a reference to an overlay layer by key.
    pub fn overlay(&self, key: &str) -> Option<&OverlayLayer> {
        self.overlays.iter().find(|o| o.key == key)
    }

    /// Returns an iterator over overlay layers in render order (back to front).
    ///
    /// # Example
    ///
    /// ```ignore
    /// for layer in tree.overlays() {
    ///     println!("Overlay: {} (blocks_pointer: {})", layer.key, layer.blocks_pointer);
    /// }
    /// ```
    pub fn overlays(&self) -> impl Iterator<Item = &OverlayLayer> {
        self.overlays.iter()
    }

    /// Mutable iterator over overlay layers in render order.
    ///
    /// The renderer walks this to generate each overlay tree's scene through
    /// the tree's own persistent scene cache (which needs `&mut`).
    pub(crate) fn overlays_mut(&mut self) -> impl Iterator<Item = &mut OverlayLayer> {
        self.overlays.iter_mut()
    }

    /// Returns the number of active overlay layers.
    pub fn overlay_count(&self) -> usize {
        self.overlays.len()
    }

    /// Removes all overlay layers.
    pub fn clear_overlays(&mut self) {
        for layer in std::mem::take(&mut self.overlays) {
            self.absorb_dropped_overlay_presence(&layer.tree);
        }
    }

    // ==========================================================================
    // Screen Transitions
    // ==========================================================================

    /// Installs a screen transition, replacing any in-flight one.
    ///
    /// # Interruption policy
    ///
    /// If a transition is already running (e.g. a pop during a push, or rapid
    /// back-button mashing), the in-flight one is dropped and the new one starts
    /// from rest. The consumer is expected to have already committed the prior
    /// destination (a navigation stack mutates its own route stack before
    /// emitting the next transition), so the dropped transition's incoming
    /// screen is now represented by the new transition's `outgoing`. This
    /// coalesces bursts into clean steps and bounds the number of live offscreen
    /// trees to one transition at a time.
    pub fn begin_screen_transition(&mut self, transition: ScreenTransition) {
        // Auto-match shared elements between the two screens: tag views with
        // `transition_id` and navigation heroes just work — no second call.
        // The matched morphs ride the screen transition's own progress
        // (`MorphDriver::ScreenSync`), so the hero cannot drift from the push
        // it is riding. No-op under reduced motion or with nothing tagged.
        let transition = self.match_screen_shared_elements(transition);
        self.screen_transition = Some(Box::new(transition));
    }

    /// Returns the in-flight screen transition, if any.
    ///
    /// Read by the renderer (to composite the two screens) and by a resolver's
    /// [`resolve_screen_transition`](super::OverlayResolver::resolve_screen_transition)
    /// (to detect completion before committing).
    pub fn screen_transition(&self) -> Option<&ScreenTransition> {
        self.screen_transition.as_deref()
    }

    /// Advances the in-flight screen transition's shared spring by `dt`.
    ///
    /// Call once per frame, beside
    /// [`update_overlay_animations`](Self::update_overlay_animations). Sets the
    /// transition's state to [`Completed`](super::TransitionState::Completed)
    /// — or [`Cancelled`](super::TransitionState::Cancelled) for an interactive
    /// release that chose cancel — once the spring settles. Returns `true`
    /// while a transition is animating (so the caller keeps redraws flowing),
    /// mirroring `update_overlay_animations`' contract. Returns `false` when
    /// there is no transition, it has already settled, or it is interactively
    /// held (pointer moves drive frames while a finger is down).
    pub fn update_screen_transition(&mut self, dt: f32) -> bool {
        match self.screen_transition.as_mut() {
            Some(transition) => transition.tick(dt),
            None => false,
        }
    }

    /// Drives an interactive screen transition's progress directly from a drag.
    ///
    /// Forwards to [`ScreenTransition::set_progress`]; a no-op when there is no
    /// transition or it is not interactively held. Applied by
    /// [`compute_layout_with_text`](Self::compute_layout_with_text) for
    /// [`ScreenTransitionResolution::Drive`].
    pub fn set_screen_transition_progress(&mut self, progress: f32) {
        if let Some(transition) = self.screen_transition.as_mut() {
            transition.set_progress(progress);
        }
    }

    /// Ends an interactive screen transition's drag with the finger's release
    /// velocity (progress-units/sec), handing progress off to the spring with
    /// [`DEFAULT_RELEASE_THRESHOLD`](super::screen_transition::DEFAULT_RELEASE_THRESHOLD).
    ///
    /// A no-op when there is no transition or it is not interactively held.
    /// Applied by [`compute_layout_with_text`](Self::compute_layout_with_text)
    /// for [`ScreenTransitionResolution::Release`].
    pub fn release_screen_transition(&mut self, velocity: f32) {
        if let Some(transition) = self.screen_transition.as_mut() {
            transition.release(velocity, DEFAULT_RELEASE_THRESHOLD);
        }
    }

    /// Removes and returns the screen transition slot.
    ///
    /// The consumer calls this after observing
    /// [`TransitionState::Completed`](super::TransitionState::Completed) and
    /// committing the destination as live main-tree content.
    pub fn clear_screen_transition(&mut self) -> Option<ScreenTransition> {
        // A screen-synced shared-element transition lives and dies with the
        // screen transition (its suppressed trees are inside the slot being
        // dropped), so it is cleared here too.
        if self
            .shared_element_transition
            .as_deref()
            .is_some_and(SharedElementTransition::is_screen_synced)
        {
            self.clear_shared_transition();
        }
        self.screen_transition.take().map(|boxed| *boxed)
    }

    // ==========================================================================
    // Shared Element Transitions
    // ==========================================================================

    /// Arms shared-element matching for the **next** [`set_root`](Self::set_root).
    ///
    /// During that rebuild, every view tagged with
    /// [`transition_id`](crate::View::transition_id) has its geometry, quad
    /// style, and frozen content snapshotted; ids also present in the new tree
    /// resolve into morphs at the following layout, and the transition begins
    /// [`Running`](super::TransitionState::Running) with its own spring
    /// configured from `transition`. While a morph is in flight its live
    /// destination is hidden (an opacity-0 node transform, restored at
    /// [`clear_shared_transition`](Self::clear_shared_transition)).
    ///
    /// Nothing matched — or reduced motion — produces an immediately-
    /// [`Completed`](super::TransitionState::Completed) transition, so the
    /// consumer's completion observation is uniform.
    ///
    /// # Interruption policy
    ///
    /// Arming while a transition is `Running` snap-commits it first: the
    /// destination un-hides at its resting geometry and the snapshots drop —
    /// the screen-transition coalescing policy. The snap-commit must precede
    /// the arm so the rebuild's old-side capture sees a *live* destination
    /// (a capture during suppression would inherit opacity `0` through the
    /// ghost rule). On top of it rides reversal continuity: the interrupted
    /// spring's state is carried to the next `set_root`, and when that
    /// rebuild's morphs are the interrupted ones with endpoints swapped — a
    /// reverse navigation — the new spring is seeded at `1 − progress` with
    /// negated velocity, so the hero turns around in the air instead of
    /// teleporting to rest and flying fresh. Any other rebuild drops the
    /// carry and starts from rest.
    pub fn begin_shared_transition(&mut self, transition: crate::api::Transition) {
        self.arm_shared(transition, false);
    }

    /// Arms shared-element matching for the next [`set_root`](Self::set_root)
    /// with the resolved transition **gesture-held** at progress `0` instead
    /// of flying on its own spring — the shared-element mirror of
    /// [`ScreenTransition::new_interactive`](super::ScreenTransition::new_interactive).
    ///
    /// Drive it each pointer move with
    /// [`set_shared_transition_progress`](Self::set_shared_transition_progress)
    /// and end the drag with
    /// [`release_shared_transition`](Self::release_shared_transition), which
    /// settles it [`Completed`](super::TransitionState::Completed) (commit)
    /// or [`Cancelled`](super::TransitionState::Cancelled) (the consumer
    /// navigates back — see `release_shared_transition` for the contract).
    ///
    /// Everything else matches [`begin_shared_transition`](Self::begin_shared_transition):
    /// same capture window, same interruption policy, same suppression.
    /// Under reduced motion this too degrades to an instant swap — an app
    /// offering a drag-preview gesture should gate it on the motion
    /// preference, since there is no flight to preview.
    pub fn begin_shared_transition_interactive(&mut self, transition: crate::api::Transition) {
        self.arm_shared(transition, true);
    }

    fn arm_shared(&mut self, transition: crate::api::Transition, interactive: bool) {
        let cleared = self.clear_shared_transition();
        self.shared_carry = cleared.and_then(SharedElementTransition::into_reversal_carry);
        self.shared_pending = None;
        if self.motion_preference.prefers_reduced() {
            // Instant swap, both directions: no snapshots, no suppression.
            self.shared_element_transition = Some(Box::new(SharedElementTransition::completed()));
            self.shared_armed = None;
            self.shared_carry = None;
            return;
        }
        self.shared_armed = Some(super::shared_element::SharedArm {
            transition,
            interactive,
        });
    }

    /// Returns the in-flight shared-element transition, if any.
    ///
    /// Read by the renderer (to composite the morphs) and by the consumer
    /// (to detect completion before clearing).
    pub fn shared_transition(&self) -> Option<&SharedElementTransition> {
        self.shared_element_transition.as_deref()
    }

    /// Advances the in-flight shared-element transition by `dt`.
    ///
    /// Call once per frame beside
    /// [`update_screen_transition`](Self::update_screen_transition). Also
    /// binds — and re-binds — new-endpoint content from the warm scene
    /// cache, gated by fragment generation: only fragments stamped after
    /// resolution may bind (pre-rebuild content under a colliding
    /// installed-id key is structurally unbindable), and a fragment stamped
    /// after the currently bound one re-clones, so an animating destination
    /// flies live instead of freezing at first bind. The initial bind lands
    /// one frame after the destination first renders — invisible in
    /// practice, since the new content's cross-fade alpha is still near zero
    /// then — and each re-bind likewise trails its generation by at most one
    /// tick: one frame of animation lag, never a pop. Returns `true` while a
    /// spring-driven transition is animating; a screen-synced one mirrors
    /// the screen transition's progress instead and never owes frames
    /// itself.
    pub fn update_shared_transition(&mut self, dt: f32) -> bool {
        let Some(mut transition) = self.shared_element_transition.take() else {
            return false;
        };
        // Screen-synced morphs bind from their screen trees' own caches (see
        // the screen-synced arm below) — generations are per-cache and never
        // comparable across trees, so the main cache must not touch them.
        if !transition.is_screen_synced() {
            for morph in &mut transition.morphs {
                // A relaid destination owns its fragment through the per-frame
                // reflow at the layout tail; the cross-fade rebind must not
                // overwrite it with the frozen destination.
                if morph.to_content == crate::api::TransitionContent::Relayout {
                    continue;
                }
                if let Some(fragment) = self.scene_cache.get(&morph.to_key)
                    && fragment.generation > morph.to_min_generation
                    && morph
                        .to_bound_generation
                        .is_none_or(|bound| fragment.generation > bound)
                {
                    morph.to.fragment =
                        super::shared_element::FrozenFragment::from_cached(fragment);
                    morph.to_content_bound = true;
                    morph.to_bound_generation = Some(fragment.generation);
                }
            }
        }
        let animating = if transition.is_screen_synced() {
            // Keep animated endpoint fragments live in both screen trees.
            // This runs until clear, not until completion: a settled morph
            // still renders while awaiting the consumer's clear, and its
            // content must keep matching the (still animating) live copy the
            // clear will un-hide.
            transition.flight_time += dt;
            if let Some(screens) = self.screen_transition.as_deref_mut() {
                super::shared_element::refresh_screen_morph_fragments(&mut transition, screens);
            }
            // One timeline: mirror the screen transition. A cleared or
            // interrupted screen slot snaps the morphs complete with it.
            match self.screen_transition.as_deref() {
                Some(st) => {
                    transition.progress = st.progress;
                    if st.is_completed() {
                        transition.state = super::TransitionState::Completed;
                    }
                }
                None => {
                    transition.progress = 1.0;
                    transition.state = super::TransitionState::Completed;
                }
            }
            false
        } else {
            transition.tick(dt)
        };
        self.shared_element_transition = Some(transition);
        animating
    }

    /// The scene fragment cache, for tests that need to observe what a pass
    /// invalidated.
    #[cfg(test)]
    pub(crate) fn scene_cache_mut(&mut self) -> &mut super::scene_cache::SceneCache {
        &mut self.scene_cache
    }

    /// Re-freezes screen-synced morph endpoints from the live screen trees,
    /// regenerating their fragments first.
    ///
    /// Called by [`apply_image_textures`](Self::apply_image_textures) when the
    /// resolve pass wrote a texture into a screen tree: those trees are frozen
    /// into morph endpoints during the layout pass, one step before anything
    /// could be rasterized. A no-op without a screen-synced morph in flight.
    pub(super) fn rebind_screen_morph_fragments(&mut self) {
        let Some(mut transition) = self.shared_element_transition.take() else {
            return;
        };
        if transition.is_screen_synced()
            && let Some(screens) = self.screen_transition.as_deref_mut()
        {
            super::shared_element::rebind_screen_morph_fragments(&mut transition, screens);
        }
        self.shared_element_transition = Some(transition);
    }

    /// Drives a gesture-held shared-element transition's progress directly
    /// from a drag, clamped to `[0, 1]`. A no-op when there is no transition
    /// or it is not held — the mirror of
    /// [`set_screen_transition_progress`](Self::set_screen_transition_progress).
    pub fn set_shared_transition_progress(&mut self, progress: f32) {
        if let Some(transition) = self.shared_element_transition.as_deref_mut() {
            transition.set_progress(progress);
        }
    }

    /// Ends a gesture-held shared-element transition's drag with the finger's
    /// release velocity (progress-units/sec), handing progress off to the
    /// spring with [`DEFAULT_RELEASE_THRESHOLD`](super::screen_transition::DEFAULT_RELEASE_THRESHOLD)
    /// and the shared fling semantics ([`ScreenTransition::release`](super::ScreenTransition::release)).
    /// A no-op when there is no transition or it is not held.
    ///
    /// # The cancel contract
    ///
    /// A released-backward morph settles
    /// [`Cancelled`](super::TransitionState::Cancelled) at progress `0` —
    /// rendering the *origin* element's frozen geometry. The engine cannot
    /// restore that origin as live content: the rebuild model committed the
    /// new route at `set_root`, and the origin element exists only in the
    /// old tree, which is gone. (This is why the screen slot — which owns
    /// both whole trees — is the primitive for fully gesture-cancellable
    /// route changes.) On observing `Cancelled` the consumer must navigate
    /// back — re-arm and `set_root` the origin route — rather than clear in
    /// place; clearing a cancelled morph without rebuilding un-hides the new
    /// route's destination, a visual teleport. The reversal carry makes the
    /// navigate-back seamless: a cancelled flight rests at `0`, so the
    /// reverse arm seeds at `1` and commits pixel-exactly on its first tick,
    /// with no second flight.
    pub fn release_shared_transition(&mut self, velocity: f32) {
        if let Some(transition) = self.shared_element_transition.as_deref_mut() {
            transition.release(velocity, DEFAULT_RELEASE_THRESHOLD);
        }
    }

    /// Removes and returns the shared-element transition slot, restoring the
    /// node transforms its suppression replaced (the destination re-appears
    /// at its resting geometry — pixel-identical to the settled morph).
    ///
    /// The consumer calls this after observing
    /// [`Completed`](super::TransitionState::Completed) — or, for a held
    /// morph that settled [`Cancelled`](super::TransitionState::Cancelled),
    /// after navigating back (see
    /// [`release_shared_transition`](Self::release_shared_transition));
    /// the navigate-back's re-arm clears the cancelled slot itself.
    pub fn clear_shared_transition(&mut self) -> Option<SharedElementTransition> {
        let transition = self.shared_element_transition.take().map(|boxed| *boxed)?;
        for key in &transition.suppressed {
            self.reveal_after_morph(key);
        }
        Some(transition)
    }

    /// Whether an in-flight shared-element morph hides `key`'s live copy.
    /// Presence skips these keys: the morph owns the key's visibility for
    /// its duration, and a presence fade written meanwhile would be wasted.
    pub(super) fn shared_element_owns_key(&self, key: &str) -> bool {
        self.morph_hidden.contains(key)
    }
}

/// Iterator over views with user data of a specific type.
///
/// Created by [`ViewTree::query_user_data`].
pub struct QueryUserDataIter<'a, T> {
    tree: &'a ViewTree,
    stack: Vec<&'a View>,
    _phantom: std::marker::PhantomData<T>,
}

impl<'a, T: 'static> Iterator for QueryUserDataIter<'a, T> {
    type Item = (ViewId, Option<&'a str>, &'a T, Rect);

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(view) = self.stack.pop() {
            // Push children in reverse order for depth-first traversal
            for child in view.children.iter().rev() {
                self.stack.push(child);
            }

            // Check if this view has matching user data
            if let Some(data) = view.get_user_data::<T>() {
                let bounds = self.tree.get_bounds(view.id()).unwrap_or_default();
                return Some((view.id(), view.get_key(), data, bounds));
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

/// Counts of the views in a subtree whose pixels change from frame to frame
/// without a rebuild — what content caches must not hold.
///
/// Taken by `ViewTree::new` and `set_root` for the whole tree, and by
/// `patch_subtree` for the old and new subtree (to apply a delta to the
/// cached counts) and as a debug invariant check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct LiveContent {
    /// Views running a [`ContinuousAnimation`](crate::api::ContinuousAnimation).
    continuous_animations: usize,
    /// Views showing a foreign texture.
    foreign_textures: usize,
}

impl LiveContent {
    /// Counts `view` and its descendants.
    fn of(view: &View) -> Self {
        let mut live = Self {
            continuous_animations: usize::from(view.animation.is_some()),
            foreign_textures: usize::from(view.foreign_texture_id.is_some()),
        };
        for child in &view.children {
            let below = Self::of(child);
            live.continuous_animations += below.continuous_animations;
            live.foreign_textures += below.foreign_textures;
        }
        live
    }

    /// These counts with a replaced subtree's `old` counts swapped for `new`.
    fn patched(self, old: Self, new: Self) -> Self {
        Self {
            continuous_animations: self
                .continuous_animations
                .saturating_sub(old.continuous_animations)
                + new.continuous_animations,
            foreign_textures: self.foreign_textures.saturating_sub(old.foreign_textures)
                + new.foreign_textures,
        }
    }
}

#[cfg(test)]
#[path = "view_tree_tests/mod.rs"]
mod view_tree_tests;
