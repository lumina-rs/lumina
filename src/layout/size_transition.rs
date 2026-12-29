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
use crate::api::{SizeAxes, Transition, View, ViewId};
use crate::math::Spring;

/// A change of natural size below this (logical px, per axis) lands at once
/// instead of starting a spring.
const RESIZE_EPSILON: f32 = 0.5;

/// A view pinned for one pass: its width and height, `None` for an axis left
/// as written, plus the parent's percentage basis `[width, height]`
/// for resolving percentage pins without turning them into intrinsic pixels.
type Pin = (ViewId, [Option<f32>; 2], [Option<f32>; 2]);

struct NaturalEntry {
    key: Cow<'static, str>,
    id: ViewId,
    depth: usize,
    natural: Vec2,
    natural_parent_basis: [Option<f32>; 2],
    transition: Option<(Transition, SizeAxes)>,
}

struct MovingView {
    key: Cow<'static, str>,
    id: ViewId,
    depth: usize,
    natural_parent_basis: [Option<f32>; 2],
}

struct PendingCandidate {
    key: Cow<'static, str>,
    id: ViewId,
    depth: usize,
    natural: Vec2,
    natural_parent_basis: [Option<f32>; 2],
    transition: Transition,
    axes: SizeAxes,
    already_confirmed: bool,
}

/// One view's size spring: `current` is the size it is painted at, `target`
/// its natural size.
#[derive(Debug, Clone)]
pub(crate) struct SizeSpring {
    spring: Spring,
    /// Parent percentage-resolution basis `[width, height]` from the last
    /// painted layout, used when holding a percentage-sized view at its
    /// previous painted size.
    painted_parent_basis: [Option<f32>; 2],
}

impl SizeSpring {
    fn at_rest(size: Vec2, painted_parent_basis: [Option<f32>; 2]) -> Self {
        Self {
            spring: Spring::new(size),
            painted_parent_basis,
        }
    }

    /// Points the spring at this frame's natural size. `start` is per-axis
    /// whether a change may start the spring rather than land at once. Axes
    /// disabled in `axes` land immediately so unrelated container resizes
    /// (such as a split-view divider drag around a height-animated accordion)
    /// never lag.
    fn aim(&mut self, natural: Vec2, transition: Transition, axes: SizeAxes, start: [bool; 2]) {
        self.spring.transition = transition;
        let aim_axis = |current: &mut f32,
                        target: &mut f32,
                        velocity: &mut f32,
                        nat: f32,
                        on: bool,
                        allow_start: bool| {
            if !on {
                *current = nat;
                *target = nat;
                *velocity = 0.0;
                return;
            }
            let axis_animating = (*current - *target).abs() >= 0.001 || velocity.abs() >= 0.001;
            let moved = (nat - *target).abs() > RESIZE_EPSILON;
            if axis_animating || (allow_start && moved) {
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
            start[0],
        );
        aim_axis(
            &mut self.spring.current.y,
            &mut self.spring.target.y,
            &mut self.spring.velocity.y,
            natural.y,
            axes.height,
            start[1],
        );
    }

    /// Whether either enabled axis moved past `RESIZE_EPSILON` from `current`.
    fn would_start(&self, natural: Vec2, axes: SizeAxes) -> [bool; 2] {
        let axis = |current: f32, target: f32, velocity: f32, nat: f32, on: bool| {
            let animating = (current - target).abs() >= 0.001 || velocity.abs() >= 0.001;
            on && !animating && (nat - target).abs() > RESIZE_EPSILON
        };
        [
            axis(
                self.spring.current.x,
                self.spring.target.x,
                self.spring.velocity.x,
                natural.x,
                axes.width,
            ),
            axis(
                self.spring.current.y,
                self.spring.target.y,
                self.spring.velocity.y,
                natural.y,
                axes.height,
            ),
        ]
    }

    /// Puts the spring at rest at `size`.
    fn land(&mut self, size: Vec2) {
        self.spring.current = size;
        self.spring.target = size;
        self.spring.velocity = Vec2::ZERO;
    }

    /// Syncs any axis that is not currently animating to its actual painted size,
    /// so views reflowed by an outer size spring record their painted box rather
    /// than their natural target.
    fn sync_resting_axes(&mut self, painted: Vec2) {
        let sync = |current: &mut f32, target: &mut f32, velocity: &mut f32, val: f32| {
            let animating = (*current - *target).abs() >= 0.001 || velocity.abs() >= 0.001;
            if !animating {
                *current = val;
                *target = val;
                *velocity = 0.0;
            }
        };
        sync(
            &mut self.spring.current.x,
            &mut self.spring.target.x,
            &mut self.spring.velocity.x,
            painted.x,
        );
        sync(
            &mut self.spring.current.y,
            &mut self.spring.target.y,
            &mut self.spring.velocity.y,
            painted.y,
        );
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

/// Lays out one tree (main or overlay) with its size springs ticked and applied,
/// returning the held-pass FLIP bounds when a size spring is in motion.
fn layout_tree_with_sizes(
    tree: &mut ViewTree,
    width: f32,
    height: f32,
    dt: f32,
    text_measurer: &mut dyn TextMeasurer,
) -> Result<Option<HashMap<Cow<'static, str>, Rect>>, LayoutError> {
    tree.layout_main_with_text(width, height, text_measurer)?;
    let flip_bounds = if !tree.sizes_in_motion
        && tree.layout_computed_at.is_some()
        && tree.size_springs_synced_at == tree.layout_computed_at
    {
        None
    } else {
        let flip = tree.animate_sizes(width, height, dt, text_measurer)?;
        tree.size_springs_synced_at = if tree.sizes_in_motion {
            None
        } else {
            tree.layout_computed_at
        };
        flip
    };
    tree.finish_layout_with_text(text_measurer);
    Ok(flip_bounds)
}

impl InteractionContext {
    /// Lays out one frame of `tree`: the main tree as written, then any size
    /// transitions in flight, then the overlays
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
        self.layout_frame_dyn(tree, width, height, dt, text_measurer)
    }

    fn layout_frame_dyn(
        &mut self,
        tree: &mut ViewTree,
        width: f32,
        height: f32,
        dt: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        let flip_bounds = layout_tree_with_sizes(tree, width, height, dt, text_measurer)?;
        let had_overlays = !tree.overlays.is_empty();
        tree.resolve_overlays_with_text(width, height, text_measurer);
        let mut overlay_flips: Vec<Option<HashMap<Cow<'static, str>, Rect>>> = Vec::new();
        for overlay in tree.overlays_mut() {
            let (ow, oh) = overlay.layout_size.unwrap_or((width, height));
            overlay_flips.push(layout_tree_with_sizes(
                &mut overlay.tree,
                ow,
                oh,
                dt,
                text_measurer,
            )?);
        }
        tree.overlays_need_text_layout = false;
        if tree.has_cursor_position && (had_overlays || !tree.overlays.is_empty()) {
            tree.sync_resolver_hover_at(tree.cursor_position.0, tree.cursor_position.1);
        }
        tree.reconcile_overlay_focus(self);

        let ambient = tree.design_tokens().motion.transition();
        let motion = tree.motion_preference();
        let anim_stamp = (tree.rebuild_counter(), self.instance_epoch, ambient, motion);
        let main_tree_synced = tree.animations_synced_at != Some(anim_stamp);
        if main_tree_synced {
            self.init_animations_from_tree(tree, ambient);
            tree.animations_synced_at = Some(anim_stamp);
        }
        for overlay in tree.overlays_mut() {
            let ov_stamp = (
                overlay.tree.rebuild_counter(),
                self.instance_epoch,
                ambient,
                motion,
            );
            if overlay.tree.animations_synced_at != Some(ov_stamp) {
                self.init_animations_from_tree(&overlay.tree, ambient);
                overlay.tree.animations_synced_at = Some(ov_stamp);
            }
        }
        if !tree.retired_screen_transition_keys.is_empty() {
            let retired = std::mem::take(&mut tree.retired_screen_transition_keys);
            self.purge_retired_keys(retired, tree);
        }
        if main_tree_synced {
            self.prune_animations(tree);
        }

        // Seeding presence here rather than in its per-frame tick makes
        // `has_active_presence` truthful as soon as layout returns, so a
        // rebuild that starts an animation forces the next frame even in
        // loops that decided their redraw flags before layout ran. The tick
        // (`update_presence_animations`) re-reconciles against the painted
        // bounds, which by then are the bounds just recorded, and must still
        // run: ghosts may only be dropped once a re-entering key has read
        // their progress.
        let presence_stamp = tree
            .layout_computed_at
            .map(|l| (l, self.instance_epoch, motion));
        let can_skip_presence = flip_bounds.is_none()
            && !tree.sizes_in_motion
            && tree.presence_ghosts.is_empty()
            && presence_stamp.is_some()
            && tree.presence_synced_at == presence_stamp;
        if !can_skip_presence {
            self.reconcile_presence_against(tree, motion, flip_bounds.as_ref());
            tree.presence_synced_at = if flip_bounds.is_none()
                && !tree.sizes_in_motion
                && tree.presence_ghosts.is_empty()
            {
                presence_stamp
            } else {
                None
            };
        }
        for (overlay, overlay_flip) in tree.overlays_mut().zip(overlay_flips.iter()) {
            let ov_presence_stamp = overlay
                .tree
                .layout_computed_at
                .map(|l| (l, self.instance_epoch, motion));
            let ov_can_skip = overlay_flip.is_none()
                && !overlay.tree.sizes_in_motion
                && overlay.tree.presence_ghosts.is_empty()
                && ov_presence_stamp.is_some()
                && overlay.tree.presence_synced_at == ov_presence_stamp;
            if !ov_can_skip {
                self.reconcile_presence_against(&overlay.tree, motion, overlay_flip.as_ref());
                overlay.tree.presence_synced_at = if overlay_flip.is_none()
                    && !overlay.tree.sizes_in_motion
                    && overlay.tree.presence_ghosts.is_empty()
                {
                    ov_presence_stamp
                } else {
                    None
                };
            }
        }
        Ok(())
    }
}

impl ViewTree {
    /// Whether a size spring moved this frame's layout in the main tree or any
    /// overlay tree, including the frame it landed on.
    #[must_use]
    pub fn has_animating_sizes(&self) -> bool {
        self.sizes_in_motion || self.overlays().any(|o| o.tree.has_animating_sizes())
    }

    /// Inserts the key of every view whose size spring is currently animating
    /// (in this tree and all its overlay trees) into `out`.
    pub fn collect_animating_size_keys(&self, out: &mut std::collections::HashSet<String>) {
        for (key, spring) in &self.size_springs {
            if spring.is_animating() {
                out.insert(key.as_ref().to_owned());
            }
        }
        for overlay in self.overlays() {
            overlay.tree.collect_animating_size_keys(out);
        }
    }

    /// Aims the size springs at the natural pass, and while any is in flight
    /// runs the held and animated passes. Returns the held bounds of the
    /// children that FLIP, when the held pass ran.
    fn animate_sizes(
        &mut self,
        width: f32,
        height: f32,
        dt: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<Option<HashMap<Cow<'static, str>, Rect>>, LayoutError> {
        let (entries, moving) = self.aim_size_springs(width, height, text_measurer)?;
        self.sizes_in_motion = !moving.is_empty();
        if moving.is_empty() {
            for entry in &entries {
                if let Some(spring) = self.size_springs.get_mut(&entry.key) {
                    spring.painted_parent_basis = entry.natural_parent_basis;
                }
            }
            return Ok(None);
        }

        let flip_keys: Vec<Cow<'static, str>> = collect_presence_children(self.root())
            .into_iter()
            .filter(|spec| spec.layout)
            .map(|spec| spec.key)
            .collect();
        let flip_bounds = if flip_keys.is_empty() {
            None
        } else {
            let held_bases: Vec<[Option<f32>; 2]> = moving
                .iter()
                .map(|m| {
                    self.size_springs
                        .get(&m.key)
                        .map_or(m.natural_parent_basis, |s| s.painted_parent_basis)
                })
                .collect();
            let held = self.size_pins(&moving, &held_bases);
            self.relayout_pinned(width, height, &held, text_measurer)?;
            Some(
                flip_keys
                    .into_iter()
                    .filter_map(|key| {
                        let bounds = self.get_local_bounds(self.find_view_by_key(&key)?)?;
                        Some((key, bounds))
                    })
                    .collect(),
            )
        };

        for m in &moving {
            if let Some(size) = self.size_springs.get_mut(&m.key) {
                size.spring.update(dt);
            }
            // Spring ticks advance without a tree rebuild and often leave
            // fixed-size ancestors' own bounds unchanged, so without marking
            // the moving key dirty those ancestors would replay frame 1's
            // cached fragment until something else moves them.
            self.scene_cache.invalidate_key(&m.key);
        }

        let multi_depth = moving.first().map(|m| m.depth) != moving.last().map(|m| m.depth);
        if !multi_depth {
            let natural_bases: Vec<[Option<f32>; 2]> =
                moving.iter().map(|m| m.natural_parent_basis).collect();
            let animated = self.size_pins(&moving, &natural_bases);
            self.relayout_pinned(width, height, &animated, text_measurer)?;
        } else {
            // When nested springs genuinely animate at multiple depths at once,
            // resolve percentage pins at deeper depths against the animated
            // parent basis produced by shallower pins rather than the natural
            // pass's target basis.
            let mut pins: Vec<Pin> = Vec::with_capacity(moving.len());
            let mut i = 0;
            while i < moving.len() {
                let depth = moving[i].depth;
                let mut end = i + 1;
                while end < moving.len() && moving[end].depth == depth {
                    end += 1;
                }
                let group = &moving[i..end];
                let bases: Vec<[Option<f32>; 2]> = if pins.is_empty() {
                    group.iter().map(|m| m.natural_parent_basis).collect()
                } else if group.iter().any(|m| self.has_percent_pin(&m.key, m.id)) {
                    self.relayout_pinned(width, height, &pins, text_measurer)?;
                    group
                        .iter()
                        .map(|m| self.parent_percentage_basis(m.id))
                        .collect()
                } else {
                    group.iter().map(|m| m.natural_parent_basis).collect()
                };
                pins.extend(self.size_pins(group, &bases));
                i = end;
            }
            self.relayout_pinned(width, height, &pins, text_measurer)?;
        }

        // Record painted parent bases and sync any resting axes (such as
        // descendants reflowed by an outer size spring) to their actual
        // painted sizes so the next frame's held check compares accurately.
        for entry in &entries {
            let painted_basis = self.parent_percentage_basis(entry.id);
            let painted_size = self
                .get_node_for_view(entry.id)
                .and_then(|node| self.layout.get_unrounded_layout(node).ok())
                .map(|l| Vec2::new(l.size.width, l.size.height));
            if let Some(spring) = self.size_springs.get_mut(&entry.key) {
                spring.painted_parent_basis = painted_basis;
                if let Some(size) = painted_size {
                    spring.sync_resting_axes(size);
                }
            }
        }
        Ok(flip_bounds)
    }

    /// Records the natural size of every view as its spring's target, and
    /// drops the records of views that left the tree. A view that opted out
    /// keeps its record, landed at the natural size, so opting back in moves
    /// from the size it is painted at: a pane that sat out a divider drag
    /// animates the next change from where the drag left it.
    ///
    /// A view at rest whose natural size changed only because a shallower
    /// animating view reflowed its container does not start a competing spring
    /// of its own; instead it tracks the shallower spring's reflow on every
    /// frame.
    fn aim_size_springs(
        &mut self,
        width: f32,
        height: f32,
        text_measurer: &mut dyn TextMeasurer,
    ) -> Result<(Vec<NaturalEntry>, Vec<MovingView>), LayoutError> {
        let ambient = self.design_tokens().motion.transition();
        let reduce = self.motion_preference().prefers_reduced();
        let start = !self.viewport_changed;
        let mut entries: Vec<NaturalEntry> = Vec::new();
        // Read unrounded Taffy layout sizes rather than cumulatively rounded
        // `get_bounds`: translating an ancestor by a fractional pixel (e.g.
        // canvas panning) flips rounded widths by ±1 px even when the view's
        // layout size did not change, which would otherwise exceed
        // `RESIZE_EPSILON` and fire spurious size springs.
        self.collect_natural_entries(&self.root, 0, ambient, &mut entries);

        let mut old_springs = std::mem::take(&mut self.size_springs);
        let mut confirmed: Vec<MovingView> = Vec::new();
        let mut pending: Vec<PendingCandidate> = Vec::new();

        for entry in &entries {
            match old_springs.remove(&entry.key) {
                Some(mut spring) => {
                    let was_animating = spring.is_animating();
                    match entry.transition {
                        Some((transition, axes)) if !reduce => {
                            let would = if start {
                                spring.would_start(entry.natural, axes)
                            } else {
                                [false, false]
                            };
                            if was_animating {
                                // Already-animating axes keep animating and
                                // retarget; resting axes wait for held-pass
                                // filtering if they moved.
                                if would[0] || would[1] {
                                    // Retarget only axes already in motion;
                                    // leave resting axes at their painted size
                                    // until the held pass checks them.
                                    spring.spring.transition = transition;
                                    if !axes.width {
                                        spring.spring.current.x = entry.natural.x;
                                        spring.spring.target.x = entry.natural.x;
                                        spring.spring.velocity.x = 0.0;
                                    } else if (spring.spring.current.x - spring.spring.target.x)
                                        .abs()
                                        >= 0.001
                                        || spring.spring.velocity.x.abs() >= 0.001
                                    {
                                        spring.spring.target.x = entry.natural.x;
                                    }
                                    if !axes.height {
                                        spring.spring.current.y = entry.natural.y;
                                        spring.spring.target.y = entry.natural.y;
                                        spring.spring.velocity.y = 0.0;
                                    } else if (spring.spring.current.y - spring.spring.target.y)
                                        .abs()
                                        >= 0.001
                                        || spring.spring.velocity.y.abs() >= 0.001
                                    {
                                        spring.spring.target.y = entry.natural.y;
                                    }
                                    pending.push(PendingCandidate {
                                        key: entry.key.clone(),
                                        id: entry.id,
                                        depth: entry.depth,
                                        natural: entry.natural,
                                        natural_parent_basis: entry.natural_parent_basis,
                                        transition,
                                        axes,
                                        already_confirmed: true,
                                    });
                                } else {
                                    spring.aim(entry.natural, transition, axes, [false, false]);
                                }
                                if spring.is_animating() {
                                    confirmed.push(MovingView {
                                        key: entry.key.clone(),
                                        id: entry.id,
                                        depth: entry.depth,
                                        natural_parent_basis: entry.natural_parent_basis,
                                    });
                                } else {
                                    self.scene_cache.invalidate_key(&entry.key);
                                }
                            } else if would[0] || would[1] {
                                pending.push(PendingCandidate {
                                    key: entry.key.clone(),
                                    id: entry.id,
                                    depth: entry.depth,
                                    natural: entry.natural,
                                    natural_parent_basis: entry.natural_parent_basis,
                                    transition,
                                    axes,
                                    already_confirmed: false,
                                });
                            } else {
                                spring.aim(entry.natural, transition, axes, [false, false]);
                            }
                        }
                        _ => {
                            spring.land(entry.natural);
                            if was_animating {
                                self.scene_cache.invalidate_key(&entry.key);
                            }
                        }
                    }
                    self.size_springs.insert(entry.key.clone(), spring);
                }
                // A view's first frame is at its natural size: arriving is
                // presence's job.
                None => {
                    self.size_springs.insert(
                        entry.key.clone(),
                        SizeSpring::at_rest(entry.natural, entry.natural_parent_basis),
                    );
                }
            }
        }

        if !pending.is_empty() {
            pending.sort_by_key(|c| c.depth);
            let needs_filter = !confirmed.is_empty()
                || pending.first().map(|p| p.depth) != pending.last().map(|p| p.depth);
            if !needs_filter {
                for c in pending {
                    if let Some(spring) = self.size_springs.get_mut(&c.key) {
                        spring.aim(c.natural, c.transition, c.axes, [true, true]);
                        if spring.is_animating() && !c.already_confirmed {
                            confirmed.push(MovingView {
                                key: c.key,
                                id: c.id,
                                depth: c.depth,
                                natural_parent_basis: c.natural_parent_basis,
                            });
                        }
                    }
                }
            } else {
                let mut i = 0;
                while i < pending.len() {
                    let depth = pending[i].depth;
                    let mut end = i + 1;
                    while end < pending.len() && pending[end].depth == depth {
                        end += 1;
                    }
                    if confirmed.is_empty() {
                        for c in &pending[i..end] {
                            if let Some(spring) = self.size_springs.get_mut(&c.key) {
                                spring.aim(c.natural, c.transition, c.axes, [true, true]);
                                if spring.is_animating() && !c.already_confirmed {
                                    confirmed.push(MovingView {
                                        key: c.key.clone(),
                                        id: c.id,
                                        depth: c.depth,
                                        natural_parent_basis: c.natural_parent_basis,
                                    });
                                }
                            }
                        }
                    } else {
                        let held_bases: Vec<[Option<f32>; 2]> = confirmed
                            .iter()
                            .map(|m| {
                                self.size_springs
                                    .get(&m.key)
                                    .map_or(m.natural_parent_basis, |s| s.painted_parent_basis)
                            })
                            .collect();
                        let held_pins = self.size_pins(&confirmed, &held_bases);
                        self.relayout_pinned(width, height, &held_pins, text_measurer)?;
                        for c in &pending[i..end] {
                            let held_size = self
                                .get_node_for_view(c.id)
                                .and_then(|node| self.layout.get_unrounded_layout(node).ok())
                                .map(|l| Vec2::new(l.size.width, l.size.height));
                            if let (Some(held), Some(spring)) =
                                (held_size, self.size_springs.get_mut(&c.key))
                            {
                                let prev = spring.spring.current;
                                let start_x =
                                    c.axes.width && (held.x - prev.x).abs() > RESIZE_EPSILON;
                                let start_y =
                                    c.axes.height && (held.y - prev.y).abs() > RESIZE_EPSILON;
                                if start_x || start_y {
                                    spring.aim(c.natural, c.transition, c.axes, [start_x, start_y]);
                                    if spring.is_animating() && !c.already_confirmed {
                                        confirmed.push(MovingView {
                                            key: c.key.clone(),
                                            id: c.id,
                                            depth: c.depth,
                                            natural_parent_basis: c.natural_parent_basis,
                                        });
                                    }
                                }
                            }
                        }
                    }
                    i = end;
                }
            }
        }

        confirmed.sort_by_key(|m| m.depth);
        Ok((entries, confirmed))
    }

    fn collect_natural_entries(
        &self,
        view: &View,
        depth: usize,
        ambient: Transition,
        out: &mut Vec<NaturalEntry>,
    ) {
        if let Some(key) = view.get_key() {
            let transition = view.size_spring(ambient);
            if (transition.is_some() || self.size_springs.contains_key(key))
                && let Some(node) = self.get_node_for_view(view.id())
                && let Ok(layout) = self.layout.get_unrounded_layout(node)
            {
                out.push(NaturalEntry {
                    key: Cow::Owned(key.to_owned()),
                    id: view.id(),
                    depth,
                    natural: Vec2::new(layout.size.width, layout.size.height),
                    natural_parent_basis: self.parent_percentage_basis(view.id()),
                    transition,
                });
            }
        }
        for child in &view.children {
            self.collect_natural_entries(child, depth + 1, ambient, out);
        }
    }

    /// Whether any currently-pinned axis of `id` has a percentage dimension in
    /// its authored Taffy style.
    fn has_percent_pin(&self, key: &str, id: ViewId) -> bool {
        let Some(pin) = self.size_springs.get(key).map(SizeSpring::pin) else {
            return false;
        };
        let Some(node) = self.get_node_for_view(id) else {
            return false;
        };
        let Ok(style) = self.layout.style(node) else {
            return false;
        };
        (pin[0].is_some() && matches!(style.size.width.expand(), ExpandedDimension::Percent(_)))
            || (pin[1].is_some()
                && matches!(style.size.height.expand(), ExpandedDimension::Percent(_)))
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
    fn size_pins(&self, moving: &[MovingView], bases: &[[Option<f32>; 2]]) -> Vec<Pin> {
        moving
            .iter()
            .zip(bases.iter().copied())
            .filter_map(|(m, basis)| {
                let pin = self.size_springs.get(&m.key)?.pin();
                (pin != [None, None]).then_some((m.id, pin, basis))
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
    fn relayout_pinned(
        &mut self,
        width: f32,
        height: f32,
        pins: &[Pin],
        text_measurer: &mut dyn TextMeasurer,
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
        // this frame still reads the pinned boxes; clear `layout_computed_at`
        // so the next frame recomputes the natural layout instead of reusing
        // these pinned bounds.
        for (node, style) in written {
            self.layout.set_style(node, style)?;
        }
        self.layout_computed_at = None;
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
