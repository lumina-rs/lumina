//! Hit testing and bounds query functions for ViewTree.
//!
//! This module contains free functions for hit testing and bounds queries,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

use crate::api::{View, ViewId};

use super::types::Rect;
use super::view_tree::ViewTree;

// ==========================================================================
// Hit Testing
// ==========================================================================

/// Finds the deepest view at the given point.
///
/// Returns the `ViewId` of the deepest (most nested) view that contains
/// the point, or `None` if no view is at that location.
///
/// If a render transform is set, the input coordinates are inverse-transformed
/// before hit testing, so clicks on a scaled/offset tree work correctly.
pub fn node_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    // Inverse-transform the test point if we have a render transform
    let (test_x, test_y) = if let Some(transform) = tree.render_transform() {
        let bounds = tree
            .cached_root_bounds()
            .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0));
        transform.inverse_transform(x, y, &bounds)?
    } else {
        (x, y)
    };

    node_at_recursive(tree, tree.root(), 0.0, 0.0, test_x, test_y)
}

fn node_at_recursive(
    tree: &ViewTree,
    view: &View,
    parent_x: f32,
    parent_y: f32,
    target_x: f32,
    target_y: f32,
) -> Option<ViewId> {
    let node = tree.get_node_for_view(view.id())?;
    let layout = tree.get_layout(node).ok()?;

    let x = parent_x + layout.location.x;
    let y = parent_y + layout.location.y;
    let bounds = Rect::new(x, y, layout.size.width, layout.size.height);

    if !bounds.contains(target_x, target_y) {
        return None;
    }

    // Apply scroll offset to children's coordinate space (matches rendering)
    let (child_x, child_y) = if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
        (x + scroll_x, y + scroll_y)
    } else {
        (x, y)
    };

    // Check children first (depth-first, deepest match wins)
    for child in &view.children {
        if let Some(child_id) = node_at_recursive(tree, child, child_x, child_y, target_x, target_y) {
            return Some(child_id);
        }
    }

    // Check if this view participates in hit testing
    // If pointer_events is false, this view doesn't count as a hit
    // (but children were already checked above)
    if !view.style.pointer_events {
        return None;
    }

    Some(view.id())
}

// ==========================================================================
// Bounds Queries
// ==========================================================================

/// Gets the bounds of a view by its ID.
pub fn get_bounds(tree: &ViewTree, view_id: ViewId) -> Option<Rect> {
    get_bounds_recursive(tree, tree.root(), 0.0, 0.0, view_id)
}

fn get_bounds_recursive(
    tree: &ViewTree,
    view: &View,
    parent_x: f32,
    parent_y: f32,
    target_id: ViewId,
) -> Option<Rect> {
    let node = tree.get_node_for_view(view.id())?;
    let layout = tree.get_layout(node).ok()?;

    let x = parent_x + layout.location.x;
    let y = parent_y + layout.location.y;

    if view.id() == target_id {
        return Some(Rect::new(x, y, layout.size.width, layout.size.height));
    }

    // Apply scroll offset to children's coordinate space (matches rendering)
    let (child_x, child_y) = if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
        (x + scroll_x, y + scroll_y)
    } else {
        (x, y)
    };

    for child in &view.children {
        if let Some(rect) = get_bounds_recursive(tree, child, child_x, child_y, target_id) {
            return Some(rect);
        }
    }

    None
}

// ==========================================================================
// Ancestor Finding
// ==========================================================================

/// Finds the nearest interactive ancestor of a view (including itself).
///
/// This is useful for hit testing composite widgets like buttons with text labels.
/// When a click lands on the text, this finds the parent button that has
/// `hover_style()`, `pressed_style()`, etc.
///
/// Returns the view itself if it is interactive, otherwise walks up the
/// tree to find the nearest interactive ancestor.
///
/// A view is interactive if it has interactive styles OR user_data
/// (e.g., tooltip/dropdown registrations).
pub fn find_interactive_ancestor(root: &View, view_id: ViewId) -> Option<ViewId> {
    find_interactive_ancestor_recursive(root, view_id)
}

fn find_interactive_ancestor_recursive(view: &View, target: ViewId) -> Option<ViewId> {
    // Check if this view is the target or contains it
    if view.id() == target {
        // Found the target - return it if interactive, otherwise None
        return if view.is_interactive() {
            Some(target)
        } else {
            None
        };
    }

    // Check children
    for child in &view.children {
        if let Some(found) = find_interactive_ancestor_recursive(child, target) {
            return Some(found);
        }
        // If target was found in this subtree but wasn't interactive,
        // check if current view is interactive
        if view_contains_recursive(child, target) {
            return if view.is_interactive() {
                Some(view.id())
            } else {
                None
            };
        }
    }

    None
}

fn view_contains_recursive(view: &View, target: ViewId) -> bool {
    if view.id() == target {
        return true;
    }
    view.children
        .iter()
        .any(|c| view_contains_recursive(c, target))
}

/// Finds the nearest scrollable ancestor of a view (including itself).
///
/// This is useful for scroll event bubbling. When a scroll event lands on
/// a child view (like a list item), this finds the parent container that
/// has an `on_scroll` handler.
///
/// Returns the view itself if it has a scroll handler, otherwise walks up
/// the tree to find the nearest scrollable ancestor.
pub fn find_scrollable_ancestor(root: &View, view_id: ViewId) -> Option<ViewId> {
    find_scrollable_ancestor_recursive(root, view_id)
}

fn find_scrollable_ancestor_recursive(view: &View, target: ViewId) -> Option<ViewId> {
    // Check if this view is the target
    if view.id() == target {
        // Found the target - return it if scrollable, otherwise None
        return if view.has_scroll_handler() {
            Some(target)
        } else {
            None
        };
    }

    // Check children
    for child in &view.children {
        if let Some(found) = find_scrollable_ancestor_recursive(child, target) {
            return Some(found);
        }
        // If target was found in this subtree but wasn't scrollable,
        // check if current view is scrollable
        if view_contains_recursive(child, target) {
            return if view.has_scroll_handler() {
                Some(view.id())
            } else {
                None
            };
        }
    }

    None
}

// ==========================================================================
// Compound Queries
// ==========================================================================

/// Hit tests and returns the nearest scrollable view at the given position.
///
/// Unlike [`node_at`] which returns the deepest view,
/// this returns the nearest scrollable ancestor, making it suitable for
/// scroll event dispatch when scrolling over child elements.
pub fn scrollable_view_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    let hit = node_at(tree, x, y)?;
    find_scrollable_ancestor(tree.root(), hit)
}

/// Hit tests and returns the nearest interactive view at the given position.
///
/// Unlike [`node_at`] which returns the deepest view,
/// this returns the nearest interactive ancestor, making it suitable for
/// determining which button/control was clicked even when clicking on
/// child elements like text labels.
pub fn interactive_view_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    let hit = node_at(tree, x, y)?;
    find_interactive_ancestor(tree.root(), hit)
}

/// Hit tests and returns the stable key of the nearest interactive view.
///
/// This is designed for use with [`InteractionContext`](super::InteractionContext).
/// Returns the stable key of the interactive view at the given position,
/// or `None` if no interactive view was hit or it has no key.
pub fn interactive_key_at(tree: &ViewTree, x: f32, y: f32) -> Option<&str> {
    let view_id = interactive_view_at(tree, x, y)?;
    let view = tree.find_view(view_id)?;
    view.get_key()
}

// ==========================================================================
// View Iteration
// ==========================================================================

/// Iterates over all views in the tree, calling the provided function for each.
///
/// Views are visited in depth-first pre-order (parent before children).
/// This is useful for initializing state or collecting information about
/// all views in the tree.
pub fn for_each_view<F>(root: &View, mut f: F)
where
    F: FnMut(&View),
{
    for_each_view_recursive(root, &mut f);
}

fn for_each_view_recursive<F>(view: &View, f: &mut F)
where
    F: FnMut(&View),
{
    f(view);
    for child in &view.children {
        for_each_view_recursive(child, f);
    }
}
