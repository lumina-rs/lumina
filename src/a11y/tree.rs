//! Accessibility tree generation and synchronization.
//!
//! This module provides functionality to generate AccessKit trees from
//! Lumina's ViewTree for screen reader support.

use accesskit::{Node, NodeId, Role as AkRole};
use std::collections::HashMap;

use crate::a11y::node::{AccessibilityAttrs, Live, Role};
use crate::api::ViewId;

/// Converts a Lumina ViewId to an AccessKit NodeId.
#[inline]
pub fn view_id_to_node_id(view_id: ViewId) -> NodeId {
    NodeId(view_id.0.into())
}

/// Converts a Lumina Role to an AccessKit Role.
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

/// Builds an AccessKit node from accessibility attributes.
pub fn build_node(
    attrs: &AccessibilityAttrs,
    children: Vec<NodeId>,
) -> Node {
    let mut node = Node::new(convert_role(attrs.role));

    // Set basic properties
    if let Some(label) = &attrs.label {
        node.set_label(label.clone());
    }

    if let Some(desc) = &attrs.description {
        node.set_description(desc.clone());
    }

    // Set children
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

    // Set live region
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
    let view_id = ViewId(node_id.0 as u64);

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
        assert_eq!(convert_role(Role::GenericContainer), AkRole::GenericContainer);
        assert_eq!(convert_role(Role::Slider), AkRole::Slider);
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

        let node = build_node(&attrs, vec![]);

        assert_eq!(node.role(), AkRole::Button);
        assert_eq!(node.label(), Some("Test Button"));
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
}
