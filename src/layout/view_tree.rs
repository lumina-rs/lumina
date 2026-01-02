//! ViewTree: A tree of views with computed layout and event handling.
//!
//! ViewTree manages the synchronization between the View hierarchy and
//! the Taffy layout engine, providing methods to compute layout, handle
//! events, and generate render instances.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use glam::Vec2;
use taffy::prelude::*;

use crate::api::events::{
    EventResult, KeyEvent, Modifiers, PointerEvent, PointerEventKind, PointerType, ScrollEvent,
};
use crate::api::shortcuts::Key;
use crate::api::text_content::{TextAlign, TextOverflow, TextValign};
use crate::api::{InteractionState, Overflow, PlatformOutput, Quad, Style, View, ViewId};

use super::animation::ViewAnimationState;
use super::overlay::{OverlayLayer, OverlayResolver};
use super::taffy_layout::Layout;
use super::text_measurer::TextMeasurer;
use super::tree_helpers::{
    build_node_recursive, build_node_with_text_recursive, collect_text_info_recursive,
};
use super::types::{
    ClippedQuadGroup, FocusDirection, LayoutError, PositionedText, Rect, RenderTransform,
};

// ==========================================================================
// Scroll Offset Interpolation
// ==========================================================================

/// Interpolated scroll offset for smooth scrolling.
///
/// Stores both the previous and current scroll positions, allowing linear
/// interpolation between them based on the engine's alpha value. This decouples
/// physics updates (fixed timestep) from rendering (variable frame rate).
#[derive(Clone, Copy)]
struct InterpolatedOffset {
    prev: (f32, f32),
    current: (f32, f32),
}

impl InterpolatedOffset {
    /// Creates a new interpolated offset, initializing both prev and current
    /// to the same value to avoid stutter on first frame.
    fn new(x: f32, y: f32) -> Self {
        Self {
            prev: (x, y),
            current: (x, y),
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
    root: View,
    /// Taffy layout engine
    layout: Layout,
    /// Mapping from ViewId to Taffy NodeId
    view_to_node: HashMap<ViewId, NodeId>,
    /// Mapping from stable key to ViewId (for O(1) lookup by key)
    key_to_id: HashMap<Cow<'static, str>, ViewId>,
    /// Root node ID
    root_node: Option<NodeId>,
    /// Cached text measurements for views with text content
    text_measurements: HashMap<ViewId, (f32, f32)>,

    // === Interaction State ===
    /// The view currently under the pointer (for hover effects)
    hovered_view: Option<ViewId>,
    /// The view that currently has keyboard focus
    focused_view: Option<ViewId>,
    /// True if focus came from keyboard (show focus ring)
    focus_visible: bool,
    /// View where pointer was pressed (for click detection)
    pointer_down_view: Option<ViewId>,
    /// When the pointer went down
    pointer_down_time: Instant,
    /// View that has captured all pointer events (for drag operations)
    captured_view: Option<ViewId>,
    /// Views currently in pressed state (pointer down)
    pressed_views: HashSet<ViewId>,
    /// Views currently selected (e.g., in a list)
    selected_views: HashSet<ViewId>,
    /// Views currently disabled (non-interactive)
    disabled_views: HashSet<ViewId>,

    // === Animation State ===
    /// Animation state for views with interactive styles
    animation_states: HashMap<ViewId, ViewAnimationState>,

    // === Render Transform ===
    /// Transform applied during render data generation (for overlays, modals, etc.)
    render_transform: Option<RenderTransform>,
    /// Cached bounds of the root view (computed during layout)
    cached_root_bounds: Option<Rect>,

    // === Scroll Transform ===
    /// Per-view scroll offsets applied at render time (for efficient scrolling).
    ///
    /// When a view has a scroll offset, its children are shifted by that amount
    /// during quad/text generation without requiring a layout rebuild.
    scroll_offsets: HashMap<ViewId, InterpolatedOffset>,

    // === Double-click Tracking ===
    /// When the last click occurred
    last_click_time: Instant,
    /// Position of the last click
    last_click_pos: (f32, f32),
    /// Current click count (1, 2, or 3)
    click_count: u8,
    /// System double-click interval (default 500ms)
    double_click_interval: Duration,
    /// Max movement for multi-click (default 4.0 pixels)
    double_click_distance: f32,
    /// Button of the last click (for multi-click detection)
    last_click_button: u8,

    // === Winit Integration ===
    /// Current keyboard modifier state (for handle_window_event)
    modifiers: Modifiers,
    /// Current scale factor for physical-to-logical coordinate conversion
    scale_factor: f32,
    /// Current cursor position in logical coordinates
    cursor_position: (f32, f32),

    // === Overlay System ===
    /// Overlay layers rendered above the main tree.
    ///
    /// Layers are ordered back-to-front (first = bottom, last = top).
    overlays: Vec<OverlayLayer>,
    /// Resolver for discovering overlay registrations during layout.
    ///
    /// When set, `compute_layout_with_text` automatically discovers overlays
    /// via `query_user_data` and creates corresponding layers.
    overlay_resolver: Option<Box<dyn OverlayResolver>>,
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
        let now = Instant::now();
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
            key_to_id: HashMap::new(),
            root_node: None,
            text_measurements: HashMap::new(),
            // Interaction state
            hovered_view: None,
            focused_view: None,
            focus_visible: false,
            pointer_down_view: None,
            pointer_down_time: now,
            captured_view: None,
            pressed_views: HashSet::new(),
            selected_views: HashSet::new(),
            disabled_views: HashSet::new(),
            // Animation state
            animation_states: HashMap::new(),
            // Render transform
            render_transform: None,
            cached_root_bounds: None,
            // Scroll transform
            scroll_offsets: HashMap::new(),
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
            // Overlay system
            overlays: Vec::new(),
            overlay_resolver: None,
        };
        tree.build_layout_tree()?;
        Ok(tree)
    }

    /// Rebuilds the layout tree from the view hierarchy.
    fn build_layout_tree(&mut self) -> Result<(), LayoutError> {
        self.view_to_node.clear();
        self.key_to_id.clear();
        let root_node = build_node_recursive(&self.root, &mut self.layout, &mut self.view_to_node)?;
        self.root_node = Some(root_node);

        // Populate key_to_id mapping (collect into Vec first to avoid borrow issues)
        let keys = Self::collect_keys_from_view(&self.root);
        for (key, id) in keys {
            self.key_to_id.insert(key, id);
        }

        Ok(())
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

    /// Updates the root view and rebuilds the layout tree.
    ///
    /// State is preserved for views with stable keys. When a view in the new tree
    /// has the same key as a view in the old tree, its interaction state (hover,
    /// focus, pressed, animation) is transferred automatically.
    ///
    /// Views without keys lose all state on rebuild.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if the layout tree cannot be rebuilt.
    pub fn set_root(&mut self, root: View) -> Result<(), LayoutError> {
        // Save old key→ViewId mapping for state transfer
        let old_key_to_id = std::mem::take(&mut self.key_to_id);

        // Save state that needs to be transferred by key
        let old_hovered_key = self
            .hovered_view
            .and_then(|id| self.find_key_for_id(&old_key_to_id, id));
        let old_focused_key = self
            .focused_view
            .and_then(|id| self.find_key_for_id(&old_key_to_id, id));
        let old_focus_visible = self.focus_visible;

        // Collect keyed pressed/selected/disabled views
        let old_pressed_keys: Vec<_> = self
            .pressed_views
            .iter()
            .filter_map(|id| self.find_key_for_id(&old_key_to_id, *id))
            .collect();
        let old_selected_keys: Vec<_> = self
            .selected_views
            .iter()
            .filter_map(|id| self.find_key_for_id(&old_key_to_id, *id))
            .collect();
        let old_disabled_keys: Vec<_> = self
            .disabled_views
            .iter()
            .filter_map(|id| self.find_key_for_id(&old_key_to_id, *id))
            .collect();

        // Collect keyed animation states
        let old_animation_keys: Vec<_> = self
            .animation_states
            .iter()
            .filter_map(|(id, state)| {
                self.find_key_for_id(&old_key_to_id, *id)
                    .map(|key| (key, state.clone()))
            })
            .collect();

        // Preserve captured view by key (for drag operations across rebuilds)
        let old_captured_key = self
            .captured_view
            .and_then(|id| self.find_key_for_id(&old_key_to_id, id));

        // Clear all state (ViewIds are about to become invalid)
        self.animation_states.clear();
        self.hovered_view = None;
        self.focused_view = None;
        self.focus_visible = false;
        self.pressed_views.clear();
        self.selected_views.clear();
        self.disabled_views.clear();
        self.captured_view = None;
        self.pointer_down_view = None;

        // Rebuild with new root
        self.root = root;
        self.build_layout_tree()?;

        // Transfer state to new ViewIds using keys
        if let Some(key) = old_hovered_key {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.hovered_view = Some(new_id);
            }
        }
        if let Some(key) = old_focused_key {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.focused_view = Some(new_id);
                self.focus_visible = old_focus_visible;
            }
        }
        for key in old_pressed_keys {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.pressed_views.insert(new_id);
            }
        }
        for key in old_selected_keys {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.selected_views.insert(new_id);
            }
        }
        for key in old_disabled_keys {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.disabled_views.insert(new_id);
            }
        }
        for (key, state) in old_animation_keys {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.animation_states.insert(new_id, state);
            }
        }

        // Restore captured view by key (preserves drag across rebuilds)
        if let Some(key) = old_captured_key {
            if let Some(&new_id) = self.key_to_id.get(&key) {
                self.captured_view = Some(new_id);
            }
        }

        Ok(())
    }

    /// Finds the key for a ViewId by reverse lookup in a key→id map.
    fn find_key_for_id(
        &self,
        key_to_id: &HashMap<Cow<'static, str>, ViewId>,
        id: ViewId,
    ) -> Option<Cow<'static, str>> {
        key_to_id
            .iter()
            .find(|(_, v)| **v == id)
            .map(|(k, _)| k.clone())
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
        // 1. Layout main tree
        self.compute_layout_with_text_internal(width, height, text_measurer)?;

        // 2. If resolver is set, discover and create overlays
        if let Some(resolver) = self.overlay_resolver.take() {
            // Call resolver with shared reference to self
            let layers = resolver.resolve(self, text_measurer, (width, height));

            // Put resolver back
            self.overlay_resolver = Some(resolver);

            // Track which overlays are still active
            let active_keys: HashSet<String> = layers.iter().map(|l| l.key.clone()).collect();

            // Remove stale overlays (those no longer returned by resolver)
            self.overlays.retain(|o| active_keys.contains(&o.key));

            // Add/update active overlays
            for layer in layers {
                self.set_overlay(layer);
            }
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
        // Clear previous measurements
        self.text_measurements.clear();

        // Collect text measurement info for non-wrapping text, then measure
        // Wrapping text will be measured during layout with available width
        let text_info = collect_text_info_recursive(&self.root);
        for (view_id, text, font_size, line_height, max_width) in text_info {
            let (w, h) = text_measurer.measure_text(&text, font_size, line_height, max_width);
            self.text_measurements.insert(view_id, (w, h));
        }

        // Rebuild layout tree with text measurements applied as min_size
        // (wrapping text nodes get NodeContext for lazy measurement)
        self.rebuild_layout_tree_with_text()?;

        // Compute layout with measure function for wrapping text
        if let Some(root) = self.root_node {
            self.layout.compute_with_measure(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
                |text, font_size, line_height, max_width| {
                    text_measurer.measure_text(text, font_size, line_height, max_width)
                },
            )?;
        }
        self.update_cached_bounds();
        Ok(())
    }

    /// Rebuilds the layout tree, applying text measurements as intrinsic sizes.
    fn rebuild_layout_tree_with_text(&mut self) -> Result<(), LayoutError> {
        self.view_to_node.clear();
        self.key_to_id.clear();
        let root_node = build_node_with_text_recursive(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &self.text_measurements,
        )?;
        self.root_node = Some(root_node);

        // Populate key_to_id mapping
        let keys = Self::collect_keys_from_view(&self.root);
        for (key, id) in keys {
            self.key_to_id.insert(key, id);
        }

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
    ///     .add_view_tree(&main_tree)
    ///     .add_view_tree(&modal_tree) // Transform applied automatically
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

    /// Returns the cached bounds of the root view.
    ///
    /// This is computed during layout and used as the default pivot point
    /// for scaling transforms. Returns `None` if layout hasn't been computed.
    pub fn cached_bounds(&self) -> Option<Rect> {
        self.cached_root_bounds
    }

    // ==========================================================================
    // Scroll Offsets
    // ==========================================================================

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
        if x == 0.0 && y == 0.0 {
            self.scroll_offsets.remove(&view_id);
        } else if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            offset.advance(x, y);
        } else {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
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
            self.set_scroll_offset(id, x, y);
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
        if x == 0.0 && y == 0.0 {
            self.scroll_offsets.remove(&view_id);
        } else if let Some(offset) = self.scroll_offsets.get_mut(&view_id) {
            offset.current = (x, y);
        } else {
            self.scroll_offsets
                .insert(view_id, InterpolatedOffset::new(x, y));
        }
    }

    /// Updates only the `current` scroll offset by stable key.
    ///
    /// See [`set_scroll_offset_current`] for usage details.
    pub fn set_scroll_offset_current_by_key(&mut self, key: &str, x: f32, y: f32) -> bool {
        if let Some(&id) = self.key_to_id.get(key) {
            self.set_scroll_offset_current(id, x, y);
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

    /// Returns the current scroll offset for a view, if any.
    ///
    /// Returns the `current` value (not interpolated). For interpolated values,
    /// use the generated quads from [`generate_animated_clipped_quads`].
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
    ///     .animated_clipped_view_tree(&tree, alpha)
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
    /// for the entire animation, matching Apple/browser behavior.
    pub fn needs_rtt(&self) -> bool {
        self.render_transform
            .as_ref()
            .map(|t| t.force_rtt || (t.scale - 1.0).abs() > 0.001 || t.opacity < 0.999)
            .unwrap_or(false)
    }

    /// Updates the cached root bounds from the current layout.
    fn update_cached_bounds(&mut self) {
        if let Some(root_node) = self.root_node {
            if let Ok(layout) = self.layout.get_layout(root_node) {
                self.cached_root_bounds = Some(Rect::new(
                    layout.location.x,
                    layout.location.y,
                    layout.size.width,
                    layout.size.height,
                ));
            }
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
        self.generate_quads_internal(true)
    }

    /// Generates quads ignoring any render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    /// This avoids font atlas exhaustion during scale animations.
    pub fn generate_quads_untransformed(&self) -> Vec<Quad> {
        self.generate_quads_internal(false)
    }

    /// Internal quad generation with optional transform application.
    fn generate_quads_internal(&self, apply_transform: bool) -> Vec<Quad> {
        let mut quads_with_z: Vec<(f32, Quad)> = Vec::new();
        if self.root_node.is_some() {
            self.generate_quads_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                &mut quads_with_z,
                apply_transform,
            );
        }
        // Sort by z_index using stable sort to maintain tree order for equal z values
        quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        // Strip z_index and return just the quads
        quads_with_z.into_iter().map(|(_, quad)| quad).collect()
    }

    /// Recursively generates quads for a view and its children.
    ///
    /// The `parent_z` parameter accumulates z-indices from ancestor views,
    /// ensuring children of high-z containers render above lower layers.
    ///
    /// When `apply_transform` is false, the render transform is ignored,
    /// generating quads at 100% scale for render-to-texture.
    fn generate_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        quads: &mut Vec<(f32, Quad)>,
        apply_transform: bool,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let base_width = layout.size.width;
        let base_height = layout.size.height;

        // Apply render transform if present AND requested
        let (x, y, width, height, opacity_mult, scale) = if apply_transform {
            if let Some(transform) = &self.render_transform {
                let bounds =
                    self.cached_root_bounds
                        .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
                let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
                (
                    tx,
                    ty,
                    base_width * transform.scale,
                    base_height * transform.scale,
                    transform.opacity,
                    transform.scale,
                )
            } else {
                (base_x, base_y, base_width, base_height, 1.0, 1.0)
            }
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        };

        let style = &view.style;

        // Effective z is this view's z_index plus all ancestors' z_indices
        let effective_z = parent_z + style.z_index;

        // Generate outline quad FIRST (renders behind the main element)
        // Uses SDF border rendering for efficient stroke-only rendering.
        // Requires material registration via Quad::to_instance(compositor).
        if style.outline_width > 0.0 && style.outline_color.a > 0.0 {
            let scaled_outline_width = style.outline_width * scale;
            let scaled_outline_offset = style.outline_offset * scale;
            let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;
            let outline_radii = [
                (style.corner_radii[0] * scale + total_offset).max(0.0),
                (style.corner_radii[1] * scale + total_offset).max(0.0),
                (style.corner_radii[2] * scale + total_offset).max(0.0),
                (style.corner_radii[3] * scale + total_offset).max(0.0),
            ];
            // Outline renders slightly in front to avoid being covered by parent backgrounds.
            // Since the outline is physically outside the element bounds (due to offset),
            // it will still appear as a ring around the element, not on top of it.
            let outline_z = effective_z + 0.001;

            let mut outline_color = style.outline_color;
            outline_color.a *= opacity_mult;

            quads.push((
                outline_z,
                Quad {
                    position: [x - total_offset, y - total_offset, outline_z],
                    size: [width + total_offset * 2.0, height + total_offset * 2.0],
                    style: Style::new()
                        .border(scaled_outline_width, outline_color)
                        .corner_radii(outline_radii),
                },
            ));
        }

        // Only generate a quad if the view has visible content
        if style.background.a > 0.0 || style.material_id > 0 || style.inline_material.is_some() {
            let mut quad_style = style.clone();
            // Apply opacity transform
            quad_style.background.a *= opacity_mult;
            quad_style.border_color.a *= opacity_mult;
            // Scale corner radii
            for radius in &mut quad_style.corner_radii {
                *radius *= scale;
            }

            quads.push((
                effective_z,
                Quad {
                    position: [x, y, effective_z],
                    size: [width, height],
                    style: quad_style,
                },
            ));
        }

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Non-animated: use current offset directly
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) =
            self.scroll_offsets.get(&view.id()).map(|o| o.current)
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse into children with accumulated z (using base coordinates for layout)
        for child in &view.children {
            self.generate_quads_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                quads,
                apply_transform,
            );
        }
    }

    /// Generates Quads grouped by clip rect for scissor clipping.
    ///
    /// This method respects the `overflow` property on views. Views with
    /// `Overflow::Hidden` will clip their children to their bounds.
    ///
    /// Z-indices are cumulative (see [`generate_quads`](Self::generate_quads)).
    pub fn generate_clipped_quads(&self) -> Vec<ClippedQuadGroup> {
        let mut quads_with_z: Vec<(f32, Option<[f32; 4]>, Quad)> = Vec::new();

        if self.root_node.is_some() {
            self.generate_clipped_quads_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                None,
                &mut quads_with_z,
            );
        }

        // Sort by z_index (stable sort maintains tree order for equal z values)
        quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // Group by clip_rect (maintaining z-sorted order within each group)
        let mut groups: Vec<ClippedQuadGroup> = Vec::new();
        for (_, clip_rect, quad) in quads_with_z {
            Self::add_quad_to_group(&mut groups, clip_rect, quad);
        }

        // Merge groups with the same clip_rect
        Self::merge_clip_groups(groups)
    }

    /// Recursively generates quads with clip rect tracking.
    fn generate_clipped_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        current_clip: Option<[f32; 4]>,
        quads: &mut Vec<(f32, Option<[f32; 4]>, Quad)>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let base_width = layout.size.width;
        let base_height = layout.size.height;

        // Apply render transform if present
        let (x, y, width, height, opacity_mult) = if let Some(transform) = &self.render_transform {
            let bounds =
                self.cached_root_bounds
                    .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
            let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
            (
                tx,
                ty,
                base_width * transform.scale,
                base_height * transform.scale,
                transform.opacity,
            )
        } else {
            (base_x, base_y, base_width, base_height, 1.0)
        };

        let style = &view.style;
        let effective_z = parent_z + style.z_index;

        // Generate quad for this view if it has visible content
        if style.background.a > 0.0 || style.material_id > 0 || style.inline_material.is_some() {
            let mut quad_style = style.clone();
            // Apply opacity transform
            quad_style.background.a *= opacity_mult;
            quad_style.border_color.a *= opacity_mult;
            // Scale corner radii
            if let Some(transform) = &self.render_transform {
                for radius in &mut quad_style.corner_radii {
                    *radius *= transform.scale;
                }
            }

            let quad = Quad {
                position: [x, y, effective_z],
                size: [width, height],
                style: quad_style,
            };

            quads.push((effective_z, current_clip, quad));
        }

        // Determine clip rect for children (in transformed space)
        let child_clip = if style.overflow == Overflow::Hidden {
            let view_bounds = [x, y, width, height];
            Some(Self::intersect_clip_rects(current_clip, view_bounds))
        } else {
            current_clip
        };

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Non-animated: use current offset directly
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) =
            self.scroll_offsets.get(&view.id()).map(|o| o.current)
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse into children with accumulated z and potentially new clip rect
        // (using base coordinates for layout traversal)
        for child in &view.children {
            self.generate_clipped_quads_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                child_clip,
                quads,
            );
        }
    }

    /// Adds a quad to the appropriate group based on clip rect.
    fn add_quad_to_group(
        groups: &mut Vec<ClippedQuadGroup>,
        clip_rect: Option<[f32; 4]>,
        quad: Quad,
    ) {
        for group in groups.iter_mut() {
            if group.clip_rect == clip_rect {
                group.quads.push(quad);
                return;
            }
        }

        groups.push(ClippedQuadGroup {
            clip_rect,
            quads: vec![quad],
        });
    }

    /// Intersects two clip rects, returning the overlapping region.
    fn intersect_clip_rects(current: Option<[f32; 4]>, new_bounds: [f32; 4]) -> [f32; 4] {
        match current {
            None => new_bounds,
            Some([cx, cy, cw, ch]) => {
                let [nx, ny, nw, nh] = new_bounds;

                let left = cx.max(nx);
                let top = cy.max(ny);
                let right = (cx + cw).min(nx + nw);
                let bottom = (cy + ch).min(ny + nh);

                let width = (right - left).max(0.0);
                let height = (bottom - top).max(0.0);

                [left, top, width, height]
            }
        }
    }

    /// Merges groups with identical clip rects for rendering efficiency.
    fn merge_clip_groups(groups: Vec<ClippedQuadGroup>) -> Vec<ClippedQuadGroup> {
        let mut merged: Vec<ClippedQuadGroup> = Vec::new();

        for group in groups.into_iter() {
            let mut found_idx = None;
            for (idx, existing) in merged.iter().enumerate() {
                if existing.clip_rect == group.clip_rect {
                    found_idx = Some(idx);
                    break;
                }
            }
            if let Some(idx) = found_idx {
                merged[idx].quads.extend(group.quads);
            } else {
                merged.push(group);
            }
        }

        merged
    }

    // ==========================================================================
    // Animated Clipped Quad Generation
    // ==========================================================================

    /// Generates animated quads with clip rect tracking for scissor-based clipping.
    ///
    /// This combines the functionality of [`generate_animated_quads`](Self::generate_animated_quads)
    /// and [`generate_clipped_quads`](Self::generate_clipped_quads):
    /// - Applies interactive style transitions (hover, focus, pressed, etc.)
    /// - Tracks clip rectangles from `Overflow::Hidden` views
    /// - Returns groups that can be rendered with scissor rects
    /// - Interpolates scroll offsets between previous and current physics states
    ///
    /// Use this when you have both interactive elements AND overflow clipping.
    ///
    /// # Arguments
    ///
    /// * `alpha` - Interpolation factor (0.0-1.0) from [`Engine::interpolation_alpha`].
    ///   Scroll offsets are linearly interpolated between their previous and current
    ///   positions based on this value, enabling smooth scrolling independent of
    ///   physics tick rate.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let alpha = engine.interpolation_alpha();
    /// let groups = tree.generate_animated_clipped_quads(alpha);
    /// compositor.render_clipped_quads(encoder, target, &groups, clear, time)?;
    /// ```
    pub fn generate_animated_clipped_quads(&self, alpha: f32) -> Vec<ClippedQuadGroup> {
        let mut quads_with_z: Vec<(f32, Option<[f32; 4]>, Quad)> = Vec::new();

        if self.root_node.is_some() {
            self.generate_animated_clipped_quads_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                None,
                &mut quads_with_z,
                true,
                alpha,
            );
        }

        // Sort by z_index (stable sort maintains tree order for equal z values)
        quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

        // Group by clip_rect (maintaining z-sorted order within each group)
        let mut groups: Vec<ClippedQuadGroup> = Vec::new();
        for (_, clip_rect, quad) in quads_with_z {
            Self::add_quad_to_group(&mut groups, clip_rect, quad);
        }

        // Merge groups with the same clip_rect
        Self::merge_clip_groups(groups)
    }

    /// Generates positioned text with clip bounds from `Overflow::Hidden` ancestors.
    ///
    /// Unlike [`generate_positioned_text`](Self::generate_positioned_text), this version
    /// propagates clip bounds from parent containers with `Overflow::Hidden`, enabling
    /// proper text clipping in scroll containers and virtualized lists.
    ///
    /// # Arguments
    ///
    /// * `alpha` - Interpolation factor (0.0-1.0) for scroll offset interpolation.
    ///   Must match the alpha passed to [`generate_animated_clipped_quads`] to keep
    ///   text and quads in sync.
    pub fn generate_clipped_positioned_text(&self, alpha: f32) -> Vec<PositionedText> {
        let mut text_items = Vec::new();
        if self.root_node.is_some() {
            self.generate_clipped_text_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                None,
                &mut text_items,
                true,
                alpha,
            );
        }
        text_items
    }

    /// Recursively generates positioned text with inherited clip bounds.
    #[allow(clippy::too_many_arguments)]
    fn generate_clipped_text_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        inherited_clip: Option<[f32; 4]>,
        text_items: &mut Vec<PositionedText>,
        apply_transform: bool,
        alpha: f32,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let view_width = layout.size.width;
        let view_height = layout.size.height;

        // Effective z is this view's z_index plus all ancestors' z_indices
        let effective_z = parent_z + view.style.z_index;

        // Get padding for content area
        let padding = [
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ];

        // Content area after padding (in layout space)
        let content_x = base_x + padding[3];
        let content_y = base_y + padding[0];
        let content_width = view_width - padding[1] - padding[3];
        let content_height = view_height - padding[0] - padding[2];

        // Apply render transform if present
        let (x, y, width, height, scale, opacity_mult) = if apply_transform {
            if let Some(transform) = &self.render_transform {
                let bounds =
                    self.cached_root_bounds
                        .unwrap_or(Rect::new(0.0, 0.0, view_width, view_height));
                let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
                (
                    tx,
                    ty,
                    view_width * transform.scale,
                    view_height * transform.scale,
                    transform.scale,
                    transform.opacity,
                )
            } else {
                (base_x, base_y, view_width, view_height, 1.0, 1.0)
            }
        } else {
            (base_x, base_y, view_width, view_height, 1.0, 1.0)
        };

        // Determine clip rect for children (in transformed space)
        let child_clip = if view.style.overflow == Overflow::Hidden {
            let view_bounds = [x, y, width, height];
            Some(Self::intersect_clip_rects(inherited_clip, view_bounds))
        } else {
            inherited_clip
        };

        if let Some(tc) = &view.text_content
            && !tc.text.is_empty()
        {
            let (text_width, text_height) = self
                .text_measurements
                .get(&view.id())
                .copied()
                .unwrap_or((0.0, tc.line_height));

            // Compute text position in layout space
            let layout_text_x = match tc.align {
                TextAlign::Start => content_x,
                TextAlign::Center => content_x + (content_width - text_width) / 2.0,
                TextAlign::End => content_x + content_width - text_width,
            };

            let layout_text_y = match tc.valign {
                TextValign::Top => content_y,
                TextValign::Center => content_y + (content_height - text_height) / 2.0,
                TextValign::Bottom => content_y + content_height - text_height,
            };

            // Apply render transform if present AND requested
            let (final_text_x, final_text_y) = if apply_transform {
                if let Some(transform) = &self.render_transform {
                    let bounds = self.cached_root_bounds.unwrap_or(Rect::new(
                        0.0,
                        0.0,
                        view_width,
                        view_height,
                    ));
                    transform.apply_scale(layout_text_x, layout_text_y, &bounds)
                } else {
                    (layout_text_x, layout_text_y)
                }
            } else {
                (layout_text_x, layout_text_y)
            };

            // For clipped text, use inherited clip bounds (from Overflow::Hidden ancestors)
            // as the primary clip. Fall back to content bounds for text overflow modes.
            let clip_bounds = if inherited_clip.is_some() {
                inherited_clip
            } else {
                // Only set local clip_bounds for text that actually needs clipping
                let needs_clipping = matches!(
                    tc.overflow,
                    TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
                );
                if needs_clipping {
                    if apply_transform {
                        if let Some(transform) = &self.render_transform {
                            let bounds = self.cached_root_bounds.unwrap_or(Rect::new(
                                0.0,
                                0.0,
                                view_width,
                                view_height,
                            ));
                            let (clip_x, clip_y) =
                                transform.apply_scale(content_x, content_y, &bounds);
                            Some([
                                clip_x,
                                clip_y,
                                content_width * scale,
                                content_height * scale,
                            ])
                        } else {
                            Some([content_x, content_y, content_width, content_height])
                        }
                    } else {
                        Some([content_x, content_y, content_width, content_height])
                    }
                } else {
                    None
                }
            };

            // Effective width based on text overflow mode
            let effective_width = match tc.overflow {
                TextOverflow::Wrap { .. } => text_width.min(content_width),
                TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
                    text_width
                }
            };

            // Apply opacity to color
            let color = [
                tc.color.r,
                tc.color.g,
                tc.color.b,
                tc.color.a * opacity_mult,
            ];

            text_items.push(PositionedText {
                view_id: view.id(),
                text: tc.text.clone(),
                x: final_text_x,
                y: final_text_y,
                z_index: effective_z,
                width: effective_width * scale,
                height: text_height.min(content_height) * scale,
                font_size: tc.font_size * scale,
                line_height: tc.line_height * scale,
                color,
                overflow: tc.overflow,
                clip_bounds,
                shadow: tc.shadow,
                outline: tc.outline,
                vibrant: None,
            });
        }

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Interpolate to match quad rendering and prevent text/quad desync
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) = self
            .scroll_offsets
            .get(&view.id())
            .map(|o| o.interpolate(alpha))
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse with updated clip bounds
        for child in &view.children {
            self.generate_clipped_text_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                child_clip,
                text_items,
                apply_transform,
                alpha,
            );
        }
    }

    /// Recursively generates animated quads with clip rect tracking.
    #[allow(clippy::too_many_arguments)]
    fn generate_animated_clipped_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        current_clip: Option<[f32; 4]>,
        quads: &mut Vec<(f32, Option<[f32; 4]>, Quad)>,
        apply_transform: bool,
        alpha: f32,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let base_width = layout.size.width;
        let base_height = layout.size.height;

        // Apply render transform if present AND requested
        let (x, y, width, height, opacity_mult, scale) = if apply_transform {
            if let Some(transform) = &self.render_transform {
                let bounds =
                    self.cached_root_bounds
                        .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
                let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
                (
                    tx,
                    ty,
                    base_width * transform.scale,
                    base_height * transform.scale,
                    transform.opacity,
                    transform.scale,
                )
            } else {
                (base_x, base_y, base_width, base_height, 1.0, 1.0)
            }
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        };

        // Compute effective style with animations applied
        let mut effective_style = self.compute_effective_style(view);

        // Apply render transform to style
        effective_style.background.a *= opacity_mult;
        effective_style.border_color.a *= opacity_mult;
        for radius in &mut effective_style.corner_radii {
            *radius *= scale;
        }

        // Effective z is this view's z_index plus all ancestors' z_indices
        let effective_z = parent_z + effective_style.z_index;

        // Generate outline quad FIRST (renders behind the main element)
        if effective_style.outline_width > 0.0 && effective_style.outline_color.a > 0.0 {
            let scaled_outline_width = effective_style.outline_width * scale;
            let scaled_outline_offset = effective_style.outline_offset * scale;
            let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;

            let outline_radii = [
                (effective_style.corner_radii[0] + total_offset).max(0.0),
                (effective_style.corner_radii[1] + total_offset).max(0.0),
                (effective_style.corner_radii[2] + total_offset).max(0.0),
                (effective_style.corner_radii[3] + total_offset).max(0.0),
            ];

            let outline_z = effective_z + 0.001;

            let mut outline_color = effective_style.outline_color;
            outline_color.a *= opacity_mult;

            quads.push((
                outline_z,
                current_clip,
                Quad {
                    position: [x - total_offset, y - total_offset, outline_z],
                    size: [width + total_offset * 2.0, height + total_offset * 2.0],
                    style: Style::new()
                        .border(scaled_outline_width, outline_color)
                        .corner_radii(outline_radii),
                },
            ));
        }

        // Only generate a quad if the view has visible content
        if effective_style.background.a > 0.0
            || effective_style.material_id > 0
            || effective_style.inline_material.is_some()
        {
            quads.push((
                effective_z,
                current_clip,
                Quad {
                    position: [x, y, effective_z],
                    size: [width, height],
                    style: effective_style,
                },
            ));
        }

        // Determine clip rect for children (in transformed space)
        let child_clip = if view.style.overflow == Overflow::Hidden {
            let view_bounds = [x, y, width, height];
            Some(Self::intersect_clip_rects(current_clip, view_bounds))
        } else {
            current_clip
        };

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Interpolate between prev and current for smooth scrolling
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) = self
            .scroll_offsets
            .get(&view.id())
            .map(|o| o.interpolate(alpha))
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse into children with accumulated z and potentially new clip rect
        for child in &view.children {
            self.generate_animated_clipped_quads_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                child_clip,
                quads,
                apply_transform,
                alpha,
            );
        }
    }

    // ==========================================================================
    // Text Generation
    // ==========================================================================

    /// Generates positioned text data for all Views with text content.
    ///
    /// Call this after [`compute_layout_with_text`](Self::compute_layout_with_text)
    /// to get text positioning information.
    pub fn generate_positioned_text(&self) -> Vec<PositionedText> {
        self.generate_positioned_text_internal(true)
    }

    /// Generates positioned text ignoring any render transform.
    ///
    /// Used for render-to-texture where text is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    pub fn generate_positioned_text_untransformed(&self) -> Vec<PositionedText> {
        self.generate_positioned_text_internal(false)
    }

    /// Internal text generation with optional transform application.
    fn generate_positioned_text_internal(&self, apply_transform: bool) -> Vec<PositionedText> {
        let mut text_items = Vec::new();
        if self.root_node.is_some() {
            self.generate_text_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                &mut text_items,
                apply_transform,
            );
        }
        text_items
    }

    /// Recursively generates positioned text for views with text content.
    ///
    /// The `parent_z` parameter accumulates z-indices from ancestor views,
    /// ensuring text from high-z containers renders above lower layers.
    ///
    /// When `apply_transform` is false, the render transform is ignored,
    /// generating text at 100% scale for render-to-texture.
    fn generate_text_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        text_items: &mut Vec<PositionedText>,
        apply_transform: bool,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let view_width = layout.size.width;
        let view_height = layout.size.height;

        // Effective z is this view's z_index plus all ancestors' z_indices
        let effective_z = parent_z + view.style.z_index;

        // Get padding for content area
        let padding = [
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ];

        // Content area after padding (in layout space)
        let content_x = base_x + padding[3];
        let content_y = base_y + padding[0];
        let content_width = view_width - padding[1] - padding[3];
        let content_height = view_height - padding[0] - padding[2];

        if let Some(tc) = &view.text_content
            && !tc.text.is_empty()
        {
            let (text_width, text_height) = self
                .text_measurements
                .get(&view.id())
                .copied()
                .unwrap_or((0.0, tc.line_height));

            // Compute text position in layout space
            let layout_text_x = match tc.align {
                TextAlign::Start => content_x,
                TextAlign::Center => content_x + (content_width - text_width) / 2.0,
                TextAlign::End => content_x + content_width - text_width,
            };

            let layout_text_y = match tc.valign {
                TextValign::Top => content_y,
                TextValign::Center => content_y + (content_height - text_height) / 2.0,
                TextValign::Bottom => content_y + content_height - text_height,
            };

            // Apply render transform if present AND requested
            let (final_text_x, final_text_y, scale, opacity_mult) = if apply_transform {
                if let Some(transform) = &self.render_transform {
                    let bounds = self.cached_root_bounds.unwrap_or(Rect::new(
                        0.0,
                        0.0,
                        view_width,
                        view_height,
                    ));
                    let (tx, ty) = transform.apply_scale(layout_text_x, layout_text_y, &bounds);
                    (tx, ty, transform.scale, transform.opacity)
                } else {
                    (layout_text_x, layout_text_y, 1.0, 1.0)
                }
            } else {
                (layout_text_x, layout_text_y, 1.0, 1.0)
            };

            // For Clip/Ellipsis/MiddleEllipsis modes, use measured text_width to prevent unwanted wrapping.
            // Text will be clipped at view bounds via clip_bounds.
            // For Wrap mode, clamp to content_width so text wraps at the content boundary.
            let effective_width = match tc.overflow {
                TextOverflow::Wrap { .. } => text_width.min(content_width),
                TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis => {
                    text_width
                }
            };

            // Only set clip_bounds for text that actually needs clipping
            // (Clip/Ellipsis modes where text may exceed container bounds)
            // For Wrap mode, text wraps within bounds so no scissor needed
            let needs_clipping = matches!(
                tc.overflow,
                TextOverflow::Clip | TextOverflow::Ellipsis | TextOverflow::MiddleEllipsis
            );

            // Transform clip bounds if requested
            let clip_bounds = if needs_clipping {
                if apply_transform {
                    if let Some(transform) = &self.render_transform {
                        let bounds = self.cached_root_bounds.unwrap_or(Rect::new(
                            0.0,
                            0.0,
                            view_width,
                            view_height,
                        ));
                        let (clip_x, clip_y) = transform.apply_scale(content_x, content_y, &bounds);
                        Some([
                            clip_x,
                            clip_y,
                            content_width * scale,
                            content_height * scale,
                        ])
                    } else {
                        Some([content_x, content_y, content_width, content_height])
                    }
                } else {
                    Some([content_x, content_y, content_width, content_height])
                }
            } else {
                None
            };

            // Apply opacity to color
            let color = [
                tc.color.r,
                tc.color.g,
                tc.color.b,
                tc.color.a * opacity_mult,
            ];

            // When apply_transform is false (RTT mode), scale = 1.0 and all values
            // stay at their original sizes. The transform is applied later during
            // compositing via the blit pipeline, avoiding font atlas exhaustion.
            text_items.push(PositionedText {
                view_id: view.id(),
                text: tc.text.clone(),
                x: final_text_x,
                y: final_text_y,
                z_index: effective_z,
                width: effective_width * scale,
                height: text_height.min(content_height) * scale,
                font_size: tc.font_size * scale,
                line_height: tc.line_height * scale,
                color,
                overflow: tc.overflow,
                clip_bounds,
                shadow: tc.shadow,
                outline: tc.outline,
                // Vibrant text is configured through compositor.text() API
                vibrant: None,
            });
        }

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Non-animated: use current offset directly
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) =
            self.scroll_offsets.get(&view.id()).map(|o| o.current)
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse with base coordinates for layout traversal
        for child in &view.children {
            self.generate_text_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                text_items,
                apply_transform,
            );
        }
    }

    /// Convenience method to generate both quads and positioned text.
    pub fn generate_render_data(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        (self.generate_quads(), self.generate_positioned_text())
    }

    /// Generates quads and text ignoring any render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    pub fn generate_render_data_untransformed(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        (
            self.generate_quads_untransformed(),
            self.generate_positioned_text_untransformed(),
        )
    }

    /// Convenience method to generate animated quads and positioned text.
    ///
    /// Like [`generate_render_data`](Self::generate_render_data), but applies
    /// interactive style transitions (hover, focus, pressed, etc.) to the quads.
    /// Use this when your UI has interactive elements with style overrides.
    pub fn generate_animated_render_data(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        (
            self.generate_animated_quads(),
            self.generate_positioned_text(),
        )
    }

    /// Generates animated quads and text ignoring any render transform.
    ///
    /// Used for render-to-texture with animated styles.
    pub fn generate_animated_render_data_untransformed(&self) -> (Vec<Quad>, Vec<PositionedText>) {
        (
            self.generate_animated_quads_untransformed(),
            self.generate_positioned_text_untransformed(),
        )
    }

    /// Merges render data from multiple trees into a single batch.
    ///
    /// Quads and text are combined and sorted by z-index. Later trees in the slice
    /// have higher implicit z-order for equal z-indices (stable sort preserves order).
    ///
    /// Use this when you need explicit control over z-ordering or want to pre-merge
    /// trees before rendering. For simple layer stacking, prefer
    /// [`Frame::add_view_tree`](crate::Renderer::frame) instead.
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
    /// let (quads, text) = ViewTree::merge_animated_render_data(&[&main_tree, &modal_tree]);
    /// compositor.queue_positioned_text(&text);
    /// renderer.frame(clear, time)?
    ///     .quads(&quads)
    ///     .present()?;
    /// ```
    pub fn merge_animated_render_data(trees: &[&ViewTree]) -> (Vec<Quad>, Vec<PositionedText>) {
        let mut all_quads = Vec::new();
        let mut all_text = Vec::new();

        for tree in trees {
            let (quads, text) = tree.generate_animated_render_data();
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
    ) -> Vec<crate::backend::buffers::QuadInstance> {
        self.generate_animated_quads()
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
        // Inverse-transform the test point if we have a render transform
        let (test_x, test_y) = if let Some(transform) = &self.render_transform {
            let bounds = self
                .cached_root_bounds
                .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0));
            transform.inverse_transform(x, y, &bounds)?
        } else {
            (x, y)
        };

        self.node_at_recursive(&self.root, 0.0, 0.0, test_x, test_y)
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
    /// This is useful for hit testing composite widgets like buttons with text labels.
    /// When a click lands on the text, this finds the parent button that has
    /// `hover_style()`, `pressed_style()`, etc.
    ///
    /// Returns the view itself if it is interactive, otherwise walks up the
    /// tree to find the nearest interactive ancestor.
    ///
    /// A view is interactive if it has interactive styles OR user_data
    /// (e.g., tooltip/dropdown registrations).
    pub fn find_interactive_ancestor(&self, view_id: ViewId) -> Option<ViewId> {
        self.find_interactive_ancestor_recursive(&self.root, view_id)
    }

    fn find_interactive_ancestor_recursive(&self, view: &View, target: ViewId) -> Option<ViewId> {
        // Check if this view is the target or contains it
        if view.id() == target {
            // Found the target - return it if interactive, otherwise None
            return if view.is_interactive() {
                Some(target)
            } else {
                None
            };
        }

        // Check children
        for child in &view.children {
            if let Some(found) = self.find_interactive_ancestor_recursive(child, target) {
                return Some(found);
            }
            // If target was found in this subtree but wasn't interactive,
            // check if current view is interactive
            if self.view_contains_recursive(child, target) {
                return if view.is_interactive() {
                    Some(view.id())
                } else {
                    None
                };
            }
        }

        None
    }

    fn view_contains_recursive(&self, view: &View, target: ViewId) -> bool {
        if view.id() == target {
            return true;
        }
        view.children
            .iter()
            .any(|c| self.view_contains_recursive(c, target))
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
        self.find_scrollable_ancestor_recursive(&self.root, view_id)
    }

    fn find_scrollable_ancestor_recursive(&self, view: &View, target: ViewId) -> Option<ViewId> {
        // Check if this view is the target
        if view.id() == target {
            // Found the target - return it if scrollable, otherwise None
            return if view.has_scroll_handler() {
                Some(target)
            } else {
                None
            };
        }

        // Check children
        for child in &view.children {
            if let Some(found) = self.find_scrollable_ancestor_recursive(child, target) {
                return Some(found);
            }
            // If target was found in this subtree but wasn't scrollable,
            // check if current view is scrollable
            if self.view_contains_recursive(child, target) {
                return if view.has_scroll_handler() {
                    Some(view.id())
                } else {
                    None
                };
            }
        }

        None
    }

    /// Hit tests and returns the nearest scrollable view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest scrollable ancestor, making it suitable for
    /// scroll event dispatch when scrolling over child elements.
    pub fn scrollable_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        let hit = self.node_at(x, y)?;
        self.find_scrollable_ancestor(hit)
    }

    /// Hit tests and returns the nearest interactive view at the given position.
    ///
    /// Unlike [`node_at`](Self::node_at) which returns the deepest view,
    /// this returns the nearest interactive ancestor, making it suitable for
    /// determining which button/control was clicked even when clicking on
    /// child elements like text labels.
    pub fn interactive_view_at(&self, x: f32, y: f32) -> Option<ViewId> {
        let hit = self.node_at(x, y)?;
        self.find_interactive_ancestor(hit)
    }

    fn node_at_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        target_x: f32,
        target_y: f32,
    ) -> Option<ViewId> {
        let &node = self.view_to_node.get(&view.id())?;
        let layout = self.layout.get_layout(node).ok()?;

        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let bounds = Rect::new(x, y, layout.size.width, layout.size.height);

        if !bounds.contains(target_x, target_y) {
            return None;
        }

        // Apply scroll offset to children's coordinate space (matches rendering)
        let (child_x, child_y) = if let Some(offset) = self.scroll_offsets.get(&view.id()) {
            (x + offset.current.0, y + offset.current.1)
        } else {
            (x, y)
        };

        // Check children first (depth-first, deepest match wins)
        for child in &view.children {
            if let Some(child_id) =
                self.node_at_recursive(child, child_x, child_y, target_x, target_y)
            {
                return Some(child_id);
            }
        }

        // Check if this view participates in hit testing
        // If pointer_events is false, this view doesn't count as a hit
        // (but children were already checked above)
        if !view.style.pointer_events {
            return None;
        }

        Some(view.id())
    }

    /// Gets the bounds of a view by its ID.
    pub fn get_bounds(&self, view_id: ViewId) -> Option<Rect> {
        self.get_bounds_recursive(&self.root, 0.0, 0.0, view_id)
    }

    fn get_bounds_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        target_id: ViewId,
    ) -> Option<Rect> {
        let &node = self.view_to_node.get(&view.id())?;
        let layout = self.layout.get_layout(node).ok()?;

        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;

        if view.id() == target_id {
            return Some(Rect::new(x, y, layout.size.width, layout.size.height));
        }

        // Apply scroll offset to children's coordinate space (matches rendering)
        let (child_x, child_y) = if let Some(offset) = self.scroll_offsets.get(&view.id()) {
            (x + offset.current.0, y + offset.current.1)
        } else {
            (x, y)
        };

        for child in &view.children {
            if let Some(rect) = self.get_bounds_recursive(child, child_x, child_y, target_id) {
                return Some(rect);
            }
        }

        None
    }

    /// Gets the padding values for a view by its ID.
    pub fn get_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style_for_view(view_id).map(|style| style.padding)
    }

    /// Gets the margin values for a view by its ID.
    pub fn get_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style_for_view(view_id).map(|style| style.margin)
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

    fn get_style_for_view(&self, target_id: ViewId) -> Option<&crate::api::Style> {
        self.find_view_recursive(&self.root, target_id)
            .map(|v| &v.style)
    }

    #[allow(clippy::only_used_in_recursion)]
    fn find_view_recursive<'a>(&'a self, view: &'a View, target_id: ViewId) -> Option<&'a View> {
        if view.id() == target_id {
            return Some(view);
        }

        for child in &view.children {
            if let Some(found) = self.find_view_recursive(child, target_id) {
                return Some(found);
            }
        }

        None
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
    // Label Inference for Inspector
    // ==========================================================================

    /// Gets the display label for a view.
    #[cfg(feature = "a11y")]
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        let view = self.find_view_recursive(&self.root, view_id)?;

        if let Some(label) = &view.a11y.label {
            return Some(label.clone());
        }

        let role_name = match view.a11y.role {
            crate::a11y::Role::GenericContainer => None,
            crate::a11y::Role::Button => Some("Button"),
            crate::a11y::Role::Label => Some("Label"),
            crate::a11y::Role::TextField => Some("TextField"),
            crate::a11y::Role::Checkbox => Some("Checkbox"),
            crate::a11y::Role::RadioButton => Some("RadioButton"),
            crate::a11y::Role::List => Some("List"),
            crate::a11y::Role::ListItem => Some("ListItem"),
            crate::a11y::Role::Image => Some("Image"),
            crate::a11y::Role::Link => Some("Link"),
            crate::a11y::Role::Heading { level } => {
                return Some(format!("Heading (h{})", level));
            }
            crate::a11y::Role::StaticText => Some("StaticText"),
            crate::a11y::Role::Group => Some("Group"),
            crate::a11y::Role::Main => Some("Main"),
            crate::a11y::Role::Navigation => Some("Navigation"),
            crate::a11y::Role::Search => Some("Search"),
            crate::a11y::Role::Slider => Some("Slider"),
            crate::a11y::Role::ProgressBar => Some("ProgressBar"),
            crate::a11y::Role::Tab => Some("Tab"),
            crate::a11y::Role::TabPanel => Some("TabPanel"),
            crate::a11y::Role::Menu => Some("Menu"),
            crate::a11y::Role::MenuItem => Some("MenuItem"),
            crate::a11y::Role::Dialog => Some("Dialog"),
            crate::a11y::Role::Alert => Some("Alert"),
            crate::a11y::Role::Toolbar => Some("Toolbar"),
            crate::a11y::Role::Tree => Some("Tree"),
            crate::a11y::Role::TreeItem => Some("TreeItem"),
        };

        if let Some(role) = role_name {
            return Some(role.to_string());
        }

        if let Some(path) = self.get_view_path(view_id)
            && !path.is_empty()
        {
            return Some(path);
        }

        Some(self.get_style_summary(view_id))
    }

    /// Gets the display label for a view (without accessibility).
    #[cfg(not(feature = "a11y"))]
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        if let Some(path) = self.get_view_path(view_id) {
            if !path.is_empty() {
                return Some(path);
            }
        }

        Some(self.get_style_summary(view_id))
    }

    /// Gets the hierarchical path to a view.
    pub fn get_view_path(&self, view_id: ViewId) -> Option<String> {
        self.get_view_path_recursive(&self.root, view_id, &mut Vec::new())
    }

    #[cfg(feature = "a11y")]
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
            .a11y
            .label
            .clone()
            .unwrap_or_else(|| format!("View({})", view.id().0));
        path_parts.push(label);

        for (index, child) in view.children.iter().enumerate() {
            let child_label = child
                .a11y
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

    #[cfg(not(feature = "a11y"))]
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

        let label = format!("View({})", view.id().0);
        path_parts.push(label);

        for (index, child) in view.children.iter().enumerate() {
            let child_label = format!("child[{}]", index);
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
        let Some(view) = self.find_view_recursive(&self.root, view_id) else {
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
    #[cfg(feature = "a11y")]
    pub fn get_a11y(&self, view_id: ViewId) -> Option<&crate::a11y::AccessibilityAttrs> {
        self.find_view_recursive(&self.root, view_id)
            .map(|v| &v.a11y)
    }

    // ==========================================================================
    // Event Handling
    // ==========================================================================

    /// Handle a pointer event, dispatching to appropriate views.
    ///
    /// Events are routed through overlay layers first (front to back), then to
    /// the main tree if not consumed. For blocking overlays, clicking outside
    /// the overlay content triggers backdrop click handling.
    ///
    /// Events are dispatched to the nearest interactive ancestor of the hit view.
    /// For example, clicking on a text label inside a button will dispatch to the
    /// button (which has hover/pressed styles), not the text label.
    ///
    /// Returns true if the event was consumed.
    pub fn handle_pointer_event(&mut self, event: PointerEvent, kind: PointerEventKind) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            // Extract info without holding borrow across mutable call
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            // Account for overlay's render transform when hit testing
            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
                // Transform bounds to screen coordinates
                let (screen_x, screen_y) =
                    transform.apply_scale(local_bounds.x, local_bounds.y, &local_bounds);
                let screen_bounds = Rect::new(
                    screen_x,
                    screen_y,
                    local_bounds.width * transform.scale,
                    local_bounds.height * transform.scale,
                );
                screen_bounds.contains(event.x, event.y)
            } else {
                local_bounds.contains(event.x, event.y)
            };

            if hit {
                // Event hits overlay content - route to overlay's tree
                // The overlay "owns" this event even if no handler consumes it
                self.overlays[i]
                    .tree
                    .handle_pointer_event(event.clone(), kind);
                return true;
            }

            // Blocking overlay: pointer is outside overlay content
            if blocks_pointer {
                // Clear hover state in main tree since pointer is over backdrop
                if self.hovered_view.is_some() {
                    self.clear_hover(&event);
                }

                if kind == PointerEventKind::Up {
                    // Check if we should dismiss on backdrop click
                    let key = self.overlays[i].key.clone();
                    if let Some(resolver) = self.overlay_resolver.take() {
                        let should_dismiss = resolver.handle_backdrop_click(self, &key);
                        self.overlay_resolver = Some(resolver);

                        if should_dismiss {
                            self.remove_overlay(&key);
                        }
                    }
                }
                // Block event from reaching main tree (or lower overlays)
                return true;
            }
        }

        // Route to main tree
        self.handle_pointer_event_internal(event, kind)
    }

    /// Clears hover state in the main tree (used when overlay blocks pointer).
    fn clear_hover(&mut self, event: &PointerEvent) {
        if let Some(old_id) = self.hovered_view.take() {
            let _ = self.call_handler(old_id, |h| h.on_mouse_leave.as_ref(), event);
        }
    }

    /// Internal pointer event handling for the main tree.
    fn handle_pointer_event_internal(
        &mut self,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        let view_id = if let Some(captured) = self.captured_view {
            captured
        } else {
            // Use interactive_view_at to find the nearest interactive ancestor.
            // This ensures clicks on child elements (like text labels inside buttons)
            // trigger the parent button's event handlers.
            match self.interactive_view_at(event.x, event.y) {
                Some(id) => id,
                // Fall back to deepest view if no interactive ancestor exists
                None => match self.node_at(event.x, event.y) {
                    Some(id) => id,
                    None => return false,
                },
            }
        };

        match kind {
            PointerEventKind::Down => self.handle_pointer_down(view_id, event),
            PointerEventKind::Up => self.handle_pointer_up(view_id, event),
            PointerEventKind::Move => self.handle_pointer_move(view_id, event),
        }
    }

    fn handle_pointer_down(&mut self, view_id: ViewId, event: PointerEvent) -> bool {
        self.pointer_down_view = Some(view_id);
        self.pointer_down_time = Instant::now();

        // Track pressed state for interactive styles
        self.pressed_views.insert(view_id);

        self.set_focus(Some(view_id));
        self.focus_visible = false;

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_down.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn handle_pointer_up(&mut self, view_id: ViewId, mut event: PointerEvent) -> bool {
        let was_captured = self.captured_view.is_some();

        // Clear pressed state for the view that was pressed
        if let Some(down_view) = self.pointer_down_view {
            self.pressed_views.remove(&down_view);
        }

        if self.pointer_down_view == Some(view_id) {
            event.click_count = self.compute_click_count(event.x, event.y);

            let is_context_menu = event.button == 1
                || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

            if is_context_menu
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_context_menu.as_ref(), &event)
                && matches!(
                    result,
                    EventResult::Consume | EventResult::ConsumeAndCapture
                )
            {
                self.pointer_down_view = None;
                return true;
            }

            if event.click_count >= 2
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_double_click.as_ref(), &event)
                && matches!(
                    result,
                    EventResult::Consume | EventResult::ConsumeAndCapture
                )
            {
                self.pointer_down_view = None;
                return true;
            }

            if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event)
                && matches!(
                    result,
                    EventResult::Consume | EventResult::ConsumeAndCapture
                )
            {
                self.pointer_down_view = None;
                return true;
            }
        }

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_up.as_ref(), &event) {
            if matches!(result, EventResult::Release) || was_captured {
                self.captured_view = None;
            }
            self.pointer_down_view = None;
            return self.handle_result(result, view_id);
        }

        self.pointer_down_view = None;
        false
    }

    fn handle_pointer_move(&mut self, view_id: ViewId, event: PointerEvent) -> bool {
        self.update_hover(event.x, event.y, &event);

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_move.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    /// Dispatch a click event directly to a specific view.
    ///
    /// This is useful for keyboard activation (Enter/Space on focused buttons).
    /// Returns true if the click handler consumed the event.
    pub fn dispatch_click(&mut self, view_id: ViewId) -> bool {
        // Get view position for the event coordinates
        let (x, y) = self
            .get_bounds(view_id)
            .map(|r| (r.x, r.y))
            .unwrap_or((0.0, 0.0));

        let event = PointerEvent {
            x,
            y,
            local_x: 0.0, // Keyboard activation, no specific local position
            local_y: 0.0,
            button: 0,
            click_count: 1,
            pointer_type: PointerType::Keyboard,
            modifiers: self.modifiers,
        };

        if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event) {
            return matches!(
                result,
                EventResult::Consume | EventResult::ConsumeAndCapture
            );
        }
        false
    }

    fn update_hover(&mut self, x: f32, y: f32, event: &PointerEvent) {
        // Use interactive_view_at so hover states apply to buttons, not their children
        let new_hovered = self
            .interactive_view_at(x, y)
            .or_else(|| self.node_at(x, y));

        if new_hovered != self.hovered_view {
            if let Some(old_id) = self.hovered_view {
                let _ = self.call_handler(old_id, |h| h.on_mouse_leave.as_ref(), event);
            }

            if let Some(new_id) = new_hovered {
                let _ = self.call_handler(new_id, |h| h.on_mouse_enter.as_ref(), event);
            }

            self.hovered_view = new_hovered;
        }
    }

    fn compute_click_count(&mut self, x: f32, y: f32) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);
        let distance =
            ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        if elapsed < self.double_click_interval && distance < self.double_click_distance {
            self.click_count = (self.click_count + 1).min(3);
        } else {
            self.click_count = 1;
        }

        self.last_click_time = now;
        self.last_click_pos = (x, y);
        self.click_count
    }

    /// Handle a scroll event.
    ///
    /// Events are routed through overlay layers first (front to back), then to
    /// the main tree if not consumed. For blocking overlays, scroll events
    /// outside the overlay content are blocked.
    ///
    /// Returns true if the event was consumed.
    pub fn handle_scroll_event(&mut self, event: ScrollEvent) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            // Account for overlay's render transform when hit testing
            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
                // Transform bounds to screen coordinates
                let (screen_x, screen_y) =
                    transform.apply_scale(local_bounds.x, local_bounds.y, &local_bounds);
                let screen_bounds = Rect::new(
                    screen_x,
                    screen_y,
                    local_bounds.width * transform.scale,
                    local_bounds.height * transform.scale,
                );
                screen_bounds.contains(event.x, event.y)
            } else {
                local_bounds.contains(event.x, event.y)
            };

            if hit {
                // Event hits overlay content - route to overlay's tree
                // The overlay "owns" this event even if no handler consumes it
                self.overlays[i].tree.handle_scroll_event(event.clone());
                return true;
            }

            // Blocking overlay: pointer is outside overlay content, block scroll
            if blocks_pointer {
                return true;
            }
        }

        // Route to main tree
        self.handle_scroll_event_internal(event)
    }

    /// Internal scroll event handling for the main tree.
    ///
    /// Uses `scrollable_view_at` to bubble scroll events up to the nearest
    /// ancestor with a scroll handler. This allows scrolling over child
    /// elements (like list items) to scroll the parent container.
    fn handle_scroll_event_internal(&mut self, event: ScrollEvent) -> bool {
        let Some(view_id) = self.scrollable_view_at(event.x, event.y) else {
            return false;
        };

        if let Some(result) = self.call_scroll_handler(view_id, &event) {
            return matches!(
                result,
                EventResult::Consume | EventResult::ConsumeAndCapture
            );
        }
        false
    }

    /// Handle a keyboard event. Dispatches to focused view.
    ///
    /// If an overlay has `traps_focus` set, keyboard events are routed to that
    /// overlay's tree instead of the main tree. This ensures modals and dropdowns
    /// properly trap Tab navigation for accessibility.
    ///
    /// Handles Tab/Shift+Tab for focus navigation and arrow keys for
    /// spatial navigation within focus groups.
    ///
    /// Returns true if the event was consumed.
    pub fn handle_key_event(&mut self, event: KeyEvent) -> bool {
        // Route to overlay with focus trap (front to back)
        for i in (0..self.overlays.len()).rev() {
            if self.overlays[i].traps_focus {
                return self.overlays[i].tree.handle_key_event(event);
            }
        }

        // Route to main tree
        self.handle_key_event_internal(event)
    }

    /// Internal key event handling for the main tree.
    fn handle_key_event_internal(&mut self, event: KeyEvent) -> bool {
        // Tab navigation (works even without focused view)
        if let KeyEvent::Down {
            key: Key::Tab,
            modifiers,
            ..
        } = &event
        {
            self.focus_visible = true;
            if self.focus_next(modifiers.shift).is_some() {
                return true;
            }
        }

        let Some(focused_id) = self.focused_view else {
            return false;
        };

        // Arrow key navigation within focus groups
        if let KeyEvent::Down { key, .. } = &event {
            let direction = match key {
                Key::Left => Some(FocusDirection::Left),
                Key::Right => Some(FocusDirection::Right),
                Key::Up => Some(FocusDirection::Up),
                Key::Down => Some(FocusDirection::Down),
                _ => None,
            };

            if let Some(dir) = direction {
                if self.navigate_in_group(dir) {
                    return true;
                }
            }
        }

        // Space/Enter on focused element triggers click (accessibility)
        if let KeyEvent::Down {
            key: Key::Space | Key::Enter,
            modifiers,
        } = &event
            && let Some(bounds) = self.get_bounds(focused_id)
        {
            let pointer_event = PointerEvent {
                x: bounds.x + bounds.width / 2.0,
                y: bounds.y + bounds.height / 2.0,
                local_x: bounds.width / 2.0, // Center of view for keyboard activation
                local_y: bounds.height / 2.0,
                button: 0,
                click_count: 1,
                pointer_type: PointerType::Mouse,
                modifiers: *modifiers,
            };
            if let Some(result) =
                self.call_handler(focused_id, |h| h.on_click.as_ref(), &pointer_event)
                && matches!(
                    result,
                    EventResult::Consume | EventResult::ConsumeAndCapture
                )
            {
                return true;
            }
        }

        match &event {
            KeyEvent::Down { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_down.as_ref(), &event)
                {
                    return matches!(
                        result,
                        EventResult::Consume | EventResult::ConsumeAndCapture
                    );
                }
            }
            KeyEvent::Up { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_up.as_ref(), &event)
                {
                    return matches!(
                        result,
                        EventResult::Consume | EventResult::ConsumeAndCapture
                    );
                }
            }
            KeyEvent::Char { .. } => {}
        }
        false
    }

    fn handle_result(&mut self, result: EventResult, view_id: ViewId) -> bool {
        match result {
            EventResult::Propagate => false,
            EventResult::Consume => true,
            EventResult::ConsumeAndCapture => {
                self.captured_view = Some(view_id);
                true
            }
            EventResult::Release => {
                self.captured_view = None;
                true
            }
        }
    }

    fn call_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
        event: &PointerEvent,
    ) -> Option<EventResult>
    where
        F: Fn(
            &'a crate::api::EventHandlers,
        ) -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;

        // Compute local coordinates relative to the view's bounds
        let mut local_event = *event;
        if let Some(bounds) = self.get_bounds(view_id) {
            local_event.local_x = event.x - bounds.x;
            local_event.local_y = event.y - bounds.y;
        }

        Some(handler(&local_event))
    }

    fn call_scroll_handler(&self, view_id: ViewId, event: &ScrollEvent) -> Option<EventResult> {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = handlers.on_scroll.as_ref()?;
        Some(handler(event))
    }

    fn call_key_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
        event: &KeyEvent,
    ) -> Option<EventResult>
    where
        F: Fn(&'a crate::api::EventHandlers) -> Option<&'a Box<dyn Fn(&KeyEvent) -> EventResult>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler(event))
    }

    // ==========================================================================
    // Focus Management
    // ==========================================================================

    /// Sets keyboard focus to the specified view.
    pub fn set_focus(&mut self, view_id: Option<ViewId>) {
        if self.focused_view == view_id {
            return;
        }

        if let Some(old_id) = self.focused_view {
            let _ = self.call_focus_handler(old_id, |h| h.on_blur.as_ref());
        }

        self.focused_view = view_id;

        if let Some(new_id) = view_id {
            let _ = self.call_focus_handler(new_id, |h| h.on_focus.as_ref());
        }
    }

    fn call_focus_handler<'a, F>(&'a self, view_id: ViewId, get_handler: F) -> Option<EventResult>
    where
        F: Fn(&'a crate::api::EventHandlers) -> Option<&'a Box<dyn Fn() -> EventResult>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler())
    }

    /// Returns the currently focused view, if any.
    pub fn focused(&self) -> Option<ViewId> {
        self.focused_view
    }

    /// Returns whether focus ring should be visible (focus came from keyboard).
    pub fn is_focus_visible(&self) -> bool {
        self.focus_visible
    }

    /// Sets whether focus ring should be visible.
    pub fn set_focus_visible(&mut self, visible: bool) {
        self.focus_visible = visible;
    }

    // ==========================================================================
    // Tab Navigation
    // ==========================================================================

    /// Moves focus to the next/previous focusable view.
    ///
    /// Implements Tab (forward) and Shift+Tab (reverse) navigation.
    /// Views are ordered by (tab_index, tree_order). Views with
    /// `tab_index(-1)` are skipped.
    ///
    /// # Returns
    ///
    /// The newly focused view ID, or None if no focusable views exist.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Handle Tab key press
    /// if let KeyEvent::Down { key: Key::Tab, modifiers, .. } = &event {
    ///     view_tree.focus_next(modifiers.shift);
    /// }
    /// ```
    pub fn focus_next(&mut self, reverse: bool) -> Option<ViewId> {
        let mut focusable = self.collect_focusable_views();

        // Filter out tab_index(-1) views
        focusable.retain(|(_, tab_index, _, _, _)| *tab_index != Some(-1));

        if focusable.is_empty() {
            return None;
        }

        // Sort by (tab_index, tree_order)
        focusable.sort_by(|a, b| {
            let a_idx = a.1.unwrap_or(i32::MAX);
            let b_idx = b.1.unwrap_or(i32::MAX);
            a_idx.cmp(&b_idx).then(a.2.cmp(&b.2))
        });

        // Find current position
        let current_pos = self
            .focused_view
            .and_then(|id| focusable.iter().position(|(vid, _, _, _, _)| *vid == id));

        let next_pos = match (current_pos, reverse) {
            (None, false) => 0,
            (None, true) => focusable.len() - 1,
            (Some(pos), false) => (pos + 1) % focusable.len(),
            (Some(pos), true) => (pos + focusable.len() - 1) % focusable.len(),
        };

        let next_id = focusable[next_pos].0;
        self.focus_visible = true;
        self.set_focus(Some(next_id));
        Some(next_id)
    }

    /// Collects all focusable views with their metadata for tab ordering.
    ///
    /// Returns: Vec<(ViewId, tab_index, tree_order, focus_group, bounds)>
    fn collect_focusable_views(&self) -> Vec<(ViewId, Option<i32>, usize, Option<String>, Rect)> {
        let mut result = Vec::new();
        let mut tree_order = 0;
        self.collect_focusable_recursive(&self.root, 0.0, 0.0, &mut tree_order, &mut result);
        result
    }

    fn collect_focusable_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        tree_order: &mut usize,
        result: &mut Vec<(ViewId, Option<i32>, usize, Option<String>, Rect)>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            *tree_order += 1;
            for child in &view.children {
                self.collect_focusable_recursive(child, parent_x, parent_y, tree_order, result);
            }
            return;
        };
        let Ok(layout) = self.layout.get_layout(node) else {
            *tree_order += 1;
            for child in &view.children {
                self.collect_focusable_recursive(child, parent_x, parent_y, tree_order, result);
            }
            return;
        };

        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let bounds = Rect::new(x, y, layout.size.width, layout.size.height);

        if self.is_view_focusable(view) {
            result.push((
                view.id(),
                view.tab_index,
                *tree_order,
                view.focus_group.clone(),
                bounds,
            ));
        }

        *tree_order += 1;

        for child in &view.children {
            self.collect_focusable_recursive(child, x, y, tree_order, result);
        }
    }

    /// Checks if a view is focusable.
    ///
    /// A view is focusable if:
    /// 1. `focusable` is not explicitly `Some(false)`, AND
    /// 2. Has `on_click`, `on_focus`, `on_key_down`, or an interactive Role
    fn is_view_focusable(&self, view: &View) -> bool {
        // Explicit override takes precedence
        if let Some(focusable) = view.focusable {
            return focusable;
        }

        // Check for interactive handlers
        if let Some(handlers) = &view.handlers {
            if handlers.on_click.is_some()
                || handlers.on_focus.is_some()
                || handlers.on_key_down.is_some()
            {
                return true;
            }
        }

        // Check for interactive role (requires a11y feature)
        #[cfg(feature = "a11y")]
        {
            use crate::a11y::Role;
            if matches!(
                view.a11y.role,
                Role::Button
                    | Role::Checkbox
                    | Role::RadioButton
                    | Role::TextField
                    | Role::Link
                    | Role::Slider
                    | Role::Tab
                    | Role::MenuItem
            ) {
                return true;
            }
        }

        false
    }

    // ==========================================================================
    // Spatial Navigation (Focus Groups)
    // ==========================================================================

    /// Navigates focus within the current focus group using arrow keys.
    ///
    /// Arrow keys move focus based on visual position within the group.
    /// Returns true if focus moved, false if at boundary or not in a group.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Handle arrow keys for spatial navigation
    /// if let KeyEvent::Down { key, .. } = &event {
    ///     let direction = match key {
    ///         Key::ArrowLeft => Some(FocusDirection::Left),
    ///         Key::ArrowRight => Some(FocusDirection::Right),
    ///         Key::ArrowUp => Some(FocusDirection::Up),
    ///         Key::ArrowDown => Some(FocusDirection::Down),
    ///         _ => None,
    ///     };
    ///     if let Some(dir) = direction {
    ///         view_tree.navigate_in_group(dir);
    ///     }
    /// }
    /// ```
    pub fn navigate_in_group(&mut self, direction: FocusDirection) -> bool {
        let Some(focused_id) = self.focused_view else {
            return false;
        };

        // Get the focused view's focus group
        let focused_group = self
            .find_view_recursive(&self.root, focused_id)
            .and_then(|v| v.focus_group.clone());

        let Some(group) = focused_group else {
            return false;
        };

        // Collect all views in the same group (or nested within it)
        let focusable = self.collect_focusable_views();
        let group_members: Vec<_> = focusable
            .iter()
            .filter(|(_, _, _, fg, _)| {
                fg.as_ref().map_or(false, |g| {
                    g == &group || g.starts_with(&format!("{}/", group))
                })
            })
            .collect();

        if group_members.len() <= 1 {
            return false;
        }

        // Find current view's bounds
        let Some(current) = group_members
            .iter()
            .find(|(vid, _, _, _, _)| *vid == focused_id)
        else {
            return false;
        };
        let current_bounds = current.4;

        // Find nearest neighbor in the specified direction
        let next =
            self.find_nearest_in_direction(current_bounds, &group_members, focused_id, direction);

        if let Some(next_id) = next {
            self.focus_visible = true;
            self.set_focus(Some(next_id));
            true
        } else {
            false
        }
    }

    fn find_nearest_in_direction(
        &self,
        from: Rect,
        candidates: &[&(ViewId, Option<i32>, usize, Option<String>, Rect)],
        exclude: ViewId,
        direction: FocusDirection,
    ) -> Option<ViewId> {
        let from_center_x = from.x + from.width / 2.0;
        let from_center_y = from.y + from.height / 2.0;

        candidates
            .iter()
            .filter(|(vid, _, _, _, _)| *vid != exclude)
            .filter(|(_, _, _, _, bounds)| {
                let c_center_x = bounds.x + bounds.width / 2.0;
                let c_center_y = bounds.y + bounds.height / 2.0;

                match direction {
                    FocusDirection::Right => c_center_x > from_center_x,
                    FocusDirection::Left => c_center_x < from_center_x,
                    FocusDirection::Down => c_center_y > from_center_y,
                    FocusDirection::Up => c_center_y < from_center_y,
                }
            })
            .min_by(|a, b| {
                let dist_a = self.directional_distance(from, a.4, direction);
                let dist_b = self.directional_distance(from, b.4, direction);
                dist_a
                    .partial_cmp(&dist_b)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(vid, _, _, _, _)| *vid)
    }

    fn directional_distance(&self, from: Rect, to: Rect, direction: FocusDirection) -> f32 {
        let from_cx = from.x + from.width / 2.0;
        let from_cy = from.y + from.height / 2.0;
        let to_cx = to.x + to.width / 2.0;
        let to_cy = to.y + to.height / 2.0;

        let dx = to_cx - from_cx;
        let dy = to_cy - from_cy;

        // Weight perpendicular distance more heavily to prefer aligned elements
        match direction {
            FocusDirection::Left | FocusDirection::Right => dx.abs() + dy.abs() * 2.0,
            FocusDirection::Up | FocusDirection::Down => dy.abs() + dx.abs() * 2.0,
        }
    }

    /// Returns the currently hovered view, if any.
    pub fn hovered(&self) -> Option<ViewId> {
        self.hovered_view
    }

    /// Sets the currently hovered view.
    ///
    /// Call this when the mouse moves over a view. Use [`node_at`](Self::node_at)
    /// to determine which view is at a given position.
    ///
    /// # Example
    ///
    /// ```ignore
    /// let hovered = view_tree.node_at(mouse_x, mouse_y);
    /// view_tree.set_hovered(hovered);
    /// ```
    pub fn set_hovered(&mut self, view_id: Option<ViewId>) {
        self.hovered_view = view_id;
    }

    /// Returns the cursor style for the currently hovered view.
    ///
    /// If no view is hovered, returns the default cursor style.
    /// Use this in your event loop to update the window cursor.
    ///
    /// # Example
    ///
    /// ```ignore
    /// match event {
    ///     WindowEvent::CursorMoved { position, .. } => {
    ///         let cursor = view_tree.hovered_cursor();
    ///         window.set_cursor(cursor.to_winit());
    ///     }
    ///     // ...
    /// }
    /// ```
    pub fn hovered_cursor(&self) -> crate::api::CursorStyle {
        self.hovered_view
            .and_then(|id| self.find_view_recursive(&self.root, id))
            .map(|view| view.style.cursor)
            .unwrap_or_default()
    }

    /// Captures pointer events to a specific view (for drag operations).
    pub fn capture_pointer(&mut self, view_id: ViewId) {
        self.captured_view = Some(view_id);
    }

    /// Releases pointer capture.
    pub fn release_pointer(&mut self) {
        self.captured_view = None;
    }

    /// Returns the view that has captured pointer events, if any.
    pub fn captured(&self) -> Option<ViewId> {
        self.captured_view
    }

    /// Sets the double-click interval.
    pub fn set_double_click_interval(&mut self, interval: Duration) {
        self.double_click_interval = interval;
    }

    /// Sets the maximum distance for multi-click detection.
    pub fn set_double_click_distance(&mut self, distance: f32) {
        self.double_click_distance = distance;
    }

    // ==========================================================================
    // Winit Integration
    // ==========================================================================

    /// Sets the scale factor for physical-to-logical coordinate conversion.
    ///
    /// This is automatically called by [`handle_window_event`](Self::handle_window_event)
    /// when receiving `ScaleFactorChanged` events, but can be set manually if needed.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Set scale factor manually (e.g., from window creation)
    /// view_tree.set_scale_factor(2.0);
    /// ```
    #[inline]
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale;
    }

    /// Returns the current scale factor.
    #[inline]
    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    /// Returns `PlatformOutput` with the current cursor style based on hover state.
    ///
    /// This is used internally by [`handle_window_event`](Self::handle_window_event)
    /// to provide cursor feedback after pointer events.
    #[inline]
    pub fn platform_output(&self) -> PlatformOutput {
        PlatformOutput::with_cursor(Some(self.hovered_cursor()))
    }

    /// Handles winit window events, converting and dispatching to the appropriate handlers.
    ///
    /// This method eliminates the boilerplate of manually converting winit events to
    /// lumina events. It handles:
    ///
    /// - `ScaleFactorChanged` - updates internal scale factor
    /// - `ModifiersChanged` - tracks modifier key state
    /// - `CursorMoved` - dispatches pointer move events
    /// - `MouseInput` - dispatches pointer down/up events with click counting
    /// - `MouseWheel` - dispatches scroll events
    /// - `KeyboardInput` - dispatches key events
    /// - `Ime` - dispatches IME composition events
    ///
    /// Returns `Some(PlatformOutput)` if the event was handled, `None` otherwise.
    /// The `PlatformOutput` contains cursor changes and other platform feedback.
    ///
    /// # Example
    ///
    /// ```ignore
    /// fn window_event(&mut self, event: WindowEvent) {
    ///     // Renderer handles its concerns (resize, scale factor, cursor for late-latching)
    ///     if let Some(renderer) = &mut self.renderer {
    ///         renderer.handle_window_event(&event);
    ///     }
    ///
    ///     // ViewTree handles its concerns (input dispatch, interaction state)
    ///     if let Some(tree) = &mut self.view_tree {
    ///         if let Some(output) = tree.handle_window_event(&event) {
    ///             if let Some(cursor) = output.cursor {
    ///                 window.set_cursor(cursor.to_winit());
    ///             }
    ///         }
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(
        &mut self,
        event: &winit::event::WindowEvent,
    ) -> Option<PlatformOutput> {
        use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
        use winit::keyboard::PhysicalKey;

        match event {
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.set_scale_factor(*scale_factor as f32);
                Some(PlatformOutput::default())
            }

            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.modifiers = Modifiers {
                    shift: state.shift_key(),
                    ctrl: state.control_key(),
                    alt: state.alt_key(),
                    meta: state.super_key(),
                };
                Some(PlatformOutput::default())
            }

            WindowEvent::CursorMoved { position, .. } => {
                // Convert physical to logical coordinates
                let x = position.x as f32 / self.scale_factor;
                let y = position.y as f32 / self.scale_factor;
                self.cursor_position = (x, y);

                let event = PointerEvent {
                    x,
                    y,
                    local_x: 0.0, // Computed by call_handler when dispatched
                    local_y: 0.0,
                    button: 0,
                    click_count: 0,
                    pointer_type: PointerType::Mouse,
                    modifiers: self.modifiers,
                };
                self.handle_pointer_event(event, PointerEventKind::Move);
                Some(self.platform_output())
            }

            WindowEvent::MouseInput { state, button, .. } => {
                let button_num = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                    MouseButton::Other(n) => *n as u8,
                };

                let kind = match state {
                    ElementState::Pressed => PointerEventKind::Down,
                    ElementState::Released => PointerEventKind::Up,
                };

                // Calculate click count for multi-click detection
                let click_count = if *state == ElementState::Pressed {
                    self.update_click_count(button_num)
                } else {
                    self.click_count
                };

                let event = PointerEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    local_x: 0.0, // Computed by call_handler when dispatched
                    local_y: 0.0,
                    button: button_num,
                    click_count,
                    pointer_type: PointerType::Mouse,
                    modifiers: self.modifiers,
                };
                self.handle_pointer_event(event, kind);
                Some(self.platform_output())
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let (delta_x, delta_y, precise) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (*x * 40.0, *y * 40.0, false),
                    MouseScrollDelta::PixelDelta(pos) => (pos.x as f32, pos.y as f32, true),
                };

                let event = ScrollEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    delta_x,
                    delta_y,
                    precise,
                    modifiers: self.modifiers,
                };
                self.handle_scroll_event(event);
                Some(PlatformOutput::default())
            }

            WindowEvent::KeyboardInput { event, .. } => {
                let PhysicalKey::Code(code) = event.physical_key else {
                    return None;
                };

                let Some(key) = Key::from_winit(code) else {
                    return None;
                };

                let key_event = match event.state {
                    ElementState::Pressed => KeyEvent::down(key, self.modifiers),
                    ElementState::Released => KeyEvent::up(key, self.modifiers),
                };
                self.handle_key_event(key_event);
                Some(PlatformOutput::default())
            }

            // IME is handled differently on WASM (via WebIme bridge)
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::Ime(ime) => {
                use crate::api::ime::ImeEvent;
                let ime_event = ImeEvent::from_winit(ime);
                self.handle_ime_event(ime_event);
                Some(PlatformOutput::default())
            }

            _ => None,
        }
    }

    /// Updates click count based on timing, position, and button.
    ///
    /// Returns the new click count (1 for single click, 2 for double, 3 for triple).
    fn update_click_count(&mut self, button: u8) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);

        let dx = self.cursor_position.0 - self.last_click_pos.0;
        let dy = self.cursor_position.1 - self.last_click_pos.1;
        let distance = (dx * dx + dy * dy).sqrt();

        // Check if this is a continuation of a click sequence
        let is_continuation = button == self.last_click_button
            && elapsed < self.double_click_interval
            && distance < self.double_click_distance;

        self.last_click_time = now;
        self.last_click_pos = self.cursor_position;
        self.last_click_button = button;

        if is_continuation {
            // Cycle through 1, 2, 3, then back to 1
            self.click_count = if self.click_count >= 3 {
                1
            } else {
                self.click_count + 1
            };
        } else {
            self.click_count = 1;
        }

        self.click_count
    }

    /// Handles IME (Input Method Editor) events for the focused view.
    ///
    /// Dispatches IME events to the focused view's `on_ime` handler if present.
    /// This is called internally by [`handle_window_event`](Self::handle_window_event).
    pub fn handle_ime_event(&mut self, event: crate::api::ime::ImeEvent) {
        let Some(focused_id) = self.focused_view else {
            return;
        };

        let Some(view) = self.find_view_recursive(&self.root, focused_id) else {
            return;
        };

        if let Some(ref handlers) = view.handlers {
            if let Some(ref on_ime) = handlers.on_ime {
                let _ = on_ime(&event);
            }
        }
    }

    // ==========================================================================
    // Selection & Disabled State Management
    // ==========================================================================

    /// Sets the selected state for a view.
    ///
    /// Selected state is typically used for list items, toggle buttons, or
    /// other elements that can be in a "chosen" state.
    pub fn set_selected(&mut self, view_id: ViewId, selected: bool) {
        if selected {
            self.selected_views.insert(view_id);
        } else {
            self.selected_views.remove(&view_id);
        }
    }

    /// Clears all selections.
    pub fn clear_selection(&mut self) {
        self.selected_views.clear();
    }

    /// Returns whether a view is selected.
    pub fn is_selected(&self, view_id: ViewId) -> bool {
        self.selected_views.contains(&view_id)
    }

    /// Returns an iterator over all selected view IDs.
    pub fn selected_views(&self) -> impl Iterator<Item = &ViewId> {
        self.selected_views.iter()
    }

    /// Sets the disabled state for a view.
    ///
    /// Disabled views do not respond to hover/focus/pressed states visually,
    /// though the disabled style override is applied.
    pub fn set_disabled(&mut self, view_id: ViewId, disabled: bool) {
        if disabled {
            self.disabled_views.insert(view_id);
        } else {
            self.disabled_views.remove(&view_id);
        }
    }

    /// Returns whether a view is disabled.
    pub fn is_disabled(&self, view_id: ViewId) -> bool {
        self.disabled_views.contains(&view_id)
    }

    /// Returns whether a view is currently pressed.
    pub fn is_pressed(&self, view_id: ViewId) -> bool {
        self.pressed_views.contains(&view_id)
    }

    /// Sets the pressed state for a view.
    ///
    /// Pressed state is typically set on mouse down and cleared on mouse up.
    /// This triggers the pressed style override with smooth transitions.
    ///
    /// # Example
    ///
    /// ```ignore
    /// match event {
    ///     MouseInput { state: Pressed, .. } => {
    ///         if let Some(id) = view_tree.node_at(x, y) {
    ///             view_tree.set_pressed(id, true);
    ///         }
    ///     }
    ///     MouseInput { state: Released, .. } => {
    ///         // Clear all pressed states
    ///         view_tree.clear_pressed();
    ///     }
    ///     // ...
    /// }
    /// ```
    pub fn set_pressed(&mut self, view_id: ViewId, pressed: bool) {
        if pressed {
            self.pressed_views.insert(view_id);
        } else {
            self.pressed_views.remove(&view_id);
        }
    }

    /// Clears all pressed states.
    pub fn clear_pressed(&mut self) {
        self.pressed_views.clear();
    }

    // ==========================================================================
    // Animation State Management
    // ==========================================================================

    /// Updates all style animations.
    ///
    /// Call this from your simulation loop (e.g., at 240Hz or your tick rate).
    /// This updates animation states and spring physics for smooth transitions.
    ///
    /// # Returns
    ///
    /// `true` if any animations are still in progress, `false` if all are at rest.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // In your simulation loop
    /// while engine.consume_tick() {
    ///     let dt = engine.tick_rate().as_secs_f32();
    ///     view_tree.update_animations(dt);
    /// }
    /// ```
    pub fn update_animations(&mut self, dt: f32) -> bool {
        let mut any_animating = false;

        // First, ensure animation states exist for all interactive views
        self.init_animation_states_if_needed();

        // Collect state info to avoid borrow conflicts
        let state_info: Vec<_> = self.animation_states.keys().copied().collect();

        for view_id in state_info {
            let is_hovered = self.hovered_view == Some(view_id);
            // Focus style only applies when focus_visible is true (keyboard navigation)
            let is_focused = self.focused_view == Some(view_id) && self.focus_visible;
            let is_pressed = self.pressed_views.contains(&view_id);
            let is_selected = self.selected_views.contains(&view_id);
            let is_disabled = self.disabled_views.contains(&view_id);

            if let Some(anim_state) = self.animation_states.get_mut(&view_id) {
                // Disabled suppresses hover/focus/pressed visuals (but not selected)
                anim_state.set_targets(
                    is_hovered && !is_disabled,
                    is_focused && !is_disabled,
                    is_selected,
                    is_pressed && !is_disabled,
                    is_disabled,
                );

                if anim_state.update(dt) {
                    any_animating = true;
                }
            }
        }

        // Tick overlay entry/exit animations
        for overlay in &mut self.overlays {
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

            // Tick overlay tree animations (hover/pressed states within the overlay)
            any_animating |= overlay.tree.update_animations(dt);
        }

        // Remove overlays that finished closing
        self.overlays
            .retain(|o| !(o.is_closing && o.animation_progress < 0.01));

        any_animating
    }

    /// Ensures animation states exist for all views with interactive styles.
    fn init_animation_states_if_needed(&mut self) {
        // Collect interactive view data first to avoid borrow conflicts
        let mut pending: Vec<(ViewId, [crate::api::Transition; 5])> = Vec::new();
        Self::collect_interactive_views(&self.root, &mut pending);

        // Now create animation states for any views not already tracked
        for (view_id, transitions) in pending {
            self.animation_states.entry(view_id).or_insert_with(|| {
                ViewAnimationState::new(
                    transitions[0], // hover
                    transitions[1], // focused
                    transitions[2], // selected
                    transitions[3], // pressed
                    transitions[4], // disabled
                )
            });
        }
    }

    /// Collects interactive view data without mutating self.
    fn collect_interactive_views(
        view: &View,
        pending: &mut Vec<(ViewId, [crate::api::Transition; 5])>,
    ) {
        if let Some(interactive) = &view.interactive {
            pending.push((
                view.id(),
                [
                    interactive.transition_for_state(InteractionState::Hover),
                    interactive.transition_for_state(InteractionState::Focused),
                    interactive.transition_for_state(InteractionState::Selected),
                    interactive.transition_for_state(InteractionState::Pressed),
                    interactive.transition_for_state(InteractionState::Disabled),
                ],
            ));
        }

        for child in &view.children {
            Self::collect_interactive_views(child, pending);
        }
    }

    /// Returns whether any animations are currently in progress.
    pub fn has_active_animations(&self) -> bool {
        self.animation_states.values().any(|s| s.is_animating())
    }

    /// Transfers interaction state from another ViewTree, matching by stable key.
    ///
    /// This preserves hover, focus, pressed, and animation states when replacing
    /// a ViewTree with a new one (e.g., when re-rendering an overlay).
    ///
    /// Only views with matching stable keys (set via [`View::key`]) will have
    /// their state transferred. Views without keys or with non-matching keys
    /// start fresh.
    pub fn transfer_state_from(&mut self, old: &ViewTree) {
        // Build key→ViewId maps for both trees
        let old_keys: HashMap<String, ViewId> = Self::collect_keys_from_view(&old.root)
            .into_iter()
            .map(|(k, id)| (k.to_string(), id))
            .collect();

        let new_keys: HashMap<String, ViewId> = Self::collect_keys_from_view(&self.root)
            .into_iter()
            .map(|(k, id)| (k.to_string(), id))
            .collect();

        // Build old_id → new_id mapping for matched keys
        let mut id_map: HashMap<ViewId, ViewId> = HashMap::new();
        for (key, new_id) in &new_keys {
            if let Some(&old_id) = old_keys.get(key) {
                id_map.insert(old_id, *new_id);
            }
        }

        // Transfer animation states
        for (old_id, new_id) in &id_map {
            if let Some(anim_state) = old.animation_states.get(old_id) {
                self.animation_states.insert(*new_id, anim_state.clone());
            }
        }

        // Transfer hovered_view
        if let Some(old_hovered) = old.hovered_view {
            if let Some(&new_id) = id_map.get(&old_hovered) {
                self.hovered_view = Some(new_id);
            }
        }

        // Transfer focused_view
        if let Some(old_focused) = old.focused_view {
            if let Some(&new_id) = id_map.get(&old_focused) {
                self.focused_view = Some(new_id);
                self.focus_visible = old.focus_visible;
            }
        }

        // Transfer pointer_down_view (needed for press/release tracking)
        if let Some(old_down) = old.pointer_down_view {
            if let Some(&new_id) = id_map.get(&old_down) {
                self.pointer_down_view = Some(new_id);
                self.pointer_down_time = old.pointer_down_time;
            }
        }

        // Transfer captured_view (needed for drag operations)
        if let Some(old_captured) = old.captured_view {
            if let Some(&new_id) = id_map.get(&old_captured) {
                self.captured_view = Some(new_id);
            }
        }

        // Transfer pressed_views
        for old_id in &old.pressed_views {
            if let Some(&new_id) = id_map.get(old_id) {
                self.pressed_views.insert(new_id);
            }
        }

        // Transfer selected_views
        for old_id in &old.selected_views {
            if let Some(&new_id) = id_map.get(old_id) {
                self.selected_views.insert(new_id);
            }
        }

        // Transfer disabled_views
        for old_id in &old.disabled_views {
            if let Some(&new_id) = id_map.get(old_id) {
                self.disabled_views.insert(new_id);
            }
        }
    }

    // ==========================================================================
    // Animated Quad Generation
    // ==========================================================================

    /// Generates Quads with animated styles applied.
    ///
    /// This is the animation-aware version of [`generate_quads`]. It applies
    /// style interpolation based on current animation state for hover, focus,
    /// selected, pressed, and disabled states.
    ///
    /// Z-indices are cumulative (see [`generate_quads`](Self::generate_quads)).
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Update animations at your tick rate
    /// view_tree.update_animations(dt);
    ///
    /// // Generate quads with animated styles
    /// let quads = view_tree.generate_animated_quads();
    /// compositor.render(&device, &queue, RenderRequest {
    ///     quads: &quads,
    ///     ..Default::default()
    /// })?;
    /// ```
    pub fn generate_animated_quads(&self) -> Vec<Quad> {
        self.generate_animated_quads_internal(true)
    }

    /// Generates animated quads ignoring any render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    pub fn generate_animated_quads_untransformed(&self) -> Vec<Quad> {
        self.generate_animated_quads_internal(false)
    }

    /// Internal animated quad generation with optional transform application.
    fn generate_animated_quads_internal(&self, apply_transform: bool) -> Vec<Quad> {
        let mut quads_with_z: Vec<(f32, Quad)> = Vec::new();
        if self.root_node.is_some() {
            self.generate_animated_quads_recursive(
                &self.root,
                0.0,
                0.0,
                0.0,
                &mut quads_with_z,
                apply_transform,
            );
        }
        // Sort by z_index using stable sort to maintain tree order for equal z values
        quads_with_z.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        // Strip z_index and return just the quads
        quads_with_z.into_iter().map(|(_, quad)| quad).collect()
    }

    /// Recursively generates animated quads for a view and its children.
    ///
    /// When `apply_transform` is false, the render transform is ignored,
    /// generating quads at 100% scale for render-to-texture.
    fn generate_animated_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        parent_z: f32,
        quads: &mut Vec<(f32, Quad)>,
        apply_transform: bool,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        // Base coordinates in layout space
        let base_x = parent_x + layout.location.x;
        let base_y = parent_y + layout.location.y;
        let base_width = layout.size.width;
        let base_height = layout.size.height;

        // Apply render transform if present AND requested
        let (x, y, width, height, opacity_mult, scale) = if apply_transform {
            if let Some(transform) = &self.render_transform {
                let bounds =
                    self.cached_root_bounds
                        .unwrap_or(Rect::new(0.0, 0.0, base_width, base_height));
                let (tx, ty) = transform.apply_scale(base_x, base_y, &bounds);
                (
                    tx,
                    ty,
                    base_width * transform.scale,
                    base_height * transform.scale,
                    transform.opacity,
                    transform.scale,
                )
            } else {
                (base_x, base_y, base_width, base_height, 1.0, 1.0)
            }
        } else {
            (base_x, base_y, base_width, base_height, 1.0, 1.0)
        };

        // Compute effective style with animations applied
        let mut effective_style = self.compute_effective_style(view);

        // Apply render transform to style
        effective_style.background.a *= opacity_mult;
        effective_style.border_color.a *= opacity_mult;
        for radius in &mut effective_style.corner_radii {
            *radius *= scale;
        }

        // Effective z is this view's z_index plus all ancestors' z_indices
        let effective_z = parent_z + effective_style.z_index;

        // Generate outline quad FIRST (renders behind the main element)
        // Outlines are used for focus rings and render outside the element bounds.
        // Uses SDF border rendering for efficient stroke-only rendering.
        // Requires material registration via Quad::to_instance(compositor).
        if effective_style.outline_width > 0.0 && effective_style.outline_color.a > 0.0 {
            let scaled_outline_width = effective_style.outline_width * scale;
            let scaled_outline_offset = effective_style.outline_offset * scale;
            let total_offset = scaled_outline_offset + scaled_outline_width / 2.0;

            // Expand corner radii to maintain consistent gap around corners
            let outline_radii = [
                (effective_style.corner_radii[0] + total_offset).max(0.0),
                (effective_style.corner_radii[1] + total_offset).max(0.0),
                (effective_style.corner_radii[2] + total_offset).max(0.0),
                (effective_style.corner_radii[3] + total_offset).max(0.0),
            ];

            // Outline renders slightly in front to avoid being covered by parent backgrounds.
            // Since the outline is physically outside the element bounds (due to offset),
            // it will still appear as a ring around the element, not on top of it.
            let outline_z = effective_z + 0.001;

            let mut outline_color = effective_style.outline_color;
            outline_color.a *= opacity_mult;

            quads.push((
                outline_z,
                Quad {
                    position: [x - total_offset, y - total_offset, outline_z],
                    size: [width + total_offset * 2.0, height + total_offset * 2.0],
                    style: Style::new()
                        .border(scaled_outline_width, outline_color)
                        .corner_radii(outline_radii),
                },
            ));
        }

        // Only generate a quad if the view has visible content
        if effective_style.background.a > 0.0
            || effective_style.material_id > 0
            || effective_style.inline_material.is_some()
        {
            quads.push((
                effective_z,
                Quad {
                    position: [x, y, effective_z],
                    size: [width, height],
                    style: effective_style,
                },
            ));
        }

        // Apply scroll offset to children's coordinates (if this view is a scroll container)
        // Non-clipped animated: use current offset directly (no interpolation alpha available)
        let (child_x, child_y) = if let Some((scroll_x, scroll_y)) =
            self.scroll_offsets.get(&view.id()).map(|o| o.current)
        {
            (base_x + scroll_x, base_y + scroll_y)
        } else {
            (base_x, base_y)
        };

        // Recurse into children with accumulated z (using base coordinates for layout)
        for child in &view.children {
            self.generate_animated_quads_recursive(
                child,
                child_x,
                child_y,
                effective_z,
                quads,
                apply_transform,
            );
        }
    }

    /// Computes the effective style for a view with animations applied.
    ///
    /// This applies style overrides in precedence order:
    /// selected → hover → focused → pressed → disabled
    ///
    /// Each override is interpolated by its animation progress (0.0 to 1.0).
    fn compute_effective_style(&self, view: &View) -> Style {
        let mut style = view.style.clone();

        // If view has interactive styles, apply them
        if let Some(interactive) = &view.interactive
            && let Some(anim_state) = self.animation_states.get(&view.id())
        {
            // Apply in precedence order (later overrides earlier)
            // The order matches CSS specificity: more specific states win
            if let Some(selected) = &interactive.selected {
                style = style.apply_override(selected, anim_state.selected.position());
            }
            if let Some(hover) = &interactive.hover {
                style = style.apply_override(hover, anim_state.hover.position());
            }
            if let Some(focused) = &interactive.focused {
                style = style.apply_override(focused, anim_state.focused.position());
            }
            if let Some(pressed) = &interactive.pressed {
                style = style.apply_override(pressed, anim_state.pressed.position());
            }
            if let Some(disabled) = &interactive.disabled {
                style = style.apply_override(disabled, anim_state.disabled.position());
            }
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
        // Check if layer with this key exists
        if let Some(pos) = self.overlays.iter().position(|o| o.key == layer.key) {
            // Transfer interaction state from old tree to preserve hover/pressed/animations
            layer.tree.transfer_state_from(&self.overlays[pos].tree);

            // Preserve overlay animation state
            layer.animation_spring = self.overlays[pos].animation_spring.clone();
            layer.animation_progress = self.overlays[pos].animation_progress;
            layer.is_closing = self.overlays[pos].is_closing;

            self.overlays[pos] = layer;
        } else {
            self.overlays.push(layer);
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
        if let Some(overlay) = self.overlays.iter_mut().find(|o| o.key == key) {
            if !overlay.is_closing {
                overlay.is_closing = true;
                return true;
            }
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
            Some(self.overlays.remove(pos))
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

    /// Returns the number of active overlay layers.
    pub fn overlay_count(&self) -> usize {
        self.overlays.len()
    }

    /// Removes all overlay layers.
    pub fn clear_overlays(&mut self) {
        self.overlays.clear();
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

#[cfg(test)]
#[path = "view_tree_tests.rs"]
mod view_tree_tests;
