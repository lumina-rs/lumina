//! Taffy layout engine wrapper.
//!
//! This module provides a thin wrapper around the Taffy layout engine,
//! managing the layout tree and computation.

use taffy::prelude::*;

use std::collections::HashSet;

use crate::hash::FastHashMap;

use super::{LayoutError, LayoutNodeId};

/// Context attached to layout nodes that need custom measurement.
///
/// Used for text nodes with wrapping enabled, where the size depends
/// on the available width determined during layout.
#[derive(Clone, Debug)]
pub(crate) enum NodeContext {
    /// A text node that needs measurement during layout.
    Text {
        /// The text content to measure.
        text: String,
        /// Per-range style overrides over `text` (empty for plain text).
        spans: Vec<crate::api::StyledSpan>,
        /// Font size in logical pixels.
        font_size: f32,
        /// Line height in logical pixels.
        line_height: f32,
        /// Whether text should wrap.
        wrap: bool,
        /// The line cap of a wrapped run; its measured height stops there.
        max_lines: Option<u32>,
        /// The run's unbounded single-line size from the pre-pass: the
        /// answer to any probe whose width it fits.
        intrinsic: (f32, f32),
        /// The run's size at zero width (its longest word), measured at
        /// most once per layout tree.
        min_content: Option<(f32, f32)>,
        /// Font weight (100–900), or `None` for default (400).
        font_weight: Option<u16>,
        /// Font family name, or `None` for system default.
        font_family: Option<String>,
        /// Font style, or `None` for normal.
        font_style: Option<crate::api::FontStyle>,
        /// OpenType font features, or `None` for font defaults.
        font_features: Option<crate::api::FontFeatures>,
    },
    /// A text node with run-level letter spacing (tracking) that needs
    /// measurement during layout.
    TrackedText {
        /// The text content to measure.
        text: String,
        /// Per-range style overrides over `text` (empty for plain text).
        spans: Vec<crate::api::StyledSpan>,
        /// Font size in logical pixels.
        font_size: f32,
        /// Line height in logical pixels.
        line_height: f32,
        /// Whether text should wrap.
        wrap: bool,
        /// The line cap of a wrapped run; its measured height stops there.
        max_lines: Option<u32>,
        /// The run's unbounded single-line size from the pre-pass: the
        /// answer to any probe whose width it fits.
        intrinsic: (f32, f32),
        /// The run's size at zero width (its longest word), measured at
        /// most once per layout tree.
        min_content: Option<(f32, f32)>,
        /// Font weight (100–900), or `None` for default (400).
        font_weight: Option<u16>,
        /// Font family name, or `None` for system default.
        font_family: Option<String>,
        /// Font style, or `None` for normal.
        font_style: Option<crate::api::FontStyle>,
        /// OpenType font features, or `None` for font defaults.
        font_features: Option<crate::api::FontFeatures>,
        /// Run-level letter spacing (tracking) in logical pixels.
        letter_spacing: f32,
    },
}

/// Layout context that manages the Taffy layout tree.
pub(crate) struct Layout {
    taffy: TaffyTree<NodeContext>,
    /// The set of node ids currently live in `taffy`.
    ///
    /// Taffy's accessors (`parent`, `remove`, …) index slotmaps directly and
    /// **panic** with "invalid SlotMap key used" on a stale id rather than
    /// returning an error. The view-tree diff frees dead nodes in an
    /// orphan-cleanup pass that queries `parent()` on every node it intends to
    /// remove; if an id reaches that pass already gone (it can be listed twice
    /// in `patch_subtree`'s drain-based orphan set), the query crashes the app.
    ///
    /// Mirroring liveness here lets [`Layout::parent`] and
    /// [`Layout::remove_node`] be *total* over node existence — a missing id
    /// reads as "no parent" / "nothing to remove" instead of panicking. Every
    /// node enters via the `create_*` methods and leaves via `remove_node`, so
    /// this set stays in lockstep with `taffy`.
    live: HashSet<NodeId>,
    /// Cumulative pixel-rounded layouts produced by [`Self::round_tree`].
    ///
    /// Taffy 0.16.1 leaves stale entries in a node's `hoisted_children` list
    /// when a container loses its children (becomes a leaf) or switches to
    /// `Display::None` (upstream `DioxusLabs/taffy#1357`), causing its built-in
    /// `round_layout` pass to panic on freed `SlotMap` keys or mis-round
    /// hidden out-of-flow boxes. We disable Taffy's internal rounding pass and
    /// run [`taffy::round_layout`] ourselves through [`SafeRoundTree`], which
    /// filters stale hoisted lists against [`Self::live`] and tree ancestry.
    rounded: FastHashMap<NodeId, taffy::Layout>,
    /// Display scale factor (device pixels per logical pixel) used when
    /// rounding layout boxes in [`Self::round_tree`].
    ///
    /// Rounding in physical pixel space (`scale_factor > 0`) snaps edges to
    /// `1 / scale_factor` logical steps (e.g. 0.5 pt on 2× Retina), eliminating
    /// whole-point centering jumps while preserving Taffy's seam-free
    /// cumulative sibling rounding.
    scale_factor: f32,
}

/// Caps a measured text height at `max_lines` lines: the renderer truncates
/// the last line, so the box must stop where the drawing does.
pub(crate) fn cap_lines(height: f32, line_height: f32, max_lines: Option<u32>) -> f32 {
    match max_lines {
        Some(lines) => height.min(lines as f32 * line_height),
        None => height,
    }
}

impl Layout {
    /// Creates a new layout context.
    pub(crate) fn new() -> Self {
        let mut taffy = TaffyTree::new();
        taffy.disable_rounding();
        Self {
            taffy,
            live: HashSet::new(),
            rounded: FastHashMap::default(),
            scale_factor: 1.0,
        }
    }

    /// Sets the display scale factor used for cumulative device-pixel layout
    /// rounding. Non-positive or non-finite values fall back to `1.0`.
    pub(crate) fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
    }

    /// Re-runs the cumulative device-pixel rounding pass over an already
    /// computed layout tree (e.g. after a display scale factor change).
    pub(crate) fn reround(&mut self, root: NodeId) {
        if !self.rounded.is_empty() {
            self.round_tree(root);
        }
    }

    /// Creates a new layout node with the given style.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub(crate) fn create_node(&mut self, style: Style) -> Result<NodeId, LayoutError> {
        let node = self
            .taffy
            .new_leaf(style)
            .map_err(LayoutError::from_taffy)?;
        self.live.insert(node);
        Ok(node)
    }

    /// Creates a new layout node with context for custom measurement.
    ///
    /// Nodes created with context will have their measure function called
    /// during layout to determine their size based on available space.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub(crate) fn create_node_with_context(
        &mut self,
        style: Style,
        context: NodeContext,
    ) -> Result<NodeId, LayoutError> {
        let node = self
            .taffy
            .new_leaf_with_context(style, context)
            .map_err(LayoutError::from_taffy)?;
        self.live.insert(node);
        Ok(node)
    }

    /// Creates a new layout node with children.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub(crate) fn create_node_with_children(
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
            if self.live.contains(&child)
                && let Some(old_parent) = self.taffy.parent(child)
            {
                let _ = self.taffy.remove_child(old_parent, child);
            }
        }
        let node = self
            .taffy
            .new_with_children(style, children)
            .map_err(LayoutError::from_taffy)?;
        self.live.insert(node);
        Ok(node)
    }

    /// Updates the style of an existing node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the style could not be set
    /// (e.g., if the node doesn't exist).
    pub(crate) fn set_style(&mut self, node: NodeId, style: Style) -> Result<(), LayoutError> {
        self.taffy
            .set_style(node, style)
            .map_err(LayoutError::from_taffy)?;
        Ok(())
    }

    /// Computes the layout for a tree starting at the given root.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the layout computation failed.
    pub(crate) fn compute(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
    ) -> Result<(), LayoutError> {
        self.taffy
            .compute_layout(root, available_space)
            .map_err(LayoutError::from_taffy)?;
        self.round_tree(root);
        Ok(())
    }

    // Erase `M` before entering Taffy so `compute_layout_with_measure` (and
    // Taffy's grid track-sizing iterators) monomorphize once inside `lumina`
    // rather than in every downstream crate and mock-measurer test binary.
    pub(in crate::layout) fn compute_with_dyn_text_measurer(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        measurer: &mut dyn super::TextMeasurer,
    ) -> Result<(), LayoutError> {
        self.taffy
            .compute_layout_with_measure(
                root,
                available_space,
                |inputs, _node_id, node_context, style| {
                    // `compute_leaf_layout` applies the leaf's own size, min/max,
                    // padding, and border around the measured content; the
                    // closure only sizes the content. Lumina has no `calc()`
                    // lengths, so the calc resolver never runs.
                    taffy::compute::compute_leaf_layout(
                        inputs,
                        style,
                        |_, _| 0.0,
                        |known_dimensions, available_space| {
                            let (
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
                                ls,
                            ) = match node_context {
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
                                }) => (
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
                                    0.0,
                                ),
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
                                    letter_spacing,
                                }) => (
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
                                    *letter_spacing,
                                ),
                                None => {
                                    // No context or non-text node - return zero size
                                    return Size {
                                        width: 0.0,
                                        height: 0.0,
                                    };
                                }
                            };

                            // The width a wrapping run breaks at: the width taffy
                            // has already settled on when it has one (a stretched
                            // or flexed box asking for its height), else the space
                            // on offer.
                            let max_width = if *wrap {
                                known_dimensions.width.or(match available_space.width {
                                    AvailableSpace::Definite(w) => Some(w),
                                    AvailableSpace::MinContent => Some(0.0),
                                    AvailableSpace::MaxContent => None,
                                })
                            } else {
                                None
                            };

                            let fw = *font_weight;
                            let ff = font_family.as_deref();
                            let fs = *font_style;
                            let feats = font_features.as_ref();
                            let mut do_measure = |w_opt| {
                                if spans.is_empty() && fs.is_none() && feats.is_none() && ls == 0.0
                                {
                                    measurer.measure_text(
                                        text,
                                        *font_size,
                                        *line_height,
                                        w_opt,
                                        fw,
                                        ff,
                                    )
                                } else {
                                    measurer.measure_text_styled(
                                        text,
                                        spans,
                                        *font_size,
                                        *line_height,
                                        w_opt,
                                        fw,
                                        ff,
                                        fs,
                                        feats,
                                        ls,
                                    )
                                }
                            };

                            // A run only re-measures where it truly wraps: a
                            // width it fits on one line is answered by the
                            // pre-pass, and its longest word is measured once.
                            // Taffy probes each leaf several times per layout,
                            // so this is what keeps hugging text at one measure.
                            let (w, h) = match max_width {
                                None => *intrinsic,
                                Some(w) if w + 0.5 >= intrinsic.0 => *intrinsic,
                                Some(w) if w <= 0.0 => {
                                    *min_content.get_or_insert_with(|| do_measure(Some(0.0)))
                                }
                                Some(w) => do_measure(Some(w)),
                            };
                            let width = known_dimensions.width.unwrap_or(w);
                            let height = known_dimensions
                                .height
                                .unwrap_or_else(|| cap_lines(h, *line_height, *max_lines));

                            Size { width, height }
                        },
                    )
                },
            )
            .map_err(LayoutError::from_taffy)?;
        self.round_tree(root);
        Ok(())
    }

    /// Returns the parent of a node, or `None` if it has no parent.
    ///
    /// Total over node existence: a node that is no longer in the tree reads
    /// as having no parent rather than panicking inside taffy's slotmap. See
    /// the `live` field for why this matters.
    pub(crate) fn parent(&self, node: NodeId) -> Option<NodeId> {
        if !self.live.contains(&node) {
            return None;
        }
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
    pub(crate) fn remove_node(&mut self, node: NodeId) -> Result<NodeId, LayoutError> {
        // Idempotent: a node can surface in an orphan set more than once
        // (e.g. `patch_subtree` drains its orphans into a `Vec`), and a second
        // `taffy.remove` of the same id panics on the freed slotmap key.
        if !self.live.remove(&node) {
            return Ok(node);
        }
        self.rounded.remove(&node);
        self.taffy.remove(node).map_err(LayoutError::from_taffy)
    }

    /// Sets the children of an existing node, replacing any previous children.
    ///
    /// This handles reparenting automatically — Taffy internally detaches
    /// nodes from their old parent.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the children could not be set.
    pub(crate) fn set_children(
        &mut self,
        parent: NodeId,
        children: &[NodeId],
    ) -> Result<(), LayoutError> {
        self.taffy
            .set_children(parent, children)
            .map_err(LayoutError::from_taffy)?;
        Ok(())
    }

    /// Returns the style of an existing node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub(crate) fn style(&self, node: NodeId) -> Result<&Style, LayoutError> {
        self.taffy
            .style(node)
            .map_err(|_| LayoutError::NodeNotFound(LayoutNodeId::from_taffy(node)))
    }

    /// Sets the context of an existing node (e.g., for wrapping text).
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the context could not be set.
    pub(crate) fn set_node_context(
        &mut self,
        node: NodeId,
        context: Option<NodeContext>,
    ) -> Result<(), LayoutError> {
        self.taffy
            .set_node_context(node, context)
            .map_err(LayoutError::from_taffy)?;
        Ok(())
    }

    /// Returns the total number of nodes in the Taffy tree.
    #[cfg(test)]
    pub(crate) fn total_node_count(&self) -> usize {
        self.taffy.total_node_count()
    }

    /// Returns the computed layout for a node.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub(crate) fn get_layout(&self, node: NodeId) -> Result<&taffy::Layout, LayoutError> {
        if !self.live.contains(&node) {
            return Err(LayoutError::NodeNotFound(LayoutNodeId::from_taffy(node)));
        }
        if let Some(layout) = self.rounded.get(&node) {
            return Ok(layout);
        }
        self.taffy
            .layout(node)
            .map_err(|_| LayoutError::NodeNotFound(LayoutNodeId::from_taffy(node)))
    }

    /// Returns the unrounded Taffy layout for a node.
    ///
    /// Unlike [`get_layout`](Self::get_layout), whose sizes include cumulative
    /// pixel-rounding adjustments that can flip by 1 px whenever an ancestor
    /// translates by a fractional pixel, this returns the exact floating-point
    /// layout computed before rounding.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeNotFound`] if the node doesn't exist.
    pub(crate) fn get_unrounded_layout(&self, node: NodeId) -> Result<&taffy::Layout, LayoutError> {
        if !self.live.contains(&node) {
            return Err(LayoutError::NodeNotFound(LayoutNodeId::from_taffy(node)));
        }
        self.taffy
            .layout(node)
            .map_err(|_| LayoutError::NodeNotFound(LayoutNodeId::from_taffy(node)))
    }

    /// Runs Taffy's cumulative pixel-rounding pass through [`SafeRoundTree`],
    /// populating [`Self::rounded`] in physical pixels (scaled by
    /// `self.scale_factor`) without indexing stale hoisted child keys.
    fn round_tree(&mut self, root: NodeId) {
        self.rounded.clear();
        if !self.live.contains(&root) {
            return;
        }
        let scale = self.scale_factor;
        let scaled = (scale - 1.0).abs() > f32::EPSILON;
        let mut adapter = SafeRoundTree {
            taffy: &self.taffy,
            live: &self.live,
            rounded: &mut self.rounded,
            scale: if scaled { scale } else { 1.0 },
            inv_scale: if scaled { 1.0 / scale } else { 1.0 },
            scaled,
        };
        taffy::round_layout(&mut adapter, root);
    }
}

impl Default for Layout {
    fn default() -> Self {
        Self::new()
    }
}

/// [`taffy::RoundTree`] adapter over [`TaffyTree`] that guards against stale
/// `hoisted_children` entries left behind on nodes that became leaves or
/// hidden (`Display::None`) in Taffy 0.16.1 (`DioxusLabs/taffy#1357`).
struct SafeRoundTree<'a> {
    taffy: &'a TaffyTree<NodeContext>,
    live: &'a HashSet<NodeId>,
    rounded: &'a mut FastHashMap<NodeId, taffy::Layout>,
    scale: f32,
    inv_scale: f32,
    scaled: bool,
}

#[inline]
fn scale_taffy_layout(layout: taffy::Layout, factor: f32) -> taffy::Layout {
    let scale_size = |s: taffy::Size<f32>| taffy::Size {
        width: s.width * factor,
        height: s.height * factor,
    };
    let scale_rect = |r: taffy::Rect<f32>| taffy::Rect {
        left: r.left * factor,
        right: r.right * factor,
        top: r.top * factor,
        bottom: r.bottom * factor,
    };
    let overflow = layout.scrollable_overflow_rect;
    taffy::Layout {
        order: layout.order,
        location: taffy::Point {
            x: layout.location.x * factor,
            y: layout.location.y * factor,
        },
        size: scale_size(layout.size),
        scrollbar_size: scale_size(layout.scrollbar_size),
        border: scale_rect(layout.border),
        padding: scale_rect(layout.padding),
        margin: scale_rect(layout.margin),
        scrollable_overflow_rect: taffy::ScrollableOverflow::new(
            scale_rect(overflow.rect()),
            overflow.is_reversed(),
        ),
    }
}

impl SafeRoundTree<'_> {
    fn valid_hoisted_iter(&self, node_id: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let is_hidden = self
            .taffy
            .style(node_id)
            .is_ok_and(|s| s.display == taffy::Display::None);
        let slice = if is_hidden || self.taffy.child_count(node_id) == 0 {
            &[][..]
        } else {
            self.taffy.hoisted_children(node_id).unwrap_or(&[])
        };
        slice
            .iter()
            .copied()
            .filter(move |&child| is_live_descendant(self.taffy, self.live, child, node_id))
    }
}

fn is_live_descendant(
    taffy: &TaffyTree<NodeContext>,
    live: &HashSet<NodeId>,
    mut node: NodeId,
    ancestor: NodeId,
) -> bool {
    if !live.contains(&node) {
        return false;
    }
    while let Some(parent) = taffy.parent(node) {
        if parent == ancestor {
            return true;
        }
        if !live.contains(&parent) {
            return false;
        }
        node = parent;
    }
    false
}

impl taffy::TraversePartialTree for SafeRoundTree<'_> {
    type ChildIter<'a>
        = <TaffyTree<NodeContext> as taffy::TraversePartialTree>::ChildIter<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn child_ids(&self, parent_node_id: NodeId) -> Self::ChildIter<'_> {
        self.taffy.child_ids(parent_node_id)
    }

    #[inline(always)]
    fn child_count(&self, parent_node_id: NodeId) -> usize {
        self.taffy.child_count(parent_node_id)
    }

    #[inline(always)]
    fn get_child_id(&self, parent_node_id: NodeId, child_index: usize) -> NodeId {
        self.taffy.get_child_id(parent_node_id, child_index)
    }
}

impl taffy::TraverseTree for SafeRoundTree<'_> {}

impl taffy::RoundTree for SafeRoundTree<'_> {
    #[inline(always)]
    fn get_unrounded_layout(&self, node_id: NodeId) -> taffy::Layout {
        let layout = *self.taffy.unrounded_layout(node_id);
        if self.scaled {
            scale_taffy_layout(layout, self.scale)
        } else {
            layout
        }
    }

    #[inline(always)]
    fn set_final_layout(&mut self, node_id: NodeId, layout: &taffy::Layout) {
        let final_layout = if self.scaled {
            scale_taffy_layout(*layout, self.inv_scale)
        } else {
            *layout
        };
        self.rounded.insert(node_id, final_layout);
    }

    #[inline(always)]
    fn is_out_of_flow(&self, node_id: NodeId) -> bool {
        self.taffy
            .style(node_id)
            .is_ok_and(|s| s.position.is_out_of_flow() && s.display != taffy::Display::None)
    }

    #[inline(always)]
    fn hoisted_child_count(&self, node_id: NodeId) -> usize {
        self.valid_hoisted_iter(node_id).count()
    }

    #[inline(always)]
    fn get_hoisted_child_id(&self, node_id: NodeId, index: usize) -> NodeId {
        self.valid_hoisted_iter(node_id)
            .nth(index)
            .unwrap_or_else(|| unreachable!("hoisted child index {index} out of bounds"))
    }
}

#[cfg(test)]
mod liveness_tests {
    use super::*;

    fn style() -> Style {
        Style::default()
    }

    /// Querying the parent of a node that has already been removed must not
    /// panic. Taffy's `parent()` indexes a slotmap directly and aborts with
    /// "invalid SlotMap key used" on a stale id; the view-tree's orphan
    /// cleanup relies on this being total. Regression for the inspector-scroll
    /// crash (`patch_subtree` → `parent()` on a freed node).
    #[test]
    fn parent_is_total_over_removed_nodes() {
        let mut layout = Layout::new();
        let child = layout.create_node(style()).expect("child");
        let parent = layout
            .create_node_with_children(style(), &[child])
            .expect("parent");

        assert_eq!(layout.parent(child), Some(parent));

        // Removing the parent detaches the child (taffy sets its parent to
        // None) but leaves the child live.
        layout.remove_node(parent).expect("remove parent");

        // The dead parent now reads as parentless instead of panicking.
        assert_eq!(layout.parent(parent), None);
        // The child survived and is now a root.
        assert_eq!(layout.parent(child), None);
    }

    /// Removing the same node twice is a no-op the second time rather than a
    /// double-free panic — the exact hazard in `patch_subtree`, whose orphan
    /// set is a `Vec` that can list one node more than once.
    #[test]
    fn remove_node_is_idempotent() {
        let mut layout = Layout::new();
        let node = layout.create_node(style()).expect("node");

        assert!(layout.remove_node(node).is_ok());
        assert!(layout.remove_node(node).is_ok());
    }

    /// A node id minted by a different tree is unknown here, so it reads as
    /// parentless rather than indexing a foreign slotmap.
    #[test]
    fn parent_of_foreign_node_is_none() {
        let mut other = Layout::new();
        let foreign = other.create_node(style()).expect("foreign");

        let here = Layout::new();
        assert_eq!(here.parent(foreign), None);
    }

    /// Regression for `DioxusLabs/taffy#1357`: when a container with an
    /// `absolute` child loses its children (becoming a leaf) and the removed
    /// child is freed, Taffy 0.16.1's `hoisted_children` keeps the dead key.
    /// Re-running layout must not panic during rounding.
    #[test]
    fn removing_absolute_child_so_parent_becomes_leaf_does_not_panic() {
        let mut layout = Layout::new();
        let abs = layout
            .create_node(Style {
                position: Position::Absolute,
                size: Size::from_lengths(20.0, 10.0),
                ..Default::default()
            })
            .expect("abs");
        let parent = layout
            .create_node_with_children(
                Style {
                    position: Position::Relative,
                    size: Size::from_lengths(100.0, 40.0),
                    ..Default::default()
                },
                &[abs],
            )
            .expect("parent");
        let root = layout
            .create_node_with_children(
                Style {
                    size: Size::from_lengths(200.0, 100.0),
                    ..Default::default()
                },
                &[parent],
            )
            .expect("root");
        let avail = Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        };

        layout.compute(root, avail).expect("first layout");
        assert_eq!(layout.get_layout(abs).expect("abs").size.width, 20.0);

        // Detach and free the absolute child so `parent` becomes a leaf.
        layout.set_children(parent, &[]).expect("clear children");
        layout.remove_node(abs).expect("remove abs");

        layout
            .compute(root, avail)
            .expect("second layout after removing absolute child");
        assert_eq!(layout.get_layout(parent).expect("parent").size.width, 100.0);
        assert!(layout.get_layout(abs).is_err());
    }

    /// Regression for `DioxusLabs/taffy#1355`: hiding a container with
    /// `Display::None` must not leave its `absolute` child with stale
    /// pre-hidden rounded coordinates.
    #[test]
    fn hiding_parent_of_absolute_child_zeroes_rounded_layout() {
        let mut layout = Layout::new();
        let abs = layout
            .create_node(Style {
                position: Position::Absolute,
                size: Size::from_lengths(20.0, 10.0),
                ..Default::default()
            })
            .expect("abs");
        let parent = layout
            .create_node_with_children(
                Style {
                    position: Position::Relative,
                    size: Size::from_lengths(100.0, 40.0),
                    ..Default::default()
                },
                &[abs],
            )
            .expect("parent");
        let avail = Size {
            width: AvailableSpace::Definite(200.0),
            height: AvailableSpace::Definite(100.0),
        };

        layout.compute(parent, avail).expect("visible layout");
        assert_eq!(layout.get_layout(abs).expect("abs").size.width, 20.0);

        layout
            .set_style(
                parent,
                Style {
                    display: Display::None,
                    position: Position::Relative,
                    size: Size::from_lengths(100.0, 40.0),
                    ..Default::default()
                },
            )
            .expect("hide parent");
        layout.compute(parent, avail).expect("hidden layout");
        assert_eq!(layout.get_layout(abs).expect("abs").size.width, 0.0);
        assert_eq!(layout.get_layout(abs).expect("abs").size.height, 0.0);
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

    /// At 2× Retina, a 6pt dot centered beside a 14.85pt line-height label
    /// must land at y = 4.5pt (9 physical px), not round up to 5.0pt (10px).
    #[test]
    fn hidpi_rounding_preserves_half_point_centering_at_2x() {
        let mut layout = Layout::new();
        layout.set_scale_factor(2.0);

        let dot = layout
            .create_node(Style {
                size: Size::from_lengths(6.0, 6.0),
                ..Default::default()
            })
            .unwrap();
        let text = layout
            .create_node(Style {
                size: Size::from_lengths(80.0, 14.85),
                ..Default::default()
            })
            .unwrap();
        let row = layout
            .create_node_with_children(
                Style {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::CENTER,
                    ..Default::default()
                },
                &[dot, text],
            )
            .unwrap();

        layout
            .compute(
                row,
                Size {
                    width: AvailableSpace::Definite(200.0),
                    height: AvailableSpace::Definite(100.0),
                },
            )
            .unwrap();

        let dot_l = layout.get_layout(dot).unwrap();
        let text_l = layout.get_layout(text).unwrap();
        assert_eq!(text_l.size.height, 15.0);
        assert_eq!(dot_l.location.y, 4.5);
        assert_eq!(dot_l.size.height, 6.0);

        let dot_mid = dot_l.location.y + dot_l.size.height * 0.5;
        let text_mid = text_l.location.y + text_l.size.height * 0.5;
        assert!(
            (dot_mid - text_mid).abs() < 1e-4,
            "dot center ({dot_mid}) must match text center ({text_mid}) at 2×"
        );
    }

    /// At fractional DPR (1.5×), cumulative device-pixel rounding keeps
    /// adjacent siblings seam-free with every edge on the physical pixel grid.
    #[test]
    fn hidpi_rounding_keeps_siblings_seam_free_at_fractional_scale() {
        let mut layout = Layout::new();
        layout.set_scale_factor(1.5);

        let make_col = |layout: &mut Layout| {
            layout
                .create_node(Style {
                    flex_grow: 1.0,
                    size: Size {
                        width: Dimension::auto(),
                        height: Dimension::length(20.0),
                    },
                    ..Default::default()
                })
                .unwrap()
        };
        let a = make_col(&mut layout);
        let b = make_col(&mut layout);
        let c = make_col(&mut layout);
        let row = layout
            .create_node_with_children(
                Style {
                    display: Display::Flex,
                    flex_direction: FlexDirection::Row,
                    size: Size::from_lengths(100.0, 20.0),
                    ..Default::default()
                },
                &[a, b, c],
            )
            .unwrap();

        layout
            .compute(
                row,
                Size {
                    width: AvailableSpace::Definite(100.0),
                    height: AvailableSpace::Definite(20.0),
                },
            )
            .unwrap();

        let la = layout.get_layout(a).unwrap();
        let lb = layout.get_layout(b).unwrap();
        let lc = layout.get_layout(c).unwrap();
        for l in [la, lb, lc] {
            let left_dev = l.location.x * 1.5;
            let right_dev = (l.location.x + l.size.width) * 1.5;
            assert!((left_dev - left_dev.round()).abs() < 1e-3);
            assert!((right_dev - right_dev.round()).abs() < 1e-3);
        }
        assert!(((la.location.x + la.size.width) - lb.location.x).abs() < 1e-4);
        assert!(((lb.location.x + lb.size.width) - lc.location.x).abs() < 1e-4);
        assert!(((lc.location.x + lc.size.width) - 100.0).abs() < 1e-4);
    }
}
