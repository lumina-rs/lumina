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

use accesskit::{ActionRequest, Node, NodeId, Role, Tree, TreeId, TreeUpdate};
use std::sync::{Arc, Mutex, Weak};

use crate::a11y::tree::{
    AccessibilityAction, AccessibilityTreeBuilder, WINDOW_NODE_ID, advertise_actions, build_node,
    node_id_for_key, published_attrs,
};
use crate::api::{View, ViewId};
use crate::layout::ViewTree;

/// Bridges Lumina's view tree to the OS accessibility system via AccessKit.
///
/// Created automatically by [`Renderer::from_arc_window`](crate::backend::Renderer::from_arc_window)
/// when the `a11y` feature is enabled and the window is created invisible.
pub struct AccessibilityBridge {
    adapter: accesskit_winit::Adapter,
    tree_builder: AccessibilityTreeBuilder,
    /// Pending action requests from assistive technology.
    pending_actions: Arc<Mutex<Vec<ActionRequest>>>,
    /// Whether the tree needs to be re-sent.
    dirty: bool,
    /// What was last sent, to tell whether it can have changed since.
    sent: Option<SentTrees>,
}

/// What the last update was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SentTrees {
    /// The main tree's rebuild counter. A rebuild the app makes on its own (a
    /// timer, data arriving) changes what the screen reader should see without
    /// any input event to mark it dirty.
    rebuild: u64,
    /// How many overlay layers were published. A resolver builds its layers'
    /// trees afresh every frame, so no counter tells whether their content
    /// changed; while any are published, every frame re-sends.
    layers: usize,
}

/// Whether the trees have to be sent again.
///
/// `scroll_moved` is [`ViewTree::scroll_offsets_changed`]: a scroll position
/// is read from the live offsets when published, and those move without an
/// input event — a fling, a spring, a reveal — so a frame that moved them
/// re-sends even though nothing marked the tree dirty. The flag is set by
/// whoever writes the offsets and cleared by scene generation, which runs
/// after the update.
fn needs_resend(dirty: bool, scroll_moved: bool, sent: Option<SentTrees>, now: SentTrees) -> bool {
    dirty || scroll_moved || sent != Some(now) || now.layers > 0
}

/// Activation handler that returns `None` — the first real tree is sent
/// via `update_if_active` on the next frame.
struct LuminaActivationHandler;

impl accesskit::ActivationHandler for LuminaActivationHandler {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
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

/// Deactivation handler — no-op for now.
struct LuminaDeactivationHandler;

impl accesskit::DeactivationHandler for LuminaDeactivationHandler {
    fn deactivate_accessibility(&mut self) {}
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

        let adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            window,
            LuminaActivationHandler,
            LuminaActionHandler {
                queue: Arc::clone(&pending_actions),
                window: Arc::downgrade(window),
            },
            LuminaDeactivationHandler,
        );

        let mut tree_builder = AccessibilityTreeBuilder::new();
        tree_builder.set_window_label(window_title);

        Self {
            adapter,
            tree_builder,
            pending_actions,
            dirty: true,
            sent: None,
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
        self.adapter.process_event(window, event);
    }

    /// Marks the accessibility tree as needing an update.
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Pushes the accessibility tree of `tree` and its reachable overlay
    /// layers to the OS, if a screen reader is listening and it can have
    /// changed. `focused_view_id` is the view to report focused, as
    /// [`ViewTree::accessibility_focus`] finds it.
    pub fn update(&mut self, tree: &ViewTree, focused_view_id: Option<ViewId>) {
        let now = SentTrees {
            rebuild: tree.rebuild_counter(),
            layers: tree
                .accessible_trees()
                .filter(|t| t.layer.is_some())
                .count(),
        };
        if !needs_resend(self.dirty, tree.scroll_offsets_changed(), self.sent, now) {
            return;
        }
        self.dirty = false;
        self.sent = Some(now);

        let builder = &mut self.tree_builder;

        self.adapter.update_if_active(|| {
            builder.clear();
            build_tree_update(builder, tree, focused_view_id)
        });
    }

    /// Drains pending action requests from assistive technology, resolved
    /// against `tree` (see [`AccessibilityTreeBuilder::resolve_action`]).
    /// Requests for nodes no longer present, or actions Lumina does not
    /// perform, are dropped.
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

/// Builds a full [`TreeUpdate`] by walking every tree assistive technology can
/// reach ([`ViewTree::accessible_trees`]).
///
/// Each tree hangs from one window node, in paint order: the main tree, then
/// its overlay layers from back to front. A layer is not a child of the view
/// that opened it — like a document's popups, it is laid out and painted above
/// the whole window. Element bounds come from the layout, in window space, so
/// assistive technology (VoiceOver, NVDA, Orca) can draw focus highlights.
fn build_tree_update(
    builder: &mut AccessibilityTreeBuilder,
    tree: &ViewTree,
    focused_view_id: Option<ViewId>,
) -> TreeUpdate {
    let mut sink = NodeSink::default();
    let mut tree_roots = Vec::new();
    for reachable in tree.accessible_trees() {
        let root = reachable.tree.root();
        tree_roots.push(builder.get_or_create_node_id(reachable.layer, root));
        build_nodes_recursive(
            builder,
            reachable.layer,
            reachable.tree,
            root,
            (0.0, 0.0),
            &mut sink,
        );
    }
    let mut nodes = sink.into_nodes();

    let mut window = Node::new(Role::Window);
    if let Some(label) = builder.window_label() {
        window.set_label(label.to_owned());
    }
    window.set_children(tree_roots);
    nodes.push((WINDOW_NODE_ID, window));

    let focus = focused_view_id
        .and_then(|id| builder.node_id(id))
        .unwrap_or(WINDOW_NODE_ID);

    TreeUpdate {
        nodes,
        tree: Some(Tree::new(WINDOW_NODE_ID)),
        tree_id: TreeId::ROOT,
        focus,
    }
}

/// Recursively builds AccessKit nodes from one tree — the main tree, or the
/// overlay layer keyed `layer` — computing bounds from the layout as it
/// traverses.
///
/// `parent_x` and `parent_y` accumulate ancestor positions in the tree's own
/// layout space; each node's bounds are then mapped to where the tree is
/// placed in the window (an overlay layer's transform), matching the
/// coordinate space of hit testing and rendering.
fn build_nodes_recursive(
    builder: &mut AccessibilityTreeBuilder,
    layer: Option<&str>,
    tree: &ViewTree,
    view: &View,
    parent_origin: (f32, f32),
    sink: &mut NodeSink,
) {
    let (parent_x, parent_y) = parent_origin;
    let node_id = builder.get_or_create_node_id(layer, view);

    let child_ids: Vec<NodeId> = view
        .child_views()
        .iter()
        .filter(|c| !c.a11y().hidden)
        .map(|c| builder.get_or_create_node_id(layer, c))
        .collect();

    // Compute bounds from layout data. The position accumulates parent offsets
    // so we get tree-local coordinates in a single O(N) pass.
    let layout_info = tree
        .get_node_for_view(view.id())
        .and_then(|taffy_node| tree.get_layout(taffy_node).ok())
        .map(|layout| {
            let x = parent_x + layout.location.x;
            let y = parent_y + layout.location.y;
            (x, y, layout.size.width, layout.size.height)
        });

    let scale_factor = tree.scale_factor() as f64;
    let bounds = layout_info.map(|(x, y, w, h)| {
        let (x0, y0) = tree.tree_to_window(x, y);
        let (x1, y1) = tree.tree_to_window(x + w, y + h);
        crate::layout::Rect::new(x0, y0, x1 - x0, y1 - y0)
    });
    let attrs = published_attrs(view);
    let mut node = build_node(&attrs, child_ids, bounds.as_ref(), scale_factor);
    if let Some(position) = scroll_position(tree, &attrs) {
        node.set_numeric_value(position);
    }
    advertise_actions(&mut node, view, tree);
    let caption = attrs
        .labelled_by
        .as_deref()
        .map(|key| node_id_for_key(layer, key));
    sink.push(node_id, node, caption);

    // Determine the origin for children, applying scroll offsets if present
    let (child_x, child_y) = if let Some((x, y, _, _)) = layout_info {
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
            (x + scroll_x, y + scroll_y)
        } else {
            (x, y)
        }
    } else {
        (parent_x, parent_y)
    };

    for child in view.child_views() {
        if !child.a11y().hidden {
            build_nodes_recursive(builder, layer, tree, child, (child_x, child_y), sink);
        }
    }
}

/// Where the view a control reports on currently stands, read from the tree's
/// live scroll offsets rather than from the build.
///
/// The offsets translate a node's children, so scrolling a page down the
/// content is a negative translation; a position is its negation. A key that
/// names nothing scrolling yields nothing, and the node keeps whatever number
/// its attributes gave it.
fn scroll_position(tree: &ViewTree, attrs: &crate::a11y::AccessibilityAttrs) -> Option<f64> {
    let source = attrs.scroll_position.as_ref()?;
    let id = tree.id_for_key(&source.key)?;
    let (x, y) = tree.get_scroll_offset_current(id)?;
    Some(match source.axis {
        crate::a11y::ScrollAxis::Horizontal => -x as f64,
        crate::a11y::ScrollAxis::Vertical => -y as f64,
    })
}

/// The nodes of an update as it is built, with the `labelled_by` relations
/// waiting on them.
///
/// A relation can only be published once the whole update is known: AccessKit's
/// consumer resolves every id a node is labelled by and panics on one that is
/// not in the tree, so a caption that is not published has to be dropped rather
/// than pointed at.
#[derive(Default)]
struct NodeSink {
    nodes: Vec<(NodeId, Node)>,
    /// Where the named node sits in `nodes`, and the caption's id.
    labelled_by: Vec<(usize, NodeId)>,
}

impl NodeSink {
    fn push(&mut self, id: NodeId, node: Node, labelled_by: Option<NodeId>) {
        if let Some(caption) = labelled_by {
            self.labelled_by.push((self.nodes.len(), caption));
        }
        self.nodes.push((id, node));
    }

    /// The nodes, with every relation whose caption is in the update applied
    /// and the rest dropped.
    ///
    /// Applying a relation also drops the node's own label: assistive
    /// technology takes a node's label first and never follows the relation
    /// (`write_label_direct`), so a widget's fallback name would shadow the
    /// caption. A relation that is dropped leaves the label, which is then
    /// the only name the control has.
    fn into_nodes(mut self) -> Vec<(NodeId, Node)> {
        let published: std::collections::HashSet<NodeId> =
            self.nodes.iter().map(|(id, _)| *id).collect();
        for (index, caption) in self.labelled_by {
            if !published.contains(&caption) {
                continue;
            }
            if let Some((_, node)) = self.nodes.get_mut(index) {
                node.set_labelled_by(vec![caption]);
                node.clear_label();
            }
        }
        self.nodes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::node::Role;
    use crate::api::Style;
    use crate::layout::{OverlayLayer, RenderTransform};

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
                .style(Style::new().padding_left(10.0).padding_top(5.0))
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);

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
        tree.set_overlay(layer("dialog").traps_focus(true));
        tree.set_overlay(layer("tooltip"));
        tree.compute_layout(400.0, 300.0).expect("layout");
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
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
        let tree = tree_with_layer(layer("dialog").traps_focus(true));
        let mut state = crate::layout::InteractionContext::new();
        state.set_focused(Some(std::borrow::Cow::Borrowed("save")));
        let focused = tree.accessibility_focus(&state);

        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, focused);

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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
        // Window + root + 1 visible child (hidden child excluded)
        assert_eq!(update.nodes.len(), 3);
    }

    #[test]
    fn focus_set_correctly() {
        let root = make_view();
        let btn1_id = root.child_views()[0].id();
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, Some(btn1_id));
        let expected_focus = builder.node_id(btn1_id).expect("button node");
        assert_eq!(update.focus, expected_focus);
    }

    #[test]
    fn focus_defaults_to_the_window() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
        assert_eq!(update.focus, WINDOW_NODE_ID);
    }

    #[test]
    fn parent_child_relationships() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);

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
                    .padding_top(10.0)
                    .padding_left(20.0),
            )
            .child(
                View::new()
                    .label("Container")
                    .role(Role::Group)
                    .style(
                        Style::new()
                            .width(400.0)
                            .height(300.0)
                            .padding_top(5.0)
                            .padding_left(15.0),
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
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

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
                    .padding_left(30.0)
                    .padding_top(20.0),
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
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);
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
        let update = build_tree_update(&mut builder, &tree, None);

        assert_eq!(window(&update).label(), Some("Image Viewer"));

        // A rebuild resets node identity, not what the window is called.
        builder.clear();
        let update = build_tree_update(&mut builder, &tree, None);
        assert_eq!(window(&update).label(), Some("Image Viewer"));
    }

    /// A window with no title publishes no name rather than an empty one.
    #[test]
    fn an_untitled_window_node_is_left_unnamed() {
        let tree = make_view_tree(View::new().key("app"), 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        builder.set_window_label("");
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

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
            let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

        let choice = published(&update, node_id_for_key(None, "choice"));
        assert!(choice.labelled_by().is_empty());
        assert_eq!(choice.label(), Some("Select"));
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

    /// Text on screen is text a reader can hear: a view that shows text and
    /// claims no role of its own is published as static text carrying it.
    #[test]
    fn a_view_that_only_shows_text_publishes_it() {
        let root = View::new()
            .key("app")
            .child(View::new().key("caption").text("Temperature"));
        let tree = make_view_tree(root, 400.0, 200.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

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
        let update = build_tree_update(&mut builder, &tree, None);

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
}
