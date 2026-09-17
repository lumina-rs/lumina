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

use accesskit::{ActionRequest, Node, NodeId, Tree, TreeId, TreeUpdate};
use std::sync::{Arc, Mutex, Weak};

use crate::a11y::tree::{
    AccessibilityAction, AccessibilityTreeBuilder, advertise_actions, build_node,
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
    /// The view tree's rebuild counter when the tree was last sent. A rebuild
    /// the app makes on its own (a timer, data arriving) changes what the
    /// screen reader should see without any input event to mark it dirty.
    sent_rebuild: Option<u64>,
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
    /// # Panics
    ///
    /// Panics if the window is already visible (AccessKit requirement).
    pub fn new(
        event_loop: &winit::event_loop::ActiveEventLoop,
        window: &Arc<winit::window::Window>,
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

        Self {
            adapter,
            tree_builder: AccessibilityTreeBuilder::new(),
            pending_actions,
            dirty: true,
            sent_rebuild: None,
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

    /// Pushes the current accessibility tree to the OS if active and dirty.
    pub fn update(&mut self, tree: &ViewTree, focused_view_id: Option<ViewId>) {
        if !self.dirty && self.sent_rebuild == Some(tree.rebuild_counter()) {
            return;
        }
        self.dirty = false;
        self.sent_rebuild = Some(tree.rebuild_counter());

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

/// Builds a full [`TreeUpdate`] by walking the view tree.
///
/// Element bounds are computed from the layout and set on each node so that
/// assistive technology (VoiceOver, NVDA, Orca) can draw focus highlights.
fn build_tree_update(
    builder: &mut AccessibilityTreeBuilder,
    tree: &ViewTree,
    focused_view_id: Option<ViewId>,
) -> TreeUpdate {
    let mut nodes = Vec::new();
    let root = tree.root();
    build_nodes_recursive(builder, tree, root, 0.0, 0.0, &mut nodes);

    let root_node_id = builder.get_or_create_node_id(root);

    let focus = focused_view_id
        .and_then(|id| builder.node_id(id))
        .unwrap_or(root_node_id);

    TreeUpdate {
        nodes,
        tree: Some(Tree::new(root_node_id)),
        tree_id: TreeId::ROOT,
        focus,
    }
}

/// Recursively builds AccessKit nodes from the view tree, computing bounds
/// from the layout engine as it traverses.
///
/// `parent_x` and `parent_y` accumulate ancestor positions so each node's
/// bounds are in window-local coordinates (matching the coordinate space
/// used by hit testing and rendering).
fn build_nodes_recursive(
    builder: &mut AccessibilityTreeBuilder,
    tree: &ViewTree,
    view: &View,
    parent_x: f32,
    parent_y: f32,
    nodes: &mut Vec<(NodeId, Node)>,
) {
    let node_id = builder.get_or_create_node_id(view);

    let child_ids: Vec<NodeId> = view
        .child_views()
        .iter()
        .filter(|c| !c.a11y().hidden)
        .map(|c| builder.get_or_create_node_id(c))
        .collect();

    // Compute bounds from layout data. The position accumulates parent offsets
    // so we get window-local coordinates in a single O(N) pass.
    let layout_info = tree
        .get_node_for_view(view.id())
        .and_then(|taffy_node| tree.get_layout(taffy_node).ok())
        .map(|layout| {
            let x = parent_x + layout.location.x;
            let y = parent_y + layout.location.y;
            (x, y, layout.size.width, layout.size.height)
        });

    let scale_factor = tree.scale_factor() as f64;
    let bounds = layout_info.map(|(x, y, w, h)| crate::layout::Rect::new(x, y, w, h));
    let mut node = build_node(view.a11y(), child_ids, bounds.as_ref(), scale_factor);
    advertise_actions(&mut node, view, tree);
    nodes.push((node_id, node));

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
            build_nodes_recursive(builder, tree, child, child_x, child_y, nodes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::node::Role;
    use crate::api::Style;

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

    #[test]
    fn tree_update_node_count() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
        // Root + 2 children = 3 nodes
        assert_eq!(update.nodes.len(), 3);
    }

    #[test]
    fn tree_update_has_root() {
        let root = make_view();
        let root_id_before = root.id();
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
        assert!(update.tree.is_some());
        let ak_tree = update.tree.unwrap();
        let root_id = builder.node_id(root_id_before).expect("root node");
        assert_eq!(ak_tree.root, root_id);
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
        // Root + 1 visible child = 2 nodes (hidden child excluded)
        assert_eq!(update.nodes.len(), 2);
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
    fn focus_defaults_to_root() {
        let root = make_view();
        let root_id_before = root.id();
        let tree = make_view_tree(root, 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
        let root_id = builder.node_id(root_id_before).expect("root node");
        assert_eq!(update.focus, root_id);
    }

    #[test]
    fn parent_child_relationships() {
        let tree = make_view_tree(make_view(), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);

        // First node should be root, with 2 children
        let (_, root_node) = &update.nodes[0];
        assert_eq!(root_node.children().len(), 2);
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

    #[test]
    fn empty_tree_produces_valid_update() {
        let tree = make_view_tree(View::new().label("Empty"), 800.0, 600.0);
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &tree, None);
        assert_eq!(update.nodes.len(), 1);
        assert!(update.tree.is_some());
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

        // nodes[0] = root, nodes[1] = container, nodes[2] = button
        assert_eq!(update.nodes.len(), 3);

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

        // Only root + visible child
        assert_eq!(update.nodes.len(), 2);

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
}
