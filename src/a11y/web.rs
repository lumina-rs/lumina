//! Web accessibility bridge using ARIA attributes.
//!
//! This module provides browser-based accessibility support by syncing
//! Lumina's accessibility tree to DOM elements with ARIA attributes.
//! Screen readers can then navigate the application using standard
//! browser accessibility APIs.
//!
//! # How It Works
//!
//! The [`WebAccessibilityBridge`] maintains a set of visually-hidden DOM elements
//! that mirror the Lumina accessibility tree. These elements are positioned
//! offscreen but remain accessible to assistive technologies.
//!
//! # Example
//!
//! ```javascript
//! // Create a container for accessibility elements
//! const container = document.createElement('div');
//! container.id = 'lumina-a11y';
//! document.body.appendChild(container);
//!
//! // In Rust, create the bridge
//! let bridge = WebAccessibilityBridge::new(container)?;
//!
//! // Sync accessibility state each frame
//! bridge.sync(&accessibility_nodes);
//! ```

use web_sys::{Document, Element};

use crate::a11y::node::{AccessibilityAttrs, HasPopup, Live, Role, SortDirection};

/// Error type for web accessibility operations.
#[derive(Debug, Clone, thiserror::Error)]
pub enum WebA11yError {
    /// No window object available (not in browser context)
    #[error("No window object available - not running in a browser context")]
    NoWindow,

    /// No document object available
    #[error("No document object available")]
    NoDocument,

    /// Failed to create an element
    #[error("Failed to create DOM element")]
    ElementCreationFailed,

    /// Failed to set an attribute
    #[error("Failed to set attribute: {0}")]
    AttributeSetFailed(String),

    /// Failed to append a child element
    #[error("Failed to append child element to container")]
    AppendChildFailed,
}

/// Result type for web accessibility operations.
pub type WebA11yResult<T> = Result<T, WebA11yError>;

/// Converts a Lumina [`Role`] to the corresponding ARIA role string.
///
/// `None` is a text node: [`Role::StaticText`] and [`Role::Label`] carry
/// their words as the element's content and claim nothing else. ARIA has no
/// role for that — a browser already reads an element's text — and every
/// role it does have would be a claim the text cannot support. In
/// particular `none` is *presentational*, which strips the element from the
/// accessibility tree altogether: mapping static text to it would hide every
/// caption on the page.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(role_to_aria_string(Role::Button), Some("button"));
/// assert_eq!(role_to_aria_string(Role::StaticText), None);
/// ```
pub fn role_to_aria_string(role: Role) -> Option<&'static str> {
    Some(match role {
        Role::GenericContainer => "group",
        Role::Button => "button",
        Role::Label | Role::StaticText => return None,
        Role::TextField => "textbox",
        Role::Checkbox => "checkbox",
        Role::Switch => "switch",
        Role::RadioButton => "radio",
        Role::ComboBox => "combobox",
        Role::List => "list",
        Role::ListItem => "listitem",
        Role::Table => "table",
        Role::Row => "row",
        Role::Cell => "cell",
        Role::ColumnHeader => "columnheader",
        Role::Image => "img",
        Role::Link => "link",
        // The level travels separately, as `aria-level`.
        Role::Heading { .. } => "heading",
        Role::Group => "group",
        Role::Main => "main",
        Role::Navigation => "navigation",
        Role::Search => "search",
        Role::Slider => "slider",
        Role::ProgressBar => "progressbar",
        Role::TabList => "tablist",
        Role::Tab => "tab",
        Role::TabPanel => "tabpanel",
        Role::Menu => "menu",
        Role::MenuItem => "menuitem",
        Role::Dialog => "dialog",
        Role::Alert => "alert",
        Role::Status => "status",
        Role::Tooltip => "tooltip",
        Role::Toolbar => "toolbar",
        // ARIA has no scroll-view role: a region whose content scrolls is
        // still a group, and the scrolling is the browser's to report.
        Role::ScrollView => "group",
        Role::ScrollBar => "scrollbar",
        Role::Tree => "tree",
        Role::TreeItem => "treeitem",
        // ARIA has no color-well role; the closest interactive semantic
        // (a control activated to open a picker) is a button.
        Role::ColorWell => "button",
        // The ARIA disclosure pattern is a button carrying aria-expanded.
        Role::DisclosureTriangle => "button",
    })
}

/// Converts a Lumina [`HasPopup`] to its `aria-haspopup` value, which takes
/// the same set of kinds.
pub fn has_popup_to_aria_string(popup: HasPopup) -> &'static str {
    match popup {
        HasPopup::Menu => "menu",
        HasPopup::Listbox => "listbox",
        HasPopup::Tree => "tree",
        HasPopup::Grid => "grid",
        HasPopup::Dialog => "dialog",
    }
}

/// Converts a Lumina [`SortDirection`] to its `aria-sort` value.
///
/// `aria-sort="none"` has no counterpart here: a column that is not sorted
/// carries no direction, and the attribute is then absent.
pub fn sort_direction_to_aria_string(direction: SortDirection) -> &'static str {
    match direction {
        SortDirection::Ascending => "ascending",
        SortDirection::Descending => "descending",
        SortDirection::Other => "other",
    }
}

/// Converts a Lumina [`Live`] region setting to the corresponding ARIA live value.
///
/// # Examples
///
/// ```ignore
/// assert_eq!(live_to_aria_string(Live::Off), "off");
/// assert_eq!(live_to_aria_string(Live::Polite), "polite");
/// assert_eq!(live_to_aria_string(Live::Assertive), "assertive");
/// ```
pub fn live_to_aria_string(live: Live) -> &'static str {
    match live {
        Live::Off => "off",
        Live::Polite => "polite",
        Live::Assertive => "assertive",
    }
}

/// CSS styles for visually hiding accessibility elements while keeping them
/// accessible to screen readers.
const VISUALLY_HIDDEN_STYLE: &str = "\
    position: absolute; \
    left: -10000px; \
    top: auto; \
    width: 1px; \
    height: 1px; \
    overflow: hidden; \
    clip: rect(0, 0, 0, 0); \
    white-space: nowrap; \
    border: 0;";

/// Syncs Lumina's accessibility tree to DOM ARIA attributes.
///
/// This bridge creates visually-hidden DOM elements that mirror the
/// accessibility attributes of Lumina views. Screen readers interact
/// with these elements while the user sees the GPU-rendered canvas.
///
/// # Thread Safety
///
/// This type is not `Send` or `Sync` because it holds references to
/// DOM elements which are single-threaded in JavaScript.
///
/// # Example
///
/// ```ignore
/// use lumina::a11y::{AccessibilityAttrs, Role, WebAccessibilityBridge};
///
/// // Get the container element
/// let container = document.get_element_by_id("a11y-container").unwrap();
///
/// // Create the bridge
/// let mut bridge = WebAccessibilityBridge::new(container)?;
///
/// // Sync accessibility state
/// let nodes = vec![
///     AccessibilityAttrs::new()
///         .role(Role::Button)
///         .label("Submit Form"),
/// ];
/// bridge.sync(&nodes)?;
/// ```
pub struct WebAccessibilityBridge {
    /// Container element where shadow a11y nodes are placed
    container: Element,
    /// Currently created shadow nodes
    shadow_nodes: Vec<Element>,
    /// Cached document reference
    document: Document,
}

impl WebAccessibilityBridge {
    /// Creates a new accessibility bridge attached to a container element.
    ///
    /// The container element should be added to the DOM (typically in the body)
    /// and will hold the visually-hidden accessibility elements.
    ///
    /// # Arguments
    ///
    /// * `container` - The DOM element that will contain accessibility nodes
    ///
    /// # Errors
    ///
    /// Returns an error if the document cannot be accessed.
    pub fn new(container: Element) -> WebA11yResult<Self> {
        let document = web_sys::window()
            .ok_or(WebA11yError::NoWindow)?
            .document()
            .ok_or(WebA11yError::NoDocument)?;

        Ok(Self {
            container,
            shadow_nodes: Vec::new(),
            document,
        })
    }

    /// Creates a new accessibility bridge with a fresh container element.
    ///
    /// This convenience method creates a new container div element and
    /// appends it to the document body. The container is styled to be
    /// invisible but accessible.
    ///
    /// # Arguments
    ///
    /// * `container_id` - The DOM ID to assign to the container element
    ///
    /// # Errors
    ///
    /// Returns an error if the container cannot be created or appended.
    pub fn create_with_container(container_id: &str) -> WebA11yResult<Self> {
        let window = web_sys::window().ok_or(WebA11yError::NoWindow)?;
        let document = window.document().ok_or(WebA11yError::NoDocument)?;
        let body = document.body().ok_or(WebA11yError::NoDocument)?;

        // Create the container
        let container = document
            .create_element("div")
            .map_err(|_| WebA11yError::ElementCreationFailed)?;

        container.set_id(container_id);

        // Set ARIA attributes on container
        container
            .set_attribute("aria-hidden", "false")
            .map_err(|_| WebA11yError::AttributeSetFailed("aria-hidden".to_string()))?;

        container
            .set_attribute("role", "application")
            .map_err(|_| WebA11yError::AttributeSetFailed("role".to_string()))?;

        container
            .set_attribute("aria-label", "Lumina Application")
            .map_err(|_| WebA11yError::AttributeSetFailed("aria-label".to_string()))?;

        // Append to body
        body.append_child(&container)
            .map_err(|_| WebA11yError::AppendChildFailed)?;

        Ok(Self {
            container,
            shadow_nodes: Vec::new(),
            document,
        })
    }

    /// Updates the DOM with the current accessibility state.
    ///
    /// This method removes all previously created accessibility elements
    /// and creates new ones based on the provided attributes. Call this
    /// whenever the accessibility tree changes.
    ///
    /// # Arguments
    ///
    /// * `nodes` - Slice of accessibility attributes to sync to the DOM
    ///
    /// # Errors
    ///
    /// Returns an error if DOM manipulation fails.
    ///
    /// # Performance
    ///
    /// This method clears and recreates all nodes on each call. For
    /// large trees with frequent updates, consider implementing
    /// differential updates in the future.
    pub fn sync(&mut self, nodes: &[AccessibilityAttrs]) -> WebA11yResult<()> {
        // Clear previous shadow nodes
        self.clear()?;

        // Create new shadow nodes for each accessibility entry
        for attrs in nodes {
            // Skip hidden elements
            if attrs.hidden {
                continue;
            }

            let elem = self.create_a11y_element(attrs)?;
            self.container
                .append_child(&elem)
                .map_err(|_| WebA11yError::AppendChildFailed)?;
            self.shadow_nodes.push(elem);
        }

        Ok(())
    }

    /// Clears all accessibility nodes from the container.
    ///
    /// # Errors
    ///
    /// Returns an error if DOM manipulation fails.
    pub fn clear(&mut self) -> WebA11yResult<()> {
        for node in self.shadow_nodes.drain(..) {
            node.remove();
        }
        Ok(())
    }

    /// Returns the number of currently active accessibility nodes.
    pub fn node_count(&self) -> usize {
        self.shadow_nodes.len()
    }

    /// Returns a reference to the container element.
    pub fn container(&self) -> &Element {
        &self.container
    }

    /// Creates a single accessibility element from attributes.
    fn create_a11y_element(&self, attrs: &AccessibilityAttrs) -> WebA11yResult<Element> {
        // Use appropriate element type based on role
        let tag_name = self.element_tag_for_role(attrs.role);
        let elem = self
            .document
            .create_element(tag_name)
            .map_err(|_| WebA11yError::ElementCreationFailed)?;

        if let Some(role) = role_to_aria_string(attrs.role) {
            elem.set_attribute("role", role)
                .map_err(|_| WebA11yError::AttributeSetFailed("role".to_string()))?;
        }

        // Set label (aria-label)
        if let Some(label) = &attrs.label {
            elem.set_attribute("aria-label", label)
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-label".to_string()))?;

            // Also set text content for screen readers that prefer it
            elem.set_text_content(Some(label));
        }

        // Set description (aria-description or aria-describedby with hidden text)
        if let Some(desc) = &attrs.description {
            elem.set_attribute("aria-description", desc)
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-description".to_string()))?;
        }

        if attrs.disabled {
            elem.set_attribute("aria-disabled", "true")
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-disabled".to_string()))?;
        }

        if attrs.live != Live::Off {
            elem.set_attribute("aria-live", live_to_aria_string(attrs.live))
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-live".to_string()))?;
        }

        if let Some(value) = &attrs.value {
            elem.set_attribute("aria-valuenow", value)
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-valuenow".to_string()))?;
        }

        if let Some(min) = attrs.value_min {
            elem.set_attribute("aria-valuemin", &min.to_string())
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-valuemin".to_string()))?;
        }
        if let Some(max) = attrs.value_max {
            elem.set_attribute("aria-valuemax", &max.to_string())
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-valuemax".to_string()))?;
        }

        if let Some(expanded) = attrs.expanded {
            elem.set_attribute("aria-expanded", if expanded { "true" } else { "false" })
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-expanded".to_string()))?;
        }

        if let Some(selected) = attrs.selected {
            elem.set_attribute("aria-selected", if selected { "true" } else { "false" })
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-selected".to_string()))?;
        }

        if let Some(checked) = attrs.checked {
            elem.set_attribute("aria-checked", if checked { "true" } else { "false" })
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-checked".to_string()))?;
        }

        if attrs.required {
            elem.set_attribute("aria-required", "true")
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-required".to_string()))?;
        }

        if let Some(popup) = attrs.has_popup {
            elem.set_attribute("aria-haspopup", has_popup_to_aria_string(popup))
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-haspopup".to_string()))?;
        }

        if let Some(shortcut) = &attrs.keyboard_shortcut {
            elem.set_attribute("aria-keyshortcuts", shortcut)
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-keyshortcuts".to_string()))?;
        }

        if let Role::Heading { level } = attrs.role {
            elem.set_attribute("aria-level", &level.to_string())
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-level".to_string()))?;
        }

        if let Some(size) = attrs.set_size {
            elem.set_attribute("aria-setsize", &size.to_string())
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-setsize".to_string()))?;
        }

        // ARIA counts a set from one where AccessKit counts from zero.
        if let Some(position) = attrs.position_in_set {
            elem.set_attribute("aria-posinset", &(position + 1).to_string())
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-posinset".to_string()))?;
        }

        if let Some(direction) = attrs.sort_direction {
            elem.set_attribute("aria-sort", sort_direction_to_aria_string(direction))
                .map_err(|_| WebA11yError::AttributeSetFailed("aria-sort".to_string()))?;
        }

        // =====================================================================
        // Text Field Properties (WASM/ARIA)
        // =====================================================================

        if matches!(attrs.role, Role::TextField) {
            // Multiline text areas
            if attrs.multiline {
                elem.set_attribute("aria-multiline", "true")
                    .map_err(|_| WebA11yError::AttributeSetFailed("aria-multiline".to_string()))?;
            }

            // Placeholder text
            if let Some(placeholder) = &attrs.placeholder {
                // Use aria-placeholder for consistency with custom textboxes
                elem.set_attribute("aria-placeholder", placeholder)
                    .map_err(|_| {
                        WebA11yError::AttributeSetFailed("aria-placeholder".to_string())
                    })?;
            }

            // Editable state - use contenteditable for proper screen reader behavior
            if attrs.editable {
                elem.set_attribute("contenteditable", "true")
                    .map_err(|_| WebA11yError::AttributeSetFailed("contenteditable".to_string()))?;
            } else {
                elem.set_attribute("aria-readonly", "true")
                    .map_err(|_| WebA11yError::AttributeSetFailed("aria-readonly".to_string()))?;
            }

            // Note: Text selection (cursor position) cannot be directly exposed
            // to screen readers via ARIA in the same way as AccessKit.
            // For screen readers on the web, the browser handles selection state
            // automatically when using contenteditable or input elements.
            // The text_selection attribute is primarily for desktop accessibility.
        }

        // Apply visually hidden styles
        elem.set_attribute("style", VISUALLY_HIDDEN_STYLE)
            .map_err(|_| WebA11yError::AttributeSetFailed("style".to_string()))?;

        // Set tabindex for focusable elements
        if self.is_focusable_role(attrs.role) && !attrs.disabled {
            elem.set_attribute("tabindex", "0")
                .map_err(|_| WebA11yError::AttributeSetFailed("tabindex".to_string()))?;
        }

        Ok(elem)
    }

    /// Returns the appropriate HTML element tag for a role.
    ///
    /// Using semantic HTML elements where possible improves accessibility
    /// baseline behavior. Only elements HTML still defines qualify:
    /// `<menuitem>` was removed from the language and parses as an unknown
    /// element, so a menu item is a `div` carrying `role="menuitem"`.
    fn element_tag_for_role(&self, role: Role) -> &'static str {
        match role {
            Role::Button => "button",
            Role::Link => "a",
            Role::TextField => "input",
            Role::Checkbox => "input",
            Role::RadioButton => "input",
            Role::Heading { .. } => "div", // We'll set aria-level
            Role::List => "ul",
            Role::ListItem => "li",
            Role::Image => "img",
            Role::Main => "main",
            Role::Navigation => "nav",
            Role::Search => "search",
            Role::Menu => "menu",
            Role::Dialog => "dialog",
            Role::Alert => "div",
            Role::ProgressBar => "progress",
            _ => "div",
        }
    }

    /// Returns whether a role is typically focusable.
    fn is_focusable_role(&self, role: Role) -> bool {
        matches!(
            role,
            Role::Button
                | Role::Link
                | Role::TextField
                | Role::Checkbox
                | Role::Switch
                | Role::RadioButton
                | Role::ComboBox
                | Role::Slider
                | Role::Tab
                | Role::MenuItem
                | Role::TreeItem
                | Role::ColorWell
                | Role::DisclosureTriangle
        )
    }
}

impl Drop for WebAccessibilityBridge {
    fn drop(&mut self) {
        // Clean up all shadow nodes when the bridge is dropped
        let _ = self.clear();
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Helper to create a test container
    fn create_test_container(id: &str) -> Element {
        let document = web_sys::window().unwrap().document().unwrap();
        let container = document.create_element("div").unwrap();
        container.set_id(id);
        document.body().unwrap().append_child(&container).unwrap();
        container
    }

    /// Helper to clean up a test container
    fn cleanup_container(container: &Element) {
        container.remove();
    }

    #[wasm_bindgen_test]
    fn role_to_aria_string_button() {
        assert_eq!(role_to_aria_string(Role::Button), Some("button"));
    }

    #[wasm_bindgen_test]
    fn role_to_aria_string_slider() {
        assert_eq!(role_to_aria_string(Role::Slider), Some("slider"));
    }

    #[wasm_bindgen_test]
    fn role_to_aria_string_heading() {
        assert_eq!(
            role_to_aria_string(Role::Heading { level: 1 }),
            Some("heading")
        );
        assert_eq!(
            role_to_aria_string(Role::Heading { level: 3 }),
            Some("heading")
        );
    }

    /// Text claims no role: `none` would be presentational and remove the
    /// element from the accessibility tree, hiding every caption on the page.
    /// The words are the element's content, which is what a browser reads
    /// and what a caption relation points at.
    #[wasm_bindgen_test]
    fn static_text_is_a_text_node_with_no_role() {
        let container = create_test_container("static-text-test");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        bridge
            .sync(&[
                AccessibilityAttrs::new()
                    .role(Role::StaticText)
                    .label("Ready to save"),
                AccessibilityAttrs::new().role(Role::Label).label("Volume"),
            ])
            .unwrap();

        let children = container.children();
        let text = children.item(0).expect("static text");
        let label = children.item(1).expect("label");
        assert_eq!(text.get_attribute("role"), None, "presentational hides it");
        assert_eq!(text.text_content().as_deref(), Some("Ready to save"));
        assert_eq!(label.get_attribute("role"), None);
        assert_eq!(label.text_content().as_deref(), Some("Volume"));

        cleanup_container(&container);
    }

    /// `<menuitem>` is no longer HTML — a browser parses it as an unknown
    /// element — so a menu item is a `div` whose semantics come from ARIA.
    #[wasm_bindgen_test]
    fn a_menu_item_is_a_div_with_the_aria_role() {
        let container = create_test_container("menuitem-test");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        bridge
            .sync(&[AccessibilityAttrs::new().role(Role::MenuItem).label("Cut")])
            .unwrap();

        let item = container.first_element_child().expect("menu item");
        assert_eq!(item.tag_name().to_lowercase(), "div");
        assert_eq!(item.get_attribute("role").as_deref(), Some("menuitem"));

        cleanup_container(&container);
    }

    /// The roles the widget set publishes beyond the originals, each at the
    /// ARIA name a browser knows it by.
    #[wasm_bindgen_test]
    fn role_to_aria_string_widget_roles() {
        assert_eq!(role_to_aria_string(Role::Switch), Some("switch"));
        assert_eq!(role_to_aria_string(Role::ComboBox), Some("combobox"));
        assert_eq!(role_to_aria_string(Role::Table), Some("table"));
        assert_eq!(role_to_aria_string(Role::Row), Some("row"));
        assert_eq!(role_to_aria_string(Role::Cell), Some("cell"));
        assert_eq!(
            role_to_aria_string(Role::ColumnHeader),
            Some("columnheader")
        );
        assert_eq!(role_to_aria_string(Role::TabList), Some("tablist"));
        assert_eq!(role_to_aria_string(Role::Status), Some("status"));
        assert_eq!(role_to_aria_string(Role::Tooltip), Some("tooltip"));
        assert_eq!(role_to_aria_string(Role::ScrollBar), Some("scrollbar"));
    }

    #[wasm_bindgen_test]
    fn sort_direction_to_aria_string_all_values() {
        assert_eq!(
            sort_direction_to_aria_string(SortDirection::Ascending),
            "ascending"
        );
        assert_eq!(
            sort_direction_to_aria_string(SortDirection::Descending),
            "descending"
        );
        assert_eq!(sort_direction_to_aria_string(SortDirection::Other), "other");
    }

    /// ARIA counts a set from one where AccessKit counts from zero, so the
    /// fourth row is `aria-posinset="4"`.
    #[wasm_bindgen_test]
    fn bridge_sets_set_position_one_based() {
        let container = create_test_container("posinset-test");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let attrs = AccessibilityAttrs::new()
            .role(Role::ListItem)
            .label("Row")
            .in_set(3, 900);
        bridge.sync(&[attrs]).unwrap();

        let element = container.first_element_child().expect("one node");
        assert_eq!(element.get_attribute("aria-posinset").as_deref(), Some("4"));
        assert_eq!(
            element.get_attribute("aria-setsize").as_deref(),
            Some("900")
        );

        cleanup_container(&container);
    }

    /// A sorted column says which way; an unsorted one says nothing at all.
    #[wasm_bindgen_test]
    fn bridge_sets_sort_direction_only_when_sorted() {
        let container = create_test_container("sort-test");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        bridge
            .sync(&[
                AccessibilityAttrs::new()
                    .role(Role::ColumnHeader)
                    .label("Name")
                    .sort_direction(SortDirection::Ascending),
                AccessibilityAttrs::new()
                    .role(Role::ColumnHeader)
                    .label("Size"),
            ])
            .unwrap();

        let children = container.children();
        let sorted = children.item(0).expect("first header");
        let unsorted = children.item(1).expect("second header");
        assert_eq!(
            sorted.get_attribute("aria-sort").as_deref(),
            Some("ascending")
        );
        assert_eq!(unsorted.get_attribute("aria-sort"), None);

        cleanup_container(&container);
    }

    /// `aria-haspopup` takes the same kinds AccessKit does, so a trigger says
    /// the same thing on both targets.
    #[wasm_bindgen_test]
    fn has_popup_to_aria_string_all_values() {
        assert_eq!(has_popup_to_aria_string(HasPopup::Menu), "menu");
        assert_eq!(has_popup_to_aria_string(HasPopup::Listbox), "listbox");
        assert_eq!(has_popup_to_aria_string(HasPopup::Tree), "tree");
        assert_eq!(has_popup_to_aria_string(HasPopup::Grid), "grid");
        assert_eq!(has_popup_to_aria_string(HasPopup::Dialog), "dialog");
    }

    /// A trigger's popup kind reaches the DOM as `aria-haspopup`.
    #[wasm_bindgen_test]
    fn bridge_sets_has_popup() {
        let container = create_test_container("haspopup-test");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let attrs = AccessibilityAttrs::new()
            .role(Role::Button)
            .label("Theme")
            .has_popup(HasPopup::Menu);
        bridge.sync(&[attrs]).unwrap();

        let element = container.first_element_child().expect("one node");
        assert_eq!(
            element.get_attribute("aria-haspopup").as_deref(),
            Some("menu")
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn live_to_aria_string_all_values() {
        assert_eq!(live_to_aria_string(Live::Off), "off");
        assert_eq!(live_to_aria_string(Live::Polite), "polite");
        assert_eq!(live_to_aria_string(Live::Assertive), "assertive");
    }

    #[wasm_bindgen_test]
    fn bridge_creation() {
        let container = create_test_container("a11y-test-1");
        let result = WebAccessibilityBridge::new(container.clone());
        assert!(result.is_ok());
        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_create_with_container() {
        let result = WebAccessibilityBridge::create_with_container("a11y-auto-container");
        assert!(result.is_ok());

        let bridge = result.unwrap();
        let container = bridge.container();

        // Verify container was created with correct attributes
        assert_eq!(
            container.get_attribute("role"),
            Some("application".to_string())
        );
        assert_eq!(
            container.get_attribute("aria-label"),
            Some("Lumina Application".to_string())
        );

        // Clean up
        container.remove();
    }

    #[wasm_bindgen_test]
    fn bridge_sync_creates_aria_elements() {
        let container = create_test_container("a11y-test-2");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Click me"),
        ];

        let result = bridge.sync(&nodes);
        assert!(result.is_ok());
        assert_eq!(bridge.node_count(), 1);

        // Check that ARIA element was created
        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(aria_elem.get_attribute("role"), Some("button".to_string()));
        assert_eq!(
            aria_elem.get_attribute("aria-label"),
            Some("Click me".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sync_with_description() {
        let container = create_test_container("a11y-test-desc");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Submit")
                .description("Submit the form and send data"),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-description"),
            Some("Submit the form and send data".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sync_clears_previous_nodes() {
        let container = create_test_container("a11y-test-3");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        // First sync with 3 nodes
        let nodes1 = vec![
            AccessibilityAttrs::new().role(Role::Button).label("A"),
            AccessibilityAttrs::new().role(Role::Button).label("B"),
            AccessibilityAttrs::new().role(Role::Button).label("C"),
        ];
        bridge.sync(&nodes1).unwrap();
        assert_eq!(bridge.node_count(), 3);
        assert_eq!(container.child_element_count(), 3);

        // Second sync with 1 node
        let nodes2 = vec![AccessibilityAttrs::new().role(Role::Button).label("X")];
        bridge.sync(&nodes2).unwrap();
        assert_eq!(bridge.node_count(), 1);
        assert_eq!(container.child_element_count(), 1);

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_skips_hidden_elements() {
        let container = create_test_container("a11y-test-hidden");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Visible"),
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Hidden")
                .hidden(true),
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Also Visible"),
        ];

        bridge.sync(&nodes).unwrap();
        assert_eq!(bridge.node_count(), 2); // Only non-hidden elements

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_disabled_state() {
        let container = create_test_container("a11y-test-disabled");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Disabled Button")
                .disabled(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-disabled"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_live_region() {
        let container = create_test_container("a11y-test-live");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Alert)
                .label("Status update")
                .live(Live::Assertive),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-live"),
            Some("assertive".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_slider_values() {
        let container = create_test_container("a11y-test-slider");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Slider)
                .label("Volume")
                .value("50")
                .value_range(0.0, 100.0),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(aria_elem.get_attribute("role"), Some("slider".to_string()));
        assert_eq!(
            aria_elem.get_attribute("aria-valuenow"),
            Some("50".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-valuemin"),
            Some("0".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-valuemax"),
            Some("100".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_expanded_state() {
        let container = create_test_container("a11y-test-expanded");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Menu")
                .expanded(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-expanded"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_selected_state() {
        let container = create_test_container("a11y-test-selected");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Tab)
                .label("Tab 1")
                .selected(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-selected"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_checked_state() {
        let container = create_test_container("a11y-test-checked");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Checkbox)
                .label("Accept Terms")
                .checked(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-checked"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_required_state() {
        let container = create_test_container("a11y-test-required");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Email")
                .required(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-required"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_keyboard_shortcut() {
        let container = create_test_container("a11y-test-shortcut");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Save")
                .keyboard_shortcut("Ctrl+S"),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-keyshortcuts"),
            Some("Ctrl+S".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_heading_level() {
        let container = create_test_container("a11y-test-heading");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::Heading { level: 2 })
                .label("Section Title"),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(aria_elem.get_attribute("role"), Some("heading".to_string()));
        assert_eq!(aria_elem.get_attribute("aria-level"), Some("2".to_string()));

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_uses_semantic_html() {
        let container = create_test_container("a11y-test-semantic");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new().role(Role::Button).label("Button"),
            AccessibilityAttrs::new().role(Role::Link).label("Link"),
            AccessibilityAttrs::new().role(Role::Main).label("Main"),
            AccessibilityAttrs::new()
                .role(Role::Navigation)
                .label("Nav"),
        ];

        bridge.sync(&nodes).unwrap();

        let children: Vec<_> = (0..container.child_element_count())
            .filter_map(|i| container.children().item(i))
            .collect();

        assert_eq!(children[0].tag_name().to_lowercase(), "button");
        assert_eq!(children[1].tag_name().to_lowercase(), "a");
        assert_eq!(children[2].tag_name().to_lowercase(), "main");
        assert_eq!(children[3].tag_name().to_lowercase(), "nav");

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_focusable_tabindex() {
        let container = create_test_container("a11y-test-tabindex");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            // Focusable role, enabled
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Enabled"),
            // Focusable role, disabled (should not get tabindex)
            AccessibilityAttrs::new()
                .role(Role::Button)
                .label("Disabled")
                .disabled(true),
            // Non-focusable role
            AccessibilityAttrs::new().role(Role::Label).label("Label"),
        ];

        bridge.sync(&nodes).unwrap();

        let children: Vec<_> = (0..container.child_element_count())
            .filter_map(|i| container.children().item(i))
            .collect();

        // Enabled button should have tabindex
        assert_eq!(children[0].get_attribute("tabindex"), Some("0".to_string()));
        // Disabled button should not have tabindex
        assert_eq!(children[1].get_attribute("tabindex"), None);
        // Label should not have tabindex
        assert_eq!(children[2].get_attribute("tabindex"), None);

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_clear_removes_all_nodes() {
        let container = create_test_container("a11y-test-clear");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new().role(Role::Button).label("A"),
            AccessibilityAttrs::new().role(Role::Button).label("B"),
        ];

        bridge.sync(&nodes).unwrap();
        assert_eq!(bridge.node_count(), 2);
        assert_eq!(container.child_element_count(), 2);

        bridge.clear().unwrap();
        assert_eq!(bridge.node_count(), 0);
        assert_eq!(container.child_element_count(), 0);

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn error_display_messages() {
        let err = WebA11yError::NoWindow;
        assert!(err.to_string().contains("window"));

        let err = WebA11yError::NoDocument;
        assert!(err.to_string().contains("document"));

        let err = WebA11yError::ElementCreationFailed;
        assert!(err.to_string().contains("create"));

        let err = WebA11yError::AttributeSetFailed("role".to_string());
        assert!(err.to_string().contains("role"));

        let err = WebA11yError::AppendChildFailed;
        assert!(err.to_string().contains("append"));
    }

    // =========================================================================
    // Text Field ARIA Tests
    // =========================================================================

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_editable() {
        let container = create_test_container("a11y-test-editable");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Username")
                .editable(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(aria_elem.get_attribute("role"), Some("textbox".to_string()));
        assert_eq!(
            aria_elem.get_attribute("contenteditable"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_readonly() {
        let container = create_test_container("a11y-test-readonly");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Display Name")
                .editable(false),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-readonly"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_multiline() {
        let container = create_test_container("a11y-test-multiline");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Description")
                .editable(true)
                .multiline(true),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-multiline"),
            Some("true".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_placeholder() {
        let container = create_test_container("a11y-test-placeholder");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Email")
                .editable(true)
                .placeholder("Enter your email address"),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(
            aria_elem.get_attribute("aria-placeholder"),
            Some("Enter your email address".to_string())
        );

        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_complete() {
        let container = create_test_container("a11y-test-complete");
        let mut bridge = WebAccessibilityBridge::new(container.clone()).unwrap();

        // Complete text field with all attributes
        let nodes = vec![
            AccessibilityAttrs::new()
                .role(Role::TextField)
                .label("Bio")
                .editable(true)
                .multiline(true)
                .placeholder("Tell us about yourself")
                .required(true)
                .value("Hello, I'm a developer."),
        ];

        bridge.sync(&nodes).unwrap();

        let aria_elem = container.first_element_child().unwrap();
        assert_eq!(aria_elem.get_attribute("role"), Some("textbox".to_string()));
        assert_eq!(
            aria_elem.get_attribute("aria-label"),
            Some("Bio".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("contenteditable"),
            Some("true".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-multiline"),
            Some("true".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-placeholder"),
            Some("Tell us about yourself".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-required"),
            Some("true".to_string())
        );
        assert_eq!(
            aria_elem.get_attribute("aria-valuenow"),
            Some("Hello, I'm a developer.".to_string())
        );

        cleanup_container(&container);
    }
}
