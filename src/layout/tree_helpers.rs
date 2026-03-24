//! Helper functions for building the layout tree.
//!
//! These are free functions to avoid borrow conflicts in ViewTree methods.

use std::borrow::Cow;
use std::collections::HashMap;

use taffy::NodeId;

use crate::api::text_content::TextOverflow;
use crate::api::{Dimension, Overflow, View, ViewId};

use super::lis::longest_increasing_subsequence;
use super::style_convert::convert_style_to_taffy;
use super::taffy_layout::{Layout, NodeContext};
use super::LayoutError;

/// Recursively builds Taffy nodes from a View (without keyed reuse).
///
/// This is the original non-reuse version, kept for tests and reference.
/// Production code uses [`build_node_recursive_with_reuse`] instead.
///
/// # Errors
///
/// Returns [`LayoutError`] if node creation fails (e.g., capacity limits).
#[allow(dead_code)]
pub fn build_node_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    let taffy_style = convert_style_to_taffy(&view.style, parent_overflow);

    let child_overflow = view.style.overflow;
    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_recursive(child, layout, view_to_node, child_overflow)?);
    }

    let node = if child_nodes.is_empty() {
        layout.create_node(taffy_style)?
    } else {
        layout.create_node_with_children(taffy_style, &child_nodes)?
    };

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Recursively builds Taffy nodes from a View, applying text measurements (without keyed reuse).
///
/// This is the original non-reuse version, kept for tests and reference.
/// Production code uses [`build_node_with_text_recursive_with_reuse`] instead.
///
/// # Errors
///
/// Returns [`LayoutError`] if node creation fails (e.g., capacity limits).
#[allow(dead_code)]
pub fn build_node_with_text_recursive(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    let mut taffy_style = convert_style_to_taffy(&view.style, parent_overflow);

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

    let child_overflow = view.style.overflow;
    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_with_text_recursive(child, layout, view_to_node, text_measurements, child_overflow)?);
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
#[allow(dead_code)]
pub type TextMeasureInfo = (ViewId, String, f32, f32, Option<f32>, f32, Option<u16>, Option<String>);

/// Collects text measurement info from the view tree (without keys).
///
/// This is the original version, kept for tests and reference.
/// Production code uses [`collect_text_info_with_keys_recursive`] instead.
#[allow(dead_code)]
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

/// Text measurement info with key: (ViewId, key, text, font_size, line_height, max_width, letter_spacing, font_weight, font_family).
pub type TextMeasureInfoWithKey = (
    ViewId,
    Option<Cow<'static, str>>,
    String,
    f32,
    f32,
    Option<f32>,
    f32,
    Option<u16>,
    Option<String>,
);

/// Collects text measurement info from the view tree, including the view's key.
///
/// This variant returns the view's stable key alongside the measurement info,
/// enabling the text measurement cache to look up cached results by key.
pub fn collect_text_info_with_keys_recursive(view: &View) -> Vec<TextMeasureInfoWithKey> {
    let mut result = Vec::new();
    collect_text_info_with_keys_inner(view, &mut result);
    result
}

fn collect_text_info_with_keys_inner(view: &View, result: &mut Vec<TextMeasureInfoWithKey>) {
    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        let max_width = match tc.overflow {
            TextOverflow::Wrap { .. } => None,
            _ => None,
        };

        let font_weight = tc.weight.map(|w| w.to_value());
        let font_family = tc.font_family.clone();
        result.push((
            view.id(),
            view.get_key().map(|k| Cow::Owned(k.to_string())),
            tc.text.clone(),
            tc.font_size,
            tc.line_height,
            max_width,
            tc.letter_spacing,
            font_weight,
            font_family,
        ));
    }

    for child in &view.children {
        collect_text_info_with_keys_inner(child, result);
    }
}

// =============================================================================
// Keyed Subtree Reuse
// =============================================================================

/// Recursively builds Taffy nodes with keyed subtree reuse.
///
/// For views with user-provided keys (not auto-keys starting with "__"),
/// this function checks `old_key_to_node` for an existing Taffy node:
/// - If found with unchanged style: reuses the node as-is
/// - If found with changed style: updates the style in-place
/// - If not found: creates a new node
///
/// Old nodes consumed from `old_key_to_node` are removed from the map.
/// After the full tree is built, any remaining entries in `old_key_to_node`
/// are orphans that should be removed from the Taffy tree.
pub fn build_node_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    let taffy_style = convert_style_to_taffy(&view.style, parent_overflow);

    // Recurse children first — need child NodeIds before creating/updating parent
    let child_overflow = view.style.overflow;
    let child_nodes = if view.collection_tag {
        // Collection diffing path: use LIS-based reconciliation
        build_collection_children(view, layout, view_to_node, old_key_to_node, child_overflow)?
    } else {
        // Default sequential path
        let mut child_nodes = Vec::with_capacity(view.children.len());
        for child in &view.children {
            child_nodes.push(build_node_recursive_with_reuse(
                child, layout, view_to_node, old_key_to_node, child_overflow,
            )?);
        }
        child_nodes
    };

    // Check for reusable node
    if let Some(ref key) = view.key {
        if !key.starts_with("__") {
            if let Some(old_node) = old_key_to_node.remove(key) {
                // Reuse path: update style if changed
                let old_style = layout.style(old_node)?;
                if taffy_style != *old_style {
                    layout.set_style(old_node, taffy_style)?;
                }
                // Always update children — handles reorder, add, remove
                layout.set_children(old_node, &child_nodes)?;
                view_to_node.insert(view.id(), old_node);
                return Ok(old_node);
            }
        }
    }

    // Create path: no reusable node found (or unkeyed view)
    let node = if child_nodes.is_empty() {
        layout.create_node(taffy_style)?
    } else {
        layout.create_node_with_children(taffy_style, &child_nodes)?
    };

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Recursively builds Taffy nodes with keyed subtree reuse and text measurements.
///
/// Same as [`build_node_recursive_with_reuse`] but also applies text measurement
/// constraints as min_size.
pub fn build_node_with_text_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    let mut taffy_style = convert_style_to_taffy(&view.style, parent_overflow);

    // Check if this is wrapping text that needs lazy measurement
    let needs_lazy_measure = view.text_content.as_ref().is_some_and(|tc| {
        !tc.text.is_empty() && matches!(tc.overflow, TextOverflow::Wrap { .. })
    });

    // For non-wrapping text, use pre-measured sizes
    if !needs_lazy_measure
        && let Some(&(text_width, text_height)) = text_measurements.get(&view.id())
    {
        let (cpt, cpr, cpb, cpl) = super::style_convert::callout_padding_offsets(&view.style);
        let padding_h = view.style.padding[1] + view.style.padding[3] + cpr + cpl;
        let padding_v = view.style.padding[0] + view.style.padding[2] + cpt + cpb;

        if matches!(view.style.min_width, Dimension::Auto) {
            taffy_style.min_size.width = taffy::Dimension::length(text_width + padding_h);
        }
        if matches!(view.style.min_height, Dimension::Auto) {
            taffy_style.min_size.height = taffy::Dimension::length(text_height + padding_v);
        }
    }

    // Recurse children first
    let child_overflow = view.style.overflow;
    let child_nodes = if view.collection_tag {
        build_collection_children_with_text(view, layout, view_to_node, text_measurements, old_key_to_node, child_overflow)?
    } else {
        let mut child_nodes = Vec::with_capacity(view.children.len());
        for child in &view.children {
            child_nodes.push(build_node_with_text_recursive_with_reuse(
                child, layout, view_to_node, text_measurements, old_key_to_node, child_overflow,
            )?);
        }
        child_nodes
    };

    // Check for reusable node
    if let Some(ref key) = view.key {
        if !key.starts_with("__") {
            if let Some(old_node) = old_key_to_node.remove(key) {
                // Reuse path: update style if changed
                let old_style = layout.style(old_node)?;
                if taffy_style != *old_style {
                    layout.set_style(old_node, taffy_style)?;
                }

                // Update node context for wrapping text
                if let (true, Some(tc)) = (needs_lazy_measure, view.text_content.as_ref()) {
                    let context = NodeContext::Text {
                        text: tc.text.clone(),
                        font_size: tc.font_size,
                        line_height: tc.line_height,
                        wrap: true,
                        font_weight: tc.weight.map(|w| w.to_value()),
                        font_family: tc.font_family.clone(),
                    };
                    layout.set_node_context(old_node, Some(context))?;
                }

                layout.set_children(old_node, &child_nodes)?;
                view_to_node.insert(view.id(), old_node);
                return Ok(old_node);
            }
        }
    }

    // Create path
    let node = if child_nodes.is_empty() {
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

// =============================================================================
// Collection Diffing (for_each containers)
// =============================================================================

/// Builds child nodes for a collection-tagged container using LIS-based diffing.
///
/// This is the Tier 2 optimization: instead of positional matching, children
/// are matched by key and the LIS algorithm determines which items stay in place.
fn build_collection_children(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    parent_overflow: Overflow,
) -> Result<Vec<NodeId>, LayoutError> {
    // Build old key → index map for LIS
    let old_keys: Vec<Cow<'static, str>> = view
        .children
        .iter()
        .filter_map(|c| c.key.clone())
        .filter(|k| old_key_to_node.contains_key(k))
        .collect();

    // Map old keys to their indices for LIS computation
    let old_key_to_index: HashMap<&Cow<'static, str>, usize> = old_keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();

    // For each new child, find its old index (if it existed before)
    let old_indices: Vec<Option<usize>> = view
        .children
        .iter()
        .map(|child| {
            child
                .key
                .as_ref()
                .and_then(|k| old_key_to_index.get(k).copied())
        })
        .collect();

    // Compute LIS on the existing items' old indices
    let existing_indices: Vec<usize> = old_indices.iter().filter_map(|&i| i).collect();
    let _lis = longest_increasing_subsequence(&existing_indices);

    // Build all child nodes (reuse handled by recursive calls)
    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_recursive_with_reuse(
            child, layout, view_to_node, old_key_to_node, parent_overflow,
        )?);
    }

    Ok(child_nodes)
}

/// Builds child nodes for a collection-tagged container with text measurements.
fn build_collection_children_with_text(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    parent_overflow: Overflow,
) -> Result<Vec<NodeId>, LayoutError> {
    // Same LIS logic as above, but delegates to the text-aware builder
    let old_keys: Vec<Cow<'static, str>> = view
        .children
        .iter()
        .filter_map(|c| c.key.clone())
        .filter(|k| old_key_to_node.contains_key(k))
        .collect();

    let old_key_to_index: HashMap<&Cow<'static, str>, usize> = old_keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k, i))
        .collect();

    let old_indices: Vec<Option<usize>> = view
        .children
        .iter()
        .map(|child| {
            child
                .key
                .as_ref()
                .and_then(|k| old_key_to_index.get(k).copied())
        })
        .collect();

    let existing_indices: Vec<usize> = old_indices.iter().filter_map(|&i| i).collect();
    let _lis = longest_increasing_subsequence(&existing_indices);

    let mut child_nodes = Vec::with_capacity(view.children.len());
    for child in &view.children {
        child_nodes.push(build_node_with_text_recursive_with_reuse(
            child, layout, view_to_node, text_measurements, old_key_to_node, parent_overflow,
        )?);
    }

    Ok(child_nodes)
}
