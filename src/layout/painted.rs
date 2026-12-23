//! Where every view is painted on the frame just rendered.
//!
//! Layout bounds say where a view was placed; this says where the user sees
//! it. The difference is everything that animates on top of layout: a FLIP
//! move paints the old position through a [`NodeTransform`] while its layout
//! box is already new, a shared-element flight paints both endpoints as one
//! interpolated box while the live destination is hidden, an exit ghost
//! paints a view whose key has already left the tree, and screens and
//! overlays paint their whole trees through a layer pose. A consumer judging
//! motion (the continuity detector in [`crate::continuity`]) needs the painted
//! answer, because judging layout would flag every animation that works.
//!
//! [`NodeTransform`]: super::types::NodeTransform

use std::borrow::Cow;
use std::collections::HashMap;

use crate::api::View;

use super::layer_transform::LayerTransform;
use super::overlay::overlay_poses;
use super::types::Rect;
use super::view_tree::ViewTree;
use super::view_tree_hit_test::{
    PaintFrame, Placement, ScrollPose, painted_aabb, place, tree_to_window,
};

/// A region's opacity at or below this is not painted.
const INVISIBLE: f32 = 0.001;

/// One view as painted on the current frame.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PaintedRegion {
    /// The view's engine key: its own `.key()`, or the path auto-key every
    /// tree assigns. Carriers ([`Carrier`]) refer to views by it. Overlay
    /// views are prefixed with `overlay:<layer key>/`, because each overlay is
    /// its own tree and auto-keys repeat across trees.
    pub key: Cow<'static, str>,
    /// What makes this the same region from frame to frame: the view's own
    /// `.key()` when it has one, else its child-index path from the nearest
    /// view that has one (`workshop-canvas/0/1`).
    ///
    /// An auto-key is a path from the root, so a wrapper added or removed
    /// anywhere above a view renames it, and the old path goes on to name a
    /// different view. A path from the nearest declared key survives every
    /// change outside that key's subtree.
    pub identity: Cow<'static, str>,
    /// Whether `identity` is a key the view's author set, which holds under
    /// any parent, rather than a path, which names a view only under its
    /// parent.
    pub declared: bool,
    /// The identity of the view this one is painted inside, `None` for a root
    /// or a region painted outside any tree (a morph, a ghost).
    pub parent: Option<Cow<'static, str>>,
    /// The engine key of a region this one takes over from: a shared morph
    /// continues the view it flies out of when that view's key differs from
    /// its destination's.
    pub continues: Option<Cow<'static, str>>,
    /// The view's accessibility role name (`"View"` for a plain container).
    /// A different role under the same identity is a different view.
    pub role: &'static str,
    /// A name a person can read: the view's own key when one was set, else its
    /// role, accessible label and identity.
    pub name: String,
    /// The painted box in window space, unclipped. A rotated view reports the
    /// axis-aligned box around its rotated quad.
    pub rect: Rect,
    /// `rect` clipped by every clipping ancestor; `None` when nothing of it
    /// is inside them.
    pub visible: Option<Rect>,
    /// Effective opacity: the cascade of `subtree_opacity`, per-node
    /// transform opacity, and the tree's or layer's own opacity.
    /// `Style::opacity` is not part of it, because it fades only the view's
    /// background, never what it contains.
    pub opacity: f32,
    /// The view's own placement, relative to what carries it; see [`Local`].
    pub local: Local,
    /// What paints this view, when something other than the view in its live
    /// tree does.
    pub carrier: Option<Carrier>,
}

impl PaintedRegion {
    /// Whether any of the region reaches the screen.
    pub fn is_painted(&self) -> bool {
        self.opacity > INVISIBLE
            && self
                .visible
                .is_some_and(|v| v.width > 0.0 && v.height > 0.0)
    }
}

/// A view's placement relative to its parent's content frame, in the
/// parent's layout units.
///
/// Every field is unchanged when only an ancestor moves, scales, scrolls or
/// fades, so a change in one of them is this view's own doing. `content_*`
/// is how the view places its children: a zoom or a scroll jump moves every
/// descendant while the view's own box stays put, and belongs to the view.
///
/// A region painted outside any tree (a morph, a ghost, an overlay or screen
/// root) is relative to the window.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Local {
    /// The painted box in the parent's content frame.
    pub rect: Rect,
    /// Where the view's children are placed from, relative to its own box:
    /// its scroll offset, as painted.
    pub content_offset: [f32; 2],
    /// The scale its children are painted at relative to the view:
    /// `subtree_scale` × its per-node transform scale.
    pub content_scale: f32,
    /// The view's own opacity factor, before its ancestors'.
    pub opacity: f32,
}

impl Local {
    /// Placement for a region the window carries directly.
    fn in_window(rect: Rect, opacity: f32) -> Self {
        Self {
            rect,
            content_offset: [0.0, 0.0],
            content_scale: 1.0,
            opacity,
        }
    }
}

/// An engine primitive that paints a region in place of its live view.
///
/// Each one ends exactly where the live view is, so the hand-over between a
/// carried region and its live view is seamless by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Carrier {
    /// Flying in a shared-element morph, or inside a view that is.
    SharedMorph,
    /// Animating out as a presence exit ghost after its key left the tree.
    ExitGhost,
    /// Inside a screen of an in-flight screen transition.
    Screen,
}

impl ViewTree {
    /// Every view's painted state on the frame just rendered, plus the regions
    /// painted outside the tree: shared-element flights, exit ghosts, both
    /// screens of a screen transition, and overlays.
    ///
    /// Where two sources paint the same key, the one painted above wins: a
    /// screen over the main tree, a flight over its hidden live endpoint.
    pub fn painted_regions(&self) -> Vec<PaintedRegion> {
        let viewport = self
            .cached_bounds()
            .map(|b| (b.width, b.height))
            .unwrap_or((0.0, 0.0));
        let viewport_clip = (viewport.0 > 0.0 && viewport.1 > 0.0)
            .then(|| Rect::new(0.0, 0.0, viewport.0, viewport.1));
        let mut regions = Regions::default();

        let main = TreeSpace {
            window_clip: viewport_clip,
            ..TreeSpace::main(self)
        };
        walk_tree(self, &main, &mut regions);

        if let Some(transition) = self.screen_transition() {
            let screen_clip = match (viewport_clip, transition.region) {
                (Some(vp), Some(region)) => Some(vp.intersection(&region).unwrap_or_default()),
                (a, b) => a.or(b),
            };
            for (role, base_z) in transition.draw_order() {
                let screen = transition.tree_for(role);
                let space = TreeSpace {
                    layer: Some(transition.layer_transform(role, base_z, viewport)),
                    window_clip: screen_clip,
                    carrier: Some(Carrier::Screen),
                    ..TreeSpace::main(screen)
                };
                walk_tree(screen, &space, &mut regions);
            }
        }

        if let Some(transition) = self.shared_transition() {
            for morph in &transition.morphs {
                let frame = morph.sample(transition.progress);
                let rect = main.to_window(self, frame.rect);
                // The flight stands in for its hidden destination, whose
                // identity the walk above already resolved.
                let (identity, role) = regions
                    .by_key(&morph.to_key)
                    .map_or((morph.to_key.clone(), "View"), |live| {
                        (live.identity.clone(), live.role)
                    });
                regions.insert(PaintedRegion {
                    key: morph.to_key.clone(),
                    name: identity.to_string(),
                    identity,
                    declared: true,
                    parent: None,
                    continues: (morph.from_key != morph.to_key).then(|| morph.from_key.clone()),
                    role,
                    rect,
                    visible: clip_window_rect(rect, viewport_clip),
                    opacity: main.opacity() * frame.opacity,
                    local: Local::in_window(rect, frame.opacity),
                    carrier: Some(Carrier::SharedMorph),
                });
            }
        }

        for ghost in &self.presence_ghosts {
            let pose = ghost.layer_transform();
            let rect = main.to_window(self, apply_layer(&pose, ghost.anchor_bounds));
            // The ghost's view has left the tree, so its identity cannot be
            // resolved here; a consumer joins it to its track by `key`.
            regions.insert(PaintedRegion {
                key: ghost.key.clone(),
                identity: ghost.key.clone(),
                declared: false,
                parent: None,
                continues: None,
                role: "View",
                name: ghost.key.to_string(),
                rect,
                visible: clip_window_rect(rect, viewport_clip),
                opacity: main.opacity() * pose.opacity,
                local: Local::in_window(rect, pose.opacity),
                carrier: Some(Carrier::ExitGhost),
            });
        }

        // Depth is not read here, so the layers need no z step.
        let poses = overlay_poses(self, viewport, 0.0);
        for (overlay, pose) in self.overlays().zip(poses) {
            let prefix = format!("overlay:{}/", overlay.key);
            let space = TreeSpace {
                layer: Some(pose),
                window_clip: viewport_clip,
                prefix: Some(&prefix),
                ..TreeSpace::main(&overlay.tree)
            };
            walk_tree(&overlay.tree, &space, &mut regions);
            for ghost in &overlay.tree.presence_ghosts {
                let ghost_pose = ghost.layer_transform();
                let rect =
                    space.to_window(&overlay.tree, apply_layer(&ghost_pose, ghost.anchor_bounds));
                let key: Cow<'static, str> = Cow::Owned(format!("{prefix}{}", ghost.key));
                regions.insert(PaintedRegion {
                    name: key.to_string(),
                    identity: key.clone(),
                    key,
                    declared: false,
                    parent: None,
                    continues: None,
                    role: "View",
                    rect,
                    visible: clip_window_rect(rect, viewport_clip),
                    opacity: space.opacity() * ghost_pose.opacity,
                    local: Local::in_window(rect, ghost_pose.opacity),
                    carrier: Some(Carrier::ExitGhost),
                });
            }
        }

        regions.into_vec()
    }
}

/// How one tree's views reach the window.
struct TreeSpace<'a> {
    /// The pose the whole tree is composited with, after its own render
    /// transform.
    layer: Option<LayerTransform>,
    /// Optional window-space spatial clip (used for region-scoped screen transitions).
    window_clip: Option<Rect>,
    /// Prefix that keeps this tree's keys distinct from other trees'.
    prefix: Option<&'a str>,
    /// Carrier every view in the tree is painted by.
    carrier: Option<Carrier>,
    /// The tree-level opacity: the render transform's.
    opacity: f32,
}

impl<'a> TreeSpace<'a> {
    fn main(tree: &ViewTree) -> Self {
        Self {
            layer: None,
            window_clip: None,
            prefix: None,
            carrier: None,
            opacity: tree.render_transform().map_or(1.0, |t| t.opacity),
        }
    }

    fn key(&self, view: &View) -> Option<Cow<'static, str>> {
        let key = view.key.as_ref()?;
        Some(match self.prefix {
            Some(prefix) => Cow::Owned(format!("{prefix}{key}")),
            None => key.clone(),
        })
    }

    /// Maps a tree-local rect to the window.
    fn to_window(&self, tree: &ViewTree, rect: Rect) -> Rect {
        let (x0, y0) = tree_to_window(tree, rect.x, rect.y);
        let (x1, y1) = tree_to_window(tree, rect.right(), rect.bottom());
        let rect = Rect::new(x0, y0, x1 - x0, y1 - y0);
        match &self.layer {
            Some(layer) => apply_layer(layer, rect),
            None => rect,
        }
    }

    fn opacity(&self) -> f32 {
        self.opacity * self.layer.as_ref().map_or(1.0, |l| l.opacity)
    }
}

/// What a view inherits from the views it is painted inside.
#[derive(Clone)]
struct Inherited {
    frame: PaintFrame,
    clip: Clip,
    opacity: f32,
    parent: Option<Cow<'static, str>>,
    /// Identity of the nearest ancestor with a key set by `.key()`.
    anchor: Option<Cow<'static, str>>,
    /// Child-index path from `anchor` (from the root when there is none).
    path: String,
    carrier: Option<Carrier>,
}

fn walk_tree(tree: &ViewTree, space: &TreeSpace<'_>, out: &mut Regions) {
    let root = Inherited {
        frame: PaintFrame::ROOT,
        clip: Clip::Unclipped,
        opacity: space.opacity(),
        parent: None,
        anchor: None,
        path: String::new(),
        carrier: space.carrier,
    };
    walk(tree, tree.root(), space, root, true, out);
}

fn walk(
    tree: &ViewTree,
    view: &View,
    space: &TreeSpace<'_>,
    inherited: Inherited,
    is_root: bool,
    out: &mut Regions,
) {
    let Some(Placement {
        bounds,
        rotation,
        children,
        ..
    }) = place(
        tree,
        view,
        &view.style,
        inherited.frame,
        ScrollPose::Current,
    )
    else {
        return;
    };
    let (Some(own_key), Some(key)) = (view.get_key(), space.key(view)) else {
        return;
    };
    let explicit = !own_key.starts_with("__");
    let identity = match (&inherited.anchor, explicit) {
        (Some(anchor), false) => Cow::Owned(format!("{anchor}/{}", inherited.path)),
        _ => key.clone(),
    };
    let role = view.a11y().role.name().unwrap_or("View");

    // The render transform, not the app's slot: a morph hides its live
    // destination by composing opacity 0 over whatever the app set.
    let own_opacity =
        tree.render_node_transform(view).map_or(1.0, |t| t.opacity) * view.style.subtree_opacity;
    let opacity = inherited.opacity * own_opacity;

    let carrier = if tree.morph_hidden.contains(own_key) {
        Some(Carrier::SharedMorph)
    } else {
        inherited.carrier
    };

    let painted = painted_aabb(bounds, rotation);
    let visible = inherited.clip.visible(painted);

    let rect = space.to_window(tree, painted);
    let mut local = local_placement(inherited.frame, painted, bounds, children, own_opacity);
    // A tree's root is carried by the window, through whatever pose the tree
    // is composited with: an overlay's entrance moves nothing inside it.
    if is_root {
        local.rect = rect;
        local.opacity = opacity;
    }
    out.insert(PaintedRegion {
        name: readable_name(view, role, &identity, explicit),
        key,
        identity: identity.clone(),
        declared: explicit,
        parent: inherited.parent.clone(),
        continues: None,
        role,
        rect,
        visible: visible
            .map(|v| space.to_window(tree, v))
            .and_then(|v| match space.window_clip {
                Some(clip) => v.intersection(&clip),
                None => Some(v),
            }),
        opacity,
        local,
        carrier,
    });

    // The root is clipped by the viewport, as `node_at` treats it.
    let clip = if is_root || view.style.overflow.clips() {
        inherited.clip.narrowed(bounds)
    } else {
        inherited.clip
    };

    let (anchor, path) = if explicit {
        (Some(identity.clone()), String::new())
    } else {
        (inherited.anchor, inherited.path)
    };
    for (i, child) in view.children.iter().enumerate() {
        let path = if path.is_empty() {
            i.to_string()
        } else {
            format!("{path}/{i}")
        };
        let for_child = Inherited {
            frame: children,
            clip,
            opacity,
            parent: Some(identity.clone()),
            anchor: anchor.clone(),
            path,
            carrier,
        };
        walk(tree, child, space, for_child, false, out);
    }
}

/// The intersection of a view's clipping ancestors, tree-local.
#[derive(Debug, Clone, Copy)]
enum Clip {
    Unclipped,
    To(Rect),
    /// Clipping ancestors that do not overlap: nothing inside is painted.
    Empty,
}

impl Clip {
    fn visible(self, rect: Rect) -> Option<Rect> {
        match self {
            Self::Unclipped => Some(rect),
            Self::To(clip) => rect.intersection(&clip),
            Self::Empty => None,
        }
    }

    fn narrowed(self, bounds: Rect) -> Self {
        match self.visible(bounds) {
            Some(rect) => Self::To(rect),
            None => Self::Empty,
        }
    }
}

fn local_placement(
    parent: PaintFrame,
    painted: Rect,
    bounds: Rect,
    children: PaintFrame,
    opacity: f32,
) -> Local {
    // A zero-scale parent paints nothing; its frame has no units to divide by.
    let unit = if parent.scale.abs() > f32::EPSILON {
        parent.scale
    } else {
        1.0
    };
    Local {
        rect: Rect::new(
            (painted.x - parent.x) / unit,
            (painted.y - parent.y) / unit,
            painted.width / unit,
            painted.height / unit,
        ),
        content_offset: [
            (children.x - bounds.x) / unit,
            (children.y - bounds.y) / unit,
        ],
        content_scale: children.scale / unit,
        opacity,
    }
}

fn readable_name(view: &View, role: &str, identity: &str, explicit: bool) -> String {
    if explicit {
        return identity.to_owned();
    }
    match &view.a11y().label {
        Some(label) => format!("{role} \"{label}\" ({identity})"),
        None => format!("{role} {identity}"),
    }
}

fn apply_layer(layer: &LayerTransform, rect: Rect) -> Rect {
    let [x, y, w, h] = layer.apply_rect([rect.x, rect.y, rect.width, rect.height]);
    Rect::new(x, y, w, h)
}

fn clip_window_rect(rect: Rect, clip: Option<Rect>) -> Option<Rect> {
    match clip {
        Some(clip) => rect.intersection(&clip),
        None => Some(rect),
    }
}

/// Regions in insertion order, where a later region with an identity
/// already present replaces the earlier one in place.
#[derive(Default)]
struct Regions {
    list: Vec<PaintedRegion>,
    by_identity: HashMap<Cow<'static, str>, usize>,
    by_key: HashMap<Cow<'static, str>, usize>,
}

impl Regions {
    fn insert(&mut self, region: PaintedRegion) {
        let i = match self.by_identity.get(&region.identity) {
            Some(&i) => i,
            None => {
                self.list.push(region.clone());
                self.list.len() - 1
            }
        };
        self.by_identity.insert(region.identity.clone(), i);
        self.by_key.insert(region.key.clone(), i);
        self.list[i] = region;
    }

    fn by_key(&self, key: &str) -> Option<&PaintedRegion> {
        self.by_key.get(key).map(|&i| &self.list[i])
    }

    fn into_vec(self) -> Vec<PaintedRegion> {
        self.list
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::api::design::Space;
    use crate::api::{ChildAnimation, Color, MotionPreference, Overflow, Style, Transition};
    use crate::layout::{InteractionContext, NodeTransform};

    const DT: f32 = 1.0 / 60.0;

    fn find<'a>(regions: &'a [PaintedRegion], key: &str) -> &'a PaintedRegion {
        let matches: Vec<&PaintedRegion> = regions.iter().filter(|r| r.key == key).collect();
        assert_eq!(matches.len(), 1, "exactly one region keyed {key:?}");
        matches[0]
    }

    fn close(a: Rect, b: Rect) -> bool {
        [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height]
            .iter()
            .all(|d| d.abs() < 0.01)
    }

    fn warm(tree: &mut ViewTree) {
        tree.compute_layout(800.0, 600.0).expect("layout");
        let state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    }

    /// Every transform `place` folds, at once: a zoomed canvas, a scrolled
    /// pane, a translated, a rotated and a node-transformed view.
    fn transformed_tree() -> View {
        let leaf = |key: &'static str| {
            View::new()
                .key(key)
                .style(Style::new().width(40.0).height(30.0))
        };
        View::new()
            .key("root")
            .style(Style::new().width(800.0).height(600.0).gap(Space::Px(0.0)))
            .child(
                View::new()
                    .key("canvas")
                    .style(Style::new().width(300.0).height(300.0).subtree_scale(0.5))
                    .child(leaf("zoomed"))
                    .child(
                        View::new()
                            .key("slid")
                            .style(Style::new().width(20.0).height(20.0).translation(15.0, 5.0)),
                    ),
            )
            .child(
                View::new()
                    .key("pane")
                    .style(
                        Style::new()
                            .width(200.0)
                            .height(100.0)
                            .overflow(Overflow::Scroll)
                            .column(),
                    )
                    .child(leaf("scrolled"))
                    .child(
                        View::new()
                            .key("tall")
                            .style(Style::new().width(200.0).height(400.0)),
                    ),
            )
            .child(leaf("rotated").style(Style::new().width(40.0).height(30.0).rotate(0.4)))
            .child(leaf("pushed"))
    }

    #[test]
    fn painted_rects_agree_with_rendered_bounds() {
        let mut tree = ViewTree::new(transformed_tree()).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        assert!(tree.set_scroll_offset_current_by_key("pane", 0.0, -35.0));
        assert!(tree.set_node_transform_by_key(
            "pushed",
            NodeTransform {
                offset: (12.0, -4.0),
                scale: 1.5,
                opacity: 0.5,
            },
        ));

        let regions = tree.painted_regions();
        for key in [
            "canvas", "zoomed", "slid", "pane", "scrolled", "rotated", "pushed",
        ] {
            let id = tree.find_view_by_key(key).expect("keyed view");
            let rendered = tree.get_rendered_bounds(id).expect("rendered bounds");
            let painted = find(&regions, key).rect;
            assert!(
                close(painted, rendered),
                "{key}: painted {painted:?}, rendered {rendered:?}"
            );
        }
        assert!((find(&regions, "pushed").opacity - 0.5).abs() < 1e-6);
        let scrolled = find(&regions, "scrolled");
        assert_eq!(
            scrolled.local.rect.y, 0.0,
            "the scroll is the pane's: the row has not moved within it"
        );
        assert_eq!(find(&regions, "pane").local.content_offset, [0.0, -35.0]);
        assert_eq!(find(&regions, "canvas").local.content_scale, 0.5);
        assert_eq!(
            find(&regions, "zoomed").local.rect,
            Rect::new(0.0, 0.0, 40.0, 30.0),
            "a child's local placement is in its parent's units, unscaled"
        );
    }

    #[test]
    fn a_view_scrolled_out_of_its_pane_is_not_visible() {
        let mut tree = ViewTree::new(transformed_tree()).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        tree.set_scroll_offset_current_by_key("pane", 0.0, -200.0);
        let regions = tree.painted_regions();
        assert!(!find(&regions, "scrolled").is_painted());
        assert!(find(&regions, "tall").is_painted());
    }

    fn row(keys: &[&str]) -> View {
        View::new()
            .key("list")
            .animate_children(ChildAnimation::new())
            .style(Style::new().width(600.0).height(100.0).gap(Space::Px(0.0)))
            .children(keys.iter().map(|k| {
                View::new().key(Cow::Owned((*k).to_owned())).style(
                    Style::new()
                        .width(100.0)
                        .height(50.0)
                        .background(Color::RED),
                )
            }))
    }

    fn settle(state: &mut InteractionContext, tree: &mut ViewTree) {
        for _ in 0..600 {
            if !state.update_presence(tree, DT) {
                return;
            }
        }
        panic!("presence did not settle");
    }

    #[test]
    fn a_flip_move_is_painted_where_it_was() {
        let mut tree = ViewTree::new(row(&["a", "b"])).expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        let mut state = InteractionContext::new();
        state.reconcile_presence(&tree, MotionPreference::NoPreference);
        settle(&mut state, &mut tree);
        let before = find(&tree.painted_regions(), "b").rect;

        tree.set_root(row(&["b"])).expect("rebuild");
        tree.compute_layout(800.0, 600.0).expect("layout");
        state.reconcile_presence(&tree, MotionPreference::NoPreference);
        state.update_presence(&mut tree, 1e-4);

        let b = find(&tree.painted_regions(), "b").rect;
        assert!(
            (b.x - before.x).abs() < 1.0,
            "glide starts at the old slot: {b:?} vs {before:?}"
        );
    }

    #[test]
    fn an_exit_ghost_is_painted_where_its_view_was() {
        let mut tree = ViewTree::new(row(&["a", "b"])).expect("tree");
        warm(&mut tree);
        let mut state = InteractionContext::new();
        state.reconcile_presence(&tree, MotionPreference::NoPreference);
        settle(&mut state, &mut tree);
        warm(&mut tree);
        let before = find(&tree.painted_regions(), "b").rect;

        tree.set_root(row(&["a"])).expect("rebuild");
        tree.compute_layout(800.0, 600.0).expect("layout");
        assert!(tree.has_presence_ghost("b"));

        let regions = tree.painted_regions();
        let ghost = find(&regions, "b");
        assert_eq!(ghost.carrier, Some(Carrier::ExitGhost));
        assert!(close(ghost.rect, before), "{:?} vs {before:?}", ghost.rect);
    }

    fn hero_tree(spacer: f32, size: (f32, f32)) -> View {
        View::new()
            .style(
                Style::new()
                    .width(400.0)
                    .height(400.0)
                    .column()
                    .gap(Space::Px(0.0)),
            )
            .child(View::new().style(Style::new().width(10.0).height(spacer)))
            .child(
                View::new()
                    .style(Style::new().width(size.0).height(size.1))
                    .background(Color::RED)
                    .transition_id("hero")
                    .child(
                        View::new()
                            .key("caption")
                            .style(Style::new().width(20.0).height(10.0)),
                    ),
            )
    }

    #[test]
    fn a_morph_is_painted_in_place_of_its_hidden_destination() {
        let mut tree = ViewTree::new(hero_tree(0.0, (100.0, 50.0))).expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(hero_tree(100.0, (300.0, 150.0)))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let regions = tree.painted_regions();
        let hero = find(&regions, "hero");
        assert_eq!(hero.carrier, Some(Carrier::SharedMorph));
        assert!(
            close(hero.rect, Rect::new(0.0, 0.0, 100.0, 50.0)),
            "{:?}",
            hero.rect
        );
        assert!(
            hero.opacity > 0.99,
            "the flight is painted, not the hidden copy"
        );
        assert_eq!(
            find(&regions, "caption").carrier,
            Some(Carrier::SharedMorph),
            "the destination's content rides with it"
        );
    }

    /// The glass workshop's minify: the split view around the canvas goes
    /// away, and every auto-key under it shifts. The canvas's own key does
    /// not, so everything identified from it keeps its identity.
    #[test]
    fn identity_survives_a_wrapper_above_the_nearest_key() {
        let canvas = || {
            View::new()
                .key("canvas")
                .style(Style::new().width(200.0).height(100.0))
                .child(View::new().child(View::new().style(Style::new().width(10.0).height(10.0))))
        };
        let identities = |root: View| {
            let mut tree = ViewTree::new(root).expect("tree");
            tree.compute_layout(800.0, 600.0).expect("layout");
            let regions = tree.painted_regions();
            let deepest = regions.last().expect("regions").clone();
            (deepest.key.to_string(), deepest.identity.to_string())
        };

        let (wrapped_key, wrapped) =
            identities(View::new().child(View::new().child(View::new().child(canvas()))));
        let (bare_key, bare) = identities(View::new().child(canvas()));
        assert_eq!(wrapped_key, "__@canvas/0/0");
        assert_eq!(
            wrapped_key, bare_key,
            "the anchored auto-key also survives outer wrappers"
        );
        assert_eq!(wrapped, "canvas/0/0");
        assert_eq!(bare, wrapped, "the identity did not");
    }

    #[test]
    fn overlay_keys_are_kept_apart_from_the_main_tree() {
        let mut tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().width(800.0).height(600.0)),
        )
        .expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");
        let mut overlay_tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().width(100.0).height(40.0)),
        )
        .expect("overlay");
        overlay_tree.compute_layout(800.0, 600.0).expect("layout");
        tree.set_overlay(crate::layout::OverlayLayer::new("menu", overlay_tree));

        let regions = tree.painted_regions();
        find(&regions, "root");
        find(&regions, "overlay:menu/root");
    }

    #[test]
    fn offscreen_overlay_is_clipped_to_no_visible_rect() {
        let mut tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().width(800.0).height(600.0)),
        )
        .expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");

        let mut drawer_tree = ViewTree::new(
            View::new()
                .key("drawer")
                .style(Style::new().width(280.0).height(600.0)),
        )
        .expect("overlay");
        drawer_tree.compute_layout(280.0, 600.0).expect("layout");
        drawer_tree.set_transform(crate::layout::RenderTransform::with_offset(520.0, 0.0));
        // At progress = 0.0, offset(280, 0) places the drawer at x = 800.0,
        // completely outside the 800×600 window viewport.
        let layer = crate::layout::OverlayLayer::new("drawer-layer", drawer_tree)
            .entry(crate::api::ViewTransition::offset(280.0, 0.0));
        tree.set_overlay(layer);

        let regions = tree.painted_regions();
        let drawer = find(&regions, "overlay:drawer-layer/drawer");
        assert!(
            drawer.visible.is_none(),
            "offscreen drawer should have no visible rect, got {:?}",
            drawer.visible
        );
    }

    #[test]
    fn overlay_presence_ghosts_are_emitted_with_overlay_prefix() {
        let mut tree = ViewTree::new(
            View::new()
                .key("root")
                .style(Style::new().width(800.0).height(600.0)),
        )
        .expect("tree");
        tree.compute_layout(800.0, 600.0).expect("layout");

        let build_toasts = |present: bool| {
            let mut stack = View::new()
                .key("stack")
                .style(Style::new().width(360.0).height(200.0).column())
                .animate_children(
                    ChildAnimation::new()
                        .spring(Transition::SNAPPY)
                        .exit(crate::api::ViewTransition::fade()),
                );
            if present {
                stack = stack.child(
                    View::new().key("toast-0").style(
                        Style::new()
                            .width(360.0)
                            .height(48.0)
                            .background(Color::RED),
                    ),
                );
            }
            let mut overlay_tree = ViewTree::new(stack).expect("overlay");
            overlay_tree.compute_layout(360.0, 200.0).expect("layout");
            overlay_tree
        };

        let state = InteractionContext::new();
        tree.set_overlay(crate::layout::OverlayLayer::new(
            "toasts",
            build_toasts(true),
        ));
        tree.warm_scene_caches(&state);
        // Replace overlay without "toast-0": `set_overlay` freezes an ExitGhost
        // from the warm overlay scene cache.
        tree.set_overlay(crate::layout::OverlayLayer::new(
            "toasts",
            build_toasts(false),
        ));

        let regions = tree.painted_regions();
        let ghost = find(&regions, "overlay:toasts/toast-0");
        assert_eq!(ghost.carrier, Some(Carrier::ExitGhost));
    }
}
