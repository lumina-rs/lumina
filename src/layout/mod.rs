//! Layout engine integration.
//!
//! Wraps the Taffy layout engine to provide Flexbox and Grid layout
//! capabilities for the view hierarchy.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use glam::Vec2;
use taffy::prelude::*;

use crate::api::events::{EventResult, KeyEvent, PointerEvent, PointerEventKind, PointerType, ScrollEvent};
use crate::api::shortcuts::Key;
use crate::api::{AlignItems, Dimension, FlexDirection, JustifyContent, Position, View, ViewId};
use crate::backend::buffers::QuadInstance;

/// A rectangle defined by position and size.
///
/// Used for hit testing and bounds queries in the layout system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    /// X position (left edge)
    pub x: f32,
    /// Y position (top edge)
    pub y: f32,
    /// Width
    pub width: f32,
    /// Height
    pub height: f32,
}

impl Rect {
    /// Creates a new rectangle.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    /// Returns true if the point (px, py) is inside this rectangle.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.width && py >= self.y && py < self.y + self.height
    }

    /// Returns the right edge (x + width).
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    /// Returns the bottom edge (y + height).
    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }
}

impl Default for Rect {
    fn default() -> Self {
        Self::new(0.0, 0.0, 0.0, 0.0)
    }
}

/// Focus state for overlay UI.
///
/// Tracks which element has keyboard focus. This is a standalone struct
/// designed for game engine integration scenarios where you need focus
/// tracking separate from the full ViewTree event handling system.
///
/// For most applications, use [`ViewTree::set_focus`] and [`ViewTree::focused`]
/// instead. This struct is provided for cases where you're managing input
/// routing yourself (e.g., in a game engine integration).
///
/// # Example
///
/// ```rust
/// use lumina::layout::FocusState;
/// use lumina::ViewId;
///
/// let mut focus = FocusState::new();
///
/// // No element focused initially
/// assert!(focus.focused().is_none());
///
/// // Focus an element (ViewId is typically from your UI tree)
/// let button_id = ViewId::new();
/// focus.set_focus(Some(button_id));
/// assert!(focus.has_focus(button_id));
/// ```
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FocusState {
    focused: Option<ViewId>,
}

impl FocusState {
    /// Creates a new focus state with no element focused.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the focused element.
    ///
    /// Pass `None` to clear focus.
    pub fn set_focus(&mut self, node: Option<ViewId>) {
        self.focused = node;
    }

    /// Returns the currently focused element, if any.
    pub fn focused(&self) -> Option<ViewId> {
        self.focused
    }

    /// Returns `true` if the specified node has focus.
    pub fn has_focus(&self, node: ViewId) -> bool {
        self.focused == Some(node)
    }

    /// Clears focus (sets focused element to `None`).
    pub fn clear(&mut self) {
        self.focused = None;
    }
}

/// Errors that can occur during layout operations.
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    /// Failed to create a layout node.
    #[error("Failed to create layout node: {0}")]
    NodeCreation(#[from] taffy::TaffyError),

    /// The specified node was not found in the layout tree.
    #[error("Node not found in layout tree: {0:?}")]
    NodeNotFound(NodeId),

    /// Layout computation failed.
    #[error("Layout computation failed: {0}")]
    ComputationFailed(String),
}

/// Layout context that manages the Taffy layout tree.
pub struct Layout {
    taffy: TaffyTree,
}

impl Layout {
    /// Creates a new layout context.
    pub fn new() -> Self {
        Self {
            taffy: TaffyTree::new(),
        }
    }

    /// Creates a new layout node with the given style.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node(&mut self, style: Style) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.new_leaf(style)?)
    }

    /// Creates a new layout node with children.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node_with_children(
        &mut self,
        style: Style,
        children: &[NodeId],
    ) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.new_with_children(style, children)?)
    }

    /// Updates the style of an existing node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the style could not be set
    /// (e.g., if the node doesn't exist).
    pub fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), LayoutError> {
        self.taffy.set_style(node, style)?;
        Ok(())
    }

    /// Computes the layout for a tree starting at the given root.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the layout computation failed.
    pub fn compute(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
    ) -> Result<(), LayoutError> {
        self.taffy.compute_layout(root, available_space)?;
        Ok(())
    }

    /// Returns the computed layout for a node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub fn get_layout(&self, node: NodeId) -> Result<&taffy::Layout, LayoutError> {
        self.taffy
            .layout(node)
            .map_err(|_| LayoutError::NodeNotFound(node))
    }

    /// Returns a mutable reference to the underlying TaffyTree.
    pub fn taffy_mut(&mut self) -> &mut TaffyTree {
        &mut self.taffy
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

/// A tree of views with computed layout and event handling.
///
/// ViewTree manages the synchronization between the View hierarchy and
/// the Taffy layout engine, providing methods to compute layout, handle
/// events, and generate render instances.
pub struct ViewTree {
    /// The root view
    root: View,
    /// Taffy layout engine
    layout: Layout,
    /// Mapping from ViewId to Taffy NodeId
    view_to_node: HashMap<ViewId, NodeId>,
    /// Root node ID
    root_node: Option<NodeId>,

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
}

impl ViewTree {
    /// Creates a new ViewTree with the given root view.
    pub fn new(root: View) -> Self {
        let now = Instant::now();
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
            root_node: None,
            // Interaction state
            hovered_view: None,
            focused_view: None,
            focus_visible: false,
            pointer_down_view: None,
            pointer_down_time: now,
            captured_view: None,
            // Double-click tracking
            last_click_time: now,
            last_click_pos: (0.0, 0.0),
            click_count: 0,
            double_click_interval: Duration::from_millis(500),
            double_click_distance: 4.0,
        };
        tree.build_layout_tree();
        tree
    }

    /// Rebuilds the layout tree from the view hierarchy.
    ///
    /// This method avoids cloning View by using a helper function that
    /// takes separate mutable references to the parts we need to modify.
    fn build_layout_tree(&mut self) {
        self.view_to_node.clear();
        // Use a helper function to avoid borrow conflicts between &self.root and &mut self
        let root_node = build_node_recursive(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
        );
        self.root_node = Some(root_node);
    }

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
        Ok(())
    }

    /// Generates QuadInstances for rendering the view tree.
    ///
    /// Returns a vector of QuadInstances positioned according to the computed layout.
    pub fn generate_quads(&self) -> Vec<QuadInstance> {
        let mut quads = Vec::new();
        if self.root_node.is_some() {
            self.generate_quads_recursive(&self.root, 0.0, 0.0, &mut quads);
        }
        quads
    }

    /// Recursively generates quads for a view and its children.
    fn generate_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        quads: &mut Vec<QuadInstance>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };
        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let width = layout.size.width;
        let height = layout.size.height;

        // Only generate a quad if the view has a visible background
        let style = &view.style;
        if style.background.a > 0.0 || style.border_width > 0.0 || style.shadow_softness > 0.0 {
            quads.push(QuadInstance {
                position: [x, y],
                size: [width, height],
                color: [style.background.r, style.background.g, style.background.b, style.background.a],
                radii: style.corner_radii,
                border_width: style.border_width,
                border_color: [
                    style.border_color.r,
                    style.border_color.g,
                    style.border_color.b,
                    style.border_color.a,
                ],
                shadow_softness: style.shadow_softness,
                shadow_color: [
                    style.shadow_color.r,
                    style.shadow_color.g,
                    style.shadow_color.b,
                    style.shadow_color.a,
                ],
                shadow_offset: style.shadow_offset,
                transform_style: [style.skew_x, style.rotation, style.texture_mix, style.distortion],
                texture_params: [
                    style.texture.0 as f32,
                    style.texture_scale[0],
                    style.texture_scale[1],
                    0.0,
                ],
                gradient_start: [0.0, 0.0, 0.0, 0.0],
                gradient_end: [0.0, 0.0, 0.0, 0.0],
                gradient_params: [0.0, 0.0, 0.0, 0.0],
            });
        }

        // Recurse into children
        for child in &view.children {
            self.generate_quads_recursive(child, x, y, quads);
        }
    }

    /// Returns a reference to the root view.
    pub fn root(&self) -> &View {
        &self.root
    }

    /// Updates the root view and rebuilds the layout tree.
    pub fn set_root(&mut self, root: View) {
        self.root = root;
        self.build_layout_tree();
    }

    // === Hit Testing & Bounds Queries ===

    /// Finds the deepest view at the given point.
    ///
    /// Returns the `ViewId` of the deepest (most nested) view that contains
    /// the point, or `None` if no view is at that location.
    ///
    /// Uses depth-first traversal, returning the last (deepest) match.
    pub fn node_at(&self, x: f32, y: f32) -> Option<ViewId> {
        self.node_at_recursive(&self.root, 0.0, 0.0, x, y)
    }

    /// Finds the deepest view at the given point (Vec2 variant).
    ///
    /// This is a convenience method that accepts a `glam::Vec2` for integration
    /// with game engines that use glam for their math types.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use glam::Vec2;
    ///
    /// // In your input handler
    /// let pointer_pos = Vec2::new(mouse_x, mouse_y);
    /// if let Some(view_id) = view_tree.node_at_pos(pointer_pos) {
    ///     // UI element is under pointer
    /// }
    /// ```
    pub fn node_at_pos(&self, pos: Vec2) -> Option<ViewId> {
        self.node_at(pos.x, pos.y)
    }

    /// Checks if a point is over any UI element.
    ///
    /// Returns `true` if the point is within the bounds of any view in the tree.
    /// Useful for determining whether to consume input events or pass them
    /// through to the game.
    ///
    /// # Example
    ///
    /// ```ignore
    /// use glam::Vec2;
    ///
    /// let pointer_pos = Vec2::new(mouse_x, mouse_y);
    /// if view_tree.is_point_over_ui(pointer_pos) {
    ///     // Consume the input - UI handles it
    /// } else {
    ///     // Pass input through to game
    /// }
    /// ```
    pub fn is_point_over_ui(&self, pos: Vec2) -> bool {
        self.node_at_pos(pos).is_some()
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

        // Check children first (depth-first, deepest match wins)
        for child in &view.children {
            if let Some(child_id) = self.node_at_recursive(child, x, y, target_x, target_y) {
                return Some(child_id);
            }
        }

        // No child matched, return this view
        Some(view.id())
    }

    /// Gets the bounds of a view by its ID.
    ///
    /// Returns the absolute position and size of the view, or `None` if
    /// the view is not found or layout hasn't been computed.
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

        // Search children
        for child in &view.children {
            if let Some(rect) = self.get_bounds_recursive(child, x, y, target_id) {
                return Some(rect);
            }
        }

        None
    }

    /// Gets the padding values for a view by its ID.
    ///
    /// Returns the padding as `[top, right, bottom, left]`, or `None` if
    /// the view is not found.
    pub fn get_padding(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style_for_view(view_id).map(|style| style.padding)
    }

    /// Gets the margin values for a view by its ID.
    ///
    /// Returns the margin as `[top, right, bottom, left]`, or `None` if
    /// the view is not found.
    pub fn get_margin(&self, view_id: ViewId) -> Option<[f32; 4]> {
        self.get_style_for_view(view_id).map(|style| style.margin)
    }

    /// Gets the computed padding from Taffy's layout for a view.
    ///
    /// Unlike `get_padding()` which returns raw style input values, this returns
    /// the actual computed padding values from Taffy after layout resolution.
    /// This is more accurate for inspector visualization as it reflects what
    /// Taffy actually used for layout.
    ///
    /// Returns the padding as `[top, right, bottom, left]`, or `None` if
    /// the view is not found or layout hasn't been computed.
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
    ///
    /// Unlike `get_margin()` which returns raw style input values, this returns
    /// the actual computed margin values from Taffy after layout resolution.
    /// This handles auto margins, percentage margins, and other computed values
    /// correctly, making it more accurate for inspector visualization.
    ///
    /// Returns the margin as `[top, right, bottom, left]`, or `None` if
    /// the view is not found or layout hasn't been computed.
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

    /// Gets the style of a view by recursively searching the tree.
    fn get_style_for_view(&self, target_id: ViewId) -> Option<&crate::api::Style> {
        self.find_view_recursive(&self.root, target_id)
            .map(|v| &v.style)
    }

    #[allow(clippy::only_used_in_recursion)] // &self is needed to call self recursively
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
    ///
    /// Returns `None` if the view is not in the tree.
    pub fn view_to_node_id(&self, view_id: ViewId) -> Option<NodeId> {
        self.view_to_node.get(&view_id).copied()
    }

    /// Returns an iterator over all (ViewId, NodeId) pairs in the tree.
    pub fn view_node_pairs(&self) -> impl Iterator<Item = (&ViewId, &NodeId)> {
        self.view_to_node.iter()
    }

    // === Label Inference for Inspector ===

    /// Gets the display label for a view.
    ///
    /// Returns the explicit label if set, otherwise infers a meaningful label from:
    /// 1. The view's accessibility role (if not GenericContainer) - requires `a11y` feature
    /// 2. The parent's label + child index
    /// 3. A style summary (size and background color)
    #[cfg(feature = "a11y")]
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        let view = self.find_view_recursive(&self.root, view_id)?;

        // First, check for explicit label
        if let Some(label) = &view.a11y.label {
            return Some(label.clone());
        }

        // Try to infer from role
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

        // Build a path from parent labels + child index
        if let Some(path) = self.get_view_path(view_id)
            && !path.is_empty() {
                return Some(path);
            }

        // Fall back to style summary
        Some(self.get_style_summary(view_id))
    }

    /// Gets the display label for a view (without accessibility).
    ///
    /// When accessibility is disabled, falls back to view path or style summary.
    #[cfg(not(feature = "a11y"))]
    pub fn get_display_label(&self, view_id: ViewId) -> Option<String> {
        // Build a path from parent labels + child index
        if let Some(path) = self.get_view_path(view_id) {
            if !path.is_empty() {
                return Some(path);
            }
        }

        // Fall back to style summary
        Some(self.get_style_summary(view_id))
    }

    /// Gets the hierarchical path to a view.
    ///
    /// Returns a string like "Central Panel > child[1]" showing the path
    /// from the nearest labeled ancestor to this view.
    pub fn get_view_path(&self, view_id: ViewId) -> Option<String> {
        self.get_view_path_recursive(&self.root, view_id, &mut Vec::new())
    }

    #[cfg(feature = "a11y")]
    #[allow(clippy::only_used_in_recursion)] // &self is needed to call self recursively
    fn get_view_path_recursive(
        &self,
        view: &View,
        target_id: ViewId,
        path_parts: &mut Vec<String>,
    ) -> Option<String> {
        if view.id() == target_id {
            // Found it - build the path
            if path_parts.is_empty() {
                return Some(String::new()); // It's the root
            }
            return Some(path_parts.join(" > "));
        }

        // Add this view's label to the path
        let label = view
            .a11y
            .label
            .clone()
            .unwrap_or_else(|| format!("View({})", view.id().0));
        path_parts.push(label);

        for (index, child) in view.children.iter().enumerate() {
            // For children, add child index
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

        // Without a11y, use view ID for labels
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
    ///
    /// Returns something like "200×100 #ffffff80" showing size and background.
    pub fn get_style_summary(&self, view_id: ViewId) -> String {
        let Some(view) = self.find_view_recursive(&self.root, view_id) else {
            return format!("View({})", view_id.0);
        };

        let bounds = self.get_bounds(view_id);
        let style = &view.style;

        let mut parts = Vec::new();

        // Add size from bounds
        if let Some(bounds) = bounds {
            parts.push(format!("{}×{}", bounds.width as i32, bounds.height as i32));
        }

        // Add background color if visible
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

    // === Event Handling ===

    /// Handle a pointer event, dispatching to appropriate views.
    ///
    /// Returns true if the event was consumed.
    pub fn handle_pointer_event(&mut self, event: PointerEvent, kind: PointerEventKind) -> bool {
        // If pointer is captured, route all events to captured view
        let view_id = if let Some(captured) = self.captured_view {
            captured
        } else {
            match self.node_at(event.x, event.y) {
                Some(id) => id,
                None => return false,
            }
        };

        match kind {
            PointerEventKind::Down => self.handle_pointer_down(view_id, event),
            PointerEventKind::Up => self.handle_pointer_up(view_id, event),
            PointerEventKind::Move => self.handle_pointer_move(view_id, event),
        }
    }

    /// Handle pointer down event.
    fn handle_pointer_down(&mut self, view_id: ViewId, event: PointerEvent) -> bool {
        // Track for click detection
        self.pointer_down_view = Some(view_id);
        self.pointer_down_time = Instant::now();

        // Update focus (clicking focuses the element)
        self.set_focus(Some(view_id));
        self.focus_visible = false; // Hide focus ring for mouse interaction

        // Call handler if present
        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_down.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    /// Handle pointer up event.
    fn handle_pointer_up(&mut self, view_id: ViewId, mut event: PointerEvent) -> bool {
        let was_captured = self.captured_view.is_some();

        // Check for click (down and up on same view)
        if self.pointer_down_view == Some(view_id) {
            // Update click count for double/triple click detection
            event.click_count = self.compute_click_count(event.x, event.y);

            // Context menu: right-click or Ctrl+click on macOS
            let is_context_menu = event.button == 1
                || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

            if is_context_menu
                && let Some(result) = self.call_handler(view_id, |h| h.on_context_menu.as_ref(), &event)
                    && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                        self.pointer_down_view = None;
                        return true;
                    }

            // Double-click handler (fires when click_count >= 2)
            if event.click_count >= 2
                && let Some(result) = self.call_handler(view_id, |h| h.on_double_click.as_ref(), &event)
                    && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                        self.pointer_down_view = None;
                        return true;
                    }

            // Regular click handler
            if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                    self.pointer_down_view = None;
                    return true;
                }
        }

        // Handle pointer up
        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_up.as_ref(), &event) {
            // Release always releases capture
            if matches!(result, EventResult::Release) || was_captured {
                self.captured_view = None;
            }
            self.pointer_down_view = None;
            return self.handle_result(result, view_id);
        }

        self.pointer_down_view = None;
        false
    }

    /// Handle pointer move event.
    fn handle_pointer_move(&mut self, view_id: ViewId, event: PointerEvent) -> bool {
        self.update_hover(event.x, event.y, &event);

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_move.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    /// Update hover state and fire enter/leave events.
    fn update_hover(&mut self, x: f32, y: f32, event: &PointerEvent) {
        let new_hovered = self.node_at(x, y);

        if new_hovered != self.hovered_view {
            // Fire leave on old view
            if let Some(old_id) = self.hovered_view {
                let _ = self.call_handler(old_id, |h| h.on_mouse_leave.as_ref(), event);
            }

            // Fire enter on new view
            if let Some(new_id) = new_hovered {
                let _ = self.call_handler(new_id, |h| h.on_mouse_enter.as_ref(), event);
            }

            self.hovered_view = new_hovered;
        }
    }

    /// Compute click count based on timing and position.
    fn compute_click_count(&mut self, x: f32, y: f32) -> u8 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_click_time);
        let distance = ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

        // Use system double-click interval and distance threshold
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
    /// Returns true if the event was consumed.
    pub fn handle_scroll_event(&mut self, event: ScrollEvent) -> bool {
        let Some(view_id) = self.node_at(event.x, event.y) else {
            return false;
        };

        if let Some(result) = self.call_scroll_handler(view_id, &event) {
            return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
        }
        false
    }

    /// Handle a keyboard event. Dispatches to focused view.
    ///
    /// Returns true if the event was consumed.
    pub fn handle_key_event(&mut self, event: KeyEvent) -> bool {
        let Some(focused_id) = self.focused_view else {
            return false;
        };

        // Space/Enter on focused element triggers click (accessibility)
        if let KeyEvent::Down { key: Key::Space | Key::Enter, modifiers } = &event
            && let Some(bounds) = self.get_bounds(focused_id) {
                let pointer_event = PointerEvent {
                    x: bounds.x + bounds.width / 2.0,
                    y: bounds.y + bounds.height / 2.0,
                    button: 0,
                    click_count: 1,
                    pointer_type: PointerType::Mouse,
                    modifiers: *modifiers,
                };
                if let Some(result) = self.call_handler(focused_id, |h| h.on_click.as_ref(), &pointer_event)
                    && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                        return true;
                    }
            }

        // Dispatch to key handler
        match &event {
            KeyEvent::Down { .. } => {
                if let Some(result) = self.call_key_handler(focused_id, |h| h.on_key_down.as_ref(), &event) {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Up { .. } => {
                if let Some(result) = self.call_key_handler(focused_id, |h| h.on_key_up.as_ref(), &event) {
                    return matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture);
                }
            }
            KeyEvent::Char { .. } => {}
        }
        false
    }

    /// Helper to process EventResult.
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

    /// Call a pointer event handler on a view.
    fn call_handler<'a, F>(
        &'a self,
        view_id: ViewId,
        get_handler: F,
        event: &PointerEvent,
    ) -> Option<EventResult>
    where
        F: Fn(&'a crate::api::EventHandlers) -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler(event))
    }

    /// Call a scroll event handler on a view.
    fn call_scroll_handler(&self, view_id: ViewId, event: &ScrollEvent) -> Option<EventResult> {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = handlers.on_scroll.as_ref()?;
        Some(handler(event))
    }

    /// Call a key event handler on a view.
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

    // === Focus Management ===

    /// Sets keyboard focus to the specified view.
    ///
    /// Fires `on_blur` on the previously focused view and `on_focus` on the new view.
    pub fn set_focus(&mut self, view_id: Option<ViewId>) {
        if self.focused_view == view_id {
            return;
        }

        // Fire blur on old view
        if let Some(old_id) = self.focused_view {
            let _ = self.call_focus_handler(old_id, |h| h.on_blur.as_ref());
        }

        // Update focus
        self.focused_view = view_id;

        // Fire focus on new view
        if let Some(new_id) = view_id {
            let _ = self.call_focus_handler(new_id, |h| h.on_focus.as_ref());
        }
    }

    /// Call a focus event handler on a view.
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

    /// Returns the currently hovered view, if any.
    pub fn hovered(&self) -> Option<ViewId> {
        self.hovered_view
    }

    /// Captures pointer events to a specific view (for drag operations).
    ///
    /// While captured, all pointer events go to this view regardless of position.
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
    ///
    /// The default is 500ms. On platforms with a system setting, you may want
    /// to query and set this value.
    pub fn set_double_click_interval(&mut self, interval: Duration) {
        self.double_click_interval = interval;
    }

    /// Sets the maximum distance for multi-click detection.
    ///
    /// If the pointer moves more than this distance between clicks, the click
    /// count resets to 1. The default is 4.0 logical pixels.
    pub fn set_double_click_distance(&mut self, distance: f32) {
        self.double_click_distance = distance;
    }
}

/// Recursively builds Taffy nodes from a View.
///
/// This is a free function to avoid borrow conflicts in ViewTree::build_layout_tree.
fn build_node_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
) -> NodeId {
    let taffy_style = convert_style_to_taffy(&view.style);

    let child_nodes: Vec<NodeId> = view
        .children
        .iter()
        .map(|child| build_node_recursive(child, layout, view_to_node))
        .collect();

    let node = if child_nodes.is_empty() {
        layout
            .create_node(taffy_style)
            .expect("failed to create layout node - this is a Lumina bug")
    } else {
        layout
            .create_node_with_children(taffy_style, &child_nodes)
            .expect("failed to create layout node with children - this is a Lumina bug")
    };

    view_to_node.insert(view.id(), node);
    node
}

/// Converts a Lumina Style to a Taffy Style.
fn convert_style_to_taffy(style: &crate::api::Style) -> Style {
    Style {
        display: Display::Flex,
        position: convert_position(style.position),
        inset: taffy::Rect {
            top: convert_inset(style.inset_top),
            right: convert_inset(style.inset_right),
            bottom: convert_inset(style.inset_bottom),
            left: convert_inset(style.inset_left),
        },
        size: Size {
            width: convert_dimension(style.width),
            height: convert_dimension(style.height),
        },
        min_size: Size {
            width: convert_dimension(style.min_width),
            height: convert_dimension(style.min_height),
        },
        max_size: Size {
            width: convert_dimension(style.max_width),
            height: convert_dimension(style.max_height),
        },
        flex_direction: convert_flex_direction(style.flex_direction),
        justify_content: Some(convert_justify_content(style.justify_content)),
        align_items: Some(convert_align_items(style.align_items)),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        gap: Size {
            width: LengthPercentage::length(style.gap),
            height: LengthPercentage::length(style.gap),
        },
        padding: taffy::Rect {
            top: LengthPercentage::length(style.padding[0]),
            right: LengthPercentage::length(style.padding[1]),
            bottom: LengthPercentage::length(style.padding[2]),
            left: LengthPercentage::length(style.padding[3]),
        },
        margin: taffy::Rect {
            top: LengthPercentageAuto::length(style.margin[0]),
            right: LengthPercentageAuto::length(style.margin[1]),
            bottom: LengthPercentageAuto::length(style.margin[2]),
            left: LengthPercentageAuto::length(style.margin[3]),
        },
        ..Default::default()
    }
}

fn convert_position(pos: Position) -> taffy::style::Position {
    match pos {
        Position::Relative => taffy::style::Position::Relative,
        Position::Absolute => taffy::style::Position::Absolute,
    }
}

fn convert_inset(inset: Option<f32>) -> LengthPercentageAuto {
    match inset {
        Some(px) => LengthPercentageAuto::length(px),
        None => LengthPercentageAuto::auto(),
    }
}

fn convert_dimension(dim: Dimension) -> taffy::Dimension {
    match dim {
        Dimension::Auto => taffy::Dimension::auto(),
        Dimension::Px(px) => taffy::Dimension::length(px),
        Dimension::Percent(p) => taffy::Dimension::percent(p / 100.0),
    }
}

fn convert_flex_direction(dir: FlexDirection) -> taffy::FlexDirection {
    match dir {
        FlexDirection::Row => taffy::FlexDirection::Row,
        FlexDirection::Column => taffy::FlexDirection::Column,
        FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
        FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
    }
}

fn convert_justify_content(jc: JustifyContent) -> taffy::JustifyContent {
    match jc {
        JustifyContent::Start => taffy::JustifyContent::Start,
        JustifyContent::End => taffy::JustifyContent::End,
        JustifyContent::Center => taffy::JustifyContent::Center,
        JustifyContent::SpaceBetween => taffy::JustifyContent::SpaceBetween,
        JustifyContent::SpaceAround => taffy::JustifyContent::SpaceAround,
        JustifyContent::SpaceEvenly => taffy::JustifyContent::SpaceEvenly,
    }
}

fn convert_align_items(ai: AlignItems) -> taffy::AlignItems {
    match ai {
        AlignItems::Stretch => taffy::AlignItems::Stretch,
        AlignItems::Start => taffy::AlignItems::Start,
        AlignItems::End => taffy::AlignItems::End,
        AlignItems::Center => taffy::AlignItems::Center,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_create_node_succeeds() {
        let mut layout = Layout::new();
        let style = Style::default();
        let result = layout.create_node(style);
        assert!(result.is_ok());
    }

    #[test]
    fn layout_create_node_with_children_succeeds() {
        let mut layout = Layout::new();
        let child1 = layout.create_node(Style::default()).unwrap();
        let child2 = layout.create_node(Style::default()).unwrap();
        let parent = layout.create_node_with_children(Style::default(), &[child1, child2]);
        assert!(parent.is_ok());
    }

    #[test]
    fn layout_set_style_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style::default()).unwrap();
        let result = layout.set_style(node, Style::default());
        assert!(result.is_ok());
    }

    #[test]
    fn layout_compute_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style::default()).unwrap();
        let result = layout.compute(
            node,
            Size {
                width: AvailableSpace::Definite(800.0),
                height: AvailableSpace::Definite(600.0),
            },
        );
        assert!(result.is_ok());
    }

    #[test]
    fn layout_get_layout_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style::default()).unwrap();
        layout
            .compute(
                node,
                Size {
                    width: AvailableSpace::Definite(800.0),
                    height: AvailableSpace::Definite(600.0),
                },
            )
            .unwrap();
        let result = layout.get_layout(node);
        assert!(result.is_ok());
    }

    #[test]
    fn layout_error_display() {
        let error = LayoutError::NodeNotFound(NodeId::new(42));
        let msg = format!("{}", error);
        assert!(msg.contains("Node not found"));
    }

    #[test]
    fn view_tree_compute_layout_succeeds() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        let result = tree.compute_layout(800.0, 600.0);
        assert!(result.is_ok());
    }

    #[test]
    fn view_tree_generate_quads_empty_view() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        // Empty view with no background should generate no quads
        assert!(quads.is_empty());
    }

    #[test]
    fn view_tree_generate_quads_with_background() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        // View with visible background should generate a quad
        assert_eq!(quads.len(), 1);
    }

    // === Rect tests ===

    #[test]
    fn rect_new_and_fields() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(rect.x, 10.0);
        assert_eq!(rect.y, 20.0);
        assert_eq!(rect.width, 100.0);
        assert_eq!(rect.height, 50.0);
    }

    #[test]
    fn rect_default() {
        let rect = Rect::default();
        assert_eq!(rect.x, 0.0);
        assert_eq!(rect.y, 0.0);
        assert_eq!(rect.width, 0.0);
        assert_eq!(rect.height, 0.0);
    }

    #[test]
    fn rect_contains_point_inside() {
        let rect = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert!(rect.contains(50.0, 30.0)); // Center
        assert!(rect.contains(10.0, 10.0)); // Top-left (inclusive)
        assert!(rect.contains(109.9, 59.9)); // Just inside bottom-right
    }

    #[test]
    fn rect_contains_point_outside() {
        let rect = Rect::new(10.0, 10.0, 100.0, 50.0);
        assert!(!rect.contains(0.0, 0.0)); // Above and left
        assert!(!rect.contains(110.0, 60.0)); // At bottom-right (exclusive)
        assert!(!rect.contains(50.0, 0.0)); // Above
        assert!(!rect.contains(50.0, 100.0)); // Below
    }

    #[test]
    fn rect_right_and_bottom() {
        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(rect.right(), 110.0);
        assert_eq!(rect.bottom(), 70.0);
    }

    // === Hit Testing tests ===

    #[test]
    fn view_tree_node_at_returns_none_outside_bounds() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Point outside the view
        assert!(tree.node_at(200.0, 200.0).is_none());
    }

    #[test]
    fn view_tree_node_at_returns_view_inside_bounds() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Point inside the view
        assert_eq!(tree.node_at(50.0, 50.0), Some(view_id));
    }

    #[test]
    fn view_tree_node_at_returns_deepest_child() {
        use crate::api::Color;

        let child = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s.width = Dimension::Px(50.0);
            s.height = Dimension::Px(50.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s.width = Dimension::Px(100.0);
                s.height = Dimension::Px(100.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Point inside child should return child (deepest)
        assert_eq!(tree.node_at(25.0, 25.0), Some(child_id));
    }

    #[test]
    fn view_tree_get_bounds_returns_correct_rect() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(50.0);
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(view_id);
        assert!(bounds.is_some());
        let bounds = bounds.unwrap();
        assert_eq!(bounds.width, 100.0);
        assert_eq!(bounds.height, 50.0);
    }

    #[test]
    fn view_tree_get_bounds_returns_none_for_unknown_id() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Create a different view and get its ID (not in tree)
        let other_view = View::new();
        assert!(tree.get_bounds(other_view.id()).is_none());
    }

    #[test]
    fn view_tree_get_padding_returns_values() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s.padding = [10.0, 20.0, 30.0, 40.0];
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let padding = tree.get_padding(view_id);
        assert_eq!(padding, Some([10.0, 20.0, 30.0, 40.0]));
    }

    #[test]
    fn view_tree_get_margin_returns_values() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s.margin = [5.0, 10.0, 15.0, 20.0];
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let margin = tree.get_margin(view_id);
        assert_eq!(margin, Some([5.0, 10.0, 15.0, 20.0]));
    }

    // === Absolute Positioning Tests ===

    #[test]
    fn absolute_position_with_top_left() {
        use crate::api::Color;

        // Create a parent container and an absolutely positioned child
        let child = View::new().with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Some(20.0);
            s.inset_left = Some(30.0);
            s.width = Dimension::Px(50.0);
            s.height = Dimension::Px(40.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id).unwrap();
        // Absolute child should be positioned at (30, 20) relative to parent
        assert_eq!(bounds.x, 30.0);
        assert_eq!(bounds.y, 20.0);
        assert_eq!(bounds.width, 50.0);
        assert_eq!(bounds.height, 40.0);
    }

    #[test]
    fn absolute_position_with_top_right() {
        use crate::api::Color;

        let child = View::new().with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Some(10.0);
            s.inset_right = Some(15.0);
            s.width = Dimension::Px(60.0);
            s.height = Dimension::Px(30.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id).unwrap();
        // Absolute child should be positioned at x = 200 - 60 - 15 = 125
        assert_eq!(bounds.x, 125.0);
        assert_eq!(bounds.y, 10.0);
        assert_eq!(bounds.width, 60.0);
        assert_eq!(bounds.height, 30.0);
    }

    #[test]
    fn absolute_position_does_not_affect_sibling_layout() {
        use crate::api::Color;

        // Create an absolutely positioned element and a normal element
        let absolute_child = View::new().with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_top = Some(0.0);
            s.inset_left = Some(0.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });

        let normal_child = View::new().with_style(|mut s| {
            s.width = Dimension::Px(50.0);
            s.height = Dimension::Px(50.0);
            s.background = Color::from_rgba(0.0, 0.0, 1.0, 1.0);
            s
        });
        let normal_child_id = normal_child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(absolute_child)
            .child(normal_child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Normal child should be at (0, 0) as if the absolute child doesn't exist
        let bounds = tree.get_bounds(normal_child_id).unwrap();
        assert_eq!(bounds.x, 0.0);
        assert_eq!(bounds.y, 0.0);
    }

    #[test]
    fn absolute_position_with_bottom_right() {
        use crate::api::Color;

        let child = View::new().with_style(|mut s| {
            s.position = Position::Absolute;
            s.inset_bottom = Some(10.0);
            s.inset_right = Some(10.0);
            s.width = Dimension::Px(40.0);
            s.height = Dimension::Px(40.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id).unwrap();
        // Should be at bottom-right corner: x = 200 - 40 - 10 = 150, y = 200 - 40 - 10 = 150
        assert_eq!(bounds.x, 150.0);
        assert_eq!(bounds.y, 150.0);
    }

    #[test]
    fn relative_position_is_default() {
        use crate::api::Color;

        // Default position should be Relative
        // With Relative, insets do shift the element (like CSS position: relative)
        let child = View::new().with_style(|mut s| {
            // No position set (defaults to Relative)
            s.width = Dimension::Px(50.0);
            s.height = Dimension::Px(50.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id).unwrap();
        // With default Relative positioning and no insets, child is at normal position
        assert_eq!(bounds.x, 0.0);
        assert_eq!(bounds.y, 0.0);
    }

    #[test]
    fn relative_position_with_insets_shifts_element() {
        use crate::api::Color;

        // Relative position with insets shifts the element from its normal position
        // (like CSS position: relative with top/left)
        let child = View::new().with_style(|mut s| {
            s.position = Position::Relative;
            s.inset_top = Some(25.0);
            s.inset_left = Some(35.0);
            s.width = Dimension::Px(50.0);
            s.height = Dimension::Px(50.0);
            s.background = Color::from_rgba(0.0, 1.0, 0.0, 1.0);
            s
        });
        let child_id = child.id();

        let parent = View::new()
            .with_style(|mut s| {
                s.width = Dimension::Px(200.0);
                s.height = Dimension::Px(200.0);
                s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id).unwrap();
        // Element is shifted by inset values from its normal position
        assert_eq!(bounds.x, 35.0);
        assert_eq!(bounds.y, 25.0);
    }

    // === Computed Padding/Margin Tests ===

    #[test]
    fn get_computed_padding_returns_taffy_values() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(200.0);
            s.height = Dimension::Px(100.0);
            s.padding = [10.0, 20.0, 30.0, 40.0]; // top, right, bottom, left
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let computed = tree.get_computed_padding(view_id);
        assert!(computed.is_some());
        let computed = computed.unwrap();
        // Taffy should resolve the padding values
        assert_eq!(computed[0], 10.0); // top
        assert_eq!(computed[1], 20.0); // right
        assert_eq!(computed[2], 30.0); // bottom
        assert_eq!(computed[3], 40.0); // left
    }

    #[test]
    fn get_computed_margin_returns_taffy_values() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s.margin = [5.0, 10.0, 15.0, 20.0]; // top, right, bottom, left
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let computed = tree.get_computed_margin(view_id);
        assert!(computed.is_some());
        let computed = computed.unwrap();
        // Taffy should resolve the margin values
        assert_eq!(computed[0], 5.0); // top
        assert_eq!(computed[1], 10.0); // right
        assert_eq!(computed[2], 15.0); // bottom
        assert_eq!(computed[3], 20.0); // left
    }

    #[test]
    fn get_computed_padding_returns_none_for_unknown_view() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Create a different view not in the tree
        let other_view = View::new();
        assert!(tree.get_computed_padding(other_view.id()).is_none());
    }

    #[test]
    fn get_computed_margin_returns_none_for_unknown_view() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Create a different view not in the tree
        let other_view = View::new();
        assert!(tree.get_computed_margin(other_view.id()).is_none());
    }

    #[test]
    fn computed_values_match_style_for_fixed_values() {
        use crate::api::Color;

        // When using fixed px values, computed should match style input
        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s.padding = [8.0, 16.0, 8.0, 16.0];
            s.margin = [4.0, 8.0, 4.0, 8.0];
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        let style_padding = tree.get_padding(view_id).unwrap();
        let computed_padding = tree.get_computed_padding(view_id).unwrap();
        assert_eq!(style_padding, computed_padding);

        let style_margin = tree.get_margin(view_id).unwrap();
        let computed_margin = tree.get_computed_margin(view_id).unwrap();
        assert_eq!(style_margin, computed_margin);
    }

    // === FocusState Tests ===

    #[test]
    fn focus_state_default_is_none() {
        let focus = FocusState::default();
        assert!(focus.focused().is_none());
    }

    #[test]
    fn focus_state_new_is_none() {
        let focus = FocusState::new();
        assert!(focus.focused().is_none());
    }

    #[test]
    fn focus_state_set_and_get() {
        let mut focus = FocusState::new();
        let view = View::new();
        let id = view.id();

        focus.set_focus(Some(id));
        assert_eq!(focus.focused(), Some(id));
    }

    #[test]
    fn focus_state_has_focus() {
        let mut focus = FocusState::new();
        let view1 = View::new();
        let view2 = View::new();
        let id1 = view1.id();
        let id2 = view2.id();

        focus.set_focus(Some(id1));
        assert!(focus.has_focus(id1));
        assert!(!focus.has_focus(id2));
    }

    #[test]
    fn focus_state_clear() {
        let mut focus = FocusState::new();
        let view = View::new();
        let id = view.id();

        focus.set_focus(Some(id));
        focus.clear();
        assert!(focus.focused().is_none());
    }

    // === Vec2 Hit-Testing Tests ===

    #[test]
    fn view_tree_node_at_pos_returns_view() {
        use crate::api::Color;
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let view_id = view.id();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Point inside the view
        let result = tree.node_at_pos(Vec2::new(50.0, 50.0));
        assert_eq!(result, Some(view_id));
    }

    #[test]
    fn view_tree_node_at_pos_returns_none_outside() {
        use crate::api::Color;
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Point outside the view
        let result = tree.node_at_pos(Vec2::new(200.0, 200.0));
        assert!(result.is_none());
    }

    #[test]
    fn view_tree_is_point_over_ui_true() {
        use crate::api::Color;
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(tree.is_point_over_ui(Vec2::new(50.0, 50.0)));
    }

    #[test]
    fn view_tree_is_point_over_ui_false() {
        use crate::api::Color;
        use glam::Vec2;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(!tree.is_point_over_ui(Vec2::new(200.0, 200.0)));
    }
}
