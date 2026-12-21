//! Web accessibility bridge using ARIA attributes.
//!
//! The browser sees a canvas; a screen reader needs a tree. The
//! [`WebAccessibilityBridge`] keeps a DOM element for every view assistive
//! technology can reach — the same walk the desktop bridge publishes to
//! AccessKit ([`PublishedTrees`]) — nested as the views nest, each carrying
//! its role and state as ARIA attributes and laid over the view it stands for.
//! Screen readers navigate those elements; a screen reader's activation,
//! focus or edit comes back as an [`AccessibilityAction`] the frame loop
//! performs through the same path desktop uses.
//!
//! # How it works
//!
//! Elements are keyed by [`PublishedNodeId`] — a view's layer and key — and
//! reconciled in place on every update: attributes change where they changed,
//! new views get elements, gone views lose them. That is what makes the
//! bridge safe to run every frame: removing an element that has focus moves
//! focus to the body, so a rebuild each frame would throw away DOM focus, a
//! screen reader's virtual cursor and an in-progress touch exploration sixty
//! times a second.
//!
//! Each element is positioned over its view, transparent, so touch
//! exploration (VoiceOver, TalkBack) lands on the right control and browser
//! focus rings sit where the widget is. The elements live in a container that
//! the bridge places over the canvas.
//!
//! The elements are the pointer's front door as they are the keyboard's. A
//! screen reader's touch exploration is the browser's own hit test, which
//! skips anything that opts out of pointer events, so the elements must take
//! them — and then every tap, drag and scroll meant for the canvas lands on
//! an element instead, where winit hears nothing. So the bridge relays: each
//! pointer and wheel event on an element is default-prevented (no browser
//! scroll, text selection or focus change) and a clone is dispatched on the
//! canvas, where winit's listeners feed it to the app as if the canvas had
//! been hit. The bridge does no hit-testing of its own.
//!
//! Users of [`Renderer`](crate::backend::Renderer) get this for free — the
//! bridge is created for the window's canvas and updated every frame from
//! `sync_accessibility`, after layout and before scene generation, exactly
//! where desktop publishes. An app that drives the compositor itself creates
//! one with [`WebAccessibilityBridge::create_with_container`] and calls
//! [`update`](WebAccessibilityBridge::update) after its own layout.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use web_sys::{Document, Element, HtmlCanvasElement, HtmlElement};

use crate::a11y::action::AccessibilityAction;
use crate::a11y::node::{AccessibilityAttrs, HasPopup, Live, Role, SortDirection};
use crate::a11y::publish::{
    LiveAnnouncement, LiveAnnouncementTracker, PublishedNode, PublishedNodeId, PublishedTrees,
    ResendGate, join_announcements,
};
use crate::api::{CursorStyle, Overflow, ViewId};
use crate::hash::FastHashMap;
use crate::layout::ViewTree;

/// Error type for web accessibility operations.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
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

    /// Failed to attach an event listener
    #[error("Failed to attach {0} listener")]
    ListenerFailed(String),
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

/// The HTML element a role is published as.
///
/// A semantic element where HTML still defines one — a `<button>` is
/// focusable and activatable by itself — and a `div` carrying the ARIA role
/// otherwise. `<menuitem>` was removed from the language and parses as an
/// unknown element, and `<input>`, `<img>` and `<dialog>` bring behaviour of
/// their own (no content, no children, hidden until opened) that the ARIA
/// role does not need.
fn element_tag_for_role(role: Role) -> &'static str {
    match role {
        Role::Button => "button",
        Role::Link => "a",
        Role::List => "ul",
        Role::ListItem => "li",
        Role::Main => "main",
        Role::Navigation => "nav",
        Role::Search => "search",
        _ => "div",
    }
}

/// Who holds DOM focus while a view is focused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomFocusOwner {
    /// The bridge: the focused view's element takes DOM focus, so a screen
    /// reader follows Lumina's focus and keyboard events reach the bridge,
    /// which re-dispatches them to the canvas.
    Bridge,
    /// The text-input driver's hidden input, which must keep DOM focus while
    /// a text field is focused or the soft keyboard closes and composition
    /// ends. The bridge then marks the field's element focusable but leaves
    /// focus where it is.
    TextInput,
}

/// The prefix of every element id the bridge writes, followed by the node id
/// in hex. An `aria-labelledby` relation points at such an id.
const ELEMENT_ID_PREFIX: &str = "lumina-a11y-";

/// The events the bridge listens for on its container, in the order their
/// listeners are attached.
const LISTENED_EVENTS: [&str; 14] = [
    "click",
    "focusin",
    "input",
    "keydown",
    "keyup",
    "pointerdown",
    "pointermove",
    "pointerup",
    "pointercancel",
    "pointerover",
    "pointerout",
    "wheel",
    "contextmenu",
    "touchstart",
];

/// The pointer events forwarded to the canvas: the ones winit listens for
/// there, in order of arrival within a press.
const FORWARDED_POINTER_EVENTS: [&str; 6] = [
    "pointerdown",
    "pointermove",
    "pointerup",
    "pointercancel",
    "pointerover",
    "pointerout",
];

/// The hook that asks for a frame when a request arrives.
type RedrawHook = Rc<RefCell<Option<Box<dyn Fn()>>>>;

/// A listener on the container: the event it hears, and the closure kept
/// alive for it.
type Listener = (&'static str, Closure<dyn FnMut(web_sys::Event)>);

/// What a screen reader asked of an element, waiting for the frame loop.
#[derive(Debug, Clone, PartialEq)]
enum Request {
    Click(PublishedNodeId),
    Focus(PublishedNodeId),
    SetValue(PublishedNodeId, String),
}

/// One published node's element, and what it was last given.
struct Shadow {
    element: Element,
    tag: &'static str,
    /// Where the view is found again when a request arrives — the layer and
    /// key the node id was built from, or the `ViewId` of an unkeyed view.
    layer: Option<String>,
    key: Option<String>,
    view: ViewId,
    /// The attributes set on the last update, so those absent from the next
    /// are removed.
    attributes: Vec<&'static str>,
}

/// Persistent visually-hidden ARIA live regions mounted in `document.body`
/// outside `role="application"`.
///
/// Two alternating slots per politeness level guarantee a real DOM text
/// mutation even when identical text repeats (e.g. a validation error cleared
/// and re-triggered), without timers or invisible-character hacks.
struct WebLiveRegions {
    host: Element,
    polite: [Element; 2],
    assertive: [Element; 2],
    polite_slot: usize,
    assertive_slot: usize,
}

impl WebLiveRegions {
    fn create(document: &Document) -> WebA11yResult<Self> {
        let host = document
            .create_element("div")
            .map_err(|_| WebA11yError::ElementCreationFailed)?;
        set_attribute(&host, "data-lumina-live-announcer", "")?;
        set_attribute(
            &host,
            "style",
            "position:fixed;left:-9999px;top:0;width:1px;height:1px;\
             overflow:hidden;clip-path:inset(50%);white-space:nowrap;pointer-events:none;",
        )?;

        let make_slot = |live: Live| -> WebA11yResult<Element> {
            let slot = document
                .create_element("div")
                .map_err(|_| WebA11yError::ElementCreationFailed)?;
            set_attribute(&slot, "aria-live", live_to_aria_string(live))?;
            set_attribute(&slot, "aria-atomic", "true")?;
            host.append_child(&slot)
                .map_err(|_| WebA11yError::AppendChildFailed)?;
            Ok(slot)
        };

        let polite = [make_slot(Live::Polite)?, make_slot(Live::Polite)?];
        let assertive = [make_slot(Live::Assertive)?, make_slot(Live::Assertive)?];

        if let Some(body) = document.body() {
            body.append_child(&host)
                .map_err(|_| WebA11yError::AppendChildFailed)?;
        }

        Ok(Self {
            host,
            polite,
            assertive,
            polite_slot: 0,
            assertive_slot: 0,
        })
    }

    fn announce(&mut self, incoming: &[LiveAnnouncement]) {
        if incoming.is_empty() {
            return;
        }
        let polite_texts: Vec<&str> = incoming
            .iter()
            .filter(|a| a.live == Live::Polite)
            .map(|a| a.text.as_str())
            .collect();
        if !polite_texts.is_empty() {
            let joined = join_announcements(&polite_texts);
            self.polite_slot ^= 1;
            self.polite[1 - self.polite_slot].set_text_content(None);
            self.polite[self.polite_slot].set_text_content(Some(&joined));
        }

        let assertive_texts: Vec<&str> = incoming
            .iter()
            .filter(|a| a.live == Live::Assertive)
            .map(|a| a.text.as_str())
            .collect();
        if !assertive_texts.is_empty() {
            let joined = join_announcements(&assertive_texts);
            self.assertive_slot ^= 1;
            self.assertive[1 - self.assertive_slot].set_text_content(None);
            self.assertive[self.assertive_slot].set_text_content(Some(&joined));
        }
    }
}

/// Syncs Lumina's accessibility tree to DOM ARIA attributes.
///
/// See the [module documentation](self) for how the elements are kept.
///
/// # Thread Safety
///
/// This type is not `Send` or `Sync` because it holds references to
/// DOM elements which are single-threaded in JavaScript.
pub struct WebAccessibilityBridge {
    /// Where the elements live; roots of reachable trees are its children.
    container: Element,
    /// Whether the bridge made the container and removes it when dropped.
    owns_container: bool,
    /// The canvas the container is placed over and keyboard events are
    /// re-dispatched to; `None` for a container the app placed itself.
    canvas: Option<HtmlCanvasElement>,
    document: Document,
    elements: FastHashMap<PublishedNodeId, Shadow>,
    gate: ResendGate,
    /// Requests from the DOM's listeners, drained by the frame loop.
    requests: Rc<RefCell<Vec<Request>>>,
    /// Set while the bridge itself moves DOM focus, so the `focusin` it
    /// causes is not taken for a screen reader's.
    focusing: Rc<Cell<bool>>,
    /// The element DOM focus was last given to, while the bridge owns focus;
    /// [`keep_dom_focus`](Self::keep_dom_focus) gives it back after the
    /// canvas takes it.
    dom_focus: Cell<Option<PublishedNodeId>>,
    /// Asks for a frame when a request arrives, so it is performed promptly
    /// rather than on the next pointer move.
    redraw: RedrawHook,
    /// The container's listeners, one per [`LISTENED_EVENTS`] entry that
    /// applies, kept alive until the bridge is dropped.
    listeners: Vec<Listener>,
    /// Last cursor mirrored onto the container, to skip redundant DOM writes
    /// and preserve it when the container is repositioned over the canvas.
    cursor: CursorStyle,
    /// Last canvas viewport rect written to the container style.
    last_rect: Option<(f64, f64, f64, f64)>,
    /// Pre-mounted polite/assertive live regions in `document.body`.
    live_regions: WebLiveRegions,
    /// Tracks live-region nodes across delivered frames.
    live_tracker: LiveAnnouncementTracker,
    /// Last DOM focus owner published, so flipping between `Bridge` and
    /// `TextInput` republishes even when the tree itself did not mutate.
    last_focus_owner: Option<DomFocusOwner>,
    /// Last focused view published, so focus moves republish even when the
    /// tree itself did not mutate.
    last_focused: Option<ViewId>,
}

impl WebAccessibilityBridge {
    /// Creates a bridge that keeps its elements in `container`, an element
    /// the app has placed in the document.
    ///
    /// Elements are positioned absolutely within it, over the views they
    /// stand for, so the container should be positioned over the canvas.
    /// Keyboard and pointer events on the elements are not re-dispatched:
    /// without a canvas to send them to, the app's own listeners have to hear
    /// them, and a click on an element becomes a Click action whatever
    /// caused it.
    ///
    /// # Errors
    ///
    /// Returns an error if the document cannot be accessed or a listener
    /// cannot be attached.
    pub fn new(container: Element) -> WebA11yResult<Self> {
        let document = web_sys::window()
            .ok_or(WebA11yError::NoWindow)?
            .document()
            .ok_or(WebA11yError::NoDocument)?;
        Self::with_container(container, false, None, document)
    }

    /// Creates a bridge with a fresh container appended to the document
    /// body, given the DOM id `container_id`.
    ///
    /// The container is a `role="application"` region: a screen reader
    /// passes keys through to the application inside one rather than
    /// browsing it as a document, which is what a canvas app wants.
    ///
    /// # Errors
    ///
    /// Returns an error if the container cannot be created or appended.
    pub fn create_with_container(container_id: &str) -> WebA11yResult<Self> {
        let window = web_sys::window().ok_or(WebA11yError::NoWindow)?;
        let document = window.document().ok_or(WebA11yError::NoDocument)?;
        let body = document.body().ok_or(WebA11yError::NoDocument)?;

        let container = Self::create_application_container(&document)?;
        container.set_id(container_id);
        body.append_child(&container)
            .map_err(|_| WebA11yError::AppendChildFailed)?;

        Self::with_container(container, true, None, document)
    }

    /// Creates the bridge for the canvas an app renders to.
    ///
    /// The container is inserted beside the canvas and placed over it on
    /// every update, so each element sits over its view on screen. The
    /// canvas itself is taken out of the tab order (`tabindex="-1"`, still
    /// focusable by a click, which is how winit keeps receiving keys) and
    /// hidden from assistive technology (`aria-hidden`): the tree is what a
    /// screen reader reads, and two focusable things where the user sees one
    /// is how a Tab order goes wrong. Keyboard, pointer and wheel events on
    /// the elements are re-dispatched to the canvas, where winit's listeners
    /// pick them up as if the canvas had been focused or hit.
    ///
    /// # Errors
    ///
    /// Returns an error if the canvas has no parent to insert beside, or the
    /// container cannot be created.
    pub fn for_canvas(canvas: &HtmlCanvasElement) -> WebA11yResult<Self> {
        let document = web_sys::window()
            .ok_or(WebA11yError::NoWindow)?
            .document()
            .ok_or(WebA11yError::NoDocument)?;
        let parent = canvas
            .parent_node()
            .ok_or(WebA11yError::AppendChildFailed)?;

        let container = Self::create_application_container(&document)?;
        set_attribute(
            &container,
            "style",
            &container_style(0.0, 0.0, 0.0, 0.0, CursorStyle::Default),
        )?;
        parent
            .insert_before(&container, canvas.next_sibling().as_ref())
            .map_err(|_| WebA11yError::AppendChildFailed)?;
        set_attribute(canvas, "tabindex", "-1")?;
        set_attribute(canvas, "aria-hidden", "true")?;

        Self::with_container(container, true, Some(canvas.clone()), document)
    }

    fn create_application_container(document: &Document) -> WebA11yResult<Element> {
        let container = document
            .create_element("div")
            .map_err(|_| WebA11yError::ElementCreationFailed)?;
        set_attribute(&container, "role", "application")?;
        set_attribute(&container, "aria-label", "Lumina Application")?;
        Ok(container)
    }

    fn with_container(
        container: Element,
        owns_container: bool,
        canvas: Option<HtmlCanvasElement>,
        document: Document,
    ) -> WebA11yResult<Self> {
        let live_regions = WebLiveRegions::create(&document)?;
        let mut bridge = Self {
            container,
            owns_container,
            canvas,
            document,
            elements: FastHashMap::default(),
            gate: ResendGate::new(),
            requests: Rc::new(RefCell::new(Vec::new())),
            focusing: Rc::new(Cell::new(false)),
            dom_focus: Cell::new(None),
            redraw: Rc::new(RefCell::new(None)),
            listeners: Vec::new(),
            cursor: CursorStyle::Default,
            last_rect: None,
            live_regions,
            live_tracker: LiveAnnouncementTracker::default(),
            last_focus_owner: None,
            last_focused: None,
        };
        bridge.attach_listeners()?;
        Ok(bridge)
    }

    /// Installs the hook that asks for a frame when a request arrives.
    pub fn set_redraw_hook(&self, hook: impl Fn() + 'static) {
        *self.redraw.borrow_mut() = Some(Box::new(hook));
    }

    /// Marks the tree as needing to be published again, as after input.
    pub fn mark_dirty(&mut self) {
        self.gate.mark_dirty();
    }

    /// Mirrors the app's active cursor onto the overlay container.
    ///
    /// Because the container sits above the canvas to receive pointer and
    /// touch-exploration hits, the cursor winit applies to the canvas is hidden
    /// underneath it. Setting `cursor` on the container lets every child element
    /// (`all:unset` -> `cursor:inherit`) display the right cursor without
    /// per-element writes, and prevents `cursor:auto` over text content from
    /// turning buttons and labels into an I-beam.
    pub fn set_cursor(&mut self, cursor: CursorStyle) {
        if self.cursor == cursor {
            return;
        }
        self.cursor = cursor;
        if let Some(el) = self.container.dyn_ref::<HtmlElement>() {
            let _ = el.style().set_property("cursor", cursor.to_css());
        }
    }

    /// Publishes `tree` and its reachable overlay layers to the DOM, if they
    /// can have changed. `focused` is the view to report focused, as
    /// [`ViewTree::accessibility_focus`] finds it; `focus_owner` says whether
    /// its element should take DOM focus.
    ///
    /// # Errors
    ///
    /// Returns an error if DOM manipulation fails; the bridge is then
    /// republished on the next update.
    pub fn update(
        &mut self,
        tree: &ViewTree,
        focused: Option<ViewId>,
        focus_owner: DomFocusOwner,
    ) -> WebA11yResult<()> {
        let tree_changed = self.gate.take(tree);
        let focus_changed =
            self.last_focus_owner != Some(focus_owner) || self.last_focused != focused;
        if !tree_changed && !focus_changed {
            return Ok(());
        }
        let result = self.publish(&PublishedTrees::of(tree), focused, focus_owner);
        if result.is_ok() {
            self.last_focus_owner = Some(focus_owner);
            self.last_focused = focused;
        } else {
            self.gate.mark_dirty();
        }
        result
    }

    /// Drains what screen readers asked for since the last frame, resolved
    /// against `tree`. Requests for elements whose views are gone are
    /// dropped.
    pub fn drain_actions(&mut self, tree: &ViewTree) -> Vec<AccessibilityAction> {
        let requests = std::mem::take(&mut *self.requests.borrow_mut());
        requests
            .into_iter()
            .filter_map(|request| match request {
                Request::Click(id) => self.resolve(tree, id).map(AccessibilityAction::Click),
                Request::Focus(id) => self.resolve(tree, id).map(AccessibilityAction::Focus),
                Request::SetValue(id, value) => self
                    .resolve(tree, id)
                    .map(|view| AccessibilityAction::SetValue { view, value }),
            })
            .collect()
    }

    /// The view an element stands for now, found by the layer and key its
    /// node was built from so that a request made against one frame's tree
    /// still reaches the view that took the node's place after a rebuild.
    fn resolve(&self, tree: &ViewTree, id: PublishedNodeId) -> Option<ViewId> {
        let shadow = self.elements.get(&id)?;
        match (&shadow.layer, &shadow.key) {
            (Some(layer), Some(key)) => tree.overlay(layer)?.tree.find_view_by_key(key),
            (None, Some(key)) => tree.find_view_by_key(key),
            // Unkeyed views keep their ViewId, which no other tree shares.
            (_, None) => Some(shadow.view).filter(|view| {
                tree.view_at(*view).is_some()
                    || tree
                        .overlays()
                        .any(|layer| layer.tree.view_at(*view).is_some())
            }),
        }
    }

    /// Returns the number of currently published elements.
    pub fn node_count(&self) -> usize {
        self.elements.len()
    }

    /// Returns a reference to the container element.
    pub fn container(&self) -> &Element {
        &self.container
    }

    /// The element published for the view keyed `key` in the main tree
    /// (`layer: None`) or in that overlay layer.
    pub fn element_for_key(&self, layer: Option<&str>, key: &str) -> Option<&Element> {
        self.elements
            .get(&PublishedNodeId::for_key(layer, key))
            .map(|shadow| &shadow.element)
    }

    /// Reconciles the elements against `trees`: attributes updated in place,
    /// new elements created, gone elements removed, then children placed in
    /// order and DOM focus moved.
    fn publish(
        &mut self,
        trees: &PublishedTrees<'_>,
        focused: Option<ViewId>,
        focus_owner: DomFocusOwner,
    ) -> WebA11yResult<()> {
        self.place_container()?;

        let focused_id = focused.and_then(|view| {
            trees
                .nodes
                .iter()
                .find(|node| node.view.id() == view)
                .map(|node| node.id)
        });
        // Roving tabindex: with nothing focused, the first focusable element
        // is where a Tab from the browser's chrome lands.
        let tab_stop = focused_id.or_else(|| {
            trees
                .nodes
                .iter()
                .find(|node| takes_focus(node))
                .map(|node| node.id)
        });

        // Elements are absolutely positioned within their parent element, so
        // each needs its bounds relative to the nearest ancestor that has any.
        let mut parent_origin: FastHashMap<PublishedNodeId, (f32, f32)> = FastHashMap::default();
        let mut seen = std::collections::HashSet::with_capacity(trees.nodes.len());
        for node in &trees.nodes {
            let origin = parent_origin.get(&node.id).copied().unwrap_or((0.0, 0.0));
            let own = node.bounds.map(|b| (b.x, b.y)).unwrap_or(origin);
            for child in &node.children {
                parent_origin.insert(*child, own);
            }
            seen.insert(node.id);

            let hidden_for_ime =
                focus_owner == DomFocusOwner::TextInput && focused_id == Some(node.id);
            let tabindex = if hidden_for_ime {
                Some("-1")
            } else {
                takes_focus(node).then(|| if tab_stop == Some(node.id) { "0" } else { "-1" })
            };
            let (attributes, text) = attributes_for(node, tabindex, origin, hidden_for_ime);
            let shadow = self.shadow_for(node)?;
            apply_attributes(shadow, attributes)?;
            apply_text(&shadow.element, text.as_deref(), !node.children.is_empty());
        }

        let stale: Vec<PublishedNodeId> = self
            .elements
            .keys()
            .filter(|id| !seen.contains(id))
            .copied()
            .collect();
        for id in stale {
            if let Some(shadow) = self.elements.remove(&id) {
                shadow.element.remove();
            }
        }

        self.place_children(&self.container, &trees.roots)?;
        for node in &trees.nodes {
            if let Some(shadow) = self.elements.get(&node.id) {
                self.place_children(&shadow.element, &node.children)?;
            }
        }

        let (incoming_live, live_snapshot) = self.live_tracker.diff(trees);

        match focus_owner {
            DomFocusOwner::Bridge => self.move_dom_focus(focused_id),
            DomFocusOwner::TextInput => self.dom_focus.set(None),
        }

        self.live_tracker.commit(live_snapshot);
        self.live_regions.announce(&incoming_live);
        Ok(())
    }

    /// Gives DOM focus back to the focused view's element after the canvas
    /// has taken it.
    ///
    /// Winit focuses the canvas on every `pointerdown` — its keys come from
    /// there — but with the bridge in place keys reach the canvas by
    /// re-dispatch, and focus on the canvas is a loss: a screen reader
    /// follows DOM focus, and the canvas is hidden from it. Called after
    /// every dispatched event, so the browser never acts on the loss.
    pub fn keep_dom_focus(&self) {
        let Some(canvas) = &self.canvas else {
            return;
        };
        let canvas_has_focus = self
            .document
            .active_element()
            .is_some_and(|active| active == *canvas.as_ref());
        if canvas_has_focus {
            self.move_dom_focus(self.dom_focus.get());
        }
    }

    /// Places the container over the canvas, where there is one.
    fn place_container(&mut self) -> WebA11yResult<()> {
        let Some(canvas) = &self.canvas else {
            return Ok(());
        };
        let rect = canvas.get_bounding_client_rect();
        let next = (rect.left(), rect.top(), rect.width(), rect.height());
        if self.last_rect != Some(next) {
            self.last_rect = Some(next);
            let style = container_style(next.0, next.1, next.2, next.3, self.cursor);
            set_attribute(&self.container, "style", &style)?;
        }
        Ok(())
    }

    /// The element for `node`, created if it is new or its role now calls for
    /// a different HTML element.
    fn shadow_for(&mut self, node: &PublishedNode<'_>) -> WebA11yResult<&mut Shadow> {
        let tag = element_tag_for_role(node.attrs.role);
        let replace = self
            .elements
            .get(&node.id)
            .is_some_and(|shadow| shadow.tag != tag);
        if replace && let Some(old) = self.elements.remove(&node.id) {
            old.element.remove();
        }
        if !self.elements.contains_key(&node.id) {
            let element = self
                .document
                .create_element(tag)
                .map_err(|_| WebA11yError::ElementCreationFailed)?;
            element.set_id(&element_id(node.id));
            self.elements.insert(
                node.id,
                Shadow {
                    element,
                    tag,
                    layer: node.layer.map(str::to_owned),
                    key: node.view.get_key().map(str::to_owned),
                    view: node.view.id(),
                    attributes: Vec::new(),
                },
            );
        }
        let shadow = self
            .elements
            .get_mut(&node.id)
            .ok_or(WebA11yError::ElementCreationFailed)?;
        // The view behind an unkeyed node changes with every rebuild.
        shadow.view = node.view.id();
        Ok(shadow)
    }

    /// Makes `children` the element children of `parent`, in order, moving
    /// only the elements that are out of place.
    fn place_children(&self, parent: &Element, children: &[PublishedNodeId]) -> WebA11yResult<()> {
        let current = parent.children();
        for (index, child) in children.iter().enumerate() {
            let Some(shadow) = self.elements.get(child) else {
                continue;
            };
            let at = current.item(index as u32);
            if at.as_ref() != Some(&shadow.element) {
                parent
                    .insert_before(&shadow.element, at.as_deref())
                    .map_err(|_| WebA11yError::AppendChildFailed)?;
            }
        }
        Ok(())
    }

    /// Gives DOM focus to the focused view's element, if it does not have it
    /// already.
    fn move_dom_focus(&self, focused: Option<PublishedNodeId>) {
        self.dom_focus.set(focused);
        let Some(element) = focused
            .and_then(|id| self.elements.get(&id))
            .and_then(|shadow| shadow.element.dyn_ref::<HtmlElement>())
        else {
            return;
        };
        if self.document.active_element().as_ref() == Some(element.as_ref()) {
            return;
        }
        let options = web_sys::FocusOptions::new();
        options.set_prevent_scroll(true);
        self.focusing.set(true);
        let _ = element.focus_with_options(&options);
        self.focusing.set(false);
    }

    /// Wires the container's listeners. One listener per event type on the
    /// container hears every element beneath it; the target says which.
    fn attach_listeners(&mut self) -> WebA11yResult<()> {
        // With a canvas to forward to, a tap has already clicked its view
        // through the pointer sequence below, and the browser still
        // synthesizes a click from it. Only a click with no pointer behind
        // it — a screen reader's activation, `element.click()` — is a
        // request; `detail` counts the clicks of a pointer and is zero for
        // a synthesized one.
        let forwards_pointer = self.canvas.is_some();
        {
            let requests = Rc::clone(&self.requests);
            let redraw = Rc::clone(&self.redraw);
            self.add_listener("click", move |event| {
                if forwards_pointer && is_pointer_click(&event) {
                    return;
                }
                if let Some(id) = node_id_of_target(&event) {
                    requests.borrow_mut().push(Request::Click(id));
                    wake(&redraw);
                }
            })?;
        }
        {
            let requests = Rc::clone(&self.requests);
            let redraw = Rc::clone(&self.redraw);
            let focusing = Rc::clone(&self.focusing);
            self.add_listener("focusin", move |event| {
                if focusing.get() {
                    return;
                }
                if let Some(id) = node_id_of_target(&event) {
                    requests.borrow_mut().push(Request::Focus(id));
                    wake(&redraw);
                }
            })?;
        }
        {
            let requests = Rc::clone(&self.requests);
            let redraw = Rc::clone(&self.redraw);
            self.add_listener("input", move |event| {
                let Some(element) = event
                    .target()
                    .and_then(|target| target.dyn_into::<Element>().ok())
                else {
                    return;
                };
                if !element.has_attribute("contenteditable") {
                    return;
                }
                if let Some(id) = node_id_of_element(&element) {
                    let value = element.text_content().unwrap_or_default();
                    requests.borrow_mut().push(Request::SetValue(id, value));
                    wake(&redraw);
                }
            })?;
        }
        // While an element holds focus, winit's canvas listeners hear
        // nothing. Every key is Lumina's — a Space on a `<button>` must not
        // also click it, a Tab must not move the browser's focus — so its
        // default is prevented and a clone goes to the canvas. Clipboard
        // chords keep their default, as the text-input driver leaves them.
        if let Some(canvas) = self.canvas.clone() {
            for event_type in ["keydown", "keyup"] {
                let canvas = canvas.clone();
                self.add_listener(event_type, move |event| {
                    let Some(key_event) = event.dyn_ref::<web_sys::KeyboardEvent>() else {
                        return;
                    };
                    if crate::web::ime::is_clipboard_combo(key_event) {
                        return;
                    }
                    key_event.prevent_default();
                    crate::web::ime::redispatch_to_canvas(key_event, &canvas);
                })?;
            }
            self.attach_pointer_forwarding(&canvas)?;
        }
        Ok(())
    }

    /// Wires the listeners that relay the pointer to the canvas.
    ///
    /// The original is default-prevented: on `pointerdown` that keeps the
    /// element from taking focus (a text field's `contenteditable` would
    /// otherwise pull focus from the text-input driver's hidden input) and
    /// suppresses the compatibility mouse events; on `wheel` it keeps the
    /// page from scrolling; `contextmenu` is prevented as winit prevents it
    /// on the canvas. Touch gestures are refused by `touch-action` on the
    /// container instead, so the browser never starts a scroll or a pinch
    /// and never cancels the pointer; `touchstart` is prevented as winit
    /// prevents it on the canvas, which keeps a touch from selecting text
    /// and from synthesizing mouse events, and needs a non-passive listener.
    ///
    /// Winit captures a mouse pointer on the canvas at `pointerdown`, so the
    /// rest of a mouse press goes to the canvas by itself. A touch pointer is
    /// implicitly captured by the element it went down on, so every event of
    /// a touch press arrives here and is forwarded.
    fn attach_pointer_forwarding(&mut self, canvas: &HtmlCanvasElement) -> WebA11yResult<()> {
        for event_type in FORWARDED_POINTER_EVENTS {
            let canvas = canvas.clone();
            self.add_listener(event_type, move |event| {
                let Some(pointer_event) = event.dyn_ref::<web_sys::PointerEvent>() else {
                    return;
                };
                pointer_event.prevent_default();
                crate::web::pointer::redispatch_pointer_to_canvas(pointer_event, &canvas);
            })?;
        }
        {
            let canvas = canvas.clone();
            self.add_listener("wheel", move |event| {
                let Some(wheel_event) = event.dyn_ref::<web_sys::WheelEvent>() else {
                    return;
                };
                wheel_event.prevent_default();
                crate::web::pointer::redispatch_wheel_to_canvas(wheel_event, &canvas);
            })?;
        }
        for event_type in ["contextmenu", "touchstart"] {
            self.add_listener(event_type, |event| event.prevent_default())?;
        }
        Ok(())
    }

    fn add_listener(
        &mut self,
        event_type: &'static str,
        handler: impl FnMut(web_sys::Event) + 'static,
    ) -> WebA11yResult<()> {
        debug_assert!(LISTENED_EVENTS.contains(&event_type));
        let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(web_sys::Event)>);
        // Browsers register `wheel` and `touchstart` listeners passive by
        // default, which makes their `preventDefault` a no-op.
        let options = web_sys::AddEventListenerOptions::new();
        options.set_passive(false);
        let target: &web_sys::EventTarget = self.container.as_ref();
        target
            .add_event_listener_with_callback_and_add_event_listener_options(
                event_type,
                closure.as_ref().unchecked_ref(),
                &options,
            )
            .map_err(|_| WebA11yError::ListenerFailed(event_type.to_owned()))?;
        self.listeners.push((event_type, closure));
        Ok(())
    }
}

impl Drop for WebAccessibilityBridge {
    fn drop(&mut self) {
        let target: &web_sys::EventTarget = self.container.as_ref();
        for (event_type, listener) in self.listeners.drain(..) {
            let _ = target
                .remove_event_listener_with_callback(event_type, listener.as_ref().unchecked_ref());
        }
        for (_, shadow) in self.elements.drain() {
            shadow.element.remove();
        }
        self.live_regions.host.remove();
        if self.owns_container {
            self.container.remove();
        }
    }
}

/// Whether a node's element takes part in focus: focus can land on its view
/// and the view is not disabled.
fn takes_focus(node: &PublishedNode<'_>) -> bool {
    node.actions.focus && !node.attrs.disabled
}

fn element_id(id: PublishedNodeId) -> String {
    format!("{ELEMENT_ID_PREFIX}{:x}", id.0)
}

fn node_id_of_element(element: &Element) -> Option<PublishedNodeId> {
    let id = element.id();
    let hex = id.strip_prefix(ELEMENT_ID_PREFIX)?;
    u64::from_str_radix(hex, 16).ok().map(PublishedNodeId)
}

fn node_id_of_target(event: &web_sys::Event) -> Option<PublishedNodeId> {
    let element = event.target()?.dyn_into::<Element>().ok()?;
    node_id_of_element(&element)
}

/// Whether a `click` was synthesized by the browser from a pointer press,
/// rather than requested outright by a script or assistive technology.
fn is_pointer_click(event: &web_sys::Event) -> bool {
    event
        .dyn_ref::<web_sys::MouseEvent>()
        .is_some_and(|click| click.detail() != 0)
}

/// The style that places the container over the canvas.
///
/// `touch-action:none` tells the browser no gesture of its own starts on the
/// elements, so a drag reaches the app as pointer moves instead of scrolling
/// the page, and a two-finger pinch is the app's too. Explicit `cursor`
/// overrides `auto`, which would otherwise turn text inside buttons and labels
/// into an I-beam above the canvas.
fn container_style(left: f64, top: f64, width: f64, height: f64, cursor: CursorStyle) -> String {
    let css_cursor = cursor.to_css();
    format!(
        "position:fixed;left:{left}px;top:{top}px;width:{width}px;height:{height}px;\
         overflow:visible;opacity:0;touch-action:none;cursor:{css_cursor};"
    )
}

fn wake(redraw: &RedrawHook) {
    if let Some(hook) = redraw.borrow().as_ref() {
        hook();
    }
}

fn set_attribute(element: &Element, name: &str, value: &str) -> WebA11yResult<()> {
    element
        .set_attribute(name, value)
        .map_err(|_| WebA11yError::AttributeSetFailed(name.to_owned()))
}

/// Sets exactly `attributes` on the element: each one changed only where its
/// value differs, and those set last time but absent now removed.
fn apply_attributes(
    shadow: &mut Shadow,
    attributes: Vec<(&'static str, Cow<'static, str>)>,
) -> WebA11yResult<()> {
    for (name, value) in &attributes {
        if shadow.element.get_attribute(name).as_deref() != Some(value.as_ref()) {
            set_attribute(&shadow.element, name, value)?;
        }
    }
    for name in &shadow.attributes {
        if !attributes.iter().any(|(set, _)| set == name) {
            let _ = shadow.element.remove_attribute(name);
        }
    }
    shadow.attributes = attributes.into_iter().map(|(name, _)| name).collect();
    Ok(())
}

/// Sets a leaf element's text, or strips the text a former leaf carried:
/// setting text content on a parent would replace its children.
fn apply_text(element: &Element, text: Option<&str>, has_children: bool) {
    if has_children {
        while let Some(first) = element.first_child() {
            if first.node_type() != web_sys::Node::TEXT_NODE {
                break;
            }
            let _ = element.remove_child(&first);
        }
        return;
    }
    let wanted = text.unwrap_or_default();
    if element.text_content().as_deref().unwrap_or_default() != wanted {
        element.set_text_content(text);
    }
}

/// The attributes a node's element carries, and the text it carries as
/// content.
///
/// `origin` is the parent element's window position; bounds are written
/// relative to it, since each element is positioned within its parent.
///
/// A leaf's text is its value — a text field's text, a label's words — or
/// failing that its label, so a browser reads it and a caption relation has
/// words to point at. A password's text is its bullets, as on desktop
/// ([`AccessibilityAttrs::published_value`]).
/// A number is `aria-valuenow`; a string value beside a number is its
/// `aria-valuetext`.
fn attributes_for(
    node: &PublishedNode<'_>,
    tabindex: Option<&'static str>,
    origin: (f32, f32),
    hidden_for_ime: bool,
) -> (Vec<(&'static str, Cow<'static, str>)>, Option<String>) {
    let attrs: &AccessibilityAttrs = &node.attrs;
    let mut out: Vec<(&'static str, Cow<'static, str>)> = Vec::with_capacity(16);
    let mut push = |name: &'static str, value: Cow<'static, str>| out.push((name, value));
    let owned = |s: &str| Cow::Owned(s.to_owned());
    let flag = |b: bool| Cow::Borrowed(if b { "true" } else { "false" });

    if hidden_for_ime {
        push("aria-hidden", Cow::Borrowed("true"));
    }

    if let Some(role) = role_to_aria_string(attrs.role) {
        push("role", Cow::Borrowed(role));
    }
    if let Some(dir) = node.web_dir_attribute() {
        push("dir", Cow::Borrowed(dir));
    }
    push("style", Cow::Owned(style_for(node, origin)));
    if let Some(tabindex) = tabindex {
        push("tabindex", Cow::Borrowed(tabindex));
    }
    if let Some(label) = &attrs.label {
        push("aria-label", owned(label));
    }
    if let Some(caption) = node.labelled_by {
        push("aria-labelledby", Cow::Owned(element_id(caption)));
    }
    if let Some(desc) = &attrs.description {
        push("aria-description", owned(desc));
    }
    if attrs.disabled {
        push("aria-disabled", Cow::Borrowed("true"));
    }
    // Shadow elements keep their semantic role (`alert`/`status`) for browsing,
    // while `aria-live="off"` suppresses implicit double-firing because the
    // bridge's persistent `WebLiveRegions` own live announcements.
    if attrs.live != Live::Off || matches!(attrs.role, Role::Alert | Role::Status) {
        push("aria-live", Cow::Borrowed(live_to_aria_string(Live::Off)));
    }

    let number = node.scroll_position.or(attrs.numeric_value);
    if let Some(number) = number {
        push("aria-valuenow", Cow::Owned(number.to_string()));
    }
    if let Some(min) = attrs.value_min {
        push("aria-valuemin", Cow::Owned(min.to_string()));
    }
    if let Some(max) = attrs.value_max {
        push("aria-valuemax", Cow::Owned(max.to_string()));
    }
    let value = attrs.published_value();
    if let (Some(value), Some(_)) = (value.as_deref(), number) {
        push("aria-valuetext", owned(value));
    }

    if let Some(expanded) = attrs.expanded {
        push("aria-expanded", flag(expanded));
    }
    if let Some(selected) = attrs.selected {
        push("aria-selected", flag(selected));
    }
    if let Some(checked) = attrs.checked {
        push("aria-checked", flag(checked));
    }
    if attrs.required {
        push("aria-required", Cow::Borrowed("true"));
    }
    if let Some(popup) = attrs.has_popup {
        push(
            "aria-haspopup",
            Cow::Borrowed(has_popup_to_aria_string(popup)),
        );
    }
    if let Some(shortcut) = &attrs.keyboard_shortcut {
        push("aria-keyshortcuts", owned(shortcut));
    }
    if let Role::Heading { level } = attrs.role {
        push("aria-level", Cow::Owned(level.to_string()));
    }
    if let Some(size) = attrs.set_size {
        push("aria-setsize", Cow::Owned(size.to_string()));
    }
    // ARIA counts a set from one where AccessKit counts from zero.
    if let Some(position) = attrs.position_in_set {
        push("aria-posinset", Cow::Owned((position + 1).to_string()));
    }
    if let Some(direction) = attrs.sort_direction {
        push(
            "aria-sort",
            Cow::Borrowed(sort_direction_to_aria_string(direction)),
        );
    }

    if matches!(attrs.role, Role::TextField) {
        if attrs.multiline {
            push("aria-multiline", Cow::Borrowed("true"));
        }
        if let Some(placeholder) = &attrs.placeholder {
            push("aria-placeholder", owned(placeholder));
        }
        // Editable text is `contenteditable`, which is what makes a browser
        // treat it as a text box a screen reader can type into; the text's
        // selection is then the browser's to report.
        if attrs.editable {
            push("contenteditable", Cow::Borrowed("true"));
        } else {
            push("aria-readonly", Cow::Borrowed("true"));
        }
    }

    let text = if number.is_some() {
        None
    } else {
        value.map(Cow::into_owned).or_else(|| attrs.label.clone())
    };
    (out, text)
}

/// The element's box: over its view, relative to its parent element, inert
/// to the pointer through the container. `all:unset` clears the user-agent
/// styles a `<button>` or `<ul>` would otherwise bring, so the box is exactly
/// the view's. A view that clips its children clips its elements too, so a
/// row scrolled out of a list is not found by touch.
fn style_for(node: &PublishedNode<'_>, origin: (f32, f32)) -> String {
    let (x, y, width, height) = node
        .bounds
        .map(|b| (b.x - origin.0, b.y - origin.1, b.width, b.height))
        .unwrap_or((0.0, 0.0, 0.0, 0.0));
    let overflow = match node.view.style.overflow {
        Overflow::Visible => "",
        Overflow::Hidden | Overflow::Scroll => "overflow:hidden;",
    };
    format!(
        "all:unset;display:block;position:absolute;left:{x}px;top:{y}px;\
         width:{width}px;height:{height}px;{overflow}"
    )
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod tests {
    use super::*;
    use crate::api::design::Space;
    use crate::api::ime::{ImeContentKind, ImeContentType};
    use crate::api::{EventResult, Style, View};
    use crate::layout::{InteractionContext, OverlayFocus, OverlayLayer, RenderTransform};
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn document() -> Document {
        web_sys::window().unwrap().document().unwrap()
    }

    /// Helper to create a test container
    fn create_test_container(id: &str) -> Element {
        let container = document().create_element("div").unwrap();
        container.set_id(id);
        document().body().unwrap().append_child(&container).unwrap();
        container
    }

    /// Helper to clean up a test container
    fn cleanup_container(container: &Element) {
        container.remove();
    }

    fn make_view_tree(root: View, width: f32, height: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("layout tree creation");
        tree.compute_layout(width, height)
            .expect("layout computation");
        tree
    }

    /// A bridge with one published view under a root, and the view's element.
    fn published(id: &str, view: View) -> (WebAccessibilityBridge, Element, ViewTree) {
        let container = create_test_container(id);
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(View::new().key("app").child(view.key("node")), 400.0, 300.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let element = bridge.element_for_key(None, "node").unwrap().clone();
        (bridge, element, tree)
    }

    fn finish(bridge: WebAccessibilityBridge) {
        let container = bridge.container().clone();
        drop(bridge);
        cleanup_container(&container);
    }

    fn attr(element: &Element, name: &str) -> Option<String> {
        element.get_attribute(name)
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
        let (bridge, text, _) = published("static-text-test", View::new().text("Ready to save"));
        assert_eq!(attr(&text, "role"), None, "presentational hides it");
        assert_eq!(text.text_content().as_deref(), Some("Ready to save"));
        finish(bridge);

        let (bridge, label, _) =
            published("label-test", View::new().role(Role::Label).label("Volume"));
        assert_eq!(attr(&label, "role"), None);
        assert_eq!(label.text_content().as_deref(), Some("Volume"));
        finish(bridge);
    }

    /// `<menuitem>` is no longer HTML — a browser parses it as an unknown
    /// element — so a menu item is a `div` whose semantics come from ARIA.
    #[wasm_bindgen_test]
    fn a_menu_item_is_a_div_with_the_aria_role() {
        let (bridge, item, _) = published(
            "menuitem-test",
            View::new().role(Role::MenuItem).label("Cut"),
        );
        assert_eq!(item.tag_name().to_lowercase(), "div");
        assert_eq!(attr(&item, "role").as_deref(), Some("menuitem"));
        finish(bridge);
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
        let (bridge, row, _) = published(
            "posinset-test",
            View::new()
                .role(Role::ListItem)
                .label("Row")
                .a11y_in_set(3, 900),
        );
        assert_eq!(attr(&row, "aria-posinset").as_deref(), Some("4"));
        assert_eq!(attr(&row, "aria-setsize").as_deref(), Some("900"));
        finish(bridge);
    }

    /// A sorted column says which way; an unsorted one says nothing at all.
    #[wasm_bindgen_test]
    fn bridge_sets_sort_direction_only_when_sorted() {
        let container = create_test_container("sort-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("table")
                .child(
                    View::new()
                        .key("name")
                        .role(Role::ColumnHeader)
                        .label("Name")
                        .a11y_sort_direction(SortDirection::Ascending),
                )
                .child(
                    View::new()
                        .key("size")
                        .role(Role::ColumnHeader)
                        .label("Size"),
                ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let sorted = bridge.element_for_key(None, "name").unwrap();
        let unsorted = bridge.element_for_key(None, "size").unwrap();
        assert_eq!(attr(sorted, "aria-sort").as_deref(), Some("ascending"));
        assert_eq!(attr(unsorted, "aria-sort"), None);
        finish(bridge);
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
        let (bridge, trigger, _) = published(
            "haspopup-test",
            View::new()
                .role(Role::Button)
                .label("Theme")
                .a11y_has_popup(HasPopup::Menu),
        );
        assert_eq!(attr(&trigger, "aria-haspopup").as_deref(), Some("menu"));
        finish(bridge);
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
        drop(result);
        cleanup_container(&container);
    }

    #[wasm_bindgen_test]
    fn bridge_create_with_container() {
        let bridge = WebAccessibilityBridge::create_with_container("a11y-auto-container").unwrap();
        let container = bridge.container().clone();
        assert_eq!(attr(&container, "role").as_deref(), Some("application"));
        assert_eq!(
            attr(&container, "aria-label").as_deref(),
            Some("Lumina Application")
        );
        assert!(container.is_connected());
        drop(bridge);
        assert!(!container.is_connected(), "removed with the bridge");
    }

    /// The bridge made for a canvas sits beside it, over it, and takes the
    /// canvas out of the tab order and the accessibility tree: the elements
    /// are what a screen reader reads now.
    #[wasm_bindgen_test]
    fn a_canvas_bridge_sits_beside_the_canvas_and_hides_it() {
        let canvas: HtmlCanvasElement = document()
            .create_element("canvas")
            .unwrap()
            .dyn_into()
            .unwrap();
        canvas.set_attribute("tabindex", "0").unwrap();
        canvas
            .set_attribute(
                "style",
                "position:fixed;left:30px;top:20px;width:200px;height:100px;",
            )
            .unwrap();
        document().body().unwrap().append_child(&canvas).unwrap();

        let mut bridge = WebAccessibilityBridge::for_canvas(&canvas).unwrap();
        assert_eq!(attr(&canvas, "tabindex").as_deref(), Some("-1"));
        assert_eq!(attr(&canvas, "aria-hidden").as_deref(), Some("true"));
        assert_eq!(
            canvas.next_element_sibling().as_ref(),
            Some(bridge.container())
        );

        let tree = make_view_tree(View::new().key("app"), 200.0, 100.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let rect = bridge.container().get_bounding_client_rect();
        assert_eq!((rect.left(), rect.top()), (30.0, 20.0));
        assert_eq!((rect.width(), rect.height()), (200.0, 100.0));

        drop(bridge);
        canvas.remove();
    }

    /// Elements nest as the views nest, each with its role, so a screen
    /// reader's tree navigation matches the desktop tree and the visual one.
    #[wasm_bindgen_test]
    fn elements_nest_as_the_views_nest() {
        let container = create_test_container("nesting-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .role(Role::Main)
                .child(
                    View::new()
                        .key("toolbar")
                        .role(Role::Toolbar)
                        .child(View::new().key("save").role(Role::Button).label("Save"))
                        .child(View::new().key("open").role(Role::Button).label("Open")),
                )
                .child(View::new().key("status").text("Ready")),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let app = bridge.element_for_key(None, "app").unwrap();
        assert_eq!(app.parent_element().as_ref(), Some(bridge.container()));
        assert_eq!(app.tag_name().to_lowercase(), "main");
        let toolbar = bridge.element_for_key(None, "toolbar").unwrap();
        assert_eq!(toolbar.parent_element().as_ref(), Some(app));
        assert_eq!(attr(toolbar, "role").as_deref(), Some("toolbar"));
        let save = bridge.element_for_key(None, "save").unwrap();
        let open = bridge.element_for_key(None, "open").unwrap();
        assert_eq!(toolbar.children().item(0).as_ref(), Some(save));
        assert_eq!(toolbar.children().item(1).as_ref(), Some(open));
        assert_eq!(save.tag_name().to_lowercase(), "button");
        assert_eq!(attr(save, "aria-label").as_deref(), Some("Save"));
        let status = bridge.element_for_key(None, "status").unwrap();
        assert_eq!(app.children().item(1).as_ref(), Some(status));
        assert_eq!(bridge.node_count(), 5);
        finish(bridge);
    }

    /// A hidden subtree is absent, its children included.
    #[wasm_bindgen_test]
    fn a_hidden_subtree_is_absent() {
        let container = create_test_container("hidden-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("shown").role(Role::Button).label("Shown"))
                .child(
                    View::new()
                        .key("hidden")
                        .role(Role::Button)
                        .label("Hidden")
                        .a11y_hidden(true)
                        .child(View::new().key("inside").text("Inside")),
                ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        assert!(bridge.element_for_key(None, "shown").is_some());
        assert!(bridge.element_for_key(None, "hidden").is_none());
        assert!(bridge.element_for_key(None, "inside").is_none());
        assert_eq!(bridge.node_count(), 2);
        finish(bridge);
    }

    fn save_button() -> View {
        View::new()
            .key("save")
            .label("Save")
            .role(Role::Button)
            .style(Style::new().width(80.0).height(30.0))
            .on_click(|| {})
    }

    fn layer(key: &str) -> OverlayLayer {
        let mut tree = ViewTree::new(
            View::new()
                .key("sheet")
                .role(Role::Dialog)
                .style(
                    Style::new()
                        .padding_left(Space::Px(10.0))
                        .padding_top(Space::Px(5.0)),
                )
                .child(save_button()),
        )
        .expect("layer tree");
        // The text-free layout path lays out only the main tree.
        tree.compute_layout(200.0, 100.0).expect("layer layout");
        tree.set_transform(RenderTransform::with_offset(100.0, 50.0));
        OverlayLayer::new(key, tree)
    }

    fn tree_with_layers(layers: Vec<OverlayLayer>) -> ViewTree {
        let mut tree = make_view_tree(
            View::new()
                .key("app")
                .style(Style::new().width(400.0).height(300.0))
                .child(save_button()),
            400.0,
            300.0,
        );
        for layer in layers {
            tree.set_overlay(layer);
        }
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree
    }

    /// An overlay layer is published beside the main tree, as a sibling at
    /// the top, and a key both trees hold gets an element in each.
    #[wasm_bindgen_test]
    fn a_layer_is_published_beside_the_main_tree() {
        let container = create_test_container("layer-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = tree_with_layers(vec![layer("dialog")]);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let roots = bridge.container().children();
        assert_eq!(roots.length(), 2);
        assert_eq!(roots.item(0).as_ref(), bridge.element_for_key(None, "app"));
        let sheet = bridge.element_for_key(Some("dialog"), "sheet").unwrap();
        assert_eq!(roots.item(1).as_ref(), Some(sheet));
        assert_eq!(attr(sheet, "role").as_deref(), Some("dialog"));
        let main_save = bridge.element_for_key(None, "save").unwrap();
        let layer_save = bridge.element_for_key(Some("dialog"), "save").unwrap();
        assert_ne!(main_save, layer_save);
        assert_eq!(layer_save.parent_element().as_ref(), Some(sheet));
        finish(bridge);
    }

    /// Everything beneath the topmost focus trap is out of the keyboard's
    /// reach, so it is out of the screen reader's too; layers above it stay.
    #[wasm_bindgen_test]
    fn a_focus_trap_hides_everything_beneath_it() {
        let container = create_test_container("trap-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = tree_with_layers(vec![
            layer("toast"),
            layer("dialog").focus(OverlayFocus::Trapped),
            layer("tooltip"),
        ]);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let roots = bridge.container().children();
        assert_eq!(roots.length(), 2);
        assert_eq!(
            roots.item(0).as_ref(),
            bridge.element_for_key(Some("dialog"), "sheet")
        );
        assert_eq!(
            roots.item(1).as_ref(),
            bridge.element_for_key(Some("tooltip"), "sheet")
        );
        assert!(bridge.element_for_key(None, "app").is_none());
        assert!(bridge.element_for_key(Some("toast"), "sheet").is_none());
        finish(bridge);
    }

    /// An element survives a second update with the same key — the same DOM
    /// object, updated in place — which is what keeps DOM focus and a screen
    /// reader's cursor from being thrown away every frame; an element whose
    /// view is gone is removed.
    #[wasm_bindgen_test]
    fn an_element_survives_a_second_update_with_the_same_key() {
        let container = create_test_container("identity-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let mut tree = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("1 unread")
                    .child(View::new().key("extra").text("extra")),
            ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let badge = bridge.element_for_key(None, "badge").unwrap().clone();
        assert_eq!(attr(&badge, "aria-label").as_deref(), Some("1 unread"));
        assert!(bridge.element_for_key(None, "extra").is_some());

        tree.set_root(
            View::new().key("app").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("2 unread"),
            ),
        )
        .unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let badge_again = bridge.element_for_key(None, "badge").unwrap();
        assert_eq!(&badge, badge_again, "the same DOM object");
        assert_eq!(attr(&badge, "aria-label").as_deref(), Some("2 unread"));
        assert!(badge.is_connected());
        assert!(bridge.element_for_key(None, "extra").is_none());
        assert_eq!(badge.children().length(), 0, "gone from the DOM too");
        finish(bridge);
    }

    /// A gone attribute is removed, not left over from the last update.
    #[wasm_bindgen_test]
    fn an_attribute_that_no_longer_applies_is_removed() {
        let container = create_test_container("attr-removal-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let build = |expanded: Option<bool>| {
            let mut section = View::new().key("section").role(Role::DisclosureTriangle);
            if let Some(expanded) = expanded {
                section = section.a11y_expanded(expanded);
            }
            View::new().key("app").child(section)
        };
        let mut tree = make_view_tree(build(Some(true)), 400.0, 300.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let section = bridge.element_for_key(None, "section").unwrap().clone();
        assert_eq!(attr(&section, "aria-expanded").as_deref(), Some("true"));

        tree.set_root(build(None)).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        assert_eq!(attr(&section, "aria-expanded"), None);
        finish(bridge);
    }

    /// Each element sits over its view, positioned within its parent's
    /// element, so touch exploration lands on the right control.
    #[wasm_bindgen_test]
    fn elements_sit_over_their_views() {
        let container = create_test_container("bounds-test");
        container
            .set_attribute(
                "style",
                "position:fixed;left:0;top:0;width:400px;height:300px;",
            )
            .unwrap();
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .style(
                    Style::new()
                        .width(400.0)
                        .height(300.0)
                        .padding_left(Space::Px(20.0))
                        .padding_top(Space::Px(10.0)),
                )
                .child(
                    View::new()
                        .key("panel")
                        .style(
                            Style::new()
                                .width(200.0)
                                .height(100.0)
                                .padding_left(Space::Px(15.0))
                                .padding_top(Space::Px(5.0)),
                        )
                        .child(
                            View::new()
                                .key("btn")
                                .role(Role::Button)
                                .style(Style::new().width(100.0).height(40.0)),
                        ),
                ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let panel = bridge.element_for_key(None, "panel").unwrap();
        let rect = panel.get_bounding_client_rect();
        assert_eq!((rect.left(), rect.top()), (20.0, 10.0));
        assert_eq!((rect.width(), rect.height()), (200.0, 100.0));
        let btn = bridge.element_for_key(None, "btn").unwrap();
        let rect = btn.get_bounding_client_rect();
        assert_eq!((rect.left(), rect.top()), (35.0, 15.0));
        assert_eq!((rect.width(), rect.height()), (100.0, 40.0));
        finish(bridge);
    }

    /// The focused view's element takes DOM focus and is the one tab stop;
    /// every other focusable element is reachable but not in the tab order.
    #[wasm_bindgen_test]
    fn focus_moves_from_lumina_to_the_dom() {
        let container = create_test_container("focus-out-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("first").role(Role::Button).focusable(true))
                .child(View::new().key("second").role(Role::Button).focusable(true))
                .child(View::new().key("caption").text("Caption")),
            400.0,
            300.0,
        );
        let mut state = InteractionContext::new();
        state.set_focused(Some("second"));
        let focused = tree.accessibility_focus(&state);
        bridge
            .update(&tree, focused, DomFocusOwner::Bridge)
            .unwrap();

        let first = bridge.element_for_key(None, "first").unwrap();
        let second = bridge.element_for_key(None, "second").unwrap();
        let caption = bridge.element_for_key(None, "caption").unwrap();
        assert_eq!(attr(first, "tabindex").as_deref(), Some("-1"));
        assert_eq!(attr(second, "tabindex").as_deref(), Some("0"));
        assert_eq!(attr(caption, "tabindex"), None);
        assert_eq!(document().active_element().as_ref(), Some(second));
        assert!(
            bridge.drain_actions(&tree).is_empty(),
            "the bridge's own focus move is not a request"
        );
        finish(bridge);
    }

    /// With nothing focused, the first focusable element is the tab stop, so
    /// a Tab from the browser's chrome lands in the app.
    #[wasm_bindgen_test]
    fn the_first_focusable_element_is_the_tab_stop_when_nothing_is_focused() {
        let container = create_test_container("roving-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("caption").text("Caption"))
                .child(View::new().key("first").role(Role::Button).focusable(true))
                .child(View::new().key("second").role(Role::Button).focusable(true)),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let first = bridge.element_for_key(None, "first").unwrap();
        let second = bridge.element_for_key(None, "second").unwrap();
        assert_eq!(attr(first, "tabindex").as_deref(), Some("0"));
        assert_eq!(attr(second, "tabindex").as_deref(), Some("-1"));
        finish(bridge);
    }

    /// While the text-input driver holds focus for a text field, the bridge
    /// leaves DOM focus where it is and hides its shadow twin (`aria-hidden`
    /// and `tabindex="-1"`) so screen readers do not see two textboxes, then
    /// restores the twin when editing ends.
    #[wasm_bindgen_test]
    fn the_bridge_leaves_focus_with_the_text_input() {
        let container = create_test_container("focus-owner-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("field")
                    .role(Role::TextField)
                    .focusable(true)
                    .on_ime(|_| EventResult::Consume),
            ),
            400.0,
            300.0,
        );
        let mut state = InteractionContext::new();
        state.set_focused(Some("field"));
        let focused = tree.accessibility_focus(&state);
        bridge
            .update(&tree, focused, DomFocusOwner::TextInput)
            .unwrap();

        let field = bridge.element_for_key(None, "field").unwrap();
        assert_eq!(attr(field, "aria-hidden").as_deref(), Some("true"));
        assert_eq!(attr(field, "tabindex").as_deref(), Some("-1"));
        assert_ne!(document().active_element().as_ref(), Some(field));

        // When editing ends (without mutating the tree), the shadow twin is
        // exposed again and rejoins the tab order.
        bridge
            .update(&tree, focused, DomFocusOwner::Bridge)
            .unwrap();
        let field = bridge.element_for_key(None, "field").unwrap();
        assert_eq!(attr(field, "aria-hidden"), None);
        assert_eq!(attr(field, "tabindex").as_deref(), Some("0"));
        finish(bridge);
    }

    /// Browser-driven focus — a screen reader's own navigation, a Tab the
    /// canvas did not see — moves Lumina's focus to that view, so the ring
    /// is drawn where typing goes.
    #[wasm_bindgen_test]
    fn focus_moves_from_the_dom_to_lumina() {
        let container = create_test_container("focus-in-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let mut tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("first").role(Role::Button).focusable(true))
                .child(View::new().key("second").role(Role::Button).focusable(true)),
            400.0,
            300.0,
        );
        let mut state = InteractionContext::new();
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let second = bridge.element_for_key(None, "second").unwrap().clone();
        second.dyn_ref::<HtmlElement>().unwrap().focus().unwrap();
        // Chrome moves focus at once but delivers the focus events only while
        // the page has system focus, which a headless page does not always
        // hold; what the browser would then send on regaining it is the same
        // bubbling `focusin`.
        if !document().has_focus().unwrap_or(true) {
            let init = web_sys::EventInit::new();
            init.set_bubbles(true);
            let event = web_sys::Event::new_with_event_init_dict("focusin", &init).unwrap();
            second.dispatch_event(&event).unwrap();
        }

        let actions = bridge.drain_actions(&tree);
        let second_view = tree.find_view_by_key("second").unwrap();
        assert_eq!(actions, [AccessibilityAction::Focus(second_view)]);
        for action in actions {
            assert!(tree.perform_accessibility_action(&mut state, action));
        }
        assert_eq!(state.focused(), Some("second"));
        finish(bridge);
    }

    /// A screen reader's activation is a `click` on the element; it reaches
    /// the view's handler through the same action desktop performs.
    #[wasm_bindgen_test]
    fn a_click_on_an_element_reaches_the_views_handler() {
        let container = create_test_container("click-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let clicked = Rc::new(Cell::new(0));
        let count = Rc::clone(&clicked);
        let mut tree = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("save")
                    .role(Role::Button)
                    .label("Save")
                    .on_click(move || count.set(count.get() + 1)),
            ),
            400.0,
            300.0,
        );
        let mut state = InteractionContext::new();
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let save = bridge.element_for_key(None, "save").unwrap().clone();
        save.dyn_ref::<HtmlElement>().unwrap().click();

        let actions = bridge.drain_actions(&tree);
        assert_eq!(
            actions,
            [AccessibilityAction::Click(
                tree.find_view_by_key("save").unwrap()
            )]
        );
        for action in actions {
            tree.perform_accessibility_action(&mut state, action);
        }
        assert_eq!(clicked.get(), 1);
        assert!(bridge.drain_actions(&tree).is_empty(), "drained once");
        finish(bridge);
    }

    /// A request resolves by key, so one made against a tree that has since
    /// rebuilt still reaches the view that took the node's place; a request
    /// for a view that is gone is dropped.
    #[wasm_bindgen_test]
    fn a_request_reaches_the_view_in_the_rebuilt_tree() {
        let container = create_test_container("rebuilt-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let build = |keys: &[&'static str]| {
            let mut root = View::new().key("app");
            for key in keys {
                root = root.child(View::new().key(*key).role(Role::Button).on_click(|| {}));
            }
            root
        };
        let mut tree = make_view_tree(build(&["save", "open"]), 400.0, 300.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let old_save = tree.find_view_by_key("save").unwrap();
        for key in ["save", "open"] {
            let element = bridge.element_for_key(None, key).unwrap().clone();
            element.dyn_ref::<HtmlElement>().unwrap().click();
        }

        tree.set_root(build(&["save"])).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        let new_save = tree.find_view_by_key("save").unwrap();
        assert_ne!(old_save, new_save);

        assert_eq!(
            bridge.drain_actions(&tree),
            [AccessibilityAction::Click(new_save)]
        );
        finish(bridge);
    }

    /// An edit typed into an editable element becomes a `SetValue` carrying
    /// the element's text.
    #[wasm_bindgen_test]
    fn an_edit_on_an_editable_element_becomes_set_value() {
        let container = create_test_container("input-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("field")
                    .role(Role::TextField)
                    .a11y_value("hello")
                    .on_ime(|_| EventResult::Consume),
            ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let field = bridge.element_for_key(None, "field").unwrap().clone();
        assert_eq!(attr(&field, "contenteditable").as_deref(), Some("true"));
        assert_eq!(field.text_content().as_deref(), Some("hello"));
        field.set_text_content(Some("hello world"));
        // A browser's `input` bubbles, which is how it reaches the container.
        let init = web_sys::EventInit::new();
        init.set_bubbles(true);
        let event = web_sys::Event::new_with_event_init_dict("input", &init).unwrap();
        field.dispatch_event(&event).unwrap();

        assert_eq!(
            bridge.drain_actions(&tree),
            [AccessibilityAction::SetValue {
                view: tree.find_view_by_key("field").unwrap(),
                value: "hello world".to_owned(),
            }]
        );
        finish(bridge);
    }

    /// A control is named by the caption it points at: `aria-labelledby`
    /// against the caption's element, with the control's own label dropped so
    /// it cannot shadow the caption. A caption that is not published names
    /// nothing, so the label stays.
    #[wasm_bindgen_test]
    fn a_caption_names_its_control_by_relation() {
        let container = create_test_container("labelledby-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("caption").text("Temperature"))
                .child(
                    View::new()
                        .key("temp")
                        .role(Role::Slider)
                        .label("Slider")
                        .a11y_number(20.0, 0.0..=40.0)
                        .a11y_labelled_by("caption"),
                )
                .child(
                    View::new()
                        .key("orphan")
                        .role(Role::Slider)
                        .label("Slider")
                        .a11y_number(20.0, 0.0..=40.0)
                        .a11y_labelled_by("no-such-caption"),
                ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let caption = bridge.element_for_key(None, "caption").unwrap();
        let temp = bridge.element_for_key(None, "temp").unwrap();
        assert_eq!(attr(temp, "aria-labelledby"), Some(caption.id()));
        assert_eq!(
            attr(temp, "aria-label"),
            None,
            "the caption is the name now"
        );
        assert_eq!(
            document().get_element_by_id(&caption.id()).as_ref(),
            Some(caption),
            "the relation resolves in the document"
        );
        let orphan = bridge.element_for_key(None, "orphan").unwrap();
        assert_eq!(attr(orphan, "aria-labelledby"), None);
        assert_eq!(attr(orphan, "aria-label").as_deref(), Some("Slider"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sync_with_description() {
        let (bridge, button, _) = published(
            "a11y-test-desc",
            View::new()
                .role(Role::Button)
                .label("Submit")
                .a11y_description("Submit the form and send data"),
        );
        assert_eq!(
            attr(&button, "aria-description").as_deref(),
            Some("Submit the form and send data")
        );
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_disabled_state() {
        let (bridge, button, _) = published(
            "a11y-test-disabled",
            View::new()
                .role(Role::Button)
                .label("Disabled Button")
                .focusable(true)
                .a11y_disabled(true),
        );
        assert_eq!(attr(&button, "aria-disabled").as_deref(), Some("true"));
        assert_eq!(attr(&button, "tabindex"), None, "not a tab stop");
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_live_region() {
        let container = create_test_container("a11y-test-live");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();

        // Persistent polite/assertive live regions are pre-mounted in body.
        assert_eq!(
            attr(&bridge.live_regions.polite[0], "aria-live").as_deref(),
            Some("polite")
        );
        assert_eq!(
            attr(&bridge.live_regions.polite[0], "aria-atomic").as_deref(),
            Some("true")
        );
        assert_eq!(
            attr(&bridge.live_regions.assertive[0], "aria-live").as_deref(),
            Some("assertive")
        );
        assert_eq!(
            attr(&bridge.live_regions.assertive[0], "aria-atomic").as_deref(),
            Some("true")
        );
        assert!(bridge.live_regions.host.parent_element().is_some());

        // Initial publish records baseline silently; shadow element suppresses
        // duplicate implicit live announcements.
        let initial = make_view_tree(
            View::new().key("root").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("3 unread")
                    .live(Live::Polite),
            ),
            200.0,
            100.0,
        );
        bridge
            .update(&initial, None, DomFocusOwner::Bridge)
            .unwrap();
        let badge = bridge.element_for_key(None, "badge").unwrap().clone();
        assert_eq!(attr(&badge, "role").as_deref(), Some("status"));
        assert_eq!(attr(&badge, "aria-live").as_deref(), Some("off"));
        assert_eq!(
            bridge.live_regions.polite[bridge.live_regions.polite_slot]
                .text_content()
                .as_deref(),
            Some("")
        );

        // Updating the badge announces politely; adding an error announces assertively.
        let updated = make_view_tree(
            View::new()
                .key("root")
                .child(
                    View::new()
                        .key("badge")
                        .role(Role::Status)
                        .label("4 unread")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("err")
                        .role(Role::Alert)
                        .label("This field is required")
                        .live(Live::Assertive),
                ),
            200.0,
            100.0,
        );
        bridge.mark_dirty();
        bridge
            .update(&updated, None, DomFocusOwner::Bridge)
            .unwrap();
        assert_eq!(
            bridge.live_regions.polite[bridge.live_regions.polite_slot]
                .text_content()
                .as_deref(),
            Some("4 unread")
        );
        let first_assertive_slot = bridge.live_regions.assertive_slot;
        assert_eq!(
            bridge.live_regions.assertive[first_assertive_slot]
                .text_content()
                .as_deref(),
            Some("This field is required")
        );

        // Clearing and re-triggering identical error alternates assertive slots.
        let cleared = make_view_tree(
            View::new().key("root").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("4 unread")
                    .live(Live::Polite),
            ),
            200.0,
            100.0,
        );
        bridge.mark_dirty();
        bridge
            .update(&cleared, None, DomFocusOwner::Bridge)
            .unwrap();
        bridge.mark_dirty();
        bridge
            .update(&updated, None, DomFocusOwner::Bridge)
            .unwrap();
        assert_ne!(
            bridge.live_regions.assertive_slot, first_assertive_slot,
            "repeating identical text alternates slots to force a DOM mutation"
        );
        assert_eq!(
            bridge.live_regions.assertive[bridge.live_regions.assertive_slot]
                .text_content()
                .as_deref(),
            Some("This field is required")
        );
        assert_eq!(
            bridge.live_regions.assertive[first_assertive_slot]
                .text_content()
                .as_deref(),
            Some("")
        );

        let live_host = bridge.live_regions.host.clone();
        finish(bridge);
        assert!(
            live_host.parent_element().is_none(),
            "dropping bridge removes persistent live regions"
        );
    }

    /// A slider's number is `aria-valuenow`, its range the min and max, and a
    /// string beside the number the value's text.
    #[wasm_bindgen_test]
    fn bridge_sets_slider_values() {
        let (bridge, slider, _) = published(
            "a11y-test-slider",
            View::new()
                .role(Role::Slider)
                .label("Volume")
                .a11y_number(50.0, 0.0..=100.0)
                .a11y_value("50%"),
        );
        assert_eq!(attr(&slider, "role").as_deref(), Some("slider"));
        assert_eq!(attr(&slider, "aria-valuenow").as_deref(), Some("50"));
        assert_eq!(attr(&slider, "aria-valuemin").as_deref(), Some("0"));
        assert_eq!(attr(&slider, "aria-valuemax").as_deref(), Some("100"));
        assert_eq!(attr(&slider, "aria-valuetext").as_deref(), Some("50%"));
        assert_eq!(slider.text_content().as_deref(), Some(""));
        finish(bridge);
    }

    /// A scrollbar's number is where its container stands now, read from the
    /// live offsets on every update.
    #[wasm_bindgen_test]
    fn a_scrollbar_reports_where_the_content_has_scrolled_to() {
        let container = create_test_container("scrollbar-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let mut tree = make_view_tree(
            View::new().key("app").child(
                View::new().key("content").child(
                    View::new()
                        .key("bar")
                        .role(Role::ScrollBar)
                        .a11y_number(0.0, 0.0..=1200.0)
                        .a11y_scroll_position("content", crate::a11y::ScrollAxis::Vertical),
                ),
            ),
            400.0,
            300.0,
        );
        tree.set_scroll_offset_current_by_key("content", 0.0, -320.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let bar = bridge.element_for_key(None, "bar").unwrap();
        assert_eq!(attr(bar, "aria-valuenow").as_deref(), Some("320"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_expanded_state() {
        let (bridge, button, _) = published(
            "a11y-test-expanded",
            View::new()
                .role(Role::Button)
                .label("Menu")
                .a11y_expanded(true),
        );
        assert_eq!(attr(&button, "aria-expanded").as_deref(), Some("true"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_selected_state() {
        let (bridge, tab, _) = published(
            "a11y-test-selected",
            View::new()
                .role(Role::Tab)
                .label("Tab 1")
                .a11y_selected(true),
        );
        assert_eq!(attr(&tab, "aria-selected").as_deref(), Some("true"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_checked_state() {
        let (bridge, checkbox, _) = published(
            "a11y-test-checked",
            View::new()
                .role(Role::Checkbox)
                .label("Accept Terms")
                .a11y_checked(true),
        );
        assert_eq!(attr(&checkbox, "aria-checked").as_deref(), Some("true"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_keyboard_shortcut() {
        let (bridge, button, _) = published(
            "a11y-test-shortcut",
            View::new()
                .role(Role::Button)
                .label("Save")
                .a11y_keyboard_shortcut("Ctrl+S"),
        );
        assert_eq!(
            attr(&button, "aria-keyshortcuts").as_deref(),
            Some("Ctrl+S")
        );
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_heading_level() {
        let (bridge, heading, _) = published(
            "a11y-test-heading",
            View::new()
                .role(Role::Heading { level: 2 })
                .label("Section Title"),
        );
        assert_eq!(attr(&heading, "role").as_deref(), Some("heading"));
        assert_eq!(attr(&heading, "aria-level").as_deref(), Some("2"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_uses_semantic_html() {
        let container = create_test_container("a11y-test-semantic");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let tree = make_view_tree(
            View::new()
                .key("app")
                .child(View::new().key("button").role(Role::Button).label("Button"))
                .child(View::new().key("link").role(Role::Link).label("Link"))
                .child(View::new().key("main").role(Role::Main).label("Main"))
                .child(View::new().key("nav").role(Role::Navigation).label("Nav"))
                .child(
                    View::new()
                        .key("list")
                        .role(Role::List)
                        .child(View::new().key("item").role(Role::ListItem).label("Item")),
                ),
            400.0,
            300.0,
        );
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

        let tag = |key: &str| {
            bridge
                .element_for_key(None, key)
                .unwrap()
                .tag_name()
                .to_lowercase()
        };
        assert_eq!(tag("button"), "button");
        assert_eq!(tag("link"), "a");
        assert_eq!(tag("main"), "main");
        assert_eq!(tag("nav"), "nav");
        assert_eq!(tag("list"), "ul");
        assert_eq!(tag("item"), "li");
        finish(bridge);
    }

    /// A role change calls for a different element; the node keeps its
    /// place, with a new DOM object.
    #[wasm_bindgen_test]
    fn a_role_change_replaces_the_element() {
        let container = create_test_container("retag-test");
        let mut bridge = WebAccessibilityBridge::new(container).unwrap();
        let build = |role: Role| {
            View::new()
                .key("app")
                .child(View::new().key("node").role(role))
        };
        let mut tree = make_view_tree(build(Role::Button), 400.0, 300.0);
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let button = bridge.element_for_key(None, "node").unwrap().clone();

        tree.set_root(build(Role::Group)).unwrap();
        tree.compute_layout(400.0, 300.0).unwrap();
        bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();
        let group = bridge.element_for_key(None, "node").unwrap();
        assert_ne!(&button, group);
        assert!(!button.is_connected());
        assert_eq!(group.tag_name().to_lowercase(), "div");
        assert_eq!(
            group.parent_element().as_ref(),
            bridge.element_for_key(None, "app")
        );
        finish(bridge);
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

        let err = WebA11yError::ListenerFailed("click".to_string());
        assert!(err.to_string().contains("click"));
    }

    // =========================================================================
    // Text Field ARIA Tests
    // =========================================================================

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_editable() {
        let (bridge, field, _) = published(
            "a11y-test-editable",
            View::new()
                .role(Role::TextField)
                .label("Username")
                .on_ime(|_| EventResult::Consume),
        );
        assert_eq!(attr(&field, "role").as_deref(), Some("textbox"));
        assert_eq!(attr(&field, "contenteditable").as_deref(), Some("true"));
        assert_eq!(attr(&field, "aria-readonly"), None);
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_readonly() {
        let (bridge, field, _) = published(
            "a11y-test-readonly",
            View::new().role(Role::TextField).label("Display Name"),
        );
        assert_eq!(attr(&field, "aria-readonly").as_deref(), Some("true"));
        assert_eq!(attr(&field, "contenteditable"), None);
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_multiline() {
        let (bridge, field, _) = published(
            "a11y-test-multiline",
            View::new()
                .role(Role::TextField)
                .label("Description")
                .a11y_multiline(true),
        );
        assert_eq!(attr(&field, "aria-multiline").as_deref(), Some("true"));
        finish(bridge);
    }

    #[wasm_bindgen_test]
    fn bridge_sets_text_field_placeholder() {
        let (bridge, field, _) = published(
            "a11y-test-placeholder",
            View::new()
                .role(Role::TextField)
                .label("Email")
                .a11y_placeholder("Enter your email address"),
        );
        assert_eq!(
            attr(&field, "aria-placeholder").as_deref(),
            Some("Enter your email address")
        );
        finish(bridge);
    }

    /// A text field's text is its content, where a browser reads a text
    /// box's value from; a password's content is its bullets.
    #[wasm_bindgen_test]
    fn a_text_fields_text_is_its_content() {
        let (bridge, field, _) = published(
            "a11y-test-complete",
            View::new()
                .role(Role::TextField)
                .label("Bio")
                .a11y_multiline(true)
                .a11y_placeholder("Tell us about yourself")
                .a11y_value("Hello, I'm a developer.")
                .on_ime(|_| EventResult::Consume),
        );
        assert_eq!(attr(&field, "aria-label").as_deref(), Some("Bio"));
        assert_eq!(attr(&field, "contenteditable").as_deref(), Some("true"));
        assert_eq!(attr(&field, "aria-multiline").as_deref(), Some("true"));
        assert_eq!(
            field.text_content().as_deref(),
            Some("Hello, I'm a developer.")
        );
        assert_eq!(attr(&field, "aria-valuenow"), None, "not a range");
        finish(bridge);

        let (bridge, password, _) = published(
            "a11y-test-password",
            View::new()
                .role(Role::TextField)
                .label("Password")
                .a11y_value("hunter2")
                .ime_content(ImeContentType::new(ImeContentKind::Password))
                .on_ime(|_| EventResult::Consume),
        );
        assert_eq!(
            password.text_content(),
            Some("\u{2022}".repeat(7)),
            "one bullet per character, never the text"
        );
        finish(bridge);
    }

    /// A canvas in the body with a bridge over it, and a button published
    /// over the canvas. The listener on the canvas records what winit would
    /// hear: one line per pointer or wheel event with the fields it reads.
    struct CanvasHarness {
        canvas: HtmlCanvasElement,
        bridge: WebAccessibilityBridge,
        tree: ViewTree,
        heard: Rc<RefCell<Vec<String>>>,
        listener: Closure<dyn FnMut(web_sys::Event)>,
    }

    impl CanvasHarness {
        fn new() -> Self {
            let canvas: HtmlCanvasElement = document()
                .create_element("canvas")
                .unwrap()
                .dyn_into()
                .unwrap();
            // Off the viewport's origin, so an offset that merely copies the
            // client position is caught.
            canvas
                .set_attribute(
                    "style",
                    "position:fixed;left:30px;top:20px;width:400px;height:300px;",
                )
                .unwrap();
            document().body().unwrap().append_child(&canvas).unwrap();
            let mut bridge = WebAccessibilityBridge::for_canvas(&canvas).unwrap();
            let tree = make_view_tree(
                View::new().key("app").child(
                    View::new()
                        .key("save")
                        .role(Role::Button)
                        .focusable(true)
                        .style(Style::new().width(100.0).height(40.0))
                        .on_click(|| {}),
                ),
                400.0,
                300.0,
            );
            bridge.update(&tree, None, DomFocusOwner::Bridge).unwrap();

            let heard = Rc::new(RefCell::new(Vec::new()));
            let record = Rc::clone(&heard);
            let listener = Closure::wrap(Box::new(move |event: web_sys::Event| {
                record.borrow_mut().push(describe(&event));
            }) as Box<dyn FnMut(web_sys::Event)>);
            for event_type in FORWARDED_POINTER_EVENTS.iter().chain(&["wheel"]) {
                canvas
                    .add_event_listener_with_callback(event_type, listener.as_ref().unchecked_ref())
                    .unwrap();
            }
            Self {
                canvas,
                bridge,
                tree,
                heard,
                listener,
            }
        }

        fn save(&self) -> Element {
            self.bridge.element_for_key(None, "save").unwrap().clone()
        }

        fn heard(&self) -> Vec<String> {
            self.heard.borrow_mut().drain(..).collect()
        }

        fn finish(self) {
            let Self {
                canvas,
                bridge,
                listener,
                ..
            } = self;
            for event_type in FORWARDED_POINTER_EVENTS.iter().chain(&["wheel"]) {
                canvas
                    .remove_event_listener_with_callback(
                        event_type,
                        listener.as_ref().unchecked_ref(),
                    )
                    .unwrap();
            }
            drop(bridge);
            canvas.remove();
        }
    }

    /// The fields winit reads from a pointer or wheel event on the canvas.
    fn describe(event: &web_sys::Event) -> String {
        if let Some(wheel) = event.dyn_ref::<web_sys::WheelEvent>() {
            return format!(
                "{} delta=({},{},{}) mode={} bubbles={}",
                event.type_(),
                wheel.delta_x(),
                wheel.delta_y(),
                wheel.delta_z(),
                wheel.delta_mode(),
                event.bubbles()
            );
        }
        let pointer = event.dyn_ref::<web_sys::PointerEvent>().unwrap();
        let client_x = js_sys::Reflect::get(pointer, &"clientX".into()).unwrap();
        let client_y = js_sys::Reflect::get(pointer, &"clientY".into()).unwrap();
        // Winit reads a move's positions from its coalesced events.
        let samples = pointer
            .get_coalesced_events()
            .iter()
            .map(|sample| {
                let (x, y) = offset_of(&web_sys::PointerEvent::from(sample));
                format!("({x},{y})")
            })
            .collect::<Vec<_>>()
            .join(" ");
        let (offset_x, offset_y) = offset_of(pointer);
        format!(
            "{} id={} type={} primary={} button={} buttons={} client=({},{}) offset=({},{}) \
             pressure={} bubbles={} samples=[{samples}]",
            event.type_(),
            pointer.pointer_id(),
            pointer.pointer_type(),
            pointer.is_primary(),
            pointer.button(),
            pointer.buttons(),
            client_x.as_f64().unwrap(),
            client_y.as_f64().unwrap(),
            offset_x,
            offset_y,
            pointer.pressure(),
            event.bubbles()
        )
    }

    /// `offsetX/Y` as winit reads them, at the precision the clone carries.
    fn offset_of(pointer: &web_sys::PointerEvent) -> (f64, f64) {
        let read = |name: &str| {
            js_sys::Reflect::get(pointer, &name.into())
                .ok()
                .and_then(|value| value.as_f64())
                .unwrap()
        };
        (read("offsetX"), read("offsetY"))
    }

    /// A browser's pointer event: bubbling and cancelable, at a fractional
    /// viewport position, from a touch pointer with id 7.
    fn touch_event(
        event_type: &str,
        button: i16,
        buttons: u16,
        x: f64,
        y: f64,
    ) -> web_sys::PointerEvent {
        let init = web_sys::PointerEventInit::new();
        init.set_bubbles(true);
        init.set_cancelable(true);
        init.set_pointer_id(7);
        init.set_pointer_type("touch");
        init.set_is_primary(true);
        init.set_pressure(0.5);
        init.set_button(button);
        init.set_buttons(buttons);
        js_sys::Reflect::set(&init, &"clientX".into(), &x.into()).unwrap();
        js_sys::Reflect::set(&init, &"clientY".into(), &y.into()).unwrap();
        web_sys::PointerEvent::new_with_event_init_dict(event_type, &init).unwrap()
    }

    /// A press on an element reaches the canvas as the clones winit accepts:
    /// the same pointer, button and viewport position, and the offset into
    /// the canvas that position means, at full precision — non-bubbling, with the original
    /// default-prevented so the element takes no focus and the browser
    /// starts no gesture. A move carries `button == -1`, as the browser's
    /// does, or winit would read a chorded press from it, and one coalesced
    /// sample, which is where winit reads a move's position.
    #[wasm_bindgen_test]
    fn a_press_on_an_element_reaches_the_canvas() {
        let harness = CanvasHarness::new();
        let save = harness.save();
        let down = touch_event("pointerdown", 0, 1, 42.5, 40.25);
        let moved = touch_event("pointermove", -1, 1, 44.5, 42.25);
        let up = touch_event("pointerup", 0, 0, 44.5, 42.25);
        for event in [&down, &moved, &up] {
            save.dispatch_event(event).unwrap();
            assert!(
                event.default_prevented(),
                "{} default-prevented",
                event.type_()
            );
        }
        assert_eq!(
            harness.heard(),
            [
                "pointerdown id=7 type=touch primary=true button=0 buttons=1 \
                 client=(42.5,40.25) offset=(12.5,20.25) pressure=0.5 bubbles=false samples=[]",
                "pointermove id=7 type=touch primary=true button=-1 buttons=1 \
                 client=(44.5,42.25) offset=(14.5,22.25) pressure=0.5 bubbles=false \
                 samples=[(14.5,22.25)]",
                "pointerup id=7 type=touch primary=true button=0 buttons=0 \
                 client=(44.5,42.25) offset=(14.5,22.25) pressure=0.5 bubbles=false samples=[]",
            ]
        );
        harness.finish();
    }

    /// A wheel on an element reaches the canvas with its deltas and mode,
    /// and the original is default-prevented so the page does not scroll.
    #[wasm_bindgen_test]
    fn a_wheel_on_an_element_reaches_the_canvas() {
        let harness = CanvasHarness::new();
        let init = web_sys::WheelEventInit::new();
        init.set_bubbles(true);
        init.set_cancelable(true);
        init.set_delta_x(3.0);
        init.set_delta_y(-120.0);
        init.set_delta_mode(web_sys::WheelEvent::DOM_DELTA_LINE);
        let wheel = web_sys::WheelEvent::new_with_event_init_dict("wheel", &init).unwrap();
        harness.save().dispatch_event(&wheel).unwrap();
        assert!(wheel.default_prevented());
        assert_eq!(
            harness.heard(),
            ["wheel delta=(3,-120,0) mode=1 bubbles=false"]
        );
        harness.finish();
    }

    /// A tap clicks its view through the forwarded press, so the click the
    /// browser synthesizes from it is not a request too; a screen reader's
    /// activation, which has no press behind it, is exactly one.
    #[wasm_bindgen_test]
    fn a_tap_is_one_click_and_so_is_an_activation() {
        let mut harness = CanvasHarness::new();
        let save = harness.save();
        save.dispatch_event(&touch_event("pointerdown", 0, 1, 10.0, 10.0))
            .unwrap();
        save.dispatch_event(&touch_event("pointerup", 0, 0, 10.0, 10.0))
            .unwrap();
        // What the browser synthesizes after the press: a bubbling click
        // whose `detail` counts the tap.
        let init = web_sys::PointerEventInit::new();
        init.set_bubbles(true);
        init.set_detail(1);
        let tap_click = web_sys::PointerEvent::new_with_event_init_dict("click", &init).unwrap();
        save.dispatch_event(&tap_click).unwrap();
        assert_eq!(harness.heard().len(), 2, "the press was forwarded");
        assert!(
            harness.bridge.drain_actions(&harness.tree).is_empty(),
            "the click behind a forwarded press is not a request"
        );

        save.dyn_ref::<HtmlElement>().unwrap().click();
        assert_eq!(
            harness.bridge.drain_actions(&harness.tree),
            [AccessibilityAction::Click(
                harness.tree.find_view_by_key("save").unwrap()
            )]
        );
        assert!(
            harness.heard().is_empty(),
            "an activation forwards no pointer"
        );
        harness.finish();
    }

    /// After winit has focused the canvas for a press, the bridge gives DOM
    /// focus back to the focused view's element; without a canvas, or with
    /// the canvas not focused, it does nothing.
    #[wasm_bindgen_test]
    fn focus_taken_by_the_canvas_goes_back_to_the_element() {
        let mut harness = CanvasHarness::new();
        let mut state = InteractionContext::new();
        state.set_focused(Some("save"));
        let focused = harness.tree.accessibility_focus(&state);
        // As input does before a publish: the harness has published once.
        harness.bridge.mark_dirty();
        harness
            .bridge
            .update(&harness.tree, focused, DomFocusOwner::Bridge)
            .unwrap();
        let save = harness.save();
        assert_eq!(document().active_element().as_ref(), Some(&save));

        harness.canvas.focus().unwrap();
        assert_eq!(
            document().active_element().unwrap(),
            *harness.canvas.as_ref()
        );
        harness.bridge.keep_dom_focus();
        assert_eq!(document().active_element().as_ref(), Some(&save));
        assert!(
            harness.bridge.drain_actions(&harness.tree).is_empty(),
            "not a request"
        );

        // Focus the text-input driver holds is not the bridge's to move.
        harness.bridge.mark_dirty();
        harness
            .bridge
            .update(&harness.tree, focused, DomFocusOwner::TextInput)
            .unwrap();
        harness.canvas.focus().unwrap();
        harness.bridge.keep_dom_focus();
        assert_eq!(
            document().active_element().unwrap(),
            *harness.canvas.as_ref()
        );
        harness.finish();
    }

    /// Touch gestures are refused on the container, so a drag over the
    /// elements is the app's and the browser neither scrolls nor cancels
    /// the pointer.
    #[wasm_bindgen_test]
    fn the_container_refuses_browser_touch_gestures() {
        let harness = CanvasHarness::new();
        let style = web_sys::window()
            .unwrap()
            .get_computed_style(harness.bridge.container())
            .unwrap()
            .unwrap();
        assert_eq!(style.get_property_value("touch-action").unwrap(), "none");
        harness.finish();
    }

    /// Child elements inside the overlay inherit the app's cursor from the
    /// container instead of falling back to `cursor:auto` (which renders an
    /// I-beam over button labels), and repositioning the container keeps it.
    #[wasm_bindgen_test]
    fn the_container_mirrors_cursor_to_published_elements() {
        let mut harness = CanvasHarness::new();
        let win = web_sys::window().unwrap();
        let button = harness
            .bridge
            .element_for_key(None, "save")
            .unwrap()
            .clone();

        let button_cursor = || {
            win.get_computed_style(&button)
                .unwrap()
                .unwrap()
                .get_property_value("cursor")
                .unwrap()
        };
        assert_eq!(button_cursor(), "default");

        harness.bridge.set_cursor(CursorStyle::Pointer);
        assert_eq!(button_cursor(), "pointer");

        // Resizing the canvas rewrites the container's style attribute and
        // must preserve the active cursor.
        harness
            .canvas
            .set_attribute(
                "style",
                "position:fixed;left:40px;top:30px;width:240px;height:140px;",
            )
            .unwrap();
        harness.bridge.mark_dirty();
        harness
            .bridge
            .update(&harness.tree, None, DomFocusOwner::Bridge)
            .unwrap();
        assert_eq!(button_cursor(), "pointer");

        harness.bridge.set_cursor(CursorStyle::Text);
        assert_eq!(button_cursor(), "text");
        harness.finish();
    }
}
