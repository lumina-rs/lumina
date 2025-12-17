//! Helper functions for building the layout tree.
//!
//! These are free functions to avoid borrow conflicts in ViewTree methods.

use std::collections::HashMap;

use taffy::NodeId;

use crate::api::text_content::TextOverflow;
use crate::api::{Dimension, View, ViewId};

use super::style_convert::convert_style_to_taffy;
use super::taffy_layout::Layout;

/// Recursively builds Taffy nodes from a View.
///
/// This is a free function to avoid borrow conflicts in ViewTree::build_layout_tree.
pub fn build_node_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
) -> NodeId {
    let taffy_style = convert_style_to_taffy(&view.style);

    let child_nodes: Vec<NodeId> = view
        .children
        .iter()
        .map(|child| build_node_recursive(child, layout, view_to_node))
        .collect();

    let node = if child_nodes.is_empty() {
        layout
            .create_node(taffy_style)
            .expect("failed to create layout node - this is a Lumina bug")
    } else {
        layout
            .create_node_with_children(taffy_style, &child_nodes)
            .expect("failed to create layout node with children - this is a Lumina bug")
    };

    view_to_node.insert(view.id(), node);
    node
}

/// Recursively builds Taffy nodes from a View, applying text measurements as intrinsic sizes.
///
/// This variant of `build_node_recursive` uses cached text measurements to set
/// minimum sizes for Views with text content.
pub fn build_node_with_text_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
) -> NodeId {
    let mut taffy_style = convert_style_to_taffy(&view.style);

    // If this view has measured text content, use it to set min_size
    if let Some(&(text_width, text_height)) = text_measurements.get(&view.id()) {
        // Add padding to text dimensions for proper sizing
        let padding_h = view.style.padding[1] + view.style.padding[3]; // right + left
        let padding_v = view.style.padding[0] + view.style.padding[2]; // top + bottom

        // Set min_size based on text content + padding
        // Only set if the style doesn't already have explicit min dimensions
        if matches!(view.style.min_width, Dimension::Auto) {
            taffy_style.min_size.width = taffy::Dimension::length(text_width + padding_h);
        }
        if matches!(view.style.min_height, Dimension::Auto) {
            taffy_style.min_size.height = taffy::Dimension::length(text_height + padding_v);
        }
    }

    let child_nodes: Vec<NodeId> = view
        .children
        .iter()
        .map(|child| build_node_with_text_recursive(child, layout, view_to_node, text_measurements))
        .collect();

    let node = if child_nodes.is_empty() {
        layout
            .create_node(taffy_style)
            .expect("failed to create layout node - this is a Lumina bug")
    } else {
        layout
            .create_node_with_children(taffy_style, &child_nodes)
            .expect("failed to create layout node with children - this is a Lumina bug")
    };

    view_to_node.insert(view.id(), node);
    node
}

/// Collects text measurement info from the view tree.
///
/// Returns a vector of (ViewId, text, font_size, line_height, max_width) tuples
/// for all views with non-empty text content.
pub fn collect_text_info_recursive(view: &View) -> Vec<(ViewId, String, f32, f32, Option<f32>)> {
    let mut result = Vec::new();

    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        // Determine max_width based on overflow mode
        let max_width = match tc.overflow {
            TextOverflow::Wrap { .. } => None, // Will be determined during layout
            _ => None, // Single line for Clip/Ellipsis
        };

        result.push((view.id(), tc.text.clone(), tc.font_size, tc.line_height, max_width));
    }

    // Recurse into children
    for child in &view.children {
        result.extend(collect_text_info_recursive(child));
    }

    result
}
