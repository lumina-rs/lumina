//! Accessibility tree generation and synchronization.
//!
//! This module provides functionality to generate AccessKit trees from
//! Lumina's ViewTree for screen reader support.

use accesskit::{Node, NodeId, Role as AkRole};
use std::collections::HashMap;

use crate::a11y::node::{AccessibilityAttrs, Live, Role};
use crate::api::ViewId;
use crate::layout::Rect;

/// Converts a Lumina ViewId to an AccessKit NodeId.
#[inline]
pub fn view_id_to_node_id(view_id: ViewId) -> NodeId {
    NodeId(view_id.0)
}

/// Converts a Lumina Role to an AccessKit Role.
///
/// Note: For TextField, this returns TextInput by default. Call
/// `convert_text_field_role` if you need to handle multiline text areas.
pub fn convert_role(role: Role) -> AkRole {
    match role {
        Role::GenericContainer => AkRole::GenericContainer,
        Role::Button => AkRole::Button,
        Role::Label => AkRole::Label,
        Role::TextField => AkRole::TextInput,
        Role::Checkbox => AkRole::CheckBox,
        Role::RadioButton => AkRole::RadioButton,
        Role::List => AkRole::List,
        Role::ListItem => AkRole::ListItem,
        Role::Image => AkRole::Image,
        Role::Link => AkRole::Link,
        Role::Heading { .. } => AkRole::Heading,
        Role::StaticText => AkRole::Label, // StaticText mapped to Label
        Role::Group => AkRole::Group,
        Role::Main => AkRole::Main,
        Role::Navigation => AkRole::Navigation,
        Role::Search => AkRole::Search,
        Role::Slider => AkRole::Slider,
        Role::ProgressBar => AkRole::ProgressIndicator,
        Role::Tab => AkRole::Tab,
        Role::TabPanel => AkRole::TabPanel,
        Role::Menu => AkRole::Menu,
        Role::MenuItem => AkRole::MenuItem,
        Role::Dialog => AkRole::Dialog,
        Role::Alert => AkRole::Alert,
        Role::Toolbar => AkRole::Toolbar,
        Role::Tree => AkRole::Tree,
        Role::TreeItem => AkRole::TreeItem,
        Role::ColorWell => AkRole::ColorWell,
        Role::DisclosureTriangle => AkRole::DisclosureTriangle,
    }
}

/// Converts a text field role with multiline consideration.
///
/// Returns `MultilineTextInput` for multiline text fields, `TextInput` otherwise.
pub fn convert_text_field_role(multiline: bool) -> AkRole {
    if multiline {
        AkRole::MultilineTextInput
    } else {
        AkRole::TextInput
    }
}

/// Converts Lumina Live region to AccessKit Live.
pub fn convert_live(live: Live) -> accesskit::Live {
    match live {
        Live::Off => accesskit::Live::Off,
        Live::Polite => accesskit::Live::Polite,
        Live::Assertive => accesskit::Live::Assertive,
    }
}

/// Converts a Lumina layout [`Rect`] to an [`accesskit::Rect`].
///
/// Lumina's layout operates in logical pixels, but AccessKit on macOS (and
/// potentially other platforms) expects bounds in **physical pixels**. The
/// `scale_factor` converts from logical to physical coordinates.
///
/// Lumina uses `(x, y, width, height)` while AccessKit uses `(x0, y0, x1, y1)`.
pub fn layout_rect_to_accesskit(rect: &Rect, scale_factor: f64) -> accesskit::Rect {
    accesskit::Rect {
        x0: rect.x as f64 * scale_factor,
        y0: rect.y as f64 * scale_factor,
        x1: (rect.x + rect.width) as f64 * scale_factor,
        y1: (rect.y + rect.height) as f64 * scale_factor,
    }
}

/// Builds an AccessKit node from accessibility attributes.
///
/// If `bounds` is provided, the node's bounding rectangle is set so that
/// assistive technology (e.g. VoiceOver) can draw a focus highlight.
/// `scale_factor` converts logical layout pixels to the physical pixels
/// expected by AccessKit.
pub fn build_node(
    attrs: &AccessibilityAttrs,
    children: Vec<NodeId>,
    bounds: Option<&Rect>,
    scale_factor: f64,
) -> Node {
    // For text fields, use the correct role based on multiline attribute
    let role = if matches!(attrs.role, Role::TextField) {
        convert_text_field_role(attrs.multiline)
    } else {
        convert_role(attrs.role)
    };
    let mut node = Node::new(role);

    // Set bounding rectangle for assistive technology focus highlighting
    if let Some(rect) = bounds {
        node.set_bounds(layout_rect_to_accesskit(rect, scale_factor));
    }

    // Set basic properties
    if let Some(label) = &attrs.label {
        node.set_label(label.clone());
    }

    if let Some(desc) = &attrs.description {
        node.set_description(desc.clone());
    }

    if !children.is_empty() {
        node.set_children(children);
    }

    // Set state flags
    if attrs.disabled {
        node.set_disabled();
    }

    if attrs.hidden {
        node.set_hidden();
    }

    node.set_live(convert_live(attrs.live));

    // Set value properties
    if let Some(value) = &attrs.value {
        node.set_value(value.clone());
    }

    if let Some(min) = attrs.value_min {
        node.set_min_numeric_value(min);
    }

    if let Some(max) = attrs.value_max {
        node.set_max_numeric_value(max);
    }

    // Set toggle/selection states
    if let Some(expanded) = attrs.expanded {
        node.set_expanded(expanded);
    }

    if let Some(selected) = attrs.selected {
        node.set_selected(selected);
    }

    // Checked state handled via toggled for checkboxes
    if let Some(checked) = attrs.checked {
        if checked {
            node.set_toggled(accesskit::Toggled::True);
        } else {
            node.set_toggled(accesskit::Toggled::False);
        }
    }

    if attrs.required {
        node.set_required();
    }

    if let Some(shortcut) = &attrs.keyboard_shortcut {
        node.set_keyboard_shortcut(shortcut.clone());
    }

    // =========================================================================
    // Text Field Properties
    // =========================================================================

    // For text fields, set additional properties
    if matches!(attrs.role, Role::TextField) {
        // Note: Multiline is handled via role selection above
        // (TextInput vs MultilineTextInput)

        // Placeholder text
        if let Some(placeholder) = &attrs.placeholder {
            node.set_placeholder(placeholder.clone());
        }

        // Text selection/cursor position
        // AccessKit uses TextPosition with node reference and character index.
        // Since we're building the node here and don't have the node ID yet,
        // text selection must be set by the caller using build_text_field_node()
        // on AccessibilityTreeBuilder, which has access to the view ID mapping.

        // Editable text fields should have actions
        if attrs.editable {
            node.add_action(accesskit::Action::SetValue);
            // Also support focus for text editing
            node.add_action(accesskit::Action::Focus);
        }
    }

    node
}

/// Generates AccessKit nodes from a Lumina View tree.
///
/// This struct maintains the mapping between ViewIds and NodeIds,
/// and generates TreeUpdates for the accessibility system.
pub struct AccessibilityTreeBuilder {
    /// Mapping from ViewId to generated NodeId
    node_map: HashMap<ViewId, NodeId>,
}

impl AccessibilityTreeBuilder {
    /// Creates a new tree builder.
    pub fn new() -> Self {
        Self {
            node_map: HashMap::new(),
        }
    }

    /// Clears the node mapping.
    pub fn clear(&mut self) {
        self.node_map.clear();
    }

    /// Gets the NodeId for a ViewId, creating if necessary.
    pub fn get_or_create_node_id(&mut self, view_id: ViewId) -> NodeId {
        *self
            .node_map
            .entry(view_id)
            .or_insert_with(|| view_id_to_node_id(view_id))
    }

    /// Returns the current node mapping.
    pub fn node_map(&self) -> &HashMap<ViewId, NodeId> {
        &self.node_map
    }

    /// Builds a text field node with proper text selection support.
    ///
    /// This method creates an AccessKit node for a text field and properly
    /// configures text selection using the node's ID.
    ///
    /// # Arguments
    ///
    /// * `view_id` - The ViewId for this text field
    /// * `attrs` - The accessibility attributes
    /// * `text` - The current text content (used for character-level positioning)
    /// * `children` - Child node IDs (usually empty for text fields)
    ///
    /// # Example
    ///
    /// ```ignore
    /// let mut builder = AccessibilityTreeBuilder::new();
    /// let node = builder.build_text_field_node(
    ///     view_id,
    ///     &AccessibilityAttrs::new()
    ///         .role(Role::TextField)
    ///         .label("Username")
    ///         .editable(true)
    ///         .text_selection(0, 5),
    ///     "john_doe",
    ///     vec![],
    /// );
    /// ```
    pub fn build_text_field_node(
        &mut self,
        view_id: ViewId,
        attrs: &AccessibilityAttrs,
        text: &str,
        children: Vec<NodeId>,
        bounds: Option<&Rect>,
        scale_factor: f64,
    ) -> Node {
        let node_id = self.get_or_create_node_id(view_id);
        let mut node = build_node(attrs, children, bounds, scale_factor);

        if attrs.value.is_none() && !text.is_empty() {
            node.set_value(text.to_string());
        }

        // Set text selection with proper node reference
        if let Some((start, end)) = attrs.text_selection {
            // Convert byte offsets to character indices for AccessKit
            let char_start = text[..start.min(text.len())].chars().count();
            let char_end = text[..end.min(text.len())].chars().count();

            let selection = accesskit::TextSelection {
                anchor: accesskit::TextPosition {
                    node: node_id,
                    character_index: char_start,
                },
                focus: accesskit::TextPosition {
                    node: node_id,
                    character_index: char_end,
                },
            };
            node.set_text_selection(selection);
        }

        node
    }
}

impl Default for AccessibilityTreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Action requested by assistive technology.
#[derive(Debug, Clone)]
pub enum AccessibilityAction {
    /// Focus the specified view
    Focus(ViewId),
    /// Click/activate the specified view
    Click(ViewId),
    /// Set value on the specified view
    SetValue {
        /// Target view
        view: ViewId,
        /// New value
        value: String,
    },
    /// Scroll to make view visible
    ScrollIntoView(ViewId),
}

/// Converts an AccessKit action request to a Lumina action.
pub fn convert_action(node_id: NodeId, action: accesskit::Action) -> Option<AccessibilityAction> {
    // Extract ViewId from NodeId (reverse of view_id_to_node_id)
    let view_id = ViewId(node_id.0);

    match action {
        accesskit::Action::Focus => Some(AccessibilityAction::Focus(view_id)),
        accesskit::Action::Click => Some(AccessibilityAction::Click(view_id)),
        accesskit::Action::ScrollIntoView => Some(AccessibilityAction::ScrollIntoView(view_id)),
        _ => None, // Many actions not yet implemented
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_conversion() {
        assert_eq!(convert_role(Role::Button), AkRole::Button);
        assert_eq!(
            convert_role(Role::GenericContainer),
            AkRole::GenericContainer
        );
        assert_eq!(convert_role(Role::Slider), AkRole::Slider);
        assert_eq!(
            convert_role(Role::DisclosureTriangle),
            AkRole::DisclosureTriangle
        );
    }

    #[test]
    fn node_builder_expanded_state() {
        let attrs = AccessibilityAttrs::new()
            .label("Advanced")
            .role(Role::DisclosureTriangle)
            .expanded(false);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.role(), AkRole::DisclosureTriangle);
        assert_eq!(node.is_expanded(), Some(false));
    }

    #[test]
    fn view_id_conversion() {
        let view_id = ViewId(42);
        let node_id = view_id_to_node_id(view_id);
        assert_eq!(node_id.0, 42);
    }

    #[test]
    fn node_builder() {
        let attrs = AccessibilityAttrs::new()
            .label("Test Button")
            .role(Role::Button);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.role(), AkRole::Button);
        assert_eq!(node.label(), Some("Test Button"));
    }

    #[test]
    fn node_builder_without_bounds() {
        let attrs = AccessibilityAttrs::new()
            .label("No Bounds")
            .role(Role::Button);

        let node = build_node(&attrs, vec![], None, 1.0);
        assert!(node.bounds().is_none());
    }

    #[test]
    fn node_builder_with_bounds() {
        let attrs = AccessibilityAttrs::new()
            .label("With Bounds")
            .role(Role::Button);

        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        let node = build_node(&attrs, vec![], Some(&rect), 1.0);

        let bounds = node.bounds().expect("bounds should be set");
        assert_eq!(bounds.x0, 10.0);
        assert_eq!(bounds.y0, 20.0);
        assert_eq!(bounds.x1, 110.0); // x + width
        assert_eq!(bounds.y1, 70.0); // y + height
    }

    #[test]
    fn tree_builder_mapping() {
        let mut builder = AccessibilityTreeBuilder::new();

        let view_id1 = ViewId(1);
        let view_id2 = ViewId(2);

        let node_id1 = builder.get_or_create_node_id(view_id1);
        let node_id2 = builder.get_or_create_node_id(view_id2);

        // Same ViewId should return same NodeId
        let node_id1_again = builder.get_or_create_node_id(view_id1);
        assert_eq!(node_id1, node_id1_again);

        // Different ViewIds should return different NodeIds
        assert_ne!(node_id1, node_id2);
    }

    // =========================================================================
    // Rect Conversion Tests
    // =========================================================================

    #[test]
    fn layout_rect_to_accesskit_conversion() {
        let rect = Rect::new(10.0, 20.0, 300.0, 200.0);
        let ak_rect = layout_rect_to_accesskit(&rect, 1.0);

        assert_eq!(ak_rect.x0, 10.0);
        assert_eq!(ak_rect.y0, 20.0);
        assert_eq!(ak_rect.x1, 310.0);
        assert_eq!(ak_rect.y1, 220.0);
    }

    #[test]
    fn layout_rect_to_accesskit_zero_size() {
        let rect = Rect::new(50.0, 75.0, 0.0, 0.0);
        let ak_rect = layout_rect_to_accesskit(&rect, 1.0);

        assert_eq!(ak_rect.x0, 50.0);
        assert_eq!(ak_rect.y0, 75.0);
        assert_eq!(ak_rect.x1, 50.0);
        assert_eq!(ak_rect.y1, 75.0);
    }

    #[test]
    fn layout_rect_to_accesskit_origin() {
        let rect = Rect::new(0.0, 0.0, 800.0, 600.0);
        let ak_rect = layout_rect_to_accesskit(&rect, 1.0);

        assert_eq!(ak_rect.x0, 0.0);
        assert_eq!(ak_rect.y0, 0.0);
        assert_eq!(ak_rect.x1, 800.0);
        assert_eq!(ak_rect.y1, 600.0);
    }

    #[test]
    fn layout_rect_to_accesskit_retina_scale() {
        // AccessKit expects physical pixels; Lumina layout uses logical pixels.
        // On a 2x Retina display, all coordinates should be doubled.
        let rect = Rect::new(24.0, 148.0, 200.0, 44.0);
        let ak_rect = layout_rect_to_accesskit(&rect, 2.0);

        assert_eq!(ak_rect.x0, 48.0);
        assert_eq!(ak_rect.y0, 296.0);
        assert_eq!(ak_rect.x1, 448.0); // (24 + 200) * 2
        assert_eq!(ak_rect.y1, 384.0); // (148 + 44) * 2
    }

    #[test]
    fn node_builder_with_bounds_scaled() {
        let attrs = AccessibilityAttrs::new().label("Scaled").role(Role::Button);

        let rect = Rect::new(10.0, 20.0, 100.0, 50.0);
        let node = build_node(&attrs, vec![], Some(&rect), 2.0);

        let bounds = node.bounds().expect("bounds should be set");
        assert_eq!(bounds.x0, 20.0); // 10 * 2
        assert_eq!(bounds.y0, 40.0); // 20 * 2
        assert_eq!(bounds.x1, 220.0); // (10 + 100) * 2
        assert_eq!(bounds.y1, 140.0); // (20 + 50) * 2
    }

    // =========================================================================
    // Text Field Tests
    // =========================================================================

    #[test]
    fn text_field_basic_attrs() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Username")
            .editable(true);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.role(), AkRole::TextInput);
        assert_eq!(node.label(), Some("Username"));
        // Editable text field should have SetValue action
        assert!(node.supports_action(accesskit::Action::SetValue));
        assert!(node.supports_action(accesskit::Action::Focus));
    }

    #[test]
    fn text_field_multiline() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Notes")
            .multiline(true);

        let node = build_node(&attrs, vec![], None, 1.0);

        // Multiline text fields use MultilineTextInput role
        assert_eq!(node.role(), AkRole::MultilineTextInput);
    }

    #[test]
    fn text_field_singleline() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .multiline(false);

        let node = build_node(&attrs, vec![], None, 1.0);

        // Single-line text fields use TextInput role
        assert_eq!(node.role(), AkRole::TextInput);
    }

    #[test]
    fn text_field_placeholder() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Email")
            .placeholder("name@example.com");

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.placeholder(), Some("name@example.com"));
    }

    #[test]
    fn text_field_with_value() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .value("John Doe")
            .editable(true);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.value(), Some("John Doe"));
    }

    #[test]
    fn text_field_builder_with_selection() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(42);

        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Search")
            .editable(true)
            .text_selection(0, 5);

        let text = "hello world";
        let node = builder.build_text_field_node(view_id, &attrs, text, vec![], None, 1.0);

        // Verify selection was set (we can check via the node's text_selection method)
        let selection = node.text_selection();
        assert!(selection.is_some());

        let sel = selection.unwrap();
        assert_eq!(sel.anchor.character_index, 0);
        assert_eq!(sel.focus.character_index, 5);
    }

    #[test]
    fn text_field_builder_cursor_position() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(123);

        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Input")
            .editable(true)
            .text_cursor(3); // Cursor at position 3

        let text = "abcdef";
        let node = builder.build_text_field_node(view_id, &attrs, text, vec![], None, 1.0);

        let selection = node.text_selection().unwrap();
        // Cursor is represented as anchor == focus
        assert_eq!(
            selection.anchor.character_index,
            selection.focus.character_index
        );
        assert_eq!(selection.anchor.character_index, 3);
    }

    #[test]
    fn text_field_builder_unicode_selection() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(456);

        // Unicode text: "Hello 东京!" - "東京" starts at byte 6, ends at byte 12
        let text = "Hello 東京!";
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Location")
            .editable(true)
            .text_selection(6, 12); // Select "東京" by bytes

        let node = builder.build_text_field_node(view_id, &attrs, text, vec![], None, 1.0);

        let selection = node.text_selection().unwrap();
        // "Hello " is 6 chars, "東京" is 2 chars
        // So character indices should be 6 and 8
        assert_eq!(selection.anchor.character_index, 6);
        assert_eq!(selection.focus.character_index, 8);
    }

    #[test]
    fn text_field_builder_sets_value() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(789);

        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .editable(true);

        let text = "Hello World";
        let node = builder.build_text_field_node(view_id, &attrs, text, vec![], None, 1.0);

        // Value should be set from text parameter
        assert_eq!(node.value(), Some("Hello World"));
    }

    #[test]
    fn text_field_builder_prefers_attrs_value() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(111);

        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .value("From Attrs")
            .editable(true);

        let text = "From Text Param";
        let node = builder.build_text_field_node(view_id, &attrs, text, vec![], None, 1.0);

        // Value from attrs should take precedence
        assert_eq!(node.value(), Some("From Attrs"));
    }

    #[test]
    fn text_field_builder_with_bounds() {
        let mut builder = AccessibilityTreeBuilder::new();
        let view_id = ViewId(222);

        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .editable(true);

        let rect = Rect::new(50.0, 100.0, 200.0, 30.0);
        let node = builder.build_text_field_node(view_id, &attrs, "test", vec![], Some(&rect), 1.0);

        let bounds = node.bounds().expect("text field should have bounds");
        assert_eq!(bounds.x0, 50.0);
        assert_eq!(bounds.y0, 100.0);
        assert_eq!(bounds.x1, 250.0);
        assert_eq!(bounds.y1, 130.0);
    }
}
