//! What a [`ViewTree`] publishes to assistive technology, before any platform
//! hears it.
//!
//! The desktop bridge (AccessKit) and the web bridge (ARIA) publish the same
//! thing: every tree assistive technology can reach, its views nested as they
//! are laid out, each with the attributes, bounds, live scroll position and
//! answerable actions a screen reader needs. Only the sink differs, so the
//! walk lives here once and each bridge converts [`PublishedNode`]s into its
//! own vocabulary.

use std::borrow::Cow;
use std::hash::{Hash, Hasher};

use crate::a11y::node::{AccessibilityAttrs, Role};
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
use crate::a11y::node::{Live, ScrollAxis};
use crate::api::View;
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
use crate::hash::{FastHashMap, FastHashSet};
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
use crate::layout::Rect;
use crate::layout::ViewTree;

/// Marks an id derived from a view's key, keeping it apart from the
/// `ViewId`-derived ids of unkeyed views (`ViewId`s count up from zero).
const KEYED_NODE_BIT: u64 = 1 << 63;

/// Domain-separation tags for hashed [`PublishedNodeId`] families so keys,
/// overlay layers, text runs, live announcements, and disambiguated duplicates
/// never cross-collide.
const DOMAIN_MAIN_KEY: u8 = 0;
const DOMAIN_LAYER_KEY: u8 = 1;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
const DOMAIN_TEXT_RUN: u8 = 2;
#[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
const DOMAIN_LIVE_ANNOUNCEMENT: u8 = 3;
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
const DOMAIN_DISAMBIGUATED: u8 = 4;

/// SplitMix64 bijective finalizer: gives full 64-bit avalanche before
/// [`KEYED_NODE_BIT`] is masked in, so keys that differ only in trailing bytes
/// (e.g. sequential suffixes at 8-byte boundaries) cannot collapse onto the
/// same 63-bit published id.
#[inline]
fn finalize_keyed_id(hash: u64) -> PublishedNodeId {
    let mut z = hash;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^= z >> 31;
    PublishedNodeId(z | KEYED_NODE_BIT)
}

/// The identity of a published node, the same on every platform.
///
/// A keyed view's id comes from its key, so it is the same across rebuilds:
/// a rebuild replaces every `ViewId`, and ids derived from those would
/// renumber the whole tree each time — the screen reader would lose its
/// place, and an action it sent for the old id would find nothing. The layer
/// is part of the id because each tree scopes its own keys, and two nodes
/// sharing an id make an update AccessKit rejects. Every view in a laid-out
/// tree carries a key (explicit or positional), so the `ViewId` fallback only
/// covers a view that was never added to a tree.
///
/// Hashed ids are domain-separated by family and passed through a full-avalanche
/// 64-bit finalizer before setting `KEYED_NODE_BIT`, and `PublishedTrees::of`
/// additionally disambiguates any duplicate id within a walk (such as two views
/// declaring the same explicit key) so a tree update can never emit duplicate
/// child or node ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PublishedNodeId(pub u64);

impl PublishedNodeId {
    /// The node every published tree hangs from, where the platform has one
    /// (the desktop window node). Clear of both id families: keyed ids carry
    /// `KEYED_NODE_BIT`, and `ViewId`s count up from zero and never reach it.
    pub const WINDOW: Self = Self(!KEYED_NODE_BIT);

    /// The id of the view keyed `key` in the main tree (`layer: None`) or in
    /// that overlay layer, derived from the key alone.
    ///
    /// This is how a relation between views is published: it names its target
    /// by key, and the key is enough to say which node that would be. Whether
    /// such a node is in the tree is a separate question, and the caller's to
    /// answer.
    pub fn for_key(layer: Option<&str>, key: &str) -> Self {
        let mut hasher = crate::hash::FastHasher::default();
        match layer {
            Some(layer) => {
                DOMAIN_LAYER_KEY.hash(&mut hasher);
                layer.hash(&mut hasher);
            }
            None => {
                DOMAIN_MAIN_KEY.hash(&mut hasher);
            }
        }
        key.hash(&mut hasher);
        finalize_keyed_id(hasher.finish())
    }

    /// The id of a view of the main tree (`layer: None`) or of the overlay
    /// layer with that key.
    pub fn for_view(layer: Option<&str>, view: &View) -> Self {
        match view.get_key() {
            Some(key) => Self::for_key(layer, key),
            None => Self(view.id().0 & !KEYED_NODE_BIT),
        }
    }

    /// The id of the `index`th text run, in reading order, of the field
    /// published as `field`. A run is no view, so it has no key; derived from
    /// the field's id and its place, it keeps its id while the text under it
    /// changes, and AccessKit updates the run rather than replacing it.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub(crate) fn for_text_run(field: Self, index: usize) -> Self {
        let mut hasher = crate::hash::FastHasher::default();
        DOMAIN_TEXT_RUN.hash(&mut hasher);
        field.0.hash(&mut hasher);
        index.hash(&mut hasher);
        finalize_keyed_id(hasher.finish())
    }

    /// The id of a synthesized desktop live-region announcement node.
    ///
    /// Hashed into the keyed family with a monotonic sequence number so even
    /// repeated identical text (e.g. a validation error cleared and
    /// re-triggered) arrives as a fresh node on every desktop AccessKit
    /// adapter.
    #[cfg(all(feature = "a11y", not(target_arch = "wasm32")))]
    pub(crate) fn for_live_announcement(seq: u64) -> Self {
        let mut hasher = crate::hash::FastHasher::default();
        DOMAIN_LIVE_ANNOUNCEMENT.hash(&mut hasher);
        seq.hash(&mut hasher);
        finalize_keyed_id(hasher.finish())
    }

    /// Derives a deterministic fallback id when a second node in the same walk
    /// tries to claim `base` (for example, duplicate explicit keys in user code).
    #[cfg(any(feature = "a11y", target_arch = "wasm32"))]
    pub(crate) fn disambiguate(base: Self, occurrence: u64) -> Self {
        let mut hasher = crate::hash::FastHasher::default();
        DOMAIN_DISAMBIGUATED.hash(&mut hasher);
        base.0.hash(&mut hasher);
        occurrence.hash(&mut hasher);
        finalize_keyed_id(hasher.finish())
    }
}

/// The actions a view answers, which its attributes alone do not show.
///
/// Screen readers offer only what a node advertises, and each of these is
/// advertised from the evidence that it can be answered: a click handler for
/// activation, being focusable for focus, a numeric value and a key handler
/// for stepping (which rides the arrow keys), and a scroll container above for
/// revealing. Replacing a value is advertised from the attributes themselves
/// (`editable`), so it is not repeated here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Advertised {
    /// The view has a click handler, so it can be activated.
    pub click: bool,
    /// Focus can land on the view.
    pub focus: bool,
    /// The view publishes a number and answers keys, so it can be stepped.
    pub step: bool,
    /// Something scrolls around the view, so it can be brought into view.
    pub reveal: bool,
    /// The view handles scroll events, so assistive technology can page-scroll it
    /// (for example, iOS VoiceOver three-finger swipe via `accessibilityScroll:`).
    pub scroll: bool,
}

impl Advertised {
    /// What `view`, in the reachable `tree` that holds it, answers.
    pub fn of(view: &View, tree: &ViewTree) -> Self {
        Self {
            click: view.handlers().is_some_and(|h| h.on_click.is_some()),
            focus: tree.is_view_focusable(view),
            step: view.a11y().numeric_value.is_some()
                && view.handlers().is_some_and(|h| h.on_key_down.is_some()),
            reveal: view
                .get_key()
                .is_some_and(|key| !tree.scroll_ancestors_of_key(key).is_empty()),
            scroll: view.handlers().is_some_and(|h| h.on_scroll.is_some()),
        }
    }
}

/// One view as assistive technology should hear it.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
pub(crate) struct PublishedNode<'a> {
    /// The node's identity, from its layer and key.
    pub id: PublishedNodeId,
    /// The overlay layer the view belongs to; `None` for the main tree.
    pub layer: Option<&'a str>,
    /// The view itself.
    pub view: &'a View,
    /// What the view says of itself, with static text derived for a view that
    /// only shows text ([`published_attrs`]), and the label dropped where a
    /// caption names it instead (see [`Sink::into_nodes`]).
    pub attrs: Cow<'a, AccessibilityAttrs>,
    /// The caption that names this node, present only when the caption is
    /// itself published.
    pub labelled_by: Option<PublishedNodeId>,
    /// Where the view is, in window space and logical pixels.
    pub bounds: Option<Rect>,
    /// Where the view this one reports on has scrolled to, read from the live
    /// offsets ([`scroll_position`]).
    pub scroll_position: Option<f64>,
    /// The actions the view answers.
    pub actions: Advertised,
    /// Resolved inline direction of this node (explicit `attrs.direction`, or
    /// inherited from [`ViewTree::resolved_direction`]).
    pub direction: crate::api::ResolvedDirection,
    /// Resolved inline direction of the enclosing published parent node, or
    /// `None` for the root of a reachable tree.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub parent_direction: Option<crate::api::ResolvedDirection>,
    /// The node's children, in paint order, hidden subtrees omitted.
    pub children: Vec<PublishedNodeId>,
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl PublishedNode<'_> {
    /// HTML `dir` attribute value to emit in the web ARIA bridge for this node.
    ///
    /// Emits `Some("rtl")` on an RTL root or an RTL override inside an LTR
    /// parent, `Some("ltr")` on an LTR override inside an RTL parent, and
    /// `None` when inheriting the parent's direction (or on an LTR root).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn web_dir_attribute(&self) -> Option<&'static str> {
        use crate::api::ResolvedDirection;
        match (self.parent_direction, self.direction) {
            (None, ResolvedDirection::Ltr) => None,
            (None, ResolvedDirection::Rtl) => Some("rtl"),
            (Some(parent), dir) if parent == dir => None,
            (Some(_), ResolvedDirection::Rtl) => Some("rtl"),
            (Some(_), ResolvedDirection::Ltr) => Some("ltr"),
        }
    }
}

/// Every tree assistive technology can reach, walked.
///
/// The trees are [`ViewTree::accessible_trees`] in paint order: the main
/// tree, then its overlay layers from back to front, with the focus-trap rule
/// already applied. A layer is not a child of the view that opened it — like a
/// document's popups, it is laid out and painted above the whole window — so
/// each tree's root is a sibling at the top, and its bounds are mapped to
/// where the tree is placed in the window.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
pub(crate) struct PublishedTrees<'a> {
    /// The root of each reachable tree, in paint order.
    pub roots: Vec<PublishedNodeId>,
    /// Every published node, each tree in pre-order, trees in paint order.
    pub nodes: Vec<PublishedNode<'a>>,
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl<'a> PublishedTrees<'a> {
    /// Walks `tree` and every overlay layer within reach.
    pub fn of(tree: &'a ViewTree) -> Self {
        let mut sink = Sink::default();
        let mut roots = Vec::new();
        for reachable in tree.accessible_trees() {
            let root = reachable.tree.root();
            let root_id = walk(
                reachable.layer,
                reachable.tree,
                root,
                (0.0, 0.0),
                None,
                &mut sink,
            );
            roots.push(root_id);
        }
        Self {
            roots,
            nodes: sink.into_nodes(),
        }
    }
}

/// Recursively publishes one tree — the main tree, or the overlay layer keyed
/// `layer` — computing bounds from the layout as it traverses.
///
/// `parent_origin` accumulates ancestor positions in the tree's own layout
/// space; each node's bounds are then mapped to where the tree is placed in
/// the window (an overlay layer's transform), matching the coordinate space of
/// hit testing and rendering.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn walk<'a>(
    layer: Option<&'a str>,
    tree: &'a ViewTree,
    view: &'a View,
    parent_origin: (f32, f32),
    parent_direction: Option<crate::api::ResolvedDirection>,
    sink: &mut Sink<'a>,
) -> PublishedNodeId {
    let (parent_x, parent_y) = parent_origin;
    let id = sink.claim_id(PublishedNodeId::for_view(layer, view));

    // The position accumulates parent offsets so the bounds come out in
    // tree-local coordinates in a single pass.
    let layout_info = tree
        .get_node_for_view(view.id())
        .and_then(|taffy_node| tree.get_layout(taffy_node).ok())
        .map(|layout| {
            let x = parent_x + layout.location.x;
            let y = parent_y + layout.location.y;
            (x, y, layout.size.width, layout.size.height)
        });
    let bounds = layout_info.map(|(x, y, w, h)| {
        let (x0, y0) = tree.tree_to_window(x, y);
        let (x1, y1) = tree.tree_to_window(x + w, y + h);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    });

    let attrs = published_attrs(view);
    let caption = attrs
        .labelled_by
        .as_deref()
        .map(|key| PublishedNodeId::for_key(layer, key));
    let scroll_position = scroll_position(tree, &attrs);
    let direction = attrs
        .direction
        .unwrap_or_else(|| tree.resolved_direction(view.id()));
    let slot = sink.push(
        PublishedNode {
            id,
            layer,
            view,
            attrs,
            labelled_by: None,
            bounds,
            scroll_position,
            actions: Advertised::of(view, tree),
            direction,
            parent_direction,
            children: Vec::new(),
        },
        caption,
    );

    // Children are laid out from the view's origin, translated by however far
    // it has scrolled.
    let child_origin = match layout_info {
        Some((x, y, _, _)) => match tree.get_scroll_offset_current(view.id()) {
            Some((scroll_x, scroll_y)) => (x + scroll_x, y + scroll_y),
            None => (x, y),
        },
        None => (parent_x, parent_y),
    };
    let mut children = Vec::new();
    for child in view.child_views() {
        if !child.a11y().hidden {
            children.push(walk(
                layer,
                tree,
                child,
                child_origin,
                Some(direction),
                sink,
            ));
        }
    }
    if let Some(node) = sink.nodes.get_mut(slot) {
        node.children = children;
    }
    id
}

/// The attributes a view publishes: its own, and for a view that only shows
/// text, the role and name that text implies.
///
/// Text on screen is text a reader can hear, and a view built from
/// [`text`](View::text) alone says nothing about itself — no role, no name —
/// so it would reach a screen reader as an empty container. Every caption,
/// heading and line of copy in a lumina-ui tree is such a view.
///
/// Derived rather than declared, as `editable` and `multiline` are: a second
/// way to say a thing is a second way to get it wrong. A view that gives
/// itself a role or a name has said what it is, and keeps it.
///
/// Text that carries edit state is a field's own text, which the field
/// publishes as its value — or, for a password, withholds. Publishing it
/// again as a caption would announce it twice, and would hand a password to
/// every reader of the tree.
pub fn published_attrs(view: &View) -> Cow<'_, AccessibilityAttrs> {
    let attrs = view.a11y();
    if attrs.role != Role::GenericContainer || attrs.label.is_some() {
        return Cow::Borrowed(attrs);
    }
    let text = view
        .text_content()
        .filter(|content| content.edit_info.is_none())
        .map(|content| content.text.as_str())
        .filter(|text| !text.is_empty());
    match text {
        Some(text) => {
            let mut derived = attrs.clone();
            derived.role = Role::StaticText;
            derived.label = Some(text.to_owned());
            Cow::Owned(derived)
        }
        None => Cow::Borrowed(attrs),
    }
}

/// Where the view a control reports on currently stands, read from the tree's
/// live scroll offsets rather than from the build.
///
/// The offsets translate a node's children, so scrolling a page down the
/// content is a negative translation; a position is its negation. A key that
/// names nothing scrolling yields nothing, and the node keeps whatever number
/// its attributes gave it.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn scroll_position(tree: &ViewTree, attrs: &AccessibilityAttrs) -> Option<f64> {
    let source = attrs.scroll_position.as_ref()?;
    let id = tree.id_for_key(&source.key)?;
    let (x, y) = tree.get_scroll_offset_current(id)?;
    Some(match source.axis {
        ScrollAxis::Horizontal => {
            if tree.resolved_direction(id).is_rtl() {
                x as f64
            } else {
                -x as f64
            }
        }
        ScrollAxis::Vertical => -y as f64,
    })
}

/// The nodes of a walk as it is built, with the `labelled_by` relations
/// waiting on them.
///
/// A relation can only be published once the whole walk is known: AccessKit's
/// consumer resolves every id a node is labelled by and panics on one that is
/// not in the tree, and ARIA silently names the element nothing, so a caption
/// that is not published has to be dropped rather than pointed at.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
struct Sink<'a> {
    nodes: Vec<PublishedNode<'a>>,
    /// Where the named node sits in `nodes`, and the caption's id.
    labelled_by: Vec<(usize, PublishedNodeId)>,
    /// Ids already claimed in this walk (including [`PublishedNodeId::WINDOW`]),
    /// guaranteeing every published node and child carries a unique id even when
    /// a tree contains duplicate explicit keys.
    claimed: FastHashSet<PublishedNodeId>,
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl Default for Sink<'_> {
    fn default() -> Self {
        let mut claimed = FastHashSet::default();
        claimed.insert(PublishedNodeId::WINDOW);
        Self {
            nodes: Vec::new(),
            labelled_by: Vec::new(),
            claimed,
        }
    }
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl<'a> Sink<'a> {
    fn claim_id(&mut self, base: PublishedNodeId) -> PublishedNodeId {
        if self.claimed.insert(base) {
            return base;
        }
        let mut occurrence = 1u64;
        loop {
            let candidate = PublishedNodeId::disambiguate(base, occurrence);
            if self.claimed.insert(candidate) {
                return candidate;
            }
            occurrence = occurrence.wrapping_add(1);
        }
    }

    fn push(&mut self, node: PublishedNode<'a>, labelled_by: Option<PublishedNodeId>) -> usize {
        let slot = self.nodes.len();
        if let Some(caption) = labelled_by {
            self.labelled_by.push((slot, caption));
        }
        self.nodes.push(node);
        slot
    }

    /// The nodes, with every relation whose caption is in the walk applied
    /// and the rest dropped.
    ///
    /// Applying a relation also drops the node's own label: assistive
    /// technology takes a node's label first and never follows the relation
    /// (AccessKit's `write_label_direct`; ARIA's `aria-label` outranks
    /// `aria-labelledby` in no browser, but the fallback below is the same),
    /// so a widget's fallback name would shadow the caption. A relation that
    /// is dropped leaves the label, which is then the only name the control
    /// has.
    fn into_nodes(mut self) -> Vec<PublishedNode<'a>> {
        for (index, caption) in self.labelled_by {
            if caption == PublishedNodeId::WINDOW || !self.claimed.contains(&caption) {
                continue;
            }
            if let Some(node) = self.nodes.get_mut(index) {
                node.labelled_by = Some(caption);
                node.attrs.to_mut().label = None;
            }
        }
        self.nodes
    }
}

/// Whether the trees have to be published again.
///
/// A tree is re-sent after input (`dirty`), after any rebuild, on every frame
/// a layer is open, and on a frame that moved scroll offsets. A rebuild the
/// app makes on its own — a timer, data arriving — changes what the screen
/// reader should see without any input event to mark it dirty, so the main
/// tree's rebuild counter is compared. A resolver builds its layers' trees
/// afresh every frame, so no counter tells whether their content changed;
/// while any are published, every frame re-sends. And a scroll position is
/// read from the live offsets when published, which move without an input
/// event — a fling, a spring, a reveal — so [`ViewTree::scroll_offsets_changed`]
/// re-sends too; that flag is set by whoever writes the offsets and cleared by
/// scene generation, which runs after the update.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
#[derive(Debug)]
pub(crate) struct ResendGate {
    dirty: bool,
    sent: Option<SentTrees>,
}

/// What the last update was built from.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SentTrees {
    rebuild: u64,
    layers: usize,
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl ResendGate {
    /// A gate that sends the first update it is asked about.
    pub fn new() -> Self {
        Self {
            dirty: true,
            sent: None,
        }
    }

    /// Marks the trees as needing to be sent again.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Whether `tree` has to be sent now, recording that it was.
    pub fn take(&mut self, tree: &ViewTree) -> bool {
        let now = SentTrees {
            rebuild: tree.rebuild_counter(),
            layers: tree
                .accessible_trees()
                .filter(|t| t.layer.is_some())
                .count(),
        };
        if !needs_resend(self.dirty, tree.scroll_offsets_changed(), self.sent, now) {
            return false;
        }
        self.dirty = false;
        self.sent = Some(now);
        true
    }
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn needs_resend(dirty: bool, scroll_moved: bool, sent: Option<SentTrees>, now: SentTrees) -> bool {
    dirty || scroll_moved || sent != Some(now) || now.layers > 0
}

/// One live-region announcement produced by diffing consecutive published trees.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveAnnouncement {
    pub(crate) live: Live,
    pub(crate) text: String,
}

/// Snapshot of live-region nodes computed during staging, committed only once
/// the platform bridge actually delivers the frame's update.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub(crate) struct LiveSnapshot {
    nodes: FastHashMap<PublishedNodeId, (Live, String)>,
}

/// Tracks published live-region views across frames so both desktop AccessKit
/// and web ARIA bridges emit announcements once per arrival or content change.
///
/// Desktop AccessKit adapters diverge on what triggers speech: macOS announces
/// only `node.value()` on live nodes, whereas setting `value` on `Role::Alert`
/// or `Role::Status` advertises `UIA_ValuePatternId` on Windows. On the web,
/// inserting a new DOM element that already carries `aria-live` and text in
/// the same mutation is routinely dropped by screen readers. Diffing live
/// nodes here lets both bridges route announcements through their platform's
/// canonical live-announcer primitive without duplicating widget logic.
#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub(crate) struct LiveAnnouncementTracker {
    /// Initial mount records baseline live nodes without speaking so attaching
    /// a screen reader to an open window does not read every static badge.
    initialized: bool,
    previous: FastHashMap<PublishedNodeId, (Live, String)>,
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
impl LiveAnnouncementTracker {
    /// Computes the announcements owed by `trees` and the snapshot to commit
    /// once the frame is delivered. Does not mutate `self`, so a discarded
    /// frame never drops an announcement.
    pub(crate) fn diff(&self, trees: &PublishedTrees<'_>) -> (Vec<LiveAnnouncement>, LiveSnapshot) {
        let mut by_id: Option<FastHashMap<PublishedNodeId, usize>> = None;
        let mut current: FastHashMap<PublishedNodeId, (Live, String)> = FastHashMap::default();
        let mut announcements = Vec::new();

        for (index, node) in trees.nodes.iter().enumerate() {
            if node.attrs.live == Live::Off {
                continue;
            }
            let Some(text) = announced_text(trees, index, &mut by_id) else {
                continue;
            };
            let live = node.attrs.live;
            if self.initialized {
                let changed = match self.previous.get(&node.id) {
                    Some((prev_live, prev_text)) => *prev_live != live || prev_text != &text,
                    None => true,
                };
                if changed {
                    announcements.push(LiveAnnouncement {
                        live,
                        text: text.clone(),
                    });
                }
            }
            current.insert(node.id, (live, text));
        }

        (announcements, LiveSnapshot { nodes: current })
    }

    /// Commits a snapshot produced by [`diff`](Self::diff) after the bridge
    /// successfully delivered the update.
    pub(crate) fn commit(&mut self, snapshot: LiveSnapshot) {
        self.initialized = true;
        self.previous = snapshot.nodes;
    }

    /// Resets tracking to uninitialized — used when a screen reader detaches
    /// and later reconnects with a fresh initial tree.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reset(&mut self) {
        self.initialized = false;
        self.previous.clear();
    }
}

/// Joins same-frame announcements into one readable utterance without doubling
/// terminal punctuation.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn join_announcements(messages: &[&str]) -> String {
    let mut out = String::new();
    for msg in messages {
        let trimmed = msg.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out.is_empty() {
            if out.ends_with(['.', '!', '?']) {
                out.push(' ');
            } else {
                out.push_str(". ");
            }
        }
        out.push_str(trimmed);
    }
    out
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn announced_text(
    trees: &PublishedTrees<'_>,
    node_index: usize,
    by_id: &mut Option<FastHashMap<PublishedNodeId, usize>>,
) -> Option<String> {
    let node = trees.nodes.get(node_index)?;
    if let Some(value) = node.attrs.published_value() {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    if let Some(label) = node.attrs.label.as_deref() {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_owned());
        }
    }
    let index_map = by_id.get_or_insert_with(|| {
        trees
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id, i))
            .collect()
    });
    if let Some(caption_id) = node.labelled_by
        && let Some(&caption_idx) = index_map.get(&caption_id)
        && let Some(caption) = trees.nodes.get(caption_idx)
    {
        let text = caption
            .attrs
            .published_value()
            .or_else(|| caption.attrs.label.as_deref().map(Cow::Borrowed));
        if let Some(text) = text {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    let mut parts = Vec::new();
    collect_descendant_text(trees, index_map, &node.children, &mut parts);
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn collect_descendant_text(
    trees: &PublishedTrees<'_>,
    by_id: &FastHashMap<PublishedNodeId, usize>,
    children: &[PublishedNodeId],
    out: &mut Vec<String>,
) {
    for child_id in children {
        let Some(&idx) = by_id.get(child_id) else {
            continue;
        };
        let Some(child) = trees.nodes.get(idx) else {
            continue;
        };
        // Stop at nested live regions (they announce themselves) and skip
        // interactive controls such as a toast's Undo / Dismiss buttons.
        if child.attrs.live != Live::Off || is_interactive_role(child.attrs.role) {
            continue;
        }
        if matches!(child.attrs.role, Role::StaticText | Role::Label) {
            if let Some(label) = child.attrs.label.as_deref() {
                let trimmed = label.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_owned());
                }
            }
        } else {
            collect_descendant_text(trees, by_id, &child.children, out);
        }
    }
}

#[cfg(any(feature = "a11y", target_arch = "wasm32"))]
fn is_interactive_role(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::Link
            | Role::Checkbox
            | Role::Switch
            | Role::RadioButton
            | Role::ComboBox
            | Role::Slider
            | Role::TextField
            | Role::Tab
            | Role::MenuItem
            | Role::DisclosureTriangle
            | Role::ScrollBar
            | Role::ColorWell
    )
}

#[cfg(all(test, any(feature = "a11y", target_arch = "wasm32")))]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use crate::api::Style;
    use crate::api::design::Space;
    use crate::layout::{OverlayLayer, RenderTransform};

    fn make_view_tree(root: View, width: f32, height: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("layout tree creation");
        tree.compute_layout(width, height)
            .expect("layout computation");
        tree
    }

    fn node<'a, 'b>(trees: &'a PublishedTrees<'b>, key: &str) -> &'a PublishedNode<'b> {
        trees
            .nodes
            .iter()
            .find(|node| node.id == PublishedNodeId::for_key(None, key))
            .expect("published node")
    }

    /// The offsets a scroll position is read from move without any input
    /// event — a fling, a spring, a reveal — so a frame that moved them
    /// re-sends what an unchanged tree would otherwise not.
    #[test]
    fn a_scroll_that_moved_without_input_is_re_sent() {
        let at_rest = SentTrees {
            rebuild: 3,
            layers: 0,
        };
        assert!(!needs_resend(false, false, Some(at_rest), at_rest));
        assert!(needs_resend(false, true, Some(at_rest), at_rest));
        assert!(needs_resend(true, false, Some(at_rest), at_rest));
        assert!(needs_resend(false, false, None, at_rest));
        assert!(needs_resend(
            false,
            false,
            Some(at_rest),
            SentTrees {
                rebuild: 4,
                layers: 0
            }
        ));
        let with_layer = SentTrees {
            rebuild: 3,
            layers: 1,
        };
        assert!(needs_resend(false, false, Some(with_layer), with_layer));
    }

    /// The gate sends once for a quiet tree, again after input, and again
    /// after a rebuild nothing marked dirty.
    #[test]
    fn keyed_and_unkeyed_node_ids_never_meet() {
        let unkeyed = View::new();
        assert_eq!(
            PublishedNodeId::for_view(None, &unkeyed).0 & KEYED_NODE_BIT,
            0
        );
        assert_ne!(
            PublishedNodeId::for_view(None, &View::new().key("a")).0 & KEYED_NODE_BIT,
            0
        );
        assert_ne!(
            PublishedNodeId::WINDOW,
            PublishedNodeId::for_view(None, &unkeyed)
        );
    }

    #[test]
    fn the_gate_sends_the_first_time_and_then_only_on_change() {
        let mut tree = make_view_tree(View::new().key("app"), 100.0, 100.0);
        let mut gate = ResendGate::new();
        assert!(gate.take(&tree));
        assert!(!gate.take(&tree));
        gate.mark_dirty();
        assert!(gate.take(&tree));
        assert!(!gate.take(&tree));
        tree.set_root(View::new().key("app").child(View::new().key("new")))
            .expect("rebuild");
        assert!(gate.take(&tree));
    }

    /// Text on screen is text a reader can hear: a view that shows text and
    /// claims no role of its own is published as static text carrying it.
    #[test]
    fn a_view_that_only_shows_text_publishes_it() {
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Temperature"))
            .child(View::new().key("named").label("Save").text("Save"));
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        let caption = node(&trees, "caption");
        assert_eq!(caption.attrs.role, Role::StaticText);
        assert_eq!(caption.attrs.label.as_deref(), Some("Temperature"));
        let named = node(&trees, "named");
        assert_eq!(named.attrs.role, Role::GenericContainer, "said what it is");
    }

    /// A field's own text is its value, not a caption: published again it
    /// would be announced twice, and a password's would reach every reader.
    #[test]
    fn a_fields_own_text_is_not_published_as_a_caption() {
        let edit = crate::api::text_content::TextEditInfo {
            caret: None,
            selection: None,
        };
        let root = View::new().key("app").child(
            View::new()
                .key("field")
                .role(Role::TextField)
                .a11y_value("hunter2")
                .child(
                    View::new()
                        .key("field-text")
                        .text("hunter2")
                        .text_edit_info(Some(edit)),
                ),
        );
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        let text = node(&trees, "field-text");
        assert_eq!(text.attrs.role, Role::GenericContainer);
        assert_eq!(text.attrs.label, None);
    }

    /// A control that names itself would shadow its caption, so the caption
    /// replaces the label when it is published; a caption that is not
    /// published cannot name anything, so the label stays.
    #[test]
    fn a_caption_replaces_the_label_only_when_it_is_published() {
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Model"))
            .child(
                View::new()
                    .key("choice")
                    .role(Role::ComboBox)
                    .label("Select")
                    .a11y_labelled_by("caption"),
            )
            .child(
                View::new()
                    .key("orphan")
                    .role(Role::ComboBox)
                    .label("Select")
                    .a11y_labelled_by("no-such-caption"),
            );
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        let choice = node(&trees, "choice");
        assert_eq!(
            choice.labelled_by,
            Some(PublishedNodeId::for_key(None, "caption"))
        );
        assert_eq!(choice.attrs.label, None, "the caption is the name now");
        let orphan = node(&trees, "orphan");
        assert_eq!(orphan.labelled_by, None);
        assert_eq!(orphan.attrs.label.as_deref(), Some("Select"));
    }

    /// A hidden subtree is neither a child nor a node.
    #[test]
    fn hidden_subtrees_are_left_out() {
        let root = View::new()
            .key("app")
            .child(View::new().key("shown").role(Role::Button))
            .child(
                View::new()
                    .key("hidden")
                    .role(Role::Button)
                    .a11y_hidden(true)
                    .child(View::new().key("inside")),
            );
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        let keys: Vec<PublishedNodeId> = trees.nodes.iter().map(|n| n.id).collect();
        assert_eq!(
            keys,
            [
                PublishedNodeId::for_key(None, "app"),
                PublishedNodeId::for_key(None, "shown")
            ]
        );
        assert_eq!(
            node(&trees, "app").children,
            [PublishedNodeId::for_key(None, "shown")]
        );
    }

    /// A layer is published beside the main tree, at its window position,
    /// and a key both trees hold gets a node in each.
    #[test]
    fn layers_are_published_beside_the_main_tree() {
        let save = || {
            View::new()
                .key("save")
                .role(Role::Button)
                .style(Style::new().width(80.0).height(30.0))
        };
        let mut layer_tree = ViewTree::new(
            View::new()
                .key("sheet")
                .style(
                    Style::new()
                        .padding_left(Space::Px(10.0))
                        .padding_top(Space::Px(5.0)),
                )
                .child(save()),
        )
        .expect("layer tree");
        layer_tree
            .compute_layout(200.0, 100.0)
            .expect("layer layout");
        layer_tree.set_transform(RenderTransform::with_offset(100.0, 50.0));
        let mut tree = make_view_tree(View::new().key("app").child(save()), 400.0, 300.0);
        tree.set_overlay(OverlayLayer::new("dialog", layer_tree));
        tree.compute_layout(400.0, 300.0).expect("layout");

        let trees = PublishedTrees::of(&tree);
        assert_eq!(
            trees.roots,
            [
                PublishedNodeId::for_key(None, "app"),
                PublishedNodeId::for_key(Some("dialog"), "sheet")
            ]
        );
        let layer_save = trees
            .nodes
            .iter()
            .find(|n| n.id == PublishedNodeId::for_key(Some("dialog"), "save"))
            .expect("layer button");
        let bounds = layer_save.bounds.expect("bounds");
        assert_eq!(
            (bounds.x, bounds.y),
            (110.0, 55.0),
            "layer offset + padding"
        );
        assert_eq!((bounds.width, bounds.height), (80.0, 30.0));
        assert_eq!(layer_save.layer, Some("dialog"));
        assert!(node(&trees, "save").bounds.is_some(), "main tree's too");
    }

    /// Each action is advertised from the evidence it can be answered.
    #[test]
    fn actions_are_advertised_from_what_a_view_answers() {
        use crate::api::EventResult;

        let root = View::new()
            .key("app")
            .child(View::new().key("save").on_click(|| {}))
            .child(View::new().key("pane").focusable(true))
            .child(
                View::new()
                    .key("volume")
                    .role(Role::Slider)
                    .a11y_number(0.5, 0.0..=1.0)
                    .on_key_down(|_| EventResult::Consume),
            )
            .child(
                View::new()
                    .key("list")
                    .style(Style::new().overflow(crate::api::Overflow::Scroll))
                    .child(View::new().key("row")),
            );
        let tree = make_view_tree(root, 400.0, 300.0);
        let trees = PublishedTrees::of(&tree);

        let save = node(&trees, "save").actions;
        assert!(save.click && save.focus);
        assert!(!save.step && !save.reveal);
        let pane = node(&trees, "pane").actions;
        assert!(pane.focus && !pane.click);
        assert!(node(&trees, "volume").actions.step);
        assert!(node(&trees, "row").actions.reveal);
        assert!(!node(&trees, "volume").actions.reveal);
    }

    /// A scrollbar's number is where its container stands *now*.
    #[test]
    fn a_scrollbar_reports_where_the_content_has_scrolled_to() {
        let root = View::new().key("app").child(
            View::new().key("content").child(
                View::new()
                    .key("bar")
                    .role(Role::ScrollBar)
                    .a11y_number(0.0, 0.0..=1200.0)
                    .a11y_scroll_position("content", ScrollAxis::Vertical),
            ),
        );
        let mut tree = make_view_tree(root, 400.0, 200.0);
        tree.set_scroll_offset_current_by_key("content", 0.0, -320.0);

        let trees = PublishedTrees::of(&tree);
        assert_eq!(node(&trees, "bar").scroll_position, Some(320.0));
    }

    #[test]
    fn live_tracker_ignores_initial_baseline_and_announces_arrivals_changes_and_reappearances() {
        let mut tracker = LiveAnnouncementTracker::default();

        // Initial frame records baseline live nodes silently.
        let initial = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("3")
                    .live(Live::Polite),
            ),
            200.0,
            100.0,
        );
        let (ann, snap) = tracker.diff(&PublishedTrees::of(&initial));
        assert!(ann.is_empty(), "initial mount stays silent");
        tracker.commit(snap);

        // Unchanged frame stays silent.
        let (ann, snap) = tracker.diff(&PublishedTrees::of(&initial));
        assert!(ann.is_empty());
        tracker.commit(snap);

        // New toast + updated badge announce in tree order.
        let updated = make_view_tree(
            View::new()
                .key("app")
                .child(
                    View::new()
                        .key("badge")
                        .role(Role::Status)
                        .label("4")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("toast-0")
                        .role(Role::Alert)
                        .label("Upload failed")
                        .live(Live::Assertive),
                ),
            200.0,
            100.0,
        );
        // Diffing without committing (e.g. discarded frame) does not lose announcements.
        let (ann_discarded, _) = tracker.diff(&PublishedTrees::of(&updated));
        assert_eq!(ann_discarded.len(), 2);

        let (ann, snap) = tracker.diff(&PublishedTrees::of(&updated));
        assert_eq!(
            ann,
            vec![
                LiveAnnouncement {
                    live: Live::Polite,
                    text: "4".into(),
                },
                LiveAnnouncement {
                    live: Live::Assertive,
                    text: "Upload failed".into(),
                },
            ]
        );
        tracker.commit(snap);

        // Clearing the error drops it from tracking; reappearing with identical text announces again.
        let cleared = make_view_tree(
            View::new()
                .key("app")
                .child(
                    View::new()
                        .key("badge")
                        .role(Role::Status)
                        .label("4")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("toast-0")
                        .role(Role::Alert)
                        .label("Upload failed")
                        .live(Live::Assertive)
                        .a11y_hidden(true),
                ),
            200.0,
            100.0,
        );
        let (ann, snap) = tracker.diff(&PublishedTrees::of(&cleared));
        assert!(ann.is_empty());
        tracker.commit(snap);

        let (ann, snap) = tracker.diff(&PublishedTrees::of(&updated));
        assert_eq!(
            ann,
            vec![LiveAnnouncement {
                live: Live::Assertive,
                text: "Upload failed".into(),
            }]
        );
        tracker.commit(snap);
    }

    #[test]
    fn live_tracker_reads_container_text_and_skips_interactive_children() {
        let mut tracker = LiveAnnouncementTracker::default();
        let empty = make_view_tree(View::new().key("app"), 200.0, 100.0);
        let (_, snap) = tracker.diff(&PublishedTrees::of(&empty));
        tracker.commit(snap);

        let with_container = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("banner")
                    .live(Live::Polite)
                    .child(View::new().text("File saved"))
                    .child(View::new().role(Role::Button).label("Undo")),
            ),
            200.0,
            100.0,
        );
        let (ann, _) = tracker.diff(&PublishedTrees::of(&with_container));
        assert_eq!(
            ann,
            vec![LiveAnnouncement {
                live: Live::Polite,
                text: "File saved".into(),
            }]
        );
    }

    #[test]
    fn join_announcements_avoids_double_punctuation() {
        assert_eq!(
            join_announcements(&["File saved", "Synced."]),
            "File saved. Synced."
        );
        assert_eq!(
            join_announcements(&["Network error.", "Try again!"]),
            "Network error. Try again!"
        );
    }

    #[test]
    fn published_nodes_carry_resolved_direction_and_minimal_web_dir_overrides() {
        use crate::api::{Direction, ResolvedDirection};

        // RTL root -> inherited RTL child -> nested LTR island -> inherited LTR leaf
        //          -> explicit RTL override inside LTR island.
        let root = View::new()
            .key("root")
            .direction(Direction::Rtl)
            .child(View::new().key("rtl_child").text("שלום"))
            .child(
                View::new()
                    .key("ltr_island")
                    .direction(Direction::Ltr)
                    .child(View::new().key("ltr_leaf").text("Hello"))
                    .child(
                        View::new()
                            .key("rtl_nested")
                            .direction(Direction::Rtl)
                            .text("مرحبا"),
                    ),
            );
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        assert_eq!(node(&trees, "root").direction, ResolvedDirection::Rtl);
        assert_eq!(node(&trees, "root").web_dir_attribute(), Some("rtl"));

        assert_eq!(node(&trees, "rtl_child").direction, ResolvedDirection::Rtl);
        assert_eq!(
            node(&trees, "rtl_child").web_dir_attribute(),
            None,
            "inherited RTL child must not repeat dir=rtl"
        );

        assert_eq!(node(&trees, "ltr_island").direction, ResolvedDirection::Ltr);
        assert_eq!(
            node(&trees, "ltr_island").web_dir_attribute(),
            Some("ltr"),
            "LTR override inside RTL parent must emit dir=ltr"
        );

        assert_eq!(node(&trees, "ltr_leaf").direction, ResolvedDirection::Ltr);
        assert_eq!(node(&trees, "ltr_leaf").web_dir_attribute(), None);

        assert_eq!(node(&trees, "rtl_nested").direction, ResolvedDirection::Rtl);
        assert_eq!(node(&trees, "rtl_nested").web_dir_attribute(), Some("rtl"));

        // Default LTR root emits no dir attribute.
        let ltr_tree = make_view_tree(View::new().key("ltr_root"), 200.0, 100.0);
        let ltr_trees = PublishedTrees::of(&ltr_tree);
        assert_eq!(
            node(&ltr_trees, "ltr_root").direction,
            ResolvedDirection::Ltr
        );
        assert_eq!(node(&ltr_trees, "ltr_root").web_dir_attribute(), None);
    }

    #[test]
    fn rtl_horizontal_scrollbar_reports_positive_scroll_position() {
        use crate::api::Direction;

        let root = View::new().key("app").child(
            View::new()
                .key("rtl_scroller")
                .direction(Direction::Rtl)
                .child(
                    View::new()
                        .key("hbar")
                        .role(Role::ScrollBar)
                        .a11y_number(0.0, 0.0..=500.0)
                        .a11y_scroll_position("rtl_scroller", ScrollAxis::Horizontal),
                ),
        );
        let mut tree = make_view_tree(root, 400.0, 200.0);
        // Positive child translation shifts left-overflowing RTL children right.
        tree.set_scroll_offset_current_by_key("rtl_scroller", 140.0, 0.0);

        let trees = PublishedTrees::of(&tree);
        assert_eq!(node(&trees, "hbar").scroll_position, Some(140.0));
    }

    /// Regression: `rustc-hash 1.1` had no high-to-low avalanche, so ~88% of
    /// (8k-1)-byte prefixes with sequential `0..9` suffixes (including the real
    /// `"repo-runtime-chart-bar-5"` / `"repo-runtime-chart-bar-9"` crash)
    /// differed only in bit 63 and collided once `KEYED_NODE_BIT` was OR'd in.
    #[test]
    fn sequential_keys_at_word_boundaries_never_collide() {
        let mut seen = FastHashSet::default();
        for idx in 0..64 {
            let id = PublishedNodeId::for_key(None, &format!("repo-runtime-chart-bar-{idx}"));
            assert!(
                seen.insert(id),
                "collision on repo-runtime-chart-bar-{idx}: {id:?}"
            );
        }

        for prefix_len in [7usize, 15, 23, 31] {
            for group in 0..200usize {
                let prefix = format!("k{group:0width$}", width = prefix_len - 1);
                let mut group_seen = FastHashSet::default();
                for suffix in 0..10 {
                    let key = format!("{prefix}{suffix}");
                    let id = PublishedNodeId::for_key(None, &key);
                    assert_ne!(id, PublishedNodeId::WINDOW);
                    assert!(
                        group_seen.insert(id),
                        "collision in {prefix_len}-byte prefix group {group} on {key:?}"
                    );
                }
            }
        }
    }

    /// Duplicate explicit keys in the same tree must be disambiguated so every
    /// published node and child carries a unique id.
    #[test]
    fn duplicate_explicit_keys_are_disambiguated_within_walk() {
        let root = View::new()
            .key("app")
            .child(View::new().key("dup").role(Role::Button).label("First"))
            .child(View::new().key("dup").role(Role::Button).label("Second"))
            .child(
                View::new()
                    .key("group")
                    .child(View::new().key("dup").role(Role::Button).label("Third")),
            );
        let tree = make_view_tree(root, 400.0, 200.0);
        let trees = PublishedTrees::of(&tree);

        let ids: FastHashSet<PublishedNodeId> = trees.nodes.iter().map(|n| n.id).collect();
        assert_eq!(ids.len(), trees.nodes.len(), "all published ids unique");

        let mut all_children = FastHashSet::default();
        for n in &trees.nodes {
            for &child in &n.children {
                assert!(ids.contains(&child), "child id present in published nodes");
                assert!(
                    all_children.insert(child),
                    "no child id appears under two parents or twice in one parent"
                );
            }
        }
        // First duplicate keeps its canonical key id so actions/relations resolve to it.
        assert_eq!(node(&trees, "dup").attrs.label.as_deref(), Some("First"));
    }
}
