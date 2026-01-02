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
use crate::api::{Overflow, PlatformOutput, Quad, Style, View, ViewId};
use super::overlay::{OverlayLayer, OverlayResolver};
use super::taffy_layout::Layout;
use super::text_measurer::TextMeasurer;
use super::tree_helpers::{
    build_node_recursive, build_node_with_text_recursive, collect_text_info_recursive,
};
use super::types::{
    ClippedQuadGroup, FocusDirection, LayoutError, PositionedText, Rect, RenderTransform,
};
use super::view_tree_render;

// ==========================================================================
// Type Aliases
// ==========================================================================

/// Metadata for focusable views used in tab navigation.
/// Fields: (ViewId, tab_index, tree_order, focus_group, bounds)
type FocusableViewInfo = (ViewId, Option<i32>, usize, Option<String>, Rect);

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

    // === Transient Pointer State (for click/drag detection) ===
    /// View where pointer was pressed (for click detection)
    pointer_down_view: Option<ViewId>,
    /// When the pointer went down
    pointer_down_time: Instant,
    /// View that has captured all pointer events (for drag operations)
    captured_view: Option<ViewId>,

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
            // Transient pointer state
            pointer_down_view: None,
            pointer_down_time: now,
            captured_view: None,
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
        // Preserve captured view by key (for drag operations across rebuilds)
        let old_key_to_id = std::mem::take(&mut self.key_to_id);
        let old_captured_key = self
            .captured_view
            .and_then(|id| Self::find_key_for_id(&old_key_to_id, id));

        // Clear transient click-detection state (ViewIds are about to become invalid)
        self.captured_view = None;
        self.pointer_down_view = None;

        // Rebuild with new root
        self.root = root;
        self.build_layout_tree()?;

        // Restore captured view by key (preserves drag across rebuilds)
        if let Some(key) = old_captured_key
            && let Some(&new_id) = self.key_to_id.get(&key)
        {
            self.captured_view = Some(new_id);
        }

        Ok(())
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
    pub(crate) fn get_scroll_offset_interpolated(&self, id: ViewId, alpha: f32) -> Option<(f32, f32)> {
        self.scroll_offsets.get(&id).map(|o| o.interpolate(alpha))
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
        view_tree_render::generate_quads(self, true)
    }

    /// Generates quads ignoring any render transform.
    ///
    /// Used for render-to-texture where the ViewTree is rendered at 100% scale
    /// to an offscreen texture, then the transform is applied during compositing.
    /// This avoids font atlas exhaustion during scale animations.
    pub fn generate_quads_untransformed(&self) -> Vec<Quad> {
        view_tree_render::generate_quads(self, false)
    }

    /// Generates Quads grouped by clip rect for scissor clipping.
    ///
    /// This method respects the `overflow` property on views. Views with
    /// `Overflow::Hidden` will clip their children to their bounds.
    ///
    /// Z-indices are cumulative (see [`generate_quads`](Self::generate_quads)).
    pub fn generate_clipped_quads(&self) -> Vec<ClippedQuadGroup> {
        view_tree_render::generate_clipped_quads(self)
    }

    // ==========================================================================
    // Animated Clipped Quad Generation
    // ==========================================================================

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
            Some(view_tree_render::intersect_clip_rects(inherited_clip, view_bounds))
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

    /// Generates animated quads and text using external interaction state.
    ///
    /// This is the external-state variant of [`generate_animated_render_data`].
    /// It uses the provided [`InteractionContext`] for animation state lookup.
    ///
    /// # Example
    ///
    /// ```ignore
    /// struct App {
    ///     tree: ViewTree,
    ///     state: InteractionContext,
    /// }
    ///
    /// impl App {
    ///     fn render(&self) -> (Vec<Quad>, Vec<PositionedText>) {
    ///         self.tree.generate_animated_render_data(&self.state)
    ///     }
    /// }
    /// ```
    pub fn generate_animated_render_data(
        &self,
        state: &super::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        (
            self.generate_animated_quads(state),
            self.generate_positioned_text(),
        )
    }

    /// Generates animated render data with external state, ignoring render transform.
    pub fn generate_animated_render_data_untransformed(
        &self,
        state: &super::InteractionContext,
    ) -> (Vec<Quad>, Vec<PositionedText>) {
        (
            self.generate_animated_quads_untransformed(state),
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
    pub fn for_each_view<F>(&self, mut f: F)
    where
        F: FnMut(&View),
    {
        Self::for_each_view_recursive(&self.root, &mut f);
    }

    fn for_each_view_recursive<F>(view: &View, f: &mut F)
    where
        F: FnMut(&View),
    {
        f(view);
        for child in &view.children {
            Self::for_each_view_recursive(child, f);
        }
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
        Self::find_interactive_ancestor_recursive(&self.root, view_id)
    }

    fn find_interactive_ancestor_recursive(view: &View, target: ViewId) -> Option<ViewId> {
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
            if let Some(found) = Self::find_interactive_ancestor_recursive(child, target) {
                return Some(found);
            }
            // If target was found in this subtree but wasn't interactive,
            // check if current view is interactive
            if Self::view_contains_recursive(child, target) {
                return if view.is_interactive() {
                    Some(view.id())
                } else {
                    None
                };
            }
        }

        None
    }

    fn view_contains_recursive(view: &View, target: ViewId) -> bool {
        if view.id() == target {
            return true;
        }
        view.children
            .iter()
            .any(|c| Self::view_contains_recursive(c, target))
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
        Self::find_scrollable_ancestor_recursive(&self.root, view_id)
    }

    fn find_scrollable_ancestor_recursive(view: &View, target: ViewId) -> Option<ViewId> {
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
            if let Some(found) = Self::find_scrollable_ancestor_recursive(child, target) {
                return Some(found);
            }
            // If target was found in this subtree but wasn't scrollable,
            // check if current view is scrollable
            if Self::view_contains_recursive(child, target) {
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
        let view_id = self.interactive_view_at(x, y)?;
        let view = self.find_view_recursive(&self.root, view_id)?;
        view.get_key()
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
    // Event Dispatch (Public API)
    // ==========================================================================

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
    // Event Handling
    // ==========================================================================
    //
    // All event handlers take an external `InteractionContext` for interaction
    // state (hover, focus, pressed). This enables state to persist across
    // ViewTree rebuilds when using a declarative/reactive UI pattern.
    //
    // See `docs/INTERACTION_STATE_SEPARATION.md` for design details.

    /// Handle a pointer event.
    ///
    /// Updates the provided [`InteractionContext`](super::InteractionContext)
    /// with hover, focus, and pressed state changes.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use lumina::layout::{InteractionContext, ViewTree};
    ///
    /// let mut tree = ViewTree::new(build_ui()).unwrap();
    /// let mut state = InteractionContext::new();
    ///
    /// // On pointer move, update external state
    /// tree.handle_pointer_event(&mut state, event, PointerEventKind::Move);
    /// ```
    pub fn handle_pointer_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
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
                // Overlays share the external InteractionContext
                self.overlays[i]
                    .tree
                    .handle_pointer_event(state, event, kind);
                return true;
            }

            if blocks_pointer {
                // Clear hover in external state
                state.set_hovered(None::<&str>);

                if kind == PointerEventKind::Up {
                    let key = self.overlays[i].key.clone();
                    if let Some(resolver) = self.overlay_resolver.take() {
                        let should_dismiss = resolver.handle_backdrop_click(self, &key);
                        self.overlay_resolver = Some(resolver);
                        if should_dismiss {
                            self.remove_overlay(&key);
                        }
                    }
                }
                return true;
            }
        }

        // Route to main tree
        self.handle_pointer_event_internal(state, event, kind)
    }

    fn handle_pointer_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: PointerEvent,
        kind: PointerEventKind,
    ) -> bool {
        let view_id = if let Some(captured) = self.captured_view {
            captured
        } else {
            match self.interactive_view_at(event.x, event.y) {
                Some(id) => id,
                None => match self.node_at(event.x, event.y) {
                    Some(id) => id,
                    None => return false,
                },
            }
        };

        match kind {
            PointerEventKind::Down => {
                self.handle_pointer_down(state, view_id, event)
            }
            PointerEventKind::Up => self.handle_pointer_up(state, view_id, event),
            PointerEventKind::Move => self.handle_pointer_move(state, view_id, event),
        }
    }

    fn handle_pointer_down(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        event: PointerEvent,
    ) -> bool {
        self.pointer_down_view = Some(view_id);
        self.pointer_down_time = Instant::now();

        // Set pressed state by key in external state
        if let Some(view) = self.find_view_recursive(&self.root, view_id)
            && let Some(key) = view.get_key()
        {
            state.set_pressed(key.to_owned(), true);
        }

        // Set focus by key
        if let Some(view) = self.find_view_recursive(&self.root, view_id)
            && let Some(key) = view.get_key()
        {
            state.set_focused(Some(key.to_owned()));
        }
        state.set_focus_visible(false);

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_down.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn handle_pointer_up(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        mut event: PointerEvent,
    ) -> bool {
        let was_captured = self.captured_view.is_some();

        // Clear pressed state for the view that was pressed
        if let Some(down_view) = self.pointer_down_view
            && let Some(view) = self.find_view_recursive(&self.root, down_view)
            && let Some(key) = view.get_key()
        {
            state.set_pressed(key.to_owned(), false);
        }

        if self.pointer_down_view == Some(view_id) {
            event.click_count = self.compute_click_count(event.x, event.y);

            let is_context_menu = event.button == 1
                || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

            if is_context_menu
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_context_menu.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                self.pointer_down_view = None;
                return true;
            }

            if event.click_count >= 2
                && let Some(result) =
                    self.call_handler(view_id, |h| h.on_double_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                self.pointer_down_view = None;
                return true;
            }

            if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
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

    fn handle_pointer_move(
        &mut self,
        state: &mut super::InteractionContext,
        view_id: ViewId,
        event: PointerEvent,
    ) -> bool {
        self.update_hover(state, event.x, event.y, &event);

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_move.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn update_hover(
        &mut self,
        state: &mut super::InteractionContext,
        x: f32,
        y: f32,
        event: &PointerEvent,
    ) {
        let new_key = self.interactive_key_at(x, y);

        // Check if hover changed by comparing keys
        let old_key = state.hovered();
        if new_key != old_key {
            // Call on_mouse_leave for old view
            if let Some(old_key_str) = old_key
                && let Some(old_id) = self.find_view_by_key(old_key_str)
            {
                let _ = self.call_handler(old_id, |h| h.on_mouse_leave.as_ref(), event);
            }

            // Call on_mouse_enter for new view
            if let Some(new_key_str) = new_key {
                if let Some(new_id) = self.find_view_by_key(new_key_str) {
                    let _ = self.call_handler(new_id, |h| h.on_mouse_enter.as_ref(), event);
                }
                state.set_hovered(Some(new_key_str.to_owned()));
            } else {
                state.set_hovered(None::<&str>);
            }
        }
    }

    /// Handle a scroll event using external interaction state.
    ///
    /// This is the external-state variant of [`handle_scroll_event`](Self::handle_scroll_event).
    /// Scroll events update scroll offsets (structural) rather than interaction state,
    /// so the state parameter is unused but kept for API consistency.
    #[allow(clippy::only_used_in_recursion)]
    pub fn handle_scroll_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: ScrollEvent,
    ) -> bool {
        // Route to overlays first (front to back = reverse order)
        for i in (0..self.overlays.len()).rev() {
            let local_bounds = self.overlays[i].tree.cached_bounds().unwrap_or_default();
            let blocks_pointer = self.overlays[i].blocks_pointer;

            let hit = if let Some(transform) = self.overlays[i].tree.transform() {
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
                // Overlays share the external InteractionContext
                self.overlays[i]
                    .tree
                    .handle_scroll_event(state, event);
                return true;
            }

            if blocks_pointer {
                return true;
            }
        }

        // Route to main tree
        self.handle_scroll_event_internal(event)
    }

    /// Handle a keyboard event using external interaction state.
    ///
    /// This is the external-state variant of [`handle_key_event`](Self::handle_key_event).
    /// Tab/Shift+Tab navigation and Space/Enter activation update the provided
    /// [`InteractionContext`](super::InteractionContext).
    pub fn handle_key_event(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        // Route to overlay with focus trap (front to back)
        for i in (0..self.overlays.len()).rev() {
            if self.overlays[i].traps_focus {
                // Overlays share the external InteractionContext
                return self.overlays[i]
                    .tree
                    .handle_key_event(state, event);
            }
        }

        self.handle_key_event_internal(state, event)
    }

    fn handle_key_event_internal(
        &mut self,
        state: &mut super::InteractionContext,
        event: KeyEvent,
    ) -> bool {
        // Tab navigation
        if let KeyEvent::Down {
            key: Key::Tab,
            modifiers,
            ..
        } = &event
        {
            state.set_focus_visible(true);
            if let Some(next_id) = self.focus_next(state, modifiers.shift) {
                // Update external state with new focus
                if let Some(view) = self.find_view_recursive(&self.root, next_id)
                    && let Some(key) = view.get_key()
                {
                    state.set_focused(Some(key.to_owned()));
                }
                return true;
            }
        }

        // Get focused view from external state
        let Some(focused_key) = state.focused() else {
            return false;
        };
        let Some(focused_id) = self.find_view_by_key(focused_key) else {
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

            if let Some(dir) = direction
                && let Some(next_id) = self.navigate_in_group_from(focused_id, dir)
            {
                state.set_focus_visible(true);
                if let Some(view) = self.find_view_recursive(&self.root, next_id)
                    && let Some(key) = view.get_key()
                {
                    state.set_focused(Some(key.to_owned()));
                }
                return true;
            }
        }

        // Space/Enter on focused element triggers click
        if let KeyEvent::Down {
            key: Key::Space | Key::Enter,
            modifiers,
        } = &event
            && let Some(bounds) = self.get_bounds(focused_id)
        {
            let pointer_event = PointerEvent {
                x: bounds.x + bounds.width / 2.0,
                y: bounds.y + bounds.height / 2.0,
                local_x: bounds.width / 2.0,
                local_y: bounds.height / 2.0,
                button: 0,
                click_count: 1,
                pointer_type: PointerType::Mouse,
                modifiers: *modifiers,
            };
            if let Some(result) =
                self.call_handler(focused_id, |h| h.on_click.as_ref(), &pointer_event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture)
            {
                return true;
            }
        }

        match &event {
            KeyEvent::Down { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_down.as_ref(), &event)
                {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Up { .. } => {
                if let Some(result) =
                    self.call_key_handler(focused_id, |h| h.on_key_up.as_ref(), &event)
                {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Char { .. } => {}
        }
        false
    }

    /// Tab navigation using external focus state.
    ///
    /// Returns the ViewId of the next/previous focusable view based on
    /// the currently focused view in `state`. Does not modify `state` -
    /// caller should use the returned ViewId to update focus if desired.
    ///
    /// Views are ordered by (tab_index, tree_order). Views with
    /// `tab_index(-1)` are skipped.
    pub fn focus_next(
        &self,
        state: &super::InteractionContext,
        reverse: bool,
    ) -> Option<ViewId> {
        let mut focusable = self.collect_focusable_views();
        focusable.retain(|(_, tab_index, _, _, _)| *tab_index != Some(-1));

        if focusable.is_empty() {
            return None;
        }

        focusable.sort_by(|a, b| {
            let a_idx = a.1.unwrap_or(i32::MAX);
            let b_idx = b.1.unwrap_or(i32::MAX);
            a_idx.cmp(&b_idx).then(a.2.cmp(&b.2))
        });

        // Find current position using external state
        let current_pos = state.focused().and_then(|key| {
            let view_id = self.find_view_by_key(key)?;
            focusable.iter().position(|(vid, _, _, _, _)| *vid == view_id)
        });

        let next_pos = match (current_pos, reverse) {
            (None, false) => 0,
            (None, true) => focusable.len() - 1,
            (Some(pos), false) => (pos + 1) % focusable.len(),
            (Some(pos), true) => (pos + focusable.len() - 1) % focusable.len(),
        };

        Some(focusable[next_pos].0)
    }

    /// Spatial navigation that doesn't mutate internal focus state.
    ///
    /// Returns the ViewId of the nearest focusable view in the given direction.
    fn navigate_in_group_from(
        &self,
        from_id: ViewId,
        direction: FocusDirection,
    ) -> Option<ViewId> {
        let group = self
            .find_view_recursive(&self.root, from_id)
            .and_then(|v| v.focus_group.clone())?;

        let focusable = self.collect_focusable_views();
        let group_members: Vec<_> = focusable
            .iter()
            .filter(|(_, _, _, fg, _)| {
                fg.as_ref()
                    .is_some_and(|g| g == &group || g.starts_with(&format!("{}/", group)))
            })
            .collect();

        if group_members.len() <= 1 {
            return None;
        }

        let current = group_members
            .iter()
            .find(|(vid, _, _, _, _)| *vid == from_id)?;
        let current_bounds = current.4;

        self.find_nearest_in_direction(current_bounds, &group_members, from_id, direction)
    }

    // ==========================================================================
    // Tab Navigation (internal helpers)
    // ==========================================================================

    /// Collects all focusable views with their metadata for tab ordering.
    ///
    /// Returns: Vec<(ViewId, tab_index, tree_order, focus_group, bounds)>
    fn collect_focusable_views(&self) -> Vec<FocusableViewInfo> {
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
        result: &mut Vec<FocusableViewInfo>,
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
        if let Some(handlers) = &view.handlers
            && (handlers.on_click.is_some()
                || handlers.on_focus.is_some()
                || handlers.on_key_down.is_some())
        {
            return true;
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
    fn find_nearest_in_direction(
        &self,
        from: Rect,
        candidates: &[&FocusableViewInfo],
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

    /// Returns the cursor style for the specified view.
    ///
    /// Returns the default cursor style if the view doesn't exist.
    ///
    /// # Example
    ///
    /// ```ignore
    /// // Get cursor for hovered view
    /// if let Some(hovered_key) = state.hovered() {
    ///     if let Some(view_id) = tree.find_view_by_key(hovered_key) {
    ///         let cursor = tree.cursor_for_view(view_id);
    ///         window.set_cursor(cursor.to_winit());
    ///     }
    /// }
    /// ```
    pub fn cursor_for_view(&self, view_id: ViewId) -> crate::api::CursorStyle {
        self.find_view_recursive(&self.root, view_id)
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

    /// Returns `PlatformOutput` with the cursor style based on hover state.
    ///
    /// This is used internally by [`handle_window_event`](Self::handle_window_event)
    /// to provide cursor feedback after pointer events.
    #[inline]
    pub fn platform_output(&self, state: &super::InteractionContext) -> PlatformOutput {
        let cursor = state
            .hovered()
            .and_then(|key| self.find_view_by_key(key))
            .map(|id| self.cursor_for_view(id))
            .unwrap_or_default();
        PlatformOutput::with_cursor(Some(cursor))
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
    ///         if let Some(output) = tree.handle_window_event(&mut self.interaction_state, &event) {
    ///             if let Some(cursor) = output.cursor {
    ///                 window.set_cursor(cursor.to_winit());
    ///             }
    ///         }
    ///     }
    /// }
    /// ```
    pub fn handle_window_event(
        &mut self,
        state: &mut super::InteractionContext,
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
                self.handle_pointer_event(state, event, PointerEventKind::Move);
                Some(self.platform_output(state))
            }

            WindowEvent::MouseInput {
                state: element_state,
                button,
                ..
            } => {
                let button_num = match button {
                    MouseButton::Left => 0,
                    MouseButton::Right => 1,
                    MouseButton::Middle => 2,
                    MouseButton::Back => 3,
                    MouseButton::Forward => 4,
                    MouseButton::Other(n) => *n as u8,
                };

                let kind = match element_state {
                    ElementState::Pressed => PointerEventKind::Down,
                    ElementState::Released => PointerEventKind::Up,
                };

                // Calculate click count for multi-click detection
                let click_count = if *element_state == ElementState::Pressed {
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
                self.handle_pointer_event(state, event, kind);
                Some(self.platform_output(state))
            }

            WindowEvent::MouseWheel { delta, .. } => {
                let (delta_x, delta_y, precise) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (*x * 40.0, *y * 40.0, false),
                    MouseScrollDelta::PixelDelta(pos) => (pos.x as f32, pos.y as f32, true),
                };

                let scroll_event = ScrollEvent {
                    x: self.cursor_position.0,
                    y: self.cursor_position.1,
                    delta_x,
                    delta_y,
                    precise,
                    modifiers: self.modifiers,
                };
                self.handle_scroll_event(state, scroll_event);
                Some(PlatformOutput::default())
            }

            WindowEvent::KeyboardInput {
                event: key_input, ..
            } => {
                let PhysicalKey::Code(code) = key_input.physical_key else {
                    return None;
                };

                let key = Key::from_winit(code)?;

                let key_event = match key_input.state {
                    ElementState::Pressed => KeyEvent::down(key, self.modifiers),
                    ElementState::Released => KeyEvent::up(key, self.modifiers),
                };
                self.handle_key_event(state, key_event);
                Some(PlatformOutput::default())
            }

            // IME is handled differently on WASM (via WebIme bridge)
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::Ime(ime) => {
                use crate::api::ime::ImeEvent;
                let ime_event = ImeEvent::from_winit(ime);
                self.handle_ime_event(state, ime_event);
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
    pub fn handle_ime_event(
        &mut self,
        state: &super::InteractionContext,
        event: crate::api::ime::ImeEvent,
    ) {
        let Some(focused_key) = state.focused() else {
            return;
        };

        let Some(focused_id) = self.find_view_by_key(focused_key) else {
            return;
        };

        let Some(view) = self.find_view_recursive(&self.root, focused_id) else {
            return;
        };

        if let Some(ref handlers) = view.handlers
            && let Some(ref on_ime) = handlers.on_ime
        {
            let _ = on_ime(&event);
        }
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

        // Remove overlays that finished closing
        self.overlays
            .retain(|o| !(o.is_closing && o.animation_progress < 0.01));

        any_animating
    }

    // ==========================================================================
    // Animated Quad Generation
    // ==========================================================================

    /// Generates animated quads using external interaction state.
    ///
    /// This is the external-state variant of [`generate_animated_quads`]. It uses
    /// the provided [`InteractionContext`] for animation state lookup instead of
    /// ViewTree's internal state.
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
    pub fn generate_animated_quads(
        &self,
        state: &super::InteractionContext,
    ) -> Vec<Quad> {
        view_tree_render::generate_animated_quads(self, state, true)
    }

    /// Generates animated quads with external state, ignoring render transform.
    pub fn generate_animated_quads_untransformed(
        &self,
        state: &super::InteractionContext,
    ) -> Vec<Quad> {
        view_tree_render::generate_animated_quads(self, state, false)
    }

    /// Generates animated clipped quads using external interaction state.
    ///
    /// This is the external-state variant of [`generate_animated_clipped_quads`].
    pub fn generate_animated_clipped_quads(
        &self,
        state: &super::InteractionContext,
        alpha: f32,
    ) -> Vec<super::ClippedQuadGroup> {
        view_tree_render::generate_animated_clipped_quads(self, state, alpha)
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
        let mut style = view.style.clone();

        // If view has interactive styles and a stable key, look up animation from external state
        if let Some(interactive) = &view.interactive
            && let Some(key) = view.get_key()
            && let Some(anim_state) = state.get_animation(key)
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
            // Note: Interaction state is managed externally via InteractionContext,
            // so it persists automatically across overlay tree rebuilds.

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
