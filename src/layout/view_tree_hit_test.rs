//! Hit testing and bounds query functions for ViewTree.
//!
//! This module contains free functions for hit testing and bounds queries,
//! extracted from view_tree.rs for maintainability. All functions take
//! `&ViewTree` as a parameter and the public API remains on ViewTree itself.

#![allow(clippy::too_many_arguments)]

use crate::api::{Style, View, ViewId};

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
///
/// Per-view paint transforms are honored the way the render walks apply
/// them: `subtree_scale`, per-node [`NodeTransform`](super::types::NodeTransform)s,
/// scroll offsets, [`Style::translation`], and planar [`Style::rotation`]
/// (about [`Style::transform_origin`]). Translation and planar 2D rotation
/// cascade to children; 3D rotation and perspective stay paint-only and fall
/// back to the flat layout rect. Outward [`Style::hit_slop`] expands a view's
/// own hit rect (scaled with its rendered scale) without changing layout or
/// clipping bounds.
pub fn node_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    let (test_x, test_y) = window_to_tree(tree, x, y)?;

    // The viewport clips the root the way Overflow::Hidden clips a subtree.
    node_at_recursive(tree, tree.root(), PaintFrame::ROOT, test_x, test_y, true)
}

/// Maps a window-space point into the tree's layout space by undoing the
/// tree-level render transform — the offset an overlay layer paints at, or a
/// screen transition's slide. Layout and rendered bounds are tree-local, so
/// anything comparing a pointer position against them (hit testing, a
/// handler's local coordinates) goes through here first.
///
/// Returns `None` when the transform's scale is zero: nothing is painted, so
/// no point maps in.
pub(super) fn window_to_tree(tree: &ViewTree, x: f32, y: f32) -> Option<(f32, f32)> {
    match tree.render_transform() {
        Some(transform) => transform.inverse_transform(x, y, &transform_pivot_bounds(tree)),
        None => Some((x, y)),
    }
}

/// The inverse of [`window_to_tree`]: where a tree-local point is painted.
pub(super) fn tree_to_window(tree: &ViewTree, x: f32, y: f32) -> (f32, f32) {
    match tree.render_transform() {
        Some(transform) => transform.apply_scale(x, y, &transform_pivot_bounds(tree)),
        None => (x, y),
    }
}

/// The bounds the tree transform scales about when it names no pivot.
fn transform_pivot_bounds(tree: &ViewTree) -> Rect {
    tree.cached_root_bounds()
        .unwrap_or(Rect::new(0.0, 0.0, 100.0, 100.0))
}

fn node_at_recursive(
    tree: &ViewTree,
    view: &View,
    frame: PaintFrame,
    target_x: f32,
    target_y: f32,
    is_root: bool,
) -> Option<ViewId> {
    // Inert views and all their descendants never receive pointer hits, even
    // when `hit_slop` is configured.
    if view.style.inert {
        return None;
    }

    // Opacity is deliberately not part of the placement: it never gates hits
    // (CSS `opacity:0` ≠ `pointer-events:none`), and a faded-out view that
    // should stop responding is an out-of-tree exit ghost, which `node_at`
    // never visits.
    let Placement {
        bounds,
        scale,
        rotation,
        children,
    } = place(tree, view, &view.style, frame, ScrollPose::Current)?;

    // Test against the view's box counter-rotated by its accumulated planar
    // rotation about its painted center (`bounds` is centered on that pivot).
    let (test_x, test_y) = if rotation != 0.0 {
        let (ox, oy) = (
            bounds.x + bounds.width * 0.5,
            bounds.y + bounds.height * 0.5,
        );
        rotate_about(target_x, target_y, ox, oy, -rotation)
    } else {
        (target_x, target_y)
    };
    let inside_bounds = bounds.contains(test_x, test_y);

    // The root is always clipped to the viewport, including any hit slop.
    if is_root && !inside_bounds {
        return None;
    }

    let [slop_t, slop_r, slop_b, slop_l] = view.style.hit_slop_insets();
    let inside_hit_bounds = if slop_t == 0.0 && slop_r == 0.0 && slop_b == 0.0 && slop_l == 0.0 {
        inside_bounds
    } else {
        let hit_bounds = Rect::new(
            bounds.x - slop_l * scale,
            bounds.y - slop_t * scale,
            bounds.width + (slop_l + slop_r) * scale,
            bounds.height + (slop_t + slop_b) * scale,
        );
        hit_bounds.contains(test_x, test_y)
    };

    // A clipping view — Overflow::Hidden/Scroll, or the root under the
    // viewport — hides children painted outside its box, so only recurse into
    // children when unclipped or inside `bounds`. The view's own `hit_slop`
    // overhang still hits below (while ancestor clips prevent it from escaping
    // an enclosing clipping container).
    let clips_children = is_root || view.style.overflow.clips();
    if !clips_children || inside_bounds {
        // Perspective (Style::perspective) is paint-only and deliberately absent
        // here: a projected subtree hit-tests against its flat layout rects,
        // matching how rotation_3d is treated. Projected-bounds hit-testing is
        // a named follow-up in the perspective transform plan.
        //
        // Visit children topmost-first, in the order the paint walk stacks
        // them: a higher `z_index` paints above its siblings, equal z keeps
        // tree order with later siblings on top (CSS stacking). Hitting in any
        // other order would let a sibling shadow a view that visibly covers it.
        let hit_child =
            |child: &View| node_at_recursive(tree, child, children, target_x, target_y, false);
        let siblings_differ_in_z = view
            .children
            .windows(2)
            .any(|pair| pair[0].style.z_index != pair[1].style.z_index);
        if siblings_differ_in_z {
            let mut by_paint_order: Vec<&View> = view.children.iter().collect();
            by_paint_order.sort_by(|a, b| a.style.z_index.total_cmp(&b.style.z_index));
            for child in by_paint_order.into_iter().rev() {
                if let Some(child_id) = hit_child(child) {
                    return Some(child_id);
                }
            }
        } else {
            for child in view.children.iter().rev() {
                if let Some(child_id) = hit_child(child) {
                    return Some(child_id);
                }
            }
        }
    }

    // This view itself is only hittable if the point is within its expanded
    // hit box and pointer events are enabled.
    if !inside_hit_bounds || !view.style.pointer_events {
        return None;
    }

    Some(view.id())
}

// ==========================================================================
// Bounds Queries
// ==========================================================================

/// Gets the **layout-space** bounds of a view by its ID.
///
/// Returns the Taffy box accumulated down the tree — it deliberately applies
/// neither the whole-tree [`RenderTransform`](super::types::RenderTransform), the
/// `accumulated_scale` cascade, nor a per-node
/// [`NodeTransform`](super::types::NodeTransform). This is the coordinate space
/// presence/FLIP detection diffs against: a node mid-glide carries a transient
/// `NodeTransform` offset, and folding that offset in here would make the next
/// frame's bounds differ from the last, re-triggering the move and feeding the
/// animation back into itself. Hit-testing ([`node_at`]) is the transform-aware
/// query; this one answers "where is it laid out."
pub fn get_bounds(tree: &ViewTree, view_id: ViewId) -> Option<Rect> {
    let path = tree.view_paths.get(&view_id)?;
    let mut view = tree.root();
    let mut layout = tree.get_layout(tree.get_node_for_view(view.id())?).ok()?;
    let (mut x, mut y) = (layout.location.x, layout.location.y);

    for &index in path {
        // Apply scroll offset to children's coordinate space (matches rendering)
        if let Some((scroll_x, scroll_y)) = tree.get_scroll_offset_current(view.id()) {
            x += scroll_x;
            y += scroll_y;
        }
        view = view.children.get(index)?;
        layout = tree.get_layout(tree.get_node_for_view(view.id())?).ok()?;
        x += layout.location.x;
        y += layout.location.y;
    }

    Some(Rect::new(x, y, layout.size.width, layout.size.height))
}

/// Gets the **screen-space** bounds of a view by its ID.
///
/// Folds layout boxes through ancestor `subtree_scale`s, per-node
/// [`NodeTransform`](super::types::NodeTransform)s, scaled scroll offsets,
/// [`Style::translation`], and planar [`Style::rotation`] — the same
/// composition [`node_at`] hit-tests against — so the result is where the
/// view is actually painted. A rotated view reports the axis-aligned box of
/// its four rotated corners. This is the space pointer events live in: local
/// coordinates derived from these bounds line up with the cursor on a zoomed
/// canvas or a mid-slide toast. For layout-space bounds (what FLIP/presence
/// detection diffs), use [`get_bounds`].
pub fn get_rendered_bounds(tree: &ViewTree, view_id: ViewId) -> Option<Rect> {
    get_rendered_bounds_and_scale(tree, view_id).map(|(bounds, _)| bounds)
}

/// Tree-local rendered bounds and uniform painted scale (`Placement::scale`)
/// of `view_id`, in a single root-to-view placement walk.
pub(super) fn get_rendered_bounds_and_scale(
    tree: &ViewTree,
    view_id: ViewId,
) -> Option<(Rect, f32)> {
    let path = tree.view_paths.get(&view_id)?;
    let mut view = tree.root();
    let mut frame = PaintFrame::ROOT;

    for &index in path {
        let Placement { children, .. } =
            place(tree, view, &view.style, frame, ScrollPose::Current)?;
        frame = children;
        view = view.children.get(index)?;
    }

    let Placement {
        bounds,
        scale,
        rotation,
        ..
    } = place(tree, view, &view.style, frame, ScrollPose::Current)?;
    Some((painted_aabb(bounds, rotation), scale))
}

/// Unrotated painted bounds of `view_id` in tree-local space at scroll
/// interpolation `alpha`, matching `ScrollContainerInfo::bounds` emitted by
/// clipped scene generation.
pub(super) fn unrotated_rendered_bounds(
    tree: &ViewTree,
    view_id: ViewId,
    alpha: f32,
) -> Option<Rect> {
    let path = tree.view_paths.get(&view_id)?;
    let mut view = tree.root();
    let mut frame = PaintFrame::ROOT;
    let pose = ScrollPose::Interpolated(alpha);

    for &index in path {
        let Placement { children, .. } = place(tree, view, &view.style, frame, pose)?;
        frame = children;
        view = view.children.get(index)?;
    }

    let Placement { bounds, .. } = place(tree, view, &view.style, frame, pose)?;
    Some(bounds)
}

/// One step of a walk that reports every view's [`get_rendered_bounds`] in a
/// single pass: `view`'s screen-space box, placed in its parent's `frame`, and
/// the frame its children are placed in. Walking down from
/// [`PaintFrame::ROOT`] gives each view the box [`get_rendered_bounds`] would
/// find for it, without searching from the root once per view.
///
/// `None` when the view has no layout node; nothing below it has a box either.
#[cfg(feature = "devtools")]
pub(crate) fn rendered_placement(
    tree: &ViewTree,
    view: &View,
    frame: PaintFrame,
) -> Option<(Rect, PaintFrame)> {
    let Placement {
        bounds,
        rotation,
        children,
        ..
    } = place(tree, view, &view.style, frame, ScrollPose::Current)?;
    Some((painted_aabb(bounds, rotation), children))
}

// ==========================================================================
// Placement
// ==========================================================================

/// The painted coordinate frame a view's children are placed in: the painted
/// world-space position of local `(0, 0)`, the uniform scale, and the
/// clockwise planar rotation (radians) accumulated from rotated ancestors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PaintFrame {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) scale: f32,
    pub(super) rotation: f32,
}

impl PaintFrame {
    /// The root's frame: tree-local space, unscaled, unrotated.
    pub(crate) const ROOT: Self = Self {
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        rotation: 0.0,
    };
}

/// Where a view is painted, and the frame its children are placed in.
pub(super) struct Placement {
    /// The view's painted box before spinning by `rotation` about its center.
    /// When `rotation == 0.0`, this is the axis-aligned painted rect directly;
    /// when `rotation != 0.0`, rotating `bounds` by `rotation` about its own
    /// center gives the exact painted quad corners (accounting for any ancestor
    /// rotations and non-center `transform_origin`).
    pub(super) bounds: Rect,
    /// The scale the view itself is painted at: its parent's, times its
    /// `NodeTransform` scale.
    pub(super) scale: f32,
    /// Accumulated planar 2D rotation in radians (clockwise in y-down screen
    /// space) from rotated ancestors plus this view's own planar rotation.
    pub(super) rotation: f32,
    /// The frame for its children.
    pub(super) children: PaintFrame,
}

/// Which scroll offset a placement folds in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ScrollPose {
    /// The offset at the latest scroll step: where input lands.
    Current,
    /// The offset `alpha` of the way from the previous step to the latest,
    /// as a frame paints it.
    Interpolated(f32),
}

/// Places `view`, painted with `style`, in its parent's painted frame,
/// folding in exactly what the render walks fold: the layout location, the
/// per-node [`NodeTransform`](super::types::NodeTransform) offset and scale,
/// [`Style::translation`], planar [`Style::rotation`], then, for the children,
/// `subtree_scale` and the scroll offset. Hit testing, [`get_rendered_bounds`]
/// and the painted-region walk all place views through here, so where a view
/// is hit, where it is reported to be, and where it is sampled as painted
/// cannot disagree.
///
/// `None` when the view has no layout node yet.
pub(super) fn place(
    tree: &ViewTree,
    view: &View,
    style: &Style,
    parent: PaintFrame,
    scroll: ScrollPose,
) -> Option<Placement> {
    let node = tree.get_node_for_view(view.id())?;
    let layout = tree.get_layout(node).ok()?;

    let (nt_ox, nt_oy, scale) = match tree.render_node_transform(view) {
        Some(nt) => (nt.offset.0, nt.offset.1, parent.scale * nt.scale),
        None => (0.0, 0.0, parent.scale),
    };

    let local_dx = (layout.location.x + nt_ox) * parent.scale + style.translation[0] * scale;
    let local_dy = (layout.location.y + nt_oy) * parent.scale + style.translation[1] * scale;
    let (rx, ry) = rotate_vec(local_dx, local_dy, parent.rotation);
    let x = parent.x + rx;
    let y = parent.y + ry;
    let w = layout.size.width * scale;
    let h = layout.size.height * scale;

    let own_rot = planar_rotation(style).unwrap_or(0.0);
    let total_rot = parent.rotation + own_rot;

    // World-space position of this view's local (0, 0) after its own planar
    // rotation about `transform_origin`.
    let (frame_x, frame_y) = if own_rot != 0.0 {
        let ox = w * style.transform_origin[0];
        let oy = h * style.transform_origin[1];
        let (pdx, pdy) = rotate_vec(ox, oy, parent.rotation);
        let (odx, ody) = rotate_vec(ox, oy, total_rot);
        (x + pdx - odx, y + pdy - ody)
    } else {
        (x, y)
    };

    // Represent the view's oriented box as an axis-aligned rect centered on
    // the painted center, plus `total_rot` about that center. `Style::scale_3d`
    // scales only this view's own quad (never children) about `transform_origin`
    // before planar rotation — or about `[0.5, 0.5]` when an ancestor rotated
    // this view's frame (`view_tree_scene` centers inherited-rotation quads).
    let [sx, sy, _] = style.scale_3d_val();
    let sw = w * sx.abs();
    let sh = h * sy.abs();
    let bounds = if parent.rotation != 0.0 {
        let (hdx, hdy) = rotate_vec(w * 0.5, h * 0.5, total_rot);
        Rect::new(frame_x + hdx - sw * 0.5, frame_y + hdy - sh * 0.5, sw, sh)
    } else if own_rot != 0.0 || sx != 1.0 || sy != 1.0 {
        let ox = w * style.transform_origin[0];
        let oy = h * style.transform_origin[1];
        let (cdx, cdy) = rotate_vec((w * 0.5 - ox) * sx, (h * 0.5 - oy) * sy, own_rot);
        Rect::new(x + ox + cdx - sw * 0.5, y + oy + cdy - sh * 0.5, sw, sh)
    } else {
        Rect::new(x, y, w, h)
    };

    // subtree_scale applies to children only; scroll offsets are stored in
    // the parent's local space, so they scale and rotate with it.
    let offset = match scroll {
        ScrollPose::Current => tree.get_scroll_offset_current(view.id()),
        ScrollPose::Interpolated(alpha) => tree.get_scroll_offset_interpolated(view.id(), alpha),
    };
    let (child_x, child_y) = match offset {
        Some((scroll_x, scroll_y)) => {
            let (sdx, sdy) = rotate_vec(scroll_x * scale, scroll_y * scale, total_rot);
            (frame_x + sdx, frame_y + sdy)
        }
        None => (frame_x, frame_y),
    };

    Some(Placement {
        bounds,
        scale,
        rotation: total_rot,
        children: PaintFrame {
            x: child_x,
            y: child_y,
            scale: scale * style.subtree_scale,
            rotation: total_rot,
        },
    })
}

/// The axis-aligned box a view's own quad is painted in: `bounds`, or the
/// box around its four corners when it has a planar rotation (own or inherited).
pub(super) fn painted_aabb(bounds: Rect, rotation: f32) -> Rect {
    if rotation != 0.0 {
        rotated_aabb(
            &bounds,
            (
                bounds.x + bounds.width * 0.5,
                bounds.y + bounds.height * 0.5,
            ),
            rotation,
        )
    } else {
        bounds
    }
}

// ==========================================================================
// Paint-transform helpers
// ==========================================================================

/// Rotates a 2D displacement vector `(dx, dy)` clockwise by `angle` radians
/// (y-down screen coordinates). Returns `(dx, dy)` unchanged when `angle == 0.0`.
#[inline]
pub(super) fn rotate_vec(dx: f32, dy: f32, angle: f32) -> (f32, f32) {
    if angle == 0.0 {
        return (dx, dy);
    }
    let (sin, cos) = angle.sin_cos();
    (cos * dx - sin * dy, sin * dx + cos * dy)
}

/// The planar rotation the view's quad is painted with, if any.
///
/// Quad packing lets `rotation_3d` override `rotation`, and 3D rotation is
/// paint-only, so a view with one keeps its flat layout rect here.
pub(super) fn planar_rotation(style: &Style) -> Option<f32> {
    (style.rotation != 0.0 && style.rotation_3d_val().is_identity()).then_some(style.rotation)
}

/// Rotates a point about a pivot by `angle` radians using the vertex
/// shader's convention (y-down screen space, positive angles turn
/// clockwise). Pass the negated angle to map a screen point back into the
/// quad's unrotated frame.
fn rotate_about(px: f32, py: f32, ox: f32, oy: f32, angle: f32) -> (f32, f32) {
    let (sin, cos) = angle.sin_cos();
    let dx = px - ox;
    let dy = py - oy;
    (ox + cos * dx - sin * dy, oy + sin * dx + cos * dy)
}

/// Axis-aligned box enclosing `bounds` rotated by `angle` about `origin`.
pub(super) fn rotated_aabb(bounds: &Rect, origin: (f32, f32), angle: f32) -> Rect {
    let corners = [
        (bounds.x, bounds.y),
        (bounds.right(), bounds.y),
        (bounds.x, bounds.bottom()),
        (bounds.right(), bounds.bottom()),
    ];
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    let (mut max_x, mut max_y) = (f32::NEG_INFINITY, f32::NEG_INFINITY);
    for (cx, cy) in corners {
        let (rx, ry) = rotate_about(cx, cy, origin.0, origin.1, angle);
        min_x = min_x.min(rx);
        min_y = min_y.min(ry);
        max_x = max_x.max(rx);
        max_y = max_y.max(ry);
    }
    Rect::new(min_x, min_y, max_x - min_x, max_y - min_y)
}

// ==========================================================================
// Ancestor Paths
// ==========================================================================

/// The view and its ancestors, deepest first, ending at the root.
///
/// Empty when the view is not in the tree. O(depth) through the `view_paths`
/// index. Every pointer dispatch walks one of these: an event the view under
/// the pointer does not handle continues to the next entry.
pub(super) fn path_to_root(tree: &ViewTree, view_id: ViewId) -> Vec<ViewId> {
    let Some(indices) = tree.view_paths.get(&view_id) else {
        return Vec::new();
    };
    let mut path = Vec::with_capacity(indices.len() + 1);
    let mut node = tree.root();
    path.push(node.id());
    for &i in indices {
        match node.children.get(i) {
            Some(child) => {
                node = child;
                path.push(node.id());
            }
            None => return Vec::new(),
        }
    }
    path.reverse();
    path
}

/// The hit path at a window-space point: the deepest view under it (see
/// [`node_at`]), then its ancestors up to the root. Empty on a miss.
pub(super) fn hit_path(tree: &ViewTree, x: f32, y: f32) -> Vec<ViewId> {
    node_at(tree, x, y)
        .map(|hit| path_to_root(tree, hit))
        .unwrap_or_default()
}

/// The nearest view on `view_id`'s path to the root (itself included) that
/// satisfies `pred`.
fn nearest_on_path(
    tree: &ViewTree,
    view_id: ViewId,
    pred: impl Fn(&View) -> bool,
) -> Option<ViewId> {
    path_to_root(tree, view_id)
        .into_iter()
        .find(|&id| tree.view_at(id).is_some_and(&pred))
}

/// Finds the nearest interactive ancestor of a view (including itself).
///
/// Hover resolves to this view: a label inside a button hovers the button.
/// Pointer dispatch does not use it — presses, clicks and moves walk the
/// whole hit path, so a view that is interactive only for hover (a tooltip
/// trigger, a hover-styled box) never takes an event from the ancestor that
/// handles it.
pub fn find_interactive_ancestor(tree: &ViewTree, view_id: ViewId) -> Option<ViewId> {
    nearest_on_path(tree, view_id, View::is_interactive)
}

/// Finds the nearest scrollable ancestor of a view (including itself).
///
/// This is useful for scroll event bubbling. When a scroll event lands on
/// a child view (like a list item), this finds the parent container that
/// has an `on_scroll` handler.
pub fn find_scrollable_ancestor(tree: &ViewTree, view_id: ViewId) -> Option<ViewId> {
    nearest_on_path(tree, view_id, View::has_scroll_handler)
}

/// Finds the nearest ancestor (including itself) that has a magnify handler.
///
/// Used for pinch-to-zoom event bubbling.
pub fn find_magnifiable_ancestor(tree: &ViewTree, view_id: ViewId) -> Option<ViewId> {
    nearest_on_path(tree, view_id, View::has_magnify_handler)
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
    find_scrollable_ancestor(tree, hit)
}

/// Hit tests and returns the nearest magnifiable view at the given position.
///
/// Unlike [`node_at`] which returns the deepest view,
/// this returns the nearest ancestor with an `on_magnify` handler, suitable
/// for pinch-to-zoom event dispatch.
pub fn magnifiable_view_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    let hit = node_at(tree, x, y)?;
    find_magnifiable_ancestor(tree, hit)
}

/// Hit tests and returns the nearest interactive view at the given position:
/// the view hover resolves to (see [`find_interactive_ancestor`]).
pub fn interactive_view_at(tree: &ViewTree, x: f32, y: f32) -> Option<ViewId> {
    let hit = node_at(tree, x, y)?;
    find_interactive_ancestor(tree, hit)
}

/// Hit tests and returns the stable key of the nearest interactive view.
///
/// This is designed for use with [`InteractionContext`](super::InteractionContext).
/// Returns the stable key of the interactive view at the given position,
/// or `None` if no interactive view was hit or it has no key.
pub fn interactive_key_at(tree: &ViewTree, x: f32, y: f32) -> Option<&str> {
    let view_id = interactive_view_at(tree, x, y)?;
    let view = tree.view_at(view_id)?;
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

/// Visits every view, in the order of [`for_each_view`], with the key of its
/// interaction group: the nearest ancestor marked
/// [`View::interaction_group`], if any.
pub(super) fn for_each_view_with_group<'a, F>(root: &'a View, mut f: F)
where
    F: FnMut(&'a View, Option<&'a str>),
{
    fn visit<'a, F>(view: &'a View, group: Option<&'a str>, f: &mut F)
    where
        F: FnMut(&'a View, Option<&'a str>),
    {
        f(view, group);
        let group = if view.interaction_group {
            view.get_key()
        } else {
            group
        };
        for child in &view.children {
            visit(child, group, f);
        }
    }
    visit(root, None, &mut f);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;
    use crate::api::events::EventResult;
    use crate::api::{Style, View};

    // ======================================================================
    // node_at
    // ======================================================================

    #[test]
    fn node_at_finds_root() {
        let root = View::new().style(Style::new().width(200.0).height(200.0));
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(node_at(&tree, 100.0, 100.0), Some(root_id));
    }

    /// Two overlapping siblings: the earlier one paints on top through
    /// `z_index`, so it must take the hit — what you see is what you hit.
    #[test]
    fn node_at_follows_z_index_over_sibling_order() {
        let raised = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.position = crate::api::Position::Absolute;
            s.z_index = 10.0;
            s
        });
        let raised_id = raised.id();
        let later = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.position = crate::api::Position::Absolute;
            s
        });
        let later_id = later.id();

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(raised)
            .child(later);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(node_at(&tree, 50.0, 50.0), Some(raised_id));

        // Equal z keeps tree order: the later sibling is on top.
        let first = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.position = crate::api::Position::Absolute;
            s
        });
        let second = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.position = crate::api::Position::Absolute;
            s
        });
        let second_id = second.id();
        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(first)
            .child(second);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        assert_eq!(node_at(&tree, 50.0, 50.0), Some(second_id));
        assert_ne!(later_id, second_id);
    }

    #[test]
    fn node_at_returns_none_outside() {
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(node_at(&tree, 200.0, 200.0).is_none());
    }

    #[test]
    fn node_at_finds_deepest_child() {
        let grandchild = View::new().style(Style::new().width(30.0).height(30.0));
        let grandchild_id = grandchild.id();

        let child = View::new()
            .style(Style::new().width(60.0).height(60.0))
            .child(grandchild);

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(child);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // (15, 15) should be inside grandchild
        assert_eq!(node_at(&tree, 15.0, 15.0), Some(grandchild_id));
    }

    #[test]
    fn node_at_respects_pointer_events_false() {
        let overlay = View::new().with_style(|mut s| {
            s.width = 100.0.into();
            s.height = 100.0.into();
            s.pointer_events = false;
            s
        });

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(overlay);

        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Click in the overlay area — overlay has pointer_events=false,
        // so we should get root (it still has pointer_events=true by default)
        assert_eq!(node_at(&tree, 50.0, 50.0), Some(root_id));
    }

    #[test]
    fn node_at_pointer_events_false_children_still_hit() {
        let child = View::new().style(Style::new().width(30.0).height(30.0));
        let child_id = child.id();

        let container = View::new()
            .with_style(|mut s| {
                s.width = 100.0.into();
                s.height = 100.0.into();
                s.pointer_events = false;
                s
            })
            .child(child);

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(container);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Child still has pointer_events=true, so it should be hit
        assert_eq!(node_at(&tree, 15.0, 15.0), Some(child_id));
    }

    // ======================================================================
    // inert
    // ======================================================================

    #[test]
    fn inert_skips_entire_subtree() {
        let child = View::new().style(Style::new().width(30.0).height(30.0));

        let container = View::new()
            .style(Style::new().width(100.0).height(100.0).inert())
            .child(child);

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .child(container);

        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Click in the child area — inert container skips the entire subtree,
        // so we should fall through to root
        assert_eq!(node_at(&tree, 15.0, 15.0), Some(root_id));

        // Click in the container area outside child — also falls through to root
        assert_eq!(node_at(&tree, 50.0, 50.0), Some(root_id));
    }

    #[test]
    fn inert_does_not_affect_siblings() {
        let inert_child = View::new().style(Style::new().width(100.0).height(100.0).inert());

        let normal_child = View::new().style(Style::new().width(100.0).height(100.0));
        let normal_id = normal_child.id();

        let root = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .children(vec![inert_child, normal_child]);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // normal_child is positioned after inert_child in the row layout.
        // With row direction and both 100px wide, normal_child starts at x=100.
        assert_eq!(node_at(&tree, 150.0, 50.0), Some(normal_id));
    }

    // ======================================================================
    // get_bounds
    // ======================================================================

    #[test]
    fn get_bounds_returns_correct_rect() {
        let child = View::new().style(Style::new().width(80.0).height(40.0));
        let child_id = child.id();

        let root = View::new()
            .style(
                Style::new()
                    .width(200.0)
                    .height(200.0)
                    .padding(Space::Px(10.0)),
            )
            .child(child);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let bounds = get_bounds(&tree, child_id).unwrap();
        assert_eq!(bounds.x, 10.0);
        assert_eq!(bounds.y, 10.0);
        assert_eq!(bounds.width, 80.0);
        assert_eq!(bounds.height, 40.0);
    }

    #[test]
    fn get_bounds_returns_none_for_unknown_id() {
        let root = View::new().style(Style::new().width(100.0).height(100.0));
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(get_bounds(&tree, ViewId(999999)).is_none());
    }

    // ======================================================================
    // find_interactive_ancestor
    // ======================================================================

    #[test]
    fn find_interactive_ancestor_self_interactive() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        assert_eq!(
            find_interactive_ancestor(&ViewTree::new(root).expect("tree"), btn_id),
            Some(btn_id)
        );
    }

    #[test]
    fn find_interactive_ancestor_returns_parent() {
        let label = View::new().style(Style::new().width(80.0).height(20.0));
        let label_id = label.id();

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .child(label);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        // Label is not interactive, but parent btn is
        assert_eq!(
            find_interactive_ancestor(&ViewTree::new(root).expect("tree"), label_id),
            Some(btn_id)
        );
    }

    #[test]
    fn find_interactive_ancestor_none_when_no_interactive() {
        let plain = View::new().style(Style::new().width(100.0).height(50.0));
        let plain_id = plain.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(plain);

        assert!(find_interactive_ancestor(&ViewTree::new(root).expect("tree"), plain_id).is_none());
    }

    #[test]
    fn find_interactive_ancestor_returns_none_for_unknown_id() {
        let root = View::new().style(Style::new().width(400.0).height(300.0));

        assert!(
            find_interactive_ancestor(&ViewTree::new(root).expect("tree"), ViewId(999999))
                .is_none()
        );
    }

    // ======================================================================
    // find_scrollable_ancestor
    // ======================================================================

    #[test]
    fn find_scrollable_ancestor_self_scrollable() {
        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(|_| EventResult::Consume);
        let scroller_id = scroller.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        assert_eq!(
            find_scrollable_ancestor(&ViewTree::new(root).expect("tree"), scroller_id),
            Some(scroller_id)
        );
    }

    #[test]
    fn find_scrollable_ancestor_returns_parent() {
        let item = View::new().style(Style::new().width(100.0).height(30.0));
        let item_id = item.id();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(|_| EventResult::Consume)
            .child(item);
        let scroller_id = scroller.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        assert_eq!(
            find_scrollable_ancestor(&ViewTree::new(root).expect("tree"), item_id),
            Some(scroller_id)
        );
    }

    #[test]
    fn find_scrollable_ancestor_none_when_no_scrollable() {
        let child = View::new().style(Style::new().width(100.0).height(50.0));
        let child_id = child.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        assert!(find_scrollable_ancestor(&ViewTree::new(root).expect("tree"), child_id).is_none());
    }

    // ======================================================================
    // scrollable_view_at
    // ======================================================================

    #[test]
    fn scrollable_view_at_finds_scroller() {
        let item = View::new().style(Style::new().width(100.0).height(30.0));

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0))
            .on_scroll(|_| EventResult::Consume)
            .child(item);
        let scroller_id = scroller.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Click on item (within scroller) — should find scroller
        assert_eq!(scrollable_view_at(&tree, 50.0, 15.0), Some(scroller_id));
    }

    #[test]
    fn scrollable_view_at_returns_none_without_scroller() {
        let child = View::new().style(Style::new().width(100.0).height(50.0));

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(scrollable_view_at(&tree, 50.0, 25.0).is_none());
    }

    // ======================================================================
    // find_magnifiable_ancestor / magnifiable_view_at
    // ======================================================================

    #[test]
    fn find_magnifiable_ancestor_returns_self_if_magnifiable() {
        let zoom_view = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .on_magnify(|_| EventResult::Consume);
        let id = zoom_view.id();

        assert_eq!(
            find_magnifiable_ancestor(&ViewTree::new(zoom_view).expect("tree"), id),
            Some(id)
        );
    }

    #[test]
    fn find_magnifiable_ancestor_bubbles_to_parent() {
        let child = View::new().style(Style::new().width(100.0).height(50.0));
        let child_id = child.id();

        let parent = View::new()
            .style(Style::new().width(200.0).height(200.0))
            .on_magnify(|_| EventResult::Consume)
            .child(child);
        let parent_id = parent.id();

        assert_eq!(
            find_magnifiable_ancestor(&ViewTree::new(parent).expect("tree"), child_id),
            Some(parent_id)
        );
    }

    #[test]
    fn find_magnifiable_ancestor_none_when_no_handler() {
        let child = View::new().style(Style::new().width(100.0).height(50.0));
        let child_id = child.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        assert!(find_magnifiable_ancestor(&ViewTree::new(root).expect("tree"), child_id).is_none());
    }

    #[test]
    fn magnifiable_view_at_finds_handler() {
        let item = View::new().style(Style::new().width(100.0).height(30.0));

        let zoom_view = View::new()
            .key("zoomable")
            .style(Style::new().width(200.0).height(200.0))
            .on_magnify(|_| EventResult::Consume)
            .child(item);
        let zoom_id = zoom_view.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(zoom_view);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(magnifiable_view_at(&tree, 50.0, 15.0), Some(zoom_id));
    }

    #[test]
    fn magnifiable_view_at_returns_none_without_handler() {
        let child = View::new().style(Style::new().width(100.0).height(50.0));

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(magnifiable_view_at(&tree, 50.0, 25.0).is_none());
    }

    // ======================================================================
    // interactive_view_at
    // ======================================================================

    #[test]
    fn interactive_view_at_finds_button() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(interactive_view_at(&tree, 50.0, 25.0), Some(btn_id));
    }

    #[test]
    fn hit_testable_marker_makes_a_bare_keyed_view_a_hit_target() {
        // A keyed view with no handler/style/data/drag is NOT a hit target...
        let plain = View::new()
            .key("surface")
            .style(Style::new().width(100.0).height(50.0));
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(plain);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        assert_eq!(interactive_key_at(&tree, 50.0, 25.0), None);

        // ...but the same view opts in with .hit_testable(), no no-op style needed.
        let surface = View::new()
            .key("surface")
            .hit_testable()
            .style(Style::new().width(100.0).height(50.0));
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(surface);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        assert_eq!(interactive_key_at(&tree, 50.0, 25.0), Some("surface"));
    }

    #[test]
    fn interactive_view_at_bubbles_to_parent_button() {
        let label = View::new().style(Style::new().width(80.0).height(20.0));

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {})
            .child(label);
        let btn_id = btn.id();

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Click on label area — should bubble to btn
        assert_eq!(interactive_view_at(&tree, 40.0, 10.0), Some(btn_id));
    }

    #[test]
    fn interactive_view_at_returns_none_outside() {
        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(interactive_view_at(&tree, 500.0, 500.0).is_none());
    }

    // ======================================================================
    // interactive_key_at
    // ======================================================================

    #[test]
    fn interactive_key_at_returns_key() {
        let btn = View::new()
            .key("my_btn")
            .style(Style::new().width(100.0).height(50.0))
            .on_click(|| {});

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(btn);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(interactive_key_at(&tree, 50.0, 25.0), Some("my_btn"));
    }

    #[test]
    fn interactive_key_at_returns_none_no_hit() {
        let root = View::new().style(Style::new().width(400.0).height(300.0));

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert!(interactive_key_at(&tree, 500.0, 500.0).is_none());
    }

    // ======================================================================
    // for_each_view
    // ======================================================================

    #[test]
    fn for_each_view_visits_all() {
        let grandchild = View::new();
        let child1 = View::new().child(grandchild);
        let child2 = View::new();
        let root = View::new().children(vec![child1, child2]);

        let mut count = 0;
        for_each_view(&root, |_| count += 1);
        assert_eq!(count, 4); // root + child1 + grandchild + child2
    }

    #[test]
    fn for_each_view_with_group_names_the_nearest_group_above() {
        let root = View::new().key("root").children(vec![
            View::new().key("outer").interaction_group().children(vec![
                View::new().key("part"),
                View::new()
                    .key("inner")
                    .interaction_group()
                    .child(View::new().key("inner-part")),
            ]),
            View::new().key("outside"),
        ]);

        let mut seen = Vec::new();
        for_each_view_with_group(&root, |view, group| {
            seen.push((view.get_key().expect("keyed"), group));
        });
        assert_eq!(
            seen,
            vec![
                ("root", None),
                ("outer", None),
                ("part", Some("outer")),
                ("inner", Some("outer")),
                ("inner-part", Some("inner")),
                ("outside", None),
            ]
        );
    }

    #[test]
    fn for_each_view_depth_first() {
        let c1 = View::new().key("c1");
        let c2 = View::new().key("c2");
        let root = View::new().key("root").children(vec![c1, c2]);

        let mut order = Vec::new();
        for_each_view(&root, |v| {
            if let Some(k) = v.get_key() {
                order.push(k.to_string());
            }
        });
        assert_eq!(order, vec!["root", "c1", "c2"]);
    }

    // ======================================================================
    // path_to_root / hit_path
    // ======================================================================

    #[test]
    fn path_to_root_runs_deepest_first_to_the_root() {
        let label = View::new().style(Style::new().width(80.0).height(20.0));
        let label_id = label.id();
        let row = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .child(label);
        let row_id = row.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(View::new().style(Style::new().width(10.0).height(10.0)))
            .child(row);
        let root_id = root.id();
        let tree = ViewTree::new(root).expect("tree");

        assert_eq!(
            path_to_root(&tree, label_id),
            vec![label_id, row_id, root_id]
        );
        assert_eq!(path_to_root(&tree, root_id), vec![root_id]);
        assert!(path_to_root(&tree, ViewId(999999)).is_empty());
    }

    #[test]
    fn hit_path_starts_at_the_deepest_view_under_the_point() {
        let label = View::new().style(Style::new().width(80.0).height(20.0));
        let label_id = label.id();
        let row = View::new()
            .style(Style::new().width(100.0).height(50.0))
            .child(label);
        let row_id = row.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(row);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(hit_path(&tree, 10.0, 10.0), vec![label_id, row_id, root_id]);
        assert_eq!(hit_path(&tree, 90.0, 40.0), vec![row_id, root_id]);
        assert!(hit_path(&tree, 500.0, 10.0).is_empty());
    }

    // ======================================================================
    // subtree_scale hit testing
    // ======================================================================

    #[test]
    fn subtree_scale_hit_test_scaled_bounds() {
        let child = View::new().style(Style::new().width(50.0).height(50.0));
        let child_id = child.id();

        let parent = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Child is 50x50 at (0,0) in layout, but scaled 2x → 100x100 in screen space
        // (75, 75) should hit the scaled child
        assert_eq!(node_at(&tree, 75.0, 75.0), Some(child_id));
        // (125, 125) should miss the scaled child (100x100 max)
        assert!(
            node_at(&tree, 125.0, 125.0).is_none()
                || node_at(&tree, 125.0, 125.0) != Some(child_id)
        );
    }

    // ======================================================================
    // rendered bounds
    // ======================================================================

    #[test]
    fn rendered_bounds_fold_subtree_scale() {
        let child = View::new().style(
            Style::new()
                .absolute()
                .left(10.0)
                .top(20.0)
                .width(50.0)
                .height(50.0),
        );
        let child_id = child.id();

        let parent = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);
        let parent_id = parent.id();

        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // The parent itself is unscaled (subtree_scale applies to children
        // only, matching node_at and the render fold).
        let pb = get_rendered_bounds(&tree, parent_id).expect("parent bounds");
        assert_eq!((pb.width, pb.height), (400.0, 300.0));

        // The child paints at 2× its layout box: position and size both fold.
        let cb = get_rendered_bounds(&tree, child_id).expect("child bounds");
        assert_eq!(
            (cb.x, cb.y, cb.width, cb.height),
            (20.0, 40.0, 100.0, 100.0)
        );

        // Layout-space bounds stay unscaled — the two queries answer
        // different questions.
        let lb = get_bounds(&tree, child_id).expect("layout bounds");
        assert_eq!((lb.x, lb.y, lb.width, lb.height), (10.0, 20.0, 50.0, 50.0));
    }

    #[test]
    fn rendered_bounds_equal_layout_bounds_without_transforms() {
        let child = View::new().style(Style::new().width(80.0).height(40.0));
        let child_id = child.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(
            get_rendered_bounds(&tree, child_id),
            get_bounds(&tree, child_id)
        );
    }

    // ======================================================================
    // rotation / translation hit testing
    // ======================================================================

    /// A 400×300 root with one absolutely positioned child at (`left`, `top`).
    fn root_with_child(left: f32, top: f32, child_style: Style) -> (ViewTree, ViewId, ViewId) {
        let child = View::new().style(child_style.absolute().left(left).top(top));
        let child_id = child.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();
        (tree, root_id, child_id)
    }

    fn assert_rect_approx(actual: Rect, expected: (f32, f32, f32, f32)) {
        let (x, y, w, h) = expected;
        assert!(
            (actual.x - x).abs() < 1e-3
                && (actual.y - y).abs() < 1e-3
                && (actual.width - w).abs() < 1e-3
                && (actual.height - h).abs() < 1e-3,
            "expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn rotated_view_hits_where_it_paints_not_where_it_is_laid_out() {
        // The glass-workshop panel: 240×200 at (60,30) turned 25°.
        let (tree, root_id, panel_id) = root_with_child(
            60.0,
            30.0,
            Style::new()
                .width(240.0)
                .height(200.0)
                .rotate(25.0_f32.to_radians()),
        );

        // Below the layout rect's bottom edge (y=230) but inside the turned
        // panel, whose bottom-right corner swings down and out.
        assert_eq!(node_at(&tree, 240.0, 250.0), Some(panel_id));
        // The layout rect's top-left corner is empty space once the panel turns.
        assert_eq!(node_at(&tree, 62.0, 32.0), Some(root_id));
    }

    #[test]
    fn rotation_45_degrees_swaps_layout_corners_for_edge_midpoints() {
        // 100×100 at (100,100): a 45° turn makes a diamond centered on
        // (150,150) whose vertices sit 70.7px out along the axes.
        let (tree, root_id, diamond_id) = root_with_child(
            100.0,
            100.0,
            Style::new()
                .width(100.0)
                .height(100.0)
                .rotate(45.0_f32.to_radians()),
        );

        for (x, y) in [
            (102.0, 102.0),
            (198.0, 102.0),
            (102.0, 198.0),
            (198.0, 198.0),
        ] {
            assert_eq!(
                node_at(&tree, x, y),
                Some(root_id),
                "layout corner ({x},{y})"
            );
        }
        for (x, y) in [(150.0, 90.0), (150.0, 210.0), (90.0, 150.0), (210.0, 150.0)] {
            assert_eq!(
                node_at(&tree, x, y),
                Some(diamond_id),
                "diamond vertex ({x},{y})"
            );
        }
    }

    #[test]
    fn rotation_pivots_on_transform_origin() {
        // A 90° clockwise turn about the top-left corner (100,100) swings the
        // square from (100..200, 100..200) to (0..100, 100..200). A center
        // pivot would map the square onto itself, so the two are distinguishable.
        let (tree, root_id, square_id) = root_with_child(
            100.0,
            100.0,
            Style::new()
                .width(100.0)
                .height(100.0)
                .transform_origin(0.0, 0.0)
                .rotate(90.0_f32.to_radians()),
        );

        assert_eq!(node_at(&tree, 50.0, 150.0), Some(square_id));
        assert_eq!(node_at(&tree, 150.0, 150.0), Some(root_id));
    }

    #[test]
    fn translation_shifts_hit_target() {
        // The rotatable handle: 12px wide at x=100, pulled back by half its
        // width so it paints over 94..106.
        let (tree, root_id, handle_id) = root_with_child(
            100.0,
            0.0,
            Style::new().width(12.0).height(12.0).translation(-6.0, 0.0),
        );

        assert_eq!(node_at(&tree, 96.0, 6.0), Some(handle_id));
        assert_eq!(node_at(&tree, 108.0, 6.0), Some(root_id));
    }

    #[test]
    fn rotation_and_translation_scale_with_subtree_scale() {
        // Under a 2× ancestor the 50×50 child at (50,50) paints as the
        // 100×100 square at (100,100); its 45° turn and 6px translation
        // apply to that scaled box (translation becomes 12px).
        let child = View::new().style(
            Style::new()
                .absolute()
                .left(50.0)
                .top(50.0)
                .width(50.0)
                .height(50.0)
                .translation(6.0, 0.0)
                .rotate(45.0_f32.to_radians()),
        );
        let child_id = child.id();
        let parent = View::new()
            .style(Style::new().width(400.0).height(300.0).subtree_scale(2.0))
            .child(child);
        let parent_id = parent.id();
        let mut tree = ViewTree::new(parent).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Diamond centered on (162,150): its top vertex is outside the scaled
        // layout box, its layout corner is outside the diamond.
        assert_eq!(node_at(&tree, 162.0, 90.0), Some(child_id));
        assert_eq!(node_at(&tree, 114.0, 104.0), Some(parent_id));
        // Unscaled translation (6px → center 156) would put this just inside;
        // scaled (12px → center 162) it sits past the left vertex at 91.3.
        assert_eq!(node_at(&tree, 90.0, 150.0), Some(parent_id));
    }

    #[test]
    fn rotation_3d_keeps_flat_layout_rect() {
        // rotation_3d overrides the planar angle at quad packing and remains
        // paint-only, so the layout rect stays the hit region.
        let (tree, root_id, view_id) = root_with_child(
            100.0,
            100.0,
            Style::new()
                .width(100.0)
                .height(100.0)
                .rotate(45.0_f32.to_radians())
                .rotation_3d(crate::api::Rotation3D::rotate_y(30.0)),
        );

        assert_eq!(node_at(&tree, 102.0, 102.0), Some(view_id));
        assert_eq!(node_at(&tree, 150.0, 90.0), Some(root_id));
    }

    #[test]
    fn scaled_subtree_under_clipping_parent_is_hittable_past_its_layout_box() {
        // The root clips. Its 100×100 child scales its subtree 2×, so the
        // 100×100 grandchild paints as 200×200 — past the child's own box
        // but inside the root's clip, where it must still take the hit.
        // Past the root's edge nothing does, however far the paint extends.
        let grandchild = View::new().style(Style::new().absolute().width(100.0).height(100.0));
        let grandchild_id = grandchild.id();
        let child = View::new()
            .style(
                Style::new()
                    .absolute()
                    .width(100.0)
                    .height(100.0)
                    .subtree_scale(2.0),
            )
            .child(grandchild);
        let root = View::new()
            .style(
                Style::new()
                    .width(150.0)
                    .height(300.0)
                    .overflow(crate::api::Overflow::Hidden),
            )
            .child(child);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(150.0, 300.0).unwrap();

        assert_eq!(node_at(&tree, 50.0, 150.0), Some(grandchild_id));
        assert_eq!(node_at(&tree, 50.0, 250.0), Some(root_id));
        assert_eq!(node_at(&tree, 170.0, 50.0), None);
    }

    #[test]
    fn clipping_view_hides_a_child_overflowing_its_box() {
        // A 100×100 clipping child of a non-clipping root holds a grandchild
        // that overflows it to the right. The overflow is painted away, so a
        // point there falls through to the root.
        let grandchild =
            View::new().style(Style::new().absolute().left(50.0).width(100.0).height(50.0));
        let grandchild_id = grandchild.id();
        let child = View::new()
            .style(
                Style::new()
                    .absolute()
                    .width(100.0)
                    .height(100.0)
                    .overflow(crate::api::Overflow::Hidden),
            )
            .child(grandchild);
        let root = View::new()
            .style(Style::new().width(300.0).height(300.0))
            .child(child);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(300.0, 300.0).unwrap();

        assert_eq!(node_at(&tree, 75.0, 25.0), Some(grandchild_id));
        assert_eq!(node_at(&tree, 125.0, 25.0), Some(root_id));
    }

    #[test]
    fn rotated_view_under_clipping_parent_keeps_its_painted_subtree() {
        // The root clips. The 100×100 child at (100,100) turns 45° clockwise
        // about its center (150,150); its 20×20 grandchild at local (0,0)
        // orbits with it onto the diamond's top vertex (150, ~79.3..107.6),
        // outside the child's unrotated layout box.
        let grandchild = View::new().style(Style::new().absolute().width(20.0).height(20.0));
        let grandchild_id = grandchild.id();
        let child = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(100.0)
                    .top(100.0)
                    .width(100.0)
                    .height(100.0)
                    .rotate(45.0_f32.to_radians()),
            )
            .child(grandchild);
        let child_id = child.id();
        let root = View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(300.0)
                    .overflow(crate::api::Overflow::Hidden),
            )
            .child(child);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Top vertex of the diamond holds the rotated grandchild (outside the
        // child's unrotated layout rect y=100..200).
        assert_eq!(node_at(&tree, 150.0, 95.0), Some(grandchild_id));
        // Right vertex of the diamond lies outside the unrotated box and hits child.
        assert_eq!(node_at(&tree, 210.0, 150.0), Some(child_id));
        // Interior center hits child.
        assert_eq!(node_at(&tree, 150.0, 150.0), Some(child_id));
        // Unrotated top-left corner (105, 105) is now outside the 45° diamond → root.
        assert_eq!(node_at(&tree, 105.0, 105.0), Some(root_id));
        assert_eq!(node_at(&tree, 90.0, 90.0), Some(root_id));
    }

    #[test]
    fn nested_planar_rotations_compose_for_quads_and_hit_testing() {
        // Outer turns 30° clockwise about (200, 150); inner at center turns
        // another 60° clockwise (total 90°). A leaf at inner's local top-left
        // should inherit the full 90° rotation and hit at its composed position.
        let leaf = View::new().style(
            Style::new()
                .absolute()
                .left(0.0)
                .top(0.0)
                .width(20.0)
                .height(20.0)
                .background(crate::api::Color::WHITE),
        );
        let leaf_id = leaf.id();
        let inner = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(50.0)
                    .top(50.0)
                    .width(100.0)
                    .height(100.0)
                    .rotate(60.0_f32.to_radians()),
            )
            .child(leaf);
        let outer = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(100.0)
                    .top(50.0)
                    .width(200.0)
                    .height(200.0)
                    .rotate(30.0_f32.to_radians()),
            )
            .child(inner);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(outer);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads: Vec<_> = tree
            .generate_clipped_quads()
            .into_iter()
            .flat_map(|g| g.quads)
            .collect();
        let leaf_quad = quads
            .iter()
            .find(|q| q.size == [20.0, 20.0])
            .expect("leaf quad");
        // Both outer and inner share center (200, 150), so total rotation is 90°
        // about (200, 150). Leaf local center (-40, -40) from (200, 150) rotates
        // 90° clockwise to (+40, -40) → world center (240, 110), top-left (230, 100).
        assert!((leaf_quad.style.rotation - 90.0_f32.to_radians()).abs() < 1e-5);
        assert!((leaf_quad.position[0] - 230.0).abs() < 1e-3);
        assert!((leaf_quad.position[1] - 100.0).abs() < 1e-3);
        assert_eq!(node_at(&tree, 240.0, 110.0), Some(leaf_id));
    }

    #[test]
    fn child_of_rotated_parent_paints_and_hits_at_its_rotated_position() {
        // Planar rotation cascades to children alongside translation: the
        // parent turns 90° clockwise about its center (160, 150) and shifts
        // right by 10. A 20×20 child at local (0, 0) (local center (10, 10))
        // orbits 90° clockwise around (160, 150) to center (200, 110), i.e.
        // top-left (190, 100), and inherits the 90° rotation.
        let grandchild = View::new().style(
            Style::new()
                .absolute()
                .width(20.0)
                .height(20.0)
                .background(crate::api::Color::WHITE),
        );
        let grandchild_id = grandchild.id();
        let child = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(100.0)
                    .top(100.0)
                    .width(100.0)
                    .height(100.0)
                    .translation(10.0, 0.0)
                    .rotate(90.0_f32.to_radians())
                    .background(crate::api::Color::WHITE),
            )
            .child(grandchild);
        let child_id = child.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        let quads: Vec<_> = tree
            .generate_clipped_quads()
            .into_iter()
            .flat_map(|group| group.quads)
            .collect();
        let grandchild_quad = quads
            .iter()
            .find(|q| q.size == [20.0, 20.0])
            .expect("grandchild quad");
        assert!((grandchild_quad.position[0] - 190.0).abs() < 1e-4);
        assert!((grandchild_quad.position[1] - 100.0).abs() < 1e-4);
        assert!((grandchild_quad.style.rotation - 90.0_f32.to_radians()).abs() < 1e-6);
        let parent_quad = quads
            .iter()
            .find(|q| q.size == [100.0, 100.0])
            .expect("parent quad");
        assert_eq!(&parent_quad.position[..2], &[110.0, 100.0]);
        assert!((parent_quad.style.rotation - 90.0_f32.to_radians()).abs() < 1e-6);

        // Grandchild hits at its rotated top-right slot (190..210, 100..120),
        // not its old unrotated top-left slot (110..130, 100..120).
        assert_eq!(node_at(&tree, 200.0, 110.0), Some(grandchild_id));
        assert_eq!(node_at(&tree, 115.0, 110.0), Some(child_id));
    }

    #[test]
    fn rendered_bounds_of_rotated_view_is_the_rotated_corner_aabb() {
        let (tree, _, view_id) = root_with_child(
            100.0,
            100.0,
            Style::new()
                .width(100.0)
                .height(100.0)
                .translation(0.0, 10.0)
                .rotate(45.0_f32.to_radians()),
        );

        // Center (150,160); a 45° square's half-diagonal is 50·√2.
        let half = 50.0 * std::f32::consts::SQRT_2;
        assert_rect_approx(
            get_rendered_bounds(&tree, view_id).expect("rendered bounds"),
            (150.0 - half, 160.0 - half, 2.0 * half, 2.0 * half),
        );
        assert_eq!(
            get_bounds(&tree, view_id),
            Some(Rect::new(100.0, 100.0, 100.0, 100.0))
        );
    }

    #[test]
    fn rendered_bounds_cascade_translation_to_children() {
        let grandchild = View::new().style(Style::new().absolute().width(20.0).height(20.0));
        let grandchild_id = grandchild.id();
        let child = View::new()
            .style(
                Style::new()
                    .absolute()
                    .left(100.0)
                    .top(100.0)
                    .width(100.0)
                    .height(100.0)
                    .translation(10.0, 5.0),
            )
            .child(grandchild);
        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(child);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        assert_eq!(
            get_rendered_bounds(&tree, grandchild_id),
            Some(Rect::new(110.0, 105.0, 20.0, 20.0))
        );
    }

    // ======================================================================
    // scroll offset hit testing
    // ======================================================================

    #[test]
    fn scroll_offset_child_scrolled_into_view() {
        // 500px viewport with 10 × 100px children (1000px content)
        // Scroll down 400px → child 8 (layout y=800) appears at screen y=400
        let mut children = Vec::new();
        let mut target_id = None;
        for i in 0..10u8 {
            let child = View::new().style(Style::new().width(200.0).height(100.0).flex_shrink(0.0));
            if i == 8 {
                target_id = Some(child.id());
            }
            children.push(child);
        }
        let target_id = target_id.unwrap();

        let scroller = View::new()
            .key("scroller")
            .style(
                Style::new()
                    .width(200.0)
                    .height(500.0)
                    .column()
                    .gap(Space::Px(0.0)),
            )
            .on_scroll(|_| EventResult::Consume)
            .children(children);

        let root = View::new()
            .style(Style::new().width(400.0).height(600.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 600.0).unwrap();

        // Before scroll: child 8 at layout y=800 is not hittable at y=450
        assert_ne!(node_at(&tree, 100.0, 450.0), Some(target_id));

        // Scroll down 400px (children shift up by 400)
        assert!(tree.set_scroll_offset_by_key("scroller", 0.0, -400.0));

        // Child 8 at layout y=800, offset -400 → screen y=400
        // Click at y=450 (middle of child's 400..500 range)
        assert_eq!(node_at(&tree, 100.0, 450.0), Some(target_id));
    }

    #[test]
    fn scroll_offset_child_scrolled_out_of_view() {
        // 500px viewport with 10 × 100px children
        // Scroll down 400px → child 1 (layout y=100) appears at screen y=-300
        let mut children = Vec::new();
        let mut child1_id = None;
        for i in 0..10u8 {
            let child = View::new().style(Style::new().width(200.0).height(100.0).flex_shrink(0.0));
            if i == 1 {
                child1_id = Some(child.id());
            }
            children.push(child);
        }
        let child1_id = child1_id.unwrap();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(500.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(children);

        let root = View::new()
            .style(Style::new().width(400.0).height(600.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 600.0).unwrap();

        // Before scroll: child 1 at layout y=100 is hittable at y=150
        assert_eq!(node_at(&tree, 100.0, 150.0), Some(child1_id));

        // Scroll down 400px
        assert!(tree.set_scroll_offset_by_key("scroller", 0.0, -400.0));

        // Child 1 at screen y = 100 - 400 = -300 (above viewport)
        // No click in viewport can reach it
        assert_ne!(node_at(&tree, 100.0, 150.0), Some(child1_id));
        assert_ne!(node_at(&tree, 100.0, 0.0), Some(child1_id));
    }

    #[test]
    fn scroll_offset_independent_scrollers() {
        // Two side-by-side scroll containers with independent offsets
        let spacer_a = View::new().style(Style::new().width(100.0).height(200.0).flex_shrink(0.0));
        let child_a = View::new()
            .key("child-a")
            .style(Style::new().width(100.0).height(100.0).flex_shrink(0.0));
        let child_a_id = child_a.id();

        let spacer_b = View::new().style(Style::new().width(100.0).height(300.0).flex_shrink(0.0));
        let child_b = View::new()
            .key("child-b")
            .style(Style::new().width(100.0).height(100.0).flex_shrink(0.0));
        let child_b_id = child_b.id();

        let scroller_a = View::new()
            .key("scroller-a")
            .style(Style::new().width(100.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(vec![spacer_a, child_a]);

        let scroller_b = View::new()
            .key("scroller-b")
            .style(Style::new().width(100.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(vec![spacer_b, child_b]);

        let root = View::new()
            .style(Style::new().width(300.0).height(300.0).row())
            .children(vec![scroller_a, scroller_b]);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(300.0, 300.0).unwrap();

        // child_a at layout y=200 (after spacer_a), child_b at layout y=300 (after spacer_b)
        // Scroll scroller_a by -100, scroller_b by -200
        assert!(tree.set_scroll_offset_by_key("scroller-a", 0.0, -100.0));
        assert!(tree.set_scroll_offset_by_key("scroller-b", 0.0, -200.0));

        // child_a: y = 200 - 100 = 100, range [100, 200]. scroller_a at x=[0, 100]
        assert_eq!(node_at(&tree, 50.0, 150.0), Some(child_a_id));

        // child_b: y = 300 - 200 = 100, range [100, 200]. scroller_b at x=[100, 200]
        assert_eq!(node_at(&tree, 150.0, 150.0), Some(child_b_id));

        // Offsets don't cross-contaminate: child_a not at scroller_b's position
        assert_ne!(node_at(&tree, 150.0, 150.0), Some(child_a_id));
        assert_ne!(node_at(&tree, 50.0, 150.0), Some(child_b_id));
    }

    #[test]
    fn scroll_offset_zero_baseline() {
        // Without scroll offset, hit testing matches raw layout positions.
        // Setting zero offset is equivalent to no offset.
        let child = View::new()
            .key("child")
            .style(Style::new().width(100.0).height(50.0));
        let child_id = child.id();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .child(child);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // No scroll offset: child at layout (0, 0)
        assert_eq!(node_at(&tree, 50.0, 25.0), Some(child_id));

        // Explicitly set zero offset (should behave identically)
        tree.set_scroll_offset_by_key("scroller", 0.0, 0.0);
        assert_eq!(node_at(&tree, 50.0, 25.0), Some(child_id));
    }

    #[test]
    fn scroll_offset_nested_scrollers() {
        // Outer scroller scrolls by -50, inner scroller by -30.
        // Offsets compound: child shifts by total -80.
        let target = View::new()
            .key("target")
            .style(Style::new().width(50.0).height(50.0).flex_shrink(0.0));
        let target_id = target.id();

        let inner_spacer =
            View::new().style(Style::new().width(50.0).height(100.0).flex_shrink(0.0));

        let inner_scroller = View::new()
            .key("inner")
            .style(Style::new().width(100.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(vec![inner_spacer, target]);

        let outer_spacer =
            View::new().style(Style::new().width(100.0).height(150.0).flex_shrink(0.0));

        let outer_scroller = View::new()
            .key("outer")
            .style(Style::new().width(200.0).height(300.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(vec![outer_spacer, inner_scroller]);

        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(outer_scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 400.0).unwrap();

        // No scroll: target at y = 150 (outer_spacer) + 100 (inner_spacer) = 250
        assert_eq!(node_at(&tree, 25.0, 275.0), Some(target_id));

        // Apply both scroll offsets
        assert!(tree.set_scroll_offset_by_key("outer", 0.0, -50.0));
        assert!(tree.set_scroll_offset_by_key("inner", 0.0, -30.0));

        // Target screen y = (150 - 50) + (100 - 30) = 100 + 70 = 170
        assert_eq!(node_at(&tree, 25.0, 195.0), Some(target_id));

        // Old position should no longer hit target
        assert_ne!(node_at(&tree, 25.0, 275.0), Some(target_id));
    }

    #[test]
    fn scroll_offset_get_bounds_adjusted() {
        // get_bounds returns scroll-adjusted screen position
        let child = View::new()
            .key("child")
            .style(Style::new().width(100.0).height(50.0));
        let child_id = child.id();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .child(child);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // Before scroll: child at (0, 0)
        let bounds = get_bounds(&tree, child_id).unwrap();
        assert_eq!(bounds.y, 0.0);

        // Scroll down 75px
        assert!(tree.set_scroll_offset_by_key("scroller", 0.0, -75.0));

        // Bounds reflect scroll offset
        let bounds = get_bounds(&tree, child_id).unwrap();
        assert_eq!(bounds.y, -75.0);
    }

    #[test]
    fn scroll_offset_interactive_view_at() {
        // interactive_view_at finds a scrolled button
        let spacer = View::new().style(Style::new().width(100.0).height(300.0).flex_shrink(0.0));

        let btn = View::new()
            .key("btn")
            .style(Style::new().width(100.0).height(50.0).flex_shrink(0.0))
            .on_click(|| {});
        let btn_id = btn.id();

        let scroller = View::new()
            .key("scroller")
            .style(Style::new().width(200.0).height(200.0).column())
            .on_scroll(|_| EventResult::Consume)
            .children(vec![spacer, btn]);

        let root = View::new()
            .style(Style::new().width(400.0).height(300.0))
            .child(scroller);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 300.0).unwrap();

        // btn at layout y=300, outside 200px viewport — not reachable
        assert_ne!(interactive_view_at(&tree, 50.0, 150.0), Some(btn_id));

        // Scroll to reveal btn: offset -200 puts btn at screen y=100
        assert!(tree.set_scroll_offset_by_key("scroller", 0.0, -200.0));

        // Click at y=125 (middle of btn at screen [100, 150])
        assert_eq!(interactive_view_at(&tree, 50.0, 125.0), Some(btn_id));
    }

    #[test]
    fn scroll_offset_app_runner_structure() {
        // Reproduces lumina-ui app runner's scroll container structure:
        //   viewport (Overflow::Scroll, 600px tall)
        //     └── content wrapper (flex_shrink=0, min_height=100%, scroll offset here)
        //           └── children (10 × 100px = 1000px total)
        //
        // The scroll offset is on the content wrapper, NOT on the viewport.
        let mut children = Vec::new();
        let mut target_id = None;
        for i in 0..10u8 {
            let child = View::new().style(Style::new().width(200.0).height(100.0).flex_shrink(0.0));
            if i == 8 {
                target_id = Some(child.id());
            }
            children.push(child);
        }
        let target_id = target_id.unwrap();

        let mut content_style = Style::new()
            .width_percent(100.0)
            .column()
            .gap(Space::Px(0.0));
        content_style.min_height = crate::api::Dimension::Percent(100.0);
        content_style.flex_shrink = 0.0;
        let content = View::new()
            .key("app-scroll-content")
            .style(content_style)
            .children(children);

        let viewport = View::new()
            .key("app-scroll-viewport")
            .style(
                Style::new()
                    .width(400.0)
                    .height(600.0)
                    .overflow(crate::api::Overflow::Scroll),
            )
            .on_scroll(|_| EventResult::Consume)
            .child(content);

        let root = View::new()
            .style(Style::new().width(400.0).height(600.0))
            .child(viewport);

        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 600.0).unwrap();

        // Before scroll: child 8 at layout y=800 is beyond the 600px viewport
        assert_ne!(node_at(&tree, 100.0, 450.0), Some(target_id));

        // Scroll down 400px — offset applied to content wrapper
        assert!(tree.set_scroll_offset_by_key("app-scroll-content", 0.0, -400.0));

        // Child 8 at layout y=800, offset -400 → screen y=400
        // Click at y=450 (middle of child's 400..500 range)
        assert_eq!(
            node_at(&tree, 100.0, 450.0),
            Some(target_id),
            "child 8 should be hittable at screen y=450 after scrolling down 400px"
        );
    }

    #[test]
    fn scroll_offset_app_runner_with_flex_grow_wrappers() {
        // More realistic reproduction: content has flex_grow wrappers like
        // the widgets_demo (outer → inner → card → actual content).
        // Scroll offset is on the content wrapper, viewport has Overflow::Scroll.
        let mut items = Vec::new();
        let mut target_id = None;
        static KEYS: [&str; 8] = ["i0", "i1", "i2", "i3", "i4", "i5", "i6", "i7"];
        for (i, key) in KEYS.iter().enumerate() {
            let item = View::new()
                .key(*key)
                .style(Style::new().width(200.0).height(80.0))
                .on_click(|| {});
            if i == 7 {
                target_id = Some(item.id());
            }
            items.push(item);
        }
        let target_id = target_id.unwrap();

        // Form controls: vstack of items with gaps (simulates the real layout)
        let form_controls = View::new()
            .style(
                Style::new()
                    .column()
                    .gap(Space::Px(16.0))
                    .width_percent(100.0),
            )
            .children(items);

        // Content card: flex_grow=1, padding
        let content_card = View::new()
            .style(
                Style::new()
                    .column()
                    .flex_grow(1.0)
                    .padding(Space::Px(20.0))
                    .width_percent(100.0),
            )
            .child(form_controls);

        // Header + tab bar (fixed height)
        let header = View::new().style(Style::new().width_percent(100.0).height(50.0));
        let tab_bar = View::new().style(Style::new().width_percent(100.0).height(40.0));

        // Inner column (max_width 720, flex_grow)
        let inner = View::new()
            .with_style(|s| {
                let mut s = s
                    .column()
                    .width_percent(100.0)
                    .flex_grow(1.0)
                    .gap(Space::Px(16.0));
                s.max_width = crate::api::Dimension::Px(720.0);
                s
            })
            .children(vec![header, tab_bar, content_card]);

        // Outer container (center, flex_grow, padding)
        let outer = View::new()
            .style(
                Style::new()
                    .column()
                    .align(crate::api::AlignItems::Center)
                    .width_percent(100.0)
                    .flex_grow(1.0)
                    .padding(Space::Px(24.0)),
            )
            .child(inner);

        // Content wrapper (app-scroll-content)
        let mut content_style = Style::new().width_percent(100.0);
        content_style.min_height = crate::api::Dimension::Percent(100.0);
        content_style.flex_shrink = 0.0;
        let content_wrapper = View::new()
            .key("app-scroll-content")
            .style(content_style)
            .child(outer);

        // Viewport (app-scroll-viewport)
        let viewport = View::new()
            .key("app-scroll-viewport")
            .style(
                Style::new()
                    .width_percent(100.0)
                    .height_percent(100.0)
                    .overflow(crate::api::Overflow::Scroll),
            )
            .on_scroll(|_| EventResult::Consume)
            .child(content_wrapper);

        let mut tree = ViewTree::new(viewport).expect("tree");
        tree.compute_layout(800.0, 600.0).unwrap();

        // The content wrapper may be only 600px (min_height) while items
        // overflow to ~918px. This is valid — Overflow::Visible containers
        // allow children to extend beyond bounds. Hit testing must still
        // find overflowing children when scroll offset brings them into view.

        // Item 7 at layout y=838 is beyond the 600px viewport before scroll
        let target_bounds = get_bounds(&tree, target_id).unwrap();
        assert!(
            target_bounds.y > 600.0,
            "item 7 at y={} should be below the 600px viewport before scrolling",
            target_bounds.y
        );

        // Scroll to reveal item 7: put it at screen y≈300
        let scroll_amount = target_bounds.y - 300.0;
        assert!(tree.set_scroll_offset_by_key("app-scroll-content", 0.0, -scroll_amount));

        // After scroll, item 7 should be hittable at screen y ≈ 300 + height/2
        let screen_y = 300.0 + target_bounds.height / 2.0;
        assert!(
            screen_y > 0.0 && screen_y < 600.0,
            "item 7 screen y ({}) should be within viewport after scroll",
            screen_y
        );

        let hit = interactive_view_at(&tree, target_bounds.x + 10.0, screen_y);
        assert_eq!(
            hit,
            Some(target_id),
            "item 7 should be interactively hittable at screen y={} after scrolling {}px",
            screen_y,
            scroll_amount
        );
    }

    #[test]
    fn hit_test_and_rendered_bounds_honor_scale_3d_and_transform_origin() {
        // 1. Uniform scale 2.0 about default center [0.5, 0.5]:
        //    layout [100..160, 100..140] -> painted [70..190, 80..160].
        let scaled = View::new().key("scaled").style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(100.0)
                .top(100.0)
                .width(60.0)
                .height(40.0)
                .scale_uniform(2.0),
        );
        let scaled_id = scaled.id();
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(scaled);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let rendered = get_rendered_bounds(&tree, scaled_id).expect("rendered bounds");
        assert!((rendered.x - 70.0).abs() < 1e-3, "got {rendered:?}");
        assert!((rendered.y - 80.0).abs() < 1e-3, "got {rendered:?}");
        assert!((rendered.width - 120.0).abs() < 1e-3, "got {rendered:?}");
        assert!((rendered.height - 80.0).abs() < 1e-3, "got {rendered:?}");

        // Outside unscaled [100..160], inside scaled [70..190].
        assert_eq!(node_at(&tree, 80.0, 120.0), Some(scaled_id));
        assert_eq!(node_at(&tree, 180.0, 120.0), Some(scaled_id));
        // Outside scaled box.
        assert_ne!(node_at(&tree, 65.0, 120.0), Some(scaled_id));

        // 2. Non-uniform scale_3d with origin [0.0, 0.0] + 90° planar rotation:
        //    [0..40, 0..20] scaled by (2.0, 0.5) -> [0..80, 0..10],
        //    rotated +90° around (100, 100) -> x in [90..100], y in [100..180].
        let combo = View::new().key("combo").style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(100.0)
                .top(100.0)
                .width(40.0)
                .height(20.0)
                .transform_origin(0.0, 0.0)
                .scale_3d(2.0, 0.5, 1.0)
                .rotate(std::f32::consts::FRAC_PI_2),
        );
        let combo_id = combo.id();
        let root2 = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(combo);
        let mut tree2 = ViewTree::new(root2).expect("tree2");
        tree2.compute_layout(400.0, 400.0).expect("layout2");

        // Inside rotated+scaled strip [90..100, 100..180].
        assert_eq!(node_at(&tree2, 95.0, 170.0), Some(combo_id));
        // Unrotated scaled area [100..180, 100..110] must miss.
        assert_ne!(node_at(&tree2, 150.0, 105.0), Some(combo_id));

        // 3. Quad-only scale_3d on a parent must NOT scale its child's hit box.
        let child = View::new()
            .key("child")
            .style(Style::new().width(20.0).height(20.0));
        let child_id = child.id();
        let parent = View::new()
            .key("parent")
            .style(
                Style::new()
                    .position(crate::api::Position::Absolute)
                    .left(100.0)
                    .top(100.0)
                    .width(60.0)
                    .height(60.0)
                    .scale_uniform(2.0),
            )
            .child(child);
        let parent_id = parent.id();
        let root3 = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(parent);
        let mut tree3 = ViewTree::new(root3).expect("tree3");
        tree3.compute_layout(400.0, 400.0).expect("layout3");

        // Child stays at [100..120, 100..120], while parent's scaled quad covers [70..190].
        assert_eq!(node_at(&tree3, 110.0, 110.0), Some(child_id));
        assert_eq!(node_at(&tree3, 80.0, 80.0), Some(parent_id));
    }

    #[test]
    fn node_at_honors_hit_slop_and_z_index_without_changing_layout_bounds() {
        let left = View::new()
            .key("left")
            .style(Style::new().width(100.0).height(200.0));
        let divider = View::new().key("divider").style(
            Style::new()
                .width(1.0)
                .height(200.0)
                .hit_slop_vh(0.0, 3.5)
                .z_index(1.0),
        );
        let right = View::new()
            .key("right")
            .style(Style::new().width(100.0).height(200.0));

        let left_id = left.id();
        let divider_id = divider.id();
        let right_id = right.id();

        let root = View::new()
            .style(Style::new().row().width(201.0).height(200.0))
            .children(vec![left, divider, right]);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(201.0, 200.0).expect("layout");

        // Layout bounds stay 1px wide at x = 100..101.
        let b = get_bounds(&tree, divider_id).expect("divider bounds");
        assert!((b.x - 100.0).abs() < 0.01 && (b.width - 1.0).abs() < 0.01);

        // Hit slop expands [96.5 .. 104.5) over both panes while z_index=1 beats right.
        assert_eq!(node_at(&tree, 96.4, 100.0), Some(left_id));
        assert_eq!(node_at(&tree, 97.0, 100.0), Some(divider_id));
        assert_eq!(node_at(&tree, 100.5, 100.0), Some(divider_id));
        assert_eq!(node_at(&tree, 104.0, 100.0), Some(divider_id));
        assert_eq!(node_at(&tree, 104.6, 100.0), Some(right_id));
    }

    #[test]
    fn hit_slop_survives_own_overflow_hidden_but_respects_ancestor_clip_and_inert() {
        // 1. Own Overflow::Hidden clips children, not the view's own hit_slop.
        let divider = View::new().key("inset-divider").style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(50.0)
                .top(20.0)
                .width(1.0)
                .height(60.0)
                .overflow(crate::api::Overflow::Hidden)
                .hit_slop_vh(0.0, 4.0)
                .z_index(1.0),
        );
        let divider_id = divider.id();
        let clip_box = View::new()
            .key("clip")
            .style(
                Style::new()
                    .position(crate::api::Position::Absolute)
                    .left(0.0)
                    .top(0.0)
                    .width(52.0)
                    .height(100.0)
                    .overflow(crate::api::Overflow::Hidden),
            )
            .child(divider);
        let root = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(clip_box);
        let root_id = root.id();
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(200.0, 100.0).expect("layout");

        // Left overhang [46..50) is inside ancestor clip [0..52) -> hits divider.
        assert_eq!(node_at(&tree, 47.0, 50.0), Some(divider_id));
        // Right overhang at x=51.5 is inside ancestor clip -> hits divider.
        assert_eq!(node_at(&tree, 51.5, 50.0), Some(divider_id));
        // Right overhang past ancestor clip [0..52) -> blocked by ancestor clip.
        assert_eq!(node_at(&tree, 53.0, 50.0), Some(root_id));

        // 2. Inert and pointer_events(false) never hit even with hit_slop.
        let inert = View::new().style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(10.0)
                .top(10.0)
                .width(10.0)
                .height(10.0)
                .hit_slop(10.0)
                .inert(),
        );
        let no_ptr = View::new().style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(50.0)
                .top(10.0)
                .width(10.0)
                .height(10.0)
                .hit_slop(10.0)
                .pointer_events(false),
        );
        let root2 = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .children(vec![inert, no_ptr]);
        let root2_id = root2.id();
        let mut tree2 = ViewTree::new(root2).expect("tree2");
        tree2.compute_layout(200.0, 100.0).expect("layout2");

        assert_eq!(node_at(&tree2, 15.0, 15.0), Some(root2_id));
        assert_eq!(node_at(&tree2, 55.0, 15.0), Some(root2_id));
        assert_eq!(node_at(&tree2, 2.0, 2.0), Some(root2_id));
    }

    #[test]
    fn hit_slop_scales_and_rotates_with_view_and_dispatches_pointer_events() {
        use std::cell::Cell;
        use std::rc::Rc;

        // 1. Subtree scale multiplies hit_slop proportionally.
        let target = View::new().key("scaled-target").style(
            Style::new()
                .position(crate::api::Position::Absolute)
                .left(20.0)
                .top(20.0)
                .width(10.0)
                .height(10.0)
                .hit_slop_edges(2.0, 4.0, 6.0, 8.0),
        );
        let target_id = target.id();
        let scaled_parent = View::new()
            .style(Style::new().width(200.0).height(200.0).subtree_scale(2.0))
            .child(target);
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0))
            .child(scaled_parent);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");

        // Scaled bounds: [40..60, 40..60]; scaled slop: top=4, right=8, bottom=12, left=16
        // => hit rect [24..68, 36..72).
        assert_eq!(node_at(&tree, 25.0, 50.0), Some(target_id));
        assert_ne!(node_at(&tree, 23.0, 50.0), Some(target_id));
        assert_eq!(node_at(&tree, 67.0, 50.0), Some(target_id));
        assert_ne!(node_at(&tree, 69.0, 50.0), Some(target_id));
        assert_eq!(node_at(&tree, 50.0, 37.0), Some(target_id));
        assert_ne!(node_at(&tree, 50.0, 35.0), Some(target_id));
        assert_eq!(node_at(&tree, 50.0, 71.0), Some(target_id));
        assert_ne!(node_at(&tree, 50.0, 73.0), Some(target_id));

        // 2. Real pointer dispatch (hover cursor + click) works inside the slop zone.
        let clicks = Rc::new(Cell::new(0u32));
        let clicks_c = Rc::clone(&clicks);
        let thin = View::new()
            .key("thin-bar")
            .style(
                Style::new()
                    .position(crate::api::Position::Absolute)
                    .left(100.0)
                    .top(0.0)
                    .width(1.0)
                    .height(100.0)
                    .hit_slop_vh(0.0, 4.0)
                    .cursor(crate::api::CursorStyle::ColResize),
            )
            .on_click(move || {
                clicks_c.set(clicks_c.get() + 1);
            });
        let root2 = View::new()
            .style(Style::new().width(200.0).height(100.0))
            .child(thin);
        let mut tree2 = ViewTree::new(root2).expect("tree2");
        tree2.compute_layout(200.0, 100.0).expect("layout2");

        let mut ctx = crate::layout::InteractionContext::new();
        // Hover 3px left of the 1px bar -> cursor switches to ColResize.
        tree2.handle_pointer_event(
            &mut ctx,
            crate::api::PointerEvent::new(97.0, 50.0),
            crate::PointerEventKind::Move,
        );
        assert_eq!(
            tree2.hovered_cursor(&ctx),
            crate::api::CursorStyle::ColResize
        );

        // Press and release 3px right of the 1px bar -> click fires.
        let mut down = crate::api::PointerEvent::new(103.5, 50.0);
        down.buttons_down = 1;
        tree2.handle_pointer_event(&mut ctx, down, crate::PointerEventKind::Down);
        tree2.handle_pointer_event(
            &mut ctx,
            crate::api::PointerEvent::new(103.5, 50.0),
            crate::PointerEventKind::Up,
        );
        assert_eq!(clicks.get(), 1);
    }
}
