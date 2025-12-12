//! Accessibility node types and attributes.
//!
//! This module defines the semantic attributes that can be attached to views
//! for screen reader and assistive technology support.

/// Semantic role for accessibility.
///
/// Maps to AccessKit roles for OS accessibility integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    /// Generic container (default)
    #[default]
    GenericContainer,
    /// Button that can be pressed
    Button,
    /// Static text label
    Label,
    /// Text input field
    TextField,
    /// Checkbox (use `checked` state)
    Checkbox,
    /// Radio button (use `selected` state)
    RadioButton,
    /// List container
    List,
    /// Item in a list
    ListItem,
    /// Image (should have label for alt text)
    Image,
    /// Hyperlink
    Link,
    /// Heading with level 1-6
    Heading {
        /// Heading level (1-6)
        level: u8,
    },
    /// Static text content
    StaticText,
    /// Group of related elements
    Group,
    /// Main content area
    Main,
    /// Navigation region
    Navigation,
    /// Search region
    Search,
    /// Slider/range input
    Slider,
    /// Progress indicator
    ProgressBar,
    /// Tab in a tab list
    Tab,
    /// Tab panel content
    TabPanel,
    /// Menu container
    Menu,
    /// Menu item
    MenuItem,
    /// Dialog/modal
    Dialog,
    /// Alert message
    Alert,
    /// Toolbar
    Toolbar,
    /// Tree view
    Tree,
    /// Tree item
    TreeItem,
}

/// Live region behavior for dynamic content announcements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Live {
    /// No live announcements (default)
    #[default]
    Off,
    /// Announce changes politely (when user is idle)
    Polite,
    /// Announce changes immediately
    Assertive,
}

/// Accessibility attributes for a view.
///
/// These attributes provide semantic information for screen readers
/// and other assistive technologies.
///
/// # Example
/// ```ignore
/// let attrs = AccessibilityAttrs::new()
///     .label("Submit")
///     .role(Role::Button)
///     .description("Submit the form");
/// ```
#[derive(Debug, Clone, Default)]
pub struct AccessibilityAttrs {
    /// Human-readable name/label (required for most interactive elements)
    pub label: Option<String>,
    /// Extended description providing additional context
    pub description: Option<String>,
    /// Semantic role defining the element's purpose
    pub role: Role,
    /// Whether the element is disabled and non-interactive
    pub disabled: bool,
    /// Whether the element is hidden from the accessibility tree
    pub hidden: bool,
    /// Live region behavior for dynamic updates
    pub live: Live,
    /// Current value (for sliders, text fields, etc.)
    pub value: Option<String>,
    /// Minimum value (for sliders, progress bars)
    pub value_min: Option<f64>,
    /// Maximum value (for sliders, progress bars)
    pub value_max: Option<f64>,
    /// Whether the element is expanded (accordions, menus)
    pub expanded: Option<bool>,
    /// Whether the element is selected (tabs, list items)
    pub selected: Option<bool>,
    /// Whether the element is checked (checkboxes)
    pub checked: Option<bool>,
    /// Whether the element is required
    pub required: bool,
    /// Keyboard shortcut for this action
    pub keyboard_shortcut: Option<String>,
}

impl AccessibilityAttrs {
    /// Creates new accessibility attributes with defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the accessible label (name).
    ///
    /// This is the primary text that screen readers will announce.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    /// Sets the extended description.
    ///
    /// Provides additional context beyond the label.
    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Sets the semantic role.
    pub fn role(mut self, role: Role) -> Self {
        self.role = role;
        self
    }

    /// Marks the element as disabled.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Hides the element from the accessibility tree.
    ///
    /// Use for decorative elements that don't convey meaningful information.
    pub fn hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Sets live region behavior.
    pub fn live(mut self, live: Live) -> Self {
        self.live = live;
        self
    }

    /// Sets the current value.
    pub fn value(mut self, value: impl Into<String>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Sets the value range for sliders/progress bars.
    pub fn value_range(mut self, min: f64, max: f64) -> Self {
        self.value_min = Some(min);
        self.value_max = Some(max);
        self
    }

    /// Sets the expanded state.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }

    /// Sets the selected state.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Sets the checked state.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Marks the element as required.
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Sets a keyboard shortcut.
    pub fn keyboard_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.keyboard_shortcut = Some(shortcut.into());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attrs_builder_pattern() {
        let attrs = AccessibilityAttrs::new()
            .label("Submit")
            .role(Role::Button)
            .description("Submit the contact form");

        assert_eq!(attrs.label, Some("Submit".to_string()));
        assert_eq!(attrs.role, Role::Button);
        assert_eq!(attrs.description, Some("Submit the contact form".to_string()));
    }

    #[test]
    fn default_attrs() {
        let attrs = AccessibilityAttrs::default();

        assert!(attrs.label.is_none());
        assert_eq!(attrs.role, Role::GenericContainer);
        assert!(!attrs.disabled);
        assert!(!attrs.hidden);
    }

    #[test]
    fn slider_attrs() {
        let attrs = AccessibilityAttrs::new()
            .label("Volume")
            .role(Role::Slider)
            .value("50")
            .value_range(0.0, 100.0);

        assert_eq!(attrs.value, Some("50".to_string()));
        assert_eq!(attrs.value_min, Some(0.0));
        assert_eq!(attrs.value_max, Some(100.0));
    }
}
