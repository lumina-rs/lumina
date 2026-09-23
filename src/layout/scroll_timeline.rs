//! Per-frame evaluation of scroll timelines.
//!
//! A [`ScrollTimeline`] on a view names where its progress comes from; this
//! module resolves each one against the laid-out tree, writes the progress
//! into the [`InteractionContext`] by the view's key, and invalidates the
//! view's cached scene fragment when it moves. It runs once per frame after
//! layout and after the frame's scroll offsets are written, before
//! rendering, so both inputs are current and the painted style is exact for
//! the painted offset. The offset read is the physics `current` value, not
//! the render-interpolated one: evaluation precedes the frame's `alpha`, and
//! the difference is at most one physics tick of travel.

use crate::api::{
    Overflow, ScrollSource, ScrollTimeline, TimelineAxis, TimelineGeometry, View, ViewId,
};

use super::interaction_state::InteractionContext;
use super::types::Rect;
use super::view_tree::{ViewTree, view_at_in};

/// What scroll keyframes without an explicit timeline follow.
static DEFAULT_TIMELINE: ScrollTimeline = ScrollTimeline::scroll();

impl InteractionContext {
    /// Evaluates every scroll timeline in `tree` and its overlay trees,
    /// recording each view's progress by key.
    ///
    /// Call once per frame after layout and after the frame's scroll offsets
    /// are written, before rendering. A view whose timeline resolves to no
    /// scroll container loses its progress and renders its built style.
    pub fn drive_scroll_timelines(&mut self, tree: &mut ViewTree) {
        tree.drive_scroll_timelines(self);
        for overlay in &mut tree.overlays {
            overlay.tree.drive_scroll_timelines(self);
        }
    }
}

impl ViewTree {
    /// Rebuilds the list of timeline-bearing views. Runs wherever
    /// `key_to_id` is repopulated, so the list is exactly the live tree's.
    pub(super) fn reindex_scroll_timelines(&mut self) {
        self.scroll_timeline_views.clear();
        collect_scroll_timeline_views(&self.root, &mut self.scroll_timeline_views);
    }

    /// One tree's slice of
    /// [`InteractionContext::drive_scroll_timelines`].
    pub(super) fn drive_scroll_timelines(&mut self, state: &mut InteractionContext) {
        let ids = std::mem::take(&mut self.scroll_timeline_views);
        // The keyframes change what these nodes paint without moving them,
        // which the fragment cache's position key cannot see.
        let mut dirtied: Vec<&str> = Vec::new();
        for &id in &ids {
            let Some(view) = view_at_in(&self.root, &self.view_paths, id) else {
                continue;
            };
            let Some(key) = view.get_key() else {
                continue;
            };
            let timeline = view.scroll_timeline.as_deref().unwrap_or(&DEFAULT_TIMELINE);
            let changed = match self.timeline_progress(id, timeline) {
                Some(progress) => state.set_scroll_progress(key, progress),
                None => state.clear_scroll_progress(key),
            };
            if changed {
                dirtied.push(key);
            }
        }
        if !dirtied.is_empty() {
            // Collected first: `dirtied` borrows the tree the recording
            // takes mutably.
            let dirtied: Vec<String> = dirtied.into_iter().map(str::to_owned).collect();
            self.record_content_change_after_rebuild(dirtied.iter().map(String::as_str));
        }
        self.scroll_timeline_views = ids;
    }

    /// Resolves `timeline` for the view `id` against the current layout and
    /// scroll offsets. `None` when the source names no live scroll container.
    fn timeline_progress(&self, id: ViewId, timeline: &ScrollTimeline) -> Option<f32> {
        let viewport_id = match &timeline.source {
            ScrollSource::Key(key) => *self.key_to_id.get(key.as_ref())?,
            ScrollSource::Nearest | ScrollSource::Root => {
                // Prefer an ancestor with something to scroll on the axis: a
                // wrapper whose content fits (the runner's keyboard-reveal
                // viewport around the app root, a list that is not yet full)
                // would otherwise capture the timeline and pin it at 0.
                let ancestors = self.scroll_ancestors(id);
                let scrolls = |candidate: &&ViewId| self.scrolls_along(**candidate, timeline.axis);
                let pick = if timeline.source == ScrollSource::Root {
                    ancestors.iter().find(scrolls).or(ancestors.first())
                } else {
                    ancestors.iter().rev().find(scrolls).or(ancestors.last())
                };
                *pick?
            }
        };
        let viewport_view = view_at_in(&self.root, &self.view_paths, viewport_id)?;

        // The stored translate lives on the viewport under engine-managed
        // scrolling and on its content child under a runner-driven registry;
        // an untouched container has no entry at all.
        let (offset_node, translate) = match self.scroll_offsets.get(&viewport_id) {
            Some(offset) => (viewport_id, offset.current),
            None => viewport_view
                .children
                .iter()
                .find_map(|child| {
                    self.scroll_offsets
                        .get(&child.id())
                        .map(|offset| (child.id(), offset.current))
                })
                .unwrap_or((viewport_id, (0.0, 0.0))),
        };

        let viewport = self.bounds_along_path(viewport_id)?;
        let element = self.bounds_along_path(id)?;
        let (content_width, content_height) = self.content_size(viewport_id)?;

        // Bounds fold the translate into everything beneath the offset node,
        // so the element's content-space edge is its visible edge plus the
        // scroll that actually moved it — nothing, for the offset node itself
        // or for chrome beside the content.
        let moved = self.is_proper_ancestor(offset_node, id);
        let geometry = match timeline.axis {
            TimelineAxis::Vertical => {
                let scroll = -translate.1;
                let leading = element.y - viewport.y + if moved { scroll } else { 0.0 };
                TimelineGeometry {
                    scroll,
                    viewport: viewport.height,
                    content: content_height,
                    element: [leading, leading + element.height],
                }
            }
            TimelineAxis::Horizontal => {
                let scroll = -translate.0;
                let leading = element.x - viewport.x + if moved { scroll } else { 0.0 };
                TimelineGeometry {
                    scroll,
                    viewport: viewport.width,
                    content: content_width,
                    element: [leading, leading + element.width],
                }
            }
        };
        Some(timeline.progress(&geometry))
    }

    /// The proper ancestors of `id` with `Overflow::Scroll`, farthest first.
    fn scroll_ancestors(&self, id: ViewId) -> Vec<ViewId> {
        let Some(path) = self.view_paths.get(&id) else {
            return Vec::new();
        };
        let mut ancestors = Vec::new();
        let mut view = &self.root;
        // The final path step is the view itself: proper ancestors only.
        for step in path
            .iter()
            .take(path.len().saturating_sub(1))
            .map(Some)
            .chain([None])
        {
            if view.style.overflow == Overflow::Scroll {
                ancestors.push(view.id());
            }
            let Some(&index) = step else { break };
            let Some(child) = view.children.get(index) else {
                return ancestors;
            };
            view = child;
        }
        ancestors
    }

    /// True when the container's content exceeds its extent on `axis`.
    fn scrolls_along(&self, id: ViewId, axis: TimelineAxis) -> bool {
        let (Some(bounds), Some((content_width, content_height))) =
            (self.bounds_along_path(id), self.content_size(id))
        else {
            return false;
        };
        let overflow = match axis {
            TimelineAxis::Vertical => content_height - bounds.height,
            TimelineAxis::Horizontal => content_width - bounds.width,
        };
        overflow > 0.5
    }

    /// True when `ancestor` lies strictly above `id` in the tree.
    fn is_proper_ancestor(&self, ancestor: ViewId, id: ViewId) -> bool {
        let (Some(above), Some(below)) = (self.view_paths.get(&ancestor), self.view_paths.get(&id))
        else {
            return false;
        };
        above.len() < below.len() && below.starts_with(above)
    }

    /// Layout-space bounds with every ancestor's current scroll translate
    /// applied — the same frame `get_bounds` reports — reached in O(depth)
    /// along `view_paths` rather than by searching the tree.
    fn bounds_along_path(&self, id: ViewId) -> Option<Rect> {
        let path = self.view_paths.get(&id)?;
        let mut view = &self.root;
        let mut layout = self.get_layout(self.get_node_for_view(view.id())?).ok()?;
        let (mut x, mut y) = (layout.location.x, layout.location.y);
        for &index in path {
            if let Some((scroll_x, scroll_y)) = self.get_scroll_offset_current(view.id()) {
                x += scroll_x;
                y += scroll_y;
            }
            view = view.children.get(index)?;
            layout = self.get_layout(self.get_node_for_view(view.id())?).ok()?;
            x += layout.location.x;
            y += layout.location.y;
        }
        Some(Rect::new(x, y, layout.size.width, layout.size.height))
    }
}

fn collect_scroll_timeline_views(view: &View, out: &mut Vec<ViewId>) {
    if view.has_scroll_timeline() {
        out.push(view.id());
    }
    for child in &view.children {
        collect_scroll_timeline_views(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::Space;
    use crate::api::{FlexDirection, Style, StyleOverride, Transition, ViewRange};

    const VIEWPORT: f32 = 300.0;
    const BOX: f32 = 200.0;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    /// A 400×300 page whose scroll viewport (`vp`) holds a content column
    /// (`content`) of five 200-tall boxes (`box0`..`box4`). `decorate` sees
    /// every keyed view by its key.
    fn page_root(decorate: &dyn Fn(&str, View) -> View) -> View {
        let boxes: Vec<View> = (0..5)
            .map(|i| {
                let key = format!("box{i}");
                let view = View::new()
                    .key(key.clone())
                    .style(Style::new().width(400.0).height(BOX).flex_shrink(0.0));
                decorate(&key, view)
            })
            .collect();
        let content = View::new()
            .key("content")
            .with_style(|mut s| {
                s.flex_direction = FlexDirection::Column;
                s.width = 400.0.into();
                s.flex_shrink = 0.0;
                // Progress is checked at multiples of BOX: the boxes abut.
                s.gap(Space::Px(0.0))
            })
            .children(boxes);
        let viewport = View::new()
            .key("vp")
            .style(
                Style::new()
                    .width(400.0)
                    .height(VIEWPORT)
                    .overflow(Overflow::Scroll),
            )
            .child(decorate("content", content));
        View::new()
            .style(Style::new().width(400.0).height(VIEWPORT))
            .child(viewport)
    }

    fn page(decorate: &dyn Fn(&str, View) -> View) -> ViewTree {
        let mut tree = ViewTree::new(page_root(decorate)).expect("tree");
        tree.compute_layout(400.0, VIEWPORT).expect("layout");
        tree
    }

    fn only(key: &'static str, timeline: ScrollTimeline) -> impl Fn(&str, View) -> View {
        move |k, view| {
            if k == key {
                view.scroll_timeline(timeline.clone())
            } else {
                view
            }
        }
    }

    fn scroll_to(tree: &mut ViewTree, scroll: f32) {
        assert!(tree.set_scroll_offset_current_by_key("content", 0.0, -scroll));
    }

    fn progress_at(
        tree: &mut ViewTree,
        state: &mut InteractionContext,
        key: &str,
        scroll: f32,
    ) -> f32 {
        scroll_to(tree, scroll);
        state.drive_scroll_timelines(tree);
        state
            .scroll_progress(key)
            .unwrap_or_else(|| panic!("{key} has no progress"))
    }

    /// A timeline needs no key and no interactivity: every view in a tree is
    /// auto-keyed, and progress is kept by that key. (The plan's D9 made a
    /// timeline count as interactive so auto-keys would reach it; they reach
    /// every view regardless, and interactivity now decides hover.)
    #[test]
    fn a_plain_unkeyed_view_carries_a_timeline() {
        let mut tree = page(&|k, view| {
            if k == "box1" {
                // Drop the fixture's key so only the auto-key remains.
                let mut view = view.scroll_timeline(ScrollTimeline::scroll());
                view.key = None;
                view
            } else {
                view
            }
        });
        let mut state = InteractionContext::new();
        let mut timeline_key = None;
        tree.for_each_view(|v| {
            if v.has_scroll_timeline() {
                assert!(!v.is_interactive(), "a timeline alone is not interactive");
                timeline_key = v.get_key().map(str::to_owned);
            }
        });
        let key = timeline_key.expect("the timeline view is auto-keyed");
        assert!(key.starts_with("__"), "an auto-key, got {key}");

        assert!(near(progress_at(&mut tree, &mut state, &key, 350.0), 0.5));
    }

    #[test]
    fn entry_progress_follows_the_content_translate() {
        let mut tree = page(&only("box2", ScrollTimeline::view(ViewRange::Entry)));
        let mut state = InteractionContext::new();
        // box2 spans 400..600 in content space; its entry runs from scroll
        // 100 (top meets the viewport bottom) to 300 (fully inside).
        assert!(near(progress_at(&mut tree, &mut state, "box2", 0.0), 0.0));
        assert!(near(progress_at(&mut tree, &mut state, "box2", 100.0), 0.0));
        assert!(near(progress_at(&mut tree, &mut state, "box2", 200.0), 0.5));
        assert!(near(progress_at(&mut tree, &mut state, "box2", 300.0), 1.0));
        assert!(near(progress_at(&mut tree, &mut state, "box2", 500.0), 1.0));
    }

    #[test]
    fn scroll_progress_spans_the_container_range() {
        let mut tree = page(&only("box0", ScrollTimeline::scroll()));
        let mut state = InteractionContext::new();
        // 1000 of content in a 300 viewport: 700 of travel.
        assert!(near(progress_at(&mut tree, &mut state, "box0", 0.0), 0.0));
        assert!(near(progress_at(&mut tree, &mut state, "box0", 350.0), 0.5));
        assert!(near(progress_at(&mut tree, &mut state, "box0", 700.0), 1.0));
    }

    #[test]
    fn an_untouched_container_reads_zero() {
        let mut tree = page(&only("box0", ScrollTimeline::scroll()));
        let mut state = InteractionContext::new();
        state.drive_scroll_timelines(&mut tree);
        assert!(near(state.scroll_progress("box0").unwrap(), 0.0));
    }

    #[test]
    fn the_content_child_can_drive_itself() {
        // A collapsing header lives inside the scroller: the content view's
        // own translate is the scroll it measures.
        let mut tree = page(&only("content", ScrollTimeline::scroll()));
        let mut state = InteractionContext::new();
        assert!(near(
            progress_at(&mut tree, &mut state, "content", 350.0),
            0.5
        ));
    }

    #[test]
    fn keyed_source_and_horizontal_axis_resolve() {
        let timeline = ScrollTimeline::scroll()
            .source(ScrollSource::Key("vp".into()))
            .axis(TimelineAxis::Horizontal);
        let mut tree = page(&only("box4", timeline));
        let mut state = InteractionContext::new();
        // Content is exactly the viewport's width: nothing to scroll → 0.
        assert!(near(progress_at(&mut tree, &mut state, "box4", 350.0), 0.0));
    }

    #[test]
    fn root_and_nearest_skip_a_wrapper_with_nothing_to_scroll() {
        // The runner wraps the app root in a scroll viewport for keyboard
        // reveal; its content fits, so it must not capture the page's timeline.
        for source in [ScrollSource::Root, ScrollSource::Nearest] {
            let decorate = only("box0", ScrollTimeline::scroll().source(source));
            let wrapper = View::new()
                .style(
                    Style::new()
                        .width(400.0)
                        .height(VIEWPORT)
                        .overflow(Overflow::Scroll),
                )
                .child(page_root(&decorate));
            let mut tree = ViewTree::new(wrapper).unwrap();
            tree.compute_layout(400.0, VIEWPORT).unwrap();
            let mut state = InteractionContext::new();
            assert!(near(progress_at(&mut tree, &mut state, "box0", 350.0), 0.5));
        }
    }

    #[test]
    fn a_view_without_a_scroll_ancestor_has_no_progress() {
        let root = View::new()
            .style(Style::new().width(100.0).height(100.0))
            .child(
                View::new()
                    .key("lonely")
                    .style(Style::new().width(10.0).height(10.0))
                    .scroll_timeline(ScrollTimeline::scroll()),
            );
        let mut tree = ViewTree::new(root).unwrap();
        tree.compute_layout(100.0, 100.0).unwrap();
        let mut state = InteractionContext::new();
        state.drive_scroll_timelines(&mut tree);
        assert_eq!(state.scroll_progress("lonely"), None);
    }

    #[test]
    fn keyframes_reach_the_effective_style_below_hover() {
        let mut tree = page(&|key, view| {
            if key == "box2" {
                view.scroll_timeline(ScrollTimeline::view(ViewRange::Entry))
                    .scroll_style(StyleOverride::new().translation(0.0, 100.0))
                    .hover_style(StyleOverride::new().translation(0.0, 7.0))
            } else {
                view
            }
        });
        let mut state = InteractionContext::new();
        state.init_animations_from_tree(&tree, Transition::INSTANT);
        assert!(near(progress_at(&mut tree, &mut state, "box2", 200.0), 0.5));

        let id = tree.find_view_by_key("box2").unwrap();
        let style = tree.compute_effective_style(tree.view_at(id).unwrap(), &state);
        assert!(near(style.translation[1], 50.0));

        state.set_hovered(Some("box2"));
        state.update_animations(1.0);
        let style = tree.compute_effective_style(tree.view_at(id).unwrap(), &state);
        assert!(
            near(style.translation[1], 7.0),
            "hover wins: {}",
            style.translation[1]
        );
    }

    #[test]
    fn unchanged_offsets_raise_no_state_change() {
        let mut tree = page(&only("box2", ScrollTimeline::view(ViewRange::Cover)));
        let mut state = InteractionContext::new();
        progress_at(&mut tree, &mut state, "box2", 200.0);
        state.clear_state_changed();

        state.drive_scroll_timelines(&mut tree);
        assert!(!state.state_changed(), "same offset, same progress");

        scroll_to(&mut tree, 250.0);
        state.drive_scroll_timelines(&mut tree);
        assert!(state.state_changed(), "moved offset changes progress");
    }

    #[test]
    fn progress_survives_a_rebuild_and_is_pruned_with_its_key() {
        let decorate = only("box2", ScrollTimeline::view(ViewRange::Entry));
        let mut tree = page(&decorate);
        let mut state = InteractionContext::new();
        progress_at(&mut tree, &mut state, "box2", 200.0);

        tree.set_root(page_root(&decorate)).unwrap();
        tree.compute_layout(400.0, VIEWPORT).unwrap();
        state.prune_animations(&tree);
        assert!(near(state.scroll_progress("box2").unwrap(), 0.5));

        tree.set_root(View::new().style(Style::new().width(10.0).height(10.0)))
            .unwrap();
        state.prune_animations(&tree);
        assert_eq!(state.scroll_progress("box2"), None);
    }
}
