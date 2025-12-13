//! Layout engine integration.
//!
//! Wraps the Taffy layout engine to provide Flexbox and Grid layout
//! capabilities for the view hierarchy.

use std::collections::HashMap;

use taffy::prelude::*;

use crate::api::{AlignItems, Dimension, FlexDirection, JustifyContent, View, ViewId};
use crate::backend::buffers::QuadInstance;

/// Errors that can occur during layout operations.
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    /// Failed to create a layout node.
    #[error("Failed to create layout node: {0}")]
    NodeCreation(#[from] taffy::TaffyError),

    /// The specified node was not found in the layout tree.
    #[error("Node not found in layout tree: {0:?}")]
    NodeNotFound(NodeId),

    /// Layout computation failed.
    #[error("Layout computation failed: {0}")]
    ComputationFailed(String),
}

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

/// A tree of views with computed layout.
///
/// ViewTree manages the synchronization between the View hierarchy and
/// the Taffy layout engine, providing methods to compute layout and
/// generate render instances.
pub struct ViewTree {
    /// The root view
    root: View,
    /// Taffy layout engine
    layout: Layout,
    /// Mapping from ViewId to Taffy NodeId
    view_to_node: HashMap<ViewId, NodeId>,
    /// Root node ID
    root_node: Option<NodeId>,
}

impl ViewTree {
    /// Creates a new ViewTree with the given root view.
    pub fn new(root: View) -> Self {
        let mut tree = Self {
            root,
            layout: Layout::new(),
            view_to_node: HashMap::new(),
            root_node: None,
        };
        tree.build_layout_tree();
        tree
    }

    /// Rebuilds the layout tree from the view hierarchy.
    fn build_layout_tree(&mut self) {
        self.view_to_node.clear();
        self.root_node = Some(self.build_node(&self.root.clone()));
    }

    /// Recursively builds Taffy nodes from a View.
    fn build_node(&mut self, view: &View) -> NodeId {
        let taffy_style = convert_style_to_taffy(&view.style);

        let child_nodes: Vec<NodeId> = view
            .children
            .iter()
            .map(|child| self.build_node(child))
            .collect();

        let node = if child_nodes.is_empty() {
            self.layout
                .create_node(taffy_style)
                .expect("failed to create layout node - this is a Lumina bug")
        } else {
            self.layout
                .create_node_with_children(taffy_style, &child_nodes)
                .expect("failed to create layout node with children - this is a Lumina bug")
        };

        self.view_to_node.insert(view.id(), node);
        node
    }

    /// Computes the layout for the given available space.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if layout computation fails.
    pub fn compute_layout(&mut self, width: f32, height: f32) -> Result<(), LayoutError> {
        if let Some(root) = self.root_node {
            self.layout.compute(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
            )?;
        }
        Ok(())
    }

    /// Generates QuadInstances for rendering the view tree.
    ///
    /// Returns a vector of QuadInstances positioned according to the computed layout.
    pub fn generate_quads(&self) -> Vec<QuadInstance> {
        let mut quads = Vec::new();
        if self.root_node.is_some() {
            self.generate_quads_recursive(&self.root, 0.0, 0.0, &mut quads);
        }
        quads
    }

    /// Recursively generates quads for a view and its children.
    fn generate_quads_recursive(
        &self,
        view: &View,
        parent_x: f32,
        parent_y: f32,
        quads: &mut Vec<QuadInstance>,
    ) {
        let Some(&node) = self.view_to_node.get(&view.id()) else {
            return;
        };

        let Ok(layout) = self.layout.get_layout(node) else {
            return;
        };
        let x = parent_x + layout.location.x;
        let y = parent_y + layout.location.y;
        let width = layout.size.width;
        let height = layout.size.height;

        // Only generate a quad if the view has a visible background
        let style = &view.style;
        if style.background.a > 0.0 || style.border_width > 0.0 || style.shadow_softness > 0.0 {
            quads.push(QuadInstance {
                position: [x, y],
                size: [width, height],
                color: [style.background.r, style.background.g, style.background.b, style.background.a],
                radii: style.corner_radii,
                border_width: style.border_width,
                border_color: [
                    style.border_color.r,
                    style.border_color.g,
                    style.border_color.b,
                    style.border_color.a,
                ],
                shadow_softness: style.shadow_softness,
                shadow_color: [
                    style.shadow_color.r,
                    style.shadow_color.g,
                    style.shadow_color.b,
                    style.shadow_color.a,
                ],
                shadow_offset: style.shadow_offset,
                transform_style: [style.skew_x, style.rotation, style.texture_mix, style.distortion],
                texture_params: [
                    style.texture.0 as f32,
                    style.texture_scale[0],
                    style.texture_scale[1],
                    0.0,
                ],
                gradient_start: [0.0, 0.0, 0.0, 0.0],
                gradient_end: [0.0, 0.0, 0.0, 0.0],
                gradient_params: [0.0, 0.0, 0.0, 0.0],
            });
        }

        // Recurse into children
        for child in &view.children {
            self.generate_quads_recursive(child, x, y, quads);
        }
    }

    /// Returns a reference to the root view.
    pub fn root(&self) -> &View {
        &self.root
    }

    /// Updates the root view and rebuilds the layout tree.
    pub fn set_root(&mut self, root: View) {
        self.root = root;
        self.build_layout_tree();
    }
}

/// Converts a Lumina Style to a Taffy Style.
fn convert_style_to_taffy(style: &crate::api::Style) -> Style {
    Style {
        display: Display::Flex,
        size: Size {
            width: convert_dimension(style.width),
            height: convert_dimension(style.height),
        },
        min_size: Size {
            width: convert_dimension(style.min_width),
            height: convert_dimension(style.min_height),
        },
        max_size: Size {
            width: convert_dimension(style.max_width),
            height: convert_dimension(style.max_height),
        },
        flex_direction: convert_flex_direction(style.flex_direction),
        justify_content: Some(convert_justify_content(style.justify_content)),
        align_items: Some(convert_align_items(style.align_items)),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        gap: Size {
            width: LengthPercentage::length(style.gap),
            height: LengthPercentage::length(style.gap),
        },
        padding: Rect {
            top: LengthPercentage::length(style.padding[0]),
            right: LengthPercentage::length(style.padding[1]),
            bottom: LengthPercentage::length(style.padding[2]),
            left: LengthPercentage::length(style.padding[3]),
        },
        margin: Rect {
            top: LengthPercentageAuto::length(style.margin[0]),
            right: LengthPercentageAuto::length(style.margin[1]),
            bottom: LengthPercentageAuto::length(style.margin[2]),
            left: LengthPercentageAuto::length(style.margin[3]),
        },
        ..Default::default()
    }
}

fn convert_dimension(dim: Dimension) -> taffy::Dimension {
    match dim {
        Dimension::Auto => taffy::Dimension::auto(),
        Dimension::Px(px) => taffy::Dimension::length(px),
        Dimension::Percent(p) => taffy::Dimension::percent(p / 100.0),
    }
}

fn convert_flex_direction(dir: FlexDirection) -> taffy::FlexDirection {
    match dir {
        FlexDirection::Row => taffy::FlexDirection::Row,
        FlexDirection::Column => taffy::FlexDirection::Column,
        FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
        FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
    }
}

fn convert_justify_content(jc: JustifyContent) -> taffy::JustifyContent {
    match jc {
        JustifyContent::Start => taffy::JustifyContent::Start,
        JustifyContent::End => taffy::JustifyContent::End,
        JustifyContent::Center => taffy::JustifyContent::Center,
        JustifyContent::SpaceBetween => taffy::JustifyContent::SpaceBetween,
        JustifyContent::SpaceAround => taffy::JustifyContent::SpaceAround,
        JustifyContent::SpaceEvenly => taffy::JustifyContent::SpaceEvenly,
    }
}

fn convert_align_items(ai: AlignItems) -> taffy::AlignItems {
    match ai {
        AlignItems::Stretch => taffy::AlignItems::Stretch,
        AlignItems::Start => taffy::AlignItems::Start,
        AlignItems::End => taffy::AlignItems::End,
        AlignItems::Center => taffy::AlignItems::Center,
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
        let child1 = layout.create_node(Style::default()).unwrap();
        let child2 = layout.create_node(Style::default()).unwrap();
        let parent = layout.create_node_with_children(Style::default(), &[child1, child2]);
        assert!(parent.is_ok());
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
        let node = layout.create_node(Style::default()).unwrap();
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
        let node = layout.create_node(Style::default()).unwrap();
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
    }

    #[test]
    fn layout_error_display() {
        let error = LayoutError::NodeNotFound(NodeId::new(42));
        let msg = format!("{}", error);
        assert!(msg.contains("Node not found"));
    }

    #[test]
    fn view_tree_compute_layout_succeeds() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        let result = tree.compute_layout(800.0, 600.0);
        assert!(result.is_ok());
    }

    #[test]
    fn view_tree_generate_quads_empty_view() {
        let view = View::new();
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        // Empty view with no background should generate no quads
        assert!(quads.is_empty());
    }

    #[test]
    fn view_tree_generate_quads_with_background() {
        use crate::api::Color;

        let view = View::new().with_style(|mut s| {
            s.background = Color::from_rgba(1.0, 0.0, 0.0, 1.0);
            s.width = Dimension::Px(100.0);
            s.height = Dimension::Px(100.0);
            s
        });
        let mut tree = ViewTree::new(view);
        tree.compute_layout(800.0, 600.0).unwrap();
        let quads = tree.generate_quads();
        // View with visible background should generate a quad
        assert_eq!(quads.len(), 1);
    }
}
