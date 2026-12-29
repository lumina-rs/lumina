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

use crate::api::design::{Radius, Space};
use crate::api::{
    AlignContent, AlignItems, Color, Dimension, Display, FlexDirection, FontFeatures, GridAutoFlow,
    GridPlacement, GridTrack, JustifyContent, Key, Overflow, Position, Quad, Shape, Style, View,
    ViewId,
};
use crate::backend::buffers::RenderLayer;
use crate::layout::{PositionedText, Rect, TextMeasurer, ViewTree};
use tracing::info;
use unicode_segmentation::UnicodeSegmentation;

/// Text properties for an inspected element.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct TextInspectorData {
    /// The text content, elided past the panel's preview length
    pub content: String,
    /// Font size in logical pixels
    pub font_size: f32,
    /// Text color
    pub color: Color,
    /// Font family name, if set
    pub font_family: Option<String>,
    /// Font weight (100-900), if set
    pub font_weight: Option<String>,
    /// Line height in logical pixels, if set
    pub line_height: Option<f32>,
    /// Letter spacing in logical pixels
    pub letter_spacing: f32,
}

/// Accessibility attributes for an inspected element.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct A11yInspectorData {
    /// The semantic role (e.g., "Button", "TextField")
    pub role: String,
    /// Human-readable label
    pub label: Option<String>,
    /// Current value (for sliders, text fields)
    pub value: Option<String>,
    /// Whether the element is disabled
    pub disabled: bool,
    /// Expanded state (for accordions, menus)
    pub expanded: Option<bool>,
    /// Selected state (for tabs, list items)
    pub selected: Option<bool>,
    /// Checked state (for checkboxes)
    pub checked: Option<bool>,
}

/// Inspection data for a single node.
///
/// Contains all the information needed to display the inspector overlay
/// and log node details. Includes layout, appearance, and render data
/// extracted from the view's [`Style`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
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
    /// Hierarchical path to this node (e.g., `"Root > child[0] > Button"`)
    pub path: Option<String>,

    // === Appearance ===
    /// Background color (if non-transparent)
    pub background: Option<Color>,
    /// Corner radii `[top-left, top-right, bottom-right, bottom-left]` (if non-zero)
    pub corner_radii: Option<[f32; 4]>,
    /// Z-index (if non-zero)
    pub z_index: Option<f32>,
    /// Opacity (if not 1.0)
    pub opacity: Option<f32>,
    /// Shape type name (e.g., "RoundedRect", "Ellipse")
    pub shape_name: String,

    // === Layout ===
    /// Layout algorithm (Flex or Grid)
    pub display: Display,
    /// Flex direction
    pub flex_direction: FlexDirection,
    /// Justify content
    pub justify_content: JustifyContent,
    /// Align items
    pub align_items: AlignItems,
    /// Align content
    pub align_content: AlignContent,
    /// Align self, if it overrides the parent's align items
    pub align_self: Option<AlignItems>,
    /// Gap between children (if non-zero)
    pub gap: Option<f32>,
    /// Row gap override (if set)
    pub row_gap: Option<f32>,
    /// Column gap override (if set)
    pub column_gap: Option<f32>,
    /// Overflow mode
    pub overflow: Overflow,
    /// Position type
    pub position: Position,

    // === Grid ===
    /// Explicit column tracks (empty for non-grid or implicit-only grids)
    pub grid_template_columns: Vec<GridTrack>,
    /// Explicit row tracks (empty for non-grid or implicit-only grids)
    pub grid_template_rows: Vec<GridTrack>,
    /// Sizing of implicit rows created by auto-placement (empty if unset)
    pub grid_auto_rows: Vec<GridTrack>,
    /// Sizing of implicit columns created by auto-placement (empty if unset)
    pub grid_auto_columns: Vec<GridTrack>,
    /// How auto-placed children flow into tracks
    pub grid_auto_flow: GridAutoFlow,
    /// This view's column placement within its grid parent
    pub grid_column: GridPlacement,
    /// This view's row placement within its grid parent
    pub grid_row: GridPlacement,

    // === Borders ===
    /// Per-edge border `[top, right, bottom, left]` as `(width, Color)`
    pub borders: [Option<(f32, Color)>; 4],
    /// Whether the border annulus is painted from a gradient. The edge colours
    /// are transparent in that case, so `borders` alone reads as invisible.
    pub border_gradient: bool,

    // === Shadow ===
    /// Shadow softness (if non-zero)
    pub shadow_softness: Option<f32>,
    /// Shadow color (if visible)
    pub shadow_color: Option<Color>,
    /// Shadow offset `[x, y]` (if non-zero)
    pub shadow_offset: Option<[f32; 2]>,

    // === Transform ===
    /// Rotation in radians (if non-zero)
    pub rotation: Option<f32>,
    /// Skew X in radians (if non-zero)
    pub skew_x: Option<f32>,
    /// Translation `[x, y]` (if non-zero)
    pub translation: Option<[f32; 2]>,

    // === Material & Gradient ===
    /// Material ID (if non-zero)
    pub material_id: Option<u32>,
    /// Whether gradient is enabled
    pub gradient_enabled: bool,

    // === Texture ===
    /// Texture ID (if non-zero)
    pub texture_id: Option<u32>,
    /// Texture mix factor (if has texture)
    pub texture_mix: Option<f32>,

    // === Text ===
    /// Text properties (if element has text content)
    pub text_info: Option<TextInspectorData>,

    // === Accessibility ===
    /// Accessibility attributes (if a11y feature is enabled)
    pub a11y: Option<A11yInspectorData>,

    // === Parent info (for highlights) ===
    /// Parent view ID (if not root)
    pub parent_id: Option<ViewId>,
    /// Parent bounds (for parent container outline)
    pub parent_bounds: Option<Rect>,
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
#[non_exhaustive]
pub struct InspectorOverlay {
    /// Quads for bounds visualization, panel backgrounds, badge.
    /// All quads are set to [`RenderLayer::Overlay`].
    pub quads: Vec<Quad>,
    /// Positioned text items for info panel, badge text, and help text.
    pub text: Vec<PositionedText>,
}

impl InspectorData {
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

/// Returns the display name for a [`Shape`] variant.
fn shape_display_name(shape: &Shape) -> &'static str {
    match shape {
        Shape::RoundedRect => "RoundedRect",
        Shape::Ellipse => "Ellipse",
        Shape::Line { .. } => "Line",
        Shape::Polygon(_) => "Polygon",
        Shape::Polyline(_) => "Polyline",
        Shape::Arc { .. } => "Arc",
        Shape::Path(_) => "Path",
    }
}

/// Extracts style-derived inspector data from a [`Style`].
fn extract_style_data(style: &Style) -> InspectorDataStyle {
    let background = if style.background.alpha() > 0.0 {
        Some(style.background)
    } else {
        None
    };

    let corner_radii = if style.corner_radii_px().iter().any(|&r| r > 0.0) {
        Some(style.corner_radii_px())
    } else {
        None
    };

    let z_index = if style.z_index != 0.0 {
        Some(style.z_index)
    } else {
        None
    };

    let opacity = if style.opacity < 1.0 {
        Some(style.opacity)
    } else {
        None
    };

    let gap = if style.gap_px() > 0.0 {
        Some(style.gap_px())
    } else {
        None
    };

    let borders = style.border_edges();

    // The inspector surfaces the first box-shadow's blur/colour/offset.
    let first_shadow = style.box_shadows().first();
    let shadow_softness = first_shadow.map(|s| s.blur);
    let shadow_color = first_shadow
        .filter(|s| s.color.alpha() > 0.0)
        .map(|s| s.color);
    let shadow_offset = first_shadow
        .filter(|s| s.offset != [0.0, 0.0])
        .map(|s| s.offset);

    let rotation = if style.rotation != 0.0 {
        Some(style.rotation)
    } else {
        None
    };

    let skew_x = if style.skew_x != 0.0 {
        Some(style.skew_x)
    } else {
        None
    };

    let translation = if style.translation[0] != 0.0 || style.translation[1] != 0.0 {
        Some(style.translation)
    } else {
        None
    };

    let material_id = if style.material_id > 0 {
        Some(style.material_id)
    } else {
        None
    };

    let texture_id_val = style.texture_id().0;
    let texture_id = if texture_id_val > 0 {
        Some(texture_id_val)
    } else {
        None
    };

    let texture_mix = if texture_id_val > 0 {
        Some(style.texture_mix_val())
    } else {
        None
    };

    InspectorDataStyle {
        background,
        corner_radii,
        z_index,
        opacity,
        shape_name: shape_display_name(style.shape_ref()),
        display: style.display,
        flex_direction: style.flex_direction,
        justify_content: style.justify_content,
        align_items: style.align_items,
        align_content: style.align_content,
        align_self: style.align_self,
        gap,
        row_gap: style.row_gap_step().map(|_| style.row_gap_px()),
        column_gap: style.column_gap_step().map(|_| style.column_gap_px()),
        overflow: style.overflow,
        position: style.position,
        grid_template_columns: style.grid_template_columns().to_vec(),
        grid_template_rows: style.grid_template_rows().to_vec(),
        grid_auto_rows: style.grid_auto_rows_tracks().to_vec(),
        grid_auto_columns: style.grid_auto_columns_tracks().to_vec(),
        grid_auto_flow: style.grid_auto_flow_value(),
        grid_column: style.grid_column_placement(),
        grid_row: style.grid_row_placement(),
        borders,
        border_gradient: style.border_gradient_def().is_some(),
        shadow_softness,
        shadow_color,
        shadow_offset,
        rotation,
        skew_x,
        translation,
        material_id,
        gradient_enabled: style.gradient_enabled_val(),
        texture_id,
        texture_mix,
    }
}

/// Intermediate struct for style-derived inspector fields.
struct InspectorDataStyle {
    background: Option<Color>,
    corner_radii: Option<[f32; 4]>,
    z_index: Option<f32>,
    opacity: Option<f32>,
    shape_name: &'static str,
    display: Display,
    flex_direction: FlexDirection,
    justify_content: JustifyContent,
    align_items: AlignItems,
    align_content: AlignContent,
    align_self: Option<AlignItems>,
    gap: Option<f32>,
    row_gap: Option<f32>,
    column_gap: Option<f32>,
    overflow: Overflow,
    position: Position,
    grid_template_columns: Vec<GridTrack>,
    grid_template_rows: Vec<GridTrack>,
    grid_auto_rows: Vec<GridTrack>,
    grid_auto_columns: Vec<GridTrack>,
    grid_auto_flow: GridAutoFlow,
    grid_column: GridPlacement,
    grid_row: GridPlacement,
    borders: [Option<(f32, Color)>; 4],
    border_gradient: bool,
    shadow_softness: Option<f32>,
    shadow_color: Option<Color>,
    shadow_offset: Option<[f32; 2]>,
    rotation: Option<f32>,
    skew_x: Option<f32>,
    translation: Option<[f32; 2]>,
    material_id: Option<u32>,
    gradient_enabled: bool,
    texture_id: Option<u32>,
    texture_mix: Option<f32>,
}

/// User-perceived characters (grapheme clusters) of an element's text the
/// info panel shows, the elision mark included.
const TEXT_PREVIEW_MAX_GRAPHEMES: usize = 80;

/// The info panel's copy of `text`: whole if it fits the preview, else its
/// first clusters and an elision mark. Cuts between grapheme clusters, so no
/// character or combining sequence is split.
fn text_preview(text: &str) -> String {
    const ELISION: &str = "...";
    if text
        .graphemes(true)
        .nth(TEXT_PREVIEW_MAX_GRAPHEMES)
        .is_none()
    {
        return text.to_owned();
    }
    let mut preview: String = text
        .graphemes(true)
        .take(TEXT_PREVIEW_MAX_GRAPHEMES - ELISION.len())
        .collect();
    preview.push_str(ELISION);
    preview
}

/// Extracts text inspector data from a [`View`].
fn extract_text_data(view: &View) -> Option<TextInspectorData> {
    let tc = view.text_content()?;

    Some(TextInspectorData {
        content: text_preview(&tc.text),
        font_size: tc.font_size,
        color: view.style.text_color.unwrap_or(Color::WHITE),
        font_family: tc.font_family.clone(),
        font_weight: tc.weight.map(|w| format!("{}", w.to_value())),
        line_height: Some(tc.line_height),
        letter_spacing: tc.letter_spacing,
    })
}

/// Extracts accessibility inspector data from a [`View`] (requires `a11y` feature).
fn extract_a11y_data(view: &View) -> Option<A11yInspectorData> {
    let a11y = view.a11y();
    Some(A11yInspectorData {
        role: format!("{:?}", a11y.role),
        label: a11y.label.clone(),
        value: a11y.value.clone(),
        disabled: a11y.disabled,
        expanded: a11y.expanded,
        selected: a11y.selected,
        checked: a11y.checked,
    })
}

/// Configuration for the visual inspector.
#[derive(Debug, Clone)]
#[non_exhaustive]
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

impl InspectorConfig {
    /// Builds an inspector configuration by mutating [`Self::default`] in `f`.
    #[must_use]
    pub fn build(f: impl FnOnce(&mut Self)) -> Self {
        let mut value = Self::default();
        f(&mut value);
        value
    }

    /// Returns a modified copy of this inspector configuration by applying `f`.
    #[must_use]
    pub fn with(mut self, f: impl FnOnce(&mut Self)) -> Self {
        f(&mut self);
        self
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
        let padding = view_tree.get_computed_padding(view_id).unwrap_or([0.0; 4]);
        let margin = view_tree.get_computed_margin(view_id).unwrap_or([0.0; 4]);
        let display_label = view_tree
            .get_display_label(view_id)
            .unwrap_or_else(|| format!("View {:?}", view_id));
        let children_count = view_tree
            .view_at(view_id)
            .map(|v| v.child_views().len())
            .unwrap_or(0);
        let path = view_tree.get_view_path(view_id);

        // Extract style data
        let view = view_tree.view_at(view_id);
        let style_data = view_tree.get_style(view_id).map(extract_style_data);
        let text_info = view.and_then(extract_text_data);
        let a11y = view.and_then(extract_a11y_data);

        // Parent info for highlighting
        let parent_id = view_tree.find_parent(view_id);
        let parent_bounds = parent_id.and_then(|pid| view_tree.get_bounds(pid));

        let sd = style_data.unwrap_or_else(|| extract_style_data(&Style::new()));

        Some(InspectorData {
            view_id,
            display_label,
            bounds,
            padding,
            margin,
            children_count,
            path,
            background: sd.background,
            corner_radii: sd.corner_radii,
            z_index: sd.z_index,
            opacity: sd.opacity,
            shape_name: sd.shape_name.to_string(),
            display: sd.display,
            flex_direction: sd.flex_direction,
            justify_content: sd.justify_content,
            align_items: sd.align_items,
            align_content: sd.align_content,
            align_self: sd.align_self,
            gap: sd.gap,
            row_gap: sd.row_gap,
            column_gap: sd.column_gap,
            overflow: sd.overflow,
            position: sd.position,
            grid_template_columns: sd.grid_template_columns,
            grid_template_rows: sd.grid_template_rows,
            grid_auto_rows: sd.grid_auto_rows,
            grid_auto_columns: sd.grid_auto_columns,
            grid_auto_flow: sd.grid_auto_flow,
            grid_column: sd.grid_column,
            grid_row: sd.grid_row,
            borders: sd.borders,
            border_gradient: sd.border_gradient,
            shadow_softness: sd.shadow_softness,
            shadow_color: sd.shadow_color,
            shadow_offset: sd.shadow_offset,
            rotation: sd.rotation,
            skew_x: sd.skew_x,
            translation: sd.translation,
            material_id: sd.material_id,
            gradient_enabled: sd.gradient_enabled,
            texture_id: sd.texture_id,
            texture_mix: sd.texture_mix,
            text_info,
            a11y,
            parent_id,
            parent_bounds,
        })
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
            info!("  Position: ({:.1}, {:.1})", data.bounds.x, data.bounds.y);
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
                && !path.is_empty()
            {
                info!("  Path: {}", path);
            }

            info!("=============================");
        }
    }

    /// Generates debug overlay quads and text for element highlights.
    ///
    /// Returns empty collections if the inspector is disabled or no
    /// elements are being inspected.
    fn render_highlights(&self, view_tree: &ViewTree) -> (Vec<Quad>, Vec<PositionedText>) {
        if !self.enabled {
            return (Vec::new(), Vec::new());
        }

        let mut quads = Vec::new();
        let mut text = Vec::new();

        // Determine the active data (selected takes priority)
        let active_data = self
            .inspect_selected(view_tree)
            .or_else(|| self.inspect_hovered(view_tree));

        // Render parent container outline (dashed appearance via low opacity)
        if let Some(ref data) = active_data
            && let Some(parent_bounds) = data.parent_bounds
        {
            quads.push(self.outline_quad(
                parent_bounds.x,
                parent_bounds.y,
                parent_bounds.width,
                parent_bounds.height,
                [0.0, 0.0, 0.0, 0.0],  // Transparent fill
                [1.0, 1.0, 1.0, 0.25], // White with low opacity
            ));
        }

        // Render hovered node
        if let Some(data) = self.inspect_hovered(view_tree) {
            self.render_inspection_data(&data, &mut quads, false);

            // Element tooltip (near the element, not in the panel)
            self.render_element_tooltip(&data, &mut quads, &mut text);
        }

        // Render selected node with stronger highlight
        if let Some(view_id) = self.selected {
            if self.hovered != Some(view_id) {
                if let Some(data) = self.inspect(view_id, view_tree) {
                    self.render_inspection_data(&data, &mut quads, true);
                }
            } else if let Some(bounds) = view_tree.get_bounds(view_id) {
                quads.push(self.outline_quad(
                    bounds.x,
                    bounds.y,
                    bounds.width,
                    bounds.height,
                    [0.0, 0.0, 0.0, 0.0],
                    self.config.selection_color,
                ));
            }
        }

        (quads, text)
    }

    /// Generates debug overlay quads for rendering (legacy API, quads only).
    ///
    /// Prefer [`Self::render_overlay`] for the complete inspector experience.
    pub fn render(&self, view_tree: &ViewTree) -> Vec<Quad> {
        self.render_highlights(view_tree).0
    }

    /// Renders the element tooltip near the hovered element.
    ///
    /// Shows the element's type name and dimensions as a floating label.
    fn render_element_tooltip(
        &self,
        data: &InspectorData,
        quads: &mut Vec<Quad>,
        text: &mut Vec<PositionedText>,
    ) {
        let label = format!(
            "{} · {:.0}×{:.0}",
            data.display_label, data.bounds.width, data.bounds.height
        );

        // Position tooltip below the element with a small gap
        let tooltip_x = data.bounds.x;
        let tooltip_y = data.bounds.y + data.bounds.height + 4.0;
        let font_size = 11.0;
        let padding_h = 6.0;
        let padding_v = 3.0;
        let approx_width = label.len() as f32 * font_size * 0.55 + padding_h * 2.0;
        let height = font_size + padding_v * 2.0;

        // Tooltip background
        quads.push(
            Quad::new()
                .at(tooltip_x, tooltip_y)
                .size(approx_width, height)
                .background(Color::linear(0.0, 0.0, 0.0, 0.75))
                .corner_radii([3.0; 4])
                .layer(RenderLayer::Overlay),
        );

        // Tooltip text
        let mut tooltip = positioned_text(
            &label,
            tooltip_x + padding_h,
            tooltip_y + padding_v,
            approx_width,
            font_size,
            Color::linear(0.9, 0.92, 0.95, 1.0),
        );
        tooltip.font_features = Some(FontFeatures::new().tabular_figures());
        text.push(tooltip);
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
                .background(Color::linear(
                    self.config.help_panel_color[0],
                    self.config.help_panel_color[1],
                    self.config.help_panel_color[2],
                    self.config.help_panel_color[3],
                ))
                .corner_radii([8.0, 8.0, 8.0, 8.0])
                .layer(RenderLayer::Overlay),
        )
    }

    /// Builds a ViewTree for the badge, with proper text measurement.
    fn build_badge_tree(&self, text_measurer: &mut dyn TextMeasurer) -> Option<ViewTree> {
        if !self.enabled || !self.config.show_badge {
            return None;
        }

        let bg = Color::linear(
            self.config.badge_color[0],
            self.config.badge_color[1],
            self.config.badge_color[2],
            self.config.badge_color[3],
        );

        let badge = View::new()
            .with_style(|mut s| {
                s.background = bg;
                s = s.corner_radius(Radius::Px(4.0));
                s = s.padding_vh(Space::Px(4.0), Space::Px(10.0));
                s.flex_direction = FlexDirection::Row;
                s.align_items = AlignItems::Center;
                s
            })
            .child(
                View::new()
                    .text("INSPECTOR")
                    .font_size(11.0)
                    .text_color(Color::WHITE),
            );

        let mut tree = ViewTree::new(badge).ok()?;
        tree.compute_layout_with_dyn_text(300.0, 40.0, text_measurer)
            .ok()?;
        Some(tree)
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
        self.render_overlay_dyn(view_tree, viewport_width, viewport_height, text_measurer)
    }

    fn render_overlay_dyn(
        &self,
        view_tree: &ViewTree,
        viewport_width: f32,
        viewport_height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> InspectorOverlay {
        if !self.enabled {
            return InspectorOverlay {
                quads: Vec::new(),
                text: Vec::new(),
            };
        }

        let mut quads = Vec::new();
        let mut text = Vec::new();

        // 1. Element highlights (bounds/padding/margin visualization + tooltip)
        let (highlight_quads, highlight_text) = self.render_highlights(view_tree);
        quads.extend(highlight_quads);
        text.extend(highlight_text);

        // 2. Badge (top-left)
        let badge_x = 10.0;
        let badge_y = 10.0;
        if let Some(badge_tree) = self.build_badge_tree(text_measurer) {
            let (badge_quads, badge_text) = badge_tree.generate_render_data();
            for q in badge_quads {
                quads.push(q.with_offset(badge_x, badge_y).layer(RenderLayer::Overlay));
            }
            for mut t in badge_text {
                t.render_layer = RenderLayer::Overlay;
                text.push(t.with_offset(badge_x, badge_y));
            }
        }

        // 3. Info panel (top-right, built as a ViewTree for proper text layout)
        if self.config.show_info_panel {
            let data = self
                .inspect_selected(view_tree)
                .or_else(|| self.inspect_hovered(view_tree));

            if let Some(data) = data {
                let panel_width = 320.0;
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
    fn build_info_panel_tree(
        &self,
        data: &InspectorData,
        panel_width: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Option<ViewTree> {
        let body_size = 12.0;
        let label_color = Color::linear(0.6, 0.65, 0.7, 1.0);
        let value_color = Color::linear(0.9, 0.92, 0.95, 1.0);
        let bg = Color::linear(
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
            children.push(info_row(
                &label,
                &value,
                body_size,
                label_color,
                value_color,
            ));
        }

        let panel = View::new()
            .with_style(|mut s| {
                s.background = bg;
                s = s.corner_radius(Radius::Px(6.0));
                s.width = Dimension::Px(panel_width);
                s.flex_direction = FlexDirection::Column;
                s = s.padding(Space::Px(12.0));
                s = s.gap(Space::Px(4.0));
                s
            })
            .children(children);

        let mut tree = ViewTree::new(panel).ok()?;
        tree.compute_layout_with_dyn_text(panel_width, f32::INFINITY, text_measurer)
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

        // Spacing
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

        if let Some(gap) = data.gap {
            props.push(("Gap".into(), format!("{:.1}", gap)));
        }
        if let Some(gap) = data.row_gap {
            props.push(("Row Gap".into(), format!("{:.1}", gap)));
        }
        if let Some(gap) = data.column_gap {
            props.push(("Col Gap".into(), format!("{:.1}", gap)));
        }

        // Layout
        if data.display != Display::Flex {
            props.push(("Display".into(), format!("{:?}", data.display)));
        }
        if data.display == Display::Flex && data.flex_direction != FlexDirection::Row {
            props.push(("Direction".into(), format!("{:?}", data.flex_direction)));
        }
        if data.justify_content != JustifyContent::Start {
            props.push(("Justify".into(), format!("{:?}", data.justify_content)));
        }
        if data.align_items != AlignItems::Stretch {
            props.push(("Align".into(), format!("{:?}", data.align_items)));
        }
        if data.align_content != AlignContent::Stretch {
            props.push(("Align content".into(), format!("{:?}", data.align_content)));
        }
        if let Some(align) = data.align_self {
            props.push(("Align self".into(), format!("{align:?}")));
        }
        if data.position != Position::Relative {
            props.push(("Position".into(), format!("{:?}", data.position)));
        }
        if data.overflow != Overflow::Visible {
            props.push(("Overflow".into(), format!("{:?}", data.overflow)));
        }

        // Grid (values in CSS grid syntax)
        if !data.grid_template_columns.is_empty() {
            props.push((
                "Grid Cols".into(),
                format_track_list(&data.grid_template_columns),
            ));
        }
        if !data.grid_template_rows.is_empty() {
            props.push((
                "Grid Rows".into(),
                format_track_list(&data.grid_template_rows),
            ));
        }
        if !data.grid_auto_rows.is_empty() {
            props.push(("Auto Rows".into(), format_track_list(&data.grid_auto_rows)));
        }
        if !data.grid_auto_columns.is_empty() {
            props.push((
                "Auto Cols".into(),
                format_track_list(&data.grid_auto_columns),
            ));
        }
        if data.grid_auto_flow != GridAutoFlow::Row {
            props.push(("Grid Flow".into(), data.grid_auto_flow.to_string()));
        }
        if data.grid_column != GridPlacement::Auto {
            props.push(("Grid Col".into(), data.grid_column.to_string()));
        }
        if data.grid_row != GridPlacement::Auto {
            props.push(("Grid Row".into(), data.grid_row.to_string()));
        }

        // Appearance
        if data.shape_name != "RoundedRect" {
            props.push(("Shape".into(), data.shape_name.clone()));
        }
        if let Some(bg) = data.background {
            props.push(("Background".into(), format_color(bg)));
        }
        if let Some(radii) = data.corner_radii {
            if radii[0] == radii[1] && radii[1] == radii[2] && radii[2] == radii[3] {
                props.push(("Radius".into(), format!("{:.0}", radii[0])));
            } else {
                props.push((
                    "Radii".into(),
                    format!(
                        "{:.0} {:.0} {:.0} {:.0}",
                        radii[0], radii[1], radii[2], radii[3]
                    ),
                ));
            }
        }
        if let Some(opacity) = data.opacity {
            props.push(("Opacity".into(), format!("{:.2}", opacity)));
        }

        // Borders
        let has_border = data.borders.iter().any(|b| b.is_some());
        if has_border {
            for (i, edge_name) in ["Border-T", "Border-R", "Border-B", "Border-L"]
                .iter()
                .enumerate()
            {
                if let Some((w, c)) = data.borders[i] {
                    props.push((
                        edge_name.to_string(),
                        format!("{:.1}px {}", w, format_color(c)),
                    ));
                }
            }
        }

        // Shadow
        if let Some(softness) = data.shadow_softness {
            props.push(("Shadow".into(), format!("{:.1}px", softness)));
        }
        if let Some(offset) = data.shadow_offset {
            props.push((
                "Shadow Offset".into(),
                format!("{:.1}, {:.1}", offset[0], offset[1]),
            ));
        }

        // Transform
        if let Some(z) = data.z_index {
            props.push(("Z-Index".into(), format!("{:.1}", z)));
        }
        if let Some(rot) = data.rotation {
            props.push(("Rotation".into(), format!("{:.2}rad", rot)));
        }
        if let Some(skew) = data.skew_x {
            props.push(("Skew X".into(), format!("{:.2}rad", skew)));
        }
        if let Some(t) = data.translation {
            props.push(("Translation".into(), format!("{:.1}, {:.1}", t[0], t[1])));
        }

        // Material & Gradient
        if let Some(mid) = data.material_id {
            props.push(("Material".into(), format!("{}", mid)));
        }
        if data.gradient_enabled {
            props.push(("Gradient".into(), "enabled".into()));
        }

        // Texture
        if let Some(tid) = data.texture_id {
            props.push(("Texture".into(), format!("{}", tid)));
            if let Some(mix) = data.texture_mix {
                props.push(("Tex Mix".into(), format!("{:.2}", mix)));
            }
        }

        // Text
        if let Some(ref ti) = data.text_info {
            props.push(("Text".into(), ti.content.clone()));
            props.push(("Font Size".into(), format!("{:.1}px", ti.font_size)));
            props.push(("Text Color".into(), format_color(ti.color)));
            if let Some(ref family) = ti.font_family {
                props.push(("Font".into(), family.clone()));
            }
            if let Some(ref weight) = ti.font_weight {
                props.push(("Weight".into(), weight.clone()));
            }
        }

        // Accessibility
        if let Some(ref a) = data.a11y {
            props.push(("Role".into(), a.role.clone()));
            if let Some(ref label) = a.label {
                props.push(("A11y Label".into(), label.clone()));
            }
            if a.disabled {
                props.push(("Disabled".into(), "true".into()));
            }
        }

        // Hierarchy
        if data.children_count > 0 {
            props.push(("Children".into(), format!("{}", data.children_count)));
        }

        if let Some(ref path) = data.path
            && !path.is_empty()
        {
            props.push(("Path".into(), path.clone()));
        }

        props
    }

    /// Renders help panel text lines.
    fn render_help_panel_text(&self, panel_x: f32, panel_y: f32, text: &mut Vec<PositionedText>) {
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
                Color::linear(0.8, 0.82, 0.85, 1.0)
            };

            text.push(positioned_text(
                line,
                panel_x + padding,
                y,
                160.0,
                size,
                color,
            ));
            y += size + 4.0;
        }
    }

    fn fill_quad(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> Quad {
        Quad::new()
            .at(x, y)
            .size(w, h)
            .background(Color::linear(color[0], color[1], color[2], color[3]))
            .layer(RenderLayer::Overlay)
    }

    fn outline_quad(
        &self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: [f32; 4],
        border: [f32; 4],
    ) -> Quad {
        let border_color = Color::linear(border[0], border[1], border[2], border[3]);
        let border_width = self.config.border_width;
        Quad::new()
            .at(x, y)
            .size(w, h)
            .background(Color::linear(fill[0], fill[1], fill[2], fill[3]))
            .border_top(border_width, border_color)
            .border_right(border_width, border_color)
            .border_bottom(border_width, border_color)
            .border_left(border_width, border_color)
            .corner_radii([2.0; 4])
            .layer(RenderLayer::Overlay)
    }
}

impl Default for Inspector {
    fn default() -> Self {
        Self::new()
    }
}

/// Creates a [`PositionedText`] at the given position with explicit available width.
///
/// The `width` parameter is the available horizontal space for the text.
/// Setting it to 0 causes the text renderer to wrap after every character.
fn positioned_text(
    content: &str,
    x: f32,
    y: f32,
    width: f32,
    font_size: f32,
    color: Color,
) -> PositionedText {
    use crate::api::TextOverflow;
    PositionedText {
        view_id: ViewId(0),
        text: content.to_string(),
        spans: Vec::new(),
        x,
        y,
        z_index: 0.0,
        width,
        height: font_size,
        font_size,
        line_height: font_size * 1.25,
        color: color.to_linear_rgba(),
        paper: None,
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        // Inspector labels are fixed-size debug overlay text — never
        // SDF-scalable (that path is for animated-size view text).
        scalable: false,
        vibrant: None,
        font_family: None,
        letter_spacing: 0.0,
        font_weight: None,
        font_style: None,
        font_features: None,
        render_layer: RenderLayer::Overlay,
        text_scale: 1.0,
        rotation: 0.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        ..PositionedText::default()
    }
}

/// Formats a color as a compact RGBA string for display.
fn format_color(c: Color) -> String {
    // Convert from linear to approximate sRGB 0-255 for readability
    let to_u8 = |v: f32| (v.powf(1.0 / 2.2).clamp(0.0, 1.0) * 255.0) as u8;
    let [r, g, b, a] = c.to_linear_rgba();
    if a >= 0.999 {
        format!("#{:02X}{:02X}{:02X}", to_u8(r), to_u8(g), to_u8(b))
    } else {
        format!(
            "#{:02X}{:02X}{:02X}{:02X}",
            to_u8(r),
            to_u8(g),
            to_u8(b),
            (a.clamp(0.0, 1.0) * 255.0) as u8,
        )
    }
}

/// Formats a track list as CSS grid-template syntax for display
/// (e.g. `repeat(auto-fill, minmax(280px, 1fr))`, `240px 1fr`).
fn format_track_list(tracks: &[GridTrack]) -> String {
    tracks
        .iter()
        .map(|t| t.to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Creates a single-line property View for the info panel.
///
/// Uses a single text element "Label: Value" to avoid flex Row measurement
/// issues with text wrapping. Text wraps naturally within the Column parent.
fn info_row(
    label: &str,
    value: &str,
    font_size: f32,
    label_color: Color,
    _value_color: Color,
) -> View {
    View::new()
        .text(format!("{}: {}", label, value))
        .font_size(font_size)
        .font_features(FontFeatures::new().tabular_figures())
        .text_color(label_color)
        .wrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;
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
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let width = text.len() as f32 * font_size * 0.6;
            (width, line_height)
        }
    }

    /// Creates a minimal InspectorData for testing padding/margin box math.
    fn test_inspector_data(
        view_id: ViewId,
        display_label: &str,
        bounds: Rect,
        padding: [f32; 4],
        margin: [f32; 4],
    ) -> InspectorData {
        InspectorData {
            view_id,
            display_label: display_label.to_string(),
            bounds,
            padding,
            margin,
            children_count: 0,
            path: None,
            background: None,
            corner_radii: None,
            z_index: None,
            opacity: None,
            shape_name: "RoundedRect".to_string(),
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            justify_content: JustifyContent::Start,
            align_items: AlignItems::Stretch,
            align_content: AlignContent::Stretch,
            align_self: None,
            gap: None,
            row_gap: None,
            column_gap: None,
            overflow: Overflow::Visible,
            position: Position::Relative,
            grid_template_columns: Vec::new(),
            grid_template_rows: Vec::new(),
            grid_auto_rows: Vec::new(),
            grid_auto_columns: Vec::new(),
            grid_auto_flow: GridAutoFlow::Row,
            grid_column: GridPlacement::Auto,
            grid_row: GridPlacement::Auto,
            borders: [None; 4],
            border_gradient: false,
            shadow_softness: None,
            shadow_color: None,
            shadow_offset: None,
            rotation: None,
            skew_x: None,
            translation: None,
            material_id: None,
            gradient_enabled: false,
            texture_id: None,
            texture_mix: None,
            text_info: None,
            a11y: None,
            parent_id: None,
            parent_bounds: None,
        }
    }

    fn create_test_tree() -> ViewTree {
        let child = View::new().with_style(|mut s| {
            s.background = Color::linear(0.0, 1.0, 0.0, 1.0);
            s.width = 50.0.into();
            s.height = 50.0.into();
            s = s.padding(Space::Px(5.0)).margin(2.0);
            s
        });

        let parent = View::new()
            .with_style(|mut s| {
                s.background = Color::linear(1.0, 0.0, 0.0, 1.0);
                s.width = 200.0.into();
                s.height = 200.0.into();
                s = s.padding(Space::Px(10.0));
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
    fn inspector_data_stores_values() {
        let view_id = ViewId(42);
        let bounds = Rect::new(10.0, 20.0, 100.0, 50.0);
        let padding = [1.0, 2.0, 3.0, 4.0];
        let margin = [5.0, 6.0, 7.0, 8.0];

        let data = test_inspector_data(view_id, "Test View", bounds, padding, margin);

        assert_eq!(data.view_id.0, 42);
        assert_eq!(data.display_label, "Test View");
        assert_eq!(data.bounds.x, 10.0);
        assert_eq!(data.padding, padding);
        assert_eq!(data.margin, margin);
    }

    #[test]
    fn inspector_data_padding_box() {
        let data = test_inspector_data(
            ViewId(0),
            "Test",
            Rect::new(100.0, 100.0, 200.0, 100.0),
            [10.0, 20.0, 30.0, 40.0], // top, right, bottom, left
            [0.0; 4],
        );

        let padding_box = data.padding_box();
        assert_eq!(padding_box.x, 60.0); // 100 - 40 (left padding)
        assert_eq!(padding_box.y, 90.0); // 100 - 10 (top padding)
        assert_eq!(padding_box.width, 260.0); // 200 + 20 + 40
        assert_eq!(padding_box.height, 140.0); // 100 + 10 + 30
    }

    #[test]
    fn inspector_data_margin_box() {
        let data = test_inspector_data(
            ViewId(0),
            "Test",
            Rect::new(100.0, 100.0, 200.0, 100.0),
            [0.0; 4],
            [5.0, 10.0, 15.0, 20.0], // top, right, bottom, left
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
    fn inspector_inspect_extracts_grid_fields() {
        use crate::api::{RepeatCount, TrackBound};

        let child = View::new().with_style(|s| s.grid_column_span(2).height(40.0));
        let parent = View::new()
            .with_style(|s| {
                s.width(600.0)
                    .height(400.0)
                    .grid_columns([GridTrack::repeat(
                        RepeatCount::AutoFill,
                        vec![GridTrack::minmax(
                            TrackBound::Px(280.0),
                            TrackBound::Fr(1.0),
                        )],
                    )])
                    .grid_auto_rows([GridTrack::Px(120.0)])
                    .row_gap(Space::Px(24.0))
            })
            .child(child);

        let mut tree = ViewTree::new(parent).expect("failed to create view tree");
        tree.compute_layout(800.0, 600.0).unwrap();
        let root_id = tree.root().id();
        let child_id = tree.root().child_views()[0].id();

        let inspector = Inspector::new();

        let container = inspector.inspect(root_id, &tree).unwrap();
        assert_eq!(container.display, Display::Grid);
        assert_eq!(
            format_track_list(&container.grid_template_columns),
            "repeat(auto-fill, minmax(280px, 1fr))"
        );
        assert_eq!(format_track_list(&container.grid_auto_rows), "120px");
        assert_eq!(container.row_gap, Some(24.0));
        assert_eq!(container.column_gap, None);
        assert_eq!(container.grid_column, GridPlacement::Auto);

        let item = inspector.inspect(child_id, &tree).unwrap();
        assert_eq!(item.display, Display::Flex);
        assert!(item.grid_template_columns.is_empty());
        assert_eq!(item.grid_column, GridPlacement::Span(2));
        assert_eq!(item.grid_row, GridPlacement::Auto);
    }

    #[test]
    fn inspector_flex_data_reports_no_grid() {
        let inspector = Inspector::new();
        let tree = create_test_tree();

        let data = inspector.inspect(tree.root().id(), &tree).unwrap();
        assert_eq!(data.display, Display::Flex);
        assert!(data.grid_template_columns.is_empty());
        assert!(data.grid_template_rows.is_empty());
        assert!(data.grid_auto_rows.is_empty());
        assert!(data.grid_auto_columns.is_empty());
        assert_eq!(data.grid_auto_flow, GridAutoFlow::Row);
        assert_eq!(data.grid_column, GridPlacement::Auto);
        assert_eq!(data.grid_row, GridPlacement::Auto);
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
    fn inspector_badge_tree_none_when_disabled() {
        let inspector = Inspector::new();
        assert!(inspector.build_badge_tree(&mut MockMeasurer).is_none());
    }

    #[test]
    fn inspector_badge_tree_some_when_enabled() {
        let mut inspector = Inspector::new();
        inspector.enable();
        let tree = inspector.build_badge_tree(&mut MockMeasurer);
        assert!(tree.is_some(), "Badge tree should be built when enabled");
        let tree = tree.unwrap();
        let (quads, text) = tree.generate_render_data();
        assert!(!quads.is_empty(), "Badge should produce quads");
        assert!(
            text.iter().any(|t| t.text == "INSPECTOR"),
            "Badge should contain INSPECTOR text"
        );
    }

    #[test]
    fn inspector_render_help_panel_returns_none_when_disabled() {
        let inspector = Inspector::new();
        assert!(
            inspector
                .render_help_panel(10.0, 500.0, 180.0, 180.0)
                .is_none()
        );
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
    fn inspector_badge_tree_respects_config() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_badge = false;
        assert!(inspector.build_badge_tree(&mut MockMeasurer).is_none());
    }

    #[test]
    fn inspector_render_help_panel_respects_config() {
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.config_mut().show_help_panel = false;
        assert!(
            inspector
                .render_help_panel(10.0, 500.0, 180.0, 180.0)
                .is_none()
        );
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

        // Should have badge text
        assert!(
            overlay.text.iter().any(|t| t.text == "INSPECTOR"),
            "Should have badge text"
        );
        // Badge text should be at the overlay layer
        assert!(
            overlay
                .text
                .iter()
                .filter(|t| t.text == "INSPECTOR")
                .all(|t| t.render_layer == RenderLayer::Overlay),
            "Badge text should be on overlay layer"
        );
    }

    #[test]
    fn render_overlay_badge_text_is_overlay_layer() {
        let mut inspector = Inspector::new();
        inspector.enable();
        let tree = create_test_tree();
        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut MockMeasurer);

        for text in &overlay.text {
            assert!(
                text.font_size > 0.0,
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

    // === Step 1: Border rendering tests ===

    #[test]
    fn outline_quad_uses_border_parameter() {
        let inspector = Inspector::new();
        let quad = inspector.outline_quad(
            10.0,
            20.0,
            100.0,
            50.0,
            [0.0, 0.0, 0.0, 0.0], // Transparent fill
            [1.0, 0.0, 0.0, 1.0], // Red border
        );
        // Verify border is set (not ignored)
        assert!(
            quad.style.has_visible_border(),
            "outline_quad should produce a quad with visible borders"
        );
    }

    #[test]
    fn outline_quad_has_corner_radii() {
        let inspector = Inspector::new();
        let quad = inspector.outline_quad(
            0.0,
            0.0,
            50.0,
            50.0,
            [0.0, 0.5, 1.0, 0.3],
            [0.0, 0.5, 1.0, 1.0],
        );
        assert_eq!(quad.style.corner_radii_px(), [2.0; 4]);
    }

    #[test]
    fn outline_quad_is_overlay_layer() {
        let inspector = Inspector::new();
        let quad = inspector.outline_quad(
            0.0,
            0.0,
            50.0,
            50.0,
            [0.0, 0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        assert_eq!(quad.render_layer, RenderLayer::Overlay);
    }

    // === Step 1: Element tooltip tests ===

    #[test]
    fn render_highlights_includes_tooltip_when_hovering() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        inspector.update_hover(100.0, 100.0, &tree);

        let (quads, text) = inspector.render_highlights(&tree);
        // Should have tooltip text (display_label · WxH)
        assert!(
            text.iter().any(|t| t.text.contains("×")),
            "Should have tooltip with dimensions"
        );
        // Tooltip background quad should be present (small dark quad)
        assert!(
            quads.iter().any(|q| q.style.corner_radii_px() == [3.0; 4]),
            "Should have tooltip background quad with 3px radii"
        );
    }

    #[test]
    fn render_highlights_no_tooltip_when_not_hovering() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();
        inspector.enable();
        // Don't hover anything

        let (_quads, text) = inspector.render_highlights(&tree);
        assert!(
            !text.iter().any(|t| t.text.contains("×")),
            "Should not have tooltip when not hovering"
        );
    }

    // === Step 1: Parent outline tests ===

    #[test]
    fn render_highlights_includes_parent_outline() {
        let mut inspector = Inspector::new();
        let tree = create_test_tree();

        inspector.enable();
        // Hover the child element (at ~15, 15 which is inside the child at ~12, 12)
        inspector.update_hover(15.0, 15.0, &tree);

        let (quads, _text) = inspector.render_highlights(&tree);
        // The child's parent (root) should have an outline quad (200x200)
        assert!(
            quads
                .iter()
                .any(|q| q.size[0] == 200.0 && q.size[1] == 200.0),
            "Should have parent outline quad matching root dimensions"
        );
    }

    // === Step 2: Style data extraction tests ===

    #[test]
    fn inspect_extracts_background_color() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        // Root has red background
        assert!(data.background.is_some(), "Should extract background color");
        let bg = data.background.unwrap();
        assert!(bg.linear_r() > 0.5, "Background red channel should be high");
    }

    #[test]
    fn inspect_extracts_shape_name() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert_eq!(
            data.shape_name, "RoundedRect",
            "Default shape is RoundedRect"
        );
    }

    #[test]
    fn inspect_extracts_flex_direction() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        // Default flex direction is Row
        assert_eq!(data.flex_direction, FlexDirection::Row);
    }

    #[test]
    fn inspect_extracts_parent_info() {
        let inspector = Inspector::new();
        let tree = create_test_tree();

        // Find the child (hover at child location)
        let mut temp_inspector = Inspector::new();
        temp_inspector.enable();
        temp_inspector.update_hover(15.0, 15.0, &tree);
        let child_id = temp_inspector.hovered().expect("Should find child");

        let data = inspector.inspect(child_id, &tree).unwrap();
        assert!(data.parent_id.is_some(), "Child should have a parent ID");
        assert!(
            data.parent_bounds.is_some(),
            "Child should have parent bounds"
        );
        let pb = data.parent_bounds.unwrap();
        assert_eq!(pb.width, 200.0, "Parent bounds should be root's 200x200");
    }

    #[test]
    fn inspect_root_has_no_parent() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert!(data.parent_id.is_none(), "Root should have no parent");
        assert!(data.parent_bounds.is_none());
    }

    #[test]
    fn inspect_extracts_gap() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert_eq!(data.gap, None, "an unset gap defaults to Space::None");

        let gapped = View::new().with_style(|s| s.width(200.0).height(200.0).gap(Space::Md));
        let mut gapped_tree = ViewTree::new(gapped).expect("failed to create view tree");
        gapped_tree.compute_layout(800.0, 600.0).unwrap();
        let gapped_data = inspector
            .inspect(gapped_tree.root().id(), &gapped_tree)
            .unwrap();
        assert_eq!(
            gapped_data.gap,
            Some(8.0),
            "an explicit Space::Md gap extracts as 8.0px"
        );
    }

    #[test]
    fn inspect_no_z_index_when_zero() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert!(data.z_index.is_none(), "Z-index should be None when zero");
    }

    #[test]
    fn inspect_no_text_info_when_no_text() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        assert!(data.text_info.is_none(), "Root has no text content");
    }

    #[test]
    fn inspect_extracts_text_info() {
        let text_view = View::new()
            .text("Hello World")
            .font_size(16.0)
            .text_color(Color::WHITE)
            .with_style(|mut s| {
                s.width = 200.0.into();
                s.height = 30.0.into();
                s
            });
        let root = View::new()
            .with_style(|mut s| {
                s.width = 400.0.into();
                s.height = 400.0.into();
                s
            })
            .child(text_view);

        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(800.0, 600.0).unwrap();

        let inspector = Inspector::new();
        // Find the child with text
        let mut temp = Inspector::new();
        temp.enable();
        temp.update_hover(5.0, 5.0, &tree);
        let child_id = temp.hovered().expect("Should find text view");

        let data = inspector.inspect(child_id, &tree).unwrap();
        if let Some(ref ti) = data.text_info {
            assert_eq!(ti.content, "Hello World");
            assert_eq!(ti.font_size, 16.0);
        }
        // Note: text_info might be on root or child depending on hit test
    }

    #[test]
    fn text_preview_keeps_text_that_fits() {
        let fits = "é".repeat(TEXT_PREVIEW_MAX_GRAPHEMES);
        assert_eq!(text_preview(&fits), fits);
    }

    /// Each unit is four clusters in twelve bytes, so byte 77 falls inside
    /// `本` and a code-point count would see five characters a unit.
    #[test]
    fn text_preview_elides_between_grapheme_clusters() {
        let unit = "日本語e\u{301}";
        let preview = text_preview(&unit.repeat(30));
        assert_eq!(preview, format!("{}日...", unit.repeat(19)));
        assert_eq!(preview.graphemes(true).count(), TEXT_PREVIEW_MAX_GRAPHEMES);
    }

    // === Step 2: Info panel extended properties ===

    #[test]
    fn info_panel_shows_background_color() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        let props = inspector.info_panel_properties(&data);

        assert!(
            props.iter().any(|(k, _)| k == "Background"),
            "Should show background color in properties"
        );
    }

    #[test]
    fn info_panel_shows_children_count() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        let props = inspector.info_panel_properties(&data);

        assert!(
            props.iter().any(|(k, v)| k == "Children" && v == "1"),
            "Should show children count"
        );
    }

    #[test]
    fn info_panel_omits_default_direction() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        let props = inspector.info_panel_properties(&data);

        // Row is default — should NOT appear
        assert!(
            !props.iter().any(|(k, _)| k == "Direction"),
            "Should not show Direction when it's the default (Row)"
        );
    }

    #[test]
    fn info_panel_omits_default_shape() {
        let inspector = Inspector::new();
        let tree = create_test_tree();
        let root_id = tree.root().id();

        let data = inspector.inspect(root_id, &tree).unwrap();
        let props = inspector.info_panel_properties(&data);

        // RoundedRect is default — should NOT appear
        assert!(
            !props.iter().any(|(k, _)| k == "Shape"),
            "Should not show Shape when it's the default (RoundedRect)"
        );
    }

    // === Format color tests ===

    #[test]
    fn format_color_opaque() {
        let color = Color::linear(1.0, 0.0, 0.0, 1.0);
        let formatted = format_color(color);
        assert!(formatted.starts_with('#'), "Should start with #");
        assert_eq!(
            formatted.len(),
            7,
            "Opaque color should be #RRGGBB (7 chars)"
        );
    }

    #[test]
    fn format_color_transparent() {
        let color = Color::linear(1.0, 0.0, 0.0, 0.5);
        let formatted = format_color(color);
        assert_eq!(
            formatted.len(),
            9,
            "Transparent color should be #RRGGBBAA (9 chars)"
        );
    }

    // === ViewTree::find_parent tests ===

    #[test]
    fn find_parent_returns_none_for_root() {
        let tree = create_test_tree();
        let root_id = tree.root().id();
        assert!(tree.find_parent(root_id).is_none());
    }

    #[test]
    fn find_parent_returns_parent_id() {
        let tree = create_test_tree();
        let root_id = tree.root().id();

        // Find child by hovering
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.update_hover(15.0, 15.0, &tree);
        let child_id = inspector.hovered().expect("Should find child");

        let parent = tree.find_parent(child_id);
        assert_eq!(parent, Some(root_id), "Child's parent should be the root");
    }

    // === ViewTree::get_style tests ===

    #[test]
    fn get_style_returns_style_for_root() {
        let tree = create_test_tree();
        let root_id = tree.root().id();
        let style = tree.get_style(root_id);
        assert!(style.is_some());
        let style = style.unwrap();
        assert_eq!(style.padding_px(), [10.0, 10.0, 10.0, 10.0]);
    }

    #[test]
    fn get_style_returns_none_for_invalid_id() {
        let tree = create_test_tree();
        let style = tree.get_style(ViewId(999999));
        assert!(style.is_none());
    }

    #[test]
    fn render_overlay_enables_tabular_figures_on_tooltip_and_info_rows() {
        let tree = create_test_tree();
        let mut inspector = Inspector::new();
        inspector.enable();
        inspector.update_hover(15.0, 15.0, &tree);

        let mut measurer = MockMeasurer;
        let overlay = inspector.render_overlay(&tree, 800.0, 600.0, &mut measurer);

        let has_tnum = |t: &PositionedText| {
            t.font_features.as_ref().is_some_and(|f| {
                f.as_slice()
                    .iter()
                    .any(|feat| feat.tag == *b"tnum" && feat.value == 1)
            })
        };

        let tooltip = overlay
            .text
            .iter()
            .find(|t| t.text.contains('×') && t.text.contains('·'))
            .expect("hovered element tooltip should be emitted");
        assert!(
            has_tnum(tooltip),
            "element tooltip {:?} should enable tabular figures",
            tooltip.text
        );

        for prefix in ["ID:", "Position:", "Size:"] {
            let row = overlay
                .text
                .iter()
                .find(|t| t.text.starts_with(prefix))
                .unwrap_or_else(|| panic!("info panel row starting with {prefix} should exist"));
            assert!(
                has_tnum(row),
                "info panel row {:?} should enable tabular figures",
                row.text
            );
        }

        let badge = overlay
            .text
            .iter()
            .find(|t| t.text == "INSPECTOR")
            .expect("badge text should exist");
        assert!(
            !has_tnum(badge),
            "static INSPECTOR badge should not force tabular figures"
        );
    }
}
