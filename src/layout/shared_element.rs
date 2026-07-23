//! Shared element transitions (hero animations): per-element morphs between
//! two laid-out geometries across a tree rebuild or a screen transition.
//!
//! A [`SharedElementTransition`] animates every element tagged with the same
//! [`transition_id`](crate::View::transition_id) in an old and new tree from
//! its old laid-out box to its new one — the classic card-expands-into-detail
//! morph. It is the fourth generalization of the compositor vocabulary, after
//! overlays (one tree, entry), screen transitions (two trees, one progress),
//! and presence (per-view enter/exit/FLIP): where all of those displace *one*
//! geometry toward identity, a morph interpolates *between two* concrete
//! geometry + style snapshots.
//!
//! # The model
//!
//! The element's own quad morphs **geometrically** — rect, per-corner radii,
//! background, border, and opacity lerp — so the silhouette stays continuous.
//! The subtree *content* (text, children) **cross-fades**: each endpoint's
//! frozen scene fragment is rect-mapped onto the interpolated box (an
//! anisotropic [`LayerTransform`](super::LayerTransform)) with alpha
//! `1 − progress` / `progress`. A fragment is only strongly visible near its
//! own endpoint, where its rect-map is near-identity — the cross-fade masks
//! the distortion of the in-between states. Fragments are lifted out of their
//! ancestor clips (a hero flies out of its list over everything) and the
//! whole morph is clipped to the interpolated rounded rect instead; nested
//! overflow clips inside a fragment are dropped for the flight.
//!
//! # Lifecycle
//!
//! 1. [`ViewTree::begin_shared_transition`](super::ViewTree::begin_shared_transition)
//!    arms matching for the next `set_root`; old-side snapshots are captured
//!    during that rebuild (beside presence exit capture, before the scene
//!    cache evicts them), and new endpoints resolve at the following layout.
//! 2. [`ViewTree::update_shared_transition`](super::ViewTree::update_shared_transition)
//!    ticks the driver each frame and lazily binds new-endpoint content from
//!    the warm scene cache.
//! 3. The renderer composites the morphs in the band `[`[`SHARED_ELEMENT_Z`]`,
//!    1000)` — above both screens of a simultaneous screen transition, below
//!    overlays. Live copies are suppressed via opacity-0
//!    [`NodeTransform`](super::types::NodeTransform)s while the morph flies.
//! 4. On [`Completed`](TransitionState::Completed) the consumer calls
//!    [`ViewTree::clear_shared_transition`](super::ViewTree::clear_shared_transition):
//!    suppression is restored and the snapshots are dropped. Because the morph
//!    at `progress == 1` reproduces the destination exactly, the swap is
//!    seamless.
//!
//! Snapshots exist only for the duration of the animation — no perpetual
//! offscreen cost, the screen-transition rule.

use std::borrow::Cow;
use std::collections::HashMap;

use crate::Shadow;
use crate::api::{Color, Quad, Transition, View};
use crate::math::Spring1D;

use super::layer_transform::LayerTransform;
use super::scene_cache::{CachedRawQuad, CachedSceneFragment};
use super::screen_transition::TransitionState;
use super::types::{ClipRegion, ClippedQuadGroup, NodeTransform, PositionedText, Rect};

/// Z-depth base of the shared-element band.
///
/// Morphs must clear **both** screens of a simultaneous screen transition
/// (`[SCREEN_TRANSITION_Z, 900)` — two layers ×
/// [`SCREEN_TRANSITION_LAYER_SPAN`](super::SCREEN_TRANSITION_LAYER_SPAN))
/// while staying below the overlay band at `1000`, so a modal opened
/// mid-morph still composites on top of the flying hero.
pub const SHARED_ELEMENT_Z: f32 = 900.0;

/// Height of the shared-element band: `[SHARED_ELEMENT_Z, SHARED_ELEMENT_Z +
/// SHARED_ELEMENT_BAND_SPAN)` = `[900, 1000)`, meeting the overlay band
/// exactly.
pub const SHARED_ELEMENT_BAND_SPAN: f32 = 100.0;

/// Z-span allocated to each morph within the band. Morphs stack in match
/// order, each in its own sub-band so overlapping heroes composite
/// deterministically; morphs past the last sub-band share it (z-clamped,
/// still rendered). Within a sub-band, a fragment's internal z is rebased to
/// its own minimum and clamped, so heroes with modest internal stacking keep
/// their ordering.
const MORPH_SPAN: f32 = 10.0;

/// Epsilon below a sub-band's upper bound that content is clamped to, keeping
/// clamped values strictly inside the sub-band.
const MORPH_Z_EPSILON: f32 = 0.01;

/// One endpoint of a morph: the element's laid-out geometry, the visual style
/// of its own quad, and its frozen subtree content.
#[derive(Debug, Clone)]
pub struct SharedElementSnapshot {
    /// Absolute laid-out bounds (layout space).
    pub bounds: Rect,
    /// Per-corner radii of the element's own quad
    /// `[top-left, top-right, bottom-right, bottom-left]`.
    pub corner_radii: [f32; 4],
    /// Background color of the element's own quad.
    pub background: Color,
    /// Border edges of the element's own quad.
    pub border: BorderSnapshot,
    /// Box-shadow stack of the element's own quad, in paint order. During
    /// flight the container paints the interpolated stack; the frozen
    /// fragments have their silhouette shadow stripped so elevation is
    /// painted exactly once.
    pub box_shadows: Vec<Shadow>,
    /// The element's effective opacity at capture: its style opacity times
    /// its [`NodeTransform`] opacity. A card removed mid-fade morphs from the
    /// opacity it actually had — the exit-ghost rule.
    pub opacity: f32,
    /// Frozen subtree primitives, in layout space. Empty until bound for a
    /// new endpoint whose scene fragment hasn't been generated yet.
    pub fragment: FrozenFragment,
}

/// Per-edge border capture: `(width, color)` per present edge, matching
/// [`Style`](crate::api::Style)'s border fields.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BorderSnapshot {
    /// Top edge.
    pub top: Option<(f32, Color)>,
    /// Right edge.
    pub right: Option<(f32, Color)>,
    /// Bottom edge.
    pub bottom: Option<(f32, Color)>,
    /// Left edge.
    pub left: Option<(f32, Color)>,
}

impl BorderSnapshot {
    /// Captures the border edges off a style.
    pub(super) fn from_style(style: &crate::api::Style) -> Self {
        Self {
            top: style.border_top,
            right: style.border_right,
            bottom: style.border_bottom,
            left: style.border_left,
        }
    }

    /// Lerps two border snapshots edge-wise. An edge present on one side only
    /// fades from/to zero width and zero alpha in the present edge's color,
    /// so a border appearing across the morph grows in rather than popping.
    fn lerp(&self, other: &Self, t: f32) -> Self {
        fn edge(a: Option<(f32, Color)>, b: Option<(f32, Color)>, t: f32) -> Option<(f32, Color)> {
            let (aw, ac, bw, bc) = match (a, b) {
                (None, None) => return None,
                (Some((aw, ac)), Some((bw, bc))) => (aw, ac, bw, bc),
                (Some((aw, ac)), None) => (aw, ac, 0.0, Color { a: 0.0, ..ac }),
                (None, Some((bw, bc))) => (0.0, Color { a: 0.0, ..bc }, bw, bc),
            };
            Some((aw + (bw - aw) * t, ac.lerp(bc, t)))
        }
        Self {
            top: edge(self.top, other.top, t),
            right: edge(self.right, other.right, t),
            bottom: edge(self.bottom, other.bottom, t),
            left: edge(self.left, other.left, t),
        }
    }

    /// Writes the edges onto a style, scaling every edge alpha by `opacity`.
    fn apply_to(&self, style: &mut crate::api::Style, opacity: f32) {
        fn dim(e: Option<(f32, Color)>, opacity: f32) -> Option<(f32, Color)> {
            e.map(|(w, mut c)| {
                c.a *= opacity;
                (w, c)
            })
        }
        style.border_top = dim(self.top, opacity);
        style.border_right = dim(self.right, opacity);
        style.border_bottom = dim(self.bottom, opacity);
        style.border_left = dim(self.left, opacity);
    }
}

/// Frozen subtree primitives for one endpoint, lifted out of their ancestor
/// clip context (the morph clips to its own interpolated rounded rect
/// instead).
#[derive(Debug, Clone, Default)]
pub struct FrozenFragment {
    /// The subtree's quads from its last generated frame.
    pub quads: Vec<Quad>,
    /// The subtree's text from its last generated frame.
    pub text: Vec<PositionedText>,
}

impl FrozenFragment {
    /// Freezes a scene-cache fragment, stripping the ancestor clip context
    /// and cache keys: a flying hero is clipped by the morph container, not
    /// by its old scroll viewport, and must never collide with the live
    /// destination in the text hit-test or scroll caches (ghost rule).
    /// Nested overflow clips inside the fragment are dropped for the flight.
    ///
    /// Silhouette shadows are stripped too: the morph container paints the
    /// interpolated stack, so a quad spanning the element's own bounds
    /// keeping its shadow would double the elevation. Descendant shadows
    /// stay — they are content and cross-fade.
    pub(super) fn from_cached(fragment: &CachedSceneFragment) -> Self {
        let quads = fragment
            .raw_quads
            .iter()
            .map(|raw: &CachedRawQuad| {
                let mut quad = raw.quad.clone();
                if spans_fragment_bounds(&quad, fragment) {
                    strip_shadows(&mut quad);
                }
                quad
            })
            .collect();
        let text = fragment
            .text
            .iter()
            .map(|t| {
                let mut t = t.clone();
                t.scroll_container_key = None;
                t.view_key = None;
                t.edit_info = None;
                t
            })
            .collect();
        Self { quads, text }
    }
}

/// Whether a frozen quad occupies the element's own laid-out box (within
/// float-accumulation noise) — the silhouette whose elevation the morph
/// container takes over.
fn spans_fragment_bounds(quad: &Quad, fragment: &CachedSceneFragment) -> bool {
    const EPS: f32 = 0.1;
    (quad.position[0] - fragment.position.0).abs() < EPS
        && (quad.position[1] - fragment.position.1).abs() < EPS
        && (quad.size[0] - fragment.size.0).abs() < EPS
        && (quad.size[1] - fragment.size.1).abs() < EPS
}

/// Removes a quad's box shadows from both places they can live: the style
/// list and an inline material (interaction effects mirror style shadows
/// into one, and the inline material wins at instance conversion).
fn strip_shadows(quad: &mut Quad) {
    quad.style.box_shadows.clear();
    if let Some(material) = quad.style.inline_material.take() {
        quad.style.inline_material = Some(material.box_shadow(Vec::new()));
    }
}

/// One matched element's morph: two snapshots and their blend.
#[derive(Debug, Clone)]
pub struct SharedElementMorph {
    /// The transition id both endpoints carry.
    pub id: Cow<'static, str>,
    /// Stable key of the destination view — suppression handle and the
    /// scene-cache key its content binds from.
    pub to_key: Cow<'static, str>,
    /// The old endpoint (captured before the rebuild / from the outgoing
    /// screen).
    pub from: SharedElementSnapshot,
    /// The new endpoint (resolved after layout / from the incoming screen).
    pub to: SharedElementSnapshot,
    /// Whether the new endpoint's content has been bound from the scene
    /// cache. `to.fragment` may legitimately stay empty for a content-less
    /// destination; this flag distinguishes "not yet bound" from "bound
    /// empty".
    pub(super) to_content_bound: bool,
}

impl SharedElementMorph {
    /// Whether the new endpoint's content has been bound from the scene cache
    /// (a fresh destination's fragment exists only after its first generated
    /// frame).
    pub fn to_content_bound(&self) -> bool {
        self.to_content_bound
    }
}

/// A morph sampled at a progress: the interpolated container geometry plus
/// the two content rect-maps and their cross-fade weights.
#[derive(Debug, Clone)]
pub struct MorphFrame {
    /// Interpolated container box (per-component rect lerp — exact for
    /// boxes).
    pub rect: Rect,
    /// Interpolated per-corner radii, clamped to the box's half-min-extent so
    /// mid-flight rects never carry invalid radii.
    pub corner_radii: [f32; 4],
    /// Interpolated background color.
    pub background: Color,
    /// Interpolated border.
    pub border: BorderSnapshot,
    /// Interpolated box-shadow stack, regrouped outer-first then inset:
    /// the two classes paint in disjoint regions (outside vs inside the
    /// shape), so their relative order is visually free.
    pub box_shadows: Vec<Shadow>,
    /// Interpolated container opacity.
    pub opacity: f32,
    /// Rect-map for the `from` fragment (`from.bounds` → `rect`), alpha
    /// `(1 − progress) · from.opacity`. `z_offset` is zero — the collectors
    /// band z.
    pub from_xform: LayerTransform,
    /// Rect-map for the `to` fragment (`to.bounds` → `rect`), alpha
    /// `progress · to.opacity`.
    pub to_xform: LayerTransform,
}

/// The transform mapping `src` onto `dst`: anisotropic scale about the source
/// origin, then translate. Degenerate source extents map with unit scale.
fn rect_map(src: Rect, dst: Rect, opacity: f32) -> LayerTransform {
    let sx = if src.width > f32::EPSILON {
        dst.width / src.width
    } else {
        1.0
    };
    let sy = if src.height > f32::EPSILON {
        dst.height / src.height
    } else {
        1.0
    };
    LayerTransform {
        scale: [sx, sy],
        anchor: [src.x, src.y],
        offset: [dst.x - src.x, dst.y - src.y],
        opacity,
        z_offset: 0.0,
    }
}

#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// A shadow's zero-alpha twin: same geometry, invisible. The pad partner
/// for a shadow present on only one endpoint, so it fades in place instead
/// of popping (the CSS box-shadow transition rule).
fn faded(shadow: Shadow) -> Shadow {
    Shadow {
        color: shadow.color.with_alpha(0.0),
        ..shadow
    }
}

/// Lerps two shadow stacks: outer pairs with outer and inset with inset,
/// index-wise in paint order; a missing partner pads with [`faded`]. Output
/// regroups as outers-then-insets (see [`MorphFrame::box_shadows`]).
fn lerp_shadow_stacks(from: &[Shadow], to: &[Shadow], t: f32) -> Vec<Shadow> {
    let mut out = Vec::new();
    for inset in [false, true] {
        let f: Vec<Shadow> = from.iter().filter(|s| s.inset == inset).copied().collect();
        let g: Vec<Shadow> = to.iter().filter(|s| s.inset == inset).copied().collect();
        for i in 0..f.len().max(g.len()) {
            let (a, b) = match (f.get(i).copied(), g.get(i).copied()) {
                (Some(a), Some(b)) => (a, b),
                (Some(a), None) => (a, faded(a)),
                (None, Some(b)) => (faded(b), b),
                (None, None) => continue,
            };
            out.push(Shadow {
                offset: [
                    lerp(a.offset[0], b.offset[0], t),
                    lerp(a.offset[1], b.offset[1], t),
                ],
                blur: lerp(a.blur, b.blur, t).max(0.0),
                spread: lerp(a.spread, b.spread, t),
                color: a.color.lerp(b.color, t),
                inset,
            });
        }
    }
    out
}

impl SharedElementMorph {
    /// Samples the morph at `progress` (`0` = old endpoint, `1` = new).
    ///
    /// `sample(0)` reproduces `from` exactly and `sample(1)` reproduces `to`
    /// exactly — the seamlessness invariant both hand-offs rely on.
    pub fn sample(&self, progress: f32) -> MorphFrame {
        let t = progress;
        let rect = Rect::new(
            lerp(self.from.bounds.x, self.to.bounds.x, t),
            lerp(self.from.bounds.y, self.to.bounds.y, t),
            lerp(self.from.bounds.width, self.to.bounds.width, t),
            lerp(self.from.bounds.height, self.to.bounds.height, t),
        );
        let radius_cap = (rect.width.min(rect.height) / 2.0).max(0.0);
        let mut corner_radii = [0.0; 4];
        for (i, r) in corner_radii.iter_mut().enumerate() {
            *r = lerp(self.from.corner_radii[i], self.to.corner_radii[i], t).min(radius_cap);
        }
        MorphFrame {
            rect,
            corner_radii,
            background: self.from.background.lerp(self.to.background, t),
            border: self.from.border.lerp(&self.to.border, t),
            box_shadows: lerp_shadow_stacks(&self.from.box_shadows, &self.to.box_shadows, t),
            opacity: lerp(self.from.opacity, self.to.opacity, t),
            from_xform: rect_map(self.from.bounds, rect, (1.0 - t) * self.from.opacity),
            to_xform: rect_map(self.to.bounds, rect, t * self.to.opacity),
        }
    }
}

/// Where a [`SharedElementTransition`]'s progress comes from.
#[derive(Debug)]
pub enum MorphDriver {
    /// Standalone (rebuild case): the transition owns its spring, targeting
    /// `1.0`.
    Spring(Spring1D),
    /// Riding a screen transition: progress mirrors
    /// [`ViewTree::screen_transition`](super::ViewTree::screen_transition)'s
    /// each tick and completes with it — one timeline by construction, so the
    /// hero cannot drift from the push it is riding.
    ScreenSync,
}

/// A transient set of shared-element morphs driven by one progress.
///
/// Lives in a single optional slot on [`ViewTree`](super::ViewTree), beside
/// (and composable with) the screen-transition slot. See the module docs for
/// the lifecycle.
#[derive(Debug)]
pub struct SharedElementTransition {
    /// The matched morphs, in old-tree match order (their compositing order).
    pub morphs: Vec<SharedElementMorph>,
    /// Progress source.
    pub(super) driver: MorphDriver,
    /// Current progress, mirrored from the driver for the renderer.
    pub progress: f32,
    /// Whether the transition is still running or has settled.
    pub state: TransitionState,
    /// Main-tree keys whose `NodeTransform` this transition replaced with
    /// opacity-0 suppression, with the prior transform to restore at clear.
    /// Empty for screen-synced morphs (the suppressed screen trees die with
    /// the screen transition).
    pub(super) suppressed: Vec<(Cow<'static, str>, Option<NodeTransform>)>,
}

impl SharedElementTransition {
    /// Creates a running transition with its own spring configured from
    /// `transition`, or an immediately-completed one when `morphs` is empty
    /// (nothing matched — the consumer still observes completion).
    pub(super) fn with_spring(morphs: Vec<SharedElementMorph>, transition: Transition) -> Self {
        let mut spring = Spring1D::new(0.0).configure(transition.stiffness, transition.damping);
        spring.set_target(1.0);
        let instant = morphs.is_empty();
        if instant {
            spring.snap_to_target();
        }
        Self {
            morphs,
            driver: MorphDriver::Spring(spring),
            progress: if instant { 1.0 } else { 0.0 },
            state: if instant {
                TransitionState::Completed
            } else {
                TransitionState::Running
            },
            suppressed: Vec::new(),
        }
    }

    /// Creates a transition that mirrors the screen transition's progress.
    pub(super) fn screen_synced(morphs: Vec<SharedElementMorph>) -> Self {
        let instant = morphs.is_empty();
        Self {
            morphs,
            driver: MorphDriver::ScreenSync,
            progress: if instant { 1.0 } else { 0.0 },
            state: if instant {
                TransitionState::Completed
            } else {
                TransitionState::Running
            },
            suppressed: Vec::new(),
        }
    }

    /// An immediately-completed transition (reduced motion / nothing
    /// matched): no snapshots, no suppression, instant swap.
    pub(super) fn completed() -> Self {
        Self {
            morphs: Vec::new(),
            driver: MorphDriver::Spring(Spring1D::new(1.0)),
            progress: 1.0,
            state: TransitionState::Completed,
            suppressed: Vec::new(),
        }
    }

    /// Whether the transition has settled and awaits `clear`.
    pub fn is_completed(&self) -> bool {
        self.state == TransitionState::Completed
    }

    /// Whether this transition mirrors a screen transition's progress (and so
    /// lives and dies with the screen slot).
    ///
    /// Consumers use this to scope their completion handshake: a standalone
    /// transition is theirs to [`clear`](super::ViewTree::clear_shared_transition)
    /// after observing [`is_completed`](Self::is_completed); a screen-synced one
    /// is cleared by
    /// [`clear_screen_transition`](super::ViewTree::clear_screen_transition).
    pub fn is_screen_synced(&self) -> bool {
        matches!(self.driver, MorphDriver::ScreenSync)
    }

    /// Advances an owned spring by `dt`. Screen-synced transitions are
    /// advanced by [`ViewTree::update_shared_transition`](super::ViewTree::update_shared_transition)
    /// mirroring the screen slot instead. Returns `true` while animating.
    pub(super) fn tick(&mut self, dt: f32) -> bool {
        if self.state == TransitionState::Completed {
            return false;
        }
        match self.driver {
            MorphDriver::Spring(ref mut spring) => {
                let animating = spring.update(dt);
                self.progress = spring.current;
                if !animating {
                    self.state = TransitionState::Completed;
                }
                animating
            }
            MorphDriver::ScreenSync => false,
        }
    }

    /// The z base of morph `index`'s sub-band within the shared-element band.
    fn morph_z_base(index: usize) -> f32 {
        let max_index = (SHARED_ELEMENT_BAND_SPAN / MORPH_SPAN) as usize - 1;
        SHARED_ELEMENT_Z + index.min(max_index) as f32 * MORPH_SPAN
    }
}

// =============================================================================
// Matching
// =============================================================================

/// `(transition_id, key)` pairs in document order.
type TaggedIds = Vec<(Cow<'static, str>, Cow<'static, str>)>;

/// Collects `(transition_id, key)` for every tagged view in a (built or
/// unbuilt) view tree, in document order — the order morphs composite in.
/// Ids appearing more than once are disqualified — deterministic
/// non-participation beats guessing which of two elements is "the" hero —
/// and returned separately for logging.
pub(super) fn collect_transition_ids(root: &View) -> (TaggedIds, Vec<Cow<'static, str>>) {
    let mut ids: TaggedIds = Vec::new();
    collect_ids_recursive(root, &mut ids);
    let mut counts: HashMap<String, usize> = HashMap::new();
    for (id, _) in &ids {
        *counts.entry(id.as_ref().to_owned()).or_default() += 1;
    }
    let duplicates: Vec<Cow<'static, str>> = counts
        .iter()
        .filter(|(_, n)| **n > 1)
        .map(|(id, _)| Cow::Owned(id.clone()))
        .collect();
    if !duplicates.is_empty() {
        ids.retain(|(id, _)| counts[id.as_ref()] == 1);
    }
    (ids, duplicates)
}

fn collect_ids_recursive(view: &View, ids: &mut TaggedIds) {
    // A tagged view always has a key: `transition_id` installs itself as the
    // key when none is set.
    if let (Some(id), Some(key)) = (view.get_transition_id(), view.get_key()) {
        ids.push((Cow::Owned(id.to_owned()), Cow::Owned(key.to_owned())));
    }
    for child in &view.children {
        collect_ids_recursive(child, ids);
    }
}

/// Finds the view carrying `key` in an unbuilt [`View`] tree (pre-layout —
/// `key_to_id` is unavailable during `set_root` capture).
pub(super) fn find_view_by_key_in<'a>(view: &'a View, key: &str) -> Option<&'a View> {
    if view.get_key() == Some(key) {
        return Some(view);
    }
    view.children
        .iter()
        .find_map(|child| find_view_by_key_in(child, key))
}

impl SharedElementSnapshot {
    /// Captures a snapshot: the view's own quad's visual fields, the
    /// effective opacity (style × node-transform), and the given laid-out
    /// bounds and frozen content.
    pub(super) fn capture(
        view: &View,
        node_opacity: f32,
        bounds: Rect,
        fragment: FrozenFragment,
    ) -> Self {
        let style = &view.style;
        Self {
            bounds,
            corner_radii: style.corner_radii,
            background: style.background,
            border: BorderSnapshot::from_style(style),
            box_shadows: style.box_shadows.clone(),
            opacity: (style.opacity * node_opacity).clamp(0.0, 1.0),
            fragment,
        }
    }
}

/// Old-side snapshots captured during an armed `set_root`, held on the tree
/// until the next layout resolves their new endpoints.
#[derive(Debug)]
pub(super) struct PendingSharedCapture {
    /// Spring configuration for the transition once it resolves.
    pub(super) transition: Transition,
    /// `(transition_id, old snapshot)` in old-tree document order.
    pub(super) old: Vec<(Cow<'static, str>, SharedElementSnapshot)>,
}

/// The opacity-0 [`NodeTransform`] that hides a live copy while its morph
/// flies.
fn suppression_transform() -> NodeTransform {
    NodeTransform {
        offset: (0.0, 0.0),
        scale: 1.0,
        opacity: 0.0,
    }
}

/// Captures one endpoint snapshot from a live, laid-out tree with a warm
/// scene cache (the screen-transition match path).
fn snapshot_from_tree(
    tree: &super::view_tree::ViewTree,
    key: &str,
) -> Option<SharedElementSnapshot> {
    let fragment = tree.scene_cache_fragment(key)?;
    let bounds = Rect::new(
        fragment.position.0,
        fragment.position.1,
        fragment.size.0,
        fragment.size.1,
    );
    let frozen = FrozenFragment::from_cached(fragment);
    let view = find_view_by_key_in(tree.root(), key)?;
    let node_opacity = tree
        .find_view_by_key(key)
        .and_then(|id| tree.node_transforms.get(&id))
        .map(|nt| nt.opacity)
        .unwrap_or(1.0);
    Some(SharedElementSnapshot::capture(
        view,
        node_opacity,
        bounds,
        frozen,
    ))
}

impl super::view_tree::ViewTree {
    /// Captures old-side shared-element snapshots during an armed rebuild.
    ///
    /// Called from [`set_root`](Self::set_root) beside presence exit capture,
    /// **before** `build_layout_tree` — its cache cleanup evicts removed
    /// keys' scene fragments, the very primitives the snapshots freeze. A
    /// tagged element whose fragment was never cached cannot morph: the pair
    /// is skipped and logged, never silently frozen (the ghost rule).
    ///
    /// `old_transforms` is the outgoing tree's per-key [`NodeTransform`]s: an
    /// element removed mid-fade snapshots the opacity it actually had.
    pub(super) fn capture_shared_elements(
        &mut self,
        old_root: &View,
        old_transforms: &[(Cow<'static, str>, NodeTransform)],
    ) {
        let Some(transition) = self.shared_armed.take() else {
            return;
        };
        let (ids, duplicates) = collect_transition_ids(old_root);
        for dup in &duplicates {
            tracing::debug!(
                "shared element: transition id {dup:?} appears more than once in the \
                 outgoing tree; skipping it for this rebuild"
            );
        }
        let mut old = Vec::with_capacity(ids.len());
        for (id, key) in ids {
            let Some(fragment) = self.scene_cache_fragment(&key) else {
                tracing::debug!(
                    "shared element: no cached fragment for {key:?}; the element \
                     cannot morph this rebuild (never rendered on the cached path)"
                );
                continue;
            };
            let bounds = Rect::new(
                fragment.position.0,
                fragment.position.1,
                fragment.size.0,
                fragment.size.1,
            );
            let frozen = FrozenFragment::from_cached(fragment);
            let Some(view) = find_view_by_key_in(old_root, &key) else {
                continue;
            };
            let node_opacity = old_transforms
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, nt)| nt.opacity)
                .unwrap_or(1.0);
            old.push((
                id,
                SharedElementSnapshot::capture(view, node_opacity, bounds, frozen),
            ));
        }
        self.shared_pending = Some(PendingSharedCapture { transition, old });
    }

    /// Resolves an armed rebuild's pending captures against the freshly
    /// laid-out tree: matches ids, snapshots new endpoints (content binds
    /// lazily from the scene cache once the destination renders), suppresses
    /// the live destinations, and installs the running transition.
    ///
    /// Ids with no new-tree counterpart simply drop out — the element exited,
    /// and presence owns exits. An armed rebuild where nothing matched
    /// installs an immediately-completed transition so the consumer's
    /// completion observation is uniform.
    pub(super) fn resolve_shared_pending(&mut self) {
        let Some(pending) = self.shared_pending.take() else {
            return;
        };
        let (new_ids, duplicates) = collect_transition_ids(&self.root);
        for dup in &duplicates {
            tracing::debug!(
                "shared element: transition id {dup:?} appears more than once in the \
                 new tree; skipping it for this rebuild"
            );
        }
        let new_map: HashMap<&str, &Cow<'static, str>> =
            new_ids.iter().map(|(id, key)| (id.as_ref(), key)).collect();

        let mut morphs = Vec::new();
        let mut suppressed: Vec<(Cow<'static, str>, Option<NodeTransform>)> = Vec::new();
        for (id, from) in pending.old {
            let Some(&key) = new_map.get(id.as_ref()) else {
                continue; // exit-only: presence owns it
            };
            let key = key.clone();
            let Some(view_id) = self.find_view_by_key(&key) else {
                continue;
            };
            let Some(bounds) = self.get_bounds(view_id) else {
                continue;
            };
            let Some(view) = find_view_by_key_in(&self.root, &key) else {
                continue;
            };
            let prior = self.node_transforms.get(&view_id).copied();
            let node_opacity = prior.map(|nt| nt.opacity).unwrap_or(1.0);
            morphs.push(SharedElementMorph {
                id,
                to_key: key.clone(),
                from,
                to: SharedElementSnapshot::capture(
                    view,
                    node_opacity,
                    bounds,
                    FrozenFragment::default(),
                ),
                to_content_bound: false,
            });
            suppressed.push((key, prior));
        }

        for (key, _) in &suppressed {
            self.set_node_transform_by_key(key, suppression_transform());
        }
        let mut transition = SharedElementTransition::with_spring(morphs, pending.transition);
        transition.suppressed = suppressed;
        self.shared_element_transition = Some(Box::new(transition));
    }

    /// Matches shared elements between the two screens of a beginning screen
    /// transition, installing a screen-synced morph set and hiding both live
    /// copies for the flight. Both screen trees are laid out at this point;
    /// their fragment caches are populated with one cached scene generation
    /// each (fresh screen trees arrive cold). That generation runs with a
    /// neutral interaction state — a hero's hover styling is not carried into
    /// the flight (v1 limit).
    pub(super) fn match_screen_shared_elements(
        &mut self,
        mut transition: super::screen_transition::ScreenTransition,
    ) -> super::screen_transition::ScreenTransition {
        if self.motion_preference.prefers_reduced() {
            return transition;
        }
        let (out_ids, out_dups) = collect_transition_ids(transition.outgoing.root());
        let (in_ids, in_dups) = collect_transition_ids(transition.incoming.root());
        for dup in out_dups.iter().chain(in_dups.iter()) {
            tracing::debug!(
                "shared element: transition id {dup:?} appears more than once in a \
                 screen tree; skipping it for this transition"
            );
        }
        let in_map: HashMap<&str, &Cow<'static, str>> =
            in_ids.iter().map(|(id, key)| (id.as_ref(), key)).collect();
        let pairs: Vec<(Cow<'static, str>, Cow<'static, str>, Cow<'static, str>)> = out_ids
            .into_iter()
            .filter_map(|(id, out_key)| {
                let in_key = (*in_map.get(id.as_ref())?).clone();
                Some((id, out_key, in_key))
            })
            .collect();
        if pairs.is_empty() {
            return transition;
        }

        let neutral = super::InteractionContext::new();
        let no_cached_scrolls = std::collections::HashSet::new();
        let _ = transition.outgoing.generate_clipped_scene_with_cache(
            &neutral,
            1.0,
            &no_cached_scrolls,
        );
        let _ = transition.incoming.generate_clipped_scene_with_cache(
            &neutral,
            1.0,
            &no_cached_scrolls,
        );

        let mut morphs = Vec::new();
        for (id, out_key, in_key) in pairs {
            let Some(from) = snapshot_from_tree(&transition.outgoing, &out_key) else {
                continue;
            };
            let Some(to) = snapshot_from_tree(&transition.incoming, &in_key) else {
                continue;
            };
            morphs.push(SharedElementMorph {
                id,
                to_key: in_key.clone(),
                from,
                to,
                to_content_bound: true,
            });
            transition
                .outgoing
                .set_node_transform_by_key(&out_key, suppression_transform());
            transition
                .incoming
                .set_node_transform_by_key(&in_key, suppression_transform());
        }
        if !morphs.is_empty() {
            self.shared_element_transition =
                Some(Box::new(SharedElementTransition::screen_synced(morphs)));
        }
        transition
    }
}

// =============================================================================
// Render collection
// =============================================================================

/// Builds the interpolated container quad for one morph frame.
fn container_quad(frame: &MorphFrame, z: f32) -> Quad {
    let mut style = crate::api::Style::new().background(Color {
        a: frame.background.a * frame.opacity,
        ..frame.background
    });
    style.corner_radii = frame.corner_radii;
    frame.border.apply_to(&mut style, frame.opacity);
    style.box_shadows = frame
        .box_shadows
        .iter()
        .map(|s| Shadow {
            color: s.color.with_alpha(s.color.a * frame.opacity),
            ..*s
        })
        .collect();
    Quad::new()
        .at(frame.rect.x, frame.rect.y)
        .z(z)
        .size(frame.rect.width, frame.rect.height)
        .with_style(style)
}

/// The minimum z across a fragment's primitives, for rebasing its internal
/// stacking into a morph sub-band.
fn fragment_min_z(fragment: &FrozenFragment) -> f32 {
    let quad_min = fragment
        .quads
        .iter()
        .map(|q| q.position[2])
        .fold(f32::INFINITY, f32::min);
    let text_min = fragment
        .text
        .iter()
        .map(|t| t.z_index)
        .fold(f32::INFINITY, f32::min);
    let min = quad_min.min(text_min);
    if min.is_finite() { min } else { 0.0 }
}

/// Emits one endpoint fragment's primitives, rect-mapped and z-rebased into
/// `[sub_base, sub_ceiling)`, clipped to the interpolated container rect.
fn emit_fragment(
    fragment: &FrozenFragment,
    xform: &LayerTransform,
    sub_base: f32,
    sub_ceiling: f32,
    clip_rect: [f32; 4],
    quads: &mut Vec<Quad>,
    text: &mut Vec<PositionedText>,
) {
    if xform.opacity < 0.001 {
        return;
    }
    let rebase = sub_base - fragment_min_z(fragment);
    for quad in &fragment.quads {
        let mut quad = quad.clone();
        let mut xf = *xform;
        xf.z_offset = rebase;
        xf.apply_quad(&mut quad);
        quad.position[2] = quad.position[2].min(sub_ceiling);
        quads.push(quad);
    }
    for t in &fragment.text {
        let mut t = t.clone();
        let mut xf = *xform;
        xf.z_offset = rebase;
        xf.apply_text(&mut t);
        t.z_index = t.z_index.min(sub_ceiling);
        // The morph container is the only clip in flight: intersect the
        // rect-mapped text clip (if any) with the container rect.
        t.clip_bounds = Some(match t.clip_bounds {
            Some(cb) => intersect_rects(cb, clip_rect),
            None => clip_rect,
        });
        text.push(t);
    }
}

fn intersect_rects(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let x0 = a[0].max(b[0]);
    let y0 = a[1].max(b[1]);
    let x1 = (a[0] + a[2]).min(b[0] + b[2]);
    let y1 = (a[1] + a[3]).min(b[1] + b[3]);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}

/// Collects the composited render data for every morph, flat-path variant.
///
/// Returns z-banded quads and text in the shared-element band; the flat
/// path's z-sort interleaves them with the rest of the frame. Content is
/// clipped rectangularly to the interpolated container (text via
/// `clip_bounds`; the flat path has no rounded-clip machinery — the clipped
/// path carries the rounded clip).
pub fn collect_shared_element_render_data(
    transition: &SharedElementTransition,
) -> (Vec<Quad>, Vec<PositionedText>) {
    let mut quads = Vec::new();
    let mut text = Vec::new();

    for (index, morph) in transition.morphs.iter().enumerate() {
        let frame = morph.sample(transition.progress);
        if frame.opacity < 0.001
            && frame.from_xform.opacity < 0.001
            && frame.to_xform.opacity < 0.001
        {
            continue;
        }
        let base = SharedElementTransition::morph_z_base(index);
        let clip = [
            frame.rect.x,
            frame.rect.y,
            frame.rect.width,
            frame.rect.height,
        ];
        quads.push(container_quad(&frame, base));

        // Draw order within the morph: container, then `to` content, then
        // `from` content — each in its own z third of the sub-band.
        let third = MORPH_SPAN / 3.0;
        emit_fragment(
            &morph.to.fragment,
            &frame.to_xform,
            base + third,
            base + 2.0 * third - MORPH_Z_EPSILON,
            clip,
            &mut quads,
            &mut text,
        );
        emit_fragment(
            &morph.from.fragment,
            &frame.from_xform,
            base + 2.0 * third,
            base + MORPH_SPAN - MORPH_Z_EPSILON,
            clip,
            &mut quads,
            &mut text,
        );
    }

    (quads, text)
}

/// Collects the composited render data for every morph as clipped quad
/// groups, one group per morph, each clipped to its interpolated rounded rect
/// and tagged [`shared_element`](super::types::ClippedQuadGroup::shared_element)
/// so the compositor renders the shared-element phase between the
/// screen-transition phases and the overlays. Both the renderer and the
/// headless mirror call this, keeping the clipped paths in lockstep.
pub fn collect_shared_element_clipped(
    transition: &SharedElementTransition,
) -> (Vec<ClippedQuadGroup>, Vec<PositionedText>) {
    let mut groups = Vec::new();
    let mut text = Vec::new();

    for (index, morph) in transition.morphs.iter().enumerate() {
        let frame = morph.sample(transition.progress);
        if frame.opacity < 0.001
            && frame.from_xform.opacity < 0.001
            && frame.to_xform.opacity < 0.001
        {
            continue;
        }
        let base = SharedElementTransition::morph_z_base(index);
        let clip = [
            frame.rect.x,
            frame.rect.y,
            frame.rect.width,
            frame.rect.height,
        ];

        let mut morph_quads = vec![container_quad(&frame, base)];
        let third = MORPH_SPAN / 3.0;
        emit_fragment(
            &morph.to.fragment,
            &frame.to_xform,
            base + third,
            base + 2.0 * third - MORPH_Z_EPSILON,
            clip,
            &mut morph_quads,
            &mut text,
        );
        emit_fragment(
            &morph.from.fragment,
            &frame.from_xform,
            base + 2.0 * third,
            base + MORPH_SPAN - MORPH_Z_EPSILON,
            clip,
            &mut morph_quads,
            &mut text,
        );

        let rounded = frame.corner_radii.iter().any(|&r| r > 0.0);
        groups.push(ClippedQuadGroup {
            clip_rect: Some(clip),
            clip_shapes: if rounded {
                vec![ClipRegion {
                    shape: crate::api::Shape::RoundedRect,
                    bounds: clip,
                    corner_radii: frame.corner_radii,
                    depth: 1,
                }]
            } else {
                Vec::new()
            },
            alpha_mask: None,
            filter: None,
            quads: morph_quads,
            overlay_index: None,
            screen_layer: None,
            shared_element: true,
            scroll_container_key: None,
        });
    }

    (groups, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{MotionPreference, Shape, Style};
    use crate::layout::InteractionContext;
    use std::collections::HashSet;

    const RED: Color = Color {
        r: 1.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    const BLUE: Color = Color {
        r: 0.0,
        g: 0.0,
        b: 1.0,
        a: 1.0,
    };

    fn snapshot(
        bounds: Rect,
        radii: [f32; 4],
        background: Color,
        opacity: f32,
    ) -> SharedElementSnapshot {
        SharedElementSnapshot {
            bounds,
            corner_radii: radii,
            background,
            border: BorderSnapshot::default(),
            box_shadows: Vec::new(),
            opacity,
            fragment: FrozenFragment::default(),
        }
    }

    fn card_morph() -> SharedElementMorph {
        SharedElementMorph {
            id: Cow::Borrowed("hero"),
            to_key: Cow::Borrowed("hero"),
            from: snapshot(Rect::new(24.0, 180.0, 320.0, 96.0), [12.0; 4], RED, 1.0),
            to: snapshot(Rect::new(0.0, 0.0, 800.0, 320.0), [0.0; 4], BLUE, 1.0),
            to_content_bound: true,
        }
    }

    fn test_shadow(blur: f32, alpha: f32, inset: bool) -> Shadow {
        Shadow {
            offset: [0.0, blur / 2.0],
            blur,
            spread: 0.0,
            color: Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: alpha,
            },
            inset,
        }
    }

    // ---- interpolation ------------------------------------------------------

    #[test]
    fn sample_at_zero_reproduces_from_exactly() {
        let m = card_morph();
        let f = m.sample(0.0);
        assert_eq!(f.rect, m.from.bounds);
        assert_eq!(f.corner_radii, m.from.corner_radii);
        assert_eq!(f.background, RED);
        assert_eq!(f.opacity, 1.0);
        // From-content at identity and fully opaque; to-content invisible.
        assert_eq!(f.from_xform.scale, [1.0, 1.0]);
        assert_eq!(f.from_xform.offset, [0.0, 0.0]);
        assert_eq!(f.from_xform.opacity, 1.0);
        assert_eq!(f.to_xform.opacity, 0.0);
    }

    #[test]
    fn sample_at_one_reproduces_to_exactly() {
        let m = card_morph();
        let f = m.sample(1.0);
        assert_eq!(f.rect, m.to.bounds);
        assert_eq!(f.corner_radii, m.to.corner_radii);
        assert_eq!(f.background, BLUE);
        // To-content at identity, fully opaque; from-content invisible — the
        // seamless hand-off invariant.
        assert_eq!(f.to_xform.scale, [1.0, 1.0]);
        assert_eq!(f.to_xform.offset, [0.0, 0.0]);
        assert_eq!(f.to_xform.opacity, 1.0);
        assert_eq!(f.from_xform.opacity, 0.0);
    }

    #[test]
    fn sample_midpoint_lerps_rect_and_crossfades() {
        let m = card_morph();
        let f = m.sample(0.5);
        assert_eq!(f.rect, Rect::new(12.0, 90.0, 560.0, 208.0));
        assert_eq!(f.corner_radii, [6.0; 4]);
        assert!((f.from_xform.opacity - 0.5).abs() < 1e-6);
        assert!((f.to_xform.opacity - 0.5).abs() < 1e-6);
        // Rect-map carries each fragment's box onto the interpolated rect.
        let sx = 560.0 / 320.0;
        assert!((f.from_xform.scale[0] - sx).abs() < 1e-5);
        let sy = 208.0 / 96.0;
        assert!((f.from_xform.scale[1] - sy).abs() < 1e-5);
    }

    #[test]
    fn rect_map_lands_source_corners_on_target_corners() {
        let src = Rect::new(10.0, 20.0, 100.0, 50.0);
        let dst = Rect::new(200.0, 300.0, 400.0, 100.0);
        let xf = rect_map(src, dst, 1.0);
        // Top-left corner: a quad at the source origin maps to the target
        // origin; a quad at the source's far corner maps to the target's.
        let mut q = Quad::new()
            .at(src.x, src.y)
            .z(0.0)
            .size(src.width, src.height);
        xf.apply_quad(&mut q);
        assert!((q.position[0] - dst.x).abs() < 1e-4);
        assert!((q.position[1] - dst.y).abs() < 1e-4);
        assert!((q.size[0] - dst.width).abs() < 1e-4);
        assert!((q.size[1] - dst.height).abs() < 1e-4);
    }

    #[test]
    fn radius_clamps_to_half_min_extent_mid_flight() {
        // A tall thin card morphing to a wide flat bar passes through skinny
        // rects; radii must never exceed half the smaller dimension.
        let m = SharedElementMorph {
            id: Cow::Borrowed("x"),
            to_key: Cow::Borrowed("x"),
            from: snapshot(Rect::new(0.0, 0.0, 100.0, 100.0), [50.0; 4], RED, 1.0),
            to: snapshot(Rect::new(0.0, 0.0, 100.0, 4.0), [50.0; 4], RED, 1.0),
            to_content_bound: true,
        };
        let f = m.sample(0.9);
        let h = 100.0 + (4.0 - 100.0) * 0.9;
        for r in f.corner_radii {
            assert!(r <= h / 2.0 + 1e-4, "radius {r} exceeds half-height {h}");
        }
    }

    #[test]
    fn border_lerp_grows_a_one_sided_edge_in() {
        let from = BorderSnapshot::default();
        let to = BorderSnapshot {
            top: Some((4.0, BLUE)),
            ..Default::default()
        };
        let mid = from.lerp(&to, 0.5);
        let (w, c) = mid.top.expect("edge present mid-flight");
        assert!((w - 2.0).abs() < 1e-6, "width grows from zero");
        assert!((c.a - 0.5).abs() < 1e-6, "alpha grows from zero");
        assert_eq!(from.lerp(&BorderSnapshot::default(), 0.5).top, None);
    }

    #[test]
    fn captured_opacity_scales_the_crossfade() {
        // An element captured mid-fade (opacity 0.5) morphs from that opacity.
        let mut m = card_morph();
        m.from.opacity = 0.5;
        let f = m.sample(0.0);
        assert!((f.from_xform.opacity - 0.5).abs() < 1e-6);
        assert!((f.opacity - 0.5).abs() < 1e-6);
    }

    #[test]
    fn shadow_stack_endpoints_reproduce_exactly() {
        let mut m = card_morph();
        m.from.box_shadows = vec![test_shadow(12.0, 0.5, false)];
        m.to.box_shadows = vec![Shadow {
            offset: [4.0, 16.0],
            blur: 32.0,
            spread: 2.0,
            color: BLUE.with_alpha(0.3),
            inset: false,
        }];
        assert_eq!(m.sample(0.0).box_shadows, m.from.box_shadows);
        assert_eq!(m.sample(1.0).box_shadows, m.to.box_shadows);
        let mid = m.sample(0.5).box_shadows;
        assert_eq!(mid.len(), 1);
        assert!((mid[0].blur - 22.0).abs() < 1e-6);
        assert!((mid[0].offset[0] - 2.0).abs() < 1e-6);
        assert!((mid[0].spread - 1.0).abs() < 1e-6);
        assert!((mid[0].color.a - 0.4).abs() < 1e-6);
    }

    #[test]
    fn shadow_missing_partner_fades_in_place() {
        // A shadow present on only one endpoint keeps its geometry and fades,
        // never popping or sliding to a default.
        let mut m = card_morph();
        m.from.box_shadows = vec![test_shadow(20.0, 0.8, false)];
        let start = m.sample(0.0).box_shadows;
        assert_eq!(start, m.from.box_shadows);
        let mid = m.sample(0.5).box_shadows[0];
        assert!((mid.blur - 20.0).abs() < 1e-6, "geometry held");
        assert!((mid.color.a - 0.4).abs() < 1e-6, "alpha halves");
        let end = m.sample(1.0).box_shadows[0];
        assert!((end.color.a).abs() < 1e-6, "fully faded at the endpoint");
        assert!((end.blur - 20.0).abs() < 1e-6);
    }

    #[test]
    fn shadow_classes_pair_independently() {
        // An inset listed before an outer must not pair with the other
        // endpoint's outer; classes match within themselves.
        let mut m = card_morph();
        m.from.box_shadows = vec![test_shadow(6.0, 1.0, true), test_shadow(10.0, 0.6, false)];
        m.to.box_shadows = vec![test_shadow(30.0, 0.2, false)];
        let mid = m.sample(0.5).box_shadows;
        assert_eq!(mid.len(), 2);
        assert!(!mid[0].inset, "outers regroup first");
        assert!((mid[0].blur - 20.0).abs() < 1e-6, "outer lerps with outer");
        assert!((mid[0].color.a - 0.4).abs() < 1e-6);
        assert!(mid[1].inset);
        assert!(
            (mid[1].blur - 6.0).abs() < 1e-6,
            "unpaired inset holds shape"
        );
        assert!((mid[1].color.a - 0.5).abs() < 1e-6, "and fades");
    }

    #[test]
    fn frozen_fragment_strips_silhouette_shadow_only() {
        // The container paints the interpolated elevation; the element's own
        // quad must not double it. A descendant's shadow is content and stays.
        let silhouette = Quad::new().at(10.0, 20.0).size(100.0, 50.0).with_style(
            Style::new()
                .shadow(12.0, Color::BLACK.with_alpha(0.5), [0.0, 6.0])
                .with_material(
                    crate::Material::new().box_shadow(vec![test_shadow(12.0, 0.5, false)]),
                ),
        );
        let child = Quad::new()
            .at(20.0, 30.0)
            .size(40.0, 20.0)
            .with_style(Style::new().shadow(4.0, Color::BLACK.with_alpha(0.3), [0.0, 2.0]));
        let fragment = CachedSceneFragment {
            raw_quads: [silhouette, child]
                .into_iter()
                .map(|quad| CachedRawQuad {
                    z: 0.0,
                    clip: None,
                    clip_shapes: Vec::new(),
                    alpha_mask: None,
                    filter: None,
                    quad,
                    scroll_key: None,
                })
                .collect(),
            text: Vec::new(),
            scroll_containers: Vec::new(),
            position: (10.0, 20.0),
            size: (100.0, 50.0),
            context_hash: 0,
            interaction_hash: 0,
        };
        let frozen = FrozenFragment::from_cached(&fragment);
        assert!(frozen.quads[0].style.box_shadows.is_empty());
        let inline = frozen.quads[0].style.inline_material.as_ref();
        assert!(inline.is_some_and(|m| m.shadows().is_empty()));
        assert_eq!(frozen.quads[1].style.box_shadows.len(), 1, "child keeps");
    }

    #[test]
    fn container_quad_carries_dimmed_shadows() {
        let mut m = card_morph();
        m.from.box_shadows = vec![test_shadow(10.0, 0.8, false)];
        m.to.box_shadows = vec![test_shadow(10.0, 0.8, false)];
        m.from.opacity = 0.5;
        m.to.opacity = 0.5;
        let frame = m.sample(0.5);
        let quad = container_quad(&frame, 0.0);
        assert_eq!(quad.style.box_shadows.len(), 1);
        let a = quad.style.box_shadows[0].color.a;
        assert!(
            (a - 0.4).abs() < 1e-6,
            "shadow alpha dims by container opacity like the background, got {a}"
        );
    }

    // ---- matching -----------------------------------------------------------

    #[test]
    fn transition_id_installs_itself_as_key() {
        let v = View::new().transition_id("hero");
        assert_eq!(v.get_key(), Some("hero"));
        assert_eq!(v.get_transition_id(), Some("hero"));
        // An explicit key wins; the id stays the match label only.
        let v = View::new().key("card-42").transition_id("hero");
        assert_eq!(v.get_key(), Some("card-42"));
        assert_eq!(v.get_transition_id(), Some("hero"));
    }

    #[test]
    fn collect_ids_walks_in_document_order() {
        let root = View::new()
            .child(View::new().transition_id("a"))
            .child(View::new().child(View::new().transition_id("b")))
            .child(View::new().transition_id("c"));
        let (ids, dups) = collect_transition_ids(&root);
        assert!(dups.is_empty());
        let order: Vec<&str> = ids.iter().map(|(id, _)| id.as_ref()).collect();
        assert_eq!(order, ["a", "b", "c"]);
    }

    #[test]
    fn duplicate_ids_are_disqualified_not_guessed() {
        let root = View::new()
            .child(View::new().key("k1").transition_id("dup"))
            .child(View::new().key("k2").transition_id("dup"))
            .child(View::new().transition_id("solo"));
        let (ids, dups) = collect_transition_ids(&root);
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0], "dup");
        assert_eq!(ids.len(), 1, "only the unique id participates");
        assert_eq!(ids[0].0, "solo");
    }

    // ---- lifecycle (rebuild case) -------------------------------------------

    fn hero_view(size: (f32, f32), radius: f32, color: Color) -> View {
        View::new()
            .style(
                Style::new()
                    .width(size.0)
                    .height(size.1)
                    .corner_radius(radius),
            )
            .background(color)
            .transition_id("hero")
    }

    /// Column root: an optional fixed spacer, then the hero — so the hero's
    /// laid-out position and size differ deterministically between trees.
    fn tree_with_hero(spacer: f32, size: (f32, f32), radius: f32, color: Color) -> View {
        let mut root = View::new().style(Style::new().width(400.0).height(400.0).column());
        if spacer > 0.0 {
            root = root.child(View::new().style(Style::new().width(10.0).height(spacer)));
        }
        root.child(hero_view(size, radius, color))
    }

    /// Runs layout + a cached scene generation so keyed fragments are warm —
    /// the state a live app is in when a route change arms a transition.
    fn warm(tree: &mut super::super::view_tree::ViewTree) {
        tree.compute_layout(400.0, 400.0).expect("layout");
        let state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    }

    #[test]
    fn armed_rebuild_resolves_a_running_morph() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
                .expect("tree");
        warm(&mut tree);

        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("transition installed");
        assert_eq!(t.state, TransitionState::Running);
        assert_eq!(t.progress, 0.0);
        assert_eq!(t.morphs.len(), 1);
        let m = &t.morphs[0];
        assert_eq!(m.id, "hero");
        assert_eq!(m.from.bounds, Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(m.from.corner_radii, [12.0; 4]);
        assert_eq!(m.from.background, RED);
        assert!(
            !m.from.fragment.quads.is_empty(),
            "old content froze from the scene cache"
        );
        assert_eq!(m.to.bounds, Rect::new(0.0, 100.0, 300.0, 150.0));
        assert_eq!(m.to.background, BLUE);
        assert!(!m.to_content_bound, "new content binds lazily");
    }

    #[test]
    fn destination_is_suppressed_while_running_and_restored_at_clear() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let id = tree.find_view_by_key("hero").expect("hero exists");
        let nt = tree.get_node_transform(id).expect("suppressed");
        assert_eq!(nt.opacity, 0.0);
        assert!(tree.shared_element_owns_key("hero"));

        let cleared = tree.clear_shared_transition().expect("slot occupied");
        assert_eq!(cleared.morphs.len(), 1);
        assert!(
            tree.get_node_transform(id).is_none(),
            "suppression restored at clear"
        );
        assert!(!tree.shared_element_owns_key("hero"));
        assert!(tree.shared_transition().is_none());
    }

    #[test]
    fn new_endpoint_content_binds_from_warm_cache() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        // First frame renders (populating the destination's fragment)…
        let state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        // …and the next tick binds it.
        tree.update_shared_transition(1.0 / 60.0);
        let m = &tree.shared_transition().expect("running").morphs[0];
        assert!(m.to_content_bound);
        assert!(!m.to.fragment.quads.is_empty());
    }

    #[test]
    fn spring_runs_to_completed_and_stays() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let mut frames = 0;
        while tree.update_shared_transition(1.0 / 60.0) && frames < 600 {
            frames += 1;
        }
        let t = tree.shared_transition().expect("still present until clear");
        assert_eq!(t.state, TransitionState::Completed);
        assert!((t.progress - 1.0).abs() < 1e-3);
        assert!(
            !tree.update_shared_transition(1.0 / 60.0),
            "inert once settled"
        );
    }

    #[test]
    fn nothing_matched_completes_immediately() {
        // Exit-only: the hero id is absent from the new tree.
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(View::new().style(Style::new().width(400.0).height(400.0)))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("uniform completion");
        assert_eq!(t.state, TransitionState::Completed);
        assert!(t.morphs.is_empty());
    }

    #[test]
    fn enter_only_ids_do_not_morph() {
        // The old tree has no tagged element; the new one does. Presence owns
        // enters — no morph, immediate completion, no suppression.
        let mut tree = super::super::view_tree::ViewTree::new(
            View::new().style(Style::new().width(400.0).height(400.0)),
        )
        .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("uniform completion");
        assert!(t.morphs.is_empty());
        let id = tree.find_view_by_key("hero").expect("hero exists");
        assert!(tree.get_node_transform(id).is_none(), "no suppression");
    }

    #[test]
    fn reduced_motion_is_an_instant_swap() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        tree.set_motion_preference(MotionPreference::Reduce);
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("completed slot");
        assert_eq!(t.state, TransitionState::Completed);
        assert!(t.morphs.is_empty(), "nothing captured");
        let id = tree.find_view_by_key("hero").expect("hero exists");
        assert!(tree.get_node_transform(id).is_none(), "no suppression");
    }

    #[test]
    fn rearming_snap_commits_the_running_morph() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");
        assert!(tree.shared_transition().is_some());

        tree.begin_shared_transition(Transition::SNAPPY);
        assert!(
            tree.shared_transition().is_none(),
            "prior snap-committed; new one is only armed"
        );
        let id = tree.find_view_by_key("hero").expect("hero exists");
        assert!(
            tree.get_node_transform(id).is_none(),
            "suppression restored on snap-commit"
        );
    }

    // ---- render collection --------------------------------------------------

    #[test]
    fn collected_content_stays_in_the_shared_band() {
        let transition = SharedElementTransition::with_spring(
            vec![card_morph(), card_morph()],
            Transition::SNAPPY,
        );
        let (quads, text) = collect_shared_element_render_data(&transition);
        assert!(!quads.is_empty());
        for q in &quads {
            assert!(
                q.position[2] >= SHARED_ELEMENT_Z
                    && q.position[2] < SHARED_ELEMENT_Z + SHARED_ELEMENT_BAND_SPAN,
                "quad z {} outside the shared band",
                q.position[2]
            );
        }
        for t in &text {
            assert!(
                t.z_index >= SHARED_ELEMENT_Z
                    && t.z_index < SHARED_ELEMENT_Z + SHARED_ELEMENT_BAND_SPAN
            );
        }
        // Second morph composites in its own sub-band, above the first.
        assert!(quads[1].position[2] > quads[0].position[2]);
    }

    #[test]
    fn container_quad_carries_interpolated_geometry() {
        let mut transition =
            SharedElementTransition::with_spring(vec![card_morph()], Transition::SNAPPY);
        transition.progress = 0.5;
        let (quads, _) = collect_shared_element_render_data(&transition);
        let container = &quads[0];
        assert_eq!(container.position[0], 12.0);
        assert_eq!(container.position[1], 90.0);
        assert_eq!(container.size, [560.0, 208.0]);
        assert_eq!(container.style.corner_radii, [6.0; 4]);
        // Background halfway between red and blue.
        assert!((container.style.background.r - 0.5).abs() < 1e-6);
        assert!((container.style.background.b - 0.5).abs() < 1e-6);
    }

    #[test]
    fn clipped_groups_are_tagged_and_rounded_clipped() {
        let mut transition =
            SharedElementTransition::with_spring(vec![card_morph()], Transition::SNAPPY);
        transition.progress = 0.25;
        let (groups, _) = collect_shared_element_clipped(&transition);
        assert_eq!(groups.len(), 1);
        let g = &groups[0];
        assert!(g.shared_element);
        let f = transition.morphs[0].sample(0.25);
        assert_eq!(
            g.clip_rect,
            Some([f.rect.x, f.rect.y, f.rect.width, f.rect.height])
        );
        assert_eq!(g.clip_shapes.len(), 1, "mid-flight radii need a shape clip");
        assert_eq!(g.clip_shapes[0].shape, Shape::RoundedRect);
        assert_eq!(g.clip_shapes[0].corner_radii, f.corner_radii);
    }

    // ---- screen-transition composition --------------------------------------

    fn laid_out_screen(
        spacer: f32,
        size: (f32, f32),
        color: Color,
    ) -> super::super::view_tree::ViewTree {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(spacer, size, 0.0, color))
                .expect("screen tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        tree
    }

    #[test]
    fn screen_push_auto_matches_and_rides_the_screen_spring() {
        use super::super::screen_transition::{
            NavDirection, ScreenTransition, ScreenTransitionStyle,
        };
        let outgoing = laid_out_screen(0.0, (100.0, 50.0), RED);
        let incoming = laid_out_screen(100.0, (300.0, 150.0), BLUE);
        let mut tree = super::super::view_tree::ViewTree::new(
            View::new().style(Style::new().width(400.0).height(400.0)),
        )
        .expect("host tree");
        tree.begin_screen_transition(ScreenTransition::new(
            outgoing,
            incoming,
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        ));

        let shared = tree.shared_transition().expect("auto-matched");
        assert!(shared.is_screen_synced());
        assert_eq!(shared.morphs.len(), 1);
        let m = &shared.morphs[0];
        assert_eq!(m.from.bounds, Rect::new(0.0, 0.0, 100.0, 50.0));
        assert_eq!(m.to.bounds, Rect::new(0.0, 100.0, 300.0, 150.0));
        assert!(m.to_content_bound, "both endpoints froze eagerly");
        assert!(!m.from.fragment.quads.is_empty());
        assert!(!m.to.fragment.quads.is_empty());

        // Both live copies are hidden in their screens for the flight.
        let st = tree.screen_transition().expect("screen slot");
        let out_id = st.outgoing.find_view_by_key("hero").expect("out hero");
        assert_eq!(
            st.outgoing.get_node_transform(out_id).map(|nt| nt.opacity),
            Some(0.0)
        );
        let in_id = st.incoming.find_view_by_key("hero").expect("in hero");
        assert_eq!(
            st.incoming.get_node_transform(in_id).map(|nt| nt.opacity),
            Some(0.0)
        );

        // The morph mirrors the screen spring — one timeline.
        tree.update_screen_transition(1.0 / 120.0);
        tree.update_shared_transition(1.0 / 120.0);
        let screen_progress = tree.screen_transition().expect("screen").progress;
        assert!(screen_progress > 0.0);
        let shared = tree.shared_transition().expect("shared");
        assert_eq!(shared.progress, screen_progress);

        // Clearing the screen transition clears the riding morphs with it.
        tree.clear_screen_transition();
        assert!(tree.shared_transition().is_none());
    }

    #[test]
    fn screen_match_skips_untagged_screens() {
        use super::super::screen_transition::{
            NavDirection, ScreenTransition, ScreenTransitionStyle,
        };
        let plain = |color| {
            let mut t = super::super::view_tree::ViewTree::new(
                View::new()
                    .style(Style::new().width(400.0).height(400.0))
                    .background(color),
            )
            .expect("tree");
            t.compute_layout(400.0, 400.0).expect("layout");
            t
        };
        let mut tree = super::super::view_tree::ViewTree::new(
            View::new().style(Style::new().width(400.0).height(400.0)),
        )
        .expect("host");
        tree.begin_screen_transition(ScreenTransition::new(
            plain(RED),
            plain(BLUE),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        ));
        assert!(
            tree.shared_transition().is_none(),
            "nothing tagged, no slot"
        );
    }
}
