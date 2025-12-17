//! Taffy layout engine wrapper.
//!
//! This module provides a thin wrapper around the Taffy layout engine,
//! managing the layout tree and computation.

use taffy::prelude::*;

use super::LayoutError;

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
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node(&mut self, style: Style) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.new_leaf(style)?)
    }

    /// Creates a new layout node with children.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node_with_children(
        &mut self,
        style: Style,
        children: &[NodeId],
    ) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.new_with_children(style, children)?)
    }

    /// Updates the style of an existing node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the style could not be set
    /// (e.g., if the node doesn't exist).
    pub fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), LayoutError> {
        self.taffy.set_style(node, style)?;
        Ok(())
    }

    /// Computes the layout for a tree starting at the given root.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the layout computation failed.
    pub fn compute(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
    ) -> Result<(), LayoutError> {
        self.taffy.compute_layout(root, available_space)?;
        Ok(())
    }

    /// Returns the computed layout for a node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub fn get_layout(&self, node: NodeId) -> Result<&taffy::Layout, LayoutError> {
        self.taffy
            .layout(node)
            .map_err(|_| LayoutError::NodeNotFound(node))
    }

    /// Returns a mutable reference to the underlying TaffyTree.
    pub fn taffy_mut(&mut self) -> &mut TaffyTree {
        &mut self.taffy
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_create_node_succeeds() {
        let mut layout = Layout::new();
        let style = Style::default();
        let result = layout.create_node(style);
        assert!(result.is_ok());
    }

    #[test]
    fn layout_create_node_with_children_succeeds() {
        let mut layout = Layout::new();
        let child = layout.create_node(Style::default()).unwrap();
        let result = layout.create_node_with_children(Style::default(), &[child]);
        assert!(result.is_ok());
    }

    #[test]
    fn layout_set_style_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style::default()).unwrap();
        let result = layout.set_style(node, Style::default());
        assert!(result.is_ok());
    }

    #[test]
    fn layout_compute_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style {
            size: Size {
                width: Dimension::length(100.0),
                height: Dimension::length(100.0),
            },
            ..Default::default()
        })
        .unwrap();
        let result = layout.compute(
            node,
            Size {
                width: AvailableSpace::Definite(800.0),
                height: AvailableSpace::Definite(600.0),
            },
        );
        assert!(result.is_ok());
    }

    #[test]
    fn layout_get_layout_succeeds() {
        let mut layout = Layout::new();
        let node = layout.create_node(Style {
            size: Size {
                width: Dimension::length(100.0),
                height: Dimension::length(50.0),
            },
            ..Default::default()
        })
        .unwrap();
        layout.compute(
            node,
            Size {
                width: AvailableSpace::Definite(800.0),
                height: AvailableSpace::Definite(600.0),
            },
        )
        .unwrap();

        let result = layout.get_layout(node);
        assert!(result.is_ok());
        let computed = result.unwrap();
        assert_eq!(computed.size.width, 100.0);
        assert_eq!(computed.size.height, 50.0);
    }

    #[test]
    fn layout_error_display() {
        let error = LayoutError::ComputationFailed("test error".to_string());
        assert_eq!(error.to_string(), "Layout computation failed: test error");
    }
}
