//! Taffy layout engine wrapper.
//!
//! This module provides a thin wrapper around the Taffy layout engine,
//! managing the layout tree and computation.

use taffy::prelude::*;

use super::LayoutError;

/// Context attached to layout nodes that need custom measurement.
///
/// Used for text nodes with wrapping enabled, where the size depends
/// on the available width determined during layout.
#[derive(Clone, Debug)]
pub enum NodeContext {
    /// A text node that needs measurement during layout.
    Text {
        /// The text content to measure.
        text: String,
        /// Font size in logical pixels.
        font_size: f32,
        /// Line height in logical pixels.
        line_height: f32,
        /// Whether text should wrap.
        wrap: bool,
        /// Font weight (100–900), or `None` for default (400).
        font_weight: Option<u16>,
        /// Font family name, or `None` for system default.
        font_family: Option<String>,
    },
}

/// Layout context that manages the Taffy layout tree.
pub struct Layout {
    taffy: TaffyTree<NodeContext>,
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

    /// Creates a new layout node with context for custom measurement.
    ///
    /// Nodes created with context will have their measure function called
    /// during layout to determine their size based on available space.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node_with_context(
        &mut self,
        style: Style,
        context: NodeContext,
    ) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.new_leaf_with_context(style, context)?)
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
        // Detach children from their old parents first.
        // taffy's new_with_children sets the child's parent reference but
        // does NOT remove the child from its old parent's children list.
        // This leaves stale entries that cause panics if the old parent is
        // later removed (remove() iterates children and accesses the slotmap).
        for &child in children {
            if let Some(old_parent) = self.taffy.parent(child) {
                let _ = self.taffy.remove_child(old_parent, child);
            }
        }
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

    /// Computes layout with a custom measure function for text nodes.
    ///
    /// The measure function is called for nodes with [`NodeContext`] to determine
    /// their size based on the available space. This enables text wrapping.
    ///
    /// # Arguments
    ///
    /// * `root` - The root node of the layout tree
    /// * `available_space` - The available space for layout
    /// * `measure` - Function that measures text given available width
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::ComputationFailed`] if layout computation failed.
    pub fn compute_with_measure<F>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        mut measure: F,
    ) -> Result<(), LayoutError>
    where
        F: FnMut(&str, f32, f32, Option<f32>, Option<u16>, Option<&str>) -> (f32, f32),
    {
        self.taffy.compute_layout_with_measure(
            root,
            available_space,
            |known_dimensions, available_space, _node_id, node_context, _style| {
                let Some(NodeContext::Text {
                    text,
                    font_size,
                    line_height,
                    wrap,
                    font_weight,
                    font_family,
                }) = node_context
                else {
                    // No context or non-text node - return zero size
                    return Size {
                        width: 0.0,
                        height: 0.0,
                    };
                };

                // Determine max width for text measurement
                let max_width = if *wrap {
                    // For wrapping text, use available width
                    match available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        AvailableSpace::MinContent => Some(0.0),
                        AvailableSpace::MaxContent => None,
                    }
                } else {
                    None
                };

                let fw = *font_weight;
                let ff = font_family.as_deref();

                // Use known dimensions if already computed
                let width = known_dimensions.width.unwrap_or_else(|| {
                    let (w, _) = measure(text, *font_size, *line_height, max_width, fw, ff);
                    w
                });
                let height = known_dimensions.height.unwrap_or_else(|| {
                    let (_, h) = measure(text, *font_size, *line_height, max_width, fw, ff);
                    h
                });

                Size { width, height }
            },
        )?;
        Ok(())
    }

    /// Returns the parent of a node, or `None` if it has no parent.
    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
        self.taffy.parent(node)
    }

    /// Removes a node from the Taffy tree, freeing its memory.
    ///
    /// The node must not have a parent (or it must have been detached first).
    /// This is used during keyed reuse to clean up nodes whose keys are no
    /// longer present in the new tree.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be removed.
    pub fn remove_node(&mut self, node: NodeId) -> Result<NodeId, LayoutError> {
        Ok(self.taffy.remove(node)?)
    }

    /// Sets the children of an existing node, replacing any previous children.
    ///
    /// This handles reparenting automatically — Taffy internally detaches
    /// nodes from their old parent.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the children could not be set.
    pub fn set_children(&mut self, parent: NodeId, children: &[NodeId]) -> Result<(), LayoutError> {
        self.taffy.set_children(parent, children)?;
        Ok(())
    }

    /// Returns the style of an existing node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub fn style(&self, node: NodeId) -> Result<&Style, LayoutError> {
        self.taffy
            .style(node)
            .map_err(|_| LayoutError::NodeNotFound(node))
    }

    /// Sets the context of an existing node (e.g., for wrapping text).
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the context could not be set.
    pub fn set_node_context(
        &mut self,
        node: NodeId,
        context: Option<NodeContext>,
    ) -> Result<(), LayoutError> {
        self.taffy.set_node_context(node, context)?;
        Ok(())
    }

    /// Returns the total number of nodes in the Taffy tree.
    pub fn total_node_count(&self) -> usize {
        self.taffy.total_node_count()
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
    pub fn taffy_mut(&mut self) -> &mut TaffyTree<NodeContext> {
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
        let node = layout
            .create_node(Style {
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
        let node = layout
            .create_node(Style {
                size: Size {
                    width: Dimension::length(100.0),
                    height: Dimension::length(50.0),
                },
                ..Default::default()
            })
            .unwrap();
        layout
            .compute(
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
