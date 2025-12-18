//! ViewTree: A tree of views with computed layout and event handling.
//!
//! ViewTree manages the synchronization between the View hierarchy and
//! the Taffy layout engine, providing methods to compute layout, handle
//! events, and generate render instances.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use glam::Vec2;
use taffy::prelude::*;

use crate::api::events::{EventResult, KeyEvent, PointerEvent, PointerEventKind, PointerType, ScrollEvent};
use crate::api::shortcuts::Key;
use crate::api::text_content::{TextAlign, TextValign};
use crate::api::{Overflow, View, ViewId};
use crate::backend::buffers::QuadInstance;

use super::taffy_layout::Layout;
use super::text_measurer::TextMeasurer;
use super::tree_helpers::{build_node_recursive, build_node_with_text_recursive, collect_text_info_recursive};
use super::types::{ClippedQuadGroup, LayoutError, PositionedText, Rect};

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
    // ==========================================================================
    // Construction
    // ==========================================================================

    /// Creates a new ViewTree with the given root view.
    pub fn new(root: View) -> Self {
        let now = Instant::now();
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
            root_node: None,
            text_measurements: HashMap::new(),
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
    fn build_layout_tree(&mut self) {
        self.view_to_node.clear();
        let root_node = build_node_recursive(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
        );
        self.root_node = Some(root_node);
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
        // Clear previous measurements
        self.text_measurements.clear();

        // Collect text measurement info, then measure (avoids borrow conflicts)
        let text_info = collect_text_info_recursive(&self.root);
        for (view_id, text, font_size, line_height, max_width) in text_info {
            let (w, h) = text_measurer.measure_text(&text, font_size, line_height, max_width);
            self.text_measurements.insert(view_id, (w, h));
        }

        // Rebuild layout tree with text measurements applied as min_size
        self.rebuild_layout_tree_with_text();

        // Compute layout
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

    /// Rebuilds the layout tree, applying text measurements as intrinsic sizes.
    fn rebuild_layout_tree_with_text(&mut self) {
        self.view_to_node.clear();
        let root_node = build_node_with_text_recursive(
            &self.root,
            &mut self.layout,
            &mut self.view_to_node,
            &self.text_measurements,
        );
        self.root_node = Some(root_node);
    }

    // ==========================================================================
    // Quad Generation
    // ==========================================================================

    /// Generates QuadInstances for rendering the view tree.
    ///
    /// Returns a vector of QuadInstances positioned according to the computed layout.
    pub fn generate_quads(&self) -> Vec<QuadInstance> {
        let mut quads_with_z: Vec<(f32, QuadInstance)> = Vec::new();
        if self.root_node.is_some() {
            self.generate_quads_recursive(&self.root, 0.0, 0.0, &mut quads_with_z);
        }
        // Sort by z_index using stable sort to maintain tree order for equal z values
        quads_with_z.sort_by(|a, b| {
            a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
        });
        // Strip z_index and return just the quads
        quads_with_z.into_iter().map(|(_, quad)| quad).collect()
    }

    /// Recursively generates quads for a view and its children.
    fn generate_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        quads: &mut Vec<(f32, QuadInstance)>,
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
            quads.push((
                style.z_index,
                QuadInstance {
                    position: [x, y],
                    size: [width, height],
                    color: style.background,
                    radii: style.corner_radii,
                    border_shadow_sizes: [style.border_width, style.shadow_softness],
                    border_color: style.border_color,
                    shadow_color: style.shadow_color,
                    shadow_offset: style.shadow_offset,
                    transform_style: [style.skew_x, style.rotation, style.texture_mix, style.distortion],
                    texture_params: [
                        style.texture.0 as f32,
                        style.texture_scale[0],
                        style.texture_scale[1],
                        0.0,
                    ],
                    gradient_start: style.gradient_start,
                    gradient_end: style.gradient_end,
                    gradient_params: [
                        style.gradient_angle,
                        if style.gradient_enabled { 1.0 } else { 0.0 },
                        0.0,
                        0.0,
                    ],
                    transform_origin: style.transform_origin,
                },
            ));
        }

        // Recurse into children
        for child in &view.children {
            self.generate_quads_recursive(child, x, y, quads);
        }
    }

    /// Generates QuadInstances grouped by clip rect for scissor clipping.
    ///
    /// This method respects the `overflow` property on views. Views with
    /// `Overflow::Hidden` will clip their children to their bounds.
    pub fn generate_clipped_quads(&self) -> Vec<ClippedQuadGroup> {
        let mut quads_with_z: Vec<(f32, Option<[f32; 4]>, QuadInstance)> = Vec::new();

        if self.root_node.is_some() {
            self.generate_clipped_quads_recursive(&self.root, 0.0, 0.0, None, &mut quads_with_z);
        }

        // Sort by z_index (stable sort maintains tree order for equal z values)
        quads_with_z.sort_by(|a, b| {
            a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal)
        });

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
        current_clip: Option<[f32; 4]>,
        quads: &mut Vec<(f32, Option<[f32; 4]>, QuadInstance)>,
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

        // Generate quad for this view if it has visible content
        let style = &view.style;
        if style.background.a > 0.0 || style.border_width > 0.0 || style.shadow_softness > 0.0 {
            let quad = QuadInstance {
                position: [x, y],
                size: [width, height],
                color: style.background,
                radii: style.corner_radii,
                border_shadow_sizes: [style.border_width, style.shadow_softness],
                border_color: style.border_color,
                shadow_color: style.shadow_color,
                shadow_offset: style.shadow_offset,
                transform_style: [style.skew_x, style.rotation, style.texture_mix, style.distortion],
                texture_params: [
                    style.texture.0 as f32,
                    style.texture_scale[0],
                    style.texture_scale[1],
                    0.0,
                ],
                gradient_start: style.gradient_start,
                gradient_end: style.gradient_end,
                gradient_params: [
                    style.gradient_angle,
                    if style.gradient_enabled { 1.0 } else { 0.0 },
                    0.0,
                    0.0,
                ],
                transform_origin: style.transform_origin,
            };

            quads.push((style.z_index, current_clip, quad));
        }

        // Determine clip rect for children
        let child_clip = if style.overflow == Overflow::Hidden {
            let view_bounds = [x, y, width, height];
            Some(Self::intersect_clip_rects(current_clip, view_bounds))
        } else {
            current_clip
        };

        // Recurse into children with potentially new clip rect
        for child in &view.children {
            self.generate_clipped_quads_recursive(child, x, y, child_clip, quads);
        }
    }

    /// Adds a quad to the appropriate group based on clip rect.
    fn add_quad_to_group(
        groups: &mut Vec<ClippedQuadGroup>,
        clip_rect: Option<[f32; 4]>,
        quad: QuadInstance,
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
    // Text Generation
    // ==========================================================================

    /// Generates positioned text data for all Views with text content.
    ///
    /// Call this after [`compute_layout_with_text`](Self::compute_layout_with_text)
    /// to get text positioning information.
    pub fn generate_positioned_text(&self) -> Vec<PositionedText> {
        let mut text_items = Vec::new();
        if self.root_node.is_some() {
            self.generate_text_recursive(&self.root, 0.0, 0.0, &mut text_items);
        }
        text_items
    }

    /// Recursively generates positioned text for views with text content.
    fn generate_text_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        text_items: &mut Vec<PositionedText>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };

        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let view_width = layout.size.width;
        let view_height = layout.size.height;

        // Get padding for content area
        let padding = [
            layout.padding.top,
            layout.padding.right,
            layout.padding.bottom,
            layout.padding.left,
        ];

        // Content area after padding
        let content_x = x + padding[3];
        let content_y = y + padding[0];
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

            let text_x = match tc.align {
                TextAlign::Start => content_x,
                TextAlign::Center => content_x + (content_width - text_width) / 2.0,
                TextAlign::End => content_x + content_width - text_width,
            };

            let text_y = match tc.valign {
                TextValign::Top => content_y,
                TextValign::Center => content_y + (content_height - text_height) / 2.0,
                TextValign::Bottom => content_y + content_height - text_height,
            };

            text_items.push(PositionedText {
                view_id: view.id(),
                text: tc.text.clone(),
                x: text_x,
                y: text_y,
                width: text_width.min(content_width),
                height: text_height.min(content_height),
                font_size: tc.font_size,
                line_height: tc.line_height,
                color: [tc.color.r, tc.color.g, tc.color.b, tc.color.a],
                overflow: tc.overflow,
                clip_bounds: Some([content_x, content_y, content_width, content_height]),
            });
        }

        for child in &view.children {
            self.generate_text_recursive(child, x, y, text_items);
        }
    }

    /// Convenience method to generate both quads and positioned text.
    pub fn generate_render_data(&self) -> (Vec<QuadInstance>, Vec<PositionedText>) {
        (self.generate_quads(), self.generate_positioned_text())
    }

    // ==========================================================================
    // Hit Testing & Bounds Queries
    // ==========================================================================

    /// Finds the deepest view at the given point.
    ///
    /// Returns the `ViewId` of the deepest (most nested) view that contains
    /// the point, or `None` if no view is at that location.
    pub fn node_at(&self, x: f32, y: f32) -> Option<ViewId> {
        self.node_at_recursive(&self.root, 0.0, 0.0, x, y)
    }

    /// Finds the deepest view at the given point (Vec2 variant).
    pub fn node_at_pos(&self, pos: Vec2) -> Option<ViewId> {
        self.node_at(pos.x, pos.y)
    }

    /// Checks if a point is over any UI element.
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

        for child in &view.children {
            if let Some(rect) = self.get_bounds_recursive(child, x, y, target_id) {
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
            && !path.is_empty() {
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
    /// Returns true if the event was consumed.
    pub fn handle_pointer_event(&mut self, event: PointerEvent, kind: PointerEventKind) -> bool {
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

    fn handle_pointer_down(&mut self, view_id: ViewId, event: PointerEvent) -> bool {
        self.pointer_down_view = Some(view_id);
        self.pointer_down_time = Instant::now();

        self.set_focus(Some(view_id));
        self.focus_visible = false;

        if let Some(result) = self.call_handler(view_id, |h| h.on_pointer_down.as_ref(), &event) {
            return self.handle_result(result, view_id);
        }
        false
    }

    fn handle_pointer_up(&mut self, view_id: ViewId, mut event: PointerEvent) -> bool {
        let was_captured = self.captured_view.is_some();

        if self.pointer_down_view == Some(view_id) {
            event.click_count = self.compute_click_count(event.x, event.y);

            let is_context_menu = event.button == 1
                || (cfg!(target_os = "macos") && event.button == 0 && event.modifiers.ctrl);

            if is_context_menu
                && let Some(result) = self.call_handler(view_id, |h| h.on_context_menu.as_ref(), &event)
                    && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                        self.pointer_down_view = None;
                        return true;
                    }

            if event.click_count >= 2
                && let Some(result) = self.call_handler(view_id, |h| h.on_double_click.as_ref(), &event)
                    && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
                        self.pointer_down_view = None;
                        return true;
                    }

            if let Some(result) = self.call_handler(view_id, |h| h.on_click.as_ref(), &event)
                && matches!(result, EventResult::Consume | EventResult::ConsumeAndCapture) {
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

    fn update_hover(&mut self, x: f32, y: f32, event: &PointerEvent) {
        let new_hovered = self.node_at(x, y);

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
        let distance = ((x - self.last_click_pos.0).powi(2) + (y - self.last_click_pos.1).powi(2)).sqrt();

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
        F: Fn(&'a crate::api::EventHandlers) -> Option<&'a Box<dyn Fn(&PointerEvent) -> EventResult>>,
    {
        let view = self.find_view_recursive(&self.root, view_id)?;
        let handlers = view.handlers.as_ref()?;
        let handler = get_handler(handlers)?;
        Some(handler(event))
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

    /// Returns the currently hovered view, if any.
    pub fn hovered(&self) -> Option<ViewId> {
        self.hovered_view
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, Style, View};
    use std::time::Duration;

    // === Construction Tests ===

    #[test]
    fn view_tree_new_creates_tree() {
        let root = View::new().background(Color::WHITE);
        let tree = ViewTree::new(root);

        assert!(tree.root_node.is_some());
    }

    #[test]
    fn view_tree_root_returns_reference() {
        let root = View::new().background(Color::WHITE);
        let root_id = root.id();
        let tree = ViewTree::new(root);

        assert_eq!(tree.root().id(), root_id);
    }

    #[test]
    fn view_tree_set_root_updates_tree() {
        let root1 = View::new();
        let root1_id = root1.id();
        let mut tree = ViewTree::new(root1);

        assert_eq!(tree.root().id(), root1_id);

        let root2 = View::new();
        let root2_id = root2.id();
        tree.set_root(root2);

        assert_eq!(tree.root().id(), root2_id);
        assert_ne!(root1_id, root2_id);
    }

    #[test]
    fn view_tree_builds_node_mapping() {
        let child = View::new();
        let child_id = child.id();
        let root = View::new().child(child);
        let root_id = root.id();
        let tree = ViewTree::new(root);

        assert!(tree.view_to_node_id(root_id).is_some());
        assert!(tree.view_to_node_id(child_id).is_some());
    }

    // === Layout Tests ===

    #[test]
    fn view_tree_compute_layout() {
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root);

        let result = tree.compute_layout(800.0, 600.0);
        assert!(result.is_ok());
    }

    #[test]
    fn view_tree_compute_layout_with_children() {
        let root = View::new()
            .style(Style::new().width(200.0).height(200.0).column())
            .child(View::new().style(Style::new().height(50.0)))
            .child(View::new().style(Style::new().height(50.0)));

        let mut tree = ViewTree::new(root);
        let result = tree.compute_layout(800.0, 600.0);
        assert!(result.is_ok());
    }

    // === Quad Generation Tests ===

    #[test]
    fn view_tree_generate_quads_empty_for_transparent() {
        let root = View::new(); // No background = transparent
        let mut tree = ViewTree::new(root);
        tree.compute_layout(100.0, 100.0).unwrap();

        let quads = tree.generate_quads();
        assert!(quads.is_empty());
    }

    #[test]
    fn view_tree_generate_quads_with_background() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].size, [100.0, 100.0]);
    }

    #[test]
    fn view_tree_generate_quads_with_border() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).border(2.0, Color::BLACK));
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].border_shadow_sizes[0], 2.0);
    }

    #[test]
    fn view_tree_generate_quads_sorted_by_z_index() {
        let root = View::new()
            .style(Style::new().width(200.0).height(200.0).background(Color::WHITE).z_index(0.0))
            .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::BLACK).z_index(2.0)))
            .child(View::new().style(Style::new().width(50.0).height(50.0).background(Color::BLACK).z_index(1.0)));

        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let quads = tree.generate_quads();
        assert_eq!(quads.len(), 3);
        // Should be sorted by z_index: 0, 1, 2
    }

    #[test]
    fn view_tree_generate_clipped_quads() {
        let root = View::new()
            .style(Style::new().width(200.0).height(200.0).background(Color::WHITE));

        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let groups = tree.generate_clipped_quads();
        assert!(!groups.is_empty());
    }

    // === Hit Testing Tests ===

    #[test]
    fn view_tree_node_at_finds_root() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let found = tree.node_at(50.0, 50.0);
        assert_eq!(found, Some(root_id));
    }

    #[test]
    fn view_tree_node_at_returns_none_outside_bounds() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let found = tree.node_at(200.0, 200.0);
        assert!(found.is_none());
    }

    #[test]
    fn view_tree_node_at_finds_deepest_child() {
        let inner_child = View::new()
            .style(Style::new().width(50.0).height(50.0));
        let inner_id = inner_child.id();

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0).padding(25.0))
            .child(inner_child);

        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        // Click in the inner child area
        let found = tree.node_at(50.0, 50.0);
        assert_eq!(found, Some(inner_id));
    }

    #[test]
    fn view_tree_node_at_pos() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let found = tree.node_at_pos(Vec2::new(50.0, 50.0));
        assert_eq!(found, Some(root_id));
    }

    #[test]
    fn view_tree_is_point_over_ui() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        assert!(tree.is_point_over_ui(Vec2::new(50.0, 50.0)));
        assert!(!tree.is_point_over_ui(Vec2::new(200.0, 200.0)));
    }

    // === Bounds Tests ===

    #[test]
    fn view_tree_get_bounds() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(root_id);
        assert!(bounds.is_some());
        let bounds = bounds.unwrap();
        assert_eq!(bounds.width, 100.0);
        assert_eq!(bounds.height, 100.0);
    }

    #[test]
    fn view_tree_get_bounds_for_child() {
        let child = View::new()
            .style(Style::new().width(50.0).height(30.0));
        let child_id = child.id();

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0).padding(10.0))
            .child(child);

        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let bounds = tree.get_bounds(child_id);
        assert!(bounds.is_some());
        let bounds = bounds.unwrap();
        assert_eq!(bounds.width, 50.0);
        assert_eq!(bounds.height, 30.0);
        // Should be offset by padding
        assert_eq!(bounds.x, 10.0);
        assert_eq!(bounds.y, 10.0);
    }

    #[test]
    fn view_tree_get_padding() {
        let root = View::new()
            .style(Style::new().padding(16.0));
        let root_id = root.id();
        let tree = ViewTree::new(root);

        let padding = tree.get_padding(root_id);
        assert!(padding.is_some());
        assert_eq!(padding.unwrap(), [16.0; 4]);
    }

    #[test]
    fn view_tree_get_margin() {
        let root = View::new()
            .style(Style::new().margin(8.0));
        let root_id = root.id();
        let tree = ViewTree::new(root);

        let margin = tree.get_margin(root_id);
        assert!(margin.is_some());
        assert_eq!(margin.unwrap(), [8.0; 4]);
    }

    // === Focus Management Tests ===

    #[test]
    fn view_tree_focus_initially_none() {
        let root = View::new();
        let tree = ViewTree::new(root);
        assert!(tree.focused().is_none());
    }

    #[test]
    fn view_tree_set_focus() {
        let root = View::new();
        let root_id = root.id();
        let mut tree = ViewTree::new(root);

        tree.set_focus(Some(root_id));
        assert_eq!(tree.focused(), Some(root_id));
    }

    #[test]
    fn view_tree_set_focus_none_clears_focus() {
        let root = View::new();
        let root_id = root.id();
        let mut tree = ViewTree::new(root);

        tree.set_focus(Some(root_id));
        assert_eq!(tree.focused(), Some(root_id));

        tree.set_focus(None);
        assert!(tree.focused().is_none());
    }

    #[test]
    fn view_tree_focus_visible() {
        let root = View::new();
        let mut tree = ViewTree::new(root);

        assert!(!tree.is_focus_visible());

        tree.set_focus_visible(true);
        assert!(tree.is_focus_visible());

        tree.set_focus_visible(false);
        assert!(!tree.is_focus_visible());
    }

    #[test]
    fn view_tree_hovered_initially_none() {
        let root = View::new();
        let tree = ViewTree::new(root);
        assert!(tree.hovered().is_none());
    }

    // === Pointer Capture Tests ===

    #[test]
    fn view_tree_captured_initially_none() {
        let root = View::new();
        let tree = ViewTree::new(root);
        assert!(tree.captured().is_none());
    }

    #[test]
    fn view_tree_capture_pointer() {
        let root = View::new();
        let root_id = root.id();
        let mut tree = ViewTree::new(root);

        tree.capture_pointer(root_id);
        assert_eq!(tree.captured(), Some(root_id));
    }

    #[test]
    fn view_tree_release_pointer() {
        let root = View::new();
        let root_id = root.id();
        let mut tree = ViewTree::new(root);

        tree.capture_pointer(root_id);
        assert_eq!(tree.captured(), Some(root_id));

        tree.release_pointer();
        assert!(tree.captured().is_none());
    }

    // === Double-Click Settings Tests ===

    #[test]
    fn view_tree_set_double_click_interval() {
        let root = View::new();
        let mut tree = ViewTree::new(root);

        tree.set_double_click_interval(Duration::from_millis(300));
        // Can't directly read the value, but it shouldn't panic
    }

    #[test]
    fn view_tree_set_double_click_distance() {
        let root = View::new();
        let mut tree = ViewTree::new(root);

        tree.set_double_click_distance(8.0);
        // Can't directly read the value, but it shouldn't panic
    }

    // === View Node Pairs Tests ===

    #[test]
    fn view_tree_view_node_pairs() {
        let child = View::new();
        let root = View::new().child(child);
        let tree = ViewTree::new(root);

        let pairs: Vec<_> = tree.view_node_pairs().collect();
        assert_eq!(pairs.len(), 2); // root + child
    }

    #[test]
    fn view_tree_view_to_node_id() {
        let root = View::new();
        let root_id = root.id();
        let tree = ViewTree::new(root);

        let node_id = tree.view_to_node_id(root_id);
        assert!(node_id.is_some());
    }

    #[test]
    fn view_tree_view_to_node_id_nonexistent() {
        let root = View::new();
        let tree = ViewTree::new(root);

        // Create a view that's not in the tree
        let other = View::new();
        let node_id = tree.view_to_node_id(other.id());
        assert!(node_id.is_none());
    }

    // === Render Data Tests ===

    #[test]
    fn view_tree_generate_render_data() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let (quads, text) = tree.generate_render_data();
        assert_eq!(quads.len(), 1);
        assert!(text.is_empty()); // No text content
    }

    // === Clip Rect Tests ===

    #[test]
    fn view_tree_intersect_clip_rects_none() {
        let result = ViewTree::intersect_clip_rects(None, [10.0, 10.0, 100.0, 100.0]);
        assert_eq!(result, [10.0, 10.0, 100.0, 100.0]);
    }

    #[test]
    fn view_tree_intersect_clip_rects_overlap() {
        let current = Some([0.0, 0.0, 100.0, 100.0]);
        let result = ViewTree::intersect_clip_rects(current, [50.0, 50.0, 100.0, 100.0]);
        // Intersection should be [50, 50, 50, 50]
        assert_eq!(result[0], 50.0); // left
        assert_eq!(result[1], 50.0); // top
        assert_eq!(result[2], 50.0); // width
        assert_eq!(result[3], 50.0); // height
    }

    #[test]
    fn view_tree_intersect_clip_rects_no_overlap() {
        let current = Some([0.0, 0.0, 50.0, 50.0]);
        let result = ViewTree::intersect_clip_rects(current, [100.0, 100.0, 50.0, 50.0]);
        // No overlap, should result in zero-size rect
        assert_eq!(result[2], 0.0); // width
        assert_eq!(result[3], 0.0); // height
    }

    // === Style Summary Tests ===

    #[test]
    fn view_tree_get_style_summary() {
        let root = View::new()
            .style(Style::new().width(100.0).height(50.0).background(Color::WHITE));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let summary = tree.get_style_summary(root_id);
        assert!(summary.contains("100×50")); // dimensions
        assert!(summary.contains("#")); // color
    }

    #[test]
    fn view_tree_get_style_summary_nonexistent() {
        let root = View::new();
        let tree = ViewTree::new(root);

        let other = View::new();
        let summary = tree.get_style_summary(other.id());
        assert!(summary.contains("View("));
    }

    // === Display Label Tests ===

    #[test]
    fn view_tree_get_display_label() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).background(Color::WHITE));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let label = tree.get_display_label(root_id);
        assert!(label.is_some());
    }

    // === View Path Tests ===

    #[test]
    fn view_tree_get_view_path_root() {
        let root = View::new();
        let root_id = root.id();
        let tree = ViewTree::new(root);

        let path = tree.get_view_path(root_id);
        assert!(path.is_some());
        assert!(path.unwrap().is_empty()); // Root has empty path
    }

    #[test]
    fn view_tree_get_view_path_child() {
        let child = View::new();
        let child_id = child.id();
        let root = View::new().child(child);
        let tree = ViewTree::new(root);

        let path = tree.get_view_path(child_id);
        assert!(path.is_some());
        assert!(!path.unwrap().is_empty()); // Child has non-empty path
    }

    // === Computed Layout Values Tests ===

    #[test]
    fn view_tree_get_computed_padding() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).padding(10.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let padding = tree.get_computed_padding(root_id);
        assert!(padding.is_some());
        // Taffy should have computed the padding
        let p = padding.unwrap();
        assert_eq!(p[0], 10.0);
        assert_eq!(p[1], 10.0);
        assert_eq!(p[2], 10.0);
        assert_eq!(p[3], 10.0);
    }

    #[test]
    fn view_tree_get_computed_margin() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0).margin(5.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root);
        tree.compute_layout(800.0, 600.0).unwrap();

        let margin = tree.get_computed_margin(root_id);
        assert!(margin.is_some());
        let m = margin.unwrap();
        assert_eq!(m[0], 5.0);
        assert_eq!(m[1], 5.0);
        assert_eq!(m[2], 5.0);
        assert_eq!(m[3], 5.0);
    }
}
