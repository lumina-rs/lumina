//! Layout engine integration.
//!
//! Wraps the Taffy layout engine to provide Flexbox and Grid layout
//! capabilities for the view hierarchy.

use std::collections::HashMap;

use taffy::prelude::*;

use crate::api::{AlignItems, Dimension, FlexDirection, JustifyContent, View, ViewId};
use crate::backend::buffers::QuadInstance;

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
            self.layout.create_node(taffy_style)
        } else {
            self.layout
                .create_node_with_children(taffy_style, &child_nodes)
        };

        self.view_to_node.insert(view.id(), node);
        node
    }

    /// Computes the layout for the given available space.
    pub fn compute_layout(&mut self, width: f32, height: f32) {
        if let Some(root) = self.root_node {
            self.layout.compute(
                root,
                Size {
                    width: AvailableSpace::Definite(width),
                    height: AvailableSpace::Definite(height),
                },
            );
        }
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

        let layout = self.layout.get_layout(node);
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
