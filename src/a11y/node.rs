//! Accessibility node types and attributes.
//!
//! This module defines the semantic attributes that can be attached to views
//! for screen reader and assistive technology support.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;

/// What a password's value is published as, once per character.
const PUBLISHED_PASSWORD_BULLET: &str = "\u{2022}";

/// Semantic role for accessibility.
///
/// Maps to AccessKit roles for OS accessibility integration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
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
    /// On/off switch: a control whose two states are *on* and *off* rather
    /// than *ticked* and *unticked*. Pair with `checked`.
    Switch,
    /// Radio button (use `selected` state)
    RadioButton,
    /// A control that shows the current choice and opens a list of the
    /// others. Pair with `expanded` and a [`HasPopup`].
    ComboBox,
    /// List container
    List,
    /// Item in a list
    ListItem,
    /// Table of rows and columns. Its rows are [`Row`](Self::Row), their
    /// cells [`Cell`](Self::Cell), and a heading row's cells
    /// [`ColumnHeader`](Self::ColumnHeader).
    Table,
    /// Row of a table.
    Row,
    /// Cell of a table row.
    Cell,
    /// Heading cell naming a table column. Pair with `sort_direction` when
    /// the column can be sorted.
    ColumnHeader,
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
    /// Strip of tabs. Its children are [`Tab`](Self::Tab)s.
    TabList,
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
    /// Status message: content that changes to report a state, read without
    /// interrupting. Pair with [`Live::Polite`].
    Status,
    /// Explanatory text shown beside the control it describes.
    Tooltip,
    /// Toolbar
    Toolbar,
    /// Region whose content scrolls within it.
    ScrollView,
    /// Scrollbar. Its numeric value is the scroll position, its range the
    /// distance that can be scrolled.
    ScrollBar,
    /// Tree view
    Tree,
    /// Tree item
    TreeItem,
    /// Color well (swatch that opens a color picker)
    ColorWell,
    /// Disclosure triangle: a control that shows or hides a section
    /// (collapsible group headers). Pair with `expanded`.
    DisclosureTriangle,
}

impl Role {
    /// The role's name, as an inspector shows it. `None` for a generic
    /// container — a view that says nothing about itself has no name to show.
    ///
    /// A heading names itself without its level; a caller that shows the
    /// level formats it.
    pub fn name(self) -> Option<&'static str> {
        Some(match self {
            Role::GenericContainer => return None,
            Role::Button => "Button",
            Role::Label => "Label",
            Role::TextField => "TextField",
            Role::Checkbox => "Checkbox",
            Role::Switch => "Switch",
            Role::RadioButton => "RadioButton",
            Role::ComboBox => "ComboBox",
            Role::List => "List",
            Role::ListItem => "ListItem",
            Role::Table => "Table",
            Role::Row => "Row",
            Role::Cell => "Cell",
            Role::ColumnHeader => "ColumnHeader",
            Role::Image => "Image",
            Role::Link => "Link",
            Role::Heading { .. } => "Heading",
            Role::StaticText => "StaticText",
            Role::Group => "Group",
            Role::Main => "Main",
            Role::Navigation => "Navigation",
            Role::Search => "Search",
            Role::Slider => "Slider",
            Role::ProgressBar => "ProgressBar",
            Role::TabList => "TabList",
            Role::Tab => "Tab",
            Role::TabPanel => "TabPanel",
            Role::Menu => "Menu",
            Role::MenuItem => "MenuItem",
            Role::Dialog => "Dialog",
            Role::Alert => "Alert",
            Role::Status => "Status",
            Role::Tooltip => "Tooltip",
            Role::Toolbar => "Toolbar",
            Role::ScrollView => "ScrollView",
            Role::ScrollBar => "ScrollBar",
            Role::Tree => "Tree",
            Role::TreeItem => "TreeItem",
            Role::ColorWell => "ColorWell",
            Role::DisclosureTriangle => "DisclosureTriangle",
        })
    }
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

/// The axis a control reports a scroll position along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollAxis {
    /// Left to right.
    Horizontal,
    /// Top to bottom.
    Vertical,
}

/// The scrolling view a control reports the position of, and the axis it
/// reports along.
///
/// A scrollbar's number is where its container stands, and that moves every
/// frame without a rebuild — the tree's live scroll offsets are what carry it
/// (`ViewTree::set_scroll_offset_current_by_key`). Naming the scrolling view
/// rather than copying its position into the build is what keeps the published
/// number honest: a value read at build time would be the position the content
/// held when the list was last rebuilt, which can be any distance from where
/// it is now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollPositionSource {
    /// The key of the view whose children the scroll offset translates.
    pub key: String,
    /// The axis reported.
    pub axis: ScrollAxis,
}

/// Which way a sortable column is currently sorted.
///
/// Mirrors [`accesskit::SortDirection`] and ARIA's `aria-sort`. A column that
/// can be sorted but is not carries no direction at all — `aria-sort="none"`
/// is the absence of this attribute, not a fourth value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    /// Smallest first: A to Z, 0 to 9, oldest to newest.
    Ascending,
    /// Largest first: Z to A, 9 to 0, newest to oldest.
    Descending,
    /// Sorted by an order that is neither ascending nor descending.
    Other,
}

/// What a control opens when it is activated, announced with its label so a
/// reader knows a menu is coming rather than an action being taken.
///
/// Mirrors [`accesskit::HasPopup`] and ARIA's `aria-haspopup`, whose values
/// are the same: a trigger says what *kind* of thing appears, not merely that
/// something does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HasPopup {
    /// A menu of commands or choices — a menu button, a select's trigger.
    Menu,
    /// A list of options to pick from.
    Listbox,
    /// A tree of options.
    Tree,
    /// A grid of options.
    Grid,
    /// A dialog.
    Dialog,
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
///
/// # Text Field Example
/// ```ignore
/// let attrs = AccessibilityAttrs::new()
///     .label("Username")
///     .role(Role::TextField)
///     .editable(true)
///     .placeholder("Enter your username");
/// ```
///
/// A field's caret and selection are not attributes: they are published from
/// the edit state on the view holding its text, as the frame drew it.
#[derive(Debug, Clone)]
#[non_exhaustive]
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
    /// The text an editable or text-valued control holds. Numeric controls
    /// report [`numeric_value`](Self::numeric_value) instead — a slider's
    /// position is a number, and platforms announce it as a proportion of its
    /// range.
    pub value: Option<String>,
    /// Where a numeric control stands within its range: a slider's position,
    /// a progress bar's completion, a spin button's number.
    ///
    /// A [`Role::ProgressBar`] without one is announced as *indeterminate*,
    /// which is what an unset value means — so set it whenever the value is
    /// known.
    pub numeric_value: Option<f64>,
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
    /// How many items the set holds, for a list whose items are numbered.
    ///
    /// Declared on the container *and* on each item: AccessKit reads it from
    /// the nearest ancestor that has one, ARIA reads `aria-setsize` from the
    /// item itself.
    pub set_size: Option<usize>,
    /// Where this item stands within its set, counted from zero.
    ///
    /// Never derived from the item's place among its siblings: a virtual list
    /// publishes only the rows on screen, whose first is not the first of the
    /// set. Platforms present it one-based.
    pub position_in_set: Option<usize>,
    /// Which way a sortable column is sorted, if it is sorted at all.
    pub sort_direction: Option<SortDirection>,
    /// The scrolling view whose position this control reports — see
    /// [`ScrollPositionSource`]. Resolved when the tree is published, against
    /// the live scroll offsets, and it overrides
    /// [`numeric_value`](Self::numeric_value).
    pub scroll_position: Option<ScrollPositionSource>,
    /// The key of the view whose text names this one — a caption beside a
    /// control, rather than the caption's words copied onto it.
    ///
    /// Resolved within the same tree: view keys are scoped to their tree, and
    /// so are the node ids built from them. A key the tree does not hold is
    /// dropped when publishing, because a relation pointing at a node that is
    /// not there is one assistive technology cannot follow.
    pub labelled_by: Option<String>,

    // =========================================================================
    // Text Field Attributes
    // =========================================================================
    /// Whether the text content is editable.
    ///
    /// When true, screen readers will announce the field as editable
    /// and enable text editing commands.
    pub editable: bool,

    /// Whether the text field supports multiple lines.
    ///
    /// Affects screen reader behavior for line navigation announcements.
    pub multiline: bool,

    /// Placeholder text shown when the field is empty.
    ///
    /// Screen readers announce this when the field has no value.
    pub placeholder: Option<String>,

    /// What opens when this control is activated, if anything — see
    /// [`HasPopup`].
    pub has_popup: Option<HasPopup>,

    /// Whether the field's text is obscured — a password.
    ///
    /// Set from an [`ImeContentKind::Password`](crate::api::ImeContentKind)
    /// content type. The field is published as a password input, and its
    /// [`value`](Self::value) as one bullet per character — see
    /// [`published_value`](Self::published_value).
    pub password: bool,

    /// Optional explicit inline/reading direction override for assistive
    /// technology. When `None`, bridges derive the node's direction from
    /// [`ViewTree::resolved_direction`](crate::layout::ViewTree::resolved_direction).
    pub direction: Option<crate::api::ResolvedDirection>,
}

impl Default for AccessibilityAttrs {
    fn default() -> Self {
        Self::new()
    }
}

impl AccessibilityAttrs {
    /// Creates new accessibility attributes with defaults.
    pub const fn new() -> Self {
        Self {
            label: None,
            description: None,
            role: Role::GenericContainer,
            disabled: false,
            hidden: false,
            live: Live::Off,
            value: None,
            numeric_value: None,
            value_min: None,
            value_max: None,
            expanded: None,
            selected: None,
            checked: None,
            required: false,
            keyboard_shortcut: None,
            set_size: None,
            position_in_set: None,
            sort_direction: None,
            scroll_position: None,
            labelled_by: None,
            editable: false,
            multiline: false,
            placeholder: None,
            has_popup: None,
            password: false,
            direction: None,
        }
    }

    /// The value assistive technology and tooling are given.
    ///
    /// A password's is one bullet (U+2022) per character, as Chromium,
    /// Safari and Flutter publish one: a reader can say how many characters
    /// there are without saying what they are, and the text never reaches the
    /// accessibility bus, which any process that can reach it may read.
    pub fn published_value(&self) -> Option<Cow<'_, str>> {
        let value = self.value.as_deref()?;
        Some(if self.password {
            Cow::Owned(PUBLISHED_PASSWORD_BULLET.repeat(value.graphemes(true).count()))
        } else {
            Cow::Borrowed(value)
        })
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

    /// Sets where a numeric control stands and the range it moves in — see
    /// [`numeric_value`](Self::numeric_value). Both together: a position
    /// without its range cannot be announced as a proportion, and a range
    /// without a position reads as indeterminate.
    pub fn number(mut self, value: f64, min: f64, max: f64) -> Self {
        self.numeric_value = Some(value);
        self.value_min = Some(min);
        self.value_max = Some(max);
        self
    }

    /// Reports how many items a list holds — see [`set_size`](Self::set_size).
    pub fn set_size(mut self, size: usize) -> Self {
        self.set_size = Some(size);
        self
    }

    /// Reports where an item stands within a set of `total`, counted from
    /// zero — see [`position_in_set`](Self::position_in_set).
    pub fn in_set(mut self, position: usize, total: usize) -> Self {
        self.position_in_set = Some(position);
        self.set_size = Some(total);
        self
    }

    /// Reports the scroll position of the view keyed `key`, along `axis` —
    /// see [`ScrollPositionSource`].
    pub fn scroll_position(mut self, key: impl Into<String>, axis: ScrollAxis) -> Self {
        self.scroll_position = Some(ScrollPositionSource {
            key: key.into(),
            axis,
        });
        self
    }

    /// Reports which way a sortable column is sorted.
    pub fn sort_direction(mut self, direction: SortDirection) -> Self {
        self.sort_direction = Some(direction);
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

    // =========================================================================
    // Text Field Builders
    // =========================================================================

    /// Marks the element as editable.
    ///
    /// Screen readers will announce the field as editable and enable
    /// text editing commands.
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Marks the text field as multiline.
    ///
    /// Affects screen reader line navigation announcements.
    pub fn multiline(mut self, multiline: bool) -> Self {
        self.multiline = multiline;
        self
    }

    /// Sets the placeholder text.
    ///
    /// Screen readers announce this when the field is empty.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Declares what opens when this control is activated — see [`HasPopup`].
    pub fn has_popup(mut self, popup: HasPopup) -> Self {
        self.has_popup = Some(popup);
        self
    }

    /// Marks the field's text as obscured — see [`password`](Self::password).
    pub fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    /// Sets an explicit inline direction for assistive technology.
    pub fn direction(mut self, direction: crate::api::ResolvedDirection) -> Self {
        self.direction = Some(direction);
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
        assert_eq!(
            attrs.description,
            Some("Submit the contact form".to_string())
        );
    }

    #[test]
    fn a_passwords_published_value_is_one_bullet_per_character() {
        let bullets = |n: usize| "\u{2022}".repeat(n);
        let password = |text: &str| AccessibilityAttrs::new().value(text).password(true);
        assert_eq!(
            password("hunter2").published_value().as_deref(),
            Some(bullets(7).as_str())
        );
        // A composed é and a family emoji are one character each.
        assert_eq!(
            password("e\u{301}👨\u{200D}👩")
                .published_value()
                .as_deref(),
            Some(bullets(2).as_str())
        );
        assert_eq!(password("").published_value().as_deref(), Some(""));
        assert_eq!(
            AccessibilityAttrs::new().password(true).published_value(),
            None
        );
    }

    #[test]
    fn any_other_value_is_published_as_it_is() {
        let attrs = AccessibilityAttrs::new().value("hunter2");
        assert!(matches!(
            attrs.published_value(),
            Some(Cow::Borrowed("hunter2"))
        ));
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

    #[test]
    fn text_field_attrs() {
        let attrs = AccessibilityAttrs::new()
            .label("Username")
            .role(Role::TextField)
            .editable(true)
            .multiline(false)
            .placeholder("Enter username")
            .value("john_doe");

        assert_eq!(attrs.label, Some("Username".to_string()));
        assert_eq!(attrs.role, Role::TextField);
        assert!(attrs.editable);
        assert!(!attrs.multiline);
        assert_eq!(attrs.placeholder, Some("Enter username".to_string()));
        assert_eq!(attrs.value, Some("john_doe".to_string()));
    }
}
