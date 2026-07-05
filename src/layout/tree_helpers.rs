//! Helper functions for building the layout tree.
//!
//! These are free functions to avoid borrow conflicts in ViewTree methods.

#![allow(clippy::too_many_arguments)]

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use taffy::NodeId;

use crate::api::text_content::TextOverflow;
use crate::api::{Dimension, Overflow, View, ViewId};

use super::LayoutError;
use super::lis::longest_increasing_subsequence;
use super::style_convert::convert_style_to_taffy;
use super::taffy_layout::{Layout, NodeContext};

// =============================================================================
// Persistent Node State (for incremental layout)
// =============================================================================

/// Tracks the layout-relevant state of a keyed node across rebuilds.
///
/// By comparing the style hash and child list against the previous frame,
/// we can skip unnecessary `set_style()` and `set_children()` calls on Taffy
/// nodes. Skipping these calls preserves Taffy's internal layout cache,
/// avoiding redundant flexbox/grid solves for unchanged subtrees.
#[derive(Clone, Debug)]
pub struct PersistentNode {
    /// The Taffy node ID (reused across frames for keyed views).
    /// Used by future phases (view recycling, scene caching) to track node identity.
    #[allow(dead_code)]
    pub taffy_node: NodeId,
    /// Hash of the Style's layout-affecting fields.
    pub style_hash: u64,
    /// Ordered list of child Taffy NodeIds (for set_children comparison).
    pub child_node_ids: Vec<NodeId>,
}

/// Aggregate stats from a layout diff operation.
///
/// Used for tracing instrumentation to summarize what happened during
/// a tree rebuild.
#[derive(Clone, Debug, Default)]
pub struct DiffStats {
    /// Nodes created fresh (no previous key match).
    pub nodes_created: usize,
    /// Nodes removed (key no longer present).
    pub nodes_removed: usize,
    /// Nodes where set_style() was called (hash changed).
    pub styles_changed: usize,
    /// Nodes where set_children() was called (child list changed).
    pub children_changed: usize,
    /// Nodes fully skipped (style + children unchanged).
    pub fully_reused: usize,
}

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
        child_nodes.push(build_node_recursive(
            child,
            layout,
            view_to_node,
            child_overflow,
        )?);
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
    let needs_lazy_measure = view
        .text_content
        .as_ref()
        .is_some_and(|tc| !tc.text.is_empty() && matches!(tc.overflow, TextOverflow::Wrap { .. }));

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
        child_nodes.push(build_node_with_text_recursive(
            child,
            layout,
            view_to_node,
            text_measurements,
            child_overflow,
        )?);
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
pub type TextMeasureInfo = (
    ViewId,
    String,
    f32,
    f32,
    Option<f32>,
    f32,
    Option<u16>,
    Option<String>,
);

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
            _ => None,                         // Single line for Clip/Ellipsis
        };

        let font_weight = tc.weight.map(|w| w.to_value());
        let font_family = tc.font_family.clone();
        result.push((
            view.id(),
            tc.text.clone(),
            tc.font_size,
            tc.line_height,
            max_width,
            tc.letter_spacing,
            font_weight,
            font_family,
        ));
    }

    // Recurse into children
    for child in &view.children {
        result.extend(collect_text_info_recursive(child));
    }

    result
}

/// One wrapping text run, collected for the post-layout measurement refresh
/// (see `ViewTree::refresh_wrapped_text_measurements`).
pub struct WrappingTextInfo {
    /// View carrying the text.
    pub view_id: ViewId,
    /// The text content.
    pub text: String,
    /// Font size in logical pixels.
    pub font_size: f32,
    /// Line height in logical pixels.
    pub line_height: f32,
    /// Extra advance per character boundary.
    pub letter_spacing: f32,
    /// Font weight, when set.
    pub font_weight: Option<u16>,
    /// Font family, when set.
    pub font_family: Option<String>,
}

/// Collects every non-empty text run whose overflow mode wraps — the set
/// whose stored measurement must be refreshed once final widths are known.
pub fn collect_wrapping_text_info(view: &View) -> Vec<WrappingTextInfo> {
    let mut result = Vec::new();
    collect_wrapping_text_inner(view, &mut result);
    result
}

fn collect_wrapping_text_inner(view: &View, result: &mut Vec<WrappingTextInfo>) {
    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
        && matches!(tc.overflow, TextOverflow::Wrap { .. })
    {
        result.push(WrappingTextInfo {
            view_id: view.id(),
            text: tc.text.clone(),
            font_size: tc.font_size,
            line_height: tc.line_height,
            letter_spacing: tc.letter_spacing,
            font_weight: tc.weight.map(|w| w.to_value()),
            font_family: tc.font_family.clone(),
        });
    }
    for child in &view.children {
        collect_wrapping_text_inner(child, result);
    }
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
    let mut path = String::with_capacity(32);
    collect_text_info_with_keys_inner(view, &mut result, &mut path);
    result
}

fn collect_text_info_with_keys_inner(
    view: &View,
    result: &mut Vec<TextMeasureInfoWithKey>,
    path: &mut String,
) {
    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
    {
        let max_width = match tc.overflow {
            TextOverflow::Wrap { .. } => None,
            _ => None,
        };

        // Use the view's explicit key if it has one, otherwise generate
        // a stable path-based key so text measurements can be cached
        // across frames even for non-interactive views.
        let key = if let Some(k) = view.get_key() {
            Cow::Owned(k.to_string())
        } else {
            Cow::Owned(format!("__t{path}"))
        };

        let font_weight = tc.weight.map(|w| w.to_value());
        let font_family = tc.font_family.clone();
        result.push((
            view.id(),
            Some(key),
            tc.text.clone(),
            tc.font_size,
            tc.line_height,
            max_width,
            tc.letter_spacing,
            font_weight,
            font_family,
        ));
    }

    let path_len = path.len();
    for (i, child) in view.children.iter().enumerate() {
        path.truncate(path_len);
        if path_len > 0 {
            path.push('/');
        }
        use std::fmt::Write;
        let _ = write!(path, "{i}");
        collect_text_info_with_keys_inner(child, result, path);
    }
    path.truncate(path_len);
}

// =============================================================================
// Keyed Subtree Reuse
// =============================================================================

/// Recursively builds Taffy nodes with keyed subtree reuse and incremental layout.
///
/// For views with user-provided keys (not auto-keys starting with "__"),
/// this function checks `old_key_to_node` for an existing Taffy node:
/// - If found and style hash + children unchanged: fully reuses the node (no Taffy calls)
/// - If found with changed style: updates the style in-place
/// - If found with changed children: updates children
/// - If not found: creates a new node
///
/// `old_persistent` provides the previous frame's node state for hash comparisons.
/// `new_persistent` accumulates the current frame's state for the next rebuild.
/// `stats` tracks diff operations for tracing instrumentation.
///
/// Old nodes consumed from `old_key_to_node` are removed from the map.
/// After the full tree is built, any remaining entries in `old_key_to_node`
/// are orphans that should be removed from the Taffy tree.
pub fn build_node_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    // Recurse children first — need child NodeIds before creating/updating parent
    let child_overflow = view.style.overflow;
    let child_nodes = if view.collection_tag {
        build_collection_children(
            view,
            layout,
            view_to_node,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            child_overflow,
        )?
    } else {
        let mut child_nodes = Vec::with_capacity(view.children.len());
        for child in &view.children {
            child_nodes.push(build_node_recursive_with_reuse(
                child,
                layout,
                view_to_node,
                old_key_to_node,
                old_persistent,
                new_persistent,
                stats,
                child_overflow,
            )?);
        }
        child_nodes
    };

    let style_hash = view.style.layout_hash();

    // Check for reusable node
    if let Some(ref key) = view.key
        && let Some(old_node) = old_key_to_node.remove(key)
    {
        let mut style_changed = false;
        let mut children_changed = false;

        // Check style via hash (avoids taffy::Style conversion when unchanged)
        if let Some(old_pn) = old_persistent.get(key) {
            if style_hash != old_pn.style_hash {
                let taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            if child_nodes != old_pn.child_node_ids {
                layout.set_children(old_node, &child_nodes)?;
                children_changed = true;
            }
        } else {
            // No persistent state — fall back to always updating
            let taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
            let old_style = layout.style(old_node)?;
            if taffy_style != *old_style {
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            layout.set_children(old_node, &child_nodes)?;
            children_changed = true;
        }

        if style_changed {
            stats.styles_changed += 1;
        }
        if children_changed {
            stats.children_changed += 1;
        }
        if !style_changed && !children_changed {
            stats.fully_reused += 1;
        }

        // Record persistent state for next frame
        new_persistent.insert(
            key.clone(),
            PersistentNode {
                taffy_node: old_node,
                style_hash,
                child_node_ids: child_nodes,
            },
        );

        view_to_node.insert(view.id(), old_node);
        return Ok(old_node);
    }

    // Create path: no reusable node found
    let taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
    let node = if child_nodes.is_empty() {
        layout.create_node(taffy_style)?
    } else {
        layout.create_node_with_children(taffy_style, &child_nodes)?
    };

    stats.nodes_created += 1;

    // Record persistent state for keyed views
    if let Some(ref key) = view.key {
        new_persistent.insert(
            key.clone(),
            PersistentNode {
                taffy_node: node,
                style_hash,
                child_node_ids: child_nodes,
            },
        );
    }

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Recursively builds Taffy nodes with keyed subtree reuse, text measurements,
/// and incremental layout.
///
/// Same as [`build_node_recursive_with_reuse`] but also applies text measurement
/// constraints as min_size.
pub fn build_node_with_text_recursive_with_reuse(
    view: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
) -> Result<NodeId, LayoutError> {
    // Check if this is wrapping text that needs lazy measurement
    let needs_lazy_measure = view
        .text_content
        .as_ref()
        .is_some_and(|tc| !tc.text.is_empty() && matches!(tc.overflow, TextOverflow::Wrap { .. }));

    // Recurse children first
    let child_overflow = view.style.overflow;
    let child_nodes = if view.collection_tag {
        build_collection_children_with_text(
            view,
            layout,
            view_to_node,
            text_measurements,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            child_overflow,
        )?
    } else {
        let mut child_nodes = Vec::with_capacity(view.children.len());
        for child in &view.children {
            child_nodes.push(build_node_with_text_recursive_with_reuse(
                child,
                layout,
                view_to_node,
                text_measurements,
                old_key_to_node,
                old_persistent,
                new_persistent,
                stats,
                child_overflow,
            )?);
        }
        child_nodes
    };

    // Compute a combined hash that includes both style and text measurement.
    // Text measurements affect taffy::Style.min_size, so they must be part of
    // the hash to avoid stale layout when text changes.
    let style_hash = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        view.style.layout_hash().hash(&mut hasher);
        // Include text measurement in hash (affects min_size)
        if !needs_lazy_measure && let Some(&(tw, th)) = text_measurements.get(&view.id()) {
            tw.to_bits().hash(&mut hasher);
            th.to_bits().hash(&mut hasher);
        }
        // Include lazy measure flag (affects node context)
        needs_lazy_measure.hash(&mut hasher);
        hasher.finish()
    };

    // Check for reusable node
    if let Some(ref key) = view.key
        && let Some(old_node) = old_key_to_node.remove(key)
    {
        let mut style_changed = false;
        let mut children_changed = false;

        if let Some(old_pn) = old_persistent.get(key) {
            if style_hash != old_pn.style_hash {
                let mut taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
                apply_text_min_size(
                    &view.style,
                    &mut taffy_style,
                    view.id(),
                    text_measurements,
                    needs_lazy_measure,
                );
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            if child_nodes != old_pn.child_node_ids {
                layout.set_children(old_node, &child_nodes)?;
                children_changed = true;
            }
        } else {
            // No persistent state — fall back to always updating
            let mut taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
            apply_text_min_size(
                &view.style,
                &mut taffy_style,
                view.id(),
                text_measurements,
                needs_lazy_measure,
            );
            let old_style = layout.style(old_node)?;
            if taffy_style != *old_style {
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            layout.set_children(old_node, &child_nodes)?;
            children_changed = true;
        }

        // Always update node context for wrapping text (content may have changed)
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

        if style_changed {
            stats.styles_changed += 1;
        }
        if children_changed {
            stats.children_changed += 1;
        }
        if !style_changed && !children_changed {
            stats.fully_reused += 1;
        }

        new_persistent.insert(
            key.clone(),
            PersistentNode {
                taffy_node: old_node,
                style_hash,
                child_node_ids: child_nodes,
            },
        );

        view_to_node.insert(view.id(), old_node);
        return Ok(old_node);
    }

    // Create path
    let mut taffy_style = convert_style_to_taffy(&view.style, parent_overflow);
    apply_text_min_size(
        &view.style,
        &mut taffy_style,
        view.id(),
        text_measurements,
        needs_lazy_measure,
    );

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

    stats.nodes_created += 1;

    if let Some(ref key) = view.key {
        new_persistent.insert(
            key.clone(),
            PersistentNode {
                taffy_node: node,
                style_hash,
                child_node_ids: child_nodes,
            },
        );
    }

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Applies text measurement constraints as min_size on the taffy style.
fn apply_text_min_size(
    style: &crate::api::Style,
    taffy_style: &mut taffy::Style,
    view_id: ViewId,
    text_measurements: &HashMap<ViewId, (f32, f32)>,
    needs_lazy_measure: bool,
) {
    if !needs_lazy_measure && let Some(&(text_width, text_height)) = text_measurements.get(&view_id)
    {
        let (cpt, cpr, cpb, cpl) = super::style_convert::callout_padding_offsets(style);
        let padding_h = style.padding[1] + style.padding[3] + cpr + cpl;
        let padding_v = style.padding[0] + style.padding[2] + cpt + cpb;

        if matches!(style.min_width, Dimension::Auto) {
            taffy_style.min_size.width = taffy::Dimension::length(text_width + padding_h);
        }
        if matches!(style.min_height, Dimension::Auto) {
            taffy_style.min_size.height = taffy::Dimension::length(text_height + padding_v);
        }
    }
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
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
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
    let old_key_to_index: HashMap<&Cow<'static, str>, usize> =
        old_keys.iter().enumerate().map(|(i, k)| (k, i)).collect();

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
            child,
            layout,
            view_to_node,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            parent_overflow,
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
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
) -> Result<Vec<NodeId>, LayoutError> {
    // Same LIS logic as above, but delegates to the text-aware builder
    let old_keys: Vec<Cow<'static, str>> = view
        .children
        .iter()
        .filter_map(|c| c.key.clone())
        .filter(|k| old_key_to_node.contains_key(k))
        .collect();

    let old_key_to_index: HashMap<&Cow<'static, str>, usize> =
        old_keys.iter().enumerate().map(|(i, k)| (k, i)).collect();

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
            child,
            layout,
            view_to_node,
            text_measurements,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            parent_overflow,
        )?);
    }

    Ok(child_nodes)
}

// =============================================================================
// Scene Cache: Visual Hash + Parent Key Recording
// =============================================================================

/// Hashes a single view's visual state (style + text content) into a hasher.
fn hash_view_visual(view: &View, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;

    view.style.visual_hash().hash(hasher);
    if let Some(ref tc) = view.text_content {
        tc.text.hash(hasher);
        tc.font_size.to_bits().hash(hasher);
        tc.line_height.to_bits().hash(hasher);
        std::mem::discriminant(&tc.overflow).hash(hasher);
        std::mem::discriminant(&tc.align).hash(hasher);
        std::mem::discriminant(&tc.valign).hash(hasher);
        tc.color.is_some().hash(hasher);
        if let Some(ref c) = tc.color {
            c.r.to_bits().hash(hasher);
            c.g.to_bits().hash(hasher);
            c.b.to_bits().hash(hasher);
            c.a.to_bits().hash(hasher);
        }
        tc.font_family.hash(hasher);
        tc.letter_spacing.to_bits().hash(hasher);
        tc.weight.map(|w| w.to_value()).hash(hasher);
        std::mem::discriminant(&tc.style).hash(hasher);
        // edit_info changes (caret position, selection, blink alpha) must
        // invalidate the scene cache so the compositor re-generates decoration quads.
        if let Some(ref ei) = tc.edit_info {
            if let Some(ref caret) = ei.caret {
                caret.byte_offset.hash(hasher);
                caret.color.a.to_bits().hash(hasher);
                caret.width.to_bits().hash(hasher);
            }
            if let Some(ref sel) = ei.selection {
                sel.anchor.hash(hasher);
                sel.active.hash(hasher);
            }
        }
    }
    view.animation.is_some().hash(hasher);
}

/// Test-only public wrapper for [`hash_view_visual`].
#[cfg(test)]
pub fn hash_view_visual_pub(view: &View, hasher: &mut impl std::hash::Hasher) {
    hash_view_visual(view, hasher);
}

/// Walks the view tree to record visual hashes and parent-key relationships
/// into the scene cache.
///
/// This is a lightweight O(N) pass that runs after `build_layout_tree`. It:
/// 1. Computes a visual hash for each keyed view and compares with the
///    previous frame to detect style/structure changes (marking dirty keys).
/// 2. Builds a `key → nearest_keyed_ancestor` map for dirty propagation.
/// 3. Force-marks keys dirty when continuous animations exist, since
///    time-dependent output changes every frame.
///
/// With universal auto-keying, every view has its own key and cache entry.
/// Each view's hash covers only its own visual state plus children structure
/// (count + keys). Child visual changes are detected by their own hashes
/// and propagated to ancestors via the parent-key map.
pub fn record_visual_hashes(
    view: &View,
    cache: &mut super::scene_cache::SceneCache,
    parent_key: Option<&Cow<'static, str>>,
) {
    let current_key = view.key.as_ref();

    if let Some(key) = current_key {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();

        // Hash this view's own visual state (style + text content)
        hash_view_visual(view, &mut hasher);

        // Hash children structure (count + keys) to detect additions,
        // removals, and reordering. Each child has its own cache entry,
        // so we only need structural identity, not visual state.
        view.children.len().hash(&mut hasher);
        for child in &view.children {
            child.key.hash(&mut hasher);
        }

        cache.record_visual_hash(key.clone(), hasher.finish());

        // Continuous animations are time-dependent: force-dirty so the
        // cached output is regenerated every frame.
        if view.animation.is_some() {
            cache.force_dirty(key.clone());
            cache.record_animated_key(key.clone());
        }

        cache.record_parent_key(key.clone(), parent_key.cloned());
    }

    // Recurse into children with updated parent key
    let child_parent = current_key.or(parent_key);
    for child in &view.children {
        record_visual_hashes(child, cache, child_parent);
    }
}

/// Records visual hashes for a subtree directly into the provided maps.
///
/// Unlike [`record_visual_hashes`] which uses `SceneCache::record_visual_hash`
/// (writing to `next_visual_hashes` for later rotation), this writes directly
/// into the live `prev_visual_hashes` map. This is used by `patch_subtree`
/// which updates the cache in place without a full rebuild cycle.
///
/// Changed keys are inserted into `dirty_keys`. The caller must propagate
/// dirty flags to ancestors after this returns.
pub fn record_visual_hashes_into(
    view: &View,
    dirty_keys: &mut HashSet<Cow<'static, str>>,
    visual_hashes: &mut HashMap<Cow<'static, str>, u64>,
    parent_key_map: &mut super::scene_cache::ParentKeyMap,
    parent_key: Option<&Cow<'static, str>>,
) {
    let current_key = view.key.as_ref();

    if let Some(key) = current_key {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();

        hash_view_visual(view, &mut hasher);

        view.children.len().hash(&mut hasher);
        for child in &view.children {
            child.key.hash(&mut hasher);
        }

        let new_hash = hasher.finish();

        // Compare with existing hash — mark dirty if changed or new
        match visual_hashes.get(key) {
            Some(&prev_hash) if prev_hash == new_hash => {}
            _ => {
                dirty_keys.insert(key.clone());
            }
        }
        visual_hashes.insert(key.clone(), new_hash);

        if view.animation.is_some() {
            dirty_keys.insert(key.clone());
        }

        parent_key_map.insert(key.clone(), parent_key.cloned());
    }

    let child_parent = current_key.or(parent_key);
    for child in &view.children {
        record_visual_hashes_into(
            child,
            dirty_keys,
            visual_hashes,
            parent_key_map,
            child_parent,
        );
    }
}
