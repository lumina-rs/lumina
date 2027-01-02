//! AccessKit-winit bridge for delivering the accessibility tree to the OS.
//!
//! This module wraps the [`accesskit_winit::Adapter`] and provides automatic
//! tree building from a [`ViewTree`]. When a screen reader (VoiceOver, NVDA,
//! Orca) connects, the adapter delivers the full view tree as an AccessKit
//! [`TreeUpdate`].
//!
//! # Usage
//!
//! Users of [`Renderer`](crate::backend::Renderer) get this for free — the
//! bridge is created automatically in
//! [`from_arc_window`](crate::backend::Renderer::from_arc_window) and updated
//! every frame via [`animated_view_tree`](crate::backend::Frame::animated_view_tree).

use accesskit::{ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::a11y::action::AccessibilityAction;
use crate::a11y::node::Live;
use crate::a11y::publish::{
    LiveAnnouncement, LiveAnnouncementTracker, LiveSnapshot, PublishedNodeId, PublishedTrees,
    ResendGate,
};
use crate::a11y::text_runs::{
    StagedTextField, complete_text_fields, edit_text_of, password_grapheme_boundaries,
};
use crate::a11y::tree::{
    AccessibilityTreeBuilder, WINDOW_NODE_ID, advertise_actions, build_node, convert_live,
};
use crate::api::ViewId;
use crate::layout::ViewTree;

/// Bridges Lumina's view tree to the OS accessibility system via AccessKit.
///
/// Created automatically by [`Renderer::from_arc_window`](crate::backend::Renderer::from_arc_window)
/// when the `a11y` feature is enabled and the window is created invisible.
pub struct AccessibilityBridge {
    #[cfg(not(target_os = "android"))]
    adapter: accesskit_winit::Adapter,
    #[cfg(target_os = "android")]
    adapter: lumina_android_platform::AndroidAccessibilityAdapter,
    tree_builder: AccessibilityTreeBuilder,
    /// Pending action requests from assistive technology.
    pending_actions: Arc<Mutex<Vec<ActionRequest>>>,
    /// Whether the trees have to be sent again.
    gate: ResendGate,
    /// Raised when assistive technology starts listening.
    activated: Arc<AtomicBool>,
    /// Whether assistive technology is listening, so that a frame nobody
    /// hears builds no tree.
    listening: Arc<AtomicBool>,
    /// The tree built this frame, sent once the frame has drawn its text
    /// ([`publish`](Self::publish)).
    staged: Option<StagedUpdate>,
    /// Tracks live-region nodes across delivered frames so arrivals and text
    /// updates announce once on every desktop OS.
    live_tracker: LiveAnnouncementTracker,
    /// Currently published announcement nodes kept under `WINDOW_NODE_ID` so
    /// asynchronous platform readers (notably Windows UIA) still find them
    /// after `LiveRegionChanged` fires.
    announcements: DesktopAnnouncements,
}

/// Active desktop live-announcement nodes partitioned by politeness so an
/// assertive error does not evict a polite toast's node before an async reader
/// queries it.
#[derive(Debug, Default, Clone)]
struct DesktopAnnouncements {
    next_seq: u64,
    polite: Vec<(NodeId, String)>,
    assertive: Vec<(NodeId, String)>,
}

impl DesktopAnnouncements {
    fn clear(&mut self) {
        self.polite.clear();
        self.assertive.clear();
    }

    /// Produces the announcement set for the next frame without mutating
    /// `self`, so a discarded frame leaves the committed state intact.
    fn next(&self, incoming: &[LiveAnnouncement]) -> Self {
        if incoming.is_empty() {
            return self.clone();
        }
        let mut next_seq = self.next_seq;
        let mut new_polite = Vec::new();
        let mut new_assertive = Vec::new();
        for announcement in incoming {
            next_seq = next_seq.wrapping_add(1);
            let id = NodeId(PublishedNodeId::for_live_announcement(next_seq).0);
            match announcement.live {
                Live::Polite => new_polite.push((id, announcement.text.clone())),
                Live::Assertive => new_assertive.push((id, announcement.text.clone())),
                Live::Off => {}
            }
        }
        Self {
            next_seq,
            polite: if new_polite.is_empty() {
                self.polite.clone()
            } else {
                new_polite
            },
            assertive: if new_assertive.is_empty() {
                self.assertive.clone()
            } else {
                new_assertive
            },
        }
    }

    fn len(&self) -> usize {
        self.polite.len() + self.assertive.len()
    }
}

/// A tree built before the frame drew, waiting for what its text fields drew.
///
/// A field's runs and caret come from its text as this frame shaped it, which
/// exists only once the frame has drawn: built earlier they would pair this
/// frame's caret with last frame's lines, and the loop sleeps after the last
/// keystroke, so last frame's lines would stay published.
struct StagedUpdate {
    update: TreeUpdate,
    fields: Vec<StagedTextField>,
    scale_factor: f64,
    live_snapshot: LiveSnapshot,
    announcements: DesktopAnnouncements,
}

/// Activation handler.
///
/// AccessKit asks for the tree from inside an accessibility query, where the
/// view tree is out of reach, so the handler answers `None` and asks for a
/// frame whose [`update`](AccessibilityBridge::update) sends the whole tree.
/// A reader can start listening while the app is idle, with no frame owed,
/// and after the gate recorded trees sent while nobody listened: without the
/// frame and the resend it would hear an empty window until the next input
/// changed something.
struct LuminaActivationHandler {
    activated: Arc<AtomicBool>,
    listening: Arc<AtomicBool>,
    window: Weak<winit::window::Window>,
}

impl accesskit::ActivationHandler for LuminaActivationHandler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        tracing::debug!("a11y: request_initial_tree called");
        self.listening.store(true, Ordering::Relaxed);
        self.activated.store(true, Ordering::Relaxed);
        if let Some(window) = self.window.upgrade() {
            window.request_redraw();
        }
        None
    }
}

/// Action handler that queues requests for the main thread to process.
///
/// Requests arrive on AccessKit's own thread, between frames, while the event
/// loop may be asleep with nothing owed. The handler asks the window for a
/// redraw so the frame that performs the action comes promptly rather than on
/// the next mouse move.
struct LuminaActionHandler {
    queue: Arc<Mutex<Vec<ActionRequest>>>,
    window: Weak<winit::window::Window>,
}

impl accesskit::ActionHandler for LuminaActionHandler {
    fn do_action(&mut self, request: ActionRequest) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(request);
        }
        if let Some(window) = self.window.upgrade() {
            window.request_redraw();
        }
    }
}

/// Deactivation handler. Frames stop building trees; a reader that comes
/// back asks for the tree afresh through the activation handler.
#[cfg(not(target_os = "android"))]
struct LuminaDeactivationHandler {
    listening: Arc<AtomicBool>,
}

#[cfg(not(target_os = "android"))]
impl accesskit::DeactivationHandler for LuminaDeactivationHandler {
    fn deactivate_accessibility(&mut self) {
        self.listening.store(false, Ordering::Relaxed);
    }
}

impl AccessibilityBridge {
    /// Creates a new bridge. Must be called before the window is visible.
    ///
    /// `window_title` names the published window node. It is passed in rather
    /// than read back from the window because `Window::title()` returns an
    /// empty string on X11 and Wayland — the compositor owns the title there,
    /// and winit never asks for it back.
    ///
    /// # Panics
    ///
    /// Panics if the window is already visible (AccessKit requirement).
    pub fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        window: &Arc<winit::window::Window>,
        window_title: impl Into<String>,
    ) -> Self {
        let pending_actions = Arc::new(Mutex::new(Vec::new()));
        let activated = Arc::new(AtomicBool::new(false));
        let listening = Arc::new(AtomicBool::new(false));

        #[cfg(not(target_os = "android"))]
        let adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            window,
            LuminaActivationHandler {
                activated: Arc::clone(&activated),
                listening: Arc::clone(&listening),
                window: Arc::downgrade(window),
            },
            LuminaActionHandler {
                queue: Arc::clone(&pending_actions),
                window: Arc::downgrade(window),
            },
            LuminaDeactivationHandler {
                listening: Arc::clone(&listening),
            },
        );
        #[cfg(target_os = "android")]
        let adapter = {
            use winit::platform::android::ActiveEventLoopExtAndroid;
            lumina_android_platform::AndroidAccessibilityAdapter::new(
                event_loop.android_app(),
                LuminaActivationHandler {
                    activated: Arc::clone(&activated),
                    listening: Arc::clone(&listening),
                    window: Arc::downgrade(window),
                },
                LuminaActionHandler {
                    queue: Arc::clone(&pending_actions),
                    window: Arc::downgrade(window),
                },
            )
        };

        let mut tree_builder = AccessibilityTreeBuilder::new();
        tree_builder.set_window_label(window_title);

        Self {
            adapter,
            tree_builder,
            pending_actions,
            gate: ResendGate::new(),
            activated,
            listening,
            staged: None,
            live_tracker: LiveAnnouncementTracker::default(),
            announcements: DesktopAnnouncements::default(),
        }
    }

    /// Forwards a winit event to the AccessKit adapter.
    ///
    /// Must be called before the application handles the event.
    pub fn process_event(
        &mut self,
        window: &winit::window::Window,
        event: &winit::event::WindowEvent,
    ) {
        #[cfg(not(target_os = "android"))]
        self.adapter.process_event(window, event);
        #[cfg(target_os = "android")]
        let _ = (window, event);
    }

    /// Marks the accessibility tree as needing an update.
    pub fn mark_dirty(&mut self) {
        self.gate.mark_dirty();
    }

    /// Builds the accessibility tree of `tree` and its reachable overlay
    /// layers, if a screen reader is listening and it can have changed, for
    /// [`publish`](Self::publish) to send once the frame has drawn.
    /// `focused_view_id` is the view to report focused, as
    /// [`ViewTree::accessibility_focus`] finds it. Called again in the same
    /// frame, the later tree replaces the earlier. A
    /// [`Frame`](crate::backend::Frame) stages and publishes by itself.
    pub fn stage(&mut self, tree: &ViewTree, focused_view_id: Option<ViewId>) {
        if self.activated.swap(false, Ordering::Relaxed) {
            self.gate.mark_dirty();
            self.live_tracker.reset();
            self.announcements.clear();
        }
        if !self.gate.take(tree) || !self.listening.load(Ordering::Relaxed) {
            return;
        }
        self.tree_builder.clear();
        self.staged = Some(build_tree_update_with_live(
            &mut self.tree_builder,
            &self.live_tracker,
            &self.announcements,
            tree,
            focused_view_id,
        ));
    }

    /// Sends the staged tree to the OS, each text field given the runs and
    /// caret `compositor` drew its text with. Call it once the compositor has
    /// rendered the frame the tree was staged for.
    pub fn publish(&mut self, compositor: &crate::compositor::Compositor) {
        let Some(staged) = self.staged.take() else {
            return;
        };
        let layouts = compositor.edit_text_layouts();
        let mut committed = None;
        self.adapter.update_if_active(|| {
            let StagedUpdate {
                mut update,
                fields,
                scale_factor,
                live_snapshot,
                announcements,
            } = staged;
            tracing::debug!(nodes = update.nodes.len(), "a11y: publish update_if_active");
            let run_offsets =
                complete_text_fields(&mut update.nodes, &fields, layouts, scale_factor);
            committed = Some((run_offsets, live_snapshot, announcements));
            update
        });
        if let Some((run_offsets, live_snapshot, announcements)) = committed {
            self.tree_builder.set_text_runs(run_offsets);
            self.live_tracker.commit(live_snapshot);
            self.announcements = announcements;
        }
    }

    /// Drops the staged tree of a frame that failed to draw, so the next
    /// frame builds and sends it afresh.
    pub fn discard_staged(&mut self) {
        if self.staged.take().is_some() {
            self.gate.mark_dirty();
        }
    }

    /// Drains pending action requests from assistive technology, resolved
    /// against `tree`. Requests for nodes no longer present, or actions
    /// Lumina does not perform, are dropped.
    pub fn drain_actions(&mut self, tree: &ViewTree) -> Vec<AccessibilityAction> {
        let requests = self
            .pending_actions
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        requests
            .iter()
            .filter_map(|request| self.tree_builder.resolve_action(tree, request))
            .collect()
    }
}

/// Builds a full [`TreeUpdate`] from every tree assistive technology can
/// reach ([`PublishedTrees`]).
///
/// Each tree hangs from one window node, in paint order. Element bounds come
/// from the layout, in window space, so assistive technology (VoiceOver,
/// NVDA, Orca) can draw focus highlights. Live announcements are routed
/// through synthesized `Role::Label` leaf nodes carrying `value` + `live` so
/// macOS, Linux AT-SPI, and Windows UIA each announce once without exposing
/// `ValuePattern` on `Alert`/`Status` containers.
fn build_tree_update_with_live(
    builder: &mut AccessibilityTreeBuilder,
    live_tracker: &LiveAnnouncementTracker,
    announcements: &DesktopAnnouncements,
    tree: &ViewTree,
    focused_view_id: Option<ViewId>,
) -> StagedUpdate {
    let published = PublishedTrees::of(tree);
    let (incoming_live, live_snapshot) = live_tracker.diff(&published);
    let next_announcements = announcements.next(&incoming_live);
    let scale_factor = tree.scale_factor() as f64;
    let mut nodes = Vec::with_capacity(published.nodes.len() + next_announcements.len() + 1);
    let mut fields = Vec::new();
    for node in &published.nodes {
        let node_id = NodeId(node.id.0);
        builder.record_published_node(node_id, node.layer, node.view);
        if node.attrs.role == crate::a11y::node::Role::TextField
            && let Some(edit_text) = edit_text_of(node.layer, node.view)
        {
            let password_boundaries = node
                .attrs
                .password
                .then(|| {
                    node.attrs
                        .value
                        .as_deref()
                        .map(password_grapheme_boundaries)
                })
                .flatten();
            fields.push(StagedTextField {
                node: nodes.len(),
                edit_text,
                password: node.attrs.password,
                password_boundaries,
            });
        }
        let children = node.children.iter().map(|child| NodeId(child.0)).collect();
        let mut ak_node = build_node(&node.attrs, children, node.bounds.as_ref(), scale_factor);
        // Live speech travels through the synthesized `Role::Label` nodes
        // below so Linux/Windows do not announce both the widget and the
        // announcement node while macOS reads `node.value()`.
        ak_node.clear_live();
        ak_node.set_text_direction(match node.direction {
            crate::api::ResolvedDirection::Ltr => accesskit::TextDirection::LeftToRight,
            crate::api::ResolvedDirection::Rtl => accesskit::TextDirection::RightToLeft,
        });
        if let Some(key) = node.view.get_key()
            && !key.starts_with("__")
        {
            ak_node.set_author_id(key.to_owned());
        }
        if let Some(position) = node.scroll_position {
            ak_node.set_numeric_value(position);
        }
        advertise_actions(&mut ak_node, &node.actions);
        if let Some(caption) = node.labelled_by {
            ak_node.set_labelled_by(vec![NodeId(caption.0)]);
        }
        nodes.push((node_id, ak_node));
    }

    let mut roots: Vec<NodeId> = published.roots.iter().map(|root| NodeId(root.0)).collect();
    for (politeness, entries) in [
        (Live::Polite, &next_announcements.polite),
        (Live::Assertive, &next_announcements.assertive),
    ] {
        for (id, text) in entries {
            let mut label_node = Node::new(Role::Label);
            label_node.set_value(text.clone());
            label_node.set_live(convert_live(politeness));
            nodes.push((*id, label_node));
            roots.push(*id);
        }
    }

    let mut window = Node::new(Role::Window);
    if let Some(label) = builder.window_label() {
        window.set_label(label.to_owned());
    }
    let mut window_bounds: Option<accesskit::Rect> = None;
    for root_id in &published.roots {
        let target = NodeId(root_id.0);
        if let Some(rect) = nodes
            .iter()
            .find(|(id, _)| *id == target)
            .and_then(|(_, n)| n.bounds())
        {
            window_bounds = Some(match window_bounds {
                None => rect,
                Some(acc) => accesskit::Rect {
                    x0: acc.x0.min(rect.x0),
                    y0: acc.y0.min(rect.y0),
                    x1: acc.x1.max(rect.x1),
                    y1: acc.y1.max(rect.y1),
                },
            });
        }
    }
    if let Some(bounds) = window_bounds {
        window.set_bounds(bounds);
    }
    window.set_children(roots);
    nodes.push((WINDOW_NODE_ID, window));

    let focus = focused_view_id
        .and_then(|id| builder.node_id(id))
        .unwrap_or(WINDOW_NODE_ID);

    StagedUpdate {
        update: TreeUpdate {
            nodes,
            tree: Some(TreeInfo::new(WINDOW_NODE_ID)),
            tree_id: TreeId::ROOT,
            focus,
        },
        fields,
        scale_factor,
        live_snapshot,
        announcements: next_announcements,
    }
}

#[cfg(test)]
fn build_tree_update(
    builder: &mut AccessibilityTreeBuilder,
    tree: &ViewTree,
    focused_view_id: Option<ViewId>,
) -> StagedUpdate {
    build_tree_update_with_live(
        builder,
        &LiveAnnouncementTracker::default(),
        &DesktopAnnouncements::default(),
        tree,
        focused_view_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::node::Role;
    use crate::a11y::tree::node_id_for_key;
    use crate::api::design::Space;
    use crate::api::{Style, View};
    use crate::layout::{OverlayFocus, OverlayLayer, RenderTransform};

    fn make_view() -> View {
        View::new()
            .label("Root")
            .role(Role::Main)
            .child(View::new().label("Button 1").role(Role::Button).key("btn1"))
            .child(View::new().label("Button 2").role(Role::Button).key("btn2"))
    }

    fn make_view_tree(root: View, width: f32, height: f32) -> ViewTree {
        let mut tree = ViewTree::new(root).expect("layout tree creation");
        tree.compute_layout(width, height)
            .expect("layout computation");
        tree
    }

    /// What AccessKit's consumer asserts of every update, which it enforces
    /// by panicking: unique ids, every child and the root and focus present,
    /// and no node the child of two parents.
    fn assert_well_formed(update: &TreeUpdate) {
        let ids: std::collections::HashSet<NodeId> =
            update.nodes.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids.len(), update.nodes.len(), "duplicate node ids");
        let root = update.tree.as_ref().expect("full update").root;
        assert!(ids.contains(&root), "root missing");
        assert!(ids.contains(&update.focus), "focus missing");
        let mut children = std::collections::HashSet::new();
        for (_, node) in &update.nodes {
            for child in node.children() {
                assert!(ids.contains(child), "child {child:?} missing");
                assert!(children.insert(*child), "child {child:?} of two parents");
            }
        }
        assert_eq!(children.len() + 1, ids.len(), "a node outside the tree");
    }

    fn published(update: &TreeUpdate, id: NodeId) -> &Node {
        update
            .nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .map(|(_, node)| node)
            .expect("published node")
    }

    fn window(update: &TreeUpdate) -> &Node {
        published(update, update.tree.as_ref().expect("full update").root)
    }

    /// A main tree and a layer that each hold a `save` button; the layer is
    /// placed at (100, 50) in the window.
    fn tree_with_layer(layer: OverlayLayer) -> ViewTree {
        let mut tree = make_view_tree(
            View::new()
                .key("app")
                .style(Style::new().width(400.0).height(300.0))
                .child(save_button()),
            400.0,
            300.0,
        );
        tree.set_overlay(layer);
        tree.compute_layout(400.0, 300.0).expect("layout");
        tree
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

    fn layer_view(tree: &ViewTree, layer: &str, key: &str) -> ViewId {
        tree.overlay(layer)
            .and_then(|l| l.tree.find_view_by_key(key))
            .expect("layer view")
    }

    #[test]
    fn layers_are_published_beside_the_main_tree_at_their_window_position() {
        let tree = tree_with_layer(layer("dialog"));
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_well_formed(&update);

        let main_root = builder.node_id(tree.root().id()).expect("main root");
        let sheet = builder
            .node_id(layer_view(&tree, "dialog", "sheet"))
            .expect("layer root");
        assert_eq!(window(&update).role(), accesskit::Role::Window);
        assert_eq!(window(&update).children(), [main_root, sheet]);

        let save = builder
            .node_id(layer_view(&tree, "dialog", "save"))
            .expect("layer button");
        let bounds = published(&update, save).bounds().expect("bounds");
        assert_eq!(
            (bounds.x0, bounds.y0),
            (110.0, 55.0),
            "layer offset + padding"
        );
        assert_eq!((bounds.x1, bounds.y1), (190.0, 85.0));
        assert!(published(&update, save).supports_action(accesskit::Action::Click));
    }

    #[test]
    fn a_key_a_layer_repeats_gets_its_own_node() {
        let tree = tree_with_layer(layer("dialog"));
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let main_save = builder.node_id(tree.find_view_by_key("save").expect("save"));
        let layer_save = builder.node_id(layer_view(&tree, "dialog", "save"));
        assert!(main_save.is_some() && layer_save.is_some());
        assert_ne!(main_save, layer_save);
        assert_well_formed(&update);
    }

    /// Everything beneath the topmost focus trap is out of the keyboard's
    /// reach, so it is out of the screen reader's too; layers above it stay.
    #[test]
    fn a_focus_trap_hides_everything_beneath_it() {
        let mut tree = tree_with_layer(layer("toast"));
        tree.set_overlay(layer("dialog").focus(OverlayFocus::Trapped));
        tree.set_overlay(layer("tooltip"));
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_well_formed(&update);

        let root_of = |layer: &str| builder.node_id(layer_view(&tree, layer, "sheet"));
        let children: Vec<Option<NodeId>> = window(&update)
            .children()
            .iter()
            .copied()
            .map(Some)
            .collect();
        assert_eq!(children, [root_of("dialog"), root_of("tooltip")]);
        assert_eq!(
            builder.node_id(tree.root().id()),
            None,
            "main tree unpublished"
        );
    }

    #[test]
    fn focus_inside_a_layer_is_published() {
        let tree = tree_with_layer(layer("dialog").focus(OverlayFocus::Trapped));
        let mut state = crate::layout::InteractionContext::new();
        state.set_focused(Some(std::borrow::Cow::Borrowed("save")));
        let focused = tree.accessibility_focus(&state);

        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, focused).update;

        assert_eq!(
            Some(update.focus),
            builder.node_id(layer_view(&tree, "dialog", "save"))
        );
        assert_well_formed(&update);
    }

    /// Resolver-managed layers are rebuilt from scratch every frame; a request
    /// made against one frame's tree still reaches the next frame's view.
    #[test]
    fn an_action_on_a_layer_node_reaches_the_rebuilt_layer() {
        let mut tree = tree_with_layer(layer("dialog"));
        let mut builder = AccessibilityTreeBuilder::new();
        build_tree_update(&mut builder, &tree, None);
        let old_save = layer_view(&tree, "dialog", "save");
        let request = ActionRequest {
            action: accesskit::Action::Click,
            target_tree: TreeId::ROOT,
            target_node: builder.node_id(old_save).expect("published"),
            data: None,
        };

        tree.set_overlay(layer("dialog"));
        tree.compute_layout(400.0, 300.0).expect("layout");
        let new_save = layer_view(&tree, "dialog", "save");
        assert_ne!(old_save, new_save);

        assert_eq!(
            builder.resolve_action(&tree, &request),
            Some(AccessibilityAction::Click(new_save))
        );
    }

    #[test]
    fn tree_update_node_count() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        // Window + root + 2 children = 4 nodes
        assert_eq!(update.nodes.len(), 4);
        assert_well_formed(&update);
    }

    /// The published root is the window; the main tree is its first child, so
    /// an overlay layer can be another.
    #[test]
    fn tree_update_hangs_the_main_tree_from_the_window() {
        let root = make_view();
        let root_id_before = root.id();
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        let ak_tree = update.tree.as_ref().expect("full update");
        assert_eq!(ak_tree.root, WINDOW_NODE_ID);
        let root_id = builder.node_id(root_id_before).expect("root node");
        assert_eq!(window(&update).children(), [root_id]);
    }

    #[test]
    fn hidden_views_excluded() {
        let root = View::new()
            .label("Root")
            .child(View::new().label("Visible").role(Role::Button))
            .child(
                View::new()
                    .label("Hidden")
                    .role(Role::Button)
                    .a11y_hidden(true),
            );

        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        // Window + root + 1 visible child (hidden child excluded)
        assert_eq!(update.nodes.len(), 3);
    }

    #[test]
    fn focus_set_correctly() {
        let root = make_view();
        let btn1_id = root.child_views()[0].id();
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, Some(btn1_id)).update;
        let expected_focus = builder.node_id(btn1_id).expect("button node");
        assert_eq!(update.focus, expected_focus);
    }

    #[test]
    fn focus_defaults_to_the_window() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_eq!(update.focus, WINDOW_NODE_ID);
    }

    #[test]
    fn parent_child_relationships() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let root = builder.node_id(tree.root().id()).expect("root node");
        assert_eq!(published(&update, root).children().len(), 2);
    }

    /// A screen reader offers only what a node advertises: activation for a
    /// view with a click handler, focus for a view focus can land on, and
    /// neither for a label.
    #[test]
    fn nodes_advertise_the_actions_their_views_answer() {
        let root = View::new()
            .label("Root")
            .child(View::new().key("save").label("Save").on_click(|| {}))
            .child(View::new().key("pane").label("Pane").focusable(true))
            .child(View::new().key("caption").label("Caption"));
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        let node = |key: &str| {
            let view = tree.find_view_by_key(key).expect("view");
            let id = builder.node_id(view).expect("node id");
            update
                .nodes
                .iter()
                .find(|(node_id, _)| *node_id == id)
                .map(|(_, node)| node)
                .expect("published node")
        };

        assert!(node("save").supports_action(accesskit::Action::Click));
        assert!(node("save").supports_action(accesskit::Action::Focus));
        assert!(!node("pane").supports_action(accesskit::Action::Click));
        assert!(node("pane").supports_action(accesskit::Action::Focus));
        assert!(!node("caption").supports_action(accesskit::Action::Click));
        assert!(!node("caption").supports_action(accesskit::Action::Focus));
    }

    /// A screen reader offers only what a node advertises, and each of these
    /// is advertised from the evidence that it can be answered: a value and a
    /// key handler for stepping, a scroll container above for revealing.
    #[test]
    fn nodes_advertise_stepping_and_revealing_where_they_are_answerable() {
        use crate::api::{EventResult, Style};

        let stepper = || {
            View::new()
                .role(Role::Slider)
                .a11y_number(0.5, 0.0..=1.0)
                .on_key_down(|_| EventResult::Consume)
        };
        let root = View::new()
            .child(stepper().key("volume"))
            // A value with no keys to change it, and keys with no value.
            .child(View::new().key("readout").a11y_number(0.5, 0.0..=1.0))
            .child(
                View::new()
                    .key("pane")
                    .on_key_down(|_| EventResult::Consume),
            )
            .child(
                View::new()
                    .key("list")
                    .style(Style::new().overflow(crate::api::Overflow::Scroll))
                    .child(stepper().key("inner-volume")),
            );
        let tree = make_view_tree(root, 400.0, 300.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        let node = |key: &str| {
            let view = tree.find_view_by_key(key).expect("view");
            published(&update, builder.node_id(view).expect("node"))
        };
        let steps = |key: &str| {
            node(key).supports_action(accesskit::Action::Increment)
                && node(key).supports_action(accesskit::Action::Decrement)
        };

        assert!(steps("volume"));
        assert!(!steps("readout"), "no keys to change it with");
        assert!(!steps("pane"), "no value to change");

        assert!(
            node("inner-volume").supports_action(accesskit::Action::ScrollIntoView),
            "something scrolls around it"
        );
        assert!(!node("volume").supports_action(accesskit::Action::ScrollIntoView));
    }

    #[test]
    fn empty_tree_produces_valid_update() {
        let tree = make_view_tree(View::new().label("Empty"), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_eq!(update.nodes.len(), 2, "window + empty root");
        assert_well_formed(&update);
    }

    // =========================================================================
    // Bounds Tests
    // =========================================================================

    #[test]
    fn nodes_have_bounds_from_layout() {
        let root = View::new()
            .label("Root")
            .role(Role::Main)
            .style(Style::new().width(800.0).height(600.0))
            .child(
                View::new()
                    .label("Child")
                    .role(Role::Button)
                    .style(Style::new().width(200.0).height(50.0))
                    .key("child"),
            );

        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        // Window node should carry the union bounds of its root(s)
        let win_bounds = window(&update).bounds().expect("window should have bounds");
        assert_eq!(
            (win_bounds.x0, win_bounds.y0, win_bounds.x1, win_bounds.y1),
            (0.0, 0.0, 800.0, 600.0)
        );

        // Root node should have bounds covering the full area
        let (_, root_node) = &update.nodes[0];
        let root_bounds = root_node.bounds().expect("root should have bounds");
        assert_eq!(root_bounds.x0, 0.0);
        assert_eq!(root_bounds.y0, 0.0);
        assert_eq!(root_bounds.x1, 800.0);
        assert_eq!(root_bounds.y1, 600.0);

        // Child node should have bounds from its layout
        let (_, child_node) = &update.nodes[1];
        let child_bounds = child_node.bounds().expect("child should have bounds");
        assert_eq!(child_bounds.x1 - child_bounds.x0, 200.0);
        assert_eq!(child_bounds.y1 - child_bounds.y0, 50.0);
    }

    #[test]
    fn nested_children_have_accumulated_bounds() {
        // Create a nested layout: root > container (offset) > button
        let root = View::new()
            .label("Root")
            .role(Role::Main)
            .style(
                Style::new()
                    .width(800.0)
                    .height(600.0)
                    .padding_top(Space::Px(10.0))
                    .padding_left(Space::Px(20.0)),
            )
            .child(
                View::new()
                    .label("Container")
                    .role(Role::Group)
                    .style(
                        Style::new()
                            .width(400.0)
                            .height(300.0)
                            .padding_top(Space::Px(5.0))
                            .padding_left(Space::Px(15.0)),
                    )
                    .child(
                        View::new()
                            .label("Button")
                            .role(Role::Button)
                            .style(Style::new().width(100.0).height(40.0))
                            .key("btn"),
                    ),
            );

        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        // root, container, button, window
        assert_eq!(update.nodes.len(), 4);

        // Container should be offset by root's padding (20, 10)
        let (_, container_node) = &update.nodes[1];
        let container_bounds = container_node
            .bounds()
            .expect("container should have bounds");
        assert_eq!(container_bounds.x0, 20.0); // root padding_left
        assert_eq!(container_bounds.y0, 10.0); // root padding_top

        // Button should be offset by root padding + container padding
        let (_, button_node) = &update.nodes[2];
        let button_bounds = button_node.bounds().expect("button should have bounds");
        assert_eq!(button_bounds.x0, 20.0 + 15.0); // 35.0
        assert_eq!(button_bounds.y0, 10.0 + 5.0); // 15.0
        assert_eq!(button_bounds.x1 - button_bounds.x0, 100.0);
        assert_eq!(button_bounds.y1 - button_bounds.y0, 40.0);
    }

    #[test]
    fn hidden_views_do_not_get_bounds() {
        let root = View::new()
            .label("Root")
            .style(Style::new().width(400.0).height(300.0))
            .child(
                View::new()
                    .label("Visible")
                    .role(Role::Button)
                    .style(Style::new().width(100.0).height(30.0)),
            )
            .child(
                View::new()
                    .label("Hidden")
                    .role(Role::Button)
                    .style(Style::new().width(100.0).height(30.0))
                    .a11y_hidden(true),
            );

        let tree = make_view_tree(root, 400.0, 300.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        // Window + root + visible child
        assert_eq!(update.nodes.len(), 3);

        // Visible child should have bounds
        let (_, visible_node) = &update.nodes[1];
        assert!(visible_node.bounds().is_some());
    }

    #[test]
    fn bounds_match_hit_test_bounds() {
        // Verify that the bounds we report to AccessKit match what ViewTree::get_bounds returns
        let root = View::new()
            .label("Root")
            .role(Role::Main)
            .style(
                Style::new()
                    .width(600.0)
                    .height(400.0)
                    .padding_left(Space::Px(30.0))
                    .padding_top(Space::Px(20.0)),
            )
            .child(
                View::new()
                    .label("Target")
                    .role(Role::Button)
                    .style(Style::new().width(150.0).height(60.0))
                    .key("target"),
            );

        let tree = make_view_tree(root, 600.0, 400.0);

        // Get bounds from the a11y tree
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let (_, target_node) = &update.nodes[1];
        let ak_bounds = target_node.bounds().expect("target should have bounds");

        // Get bounds from ViewTree::get_bounds (the hit-test path)
        let target_id = tree.root().child_views()[0].id();
        let hit_bounds = tree.get_bounds(target_id).expect("hit-test bounds");

        // They should match
        assert_eq!(ak_bounds.x0, hit_bounds.x as f64);
        assert_eq!(ak_bounds.y0, hit_bounds.y as f64);
        assert_eq!(ak_bounds.x1, (hit_bounds.x + hit_bounds.width) as f64);
        assert_eq!(ak_bounds.y1, (hit_bounds.y + hit_bounds.height) as f64);
    }

    /// A control's name comes from the caption beside it: the relation names
    /// the caption's key, and the bridge resolves it to that node.
    #[test]
    fn a_control_is_named_by_the_caption_it_points_at() {
        let root = View::new().key("form").child(
            View::new()
                .key("field")
                .child(View::new().key("temp-caption").text("Temperature"))
                .child(
                    View::new()
                        .key("temp")
                        .role(Role::Slider)
                        .a11y_labelled_by("temp-caption"),
                ),
        );
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_well_formed(&update);

        let node_for = |key: &str| published(&update, node_id_for_key(None, key));
        assert_eq!(
            node_for("temp").labelled_by(),
            [node_id_for_key(None, "temp-caption")]
        );
        // AccessKit reads a label node's text from its value, so that is what
        // the relation resolves to.
        assert_eq!(node_for("temp-caption").value(), Some("Temperature"));
    }

    /// A relation naming a key no tree holds is dropped rather than
    /// published: AccessKit's consumer resolves every `labelled_by` id and
    /// panics on one it cannot find.
    #[test]
    fn a_relation_with_no_caption_is_dropped() {
        let root = View::new().key("app").child(
            View::new()
                .key("temp")
                .role(Role::Slider)
                .a11y_labelled_by("no-such-caption"),
        );
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_well_formed(&update);

        let node = published(&update, node_id_for_key(None, "temp"));
        assert!(node.labelled_by().is_empty());
    }

    /// Node ids are layer-scoped, so a relation resolves to the caption in its
    /// own tree — two layers may both hold a `caption` key.
    #[test]
    fn a_relation_resolves_within_its_own_layer() {
        let labelled = |caption: &str| {
            View::new()
                .key("pane")
                .style(Style::new().width(200.0).height(100.0))
                .child(View::new().key("caption").label(caption.to_owned()))
                .child(
                    View::new()
                        .key("field")
                        .role(Role::TextField)
                        .a11y_labelled_by("caption"),
                )
        };
        let mut layer_tree = ViewTree::new(labelled("Layer")).expect("layer tree");
        layer_tree.compute_layout(200.0, 100.0).expect("layout");
        let mut tree = make_view_tree(labelled("Main"), 400.0, 300.0);
        tree.set_overlay(OverlayLayer::new("sheet", layer_tree));
        tree.compute_layout(400.0, 300.0).expect("layout");

        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_well_formed(&update);

        for layer in [None, Some("sheet")] {
            let node = published(&update, node_id_for_key(layer, "field"));
            assert_eq!(node.labelled_by(), [node_id_for_key(layer, "caption")]);
        }
    }

    /// Orca announces the frame a reader is in; without a name it announces
    /// an unnamed one. The title cannot be read back from the window on X11
    /// or Wayland, so it is carried from where the window was created.
    #[test]
    fn the_window_node_is_named_by_the_windows_title() {
        let tree = make_view_tree(View::new().key("app"), 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        builder.set_window_label("Image Viewer");
        let update = build_tree_update(&mut builder, &tree, None).update;

        assert_eq!(window(&update).label(), Some("Image Viewer"));

        // A rebuild resets node identity, not what the window is called.
        builder.clear();
        let update = build_tree_update(&mut builder, &tree, None).update;
        assert_eq!(window(&update).label(), Some("Image Viewer"));
    }

    /// A window with no title publishes no name rather than an empty one.
    #[test]
    fn an_untitled_window_node_is_left_unnamed() {
        let tree = make_view_tree(View::new().key("app"), 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        builder.set_window_label("");
        let update = build_tree_update(&mut builder, &tree, None).update;

        assert_eq!(window(&update).label(), None);
    }

    /// A scrollbar's number is where its container stands *now*. Scrolling
    /// costs no rebuild, so a position copied into the build would be the one
    /// the content held when the list was last built — here, 0 forever.
    #[test]
    fn a_scrollbar_reports_where_the_content_has_scrolled_to() {
        let root = View::new().key("app").child(
            View::new().key("content").child(
                View::new()
                    .key("bar")
                    .role(Role::ScrollBar)
                    .label("Vertical scrollbar")
                    .a11y_number(0.0, 0.0..=1200.0)
                    .a11y_scroll_position("content", crate::a11y::ScrollAxis::Vertical),
            ),
        );
        let mut tree = make_view_tree(root, 400.0, 200.0);
        // What the scroll registry writes each frame: content translated up by
        // how far the view has scrolled down.
        tree.set_scroll_offset_current_by_key("content", 0.0, -320.0);

        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let bar = published(&update, node_id_for_key(None, "bar"));
        assert_eq!(bar.numeric_value(), Some(320.0));
        assert_eq!(bar.min_numeric_value(), Some(0.0));
        assert_eq!(bar.max_numeric_value(), Some(1200.0));
    }

    /// A key that names nothing scrolling leaves the number the build gave.
    #[test]
    fn a_scroll_report_for_a_view_that_does_not_scroll_changes_nothing() {
        let root = View::new().key("app").child(
            View::new()
                .key("bar")
                .role(Role::ScrollBar)
                .a11y_number(0.0, 0.0..=1200.0)
                .a11y_scroll_position("nowhere", crate::a11y::ScrollAxis::Vertical),
        );
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        assert_eq!(
            published(&update, node_id_for_key(None, "bar")).numeric_value(),
            Some(0.0)
        );
    }

    /// A control that names itself — a select falling back to "Select" —
    /// would shadow its caption: assistive technology takes a node's own
    /// label first and never follows the relation. The caption replaces it,
    /// whichever of the two was declared first.
    #[test]
    fn a_caption_replaces_the_name_a_control_gave_itself() {
        let label_first = View::new()
            .role(Role::ComboBox)
            .label("Select")
            .a11y_labelled_by("caption");
        let caption_first = View::new()
            .role(Role::ComboBox)
            .a11y_labelled_by("caption")
            .label("Select");
        for choice in [label_first, caption_first] {
            let root = View::new()
                .key("app")
                .child(View::new().key("caption").text("Model"))
                .child(choice.key("choice").a11y_value("Frosted"));
            let tree = make_view_tree(root, 400.0, 200.0);
            let mut builder = AccessibilityTreeBuilder::new();
            let update = build_tree_update(&mut builder, &tree, None).update;

            let choice = published(&update, node_id_for_key(None, "choice"));
            assert_eq!(choice.labelled_by(), [node_id_for_key(None, "caption")]);
            assert_eq!(choice.label(), None, "the caption is the name now");
            assert_eq!(choice.value(), Some("Frosted"), "the choice is the value");
        }
    }

    /// A caption that is not in the update cannot name anything, so the name
    /// the control gave itself is the one it keeps — a nameless combo box
    /// announces as nothing at all.
    #[test]
    fn a_control_keeps_its_own_name_when_its_caption_is_missing() {
        let root = View::new().key("app").child(
            View::new()
                .key("choice")
                .role(Role::ComboBox)
                .label("Select")
                .a11y_labelled_by("no-such-caption"),
        );
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let choice = published(&update, node_id_for_key(None, "choice"));
        assert!(choice.labelled_by().is_empty());
        assert_eq!(choice.label(), Some("Select"));
    }

    /// Text on screen is text a reader can hear: a view that shows text and
    /// claims no role of its own is published as static text carrying it.
    #[test]
    fn a_view_that_only_shows_text_publishes_it() {
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Temperature"));
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let caption = published(&update, node_id_for_key(None, "caption"));
        assert_eq!(caption.role(), accesskit::Role::Label);
        // AccessKit reads a label node's text from its value.
        assert_eq!(caption.value(), Some("Temperature"));
    }

    /// A widget's root is not always the node carrying its role — a text
    /// input packed with its validation message is a plain container — so the
    /// relation descends to the control, where the name is of use.
    #[test]
    fn a_caption_names_the_control_inside_a_plain_wrapper() {
        let input = View::new()
            .key("wrapper")
            .child(View::new().key("input").role(Role::TextField))
            .child(View::new().key("message").text("Required"));
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Email"))
            .child(input.a11y_labelled_by("caption"));
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        let caption_id = node_id_for_key(None, "caption");
        assert_eq!(
            published(&update, node_id_for_key(None, "input")).labelled_by(),
            [caption_id]
        );
        assert!(
            published(&update, node_id_for_key(None, "wrapper"))
                .labelled_by()
                .is_empty()
        );
        assert!(
            published(&update, node_id_for_key(None, "message"))
                .labelled_by()
                .is_empty()
        );
    }

    /// A view that carries a role of its own keeps the name: a radio group is
    /// what the caption names, not the first radio in it.
    #[test]
    fn a_caption_names_a_view_that_has_its_own_role() {
        let group = View::new()
            .key("group")
            .role(Role::Group)
            .child(View::new().key("first").role(Role::RadioButton));
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Delivery"))
            .child(group.a11y_labelled_by("caption"));
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None).update;

        assert_eq!(
            published(&update, node_id_for_key(None, "group")).labelled_by(),
            [node_id_for_key(None, "caption")]
        );
        assert!(
            published(&update, node_id_for_key(None, "first"))
                .labelled_by()
                .is_empty()
        );
    }

    #[test]
    fn activation_answers_none_and_asks_for_the_trees_again() {
        let activated = Arc::new(AtomicBool::new(false));
        let listening = Arc::new(AtomicBool::new(false));
        let mut handler = LuminaActivationHandler {
            activated: Arc::clone(&activated),
            listening: Arc::clone(&listening),
            window: Weak::new(),
        };
        assert!(accesskit::ActivationHandler::request_initial_tree(&mut handler).is_none());
        assert!(activated.load(Ordering::Relaxed));
        assert!(listening.load(Ordering::Relaxed));
    }

    #[test]
    fn a_text_field_is_staged_with_the_view_holding_its_text() {
        let edit = crate::api::text_content::TextEditInfo {
            caret: None,
            selection: None,
        };
        let text = View::new()
            .key("pw-text")
            .text("hunter2")
            .text_edit_info(Some(edit));
        let root = View::new()
            .role(Role::Main)
            .child(View::new().key("label").label("Name").role(Role::Label))
            .child(
                View::new()
                    .key("pw")
                    .role(Role::TextField)
                    .ime_content(crate::api::ImeContentType::new(
                        crate::api::ImeContentKind::Password,
                    ))
                    .child(text),
            );
        let tree = make_view_tree(root, 400.0, 300.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let staged = build_tree_update(&mut builder, &tree, None);

        assert_eq!(staged.fields.len(), 1, "only the text field");
        let field = &staged.fields[0];
        assert_eq!(
            field.edit_text,
            crate::a11y::PublishedNodeId::for_key(None, "pw-text")
        );
        assert!(field.password);
        assert_eq!(
            staged.update.nodes[field.node].0,
            crate::a11y::tree::node_id_for_key(None, "pw")
        );
    }

    #[test]
    fn deactivation_stops_frames_building_trees() {
        let listening = Arc::new(AtomicBool::new(true));
        let mut handler = LuminaDeactivationHandler {
            listening: Arc::clone(&listening),
        };
        accesskit::DeactivationHandler::deactivate_accessibility(&mut handler);
        assert!(!listening.load(Ordering::Relaxed));
    }

    #[cfg(feature = "text")]
    #[test]
    fn staged_field_round_trips_set_text_selection_to_ime_handler() {
        use std::cell::RefCell;
        use std::collections::HashMap;
        use std::rc::Rc;

        let seen = Rc::new(RefCell::new(Vec::new()));
        let real = "p\u{00E4}!";
        let edit = crate::api::text_content::TextEditInfo {
            caret: None,
            selection: None,
        };
        let root = View::new().role(Role::Main).child(
            View::new()
                .key("pw")
                .role(Role::TextField)
                .a11y_value(real)
                .ime_content(crate::api::ImeContentType::new(
                    crate::api::ImeContentKind::Password,
                ))
                .on_ime({
                    let seen = seen.clone();
                    move |event| {
                        seen.borrow_mut().push(event.clone());
                        crate::api::EventResult::Consume
                    }
                })
                .child(
                    View::new()
                        .key("pw-text")
                        .text("\u{2022}\u{2022}\u{2022}")
                        .text_edit_info(Some(edit)),
                ),
        );
        let mut tree = make_view_tree(root, 400.0, 300.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let mut staged = build_tree_update(&mut builder, &tree, None);

        let mut text_renderer = crate::text::TextRenderer::new();
        let buffer = text_renderer.create_buffer_with_width(
            "\u{2022}\u{2022}\u{2022}",
            16.0,
            20.0,
            100_000.0,
        );
        let layout = crate::a11y::text_layout::EditTextLayout::from_buffer(
            &buffer,
            [0.0, 0.0],
            1.0 / text_renderer.scale_factor(),
            Some((0, 0)),
        );
        let layouts = HashMap::from([(
            crate::a11y::PublishedNodeId::for_key(None, "pw-text"),
            layout,
        )]);
        let offsets = complete_text_fields(
            &mut staged.update.nodes,
            &staged.fields,
            &layouts,
            staged.scale_factor,
        );
        builder.set_text_runs(offsets);

        let pw_node = node_id_for_key(None, "pw");
        let run0 = NodeId(
            crate::a11y::PublishedNodeId::for_text_run(crate::a11y::PublishedNodeId(pw_node.0), 0)
                .0,
        );
        let request = ActionRequest {
            action: accesskit::Action::SetTextSelection,
            target_tree: TreeId::ROOT,
            target_node: pw_node,
            data: Some(accesskit::ActionData::SetTextSelection(
                accesskit::TextSelection {
                    anchor: accesskit::TextPosition {
                        node: run0,
                        character_index: 1,
                    },
                    focus: accesskit::TextPosition {
                        node: run0,
                        character_index: 2,
                    },
                },
            )),
        };
        let action = builder
            .resolve_action(&tree, &request)
            .expect("action resolves");
        let mut state = crate::layout::InteractionContext::new();
        assert!(tree.perform_accessibility_action(&mut state, action));
        assert_eq!(
            *seen.borrow(),
            [crate::api::ImeEvent::SetSelection {
                anchor: 1,
                focus: 3,
            }],
            "character indices 1..2 on masked bullets map to 'ä' (bytes 1..3)"
        );
    }

    /// Drives `accesskit_consumer::Tree` directly across frames and records
    /// every live-region event that macOS (`node.value()` + `node.live()`),
    /// Linux AT-SPI, and Windows UIA observe — verifying exact single delivery,
    /// zero ValuePattern pollution, repeated-text re-announcement, and
    /// discarded-frame recovery.
    #[test]
    fn desktop_live_announcements_fire_once_across_all_accesskit_platforms() {
        use accesskit_consumer::{
            NodeRef as ConsumerNode, Tree as ConsumerTree, TreeChangeHandler,
        };

        #[derive(Default)]
        struct LiveRecorder {
            /// `(role, value, live, label_comes_from_value)` for every added
            /// or updated node that would trigger a desktop live announcement.
            events: Vec<(accesskit::Role, String, accesskit::Live, bool)>,
        }

        impl TreeChangeHandler for LiveRecorder {
            fn node_added(&mut self, node: &ConsumerNode) {
                if node.live() != accesskit::Live::Off
                    && let Some(text) = node.value().or_else(|| node.label())
                {
                    self.events.push((
                        node.role(),
                        text,
                        node.live(),
                        node.label_comes_from_value(),
                    ));
                }
            }

            fn node_updated(&mut self, old: &ConsumerNode, new: &ConsumerNode) {
                if new.live() != accesskit::Live::Off
                    && (new.value() != old.value()
                        || new.label() != old.label()
                        || new.live() != old.live())
                    && let Some(text) = new.value().or_else(|| new.label())
                {
                    self.events
                        .push((new.role(), text, new.live(), new.label_comes_from_value()));
                }
            }

            fn focus_moved(&mut self, _: Option<&ConsumerNode>, _: Option<&ConsumerNode>) {}
            fn node_removed(&mut self, _: &ConsumerNode) {}
        }

        struct Harness {
            builder: AccessibilityTreeBuilder,
            tracker: LiveAnnouncementTracker,
            announcements: DesktopAnnouncements,
            consumer: ConsumerTree,
        }

        impl Harness {
            fn new(initial: &ViewTree) -> Self {
                let mut builder = AccessibilityTreeBuilder::new();
                let mut tracker = LiveAnnouncementTracker::default();
                let announcements = DesktopAnnouncements::default();
                let staged = build_tree_update_with_live(
                    &mut builder,
                    &tracker,
                    &announcements,
                    initial,
                    None,
                );
                assert_well_formed(&staged.update);
                tracker.commit(staged.live_snapshot);
                let announcements = staged.announcements;
                let consumer = ConsumerTree::new(staged.update, true);
                Self {
                    builder,
                    tracker,
                    announcements,
                    consumer,
                }
            }

            fn stage_discarded(&mut self, tree: &ViewTree) {
                self.builder.clear();
                let staged = build_tree_update_with_live(
                    &mut self.builder,
                    &self.tracker,
                    &self.announcements,
                    tree,
                    None,
                );
                assert_well_formed(&staged.update);
            }

            fn step(
                &mut self,
                tree: &ViewTree,
            ) -> Vec<(accesskit::Role, String, accesskit::Live, bool)> {
                self.builder.clear();
                let staged = build_tree_update_with_live(
                    &mut self.builder,
                    &self.tracker,
                    &self.announcements,
                    tree,
                    None,
                );
                assert_well_formed(&staged.update);
                self.tracker.commit(staged.live_snapshot);
                self.announcements = staged.announcements;
                let mut recorder = LiveRecorder::default();
                self.consumer
                    .update_and_process_changes(staged.update, &mut recorder);
                recorder.events
            }
        }

        // Frame 1: initial baseline tree with a resting badge.
        let frame1 = make_view_tree(
            View::new().key("app").child(
                View::new()
                    .key("badge")
                    .role(Role::Status)
                    .label("0")
                    .live(Live::Polite),
            ),
            400.0,
            300.0,
        );
        let mut h = Harness::new(&frame1);

        // Frame 2: polite toast arrives with an Undo button child.
        let toast_tree = make_view_tree(
            View::new()
                .key("app")
                .child(
                    View::new()
                        .key("badge")
                        .role(Role::Status)
                        .label("0")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("toast-0")
                        .role(Role::Status)
                        .label("File saved")
                        .live(Live::Polite)
                        .child(View::new().text("File saved"))
                        .child(View::new().key("undo").role(Role::Button).label("Undo")),
                ),
            400.0,
            300.0,
        );
        // Simulate a discarded frame first: stage without committing, then step normally.
        h.stage_discarded(&toast_tree);
        let events = h.step(&toast_tree);
        assert_eq!(
            events,
            vec![(
                accesskit::Role::Label,
                "File saved".to_owned(),
                accesskit::Live::Polite,
                true,
            )],
            "exact single Role::Label announcement with label_comes_from_value() == true"
        );
        // The toast node keeps Role::Status and has no value (never exposes ValuePattern on Windows).
        let toast_node = h
            .consumer
            .state()
            .node_by_tree_local_id(node_id_for_key(None, "toast-0"), TreeId::ROOT)
            .expect("toast published");
        assert_eq!(toast_node.role(), accesskit::Role::Status);
        assert_eq!(toast_node.value(), None);
        assert_eq!(toast_node.live(), accesskit::Live::Off);

        // Frame 3: unchanged frame (e.g. toast slide animation) emits nothing.
        assert!(h.step(&toast_tree).is_empty());

        // Frame 4: assertive validation error appears alongside the polite toast.
        let error_tree = make_view_tree(
            View::new()
                .key("app")
                .child(
                    View::new()
                        .key("toast-0")
                        .role(Role::Status)
                        .label("File saved")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("email::validation")
                        .role(Role::Alert)
                        .label("This field is required")
                        .live(Live::Assertive),
                ),
            400.0,
            300.0,
        );
        let events = h.step(&error_tree);
        assert_eq!(
            events,
            vec![(
                accesskit::Role::Label,
                "This field is required".to_owned(),
                accesskit::Live::Assertive,
                true,
            )]
        );
        // Polite announcement node stays alive beside the new assertive one.
        assert_eq!(h.announcements.polite.len(), 1);
        assert_eq!(h.announcements.assertive.len(), 1);

        // Frame 5: validation error hides when fixed -> silent.
        let cleared_tree = make_view_tree(
            View::new()
                .key("app")
                .child(
                    View::new()
                        .key("toast-0")
                        .role(Role::Status)
                        .label("File saved")
                        .live(Live::Polite),
                )
                .child(
                    View::new()
                        .key("email::validation")
                        .role(Role::Alert)
                        .label("This field is required")
                        .live(Live::Assertive)
                        .a11y_hidden(true),
                ),
            400.0,
            300.0,
        );
        assert!(h.step(&cleared_tree).is_empty());

        // Frame 6: identical validation error reappears -> fresh NodeId triggers announcement again.
        let events = h.step(&error_tree);
        assert_eq!(
            events,
            vec![(
                accesskit::Role::Label,
                "This field is required".to_owned(),
                accesskit::Live::Assertive,
                true,
            )]
        );
    }

    #[test]
    fn accesskit_nodes_carry_resolved_text_direction_across_nested_overrides() {
        use crate::api::Direction;

        let root = View::new()
            .key("rtl_root")
            .direction(Direction::Rtl)
            .child(View::new().key("rtl_btn").role(Role::Button).label("שלח"))
            .child(
                View::new()
                    .key("ltr_island")
                    .direction(Direction::Ltr)
                    .child(View::new().key("ltr_btn").role(Role::Button).label("Send")),
            );
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(400.0, 200.0).unwrap();

        let mut builder = AccessibilityTreeBuilder::new();
        let staged = build_tree_update(&mut builder, &tree, None);
        let by_id: std::collections::HashMap<NodeId, &Node> = staged
            .update
            .nodes
            .iter()
            .map(|(id, node)| (*id, node))
            .collect();

        assert_eq!(
            by_id[&node_id_for_key(None, "rtl_root")].text_direction(),
            Some(accesskit::TextDirection::RightToLeft)
        );
        assert_eq!(
            by_id[&node_id_for_key(None, "rtl_btn")].text_direction(),
            Some(accesskit::TextDirection::RightToLeft)
        );
        assert_eq!(
            by_id[&node_id_for_key(None, "ltr_island")].text_direction(),
            Some(accesskit::TextDirection::LeftToRight)
        );
        assert_eq!(
            by_id[&node_id_for_key(None, "ltr_btn")].text_direction(),
            Some(accesskit::TextDirection::LeftToRight)
        );
    }

    #[test]
    fn duplicate_explicit_keys_produce_well_formed_accesskit_tree_update() {
        let mut root = View::new().key("app");
        for idx in 0..16 {
            root = root.child(
                View::new()
                    .key(format!("repo-runtime-chart-bar-{idx}"))
                    .role(Role::Button)
                    .label(format!("Bar {idx}")),
            );
        }
        // Also include intentional duplicate explicit keys across siblings and subtrees.
        root = root
            .child(View::new().key("dup").role(Role::Button).label("First dup"))
            .child(
                View::new()
                    .key("dup")
                    .role(Role::Button)
                    .label("Second dup"),
            )
            .child(
                View::new().key("nested").child(
                    View::new()
                        .key("dup")
                        .role(Role::Button)
                        .label("Nested dup"),
                ),
            );

        let tree = make_view_tree(root, 600.0, 400.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let staged = build_tree_update(&mut builder, &tree, None);
        assert_well_formed(&staged.update);

        // First dup keeps canonical id; all three dups are present and resolvable by ViewId.
        let dup_views: Vec<ViewId> = tree
            .root()
            .child_views()
            .iter()
            .filter(|v| v.get_key() == Some("dup"))
            .map(View::id)
            .collect();
        assert_eq!(dup_views.len(), 2);
        let id0 = builder.node_id(dup_views[0]).expect("first dup id");
        let id1 = builder.node_id(dup_views[1]).expect("second dup id");
        assert_eq!(id0, node_id_for_key(None, "dup"));
        assert_ne!(id0, id1);
    }

    #[test]
    fn explicit_keys_publish_author_id_and_scroll_containers_advertise_scroll_actions() {
        let root = View::new()
            .key("form-scroll")
            .role(Role::ScrollView)
            .on_scroll(|_| crate::api::EventResult::Consume)
            .child(
                View::new()
                    .key("submit-btn")
                    .role(Role::Button)
                    .label("Submit"),
            )
            .child(
                View::new()
                    .role(Role::StaticText)
                    .label("Auto-keyed caption"),
            );

        let tree = make_view_tree(root, 400.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let staged = build_tree_update(&mut builder, &tree, None);
        assert_well_formed(&staged.update);

        let by_id: std::collections::HashMap<NodeId, &Node> = staged
            .update
            .nodes
            .iter()
            .map(|(id, node)| (*id, node))
            .collect();

        let scroll_node = by_id[&node_id_for_key(None, "form-scroll")];
        assert_eq!(scroll_node.author_id(), Some("form-scroll"));
        assert!(scroll_node.supports_action(accesskit::Action::ScrollUp));
        assert!(scroll_node.supports_action(accesskit::Action::ScrollDown));
        assert!(scroll_node.supports_action(accesskit::Action::ScrollLeft));
        assert!(scroll_node.supports_action(accesskit::Action::ScrollRight));

        let submit_node = by_id[&node_id_for_key(None, "submit-btn")];
        assert_eq!(submit_node.author_id(), Some("submit-btn"));

        // Auto-keyed caption (`__...`) must not leak internal positional keys as author_id.
        let caption_view = tree
            .root()
            .child_views()
            .iter()
            .find(|v| v.a11y().label.as_deref() == Some("Auto-keyed caption"))
            .expect("caption view");
        let caption_id = builder.node_id(caption_view.id()).expect("caption id");
        assert_eq!(by_id[&caption_id].author_id(), None);
    }
}
