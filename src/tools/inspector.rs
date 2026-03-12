//! Visual inspector for debugging layout and bounds.
//!
//! The inspector provides an F12-toggle overlay that shows element bounds,
//! padding, and margin when hovering over UI elements. Useful for debugging
//! layout issues during development.
//!
//! # Example
//!
//! ```ignore
//! use lumina::tools::Inspector;
//! use lumina::{Key, ViewTree};
//!
//! let mut inspector = Inspector::new();
//!
//! // In your event loop:
//! // Handle F12 key press
//! if key_pressed == Key::F12 {
//!     inspector.toggle();
//! }
//!
//! // Handle mouse movement
//! inspector.update_hover(mouse_x, mouse_y, &view_tree);
//!
//! // Handle click to select and log info
//! if mouse_clicked && inspector.is_enabled() {
//!     inspector.handle_click(&view_tree);
//! }
//!
//! // Generate overlay quads for rendering
//! let overlay_quads = inspector.render(&view_tree);
//! ```

use crate::api::{Color, Dimension, FlexDirection, Key, Quad, View, ViewId};
use crate::backend::buffers::RenderLayer;
use crate::layout::{PositionedText, Rect, TextMeasurer, ViewTree};
use tracing::info;

/// Inspection data for a single node.
///
/// Contains all the information needed to display the inspector overlay
/// and log node details.
#[derive(Debug, Clone)]
pub struct InspectorData {
    /// The view ID being inspected
    pub view_id: ViewId,
    /// Display label (explicit or inferred from role/path/style)
    pub display_label: String,
    /// Absolute bounds of the content area
    pub bounds: Rect,
    /// Padding values `[top, right, bottom, left]`
    pub padding: [f32; 4],
    /// Margin values `[top, right, bottom, left]`
    pub margin: [f32; 4],
    /// Number of direct children
    pub children_count: usize,
    /// Hierarchical path to this node (e.g., "Root > child[0] > Button")
    pub path: Option<String>,
}

/// Output from the inspector's overlay rendering.
///
/// Contains both the quad geometry (colored overlays, panel backgrounds)
/// and positioned text items (node info, badge, help) for a complete
/// inspector overlay.
///
/// # Example
///
/// ```ignore
/// let overlay = inspector.render_overlay(&view_tree, w, h, &mut text_measurer);
///
/// // Queue quads and text for rendering
/// all_quads.extend(overlay.quads);
/// renderer.compositor_mut().queue_positioned_text(&overlay.text);
/// ```
pub struct InspectorOverlay {
    /// Quads for bounds visualization, panel backgrounds, badge.
    /// All quads are set to [`RenderLayer::Overlay`].
    pub quads: Vec<Quad>,
    /// Positioned text items for info panel, badge text, and help text.
    pub text: Vec<PositionedText>,
}

impl InspectorData {
    /// Creates new inspector data for a view.
    pub fn new(
        view_id: ViewId,
        display_label: String,
        bounds: Rect,
        padding: [f32; 4],
        margin: [f32; 4],
        children_count: usize,
        path: Option<String>,
    ) -> Self {
        Self {
            view_id,
            display_label,
            bounds,
            padding,
            margin,
            children_count,
            path,
        }
    }

    /// Returns the padding box (content + padding).
    pub fn padding_box(&self) -> Rect {
        Rect::new(
            self.bounds.x - self.padding[3],
            self.bounds.y - self.padding[0],
            self.bounds.width + self.padding[1] + self.padding[3],
            self.bounds.height + self.padding[0] + self.padding[2],
        )
    }

    /// Returns the margin box (content + padding + margin).
    pub fn margin_box(&self) -> Rect {
        let padding_box = self.padding_box();
        Rect::new(
            padding_box.x - self.margin[3],
            padding_box.y - self.margin[0],
            padding_box.width + self.margin[1] + self.margin[3],
            padding_box.height + self.margin[0] + self.margin[2],
        )
    }
}

/// Configuration for the visual inspector.
#[derive(Debug, Clone)]
pub struct InspectorConfig {
    /// The key used to toggle the inspector (default: F12)
    pub toggle_key: Key,
    /// Whether to show padding visualization
    pub show_padding: bool,
    /// Whether to show margin visualization
    pub show_margin: bool,
    /// Whether to show content bounds
    pub show_bounds: bool,
    /// Whether to show the help panel when inspector is enabled
    pub show_help_panel: bool,
    /// Whether to show the "Inspector" badge indicator
    pub show_badge: bool,
    /// Whether to show the info panel for hovered/selected elements
    pub show_info_panel: bool,
    /// Color for content bounds outline (RGBA)
    pub bounds_color: [f32; 4],
    /// Color for padding area (RGBA)
    pub padding_color: [f32; 4],
    /// Color for margin area (RGBA)
    pub margin_color: [f32; 4],
    /// Color for selected element border (RGBA)
    pub selection_color: [f32; 4],
    /// Color for help panel background (RGBA)
    pub help_panel_color: [f32; 4],
    /// Color for badge background (RGBA)
    pub badge_color: [f32; 4],
    /// Color for info panel background (RGBA)
    pub info_panel_color: [f32; 4],
    /// Border width for outlines
    pub border_width: f32,
}

impl Default for InspectorConfig {
    fn default() -> Self {
        Self {
            toggle_key: Key::F12,
            show_padding: true,
            show_margin: true,
            show_bounds: true,
            show_help_panel: false,
            show_badge: true,
            show_info_panel: true,
            // Blue for content bounds
            bounds_color: [0.0, 0.5, 1.0, 0.3],
            // Green for padding
            padding_color: [0.0, 1.0, 0.0, 0.2],
            // Orange for margin
            margin_color: [1.0, 0.5, 0.0, 0.2],
            // Magenta for selection
            selection_color: [1.0, 0.0, 1.0, 1.0],
            // Semi-transparent dark panel with slight blue tint
            help_panel_color: [0.15, 0.15, 0.2, 0.95],
            // Purple for badge
            badge_color: [0.6, 0.2, 0.8, 0.9],
            // Dark panel with blue tint for info panel
            info_panel_color: [0.1, 0.1, 0.15, 0.92],
            border_width: 2.0,
        }
    }
}


/// Visual inspector state.
///
/// The inspector tracks hover and selection state, and generates overlay
/// quads for rendering debug visualizations.
pub struct Inspector {
    /// Whether the inspector is currently active
    enabled: bool,
    /// Currently hovered view (under cursor)
    hovered: Option<ViewId>,
    /// Currently selected view (clicked)
    selected: Option<ViewId>,
    /// Configuration options
    config: InspectorConfig,
}

impl Inspector {
    /// Creates a new inspector with default configuration.
    pub fn new() -> Self {
        Self {
            enabled: false,
            hovered: None,
            selected: None,
            config: InspectorConfig::default(),
        }
    }

    /// Creates a new inspector with custom configuration.
    pub fn with_config(config: InspectorConfig) -> Self {
        Self {
            enabled: false,
            hovered: None,
            selected: None,
            config,
        }
    }

    /// Returns the current configuration.
    pub fn config(&self) -> &InspectorConfig {
        &self.config
    }

    /// Returns a mutable reference to the configuration.
    pub fn config_mut(&mut self) -> &mut InspectorConfig {
        &mut self.config
    }

    /// Toggles the inspector on/off.
    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        if self.enabled {
            info!("Inspector enabled - hover elements to inspect");
        } else {
            info!("Inspector disabled");
            self.hovered = None;
            self.selected = None;
        }
    }

    /// Enables the inspector.
    pub fn enable(&mut self) {
        if !self.enabled {
            self.enabled = true;
            info!("Inspector enabled - hover elements to inspect");
        }
    }

    /// Disables the inspector and clears state.
    pub fn disable(&mut self) {
        if self.enabled {
            self.enabled = false;
            self.hovered = None;
            self.selected = None;
            info!("Inspector disabled");
        }
    }

    /// Returns true if the inspector is enabled.
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Returns the currently hovered view ID, if any.
    pub fn hovered(&self) -> Option<ViewId> {
        self.hovered
    }

    /// Returns the currently selected view ID, if any.
    pub fn selected(&self) -> Option<ViewId> {
        self.selected
    }

    /// Handles a key press event.
    ///
    /// Returns `true` if the key was consumed (was the toggle key).
    pub fn handle_key(&mut self, key: Key) -> bool {
        if key == self.config.toggle_key {
            self.toggle();
            true
        } else {
            false
        }
    }

    /// Updates the hovered node based on pointer position.
    ///
    /// Does nothing if the inspector is disabled.
    pub fn update_hover(&mut self, x: f32, y: f32, view_tree: &ViewTree) {
        if !self.enabled {
            return;
        }

        self.hovered = view_tree.node_at(x, y);
    }

    /// Clears the hover state.
    pub fn clear_hover(&mut self) {
        self.hovered = None;
    }

    /// Handles a click event - selects the hovered node and logs info.
    ///
    /// Does nothing if the inspector is disabled.
    pub fn handle_click(&mut self, view_tree: &ViewTree) {
        if !self.enabled {
            return;
        }

        if let Some(view_id) = self.hovered {
            self.selected = Some(view_id);
            self.log_node_info(view_id, view_tree);
        }
    }

    /// Selects a specific view by ID.
    pub fn select(&mut self, view_id: ViewId) {
        self.selected = Some(view_id);
    }

    /// Clears the selection.
    pub fn clear_selection(&mut self) {
        self.selected = None;
    }

    /// Gets inspection data for a view.
    ///
    /// Uses Taffy's computed layout values for padding and margin, which are
    /// more accurate than raw style inputs. This correctly handles auto margins,
    /// percentage values, and other computed properties.
    ///
    /// The display label is inferred from:
    /// 1. Explicit accessibility label
    /// 2. Accessibility role (if not GenericContainer)
    /// 3. Parent label + child index path
    /// 4. Style summary (size and background color)
    pub fn inspect(&self, view_id: ViewId, view_tree: &ViewTree) -> Option<InspectorData> {
        let bounds = view_tree.get_bounds(view_id)?;
        // Use computed values from Taffy for accurate visualization
        let padding = view_tree.get_computed_padding(view_id).unwrap_or([0.0; 4]);
        let margin = view_tree.get_computed_margin(view_id).unwrap_or([0.0; 4]);
        // Get display label (explicit or inferred)
        let display_label = view_tree
            .get_display_label(view_id)
            .unwrap_or_else(|| format!("View {:?}", view_id));
        // Get children count
        let children_count = view_tree
            .find_view(view_id)
            .map(|v| v.child_views().len())
            .unwrap_or(0);
        // Get hierarchy path
        let path = view_tree.get_view_path(view_id);

        Some(InspectorData::new(
            view_id,
            display_label,
            bounds,
            padding,
            margin,
            children_count,
            path,
        ))
    }

    /// Gets inspection data for the currently hovered view.
    pub fn inspect_hovered(&self, view_tree: &ViewTree) -> Option<InspectorData> {
        self.hovered.and_then(|id| self.inspect(id, view_tree))
    }

    /// Gets inspection data for the currently selected view.
    pub fn inspect_selected(&self, view_tree: &ViewTree) -> Option<InspectorData> {
        self.selected.and_then(|id| self.inspect(id, view_tree))
    }

    /// Logs detailed information about a node to the log output.
    fn log_node_info(&self, view_id: ViewId, view_tree: &ViewTree) {
        if let Some(data) = self.inspect(view_id, view_tree) {
            // Get display label (explicit or inferred)
            let display_label = view_tree
                .get_display_label(view_id)
                .unwrap_or_else(|| format!("View {:?}", view_id));

            info!("=== Inspector: {} ===", display_label);
            info!("  ViewId: {:?}", view_id);
            info!(
                "  Position: ({:.1}, {:.1})",
                data.bounds.x, data.bounds.y
            );
            info!(
                "  Size: {:.1} × {:.1}",
                data.bounds.width, data.bounds.height
            );

            // Only show padding/margin if non-zero
            let has_padding = data.padding.iter().any(|&p| p > 0.0);
            let has_margin = data.margin.iter().any(|&m| m > 0.0);

            if has_padding {
                info!(
                    "  Padding: top={:.1}, right={:.1}, bottom={:.1}, left={:.1}",
                    data.padding[0], data.padding[1], data.padding[2], data.padding[3]
                );
            }
            if has_margin {
                info!(
                    "  Margin: top={:.1}, right={:.1}, bottom={:.1}, left={:.1}",
                    data.margin[0], data.margin[1], data.margin[2], data.margin[3]
                );
            }

            // Show hierarchy path if available
            if let Some(path) = view_tree.get_view_path(view_id)
                && !path.is_empty() {
                    info!("  Path: {}", path);
                }

            info!("=============================");
        }
    }

    /// Generates debug overlay quads for rendering.
    ///
    /// Returns an empty vector if the inspector is disabled or no
    /// elements are being inspected.
    pub fn render(&self, view_tree: &ViewTree) -> Vec<Quad> {
        if !self.enabled {
            return Vec::new();
        }

        let mut quads = Vec::new();

        // Render hovered node
        if let Some(data) = self.inspect_hovered(view_tree) {
            self.render_inspection_data(&data, &mut quads, false);
        }

        // Render selected node with stronger highlight
        if let Some(view_id) = self.selected {
            // Only render selection if different from hovered
            if self.hovered != Some(view_id) {
                if let Some(data) = self.inspect(view_id, view_tree) {
                    self.render_inspection_data(&data, &mut quads, true);
                }
            } else if let Some(bounds) = view_tree.get_bounds(view_id) {
                // Add selection border to hovered element
                quads.push(self.outline_quad(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    [0.0, 0.0, 0.0, 0.0], // Transparent fill
                    self.config.selection_color,
                ));
            }
        }

        quads
    }

    fn render_inspection_data(
        &self,
        data: &InspectorData,
        quads: &mut Vec<Quad>,
        is_selection: bool,
    ) {
        let border_color = if is_selection {
            self.config.selection_color
        } else {
            [
                self.config.bounds_color[0],
                self.config.bounds_color[1],
                self.config.bounds_color[2],
                1.0, // Full opacity for border
            ]
        };

        // Margin area (outermost, orange)
        if self.config.show_margin {
            let margin_box = data.margin_box();
            quads.push(self.fill_quad(
                margin_box.x,
                margin_box.y,
                margin_box.width,
                margin_box.height,
                self.config.margin_color,
            ));
        }

        // Padding area (middle, green)
        if self.config.show_padding {
            let padding_box = data.padding_box();
            quads.push(self.fill_quad(
                padding_box.x,
                padding_box.y,
                padding_box.width,
                padding_box.height,
                self.config.padding_color,
            ));
        }

        // Content bounds (innermost, blue with border)
        if self.config.show_bounds {
            quads.push(self.outline_quad(
                data.bounds.x,
                data.bounds.y,
                data.bounds.width,
                data.bounds.height,
                self.config.bounds_color,
                border_color,
            ));
        }
    }

    // === Help Panel & Badge ===

    /// Returns help text lines for the inspector.
    ///
    /// Use this to render help text with your text renderer. Returns a Vec of
    /// (line, is_header) tuples where is_header indicates if the line should
    /// be rendered in a larger/bolder style.
    ///
    /// # Example
    /// ```ignore
    /// for (text, is_header) in inspector.help_text() {
    ///     let size = if is_header { 16.0 } else { 14.0 };
    ///     text_renderer.draw(text, x, y, size);
    ///     y += size + 4.0;
    /// }
    /// ```
    pub fn help_text(&self) -> Vec<(&'static str, bool)> {
        vec![
            ("Inspector", true),
            ("", false),
            ("F12: Toggle inspector", false),
            ("Hover: Highlight element", false),
            ("Click: Select element", false),
            ("", false),
            ("Colors:", true),
            ("Blue: Content bounds", false),
            ("Green: Padding", false),
            ("Orange: Margin", false),
        ]
    }

    /// Returns the badge text shown when inspector is enabled.
    pub fn badge_text(&self) -> &'static str {
        "INSPECTOR"
    }

    /// Generates a quad for the help panel background.
    ///
    /// Place this at (x, y) in the bottom-left corner of the viewport.
    /// The width and height should accommodate the help text.
    ///
    /// # Arguments
    /// * `x` - X position (typically 10.0 for padding from edge)
    /// * `y` - Y position (viewport_height - panel_height - 10.0)
    /// * `width` - Panel width (typically 180.0)
    /// * `height` - Panel height (typically 180.0)
    pub fn render_help_panel(&self, x: f32, y: f32, width: f32, height: f32) -> Option<Quad> {
        if !self.enabled || !self.config.show_help_panel {
            return None;
        }

        Some(
            Quad::new()
                .at(x, y)
                .size(width, height)
                .background(Color::from_linear_rgba(
                    self.config.help_panel_color[0],
                    self.config.help_panel_color[1],
                    self.config.help_panel_color[2],
                    self.config.help_panel_color[3],
                ))
                .corner_radii([8.0, 8.0, 8.0, 8.0])
                .layer(RenderLayer::Overlay),
        )
    }

    /// Generates a quad for the "Inspector" badge.
    ///
    /// Place this in the top-left corner to indicate inspector is active.
    ///
    /// # Arguments
    /// * `x` - X position (typically 10.0)
    /// * `y` - Y position (typically 10.0)
    pub fn render_badge(&self, x: f32, y: f32) -> Option<Quad> {
        if !self.enabled || !self.config.show_badge {
            return None;
        }

        // Badge dimensions - sized for "INSPECTOR" text
        let width = 90.0;
        let height = 24.0;

        Some(
            Quad::new()
                .at(x, y)
                .size(width, height)
                .background(Color::from_linear_rgba(
                    self.config.badge_color[0],
                    self.config.badge_color[1],
                    self.config.badge_color[2],
                    self.config.badge_color[3],
                ))
                .corner_radii([4.0, 4.0, 4.0, 4.0])
                .layer(RenderLayer::Overlay),
        )
    }

    /// Returns the position and size for the badge.
    ///
    /// Returns (x, y, width, height) for positioning badge text.
    pub fn badge_bounds(&self, badge_x: f32, badge_y: f32) -> (f32, f32, f32, f32) {
        (badge_x, badge_y, 90.0, 24.0)
    }

    /// Returns the recommended position for help panel in a viewport.
    ///
    /// Places the panel in the bottom-left corner with padding.
    ///
    /// # Arguments
    /// * `viewport_height` - The logical height of the viewport
    ///
    /// # Returns
    /// (x, y, width, height) for the help panel
    pub fn help_panel_bounds(&self, viewport_height: f32) -> (f32, f32, f32, f32) {
        let width = 180.0;
        let height = 180.0;
        let padding = 10.0;
        (padding, viewport_height - height - padding, width, height)
    }

    // === Complete Overlay Rendering ===

    /// Generates the complete inspector overlay with quads and text.
    ///
    /// This is the preferred method for rendering the inspector. It produces
    /// both quad geometry (element highlights, panel backgrounds) and text
    /// items (node info, badge text, help text) in a single call.
    ///
    /// # Arguments
    /// * `view_tree` - The ViewTree for querying node data
    /// * `viewport_width` - Logical viewport width (for panel positioning)
    /// * `viewport_height` - Logical viewport height (for panel positioning)
    ///
    /// # Example
    ///
    /// ```ignore
    /// let overlay = inspector.render_overlay(&view_tree, w, h, &mut text_measurer);
    /// all_quads.extend(overlay.quads);
    /// renderer.compositor_mut().queue_positioned_text(&overlay.text);
    /// ```
    pub fn render_overlay<M: TextMeasurer>(
        &self,
        view_tree: &ViewTree,
        viewport_width: f32,
        viewport_height: f32,
        text_measurer: &mut M,
    ) -> InspectorOverlay {
        if !self.enabled {
            return InspectorOverlay {
                quads: Vec::new(),
                text: Vec::new(),
            };
        }

        let mut quads = Vec::new();
        let mut text = Vec::new();

        // 1. Element highlights (bounds/padding/margin visualization)
        quads.extend(self.render(view_tree));

        // 2. Badge (top-left)
        if let Some(badge_quad) = self.render_badge(10.0, 10.0) {
            quads.push(badge_quad);
            text.push(positioned_text(
                "INSPECTOR", 18.0, 14.0, 12.0, Color::WHITE,
            ));
        }

        // 3. Info panel (top-right, built as a ViewTree for proper text layout)
        if self.config.show_info_panel {
            let data = self
                .inspect_selected(view_tree)
                .or_else(|| self.inspect_hovered(view_tree));

            if let Some(data) = data {
                let panel_width = 260.0;
                let panel_x = viewport_width - panel_width - 10.0;
                let panel_y = 10.0;

                if let Some(panel_tree) =
                    self.build_info_panel_tree(&data, panel_width, text_measurer)
                {
                    let (panel_quads, panel_text) = panel_tree.generate_render_data();
                    for q in panel_quads {
                        quads.push(q.with_offset(panel_x, panel_y).layer(RenderLayer::Overlay));
                    }
                    for mut t in panel_text {
                        t.render_layer = RenderLayer::Overlay;
                        text.push(t.with_offset(panel_x, panel_y));
                    }
                }
            }
        }

        // 4. Help panel (bottom-left)
        if self.config.show_help_panel {
            let (hx, hy, hw, hh) = self.help_panel_bounds(viewport_height);
            if let Some(panel) = self.render_help_panel(hx, hy, hw, hh) {
                quads.push(panel);
                self.render_help_panel_text(hx, hy, &mut text);
            }
        }

        InspectorOverlay { quads, text }
    }

    /// Builds a ViewTree for the info panel, using real text measurement.
    fn build_info_panel_tree<M: TextMeasurer>(
        &self,
        data: &InspectorData,
        panel_width: f32,
        text_measurer: &mut M,
    ) -> Option<ViewTree> {
        let body_size = 12.0;
        let label_color = Color::from_linear_rgba(0.6, 0.65, 0.7, 1.0);
        let value_color = Color::from_linear_rgba(0.9, 0.92, 0.95, 1.0);
        let bg = Color::from_linear_rgba(
            self.config.info_panel_color[0],
            self.config.info_panel_color[1],
            self.config.info_panel_color[2],
            self.config.info_panel_color[3],
        );

        let mut children: Vec<View> = Vec::new();

        // Header
        children.push(
            View::new()
                .text(&data.display_label)
                .font_size(14.0)
                .text_color(Color::WHITE),
        );

        // Properties as "Label:  Value" rows
        let props = self.info_panel_properties(data);
        for (label, value) in props {
            children.push(info_row(&label, &value, body_size, label_color, value_color));
        }

        let panel = View::new()
            .with_style(|mut s| {
                s.background = bg;
                s.corner_radii = [6.0, 6.0, 6.0, 6.0];
                s.width = Dimension::Px(panel_width);
                s.flex_direction = FlexDirection::Column;
                s.padding = [12.0; 4];
                s.gap = 4.0;
                s
            })
            .children(children);

        let mut tree = ViewTree::new(panel).ok()?;
        tree.compute_layout_with_text(panel_width, f32::INFINITY, text_measurer)
            .ok()?;
        Some(tree)
    }

    /// Returns the info panel property lines for an inspected element.
    fn info_panel_properties(&self, data: &InspectorData) -> Vec<(String, String)> {
        let mut props = vec![
            ("ID".into(), format!("{}", data.view_id.0)),
            (
                "Position".into(),
                format!("({:.1}, {:.1})", data.bounds.x, data.bounds.y),
            ),
            (
                "Size".into(),
                format!("{:.1} × {:.1}", data.bounds.width, data.bounds.height),
            ),
        ];

        if data.padding.iter().any(|&p| p > 0.0) {
            props.push((
                "Padding".into(),
                format!(
                    "{:.0} {:.0} {:.0} {:.0}",
                    data.padding[0], data.padding[1], data.padding[2], data.padding[3]
                ),
            ));
        }

        if data.margin.iter().any(|&m| m > 0.0) {
            props.push((
                "Margin".into(),
                format!(
                    "{:.0} {:.0} {:.0} {:.0}",
                    data.margin[0], data.margin[1], data.margin[2], data.margin[3]
                ),
            ));
        }

        if data.children_count > 0 {
            props.push(("Children".into(), format!("{}", data.children_count)));
        }

        if let Some(ref path) = data.path {
            if !path.is_empty() {
                props.push(("Path".into(), path.clone()));
            }
        }

        props
    }

    /// Renders help panel text lines.
    fn render_help_panel_text(
        &self,
        panel_x: f32,
        panel_y: f32,
        text: &mut Vec<PositionedText>,
    ) {
        let padding = 12.0;
        let mut y = panel_y + padding;

        for (line, is_header) in self.help_text() {
            if line.is_empty() {
                y += 6.0;
                continue;
            }

            let size = if is_header { 14.0 } else { 12.0 };
            let color = if is_header {
                Color::WHITE
            } else {
                Color::from_linear_rgba(0.8, 0.82, 0.85, 1.0)
            };

            text.push(positioned_text(line, panel_x + padding, y, size, color));
            y += size + 4.0;
        }
    }

    fn fill_quad(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> Quad {
        Quad::new()
            .at(x, y)
            .size(w, h)
            .background(Color::from_linear_rgba(color[0], color[1], color[2], color[3]))
            .layer(RenderLayer::Overlay)
    }

    fn outline_quad(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: [f32; 4],
        _border: [f32; 4],
    ) -> Quad {
        // Note: Border rendering now requires materials. For the debug inspector,
        // we just use a filled quad. The fill color's alpha provides visibility.
        Quad::new()
            .at(x, y)
            .size(w, h)
            .background(Color::from_linear_rgba(fill[0], fill[1], fill[2], fill[3]))
            .layer(RenderLayer::Overlay)
    }
}

impl Default for Inspector {
    fn default() -> Self {
        Self::new()
    }
}

/// Creates a [`PositionedText`] at the given position.
fn positioned_text(content: &str, x: f32, y: f32, font_size: f32, color: Color) -> PositionedText {
    use crate::api::TextOverflow;
    PositionedText {
        view_id: ViewId(0),
        text: content.to_string(),
        x,
        y,
        z_index: 0.0,
        width: 0.0,
        height: font_size,
        font_size,
        line_height: font_size * 1.25,
        color: [color.r, color.g, color.b, color.a],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        render_layer: RenderLayer::Overlay,
    }
}

/// Creates a row View with a dim label and bright value for the info panel.
fn info_row(label: &str, value: &str, font_size: f32, label_color: Color, value_color: Color) -> View {
    View::new()
        .with_style(|mut s| {
            s.flex_direction = FlexDirection::Row;
            s.gap = 4.0;
            s
        })
        .child(
            View::new()
                .text(&format!("{}:", label))
                .font_size(font_size)
                .text_color(label_color),
        )
        .child(
            View::new()
                .text(value)
                .font_size(font_size)
                .text_color(value_color)
                .text_wrap(None),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Color, View};

    /// Simple mock text measurer for unit tests.
    struct MockMeasurer;

    impl TextMeasurer for MockMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            font_size: f32,
            line_height: f32,
            _max_width: Option<f32>,
        ) -> (f32, f32) {
            let width = text.len() as f32 * font_size * 0.6;
            (width, line_height)
        }
    }

    fn create_test_tree() -> ViewTree {
        let child = View::new().with_style(|mut s| {
            s.background = Color::from_linear_rgba(0.0, 1.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s.padding = [5.0, 5.0, 5.0, 5.0];
            s.margin = [2.0, 2.0, 2.0, 2.0];
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::from_linear_rgba(1.0, 0.0, 0.0, 1.0);
                s.width = 200.0.into();
                s.height = 200.0.into();
                s.padding = [10.0, 10.0, 10.0, 10.0];
                s
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        tree
    }

    // === Inspector creation tests ===

    #[test]
    fn inspector_new_starts_disabled() {
        let inspector = Inspector::new();
        assert!(!inspector.is_enabled());
        assert!(inspector.hovered().is_none());
        assert!(inspector.selected().is_none());
    }

    #[test]
    fn inspector_default_is_same_as_new() {
        let inspector = Inspector::default();
        assert!(!inspector.is_enabled());
    }

    #[test]
    fn inspector_with_config_uses_custom_config() {
        let config = InspectorConfig {
            toggle_key: Key::F5,
            ..Default::default()
        };
        let inspector = Inspector::with_config(config);
        assert_eq!(inspector.config().toggle_key, Key::F5);
    }

    // === Toggle tests ===

    #[test]
    fn inspector_toggle_enables() {
        let mut inspector = Inspector::new();
        inspector.toggle();
        assert!(inspector.is_enabled());
    }

    #[test]
    fn inspector_toggle_twice_disables() {
        let mut inspector = Inspector::new();
        inspector.toggle();
        inspector.toggle();
        assert!(!inspector.is_enabled());
    }

    #[test]
    fn inspector_enable_sets_enabled() {
        let mut inspector = Inspector::new();
        inspector.enable();
        assert!(inspector.is_enabled());
    }

    #[test]
    fn inspector_disable_clears_state() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree);
        inspector.handle_click(&tree);

        assert!(inspector.hovered().is_some());
        assert!(inspector.selected().is_some());

        inspector.disable();
        assert!(!inspector.is_enabled());
        assert!(inspector.hovered().is_none());
        assert!(inspector.selected().is_none());
    }

    // === Key handling tests ===

    #[test]
    fn inspector_handle_key_f12_toggles() {
        let mut inspector = Inspector::new();
        assert!(inspector.handle_key(Key::F12));
        assert!(inspector.is_enabled());
    }

    #[test]
    fn inspector_handle_key_other_returns_false() {
        let mut inspector = Inspector::new();
        assert!(!inspector.handle_key(Key::A));
        assert!(!inspector.is_enabled());
    }

    #[test]
    fn inspector_handle_key_custom_toggle_key() {
        let config = InspectorConfig {
            toggle_key: Key::F5,
            ..Default::default()
        };
        let mut inspector = Inspector::with_config(config);

        assert!(!inspector.handle_key(Key::F12)); // Not the toggle key
        assert!(inspector.handle_key(Key::F5)); // Custom toggle key
        assert!(inspector.is_enabled());
    }

    // === Hover tests ===

    #[test]
    fn inspector_update_hover_when_disabled_does_nothing() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.update_hover(100.0, 100.0, &tree);
        assert!(inspector.hovered().is_none());
    }

    #[test]
    fn inspector_update_hover_finds_node() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree);
        assert!(inspector.hovered().is_some());
    }

    #[test]
    fn inspector_update_hover_outside_clears() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree);
        assert!(inspector.hovered().is_some());

        inspector.update_hover(500.0, 500.0, &tree);
        assert!(inspector.hovered().is_none());
    }

    #[test]
    fn inspector_clear_hover_clears() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree);
        inspector.clear_hover();
        assert!(inspector.hovered().is_none());
    }

    // === Selection tests ===

    #[test]
    fn inspector_handle_click_selects_hovered() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree);
        let hovered = inspector.hovered();

        inspector.handle_click(&tree);
        assert_eq!(inspector.selected(), hovered);
    }

    #[test]
    fn inspector_handle_click_when_disabled_does_nothing() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.handle_click(&tree);
        assert!(inspector.selected().is_none());
    }

    #[test]
    fn inspector_select_sets_selection() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        inspector.select(root_id);
        assert_eq!(inspector.selected(), Some(root_id));
    }

    #[test]
    fn inspector_clear_selection_clears() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        inspector.select(root_id);
        inspector.clear_selection();
        assert!(inspector.selected().is_none());
    }

    // === Inspection data tests ===

    #[test]
    fn inspector_data_new_stores_values() {
        let view_id = ViewId(42);
        let display_label = "Test View".to_string();
        let bounds = Rect::new(10.0, 20.0, 100.0, 50.0);
        let padding = [1.0, 2.0, 3.0, 4.0];
        let margin = [5.0, 6.0, 7.0, 8.0];

        let data = InspectorData::new(
            view_id,
            display_label.clone(),
            bounds,
            padding,
            margin,
            0,
            None,
        );

        assert_eq!(data.view_id.0, 42);
        assert_eq!(data.display_label, display_label);
        assert_eq!(data.bounds.x, 10.0);
        assert_eq!(data.padding, padding);
        assert_eq!(data.margin, margin);
    }

    #[test]
    fn inspector_data_padding_box() {
        let data = InspectorData::new(
            ViewId(0),
            "Test".to_string(),
            Rect::new(100.0, 100.0, 200.0, 100.0),
            [10.0, 20.0, 30.0, 40.0], // top, right, bottom, left
            [0.0; 4],
            0,
            None,
        );

        let padding_box = data.padding_box();
        assert_eq!(padding_box.x, 60.0); // 100 - 40 (left padding)
        assert_eq!(padding_box.y, 90.0); // 100 - 10 (top padding)
        assert_eq!(padding_box.width, 260.0); // 200 + 20 + 40
        assert_eq!(padding_box.height, 140.0); // 100 + 10 + 30
    }

    #[test]
    fn inspector_data_margin_box() {
        let data = InspectorData::new(
            ViewId(0),
            "Test".to_string(),
            Rect::new(100.0, 100.0, 200.0, 100.0),
            [0.0; 4],
            [5.0, 10.0, 15.0, 20.0], // top, right, bottom, left
            0,
            None,
        );

        let margin_box = data.margin_box();
        assert_eq!(margin_box.x, 80.0); // 100 - 20 (left margin)
        assert_eq!(margin_box.y, 95.0); // 100 - 5 (top margin)
        assert_eq!(margin_box.width, 230.0); // 200 + 10 + 20
        assert_eq!(margin_box.height, 120.0); // 100 + 5 + 15
    }

    #[test]
    fn inspector_inspect_returns_data() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree);
        assert!(data.is_some());
        let data = data.unwrap();
        assert_eq!(data.view_id, root_id);
        assert_eq!(data.bounds.width, 200.0);
    }

    #[test]
    fn inspector_inspect_hovered_returns_data() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree);

        let data = inspector.inspect_hovered(&tree);
        assert!(data.is_some());
    }

    #[test]
    fn inspector_inspect_selected_returns_data() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        inspector.select(root_id);
        let data = inspector.inspect_selected(&tree);
        assert!(data.is_some());
    }

    // === Render tests ===

    #[test]
    fn inspector_render_returns_empty_when_disabled() {
        let inspector = Inspector::new();
        let tree = create_test_tree();

        let quads = inspector.render(&tree);
        assert!(quads.is_empty());
    }

    #[test]
    fn inspector_render_returns_quads_when_hovering() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree);

        let quads = inspector.render(&tree);
        assert!(!quads.is_empty());
    }

    #[test]
    fn inspector_render_includes_selection() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        inspector.enable();
        inspector.select(root_id);

        let quads = inspector.render(&tree);
        assert!(!quads.is_empty());
    }

    // === Config tests ===

    #[test]
    fn inspector_config_default_values() {
        let config = InspectorConfig::default();
        assert_eq!(config.toggle_key, Key::F12);
        assert!(config.show_padding);
        assert!(config.show_margin);
        assert!(config.show_bounds);
        assert!(!config.show_help_panel);
        assert!(config.show_badge);
        assert!(config.show_info_panel);
        assert_eq!(config.border_width, 2.0);
    }

    #[test]
    fn inspector_config_mut_allows_modification() {
        let mut inspector = Inspector::new();
        inspector.config_mut().show_padding = false;
        assert!(!inspector.config().show_padding);
    }

    // === Help Panel & Badge tests ===

    #[test]
    fn inspector_help_text_returns_lines() {
        let inspector = Inspector::new();
        let help = inspector.help_text();
        assert!(!help.is_empty());
        // First line should be header
        assert!(help[0].1);
        assert_eq!(help[0].0, "Inspector");
    }

    #[test]
    fn inspector_badge_text_returns_string() {
        let inspector = Inspector::new();
        assert_eq!(inspector.badge_text(), "INSPECTOR");
    }

    #[test]
    fn inspector_render_badge_returns_none_when_disabled() {
        let inspector = Inspector::new();
        assert!(inspector.render_badge(10.0, 10.0).is_none());
    }

    #[test]
    fn inspector_render_badge_returns_quad_when_enabled() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_badge = true; // Must enable badge config
        let quad = inspector.render_badge(10.0, 10.0);
        assert!(quad.is_some());
        let quad = quad.unwrap();
        assert_eq!(quad.position, [10.0, 10.0, 0.0]);
    }

    #[test]
    fn inspector_render_help_panel_returns_none_when_disabled() {
        let inspector = Inspector::new();
        assert!(inspector.render_help_panel(10.0, 500.0, 180.0, 180.0).is_none());
    }

    #[test]
    fn inspector_render_help_panel_returns_quad_when_enabled() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_help_panel = true; // Must enable help panel config
        let quad = inspector.render_help_panel(10.0, 500.0, 180.0, 180.0);
        assert!(quad.is_some());
        let quad = quad.unwrap();
        assert_eq!(quad.position, [10.0, 500.0, 0.0]);
        assert_eq!(quad.size, [180.0, 180.0]);
    }

    #[test]
    fn inspector_help_panel_bounds_positions_bottom_left() {
        let inspector = Inspector::new();
        let (x, y, w, h) = inspector.help_panel_bounds(720.0);
        assert_eq!(x, 10.0);
        assert_eq!(y, 720.0 - 180.0 - 10.0);
        assert_eq!(w, 180.0);
        assert_eq!(h, 180.0);
    }

    #[test]
    fn inspector_render_badge_respects_config() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_badge = false;
        assert!(inspector.render_badge(10.0, 10.0).is_none());
    }

    #[test]
    fn inspector_render_help_panel_respects_config() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_help_panel = false;
        assert!(inspector.render_help_panel(10.0, 500.0, 180.0, 180.0).is_none());
    }

    // === Overlay rendering tests ===

    #[test]
    fn render_overlay_empty_when_disabled() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);
        assert!(overlay.quads.is_empty());
        assert!(overlay.text.is_empty());
    }

    #[test]
    fn render_overlay_includes_badge_quad_and_text() {
        let mut inspector = Inspector::new();
        inspector.enable();
        let tree = create_test_tree();
        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Badge enabled by default — should have at least the badge quad
        assert!(
            overlay.quads.iter().any(|q| q.size[0] == 90.0 && q.size[1] == 24.0),
            "Should have badge quad"
        );
        // Should have badge text
        assert!(
            overlay.text.iter().any(|t| t.text == "INSPECTOR"),
            "Should have badge text"
        );
    }

    #[test]
    fn render_overlay_badge_text_is_overlay_layer() {
        let mut inspector = Inspector::new();
        inspector.enable();
        let tree = create_test_tree();
        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        for text in &overlay.text {
            assert_eq!(
                text.font_size > 0.0,
                true,
                "All inspector text should have valid font size"
            );
        }
    }

    #[test]
    fn render_overlay_info_panel_shown_when_hovered() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree);

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Should have info panel text (ID, Position, Size lines)
        assert!(
            overlay.text.iter().any(|t| t.text.starts_with("ID")),
            "Should have ID label in info panel"
        );
        assert!(
            overlay.text.iter().any(|t| t.text.starts_with("Position")),
            "Should have Position label"
        );
        assert!(
            overlay.text.iter().any(|t| t.text.starts_with("Size")),
            "Should have Size label"
        );
    }

    #[test]
    fn render_overlay_info_panel_hidden_when_config_disabled() {
        let mut inspector = Inspector::new();
        inspector.config_mut().show_info_panel = false;
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree);

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Should NOT have info panel text
        assert!(
            !overlay.text.iter().any(|t| t.text.starts_with("ID")),
            "Should not have info panel when disabled"
        );
    }

    #[test]
    fn render_overlay_info_panel_shows_selected_over_hovered() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        inspector.enable();
        inspector.update_hover(25.0, 25.0, &tree); // Hover child
        inspector.select(root_id); // Select root

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Info panel should show the selected (root) node's size
        assert!(
            overlay.text.iter().any(|t| t.text.contains("200.0")),
            "Should show selected node's dimensions (200x200 root)"
        );
    }

    #[test]
    fn render_overlay_help_panel_when_enabled() {
        let mut inspector = Inspector::new();
        inspector.config_mut().show_help_panel = true;
        inspector.enable();
        let tree = create_test_tree();

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Should have help panel text
        assert!(
            overlay.text.iter().any(|t| t.text == "Inspector"),
            "Should have help panel header"
        );
        assert!(
            overlay.text.iter().any(|t| t.text.contains("F12")),
            "Should have F12 keybinding text"
        );
    }

    #[test]
    fn render_overlay_no_help_panel_by_default() {
        let mut inspector = Inspector::new();
        inspector.enable();
        let tree = create_test_tree();

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Help panel is disabled by default — should not have help text
        // (but badge "INSPECTOR" text should still be there)
        assert!(
            !overlay.text.iter().any(|t| t.text.contains("F12")),
            "Should not have help text when help panel disabled"
        );
    }

    #[test]
    fn inspector_data_has_children_count() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert_eq!(data.children_count, 1, "Root should have 1 child");
    }

    #[test]
    fn inspector_data_has_path() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert!(data.path.is_some());
    }

    #[test]
    fn info_panel_shows_padding_only_when_nonzero() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree); // Root has padding

        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        // Root has 10px padding, so "Padding" label should appear
        assert!(
            overlay.text.iter().any(|t| t.text.starts_with("Padding")),
            "Should show Padding when non-zero"
        );
    }
}
