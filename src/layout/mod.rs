//! Layout engine integration.
//!
//! Wraps the Taffy layout engine to provide Flexbox and Grid layout
//! capabilities for the view hierarchy.

use taffy::prelude::*;

/// Layout context that manages the Taffy layout tree.
pub struct Layout {
    taffy: TaffyTree,
}

impl Layout {
    /// Creates a new layout context.
    pub fn new() -> Self {
        Self {
            taffy: TaffyTree::new(),
        }
    }

    /// Creates a new layout node with the given style.
    pub fn create_node(&mut self, style: Style) -> NodeId {
        self.taffy.new_leaf(style).expect("failed to create node")
    }

    /// Creates a new layout node with children.
    pub fn create_node_with_children(&mut self, style: Style, children: &[NodeId]) -> NodeId {
        self.taffy
            .new_with_children(style, children)
            .expect("failed to create node with children")
    }

    /// Updates the style of an existing node.
    pub fn set_style(&mut self, node: NodeId, style: Style) {
        self.taffy
            .set_style(node, style)
            .expect("failed to set style");
    }

    /// Computes the layout for a tree starting at the given root.
    pub fn compute(&mut self, root: NodeId, available_space: Size<AvailableSpace>) {
        self.taffy
            .compute_layout(root, available_space)
            .expect("failed to compute layout");
    }

    /// Returns the computed layout for a node.
    pub fn get_layout(&self, node: NodeId) -> &taffy::Layout {
        self.taffy.layout(node).expect("node not found")
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}
