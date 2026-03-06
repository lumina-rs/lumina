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

use accesskit::{ActionRequest, Node, NodeId, Tree, TreeUpdate};
use std::sync::{Arc, Mutex};

use crate::a11y::tree::{build_node, AccessibilityTreeBuilder};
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
struct LuminaActionHandler {
    queue: Arc<Mutex<Vec<ActionRequest>>>,
}

impl accesskit::ActionHandler for LuminaActionHandler {
    fn do_action(&mut self, request: ActionRequest) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(request);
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
        window: &winit::window::Window,
    ) -> Self {
        let pending_actions = Arc::new(Mutex::new(Vec::new()));

        let adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            window,
            LuminaActivationHandler,
            LuminaActionHandler {
                queue: Arc::clone(&pending_actions),
            },
            LuminaDeactivationHandler,
        );

        Self {
            adapter,
            tree_builder: AccessibilityTreeBuilder::new(),
            pending_actions,
            dirty: true,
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
        if !self.dirty {
            return;
        }
        self.dirty = false;

        let builder = &mut self.tree_builder;
        let root = tree.root();

        self.adapter.update_if_active(|| {
            builder.clear();
            build_tree_update(builder, root, focused_view_id)
        });
    }

    /// Drains and returns pending action requests from assistive technology.
    pub fn drain_actions(&mut self) -> Vec<ActionRequest> {
        self.pending_actions
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
}

/// Builds a full [`TreeUpdate`] by walking the view tree.
fn build_tree_update(
    builder: &mut AccessibilityTreeBuilder,
    root: &View,
    focused_view_id: Option<ViewId>,
) -> TreeUpdate {
    let mut nodes = Vec::new();
    build_nodes_recursive(builder, root, &mut nodes);

    let root_node_id = builder.get_or_create_node_id(root.id());

    let focus = focused_view_id
        .map(|id| builder.get_or_create_node_id(id))
        .unwrap_or(root_node_id);

    TreeUpdate {
        nodes,
        tree: Some(Tree::new(root_node_id)),
        focus,
    }
}

/// Recursively builds AccessKit nodes from the view tree.
fn build_nodes_recursive(
    builder: &mut AccessibilityTreeBuilder,
    view: &View,
    nodes: &mut Vec<(NodeId, Node)>,
) {
    let node_id = builder.get_or_create_node_id(view.id());

    let child_ids: Vec<NodeId> = view
        .child_views()
        .iter()
        .filter(|c| !c.a11y().hidden)
        .map(|c| builder.get_or_create_node_id(c.id()))
        .collect();

    let node = build_node(view.a11y(), child_ids);
    nodes.push((node_id, node));

    for child in view.child_views() {
        if !child.a11y().hidden {
            build_nodes_recursive(builder, child, nodes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::a11y::node::Role;

    fn make_view() -> View {
        View::new()
            .label("Root")
            .role(Role::Main)
            .child(
                View::new()
                    .label("Button 1")
                    .role(Role::Button)
                    .key("btn1"),
            )
            .child(
                View::new()
                    .label("Button 2")
                    .role(Role::Button)
                    .key("btn2"),
            )
    }

    #[test]
    fn tree_update_node_count() {
        let root = make_view();
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);
        // Root + 2 children = 3 nodes
        assert_eq!(update.nodes.len(), 3);
    }

    #[test]
    fn tree_update_has_root() {
        let root = make_view();
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);
        assert!(update.tree.is_some());
        let tree = update.tree.unwrap();
        let root_id = builder.get_or_create_node_id(root.id());
        assert_eq!(tree.root, root_id);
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

        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);
        // Root + 1 visible child = 2 nodes (hidden child excluded)
        assert_eq!(update.nodes.len(), 2);
    }

    #[test]
    fn focus_set_correctly() {
        let root = make_view();
        let btn1_id = root.child_views()[0].id();
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, Some(btn1_id));
        let expected_focus = builder.get_or_create_node_id(btn1_id);
        assert_eq!(update.focus, expected_focus);
    }

    #[test]
    fn focus_defaults_to_root() {
        let root = make_view();
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);
        let root_id = builder.get_or_create_node_id(root.id());
        assert_eq!(update.focus, root_id);
    }

    #[test]
    fn parent_child_relationships() {
        let root = make_view();
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);

        // First node should be root, with 2 children
        let (_, root_node) = &update.nodes[0];
        assert_eq!(root_node.children().len(), 2);
    }

    #[test]
    fn empty_tree_produces_valid_update() {
        let root = View::new().label("Empty");
        let mut builder = AccessibilityTreeBuilder::new();
        let update = build_tree_update(&mut builder, &root, None);
        assert_eq!(update.nodes.len(), 1);
        assert!(update.tree.is_some());
    }
}
