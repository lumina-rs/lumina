//! Taffy layout engine wrapper.
//!
//! This module provides a thin wrapper around the Taffy layout engine,
//! managing the layout tree and computation.

use taffy::prelude::*;

use std::collections::HashSet;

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
}

/// Layout context that manages the Taffy layout tree.
pub struct Layout {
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
    /// this set stays in lockstep with `taffy` (nothing mutates the tree
    /// through `taffy_mut`).
    live: HashSet<NodeId>,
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
    pub fn new() -> Self {
        Self {
            taffy: TaffyTree::new(),
            live: HashSet::new(),
        }
    }

    /// Creates a new layout node with the given style.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::NodeCreation`] if the node could not be created.
    pub fn create_node(&mut self, style: Style) -> Result<NodeId, LayoutError> {
        let node = self.taffy.new_leaf(style)?;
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
    pub fn create_node_with_context(
        &mut self,
        style: Style,
        context: NodeContext,
    ) -> Result<NodeId, LayoutError> {
        let node = self.taffy.new_leaf_with_context(style, context)?;
        self.live.insert(node);
        Ok(node)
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
            if self.live.contains(&child)
                && let Some(old_parent) = self.taffy.parent(child)
            {
                let _ = self.taffy.remove_child(old_parent, child);
            }
        }
        let node = self.taffy.new_with_children(style, children)?;
        self.live.insert(node);
        Ok(node)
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

    /// Computes layout using a [`TextMeasurer`](super::TextMeasurer) for text nodes.
    ///
    /// Text nodes carrying [`StyledSpan`](crate::api::StyledSpan) overrides,
    /// font style, or OpenType features are measured via
    /// [`TextMeasurer::measure_rich_text`](super::TextMeasurer::measure_rich_text);
    /// uniform plain text delegates to [`TextMeasurer::measure_text`](super::TextMeasurer::measure_text).
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError::ComputationFailed`] if layout computation failed.
    pub fn compute_with_text_measurer<M: super::TextMeasurer>(
        &mut self,
        root: NodeId,
        available_space: Size<AvailableSpace>,
        measurer: &mut M,
    ) -> Result<(), LayoutError> {
        self.taffy.compute_layout_with_measure(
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
                        let Some(NodeContext::Text {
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
                        }) = node_context
                        else {
                            // No context or non-text node - return zero size
                            return Size {
                                width: 0.0,
                                height: 0.0,
                            };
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
                            if spans.is_empty() && fs.is_none() && feats.is_none() {
                                measurer.measure_text(text, *font_size, *line_height, w_opt, fw, ff)
                            } else {
                                measurer.measure_rich_text(
                                    text,
                                    spans,
                                    *font_size,
                                    *line_height,
                                    w_opt,
                                    fw,
                                    ff,
                                    fs,
                                    feats,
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
        )?;
        Ok(())
    }

    /// Returns the parent of a node, or `None` if it has no parent.
    ///
    /// Total over node existence: a node that is no longer in the tree reads
    /// as having no parent rather than panicking inside taffy's slotmap. See
    /// the [`live`](Self::live) field for why this matters.
    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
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
    pub fn remove_node(&mut self, node: NodeId) -> Result<NodeId, LayoutError> {
        // Idempotent: a node can surface in an orphan set more than once
        // (e.g. `patch_subtree` drains its orphans into a `Vec`), and a second
        // `taffy.remove` of the same id panics on the freed slotmap key.
        if !self.live.remove(&node) {
            return Ok(node);
        }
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
