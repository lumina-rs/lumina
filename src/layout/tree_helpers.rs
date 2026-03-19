//! Helper functions for building the layout tree.
//!
//! These are free functions to avoid borrow conflicts in ViewTree methods.

use std::collections::HashMap;

use taffy::NodeId;

use crate::api::text_content::TextOverflow;
use crate::api::{Dimension, View, ViewId};

use super::style_convert::convert_style_to_taffy;
use super::taffy_layout::{Layout, NodeContext};
use super::LayoutError;

/// Recursively builds Taffy nodes from a View.
///
/// This is a free function to avoid borrow conflicts in ViewTree::build_layout_tree.
///
/// # Errors
///
/// Returns [`LayoutError`] if node creation fails (e.g., capacity limits).
pub fn build_node_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
) -> Result<NodeId, LayoutError> {
    let taffy_style = convert_style_to_taffy(&view.style);

    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_recursive(child, layout, view_to_node)?);
    }

    let node = if child_nodes.is_empty() {
        layout.create_node(taffy_style)?
    } else {
        layout.create_node_with_children(taffy_style, &child_nodes)?
    };

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Recursively builds Taffy nodes from a View, applying text measurements as intrinsic sizes.
///
/// This variant of `build_node_recursive` uses cached text measurements to set
/// minimum sizes for Views with text content. For text with wrapping enabled,
/// it creates nodes with context for lazy measurement during layout.
///
/// # Errors
///
/// Returns [`LayoutError`] if node creation fails (e.g., capacity limits).
pub fn build_node_with_text_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
) -> Result<NodeId, LayoutError> {
    let mut taffy_style = convert_style_to_taffy(&view.style);

    // Check if this is wrapping text that needs lazy measurement
    let needs_lazy_measure = view.text_content.as_ref().is_some_and(|tc| {
        !tc.text.is_empty() && matches!(tc.overflow, TextOverflow::Wrap { .. })
    });

    // For non-wrapping text, use pre-measured sizes
    if !needs_lazy_measure
        && let Some(&(text_width, text_height)) = text_measurements.get(&view.id())
    {
        // Add padding to text dimensions for proper sizing
        let (cpt, cpr, cpb, cpl) = super::style_convert::callout_padding_offsets(&view.style);
        let padding_h = view.style.padding[1] + view.style.padding[3] + cpr + cpl; // right + left
        let padding_v = view.style.padding[0] + view.style.padding[2] + cpt + cpb; // top + bottom

        // Set min_size based on text content + padding
        // Only set if the style doesn't already have explicit min dimensions
        if matches!(view.style.min_width, Dimension::Auto) {
            taffy_style.min_size.width = taffy::Dimension::length(text_width + padding_h);
        }
        if matches!(view.style.min_height, Dimension::Auto) {
            taffy_style.min_size.height = taffy::Dimension::length(text_height + padding_v);
        }
    }

    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_with_text_recursive(child, layout, view_to_node, text_measurements)?);
    }

    let node = if child_nodes.is_empty() {
        // For wrapping text, create node with context for lazy measurement
        if let (true, Some(tc)) = (needs_lazy_measure, view.text_content.as_ref()) {
            let context = NodeContext::Text {
                text: tc.text.clone(),
                font_size: tc.font_size,
                line_height: tc.line_height,
                wrap: true,
                font_weight: tc.weight.map(|w| w.to_value()),
                font_family: tc.font_family.clone(),
            };
            layout.create_node_with_context(taffy_style, context)?
        } else {
            layout.create_node(taffy_style)?
        }
    } else {
        layout.create_node_with_children(taffy_style, &child_nodes)?
    };

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Text measurement info tuple: (ViewId, text, font_size, line_height, max_width, letter_spacing, font_weight, font_family).
pub type TextMeasureInfo = (ViewId, String, f32, f32, Option<f32>, f32, Option<u16>, Option<String>);

/// Collects text measurement info from the view tree.
///
/// Returns a vector of [`TextMeasureInfo`] tuples
/// for all views with non-empty text content.
pub fn collect_text_info_recursive(view: &View) -> Vec<TextMeasureInfo> {
    let mut result = Vec::new();

    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        // Determine max_width based on overflow mode
        let max_width = match tc.overflow {
            TextOverflow::Wrap { .. } => None, // Will be determined during layout
            _ => None, // Single line for Clip/Ellipsis
        };

        let font_weight = tc.weight.map(|w| w.to_value());
        let font_family = tc.font_family.clone();
        result.push((view.id(), tc.text.clone(), tc.font_size, tc.line_height, max_width, tc.letter_spacing, font_weight, font_family));
    }

    // Recurse into children
    for child in &view.children {
        result.extend(collect_text_info_recursive(child));
    }

    result
}
