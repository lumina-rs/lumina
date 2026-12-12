//! Size transitions: a view's laid-out size moving to a new value on a spring.
//!
//! A view opts in with [`View::animate_size`](crate::View::animate_size).
//! [`InteractionContext::layout_frame`] lays the main tree out in up to three
//! passes:
//!
//! 1. **Natural.** The tree as written. Each opted-in view's size here is its
//!    spring's target. A target that moved by more than half a pixel starts
//!    the spring from the size the view was painted at, unless the viewport
//!    moved it: a window being resized is being manipulated directly, so the
//!    views that fill it track its edge. A spring already running retargets
//!    from where it is either way.
//! 2. **Held**, only while a spring runs and the tree has children that FLIP.
//!    The tree as written, with every animating view at the size it was
//!    painted last frame. Presence detects moves against this pass.
//! 3. **Animated**, only while a spring runs. The springs tick by the frame's
//!    `dt`, every animating view is pinned to its spring's size, and the tree
//!    is laid out again, so the views that flex around it reflow on every
//!    frame. This is the layout that is painted.
//!
//! **Why presence reads the held pass.** FLIP turns a move the layout makes
//! in one frame into a glide. A size spring already moves the views around
//! it continuously, so FLIP must not see that motion, or it would glide
//! behind every frame of the reflow. Nor can it read the natural pass: on the
//! frame a size changes, every sibling after the view jumps by the whole
//! change in the natural layout while the animated layout has barely begun to
//! move it, and the glide would be added on top of the reflow. The held pass
//! differs from last frame's painted layout by exactly what a rebuild or a
//! resize moved, which is what FLIP smooths; on a frame where only the
//! springs moved, it is last frame's painted layout and nothing moves.
//!
//! A pin is a Taffy style written for one pass and restored right after it,
//! so between frames the layout tree holds the styles as written.

use std::borrow::Cow;
use std::collections::HashMap;

use glam::Vec2;
use taffy::style::{Dimension, ExpandedDimension, LengthPercentageAuto, Position};

use super::interaction_state::InteractionContext;
use super::presence::collect_presence_children;
use super::text_measurer::TextMeasurer;
use super::types::{LayoutError, Rect};
use super::view_tree::ViewTree;
use crate::api::{SizeAxes, Transition, ViewId};
use crate::math::Spring;

/// A change of natural size below this (logical px, per axis) lands at once
/// instead of starting a spring.
const RESIZE_EPSILON: f32 = 0.5;

/// A view pinned for one pass: its width and height, `None` for an axis left
/// as written, plus the parent's natural percentage basis `[width, height]`
/// for resolving percentage pins without turning them into intrinsic pixels.
type Pin = (ViewId, [Option<f32>; 2], [Option<f32>; 2]);

/// One view's size spring: `current` is the size it is painted at, `target`
/// its natural size.
#[derive(Debug, Clone)]
pub(crate) struct SizeSpring {
    spring: Spring,
}

impl SizeSpring {
    fn at_rest(size: Vec2) -> Self {
        Self {
            spring: Spring::new(size),
        }
    }

    /// Points the spring at this frame's natural size. `start` is whether a
    /// change may start the spring rather than land at once. Axes disabled in
    /// `axes` land immediately so unrelated container resizes (such as a
    /// split-view divider drag around a height-animated accordion) never lag.
    fn aim(&mut self, natural: Vec2, transition: Transition, axes: SizeAxes, start: bool) {
        self.spring.transition = transition;
        let aim_axis =
            |current: &mut f32, target: &mut f32, velocity: &mut f32, nat: f32, on: bool| {
                if !on {
                    *current = nat;
                    *target = nat;
                    *velocity = 0.0;
                    return;
                }
                let axis_animating = (*current - *target).abs() >= 0.001 || velocity.abs() >= 0.001;
                let moved = (nat - *target).abs() > RESIZE_EPSILON;
                if axis_animating || (start && moved) {
                    *target = nat;
                } else {
                    *current = nat;
                    *target = nat;
                    *velocity = 0.0;
                }
            };
        aim_axis(
            &mut self.spring.current.x,
            &mut self.spring.target.x,
            &mut self.spring.velocity.x,
            natural.x,
            axes.width,
        );
        aim_axis(
            &mut self.spring.current.y,
            &mut self.spring.target.y,
            &mut self.spring.velocity.y,
            natural.y,
            axes.height,
        );
    }

    /// Puts the spring at rest at `size`.
    fn land(&mut self, size: Vec2) {
        self.spring.current = size;
        self.spring.target = size;
        self.spring.velocity = Vec2::ZERO;
    }

    fn is_animating(&self) -> bool {
        self.spring.is_animating()
    }

    /// The size to pin each axis to while the spring moves it.
    fn pin(&self) -> [Option<f32>; 2] {
        let s = &self.spring;
        let axis = |current: f32, target: f32, velocity: f32| {
            (current != target || velocity != 0.0).then_some(current.max(0.0))
        };
        [
            axis(s.current.x, s.target.x, s.velocity.x),
            axis(s.current.y, s.target.y, s.velocity.y),
        ]
    }
}

impl InteractionContext {
    /// Lays out one frame of `tree`: the main tree as written, then any size
    /// transitions in flight (see the [module docs](self)), then the overlays
    /// against the bounds that will be painted. Initializes interaction
    /// springs for new views and reconciles presence, for the main tree and
    /// every overlay tree.
    ///
    /// Call once per frame, in place of
    /// [`ViewTree::compute_layout_with_text`]. `dt` is the time the frame
    /// advances, in seconds: the size springs tick by it between the passes,
    /// so a size and everything laid out from it are current in the frame
    /// that paints them.
    ///
    /// # Errors
    ///
    /// Returns [`LayoutError`] if a layout pass fails.
    pub fn layout_frame<M: TextMeasurer>(
        &mut self,
        tree: &mut ViewTree,
        width: f32,
        height: f32,
        dt: f32,
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        tree.layout_main_with_text(width, height, text_measurer)?;
        let flip_bounds = tree.animate_sizes(width, height, dt, text_measurer)?;
        tree.finish_layout_with_text(text_measurer);
        tree.layout_overlays_with_text(width, height, text_measurer)?;
        tree.reconcile_overlay_focus(self);

        let ambient = tree.design_tokens().motion.transition();
        self.init_animations_from_tree(tree, ambient);
        for overlay in tree.overlays() {
            self.init_animations_from_tree(&overlay.tree, ambient);
        }

        // Seeding presence here rather than in its per-frame tick makes
        // `has_active_presence` truthful as soon as layout returns, so a
        // rebuild that starts an animation forces the next frame even in
        // loops that decided their redraw flags before layout ran. The tick
        // (`update_presence_animations`) re-reconciles against the painted
        // bounds, which by then are the bounds just recorded, and must still
        // run: ghosts may only be dropped once a re-entering key has read
        // their progress.
        let motion = tree.motion_preference();
        self.reconcile_presence_against(tree, motion, flip_bounds.as_ref());
        for overlay in tree.overlays() {
            self.reconcile_presence(&overlay.tree, motion);
        }
        Ok(())
    }
}

impl ViewTree {
    /// Whether a size spring moved this frame's layout, including the frame
    /// it landed on.
    #[must_use]
    pub fn has_animating_sizes(&self) -> bool {
        self.sizes_in_motion
    }

    /// Aims the size springs at the natural pass, and while any is in flight
    /// runs the held and animated passes. Returns the held bounds of the
    /// children that FLIP, when the held pass ran.
    fn animate_sizes<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        dt: f32,
        text_measurer: &mut M,
    ) -> Result<Option<HashMap<Cow<'static, str>, Rect>>, LayoutError> {
        self.aim_size_springs();
        let moving: Vec<(Cow<'static, str>, ViewId)> = self
            .size_springs
            .iter()
            .filter(|(_, size)| size.is_animating())
            .filter_map(|(key, _)| Some((key.clone(), self.find_view_by_key(key)?)))
            .collect();
        self.sizes_in_motion = !moving.is_empty();
        if moving.is_empty() {
            return Ok(None);
        }

        let natural_bases: Vec<[Option<f32>; 2]> = moving
            .iter()
            .map(|(_, id)| self.parent_percentage_basis(*id))
            .collect();

        let flip_keys: Vec<Cow<'static, str>> = collect_presence_children(self.root())
            .into_iter()
            .filter(|spec| spec.layout)
            .map(|spec| spec.key)
            .collect();
        let flip_bounds = if flip_keys.is_empty() {
            None
        } else {
            let held = self.size_pins(&moving, &natural_bases);
            self.relayout_pinned(width, height, &held, text_measurer)?;
            Some(
                flip_keys
                    .into_iter()
                    .filter_map(|key| {
                        let bounds = self.get_bounds(self.find_view_by_key(&key)?)?;
                        Some((key, bounds))
                    })
                    .collect(),
            )
        };

        for (key, _) in &moving {
            if let Some(size) = self.size_springs.get_mut(key) {
                size.spring.update(dt);
            }
            // Spring ticks advance without a tree rebuild and often leave
            // fixed-size ancestors' own bounds unchanged, so without marking
            // the moving key dirty those ancestors would replay frame 1's
            // cached fragment until something else moves them.
            self.scene_cache.invalidate_key(key);
        }
        let animated = self.size_pins(&moving, &natural_bases);
        self.relayout_pinned(width, height, &animated, text_measurer)?;
        Ok(flip_bounds)
    }

    /// Records the natural size of every view as its spring's target, and
    /// drops the records of views that left the tree. A view that opted out
    /// keeps its record, landed at the natural size, so opting back in moves
    /// from the size it is painted at: a pane that sat out a divider drag
    /// animates the next change from where the drag left it.
    fn aim_size_springs(&mut self) {
        let ambient = self.design_tokens().motion.transition();
        let reduce = self.motion_preference().prefers_reduced();
        let start = !self.viewport_changed;
        type NaturalEntry = (Cow<'static, str>, Vec2, Option<(Transition, SizeAxes)>);
        let mut natural: Vec<NaturalEntry> = Vec::new();
        // Read unrounded Taffy layout sizes rather than cumulatively rounded
        // `get_bounds`: translating an ancestor by a fractional pixel (e.g.
        // canvas panning) flips rounded widths by ±1 px even when the view's
        // layout size did not change, which would otherwise exceed
        // `RESIZE_EPSILON` and fire spurious size springs.
        self.for_each_view(|view| {
            let Some(key) = view.get_key() else {
                return;
            };
            let transition = view.size_spring(ambient);
            if (transition.is_some() || self.size_springs.contains_key(key))
                && let Some(node) = self.get_node_for_view(view.id())
                && let Ok(layout) = self.layout.get_unrounded_layout(node)
            {
                natural.push((
                    Cow::Owned(key.to_owned()),
                    Vec2::new(layout.size.width, layout.size.height),
                    transition,
                ));
            }
        });

        let mut springs = std::mem::take(&mut self.size_springs);
        for (key, size, transition) in natural {
            let spring = match springs.remove(&key) {
                Some(mut spring) => {
                    let was_animating = spring.is_animating();
                    match transition {
                        Some((transition, axes)) if !reduce => {
                            spring.aim(size, transition, axes, start)
                        }
                        _ => spring.land(size),
                    }
                    if was_animating && !spring.is_animating() {
                        self.scene_cache.invalidate_key(&key);
                    }
                    spring
                }
                // A view's first frame is at its natural size: arriving is
                // presence's job.
                None => SizeSpring::at_rest(size),
            };
            self.size_springs.insert(key, spring);
        }
    }

    /// Natural percentage-resolution basis `[width, height]` of `id`'s parent
    /// layout node (padding box for absolute children, content box for flow).
    fn parent_percentage_basis(&self, id: ViewId) -> [Option<f32>; 2] {
        let Some(node) = self.get_node_for_view(id) else {
            return [None, None];
        };
        let Some(parent) = self.layout.parent(node) else {
            return [None, None];
        };
        let Ok(parent_layout) = self.layout.get_unrounded_layout(parent) else {
            return [None, None];
        };
        let is_absolute = self
            .layout
            .style(node)
            .is_ok_and(|s| s.position == Position::Absolute);
        let (bw, bh) = if is_absolute {
            (
                parent_layout.size.width - parent_layout.border.left - parent_layout.border.right,
                parent_layout.size.height - parent_layout.border.top - parent_layout.border.bottom,
            )
        } else {
            (
                parent_layout.content_box_width(),
                parent_layout.content_box_height(),
            )
        };
        [(bw > 0.0).then_some(bw), (bh > 0.0).then_some(bh)]
    }

    /// The pins that put each of `moving` at its spring's size.
    fn size_pins(
        &self,
        moving: &[(Cow<'static, str>, ViewId)],
        natural_bases: &[[Option<f32>; 2]],
    ) -> Vec<Pin> {
        moving
            .iter()
            .zip(natural_bases.iter().copied())
            .filter_map(|((key, id), basis)| {
                let pin = self.size_springs.get(key)?.pin();
                (pin != [None, None]).then_some((*id, pin, basis))
            })
            .collect()
    }

    /// Lays the main tree out again with each pinned view fixed at its pinned
    /// size, then restores the styles as written.
    ///
    /// A pin sets the axis's size, minimum, and maximum alike, so neither
    /// flexing nor a declared bound can move it: the pin is the size the view
    /// gets. When the declared size on that axis is a percentage of its parent,
    /// the pin is expressed as the equivalent percentage against the parent's
    /// natural basis so the view keeps its zero intrinsic contribution and does
    /// not inflate an auto-basis flex ancestor while in flight.
    fn relayout_pinned<M: TextMeasurer>(
        &mut self,
        width: f32,
        height: f32,
        pins: &[Pin],
        text_measurer: &mut M,
    ) -> Result<(), LayoutError> {
        let mut written = Vec::with_capacity(pins.len());
        for &(id, [pin_width, pin_height], [basis_w, basis_h]) in pins {
            let Some(node) = self.get_node_for_view(id) else {
                continue;
            };
            let as_written = self.layout.style(node)?.clone();
            let mut pinned = as_written.clone();
            if let Some(w) = pin_width {
                let (size, bound) = pin_axis(as_written.size.width, w, basis_w);
                pinned.size.width = size;
                pinned.min_size.width = bound;
                pinned.max_size.width = bound;
            }
            if let Some(h) = pin_height {
                let (size, bound) = pin_axis(as_written.size.height, h, basis_h);
                pinned.size.height = size;
                pinned.min_size.height = bound;
                pinned.max_size.height = bound;
            }
            self.layout.set_style(node, pinned)?;
            written.push((node, as_written));
        }
        let result = self.run_layout_with_text(width, height, text_measurer);
        // Restoring marks the nodes dirty but keeps their computed layout, so
        // this frame still reads the pinned boxes.
        for (node, style) in written {
            self.layout.set_style(node, style)?;
        }
        result
    }
}

/// Computes the pinned `(size, min_and_max_bound)` for one axis, keeping a
/// percentage-sized view in percentage units when its parent's basis is known.
fn pin_axis(
    as_written: Dimension,
    target_px: f32,
    parent_basis: Option<f32>,
) -> (Dimension, LengthPercentageAuto) {
    if matches!(as_written.expand(), ExpandedDimension::Percent(_))
        && let Some(basis) = parent_basis
        && basis > 0.0
    {
        let frac = target_px / basis;
        (
            Dimension::percent(frac),
            LengthPercentageAuto::percent(frac),
        )
    } else {
        (
            Dimension::length(target_px),
            LengthPercentageAuto::length(target_px),
        )
    }
}

#[cfg(test)]
#[path = "size_transition_tests.rs"]
mod tests;
