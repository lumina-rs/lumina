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
use super::style_convert::{
    apply_content_fit_child_layout, convert_direction, convert_style_to_taffy_with_direction,
};
use super::taffy_layout::{Layout, NodeContext};
use super::text_measurer::TextMeasurer;
use super::view_tree::{CachedTextMeasurement, TextRunSize};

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
    /// The anonymous leaf the view's text lays out in, when the view has
    /// both text and children (the first of `child_node_ids`).
    pub text_leaf: Option<NodeId>,
}

/// Aggregate stats from a layout diff operation.
///
/// Used for tracing instrumentation to summarize what happened during
/// a tree rebuild.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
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

/// The sizing pre-pass over one tree: every laid-out text run is measured
/// unbounded — the intrinsic size flex sizing wants — and recorded by view
/// in `measurements`. A run whose key, text, and font match a `stale` entry
/// moves that entry into `live` unmeasured; what remains in `stale`
/// afterwards belongs to runs the tree no longer has. Runs without a key
/// (never the case for a built tree, which auto-keys every view) are
/// measured uncached.
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_text_runs(
    view: &View,
    inherited_font_family: Option<&str>,
    inherited_typography: crate::api::TextMetricOverrides,
    inherited_font_features: Option<&crate::api::FontFeatures>,
    measurer: &mut dyn TextMeasurer,
    current_rebuild: u64,
    stale: &mut HashMap<Cow<'static, str>, CachedTextMeasurement>,
    live: &mut HashMap<Cow<'static, str>, CachedTextMeasurement>,
    measurements: &mut HashMap<ViewId, TextRunSize>,
) {
    let effective_family = view.style.font_family.as_deref().or(inherited_font_family);
    let effective_typography = inherited_typography.merge(view.style.inherited_text_metrics());
    let effective_features = view
        .style
        .inherited_font_features()
        .or(inherited_font_features);
    if let Some(tc) = &view.text_content
        && tc.is_laid_out()
    {
        let metrics = tc.resolved_metrics(effective_typography);
        let font_weight = metrics.weight.map(|w| w.to_value());
        let resolved_family = tc.font_family.as_deref().or(effective_family);
        let resolved_features = crate::api::text_content::merge_font_features(
            effective_features,
            tc.font_features.as_ref(),
        );
        let wraps = matches!(tc.overflow, TextOverflow::Wrap { .. });
        let cached = view.key.as_ref().and_then(|key| {
            let (key, mut entry) = stale.remove_entry(key)?;
            let hit = entry.matches(
                &tc.text,
                &tc.spans,
                metrics.font_size,
                metrics.line_height,
                metrics.letter_spacing,
                font_weight,
                resolved_family,
                tc.style,
                resolved_features.as_deref(),
            );
            // A run that has started wrapping since it was cached still
            // needs its longest word; the intrinsic size is reused.
            hit.then(|| {
                entry.last_used_rebuild = current_rebuild;
                let size = TextRunSize {
                    intrinsic: entry.size,
                    min_content: entry.min_content,
                };
                live.insert(key, entry);
                size
            })
        });
        let cached = cached.map(|mut size| {
            if wraps && size.min_content.is_none() {
                size.min_content = Some(measure_min_content(
                    tc,
                    metrics,
                    measurer,
                    font_weight,
                    resolved_family,
                    resolved_features.as_deref(),
                ));
                if let Some(entry) = view.key.as_ref().and_then(|key| live.get_mut(key)) {
                    entry.min_content = size.min_content;
                }
            }
            size
        });
        let size = cached.unwrap_or_else(|| {
            let (w, h) = measure_tc(
                tc,
                metrics,
                measurer,
                None,
                font_weight,
                resolved_family,
                resolved_features.as_deref(),
            );
            let size = TextRunSize {
                intrinsic: (w, h),
                min_content: wraps.then(|| {
                    measure_min_content(
                        tc,
                        metrics,
                        measurer,
                        font_weight,
                        resolved_family,
                        resolved_features.as_deref(),
                    )
                }),
            };
            if let Some(key) = &view.key {
                live.insert(
                    key.clone(),
                    CachedTextMeasurement {
                        text: tc.text.clone(),
                        spans: tc.spans.clone(),
                        font_size: metrics.font_size,
                        line_height: metrics.line_height,
                        letter_spacing: metrics.letter_spacing,
                        font_weight,
                        font_family: resolved_family.map(str::to_owned),
                        font_style: tc.style,
                        font_features: resolved_features.map(std::borrow::Cow::into_owned),
                        size: size.intrinsic,
                        min_content: size.min_content,
                        last_used_rebuild: current_rebuild,
                    },
                );
            }
            size
        });
        measurements.insert(view.id(), size);
    }
    for child in &view.children {
        measure_text_runs(
            child,
            effective_family,
            effective_typography,
            effective_features,
            measurer,
            current_rebuild,
            stale,
            live,
            measurements,
        );
    }
}

/// Measures `tc` at `max_width`, routing rich/italic/feature/tracked runs
/// through [`TextMeasurer::measure_text_styled`] and uniform plain runs
/// through [`TextMeasurer::measure_text`].
#[allow(clippy::too_many_arguments)]
fn measure_tc(
    tc: &crate::api::text_content::TextContent,
    metrics: crate::api::text_content::ResolvedTextMetrics,
    measurer: &mut dyn TextMeasurer,
    max_width: Option<f32>,
    font_weight: Option<u16>,
    font_family: Option<&str>,
    font_features: Option<&crate::api::FontFeatures>,
) -> (f32, f32) {
    if tc.spans.is_empty()
        && tc.style.is_none()
        && font_features.is_none()
        && metrics.letter_spacing == 0.0
    {
        measurer.measure_text(
            &tc.text,
            metrics.font_size,
            metrics.line_height,
            max_width,
            font_weight,
            font_family,
        )
    } else {
        measurer.measure_text_styled(
            &tc.text,
            &tc.spans,
            metrics.font_size,
            metrics.line_height,
            max_width,
            font_weight,
            font_family,
            tc.style,
            font_features,
            metrics.letter_spacing,
        )
    }
}

/// A wrapping run's size at zero width: its longest word, the narrowest a
/// flex or grid parent may squeeze it. Measured once with the intrinsic size
/// so taffy's min-content probes are answered from the pre-pass.
fn measure_min_content(
    tc: &crate::api::text_content::TextContent,
    metrics: crate::api::text_content::ResolvedTextMetrics,
    measurer: &mut dyn TextMeasurer,
    font_weight: Option<u16>,
    font_family: Option<&str>,
    font_features: Option<&crate::api::FontFeatures>,
) -> (f32, f32) {
    measure_tc(
        tc,
        metrics,
        measurer,
        Some(0.0),
        font_weight,
        font_family,
        font_features,
    )
}

/// Re-measures every wrapping run that overflows the laid-out width of its
/// text box (see [`text_insets`]) at that width, recording the wrapped extent
/// in `wrapped` (see `ViewTree::refresh_wrapped_text_measurements`). Runs
/// that fit on the line their `intrinsic` measurement describes are skipped.
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_wrapped_runs(
    view: &View,
    inherited_font_family: Option<&str>,
    inherited_typography: crate::api::TextMetricOverrides,
    inherited_font_features: Option<&crate::api::FontFeatures>,
    measurer: &mut dyn TextMeasurer,
    layout: &Layout,
    view_to_node: &HashMap<ViewId, NodeId>,
    view_to_text_node: &HashMap<ViewId, NodeId>,
    intrinsic: &HashMap<ViewId, TextRunSize>,
    wrapped: &mut HashMap<ViewId, (f32, f32)>,
) {
    let effective_family = view.style.font_family.as_deref().or(inherited_font_family);
    let effective_typography = inherited_typography.merge(view.style.inherited_text_metrics());
    let effective_features = view
        .style
        .inherited_font_features()
        .or(inherited_font_features);
    if let Some(tc) = &view.text_content
        && !tc.text.is_empty()
        && matches!(tc.overflow, TextOverflow::Wrap { .. })
        && let Some(&node) = view_to_node.get(&view.id())
        && let Ok(laid_out) = layout.get_layout(node)
        && let Some(intrinsic_width) = intrinsic.get(&view.id()).map(|m| m.intrinsic.0)
    {
        let metrics = tc.resolved_metrics(effective_typography);
        let leaf = view_to_text_node
            .get(&view.id())
            .and_then(|&leaf| layout.get_layout(leaf).ok());
        let insets = text_insets(laid_out, leaf);
        let content_width = laid_out.size.width - insets.left - insets.right;
        if content_width > 0.0
            && let Some(width) =
                super::view_tree_text::breaking_width(tc, intrinsic_width, content_width)
        {
            let resolved_family = tc.font_family.as_deref().or(effective_family);
            let resolved_features = crate::api::text_content::merge_font_features(
                effective_features,
                tc.font_features.as_ref(),
            );
            let (w, h) = measure_tc(
                tc,
                metrics,
                measurer,
                Some(width),
                metrics.weight.map(|w| w.to_value()),
                resolved_family,
                resolved_features.as_deref(),
            );
            let h = super::taffy_layout::cap_lines(h, metrics.line_height, tc.overflow.max_lines());
            // The widest line never reads wider than the box it wrapped in;
            // the shaping slack is not a drawn width.
            let w = w.min(content_width);
            wrapped.insert(view.id(), (w, h));
        }
    }
    for child in &view.children {
        measure_wrapped_runs(
            child,
            effective_family,
            effective_typography,
            effective_features,
            measurer,
            layout,
            view_to_node,
            view_to_text_node,
            intrinsic,
            wrapped,
        );
    }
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
///
/// This build sizes no text, so it gives no view a text leaf; a reused node
/// that had one lets it go with its old child list.
/// Resolves `view`'s concrete direction from its inherited `parent_dir`, its
/// declared `style.direction`, and (for [`Direction::Auto`](crate::api::Direction::Auto))
/// its text content.
#[inline]
pub(super) fn resolve_view_direction(
    parent_dir: crate::api::ResolvedDirection,
    view: &View,
) -> crate::api::ResolvedDirection {
    match view.style.direction {
        Some(dir) => dir.resolve(
            parent_dir,
            view.text_content.as_ref().map(|tc| tc.text.as_str()),
        ),
        None => parent_dir,
    }
}

/// Folds `resolved_dir` and `parent_has_content_fit` into a style's layout
/// hash so flipping an ancestor's direction or `content_fit` invalidates
/// every affected child's cached Taffy style.
#[inline]
fn contextual_layout_hash(
    layout_hash: u64,
    resolved_dir: crate::api::ResolvedDirection,
    parent_has_content_fit: bool,
) -> u64 {
    if matches!(resolved_dir, crate::api::ResolvedDirection::Ltr) && !parent_has_content_fit {
        return layout_hash;
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = crate::hash::FastHasher::default();
    layout_hash.hash(&mut hasher);
    (matches!(resolved_dir, crate::api::ResolvedDirection::Rtl) as u8).hash(&mut hasher);
    (parent_has_content_fit as u8).hash(&mut hasher);
    hasher.finish()
}

#[allow(clippy::too_many_arguments)]
pub fn build_node_recursive_with_reuse(
    root: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    resolved_directions: &mut HashMap<ViewId, crate::api::ResolvedDirection>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    root_parent_overflow: Overflow,
    root_parent_direction: crate::api::ResolvedDirection,
    root_parent_has_content_fit: bool,
) -> Result<NodeId, LayoutError> {
    struct Frame<'a> {
        view: &'a View,
        parent_overflow: Overflow,
        parent_has_content_fit: bool,
        resolved_dir: crate::api::ResolvedDirection,
        next_child: usize,
        child_nodes: Vec<NodeId>,
    }

    let root_dir = resolve_view_direction(root_parent_direction, root);
    resolved_directions.insert(root.id(), root_dir);

    let mut current = Frame {
        view: root,
        parent_overflow: root_parent_overflow,
        parent_has_content_fit: root_parent_has_content_fit,
        resolved_dir: root_dir,
        next_child: 0,
        child_nodes: Vec::with_capacity(root.children.len()),
    };
    let mut parents = Vec::new();

    loop {
        if current.next_child < current.view.children.len() {
            let child = &current.view.children[current.next_child];
            let child_overflow = current.view.style.overflow;
            let child_has_content_fit_parent = current.view.style.content_fit_val().is_some();
            let child_dir = resolve_view_direction(current.resolved_dir, child);
            resolved_directions.insert(child.id(), child_dir);
            current.next_child += 1;
            let next = Frame {
                view: child,
                parent_overflow: child_overflow,
                parent_has_content_fit: child_has_content_fit_parent,
                resolved_dir: child_dir,
                next_child: 0,
                child_nodes: Vec::with_capacity(child.children.len()),
            };
            parents.push(std::mem::replace(&mut current, next));
            continue;
        }

        let node = finish_node_with_reuse(
            current.view,
            current.child_nodes,
            layout,
            view_to_node,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            current.parent_overflow,
            current.parent_has_content_fit,
            current.resolved_dir,
        )?;
        if let Some(mut parent) = parents.pop() {
            parent.child_nodes.push(node);
            current = parent;
        } else {
            return Ok(node);
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn finish_node_with_reuse(
    view: &View,
    child_nodes: Vec<NodeId>,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
    parent_has_content_fit: bool,
    resolved_dir: crate::api::ResolvedDirection,
) -> Result<NodeId, LayoutError> {
    let style_hash = contextual_layout_hash(
        view.style.layout_hash(),
        resolved_dir,
        parent_has_content_fit,
    );
    let build_taffy_style = || {
        let mut s =
            convert_style_to_taffy_with_direction(&view.style, parent_overflow, resolved_dir);
        if parent_has_content_fit {
            apply_content_fit_child_layout(&mut s);
        }
        s
    };

    // Check for reusable node
    if let Some(ref key) = view.key
        && let Some(old_node) = old_key_to_node.remove(key)
    {
        let mut style_changed = false;
        let mut children_changed = false;

        // Check style via hash (avoids taffy::Style conversion when unchanged)
        if let Some(old_pn) = old_persistent.get(key) {
            if style_hash != old_pn.style_hash {
                let taffy_style = build_taffy_style();
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            if child_nodes != old_pn.child_node_ids {
                layout.set_children(old_node, &child_nodes)?;
                children_changed = true;
            }
        } else {
            // No persistent state — fall back to always updating
            let taffy_style = build_taffy_style();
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
                text_leaf: None,
            },
        );

        view_to_node.insert(view.id(), old_node);
        return Ok(old_node);
    }

    // Create path: no reusable node found
    let taffy_style = build_taffy_style();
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
                text_leaf: None,
            },
        );
    }

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Builds Taffy nodes with keyed subtree reuse, text measurements, and
/// incremental layout (iterative post-order so deep trees stay O(1) on the
/// call stack).
///
/// Same as [`build_node_recursive_with_reuse`] but also sizes text: see
/// [`text_node_context`], [`text_taffy_style`] and [`text_leaf_style`]. A
/// view with both text and children gets an anonymous text leaf as its first
/// layout child, recorded in `view_to_text_node`.
#[allow(clippy::too_many_arguments)]
pub(super) fn build_node_with_text_recursive_with_reuse(
    root: &View,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    view_to_text_node: &mut HashMap<ViewId, NodeId>,
    resolved_directions: &mut HashMap<ViewId, crate::api::ResolvedDirection>,
    text_measurements: &HashMap<ViewId, TextRunSize>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    root_parent_overflow: Overflow,
    root_parent_direction: crate::api::ResolvedDirection,
    root_parent_has_content_fit: bool,
) -> Result<NodeId, LayoutError> {
    struct Frame<'a> {
        view: &'a View,
        parent_overflow: Overflow,
        parent_has_content_fit: bool,
        resolved_dir: crate::api::ResolvedDirection,
        inherited_font_family: Option<&'a str>,
        inherited_typography: crate::api::TextMetricOverrides,
        inherited_font_features: Option<&'a crate::api::FontFeatures>,
        next_child: usize,
        child_nodes: Vec<NodeId>,
    }

    let root_dir = resolve_view_direction(root_parent_direction, root);
    resolved_directions.insert(root.id(), root_dir);

    let mut current = Frame {
        view: root,
        parent_overflow: root_parent_overflow,
        parent_has_content_fit: root_parent_has_content_fit,
        resolved_dir: root_dir,
        inherited_font_family: None,
        inherited_typography: crate::api::TextMetricOverrides::default(),
        inherited_font_features: None,
        next_child: 0,
        child_nodes: Vec::with_capacity(root.children.len()),
    };
    let mut parents = Vec::new();

    loop {
        let effective_font_family = current
            .view
            .style
            .font_family
            .as_deref()
            .or(current.inherited_font_family);
        let effective_typography = current
            .inherited_typography
            .merge(current.view.style.inherited_text_metrics());
        let effective_font_features = current
            .view
            .style
            .inherited_font_features()
            .or(current.inherited_font_features);
        if current.next_child < current.view.children.len() {
            let child = &current.view.children[current.next_child];
            let child_overflow = current.view.style.overflow;
            let child_has_content_fit_parent = current.view.style.content_fit_val().is_some();
            let child_dir = resolve_view_direction(current.resolved_dir, child);
            resolved_directions.insert(child.id(), child_dir);
            current.next_child += 1;
            let next = Frame {
                view: child,
                parent_overflow: child_overflow,
                parent_has_content_fit: child_has_content_fit_parent,
                resolved_dir: child_dir,
                inherited_font_family: effective_font_family,
                inherited_typography: effective_typography,
                inherited_font_features: effective_font_features,
                next_child: 0,
                child_nodes: Vec::with_capacity(child.children.len()),
            };
            parents.push(std::mem::replace(&mut current, next));
            continue;
        }

        let node = finish_node_with_text_with_reuse(
            current.view,
            current.child_nodes,
            layout,
            view_to_node,
            view_to_text_node,
            text_measurements,
            old_key_to_node,
            old_persistent,
            new_persistent,
            stats,
            current.parent_overflow,
            current.parent_has_content_fit,
            current.resolved_dir,
            effective_font_family,
            effective_typography,
            effective_font_features,
        )?;
        if let Some(mut parent) = parents.pop() {
            parent.child_nodes.push(node);
            current = parent;
        } else {
            return Ok(node);
        }
    }
}

#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn finish_node_with_text_with_reuse(
    view: &View,
    child_nodes: Vec<NodeId>,
    layout: &mut Layout,
    view_to_node: &mut HashMap<ViewId, NodeId>,
    view_to_text_node: &mut HashMap<ViewId, NodeId>,
    text_measurements: &HashMap<ViewId, TextRunSize>,
    old_key_to_node: &mut HashMap<Cow<'static, str>, NodeId>,
    old_persistent: &HashMap<Cow<'static, str>, PersistentNode>,
    new_persistent: &mut HashMap<Cow<'static, str>, PersistentNode>,
    stats: &mut DiffStats,
    parent_overflow: Overflow,
    parent_has_content_fit: bool,
    resolved_dir: crate::api::ResolvedDirection,
    effective_font_family: Option<&str>,
    effective_typography: crate::api::TextMetricOverrides,
    effective_font_features: Option<&crate::api::FontFeatures>,
) -> Result<NodeId, LayoutError> {
    let context = text_node_context(
        view,
        text_measurements,
        effective_font_family,
        effective_typography,
        effective_font_features,
    );

    let reused = view
        .key
        .as_ref()
        .and_then(|key| Some((key, old_key_to_node.remove(key)?)));

    // Taffy measures leaves only: a view with children measures its text in
    // its text leaf, and has no context of its own.
    let leaf_style = text_leaf_style(view, text_measurements, resolved_dir);
    let (context, leaf_context) = match leaf_style {
        Some(_) => (None, context),
        None => (context, None),
    };
    let text_leaf = match leaf_style {
        Some(style) => {
            // A leaf is reused only while it still hangs from the node this
            // view reuses, so it can never be claimed twice.
            let old_leaf = reused
                .and_then(|(key, node)| Some((old_persistent.get(key)?.text_leaf?, node)))
                .filter(|&(leaf, node)| layout.parent(leaf) == Some(node))
                .map(|(leaf, _)| leaf);
            let leaf = sync_text_leaf(layout, old_leaf, style, leaf_context)?;
            view_to_text_node.insert(view.id(), leaf);
            Some(leaf)
        }
        None => None,
    };
    let child_nodes: Vec<NodeId> = text_leaf.into_iter().chain(child_nodes).collect();

    // The style hash covers everything `text_taffy_style` reads beyond the
    // view's style: whether the text truncates, and the height it pins.
    // For views without text content or measurement context, use the exact
    // `contextual_layout_hash` directly so hashes agree with `build_tree_with_reuse`
    // and unchanged keyed nodes don't redundantly dirty Taffy.
    let base_layout_hash = contextual_layout_hash(
        view.style.layout_hash(),
        resolved_dir,
        parent_has_content_fit,
    );
    let style_hash = if view.text_content.is_none() && context.is_none() {
        base_layout_hash
    } else {
        use std::hash::{Hash, Hasher};
        let mut hasher = crate::hash::FastHasher::default();
        base_layout_hash.hash(&mut hasher);
        view.text_content
            .as_ref()
            .is_some_and(|tc| truncates(tc.overflow))
            .hash(&mut hasher);
        text_min_height(view, text_measurements)
            .map(f32::to_bits)
            .hash(&mut hasher);
        context.is_some().hash(&mut hasher);
        if view.text_content.is_some() {
            effective_font_family.hash(&mut hasher);
            effective_typography.hash_fields(&mut hasher);
            effective_font_features.hash(&mut hasher);
        }
        hasher.finish()
    };

    if let Some((key, old_node)) = reused {
        let mut style_changed = false;
        let mut children_changed = false;

        if let Some(old_pn) = old_persistent.get(key) {
            if style_hash != old_pn.style_hash {
                let taffy_style = text_taffy_style(
                    view,
                    parent_overflow,
                    parent_has_content_fit,
                    resolved_dir,
                    text_measurements,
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
            let taffy_style = text_taffy_style(
                view,
                parent_overflow,
                parent_has_content_fit,
                resolved_dir,
                text_measurements,
            );
            let old_style = layout.style(old_node)?;
            if taffy_style != *old_style {
                layout.set_style(old_node, taffy_style)?;
                style_changed = true;
            }
            layout.set_children(old_node, &child_nodes)?;
            children_changed = true;
        }

        // A measured run's text may have changed under an unchanged style, so
        // its context is always replaced. Setting a context dirties the node,
        // so a node without one is cleared only when its style changed — the
        // hash covers losing a context, as when a run's text becomes empty.
        if context.is_some() || style_changed {
            layout.set_node_context(old_node, context)?;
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
                text_leaf,
            },
        );

        view_to_node.insert(view.id(), old_node);
        return Ok(old_node);
    }

    // Create path
    let taffy_style = text_taffy_style(
        view,
        parent_overflow,
        parent_has_content_fit,
        resolved_dir,
        text_measurements,
    );
    let node = match (child_nodes.is_empty(), context) {
        (true, Some(context)) => layout.create_node_with_context(taffy_style, context)?,
        (true, None) => layout.create_node(taffy_style)?,
        (false, _) => layout.create_node_with_children(taffy_style, &child_nodes)?,
    };

    stats.nodes_created += 1;

    if let Some(ref key) = view.key {
        new_persistent.insert(
            key.clone(),
            PersistentNode {
                taffy_node: node,
                style_hash,
                child_node_ids: child_nodes,
                text_leaf,
            },
        );
    }

    view_to_node.insert(view.id(), node);
    Ok(node)
}

/// Gives a view's text leaf its style and measure context, reusing `old`
/// when there is one.
fn sync_text_leaf(
    layout: &mut Layout,
    old: Option<NodeId>,
    style: taffy::Style,
    context: Option<NodeContext>,
) -> Result<NodeId, LayoutError> {
    match old {
        Some(leaf) => {
            layout.set_style(leaf, style)?;
            layout.set_node_context(leaf, context)?;
            Ok(leaf)
        }
        None => match context {
            Some(context) => layout.create_node_with_context(style, context),
            None => layout.create_node(style),
        },
    }
}

/// Whether a run of this overflow mode is cut to its box rather than wrapped.
fn truncates(overflow: TextOverflow) -> bool {
    !matches!(overflow, TextOverflow::Wrap { .. })
}

/// The measure context of a view's text. Every non-empty run is measured by
/// taffy, wrapping or not, so a run hugs its text when there is room; a
/// truncating run answers every probe with its single-line size.
fn text_node_context(
    view: &View,
    text_measurements: &HashMap<ViewId, TextRunSize>,
    effective_font_family: Option<&str>,
    effective_typography: crate::api::TextMetricOverrides,
    effective_font_features: Option<&crate::api::FontFeatures>,
) -> Option<NodeContext> {
    let tc = view
        .text_content
        .as_ref()
        .filter(|tc| !tc.text.is_empty())?;
    let metrics = tc.resolved_metrics(effective_typography);
    let measured = text_measurements.get(&view.id());
    let resolved_features = crate::api::text_content::merge_font_features(
        effective_font_features,
        tc.font_features.as_ref(),
    );
    let text = tc.text.clone();
    let spans = tc.spans.clone();
    let font_size = metrics.font_size;
    let line_height = metrics.line_height;
    let wrap = !truncates(tc.overflow);
    let max_lines = tc.overflow.max_lines();
    let intrinsic = measured.map_or((f32::MAX, metrics.line_height), |m| m.intrinsic);
    let min_content = measured.and_then(|m| m.min_content);
    let font_weight = metrics.weight.map(|w| w.to_value());
    let font_family = tc
        .font_family
        .clone()
        .or_else(|| effective_font_family.map(str::to_owned));
    let font_style = tc.style;
    let font_features = resolved_features.map(std::borrow::Cow::into_owned);
    if metrics.letter_spacing == 0.0 {
        Some(NodeContext::Text {
            text,
            spans,
            font_size,
            line_height,
            wrap,
            max_lines,
            intrinsic,
            min_content,
            font_weight,
            font_family,
            font_style,
            font_features,
        })
    } else {
        Some(NodeContext::TrackedText {
            text,
            spans,
            font_size,
            line_height,
            wrap,
            max_lines,
            intrinsic,
            min_content,
            font_weight,
            font_family,
            font_style,
            font_features,
            letter_spacing: metrics.letter_spacing,
        })
    }
}

/// A view's taffy style with what its text asks of layout.
///
/// Truncating text lays out as `overflow-x: hidden`, as a CSS element with
/// `text-overflow: ellipsis` must: its automatic minimum width is zero, so
/// an explicit width wins over its text and it shrinks in a flex row without
/// a `min_width(0.0)`. Its min-content width is still its text, so a parent
/// sized to content still makes room for it.
fn text_taffy_style(
    view: &View,
    parent_overflow: Overflow,
    parent_has_content_fit: bool,
    resolved_dir: crate::api::ResolvedDirection,
    text_measurements: &HashMap<ViewId, TextRunSize>,
) -> taffy::Style {
    let mut taffy_style =
        convert_style_to_taffy_with_direction(&view.style, parent_overflow, resolved_dir);
    if parent_has_content_fit {
        apply_content_fit_child_layout(&mut taffy_style);
    }
    if let Some(tc) = &view.text_content
        && truncates(tc.overflow)
        && taffy_style.overflow.x == taffy::Overflow::Visible
    {
        taffy_style.overflow.x = taffy::Overflow::Hidden;
    }
    if let Some(height) = text_min_height(view, text_measurements) {
        taffy_style.min_size.height = taffy::LengthPercentageAuto::length(height);
    }
    taffy_style
}

/// The style of the anonymous leaf a view lays its text out in when it also
/// has children, or `None` for a view that is a leaf itself or lays out no
/// text.
///
/// The leaf fills the view's content box — it grows along a flex main axis
/// and stretches across it — so a view whose children are all absolutely
/// positioned sizes and draws its text exactly as it would without them.
/// In-flow children lay out after the text, in the space it leaves. In a
/// grid the leaf is an ordinary item: auto-placed into the first free cell
/// and stretched across it. A truncating run's leaf is `overflow-x: hidden`
/// for the reason its view is (see [`text_taffy_style`]).
fn text_leaf_style(
    view: &View,
    text_measurements: &HashMap<ViewId, TextRunSize>,
    resolved_dir: crate::api::ResolvedDirection,
) -> Option<taffy::Style> {
    let tc = view.text_content.as_ref().filter(|tc| tc.is_laid_out())?;
    if view.children.is_empty() {
        return None;
    }
    let mut style = taffy::Style {
        direction: convert_direction(resolved_dir),
        flex_grow: 1.0,
        align_self: Some(taffy::AlignSelf::STRETCH),
        justify_self: Some(taffy::JustifySelf::STRETCH),
        ..taffy::Style::default()
    };
    if truncates(tc.overflow) {
        style.overflow.x = taffy::Overflow::Hidden;
    }
    if let Some(line) = line_height_floor(view, text_measurements) {
        style.min_size.height = taffy::LengthPercentageAuto::length(line);
    }
    Some(style)
}

/// The minimum height a view's text pins on it where its style leaves the
/// minimum automatic: one line, plus padding and borders under `border-box`.
fn text_min_height(view: &View, text_measurements: &HashMap<ViewId, TextRunSize>) -> Option<f32> {
    let line = line_height_floor(view, text_measurements)?;
    if !matches!(view.style.min_height, Dimension::Auto) {
        return None;
    }
    match view.style.box_sizing {
        crate::api::BoxSizing::ContentBox => Some(line),
        crate::api::BoxSizing::BorderBox => {
            let (cpt, _, cpb, _) = super::style_convert::callout_padding_offsets(&view.style);
            let [pt, _, pb, _] = view.style.padding_px();
            let [bt, _, bb, _] = view.style.border_widths();
            Some(line + pt + pb + cpt + cpb + bt + bb)
        }
    }
}

/// The one line a single-line or empty run holds its text box at. Wrapping
/// runs size through the measure function instead.
fn line_height_floor(view: &View, text_measurements: &HashMap<ViewId, TextRunSize>) -> Option<f32> {
    let tc = view.text_content.as_ref()?;
    if !truncates(tc.overflow) && !tc.text.is_empty() {
        return None;
    }
    text_measurements.get(&view.id()).map(|m| m.intrinsic.1)
}

/// Where a view's text lays out, as insets from the view's laid-out border
/// box: its border + padding, or on a view with children the rectangle of its
/// text leaf, which taffy lays out relative to the view.
pub(super) fn text_insets(
    view_layout: &taffy::Layout,
    leaf_layout: Option<&taffy::Layout>,
) -> taffy::Rect<f32> {
    match leaf_layout {
        None => taffy::Rect {
            left: view_layout.padding.left + view_layout.border.left,
            top: view_layout.padding.top + view_layout.border.top,
            right: view_layout.padding.right + view_layout.border.right,
            bottom: view_layout.padding.bottom + view_layout.border.bottom,
        },
        Some(leaf) => taffy::Rect {
            left: leaf.location.x,
            top: leaf.location.y,
            right: view_layout.size.width - leaf.location.x - leaf.size.width,
            bottom: view_layout.size.height - leaf.location.y - leaf.size.height,
        },
    }
}

// =============================================================================
// Scene Cache: Visual Hash + Parent Key Recording
// =============================================================================

/// Hashes a single view's visual state (style + text content) into a hasher.
fn hash_view_visual(
    view: &View,
    resolved_dir: crate::api::ResolvedDirection,
    hasher: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;

    view.style.visual_hash().hash(hasher);
    resolved_dir.hash(hasher);
    if let Some(ref tc) = view.text_content {
        tc.text.hash(hasher);
        crate::api::text_content::hash_styled_spans(&tc.spans, hasher);
        tc.font_size.to_bits().hash(hasher);
        tc.line_height.to_bits().hash(hasher);
        std::mem::discriminant(&tc.overflow).hash(hasher);
        tc.align.hash(hasher);
        tc.valign.hash(hasher);
        tc.font_family.hash(hasher);
        tc.letter_spacing.to_bits().hash(hasher);
        tc.weight.map(|w| w.to_value()).hash(hasher);
        std::mem::discriminant(&tc.style).hash(hasher);
        // edit_info changes (caret position, selection, blink alpha) must
        // invalidate the scene cache so the compositor re-generates decoration quads.
        if let Some(ref ei) = tc.edit_info {
            if let Some(ref caret) = ei.caret {
                caret.byte_offset.hash(hasher);
                caret.color.alpha().to_bits().hash(hasher);
                caret.width.to_bits().hash(hasher);
            }
            if let Some(ref sel) = ei.selection {
                sel.anchor.hash(hasher);
                sel.active.hash(hasher);
            }
        }
    }
    view.animation.is_some().hash(hasher);
    if let Some(ref vm) = view.view_mask {
        1u8.hash(hasher);
        vm.visual_hash.hash(hasher);
    } else {
        0u8.hash(hasher);
    }
}

/// Test-only public wrapper for [`hash_view_visual`].
#[cfg(test)]
pub fn hash_view_visual_pub(view: &View, hasher: &mut impl std::hash::Hasher) {
    hash_view_visual(view, view.style.standalone_direction(), hasher);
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
    resolved_directions: &HashMap<ViewId, crate::api::ResolvedDirection>,
    parent_key: Option<&Cow<'static, str>>,
) {
    let current_key = view.key.as_ref();

    if let Some(key) = current_key {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();

        // Hash this view's own visual state (style + resolved direction + text content)
        let resolved_dir = resolved_directions
            .get(&view.id())
            .copied()
            .unwrap_or_default();
        hash_view_visual(view, resolved_dir, &mut hasher);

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
        record_visual_hashes(child, cache, resolved_directions, child_parent);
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
    resolved_directions: &HashMap<ViewId, crate::api::ResolvedDirection>,
    parent_key: Option<&Cow<'static, str>>,
) {
    let current_key = view.key.as_ref();

    if let Some(key) = current_key {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();

        let resolved_dir = resolved_directions
            .get(&view.id())
            .copied()
            .unwrap_or_default();
        hash_view_visual(view, resolved_dir, &mut hasher);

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
            resolved_directions,
            child_parent,
        );
    }
}

#[cfg(test)]
#[path = "text_leaf_tests.rs"]
mod text_leaf_tests;
