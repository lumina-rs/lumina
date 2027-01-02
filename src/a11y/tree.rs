//! Accessibility tree generation and synchronization.
//!
//! This module provides functionality to generate AccessKit trees from
//! Lumina's ViewTree for screen reader support.

use accesskit::{ActionData, ActionRequest, Node, NodeId, Role as AkRole, TextPosition, TreeId};
use std::borrow::Cow;
use std::collections::HashMap;

use crate::a11y::action::AccessibilityAction;
use crate::a11y::node::{AccessibilityAttrs, HasPopup, Live, Role, SortDirection};
use crate::a11y::publish::{Advertised, PublishedNodeId};
use crate::api::{View, ViewId};
use crate::layout::{Rect, ViewTree};

/// The node of the window every published tree hangs from
/// ([`PublishedNodeId::WINDOW`]).
pub(crate) const WINDOW_NODE_ID: NodeId = NodeId(PublishedNodeId::WINDOW.0);

/// The AccessKit node id for a view of the main tree (`layer: None`) or of the
/// overlay layer with that key — [`PublishedNodeId::for_view`] as AccessKit
/// names it.
pub(crate) fn node_id_for(layer: Option<&str>, view: &View) -> NodeId {
    NodeId(PublishedNodeId::for_view(layer, view).0)
}

/// The AccessKit node id of the view keyed `key` in the main tree
/// (`layer: None`) or in that overlay layer — [`PublishedNodeId::for_key`] as
/// AccessKit names it.
#[cfg(test)]
pub(crate) fn node_id_for_key(layer: Option<&str>, key: &str) -> NodeId {
    NodeId(PublishedNodeId::for_key(layer, key).0)
}

/// Converts a Lumina Role to an AccessKit Role.
///
/// Note: For TextField, this returns TextInput by default. Call
/// `convert_text_field_role` if you need to handle multiline text areas.
fn convert_role(role: Role) -> AkRole {
    match role {
        Role::GenericContainer => AkRole::GenericContainer,
        Role::Button => AkRole::Button,
        Role::Label => AkRole::Label,
        Role::TextField => AkRole::TextInput,
        Role::Checkbox => AkRole::CheckBox,
        Role::Switch => AkRole::Switch,
        Role::RadioButton => AkRole::RadioButton,
        Role::ComboBox => AkRole::ComboBox,
        Role::List => AkRole::List,
        Role::ListItem => AkRole::ListItem,
        Role::Table => AkRole::Table,
        Role::Row => AkRole::Row,
        Role::Cell => AkRole::Cell,
        Role::ColumnHeader => AkRole::ColumnHeader,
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
        Role::TabList => AkRole::TabList,
        Role::Tab => AkRole::Tab,
        Role::TabPanel => AkRole::TabPanel,
        Role::Menu => AkRole::Menu,
        Role::MenuItem => AkRole::MenuItem,
        Role::Dialog => AkRole::Dialog,
        Role::Alert => AkRole::Alert,
        Role::Status => AkRole::Status,
        Role::Tooltip => AkRole::Tooltip,
        Role::Toolbar => AkRole::Toolbar,
        Role::ScrollView => AkRole::ScrollView,
        Role::ScrollBar => AkRole::ScrollBar,
        Role::Tree => AkRole::Tree,
        Role::TreeItem => AkRole::TreeItem,
        Role::ColorWell => AkRole::ColorWell,
        Role::DisclosureTriangle => AkRole::DisclosureTriangle,
    }
}

/// The AccessKit role of a text field: a password input, a multiline input, or
/// a single-line one. A password is never also announced as multiline — what
/// matters about it is that it is obscured.
fn convert_text_field_role(multiline: bool, password: bool) -> AkRole {
    match (password, multiline) {
        (true, _) => AkRole::PasswordInput,
        (false, true) => AkRole::MultilineTextInput,
        (false, false) => AkRole::TextInput,
    }
}

/// Converts a Lumina popup kind to AccessKit's.
fn convert_has_popup(popup: HasPopup) -> accesskit::HasPopup {
    match popup {
        HasPopup::Menu => accesskit::HasPopup::Menu,
        HasPopup::Listbox => accesskit::HasPopup::Listbox,
        HasPopup::Tree => accesskit::HasPopup::Tree,
        HasPopup::Grid => accesskit::HasPopup::Grid,
        HasPopup::Dialog => accesskit::HasPopup::Dialog,
    }
}

/// Converts a Lumina sort direction to AccessKit's.
fn convert_sort_direction(direction: SortDirection) -> accesskit::SortDirection {
    match direction {
        SortDirection::Ascending => accesskit::SortDirection::Ascending,
        SortDirection::Descending => accesskit::SortDirection::Descending,
        SortDirection::Other => accesskit::SortDirection::Other,
    }
}

/// Converts Lumina Live region to AccessKit Live.
pub(crate) fn convert_live(live: Live) -> accesskit::Live {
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
pub(crate) fn layout_rect_to_accesskit(rect: &Rect, scale_factor: f64) -> accesskit::Rect {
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
pub(crate) fn build_node(
    attrs: &AccessibilityAttrs,
    children: Vec<NodeId>,
    bounds: Option<&Rect>,
    scale_factor: f64,
) -> Node {
    // For text fields, the role carries what kind of field it is
    let role = if matches!(attrs.role, Role::TextField) {
        convert_text_field_role(attrs.multiline, attrs.password)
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

    if attrs.live != Live::Off {
        node.set_live(convert_live(attrs.live));
    }

    // A password's value is its bullets (`published_value`), never its text.
    if let Some(value) = attrs.published_value() {
        node.set_value(value.into_owned());
    } else if matches!(attrs.role, Role::Label | Role::StaticText) {
        // A label's own text is its *value* to AccessKit, whose `label` means
        // "what this node labels". Platforms read a label node's name from
        // there (`label_comes_from_value`), so text published only as a label
        // reaches a screen reader as an empty string.
        if let Some(label) = &attrs.label {
            node.set_value(label.clone());
        }
    }

    if let Some(value) = attrs.numeric_value {
        node.set_numeric_value(value);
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

    if let Some(size) = attrs.set_size {
        node.set_size_of_set(size);
    }

    if let Some(position) = attrs.position_in_set {
        node.set_position_in_set(position);
    }

    if let Some(direction) = attrs.sort_direction {
        node.set_sort_direction(convert_sort_direction(direction));
    }

    if let Some(popup) = attrs.has_popup {
        node.set_has_popup(convert_has_popup(popup));
    }

    if let Some(shortcut) = &attrs.keyboard_shortcut {
        node.set_keyboard_shortcut(shortcut.clone());
    }

    if let Some(direction) = attrs.direction {
        node.set_text_direction(match direction {
            crate::api::ResolvedDirection::Ltr => accesskit::TextDirection::LeftToRight,
            crate::api::ResolvedDirection::Rtl => accesskit::TextDirection::RightToLeft,
        });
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

        // Editable text fields advertise edit, selection, focus, and click
        // activation (VoiceOver double-tap `accessibilityActivate` dispatches
        // `Action::Click` to begin editing); non-editable fields mark
        // `read_only` so platform adapters do not expose them as editable inputs.
        if attrs.editable {
            node.add_action(accesskit::Action::SetValue);
            node.add_action(accesskit::Action::SetTextSelection);
            node.add_action(accesskit::Action::Focus);
            node.add_action(accesskit::Action::Click);
        } else {
            node.set_read_only();
        }
    }

    node
}

/// Byte-offset table for one published AccessKit `TextRun` node, mapping
/// each `character_index` (`0..=char_count`) back to the field's real text.
#[derive(Debug, Clone)]
pub(crate) struct TextRunOffsets {
    /// The `TextField` node this run belongs to.
    pub(crate) field: NodeId,
    /// Byte offset before each published character, with the offset after the
    /// last character at index `char_count`.
    pub(crate) positions: Vec<usize>,
}

/// Generates AccessKit nodes from a Lumina View tree.
///
/// This struct maintains the mapping between ViewIds and NodeIds,
/// and generates TreeUpdates for the accessibility system.
pub(crate) struct AccessibilityTreeBuilder {
    /// Mapping from ViewId to generated NodeId
    node_map: HashMap<ViewId, NodeId>,
    /// The layer and key each keyed node was built from, so an action request
    /// can be resolved against whatever trees are current when it arrives.
    node_keys: HashMap<NodeId, NodeKey>,
    /// Reverse map from published `TextRun` nodes to byte offsets in their
    /// owning field's text, updated when a tree update is sent to AccessKit.
    text_runs: HashMap<NodeId, TextRunOffsets>,
    /// What the published window node is called — the window's own title.
    window_label: Option<String>,
}

/// Where a keyed node's view is found again: its layer (`None` for the main
/// tree) and its key within that layer's tree.
#[derive(Debug, Clone)]
struct NodeKey {
    layer: Option<Cow<'static, str>>,
    key: Cow<'static, str>,
}

impl AccessibilityTreeBuilder {
    /// Creates a new tree builder.
    pub(crate) fn new() -> Self {
        Self {
            node_map: HashMap::new(),
            node_keys: HashMap::new(),
            text_runs: HashMap::new(),
            window_label: None,
        }
    }

    /// Names the published window node, so a screen reader announces the
    /// window by its title rather than as an unnamed frame.
    ///
    /// Kept across [`clear`](Self::clear), which resets node identity for a
    /// fresh update and not what the window is called.
    pub(crate) fn set_window_label(&mut self, label: impl Into<String>) {
        let label = label.into();
        self.window_label = (!label.is_empty()).then_some(label);
    }

    /// The window node's name, if it has one.
    pub(crate) fn window_label(&self) -> Option<&str> {
        self.window_label.as_deref()
    }

    /// Clears the node mapping.
    pub(crate) fn clear(&mut self) {
        self.node_map.clear();
        self.node_keys.clear();
    }

    /// Gets the NodeId for a view of the main tree (`layer: None`) or of an
    /// overlay layer, recording it (see [`node_id_for`]).
    #[cfg(test)]
    pub(crate) fn get_or_create_node_id(&mut self, layer: Option<&str>, view: &View) -> NodeId {
        let node_id = node_id_for(layer, view);
        self.record_published_node(node_id, layer, view);
        node_id
    }

    /// Records the already-claimed published `node_id` for `view`.
    ///
    /// Primary nodes (matching `node_id_for(layer, view)`) register their key so
    /// action requests survive rebuilds; disambiguated duplicate-key nodes stay
    /// addressable by `ViewId` via `node_map` without clobbering the primary key.
    pub(crate) fn record_published_node(
        &mut self,
        node_id: NodeId,
        layer: Option<&str>,
        view: &View,
    ) {
        self.node_map.insert(view.id(), node_id);
        if let Some(key) = view.get_key()
            && node_id == node_id_for(layer, view)
        {
            self.node_keys.entry(node_id).or_insert_with(|| NodeKey {
                layer: layer.map(|layer| Cow::Owned(layer.to_owned())),
                key: Cow::Owned(key.to_owned()),
            });
        }
    }

    /// The NodeId recorded for a view in the last build, if any.
    pub(crate) fn node_id(&self, view_id: ViewId) -> Option<NodeId> {
        self.node_map.get(&view_id).copied()
    }

    /// Replaces the published text-run offset table with the runs sent in the
    /// latest AccessKit update. Kept across [`clear`](Self::clear) so a
    /// discarded frame never wipes the run map AccessKit still holds.
    pub(crate) fn set_text_runs(&mut self, runs: HashMap<NodeId, TextRunOffsets>) {
        self.text_runs = runs;
    }

    fn resolve_text_position(&self, field: NodeId, position: TextPosition) -> Option<usize> {
        let run = self.text_runs.get(&position.node)?;
        if run.field != field {
            return None;
        }
        run.positions.get(position.character_index).copied()
    }

    /// Resolves an assistive technology's action request against `tree` and
    /// its overlay layers.
    ///
    /// The target is found by the layer and key its node was built from, so a
    /// request made against a tree that has since been rebuilt — as a
    /// resolver's layers are every frame — still reaches the view that took the
    /// node's place. Returns `None` for another tree, a node no longer present,
    /// or an action Lumina does not perform. Whether the view is still within
    /// reach is decided when the action is performed
    /// ([`ViewTree::perform_accessibility_action`]).
    pub(crate) fn resolve_action(
        &self,
        tree: &ViewTree,
        request: &ActionRequest,
    ) -> Option<AccessibilityAction> {
        if request.target_tree != TreeId::ROOT {
            return None;
        }
        let view = match self.node_keys.get(&request.target_node) {
            Some(NodeKey { layer, key }) => match layer {
                Some(layer) => tree.overlay(layer)?.tree.find_view_by_key(key)?,
                None => tree.find_view_by_key(key)?,
            },
            // Unkeyed views keep their ViewId, which no other tree shares.
            None => self
                .node_map
                .iter()
                .find(|(_, node)| **node == request.target_node)
                .map(|(view, _)| *view)
                .filter(|view| {
                    tree.view_at(*view).is_some()
                        || tree
                            .overlays()
                            .any(|layer| layer.tree.view_at(*view).is_some())
                })?,
        };
        match (request.action, &request.data) {
            (accesskit::Action::Click, _) => Some(AccessibilityAction::Click(view)),
            (accesskit::Action::Focus, _) => Some(AccessibilityAction::Focus(view)),
            (accesskit::Action::SetValue, Some(ActionData::Value(value))) => {
                Some(AccessibilityAction::SetValue {
                    view,
                    value: value.to_string(),
                })
            }
            (
                accesskit::Action::SetTextSelection,
                Some(ActionData::SetTextSelection(selection)),
            ) => {
                let anchor = self.resolve_text_position(request.target_node, selection.anchor)?;
                let focus = self.resolve_text_position(request.target_node, selection.focus)?;
                Some(AccessibilityAction::SetTextSelection {
                    view,
                    anchor,
                    focus,
                })
            }
            (accesskit::Action::Increment, _) => Some(AccessibilityAction::Increment(view)),
            (accesskit::Action::Decrement, _) => Some(AccessibilityAction::Decrement(view)),
            (accesskit::Action::ScrollIntoView, _) => Some(AccessibilityAction::Reveal(view)),
            (
                accesskit::Action::ScrollUp
                | accesskit::Action::ScrollDown
                | accesskit::Action::ScrollLeft
                | accesskit::Action::ScrollRight,
                _,
            ) => {
                let (step_x, step_y) = scroll_page_step(tree, view);
                let (delta_x, delta_y) = match request.action {
                    // AccessKit scroll actions name the direction the content
                    // moves: ScrollUp shifts content up (negative delta_y,
                    // revealing lower content); ScrollDown shifts content down
                    // (positive delta_y, revealing upper content).
                    accesskit::Action::ScrollUp => (0.0, -step_y),
                    accesskit::Action::ScrollDown => (0.0, step_y),
                    accesskit::Action::ScrollLeft => (-step_x, 0.0),
                    accesskit::Action::ScrollRight => (step_x, 0.0),
                    _ => (0.0, 0.0),
                };
                Some(AccessibilityAction::Scroll {
                    view,
                    delta_x,
                    delta_y,
                })
            }
            _ => None,
        }
    }
}

/// Fraction of a scroll container's viewport scrolled per assistive-technology
/// page scroll (`accessibilityScroll:` / `Action::Scroll*`), matching standard
/// screen-reader page overlap so reading context is preserved across pages.
const ACCESSIBILITY_SCROLL_PAGE_FRACTION: f32 = 0.8;
/// Fallback logical-pixel scroll step when a container has no non-zero layout
/// bounds yet.
const ACCESSIBILITY_SCROLL_FALLBACK_STEP: f32 = 240.0;
/// Minimum logical-pixel scroll step so small containers still make visible
/// progress on each assistive-technology scroll gesture.
const ACCESSIBILITY_SCROLL_MIN_STEP: f32 = 40.0;

fn scroll_page_step(tree: &ViewTree, view: ViewId) -> (f32, f32) {
    let bounds = tree
        .get_node_for_view(view)
        .and_then(|node| tree.get_layout(node).ok())
        .or_else(|| {
            tree.overlays().find_map(|layer| {
                layer
                    .tree
                    .get_node_for_view(view)
                    .and_then(|node| layer.tree.get_layout(node).ok())
            })
        });
    let axis_step = |extent: f32| {
        if extent.is_finite() && extent > 0.0 {
            (extent * ACCESSIBILITY_SCROLL_PAGE_FRACTION).max(ACCESSIBILITY_SCROLL_MIN_STEP)
        } else {
            ACCESSIBILITY_SCROLL_FALLBACK_STEP
        }
    };
    match bounds {
        Some(layout) => (axis_step(layout.size.width), axis_step(layout.size.height)),
        None => (
            ACCESSIBILITY_SCROLL_FALLBACK_STEP,
            ACCESSIBILITY_SCROLL_FALLBACK_STEP,
        ),
    }
}

impl Default for AccessibilityTreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

/// Advertises the actions a view answers ([`Advertised`]), which the node's
/// attributes alone do not show. Screen readers only offer what a node
/// advertises.
pub(crate) fn advertise_actions(node: &mut Node, actions: &Advertised) {
    if actions.click {
        node.add_action(accesskit::Action::Click);
    }
    if actions.focus {
        node.add_action(accesskit::Action::Focus);
    }
    if actions.step {
        node.add_action(accesskit::Action::Increment);
        node.add_action(accesskit::Action::Decrement);
    }
    if actions.reveal {
        node.add_action(accesskit::Action::ScrollIntoView);
    }
    if actions.scroll {
        node.add_action(accesskit::Action::ScrollUp);
        node.add_action(accesskit::Action::ScrollDown);
        node.add_action(accesskit::Action::ScrollLeft);
        node.add_action(accesskit::Action::ScrollRight);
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

    /// A trigger says what kind of thing it opens, so a reader hears "menu
    /// button" rather than "button".
    #[test]
    fn a_trigger_publishes_what_it_opens() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::Button)
            .label("Theme")
            .has_popup(HasPopup::Menu);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.has_popup(), Some(accesskit::HasPopup::Menu));
        assert_eq!(
            build_node(&AccessibilityAttrs::new(), vec![], None, 1.0).has_popup(),
            None
        );
    }

    /// A password field is published as one — AT-SPI's `PasswordText` — with
    /// one bullet per character as its value: a reader can count them, and
    /// the text never reaches the bus.
    #[test]
    fn a_password_field_publishes_one_bullet_per_character() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Password")
            .editable(true)
            .value("hunter2")
            .password(true);

        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.role(), AkRole::PasswordInput);
        assert_eq!(node.value(), Some("\u{2022}".repeat(7).as_str()));
        assert_eq!(node.label(), Some("Password"));
        assert!(
            node.supports_action(accesskit::Action::SetValue),
            "typing into it must still work"
        );
    }

    /// Static text reaches a screen reader through the node's value: AccessKit
    /// reads a label node's platform name from there, not from `label`.
    #[test]
    fn a_labels_text_is_published_as_its_value() {
        for role in [Role::Label, Role::StaticText] {
            let attrs = AccessibilityAttrs::new().label("Status: Ready").role(role);
            let node = build_node(&attrs, vec![], None, 1.0);
            assert_eq!(node.value(), Some("Status: Ready"), "{role:?}");
            assert_eq!(node.label(), Some("Status: Ready"), "{role:?}");
        }

        let described = AccessibilityAttrs::new()
            .label("Volume")
            .role(Role::Label)
            .value("60%");
        assert_eq!(
            build_node(&described, vec![], None, 1.0).value(),
            Some("60%")
        );

        let button = AccessibilityAttrs::new().label("Save").role(Role::Button);
        assert_eq!(build_node(&button, vec![], None, 1.0).value(), None);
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
    fn a_keyed_view_keeps_its_node_id_across_rebuilds() {
        // Two builds of the same view get different ViewIds and one node id.
        let first = View::new().key("save");
        let second = View::new().key("save");
        assert_ne!(first.id(), second.id());
        assert_eq!(node_id_for(None, &first), node_id_for(None, &second));
        assert_ne!(
            node_id_for(None, &first),
            node_id_for(None, &View::new().key("open"))
        );
    }

    /// Each tree scopes its own keys, so the same key in an overlay layer is
    /// another node — two nodes sharing an id make an update AccessKit rejects.
    #[test]
    fn a_layer_scopes_the_keys_it_repeats() {
        let save = View::new().key("save");
        assert_ne!(node_id_for(None, &save), node_id_for(Some("dialog"), &save));
        assert_ne!(
            node_id_for(Some("dialog"), &save),
            node_id_for(Some("menu"), &save)
        );
        assert_eq!(
            node_id_for(Some("dialog"), &save),
            node_id_for(Some("dialog"), &View::new().key("save")),
            "stable across the layer's rebuilds"
        );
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

    /// A builder that has seen every view of `tree`, as a published update has.
    fn builder_for(tree: &ViewTree) -> AccessibilityTreeBuilder {
        let mut builder = AccessibilityTreeBuilder::new();
        tree.for_each_view(|view| {
            builder.get_or_create_node_id(None, view);
        });
        builder
    }

    fn laid_out(root: View) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree
    }

    fn request(
        builder: &AccessibilityTreeBuilder,
        view: ViewId,
        action: accesskit::Action,
    ) -> ActionRequest {
        ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: builder.node_id(view).expect("a published node"),
            data: None,
        }
    }

    #[test]
    fn an_action_reaches_the_view_that_replaced_its_node_after_a_rebuild() {
        let root = || View::new().child(View::new().key("save").role(Role::Button));
        let published = laid_out(root());
        let builder = builder_for(&published);
        let old_save = published.find_view_by_key("save").expect("save");
        let click = request(&builder, old_save, accesskit::Action::Click);

        let mut current = published;
        current.set_root(root()).expect("rebuild");
        let new_save = current.find_view_by_key("save").expect("save");
        assert_ne!(old_save, new_save);

        assert_eq!(
            builder.resolve_action(&current, &click),
            Some(AccessibilityAction::Click(new_save))
        );
    }

    #[test]
    fn set_value_carries_its_text_and_focus_resolves() {
        let tree = laid_out(View::new().child(View::new().key("name").role(Role::TextField)));
        let builder = builder_for(&tree);
        let name = tree.find_view_by_key("name").expect("name");

        let mut set = request(&builder, name, accesskit::Action::SetValue);
        set.data = Some(ActionData::Value("Ada".into()));
        assert_eq!(
            builder.resolve_action(&tree, &set),
            Some(AccessibilityAction::SetValue {
                view: name,
                value: "Ada".into()
            })
        );
        let focus = request(&builder, name, accesskit::Action::Focus);
        assert_eq!(
            builder.resolve_action(&tree, &focus),
            Some(AccessibilityAction::Focus(name))
        );
    }

    #[test]
    fn requests_lumina_cannot_honour_resolve_to_nothing() {
        let tree = laid_out(View::new().child(View::new().key("save")));
        let builder = builder_for(&tree);
        let save = tree.find_view_by_key("save").expect("save");

        let expand = request(&builder, save, accesskit::Action::Expand);
        assert_eq!(
            builder.resolve_action(&tree, &expand),
            None,
            "unperformed action"
        );

        let mut value_without_text = request(&builder, save, accesskit::Action::SetValue);
        value_without_text.data = None;
        assert_eq!(builder.resolve_action(&tree, &value_without_text), None);

        let mut elsewhere = request(&builder, save, accesskit::Action::Click);
        elsewhere.target_tree = TreeId(accesskit::Uuid::from_u128(7));
        assert_eq!(
            builder.resolve_action(&tree, &elsewhere),
            None,
            "another tree"
        );

        let gone = laid_out(View::new().child(View::new().key("open")));
        let click = request(&builder, save, accesskit::Action::Click);
        assert_eq!(
            builder.resolve_action(&gone, &click),
            None,
            "node no longer present"
        );
    }

    #[test]
    fn tree_builder_mapping() {
        let mut builder = AccessibilityTreeBuilder::new();
        let first = View::new().key("one");
        let second = View::new().key("two");

        let node_id1 = builder.get_or_create_node_id(None, &first);
        let node_id2 = builder.get_or_create_node_id(None, &second);

        assert_eq!(builder.get_or_create_node_id(None, &first), node_id1);
        assert_eq!(builder.node_id(first.id()), Some(node_id1));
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
        // Editable text field should advertise SetValue, SetTextSelection, and Focus
        assert!(node.supports_action(accesskit::Action::SetValue));
        assert!(node.supports_action(accesskit::Action::SetTextSelection));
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

    /// A row says where it stands and how far the set runs, so a reader hears
    /// "4 of 900" rather than the fourth of the handful on screen.
    #[test]
    fn in_set_publishes_position_and_total() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::ListItem)
            .in_set(3, 900);
        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.position_in_set(), Some(3));
        assert_eq!(node.size_of_set(), Some(900));
    }

    /// AT-SPI reads the total from an ancestor, never from the item, so a list
    /// that declares it only on its rows leaves the container silent.
    #[test]
    fn set_size_publishes_on_a_container() {
        let attrs = AccessibilityAttrs::new().role(Role::List).set_size(900);
        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.size_of_set(), Some(900));
        assert_eq!(node.position_in_set(), None);
    }

    #[test]
    fn sort_direction_publishes() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::ColumnHeader)
            .label("Name")
            .sort_direction(SortDirection::Descending);
        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(
            node.sort_direction(),
            Some(accesskit::SortDirection::Descending)
        );
    }

    /// An unsorted column carries no direction: the absence is what says
    /// "sortable, not sorted".
    #[test]
    fn unsorted_column_publishes_no_direction() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::ColumnHeader)
            .label("Name");
        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.sort_direction(), None);
    }

    #[test]
    fn new_roles_reach_accesskit() {
        assert_eq!(convert_role(Role::Switch), AkRole::Switch);
        assert_eq!(convert_role(Role::ComboBox), AkRole::ComboBox);
        assert_eq!(convert_role(Role::Table), AkRole::Table);
        assert_eq!(convert_role(Role::Row), AkRole::Row);
        assert_eq!(convert_role(Role::Cell), AkRole::Cell);
        assert_eq!(convert_role(Role::ColumnHeader), AkRole::ColumnHeader);
        assert_eq!(convert_role(Role::TabList), AkRole::TabList);
        assert_eq!(convert_role(Role::Status), AkRole::Status);
        assert_eq!(convert_role(Role::Tooltip), AkRole::Tooltip);
        assert_eq!(convert_role(Role::ScrollView), AkRole::ScrollView);
        assert_eq!(convert_role(Role::ScrollBar), AkRole::ScrollBar);
    }

    /// A scrollbar's position is a number in a range, the same shape a slider
    /// reports — that is how a reader hears how far down a view is scrolled.
    #[test]
    fn set_text_selection_resolves_across_rebuilds_and_rejects_bad_targets() {
        let root = || {
            View::new()
                .child(View::new().key("first").role(Role::TextField))
                .child(View::new().key("second").role(Role::TextField))
        };
        let mut tree = laid_out(root());
        let mut builder = builder_for(&tree);
        let first = tree.find_view_by_key("first").expect("first");
        let second = tree.find_view_by_key("second").expect("second");
        let first_node = builder.node_id(first).expect("first node");
        let second_node = builder.node_id(second).expect("second node");
        let run0 = NodeId(PublishedNodeId::for_text_run(PublishedNodeId(first_node.0), 0).0);
        let run1 = NodeId(PublishedNodeId::for_text_run(PublishedNodeId(first_node.0), 1).0);
        let other_run = NodeId(PublishedNodeId::for_text_run(PublishedNodeId(second_node.0), 0).0);

        builder.set_text_runs(HashMap::from([
            (
                run0,
                TextRunOffsets {
                    field: first_node,
                    positions: vec![0, 1, 2, 3],
                },
            ),
            (
                run1,
                TextRunOffsets {
                    field: first_node,
                    positions: vec![3, 4, 5],
                },
            ),
            (
                other_run,
                TextRunOffsets {
                    field: second_node,
                    positions: vec![0, 1],
                },
            ),
        ]));

        // Rebuild replaces ViewIds; key lookup and text_runs survive.
        tree.set_root(root()).expect("rebuild");
        let new_first = tree.find_view_by_key("first").expect("first");
        assert_ne!(first, new_first);

        let mut req = ActionRequest {
            action: accesskit::Action::SetTextSelection,
            target_tree: TreeId::ROOT,
            target_node: first_node,
            data: Some(ActionData::SetTextSelection(accesskit::TextSelection {
                anchor: TextPosition {
                    node: run1,
                    character_index: 2,
                },
                focus: TextPosition {
                    node: run0,
                    character_index: 1,
                },
            })),
        };
        assert_eq!(
            builder.resolve_action(&tree, &req),
            Some(AccessibilityAction::SetTextSelection {
                view: new_first,
                anchor: 5,
                focus: 1,
            })
        );

        // A run belonging to another field is rejected.
        req.data = Some(ActionData::SetTextSelection(accesskit::TextSelection {
            anchor: TextPosition {
                node: other_run,
                character_index: 0,
            },
            focus: TextPosition {
                node: run0,
                character_index: 1,
            },
        }));
        assert_eq!(builder.resolve_action(&tree, &req), None);

        // Out-of-bounds character index is rejected.
        req.data = Some(ActionData::SetTextSelection(accesskit::TextSelection {
            anchor: TextPosition {
                node: run0,
                character_index: 99,
            },
            focus: TextPosition {
                node: run0,
                character_index: 0,
            },
        }));
        assert_eq!(builder.resolve_action(&tree, &req), None);

        // Missing data is rejected.
        req.data = None;
        assert_eq!(builder.resolve_action(&tree, &req), None);
    }

    #[test]
    fn scrollbar_publishes_its_position_as_a_number() {
        let attrs = AccessibilityAttrs::new()
            .role(Role::ScrollBar)
            .label("Vertical scrollbar")
            .number(320.0, 0.0, 1200.0);
        let node = build_node(&attrs, vec![], None, 1.0);

        assert_eq!(node.role(), AkRole::ScrollBar);
        assert_eq!(node.numeric_value(), Some(320.0));
        assert_eq!(node.min_numeric_value(), Some(0.0));
        assert_eq!(node.max_numeric_value(), Some(1200.0));
    }

    #[test]
    fn editable_and_readonly_text_fields_advertise_accurate_semantics() {
        let editable = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Name")
            .editable(true);
        let editable_node = build_node(&editable, vec![], None, 1.0);
        assert!(!editable_node.is_read_only());
        assert!(editable_node.supports_action(accesskit::Action::Click));
        assert!(editable_node.supports_action(accesskit::Action::Focus));
        assert!(editable_node.supports_action(accesskit::Action::SetValue));
        assert!(editable_node.supports_action(accesskit::Action::SetTextSelection));

        let readonly = AccessibilityAttrs::new()
            .role(Role::TextField)
            .label("Read-only")
            .editable(false);
        let readonly_node = build_node(&readonly, vec![], None, 1.0);
        assert!(readonly_node.is_read_only());
        assert!(!readonly_node.supports_action(accesskit::Action::SetValue));
        assert!(!readonly_node.supports_action(accesskit::Action::SetTextSelection));
    }

    #[test]
    fn scroll_actions_resolve_with_viewport_page_step_and_sign_convention() {
        let scroller = View::new()
            .key("scroller")
            .role(Role::ScrollView)
            .style(crate::api::Style::new().width(300.0).height(500.0))
            .on_scroll(|_| crate::api::EventResult::Consume);
        let mut tree = ViewTree::new(scroller).expect("tree");
        tree.compute_layout(300.0, 500.0).expect("layout");
        let view = tree.find_view_by_key("scroller").expect("scroller");

        let mut builder = AccessibilityTreeBuilder::new();
        let node_id = builder.get_or_create_node_id(None, tree.root());

        let resolve = |action| {
            builder.resolve_action(
                &tree,
                &ActionRequest {
                    action,
                    target_tree: TreeId::ROOT,
                    target_node: node_id,
                    data: None,
                },
            )
        };

        assert_eq!(
            resolve(accesskit::Action::ScrollUp),
            Some(AccessibilityAction::Scroll {
                view,
                delta_x: 0.0,
                delta_y: -400.0,
            })
        );
        assert_eq!(
            resolve(accesskit::Action::ScrollDown),
            Some(AccessibilityAction::Scroll {
                view,
                delta_x: 0.0,
                delta_y: 400.0,
            })
        );
        assert_eq!(
            resolve(accesskit::Action::ScrollLeft),
            Some(AccessibilityAction::Scroll {
                view,
                delta_x: -240.0,
                delta_y: 0.0,
            })
        );
        assert_eq!(
            resolve(accesskit::Action::ScrollRight),
            Some(AccessibilityAction::Scroll {
                view,
                delta_x: 240.0,
                delta_y: 0.0,
            })
        );
    }
}
