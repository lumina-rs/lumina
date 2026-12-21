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
use crate::api::{Color, Quad, Transition, TransitionContent, View};
use crate::math::Spring1D;

use super::layer_transform::LayerTransform;
use super::scene_cache::{CachedRawQuad, CachedSceneFragment};
use super::screen_transition::{FLING_DECISIVE, TransitionState};
use super::types::{ClippedQuadGroup, IsolatedLayer, NodeTransform, PositionedText, Rect};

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
#[non_exhaustive]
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
    /// Captures the border edges off a style resolved for `dir`.
    pub(super) fn from_style(
        style: &crate::api::Style,
        dir: crate::api::ResolvedDirection,
    ) -> Self {
        let [top, right, bottom, left] = style.border_edges_for(dir);
        Self {
            top,
            right,
            bottom,
            left,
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

    /// Writes the edges onto a style.
    fn apply_to(&self, style: &mut crate::api::Style) {
        style.set_border_edges([self.top, self.right, self.bottom, self.left]);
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
                strip_fragment_text_keys(&mut t);
                t
            })
            .collect();
        Self { quads, text }
    }

    /// Freezes a relaid scratch tree's fresh scene (the [`Relayout`](crate::api::TransitionContent::Relayout)
    /// path), in the scratch tree's own layout space: the hero root sits at the
    /// origin, so `bounds` is `(0, 0, rect.w, rect.h)`. Flattens the scene's
    /// quad groups into a flat quad list (the morph re-clips and z-bands),
    /// strips the silhouette shadow (the container paints the interpolated
    /// stack), and detaches the scratch tree's cache keys so nothing correlates
    /// with the live tree. Nested compositing groups inside the hero (a fade or
    /// filter layer) flatten to their quads — the same v1 limitation
    /// [`from_cached`](Self::from_cached) has.
    pub(super) fn from_scene(scene: super::types::SceneOutput, bounds: Rect) -> Self {
        let mut quads = Vec::new();
        for group in scene.quad_groups {
            for mut quad in group.quads {
                if spans_bounds(&quad, bounds) {
                    strip_shadows(&mut quad);
                }
                quads.push(quad);
            }
        }
        let text = scene
            .text
            .into_iter()
            .map(|mut t| {
                strip_fragment_text_keys(&mut t);
                t
            })
            .collect();
        Self { quads, text }
    }
}

/// Detaches a frozen text run from the live tree's hit-test, scroll, and
/// compositing-layer caches: a flying fragment must never collide with the
/// live destination there, and its layer tags (which reference a tree the
/// morph does not composite through) are re-derived by the collector.
fn strip_fragment_text_keys(t: &mut PositionedText) {
    t.scroll_container_key = None;
    t.view_key = None;
    t.edit_info = None;
    t.filter_layer = None;
    t.isolated_layer = None;
}

/// Whether a frozen quad occupies the element's own laid-out box (within
/// float-accumulation noise) — the silhouette whose elevation the morph
/// container takes over.
fn spans_fragment_bounds(quad: &Quad, fragment: &CachedSceneFragment) -> bool {
    spans_bounds(
        quad,
        Rect::new(
            fragment.position.0,
            fragment.position.1,
            fragment.size.0,
            fragment.size.1,
        ),
    )
}

/// Whether a frozen quad spans the given box (within float-accumulation noise).
fn spans_bounds(quad: &Quad, bounds: Rect) -> bool {
    const EPS: f32 = 0.1;
    (quad.position[0] - bounds.x).abs() < EPS
        && (quad.position[1] - bounds.y).abs() < EPS
        && (quad.size[0] - bounds.width).abs() < EPS
        && (quad.size[1] - bounds.height).abs() < EPS
}

/// Removes a quad's box shadows from both places they can live: the style
/// list and an inline material (interaction effects mirror style shadows
/// into one, and the inline material wins at instance conversion).
fn strip_shadows(quad: &mut Quad) {
    quad.style.clear_box_shadows();
    if let Some(material) = quad.style.inline_material.take() {
        quad.style.inline_material = Some(Box::new((*material).box_shadow(Vec::new())));
    }
}

/// One matched element's morph: two snapshots and their blend.
#[derive(Debug, Clone)]
pub struct SharedElementMorph {
    /// The transition id both endpoints carry.
    pub id: Cow<'static, str>,
    /// Stable key of the origin view in the outgoing tree. Paired with
    /// [`to_key`](Self::to_key) it identifies the morph's direction for
    /// reversal continuity: a later arm whose pairs are these swapped (at the
    /// same geometry) is a reverse navigation and inherits the interrupted
    /// spring's state.
    pub from_key: Cow<'static, str>,
    /// Stable key of the destination view — suppression handle and the
    /// scene-cache key its content binds from.
    pub to_key: Cow<'static, str>,
    /// The old endpoint (captured before the rebuild / from the outgoing
    /// screen).
    pub from: SharedElementSnapshot,
    /// The new endpoint (resolved after layout / from the incoming screen).
    pub to: SharedElementSnapshot,
    /// How the origin endpoint's content morphs. [`Relayout`](TransitionContent::Relayout)
    /// only when the origin view opted in *and* its scratch subtree built —
    /// the flag and the presence of a `from` scratch tree in
    /// [`SharedElementTransition::relayout`](SharedElementTransition::relayout)
    /// agree by construction, so [`sample`](Self::sample) can trust it to pick
    /// the unit-scale rect-map.
    pub(super) from_content: TransitionContent,
    /// How the destination endpoint's content morphs (see
    /// [`from_content`](Self::from_content)).
    pub(super) to_content: TransitionContent,
    /// Whether the new endpoint's content has been bound (from the scene
    /// cache, or seeded by a reversal carry). `to.fragment` may legitimately
    /// stay empty for a content-less destination; this flag distinguishes
    /// "not yet bound" from "bound empty".
    pub(super) to_content_bound: bool,
    /// Bind gate: only destination fragments stamped strictly after this —
    /// the destination cache's write counter at resolution — may bind.
    /// Pre-rebuild content cached under a colliding installed-id key (the
    /// same `transition_id` on both routes installs the same view key) is
    /// thereby structurally unbindable, whatever order the frame's tick and
    /// scene generation run in.
    pub(super) to_min_generation: u64,
    /// Stamp of the currently bound destination fragment; a newer cached
    /// stamp re-clones it, so an animating destination flies live instead of
    /// freezing at first bind. `None` until content from the destination's
    /// cache binds — reversal-seeded content stays `None` because its
    /// carried fragment predates the resolution gate by construction, so the
    /// destination's first post-rebuild generation refreshes it.
    pub(super) to_bound_generation: Option<u64>,
    /// Stamp of the bound origin fragment — the screen case's outgoing-tree
    /// counterpart of [`to_bound_generation`](Self::to_bound_generation),
    /// compared only against the outgoing screen tree's own cache
    /// (generations are per-cache and never comparable across trees).
    /// `None` for rebuild morphs: their origin stopped existing at
    /// `set_root`, so the frozen from-fragment is a ghost by definition and
    /// never refreshes.
    pub(super) from_bound_generation: Option<u64>,
}

impl SharedElementMorph {
    /// Whether the new endpoint's content has been bound from the scene cache
    /// (a fresh destination's fragment exists only after its first generated
    /// frame).
    pub fn to_content_bound(&self) -> bool {
        self.to_content_bound
    }

    /// How the origin endpoint's content morphs (cross-fade vs relayout).
    pub fn from_content(&self) -> TransitionContent {
        self.from_content
    }

    /// How the destination endpoint's content morphs (cross-fade vs relayout).
    pub fn to_content(&self) -> TransitionContent {
        self.to_content
    }
}

/// A morph sampled at a progress: the interpolated container geometry plus
/// the two content rect-maps and their cross-fade weights.
#[derive(Debug, Clone)]
#[non_exhaustive]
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
            from_xform: rect_map(
                self.content_src(self.from_content, self.from.bounds, rect),
                rect,
                (1.0 - t) * self.from.opacity,
            ),
            to_xform: rect_map(
                self.content_src(self.to_content, self.to.bounds, rect),
                rect,
                t * self.to.opacity,
            ),
        }
    }

    /// The rect-map source for one endpoint's content.
    ///
    /// A cross-fade fragment is frozen at its own laid-out `bounds` and mapped
    /// anisotropically onto the interpolated box. A relaid fragment is
    /// regenerated each frame at the interpolated box, occupying `(0, 0, w, h)`
    /// in its scratch tree's space — so its source is that origin box, which
    /// makes the rect-map unit-scale (a pure translation onto `rect`) and the
    /// anisotropic-stretch approximation disappears.
    fn content_src(&self, content: TransitionContent, bounds: Rect, rect: Rect) -> Rect {
        match content {
            TransitionContent::CrossFade => bounds,
            TransitionContent::Relayout => Rect::new(0.0, 0.0, rect.width, rect.height),
        }
    }
}

/// Where a [`SharedElementTransition`]'s progress comes from.
#[derive(Debug)]
#[non_exhaustive]
pub enum MorphDriver {
    /// Standalone (rebuild case): the transition owns its spring. Targets
    /// `1.0` from construction, or `0.0`/`1.0` chosen by
    /// [`release`](SharedElementTransition::release) after a held gesture —
    /// the settle direction decides
    /// [`Completed`](TransitionState::Completed) vs
    /// [`Cancelled`](TransitionState::Cancelled).
    Spring(Spring1D),
    /// Riding a screen transition: progress mirrors
    /// [`ViewTree::screen_transition`](super::ViewTree::screen_transition)'s
    /// each tick and completes with it — one timeline by construction, so the
    /// hero cannot drift from the push it is riding.
    ScreenSync,
    /// Gesture-held standalone morph: progress is pinned by
    /// [`ViewTree::set_shared_transition_progress`](super::ViewTree::set_shared_transition_progress)
    /// until [`release`](SharedElementTransition::release) hands it off to
    /// the spring (which replaces this driver with [`Spring`](Self::Spring)).
    /// The inert spring tracks the pinned progress so a release springs from
    /// where the finger left it — [`ScreenTransition::new_interactive`](super::ScreenTransition::new_interactive)'s
    /// shape.
    Held(Spring1D),
}

/// One morph's identity within a [`SharedReversalCarry`]: its endpoint keys
/// and geometry.
///
/// Bounds participate in reverse-matching because
/// [`transition_id`](crate::View::transition_id) installs itself as the view
/// key when none is set, so a morph's two keys are usually *identical* — key
/// pairs alone would classify any same-id navigation as a reversal and seed
/// its spring mid-flight between the wrong endpoints. A true reverse rebuild
/// restores the old tree, so its morphs reproduce the carried geometry
/// exactly.
#[derive(Debug, Clone)]
pub(super) struct CarriedMorph {
    from_key: Cow<'static, str>,
    to_key: Cow<'static, str>,
    from_bounds: Rect,
    to_bounds: Rect,
    /// The interrupted flight's old-side content, which *is* the reverse
    /// flight's new-side content (same element, same geometry — the reverse
    /// match verifies it). Installing it at seeding matters in a way it never
    /// does for from-rest morphs: their lazy one-frame-late bind hides behind
    /// a near-zero cross-fade alpha, but a reversal seeds at mid-alpha, where
    /// an unbound (or stale-cached, under the colliding installed-id key)
    /// fragment would visibly pop.
    from_fragment: FrozenFragment,
}

impl CarriedMorph {
    /// Whether `morph` is this carried morph run backwards: keys swapped and
    /// endpoints reproducing the carried geometry.
    fn reversed_by(&self, morph: &SharedElementMorph) -> bool {
        morph.from_key == self.to_key
            && morph.to_key == self.from_key
            && rects_close(morph.from.bounds, self.to_bounds)
            && rects_close(morph.to.bounds, self.from_bounds)
    }
}

/// Spring state recorded by an interrupting
/// [`begin_shared_transition`](super::ViewTree::begin_shared_transition) from
/// the transition it snap-commits, held until the next `set_root` decides
/// whether the fresh morph set is the old one run backwards. Consumed (or
/// dropped) by that `set_root` unconditionally, so a stale carry never leaks
/// into an unrelated later rebuild.
#[derive(Debug, Clone)]
pub(super) struct SharedReversalCarry {
    morphs: Vec<CarriedMorph>,
    progress: f32,
    velocity: f32,
}

/// Bounds equality within layout float-accumulation noise.
fn rects_close(a: Rect, b: Rect) -> bool {
    const EPS: f32 = 0.5;
    (a.x - b.x).abs() < EPS
        && (a.y - b.y).abs() < EPS
        && (a.width - b.width).abs() < EPS
        && (a.height - b.height).abs() < EPS
}

/// The relayout scratch subtrees for one morph, one per opted endpoint.
///
/// Each is a standalone [`ViewTree`](super::view_tree::ViewTree) rooted at a
/// structural clone of that endpoint's hero subtree (see
/// [`View::clone_structural`](crate::View)). Its own layout, text-measurement,
/// and scene caches are the isolation boundary — it shares nothing with the
/// live tree, so a reflow can never leak interaction state or component
/// registrations back. `None` on an endpoint that cross-fades. Held in
/// [`SharedElementTransition::relayout`](SharedElementTransition::relayout),
/// index-aligned with the morphs.
pub(super) struct MorphScratch {
    /// The origin endpoint's scratch tree, when its content relays out.
    pub(super) from: Option<Box<super::view_tree::ViewTree>>,
    /// The destination endpoint's scratch tree, when its content relays out.
    pub(super) to: Option<Box<super::view_tree::ViewTree>>,
}

impl MorphScratch {
    /// Whether either endpoint relays out.
    pub(super) fn is_active(&self) -> bool {
        self.from.is_some() || self.to.is_some()
    }
}

impl std::fmt::Debug for MorphScratch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // ViewTree is not Debug; report only which endpoints relayout.
        f.debug_struct("MorphScratch")
            .field("from", &self.from.is_some())
            .field("to", &self.to.is_some())
            .finish()
    }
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
    /// Main-tree keys whose live copy this transition hides
    /// (`ViewTree::morph_hidden`), revealed again at clear. Empty for
    /// screen-synced morphs (the hidden screen trees die with the screen
    /// transition).
    pub(super) suppressed: Vec<Cow<'static, str>>,
    /// Per-morph relayout scratch subtrees, index-aligned with
    /// [`morphs`](Self::morphs). An entry is inert (`None`/`None`) unless that
    /// morph has a [`Relayout`](TransitionContent::Relayout) endpoint. Empty
    /// when no morph opts in — the common case pays nothing.
    pub(super) relayout: Vec<MorphScratch>,
    /// Seconds of flight accumulated from tick `dt`s — the animation clock
    /// for the screen-synced endpoint refresh. The eager match-time freeze
    /// runs at a fresh neutral context (time `0`), so a clock that starts at
    /// `0` and advances by `dt` continues each hero's animation phase from
    /// exactly the frame the freeze showed. Rebuild morphs never read it:
    /// their destination refreshes through the main tree's own generation,
    /// which runs on the app's real clock.
    pub(super) flight_time: f32,
}

impl SharedElementTransition {
    /// Creates a running transition with its own spring configured from
    /// `transition`, or an immediately-completed one when `morphs` is empty
    /// (nothing matched — the consumer still observes completion).
    pub(super) fn with_spring(morphs: Vec<SharedElementMorph>, transition: Transition) -> Self {
        let mut spring = Spring1D::new(0.0).configure(transition);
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
            relayout: Vec::new(),
            flight_time: 0.0,
        }
    }

    /// Creates a gesture-held transition: progress pinned at `0` under direct
    /// drag control until [`release`](Self::release) hands it to the spring
    /// (configured from `transition`).
    ///
    /// Mirrors [`ScreenTransition::new_interactive`](super::ScreenTransition::new_interactive):
    /// no instant-complete case, even when nothing matched — an interactive
    /// transition must be able to cancel, so it resolves only through
    /// `release` and the consumer's commit-vs-navigate-back decision always
    /// arrives.
    pub(super) fn held(morphs: Vec<SharedElementMorph>, transition: Transition) -> Self {
        Self {
            morphs,
            driver: MorphDriver::Held(Spring1D::new(0.0).configure(transition)),
            progress: 0.0,
            state: TransitionState::Running,
            suppressed: Vec::new(),
            relayout: Vec::new(),
            flight_time: 0.0,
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
            relayout: Vec::new(),
            flight_time: 0.0,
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
            relayout: Vec::new(),
            flight_time: 0.0,
        }
    }

    /// Whether the transition has settled and awaits `clear`.
    pub fn is_completed(&self) -> bool {
        self.state == TransitionState::Completed
    }

    /// Whether a held morph's release settled at cancel (rested at `0`).
    ///
    /// The consumer must **not** commit the new route: it navigates back
    /// (re-arms and rebuilds the origin route) before clearing — see
    /// [`ViewTree::release_shared_transition`](super::ViewTree::release_shared_transition).
    pub fn is_cancelled(&self) -> bool {
        self.state == TransitionState::Cancelled
    }

    /// Whether the transition has settled either way
    /// ([`Completed`](TransitionState::Completed) or
    /// [`Cancelled`](TransitionState::Cancelled)).
    pub fn is_settled(&self) -> bool {
        self.state != TransitionState::Running
    }

    /// Drives a held morph's progress directly from a drag, clamped to
    /// `[0, 1]`. The inert spring's position follows so a release springs
    /// from where the finger left it. No-op for spring-driven and
    /// screen-synced transitions.
    pub fn set_progress(&mut self, progress: f32) {
        if let MorphDriver::Held(spring) = &mut self.driver {
            self.progress = progress.clamp(0.0, 1.0);
            spring.set_position(self.progress);
        }
    }

    /// Ends a held morph's drag, handing progress off to the spring.
    ///
    /// Same decision rule as [`ScreenTransition::release`](super::ScreenTransition::release),
    /// with the shared [`FLING_DECISIVE`] constant so every gesture in the
    /// engine feels identical: a decisive fling wins in its own direction; a
    /// slower release falls back to position vs `threshold`. Forward settles
    /// at `1` ([`Completed`](TransitionState::Completed)); backward settles
    /// at `0` ([`Cancelled`](TransitionState::Cancelled)). No-op unless held.
    pub fn release(&mut self, velocity: f32, threshold: f32) {
        if let MorphDriver::Held(spring) = &mut self.driver {
            let complete = if velocity.abs() > FLING_DECISIVE {
                velocity > 0.0
            } else {
                self.progress >= threshold
            };
            let mut spring = spring.clone();
            spring.set_velocity(velocity);
            spring.set_target(if complete { 1.0 } else { 0.0 });
            self.driver = MorphDriver::Spring(spring);
        }
    }

    /// The state a reverse arm needs to continue this transition's motion, or
    /// `None` when there is nothing to continue: a completed transition's
    /// successor starts from rest anyway (`1 − 1 = 0` at zero velocity), and
    /// a screen-synced one lives and dies with the screen slot, whose
    /// interruption policy is its own. A cancelled one *does* carry — its
    /// rest at `0` seeds the consumer's navigate-back arm at `1`, making the
    /// post-cancel reverse rebuild an instant, pixel-exact commit instead of
    /// a second flight.
    pub(super) fn into_reversal_carry(self) -> Option<SharedReversalCarry> {
        if self.state == TransitionState::Completed || self.morphs.is_empty() {
            return None;
        }
        let spring = match self.driver {
            MorphDriver::Spring(spring) | MorphDriver::Held(spring) => spring,
            MorphDriver::ScreenSync => return None,
        };
        Some(SharedReversalCarry {
            morphs: self
                .morphs
                .into_iter()
                .map(|m| CarriedMorph {
                    from_bounds: m.from.bounds,
                    to_bounds: m.to.bounds,
                    from_fragment: m.from.fragment,
                    from_key: m.from_key,
                    to_key: m.to_key,
                })
                .collect(),
            progress: spring.current,
            velocity: spring.velocity,
        })
    }

    /// Whether `carry` describes this transition run backwards: every morph
    /// reverses a carried one (see [`CarriedMorph::reversed_by`], and
    /// [`CarriedMorph`] for why keys alone can't decide). Morphs the carry
    /// never had — or a carried flight this set only partially reverses —
    /// fail the match and start from rest.
    fn reverses(&self, carry: &SharedReversalCarry) -> bool {
        !self.morphs.is_empty()
            && self
                .morphs
                .iter()
                .all(|m| carry.morphs.iter().any(|c| c.reversed_by(m)))
    }

    /// Seeds the transition mid-flight for a reverse continuation
    /// ([`reverses`](Self::reverses) must hold): the spring at position
    /// `1 − carried progress` with velocity negated — the reversed endpoints
    /// make that geometrically the point the interrupted flight was at, so
    /// the container's path is continuous through the turnaround — and each
    /// morph's new-side content bound from its carried partner, so the
    /// mid-alpha cross-fade never renders a frame without it.
    ///
    /// The seeded bind leaves `to_bound_generation` at `None`: the carried
    /// fragment predates the resolution-time gate by construction, so once
    /// the (animating or not) destination regenerates post-rebuild, the
    /// generation-gated rebind replaces the carried content with live
    /// content.
    fn seed_reversed(&mut self, carry: SharedReversalCarry) {
        let mut carried = carry.morphs;
        for morph in &mut self.morphs {
            if let Some(i) = carried.iter().position(|c| c.reversed_by(morph)) {
                morph.to.fragment = carried.swap_remove(i).from_fragment;
                morph.to_content_bound = true;
            }
        }
        if let MorphDriver::Spring(spring) = &mut self.driver {
            let position = (1.0 - carry.progress).clamp(0.0, 1.0);
            spring.set_position(position);
            spring.set_velocity(-carry.velocity);
            self.progress = position;
        }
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
    /// mirroring the screen slot instead, and a held one is inert — the
    /// finger owns progress until [`release`](Self::release). Returns `true`
    /// while animating. A settled spring resolves by its target — `1` is
    /// [`Completed`](TransitionState::Completed), `0` (a released-backward
    /// gesture) is [`Cancelled`](TransitionState::Cancelled) — the
    /// screen-transition rule.
    pub(super) fn tick(&mut self, dt: f32) -> bool {
        if self.state != TransitionState::Running {
            return false;
        }
        match self.driver {
            MorphDriver::Spring(ref mut spring) => {
                let animating = spring.update(dt);
                self.progress = spring.current;
                if !animating {
                    self.state = if spring.target >= 0.5 {
                        TransitionState::Completed
                    } else {
                        TransitionState::Cancelled
                    };
                }
                animating
            }
            MorphDriver::ScreenSync | MorphDriver::Held(_) => false,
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
        dir: crate::api::ResolvedDirection,
        node_opacity: f32,
        bounds: Rect,
        fragment: FrozenFragment,
    ) -> Self {
        let style = &view.style;
        Self {
            bounds,
            corner_radii: style.corner_radii_px_for(dir),
            background: style.background,
            border: BorderSnapshot::from_style(style, dir),
            box_shadows: style.box_shadows().to_vec(),
            opacity: (style.opacity * node_opacity).clamp(0.0, 1.0),
            fragment,
        }
    }
}

/// What [`begin_shared_transition`](super::ViewTree::begin_shared_transition)
/// (or its interactive variant) armed for the next `set_root`.
#[derive(Debug, Clone, Copy)]
pub(super) struct SharedArm {
    /// Spring configuration for the transition once it resolves.
    pub(super) transition: Transition,
    /// Whether the resolved transition begins gesture-held
    /// ([`MorphDriver::Held`]) instead of flying on its own spring.
    pub(super) interactive: bool,
}

/// One captured old endpoint, held until the next layout resolves its new
/// counterpart.
pub(super) struct PendingOld {
    /// The shared-element transition id both endpoints carry.
    pub(super) id: Cow<'static, str>,
    /// The old view's stable key.
    pub(super) key: Cow<'static, str>,
    /// The frozen old-side snapshot.
    pub(super) snapshot: SharedElementSnapshot,
    /// How the origin content morphs, off the old view.
    pub(super) content: TransitionContent,
    /// A structural clone of the old hero subtree, captured while the old tree
    /// still exists — the origin relayout scratch tree's root. `Some` only
    /// when [`content`](Self::content) is
    /// [`Relayout`](TransitionContent::Relayout).
    pub(super) clone: Option<View>,
}

impl std::fmt::Debug for PendingOld {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // View is not Debug; report the clone's presence, not its contents.
        f.debug_struct("PendingOld")
            .field("id", &self.id)
            .field("key", &self.key)
            .field("snapshot", &self.snapshot)
            .field("content", &self.content)
            .field("clone", &self.clone.is_some())
            .finish()
    }
}

/// Old-side snapshots captured during an armed `set_root`, held on the tree
/// until the next layout resolves their new endpoints.
#[derive(Debug)]
pub(super) struct PendingSharedCapture {
    /// How the transition was armed.
    pub(super) arm: SharedArm,
    /// Spring state from a snap-committed predecessor, applied at resolution
    /// when the fresh morph set reverses it.
    pub(super) carry: Option<SharedReversalCarry>,
    /// Captured old endpoints, in old-tree document order.
    pub(super) old: Vec<PendingOld>,
}

/// Builds a relayout scratch tree from a structural hero clone, or `None` when
/// there is no clone or its initial layout fails. A build failure downgrades
/// the endpoint to cross-fade — the caller pairs this with [`content_for`] so
/// the flag and the tree never disagree.
fn build_scratch(clone: Option<View>) -> Option<Box<super::view_tree::ViewTree>> {
    let clone = clone?;
    match super::view_tree::ViewTree::new(clone) {
        Ok(tree) => Some(Box::new(tree)),
        Err(e) => {
            tracing::debug!(
                "shared element: relayout scratch tree failed to build ({e:?}); \
                 endpoint falls back to cross-fade"
            );
            None
        }
    }
}

/// Resolves an endpoint's effective content mode: [`Relayout`](TransitionContent::Relayout)
/// only when it was requested *and* its scratch tree built, else
/// [`CrossFade`](TransitionContent::CrossFade). This is the one place the
/// flag-tree invariant is established.
fn content_for(requested: TransitionContent, scratch_built: bool) -> TransitionContent {
    match (requested, scratch_built) {
        (TransitionContent::Relayout, true) => TransitionContent::Relayout,
        _ => TransitionContent::CrossFade,
    }
}

/// Captures one endpoint snapshot from a live, laid-out tree with a warm
/// scene cache (the screen-transition match path), paired with the cached
/// fragment's generation stamp so the flight can tell when that tree's cache
/// rewrites the content.
fn snapshot_from_tree(
    tree: &super::view_tree::ViewTree,
    key: &str,
) -> Option<(SharedElementSnapshot, u64)> {
    let fragment = tree.scene_cache_fragment(key)?;
    let bounds = Rect::new(
        fragment.position.0,
        fragment.position.1,
        fragment.size.0,
        fragment.size.1,
    );
    let generation = fragment.generation;
    let frozen = FrozenFragment::from_cached(fragment);
    let view = find_view_by_key_in(tree.root(), key)?;
    let node_opacity = tree
        .find_view_by_key(key)
        .and_then(|id| tree.node_transforms.get(&id))
        .map(|nt| nt.opacity)
        .unwrap_or(1.0);
    let dir = tree.resolved_direction(view.id());
    Some((
        SharedElementSnapshot::capture(view, dir, node_opacity, bounds, frozen),
        generation,
    ))
}

/// Per-tick screen-endpoint refresh — corners 2–3 of the stale-freeze bug:
/// while the flight runs, each morph endpoint whose hero has animated
/// content in its screen tree regenerates that one subtree into the tree's
/// fragment cache (at the transition's flight clock, with a neutral
/// interaction state — the screen-freeze rule, so hover styling still never
/// enters the flight) and re-clones whenever the cached stamp is newer than
/// the bound one. A static hero triggers neither the scoped generation nor
/// the clone; an animated one pays one hero-sized generation per tick, only
/// during the flight. Both endpoints go through the same path against their
/// own tree's cache — generations are never compared across caches.
pub(super) fn refresh_screen_morph_fragments(
    transition: &mut SharedElementTransition,
    screens: &mut super::screen_transition::ScreenTransition,
) {
    walk_screen_morph_endpoints(transition, screens, false);
}

/// Re-freezes every screen-morph endpoint against its screen tree as it stands
/// now, animated or not.
///
/// The match-time freeze runs inside the layout pass, where GPU-side work is
/// out of reach — so an endpoint whose subtree carries an
/// [`svg_image`](crate::View::svg_image) or
/// [`raster_image`](crate::View::raster_image) froze before the image resolve
/// pass could produce its texture, and holds bare rects with none. Retaking
/// the freeze after that pass is the only way the hero flies with its images;
/// the resolve calls this exactly when it wrote a texture a screen tree didn't
/// already have, so a steady-state frame still pays nothing.
pub(super) fn rebind_screen_morph_fragments(
    transition: &mut SharedElementTransition,
    screens: &mut super::screen_transition::ScreenTransition,
) {
    walk_screen_morph_endpoints(transition, screens, true);
}

/// Both refresh entry points: `forced` regenerates every endpoint's fragment
/// rather than only the animated ones. The re-clone stays generation-gated
/// either way — a regeneration stamps a newer generation, so a forced pass
/// re-clones what it just regenerated and nothing else.
fn walk_screen_morph_endpoints(
    transition: &mut SharedElementTransition,
    screens: &mut super::screen_transition::ScreenTransition,
    forced: bool,
) {
    let mut neutral = super::InteractionContext::new();
    neutral.set_time(f64::from(transition.flight_time));
    for morph in &mut transition.morphs {
        // A relaid endpoint owns its fragment through the per-frame reflow at
        // the layout tail (screen trees have a text measurer there); its
        // screen-cache re-clone is skipped so the reflow is not clobbered.
        if morph.from_content != TransitionContent::Relayout {
            refresh_screen_endpoint(
                &mut screens.outgoing,
                &morph.from_key,
                &neutral,
                &mut morph.from,
                &mut morph.from_bound_generation,
                forced,
            );
        }
        if morph.to_content != TransitionContent::Relayout {
            refresh_screen_endpoint(
                &mut screens.incoming,
                &morph.to_key,
                &neutral,
                &mut morph.to,
                &mut morph.to_bound_generation,
                forced,
            );
        }
    }
}

/// One endpoint of [`walk_screen_morph_endpoints`]: a scoped regeneration if
/// the hero animates (or the walk is forced), then a generation-gated re-clone.
fn refresh_screen_endpoint(
    tree: &mut super::view_tree::ViewTree,
    key: &str,
    neutral: &super::InteractionContext,
    snapshot: &mut SharedElementSnapshot,
    bound_generation: &mut Option<u64>,
    forced: bool,
) {
    if forced || tree.key_has_animated_content(key) {
        tree.generate_scoped_fragment(key, neutral, 1.0);
    }
    if let Some(fragment) = tree.scene_cache_fragment(key)
        && bound_generation.is_none_or(|bound| fragment.generation > bound)
    {
        snapshot.fragment = FrozenFragment::from_cached(fragment);
        *bound_generation = Some(fragment.generation);
    }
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
        // Every rebuild consumes the reversal carry, armed or not — a carry
        // is only meaningful for the set_root immediately following the
        // interrupting arm, never a later unrelated one.
        let carry = self.shared_carry.take();
        let Some(arm) = self.shared_armed.take() else {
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
            let dir = self.resolved_direction(view.id());
            let snapshot = SharedElementSnapshot::capture(view, dir, node_opacity, bounds, frozen);
            let content = view.get_transition_content();
            // The origin subtree is cloned now, while the old tree still
            // exists — resolution runs against the new tree, where it is gone.
            let clone = (content == TransitionContent::Relayout).then(|| view.clone_structural());
            old.push(PendingOld {
                id,
                key,
                snapshot,
                content,
                clone,
            });
        }
        self.shared_pending = Some(PendingSharedCapture { arm, carry, old });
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
        let mut scratch = Vec::new();
        let mut suppressed: Vec<Cow<'static, str>> = Vec::new();
        // The bind gate: the cache's write counter at resolution. Everything
        // stamped at or before it — notably the *old* route's fragment under
        // a colliding installed-id key — predates this rebuild and must
        // never bind as destination content.
        let min_generation = self.scene_cache_generation();
        for old in pending.old {
            let PendingOld {
                id,
                key: from_key,
                snapshot: from,
                content: from_content,
                clone: from_clone,
            } = old;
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
            let to_requested = view.get_transition_content();
            let to_clone =
                (to_requested == TransitionContent::Relayout).then(|| view.clone_structural());
            let node_opacity = self
                .node_transforms
                .get(&view_id)
                .map_or(1.0, |nt| nt.opacity);

            // A relayout endpoint's flag and its scratch tree agree by
            // construction: if the scratch tree fails to build, the endpoint
            // falls back to cross-fade rather than claiming a unit-scale
            // rect-map with no fragment to place.
            let from_scratch = build_scratch(from_clone);
            let to_scratch = build_scratch(to_clone);
            let from_content = content_for(from_content, from_scratch.is_some());
            let to_content = content_for(to_requested, to_scratch.is_some());

            let to_dir = self.resolved_direction(view.id());
            morphs.push(SharedElementMorph {
                id,
                from_key,
                to_key: key.clone(),
                from,
                to: SharedElementSnapshot::capture(
                    view,
                    to_dir,
                    node_opacity,
                    bounds,
                    FrozenFragment::default(),
                ),
                from_content,
                to_content,
                to_content_bound: false,
                to_min_generation: min_generation,
                to_bound_generation: None,
                from_bound_generation: None,
            });
            scratch.push(MorphScratch {
                from: from_scratch,
                to: to_scratch,
            });
            suppressed.push(key);
        }

        for key in &suppressed {
            self.hide_for_morph(key);
        }
        let mut transition = if pending.arm.interactive {
            SharedElementTransition::held(morphs, pending.arm.transition)
        } else {
            SharedElementTransition::with_spring(morphs, pending.arm.transition)
        };
        if scratch.iter().any(MorphScratch::is_active) {
            transition.relayout = scratch;
        }
        // A held morph ignores the carry: the finger owns progress from the
        // first frame, so there is no spring state to continue.
        if !pending.arm.interactive
            && let Some(carry) = pending.carry
            && transition.reverses(&carry)
        {
            transition.seed_reversed(carry);
        }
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
        let mut scratch = Vec::new();
        for (id, out_key, in_key) in pairs {
            let Some((from, from_generation)) = snapshot_from_tree(&transition.outgoing, &out_key)
            else {
                continue;
            };
            let Some((to, to_generation)) = snapshot_from_tree(&transition.incoming, &in_key)
            else {
                continue;
            };
            let from_scratch = build_scratch(clone_hero(&transition.outgoing, &out_key));
            let to_scratch = build_scratch(clone_hero(&transition.incoming, &in_key));
            let from_content = content_for(
                content_of(&transition.outgoing, &out_key),
                from_scratch.is_some(),
            );
            let to_content = content_for(
                content_of(&transition.incoming, &in_key),
                to_scratch.is_some(),
            );
            morphs.push(SharedElementMorph {
                id,
                from_key: out_key.clone(),
                to_key: in_key.clone(),
                from,
                to,
                from_content,
                to_content,
                to_content_bound: true,
                to_min_generation: 0,
                to_bound_generation: Some(to_generation),
                from_bound_generation: Some(from_generation),
            });
            scratch.push(MorphScratch {
                from: from_scratch,
                to: to_scratch,
            });
            transition.outgoing.hide_for_morph(&out_key);
            transition.incoming.hide_for_morph(&in_key);
        }
        if !morphs.is_empty() {
            let mut shared = SharedElementTransition::screen_synced(morphs);
            if scratch.iter().any(MorphScratch::is_active) {
                shared.relayout = scratch;
            }
            self.shared_element_transition = Some(Box::new(shared));
        }
        transition
    }
}

/// Reads an endpoint's requested content mode off a live tree, or
/// [`CrossFade`](TransitionContent::CrossFade) if the keyed view is gone.
fn content_of(tree: &super::view_tree::ViewTree, key: &str) -> TransitionContent {
    find_view_by_key_in(tree.root(), key)
        .map(View::get_transition_content)
        .unwrap_or(TransitionContent::CrossFade)
}

/// Structurally clones an endpoint's hero subtree off a live tree when it opts
/// into relayout — the scratch tree's root. `None` for a cross-fade endpoint or
/// a missing key.
fn clone_hero(tree: &super::view_tree::ViewTree, key: &str) -> Option<View> {
    let view = find_view_by_key_in(tree.root(), key)?;
    (view.get_transition_content() == TransitionContent::Relayout).then(|| view.clone_structural())
}

// =============================================================================
// Render collection
// =============================================================================

/// Builds the interpolated container quad for one morph frame.
fn container_quad(frame: &MorphFrame, z: f32) -> Quad {
    let mut style = crate::api::Style::new()
        .background(frame.background)
        .opacity(frame.opacity);
    style.set_corner_radii_px(frame.corner_radii);
    frame.border.apply_to(&mut style);
    if !frame.box_shadows.is_empty() {
        style = style.box_shadow(frame.box_shadows.clone());
    }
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

/// Hands out the next [`IsolatedLayer`] identity for this frame's morphs.
///
/// Sums and layers share one counter: the two fields are matched separately
/// (a group's `sum` against other groups', a layer's `id` against its text),
/// and one counter makes every identity in the frame distinct regardless of
/// which field reads it — the invariant a second producer of isolated layers
/// would otherwise have to negotiate.
fn next_layer_id(counter: &mut u64) -> u64 {
    let id = *counter;
    *counter += 1;
    id
}

/// Collects the composited render data for every morph as clipped quad
/// groups, all tagged
/// [`shared_element`](super::types::ClippedQuadGroup::shared_element) so the
/// compositor renders them in the shared-element phase between the
/// screen-transition phases and the overlays.
///
/// Each morph emits its interpolated container as one unclipped group, then
/// one [`IsolatedLayer`] group per visible endpoint fragment. The layers sum
/// at the cross-fade weights and composite over the container through the
/// container's rounded clip — see [`IsolatedLayer`] for why the isolation and
/// the flattening are both load-bearing.
pub fn collect_shared_element_clipped(
    transition: &SharedElementTransition,
) -> (Vec<ClippedQuadGroup>, Vec<PositionedText>) {
    let mut groups = Vec::new();
    let mut text = Vec::new();
    let mut layer_ids = 0u64;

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

        // The container needs no clip: it *is* the interpolated rounded box,
        // drawn by the SDF shader, and its lerped shadow stack falls outside
        // that box — a clip sized to the box would cut the elevation away.
        // The fragments' clip travels with their isolated layers instead.
        groups.push(ClippedQuadGroup {
            quads: vec![container_quad(&frame, base)],
            shared_element: true,
            ..Default::default()
        });

        // Each endpoint fragment flattens in its own isolated layer, and the
        // two layers *sum* at their cross-fade weights (`plus-lighter`)
        // before compositing over the container. Weights that add to 1 then
        // reproduce identical content exactly, at any progress — a source-over
        // cross-fade instead sags toward whatever lies beneath.
        //
        // The weight rides the layer, not the primitives: it applies to each
        // endpoint's *finished* image, so content inside one fragment never
        // blends with itself. That is why the fragments emit at full opacity.
        let third = MORPH_SPAN / 3.0;
        let parts = [
            (
                &morph.to,
                &frame.to_xform,
                base + third,
                base + 2.0 * third - MORPH_Z_EPSILON,
            ),
            (
                &morph.from,
                &frame.from_xform,
                base + 2.0 * third,
                base + MORPH_SPAN - MORPH_Z_EPSILON,
            ),
        ];

        let sum = next_layer_id(&mut layer_ids);
        let mut layers: Vec<(Vec<Quad>, u64, f32)> = Vec::new();
        for (endpoint, xform, sub_base, sub_ceiling) in parts {
            if xform.opacity < 0.001 {
                continue;
            }
            let id = next_layer_id(&mut layer_ids);
            let mut quads = Vec::new();
            let text_start = text.len();
            let flattened = LayerTransform {
                opacity: 1.0,
                ..*xform
            };
            emit_fragment(
                &endpoint.fragment,
                &flattened,
                sub_base,
                sub_ceiling,
                clip,
                &mut quads,
                &mut text,
            );
            if quads.is_empty() && text.len() == text_start {
                continue;
            }
            for t in &mut text[text_start..] {
                t.isolated_layer = Some(id);
            }
            layers.push((quads, id, xform.opacity));
        }

        let last_layer = layers.len().saturating_sub(1);
        for (i, (quads, id, weight)) in layers.into_iter().enumerate() {
            groups.push(ClippedQuadGroup {
                quads,
                shared_element: true,
                isolated_layer: Some(IsolatedLayer {
                    sum,
                    id,
                    bounds: clip,
                    corner_radii: frame.corner_radii,
                    weight,
                    last: i == last_layer,
                }),
                ..Default::default()
            });
        }
    }

    (groups, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::design::{Radius, Space};
    use crate::api::{MotionPreference, Style};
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
            from_key: Cow::Borrowed("hero"),
            to_key: Cow::Borrowed("hero"),
            from: snapshot(Rect::new(24.0, 180.0, 320.0, 96.0), [12.0; 4], RED, 1.0),
            to: snapshot(Rect::new(0.0, 0.0, 800.0, 320.0), [0.0; 4], BLUE, 1.0),
            from_content: TransitionContent::CrossFade,
            to_content: TransitionContent::CrossFade,
            to_content_bound: true,
            to_min_generation: 0,
            to_bound_generation: None,
            from_bound_generation: None,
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
            from_key: Cow::Borrowed("x"),
            to_key: Cow::Borrowed("x"),
            from: snapshot(Rect::new(0.0, 0.0, 100.0, 100.0), [50.0; 4], RED, 1.0),
            to: snapshot(Rect::new(0.0, 0.0, 100.0, 4.0), [50.0; 4], RED, 1.0),
            from_content: TransitionContent::CrossFade,
            to_content: TransitionContent::CrossFade,
            to_content_bound: true,
            to_min_generation: 0,
            to_bound_generation: None,
            from_bound_generation: None,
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
                    lowered: None,
                    scroll_key: None,
                })
                .collect(),
            text: Vec::new(),
            scroll_containers: Vec::new(),
            position: (10.0, 20.0),
            size: (100.0, 50.0),
            context_hash: 0,
            interaction_hash: 0,
            generation: 0,
            inherited: Default::default(),
        };
        let frozen = FrozenFragment::from_cached(&fragment);
        assert!(frozen.quads[0].style.box_shadows().is_empty());
        let inline = frozen.quads[0].style.inline_material.as_ref();
        assert!(inline.is_some_and(|m| m.shadows().is_empty()));
        assert_eq!(frozen.quads[1].style.box_shadows().len(), 1, "child keeps");
    }

    /// The container's opacity is the quad's own, so its shadows, border
    /// and background dim together in the shader rather than each being
    /// pre-dimmed here.
    #[test]
    fn container_quad_carries_the_frame_opacity() {
        let mut m = card_morph();
        m.from.box_shadows = vec![test_shadow(10.0, 0.8, false)];
        m.to.box_shadows = vec![test_shadow(10.0, 0.8, false)];
        m.from.opacity = 0.5;
        m.to.opacity = 0.5;
        let frame = m.sample(0.5);
        let quad = container_quad(&frame, 0.0);
        assert!((quad.style.opacity - 0.5).abs() < 1e-6);
        assert_eq!(quad.style.box_shadows().len(), 1);
        assert!((quad.style.box_shadows()[0].color.a - 0.8).abs() < 1e-6);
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
                    .corner_radius(Radius::Px(radius)),
            )
            .background(color)
            .transition_id("hero")
    }

    /// Column root: an optional fixed spacer, then the hero — so the hero's
    /// laid-out position and size differ deterministically between trees.
    fn tree_with_hero(spacer: f32, size: (f32, f32), radius: f32, color: Color) -> View {
        // The spacer alone offsets the hero, so the two abut.
        let mut root = View::new().style(
            Style::new()
                .width(400.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        );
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

    /// Both flat walks leave out a destination its morph hides: the static
    /// one and the animated one that `Frame::animated_view_tree` draws.
    #[test]
    fn flat_walks_leave_out_a_hidden_destination() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        let state = InteractionContext::new();
        let paints_hero =
            |quads: &[crate::api::Quad]| quads.iter().any(|quad| quad.style.background == RED);
        assert!(paints_hero(&tree.generate_render_data().0));
        assert!(paints_hero(&tree.generate_animated_render_data(&state).0));

        tree.hide_for_morph("hero");
        assert!(
            !paints_hero(&tree.generate_render_data().0),
            "the static walk paints the hidden destination"
        );
        assert!(
            !paints_hero(&tree.generate_animated_render_data(&state).0),
            "the animated walk paints the hidden destination"
        );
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
        let hero = find_view_by_key_in(tree.root(), "hero").expect("hero view");
        assert!(tree.shared_element_owns_key("hero"));
        assert_eq!(
            tree.render_node_transform(hero).map(|nt| nt.opacity),
            Some(0.0),
            "the live copy renders hidden"
        );
        assert!(
            tree.get_node_transform(id).is_none(),
            "hiding never touches the app's transform slot"
        );

        let cleared = tree.clear_shared_transition().expect("slot occupied");
        assert_eq!(cleared.morphs.len(), 1);
        let hero = find_view_by_key_in(tree.root(), "hero").expect("hero view");
        assert!(
            tree.render_node_transform(hero).is_none(),
            "revealed at clear"
        );
        assert!(!tree.shared_element_owns_key("hero"));
        assert!(tree.shared_transition().is_none());
    }

    /// An app that drives the destination's own transform every frame — the
    /// image viewer's pan — used to overwrite the opacity-0 suppression on
    /// the first frame of the flight and paint the full-size destination
    /// under the flying hero. The hide composes over the app's transform
    /// instead of occupying its slot.
    #[test]
    fn an_app_transform_written_mid_flight_keeps_the_destination_hidden() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let pan = NodeTransform {
            offset: (12.0, -4.0),
            scale: 1.0,
            opacity: 1.0,
        };
        assert!(tree.set_node_transform_by_key("hero", pan));

        let hero = find_view_by_key_in(tree.root(), "hero").expect("hero view");
        let rendered = tree.render_node_transform(hero).expect("hidden and panned");
        assert_eq!(rendered.opacity, 0.0, "still hidden");
        assert_eq!(rendered.offset, pan.offset, "the pan still composes");

        let state = InteractionContext::new();
        let scene = tree.generate_clipped_scene(&state, 0.0);
        assert!(
            scene
                .quad_groups
                .iter()
                .flat_map(|g| &g.quads)
                .all(|q| q.style.background != BLUE || q.style.opacity == 0.0),
            "the destination paints nothing visible while the hero flies"
        );

        tree.clear_shared_transition();
        let hero = find_view_by_key_in(tree.root(), "hero").expect("hero view");
        assert_eq!(
            tree.render_node_transform(hero),
            Some(pan),
            "the app's transform survives the flight untouched"
        );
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
        assert!(!tree.shared_element_owns_key("hero"), "no suppression");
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
        assert!(!tree.shared_element_owns_key("hero"), "no suppression");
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
        assert!(
            !tree.shared_element_owns_key("hero"),
            "suppression lifted on snap-commit"
        );
    }

    // ---- reversal continuity ------------------------------------------------

    /// The spring's `(progress, velocity)`, for asserting carry seeding.
    fn spring_state(t: &SharedElementTransition) -> (f32, f32) {
        match &t.driver {
            MorphDriver::Spring(s) | MorphDriver::Held(s) => (s.current, s.velocity),
            MorphDriver::ScreenSync => panic!("screen-synced transition has no owned spring"),
        }
    }

    /// A mid-flight card→detail rebuild: armed, rebuilt, laid out, scene
    /// regenerated (so the new tree's hero fragment is cached for a later
    /// re-capture), and ticked to partial progress.
    fn mid_flight_tree() -> super::super::view_tree::ViewTree {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        warm(&mut tree);
        for _ in 0..3 {
            tree.update_shared_transition(1.0 / 60.0);
        }
        let t = tree.shared_transition().expect("running");
        assert!(
            t.progress > 0.0 && t.progress < 1.0,
            "fixture must be mid-flight, got {}",
            t.progress
        );
        tree
    }

    #[test]
    fn reverse_arm_seeds_inverted_progress_and_velocity() {
        let mut tree = mid_flight_tree();
        let interrupted = tree.shared_transition().expect("running");
        let (p, v) = spring_state(interrupted);
        assert!(v > 0.0, "a flight toward 1 has positive velocity");
        let container_at_interrupt = interrupted.morphs[0].sample(p).rect;

        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
            .expect("reverse rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let reversed = tree.shared_transition().expect("reverse transition");
        assert_eq!(reversed.state, TransitionState::Running);
        let (rp, rv) = spring_state(reversed);
        assert!((rp - (1.0 - p)).abs() < 1e-5, "seeded at 1 − progress");
        assert!((rv + v).abs() < 1e-5, "velocity negated");
        assert!((reversed.progress - rp).abs() < 1e-6, "progress mirrors");
        // Continuity: the reversed morph sampled at its seed reproduces the
        // container box the interrupted flight was at — no teleport.
        let container_after_arm = reversed.morphs[0].sample(reversed.progress).rect;
        assert!((container_after_arm.x - container_at_interrupt.x).abs() < 1e-3);
        assert!((container_after_arm.y - container_at_interrupt.y).abs() < 1e-3);
        assert!((container_after_arm.width - container_at_interrupt.width).abs() < 1e-3);
        assert!((container_after_arm.height - container_at_interrupt.height).abs() < 1e-3);
        assert!(
            !reversed.morphs[0].from.fragment.quads.is_empty(),
            "reverse from-content froze from the interrupted destination's cache"
        );
        // The carry transports the interrupted from-fragment as the reverse
        // to-fragment: at mid-alpha there is no invisible window for a lazy
        // bind to hide in, so the content must exist from the first frame.
        assert!(
            reversed.morphs[0].to_content_bound,
            "reverse to-content is bound at resolution, not lazily"
        );
        assert!(!reversed.morphs[0].to.fragment.quads.is_empty());
    }

    #[test]
    fn unrelated_arm_starts_from_rest() {
        let mut tree = mid_flight_tree();
        tree.begin_shared_transition(Transition::SNAPPY);
        // Same id, but neither endpoint reproduces the interrupted pair's
        // geometry — a different navigation, not a reversal.
        tree.set_root(tree_with_hero(50.0, (200.0, 80.0), 4.0, RED))
            .expect("unrelated rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("transition");
        let (p, v) = spring_state(t);
        assert_eq!(p, 0.0, "unrelated arm starts from rest");
        assert_eq!(v, 0.0);
    }

    /// Column with two tagged heroes whose geometry is set per-id.
    fn two_hero_tree(a: (f32, f32), b: (f32, f32)) -> View {
        View::new()
            .style(Style::new().width(400.0).height(400.0).column())
            .child(
                View::new()
                    .style(Style::new().width(a.0).height(a.1))
                    .background(RED)
                    .transition_id("a"),
            )
            .child(
                View::new()
                    .style(Style::new().width(b.0).height(b.1))
                    .background(BLUE)
                    .transition_id("b"),
            )
    }

    #[test]
    fn partially_reversing_arm_starts_from_rest() {
        let mut tree =
            super::super::view_tree::ViewTree::new(two_hero_tree((100.0, 50.0), (80.0, 40.0)))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(two_hero_tree((300.0, 150.0), (200.0, 100.0)))
            .expect("rebuild");
        warm(&mut tree);
        for _ in 0..3 {
            tree.update_shared_transition(1.0 / 60.0);
        }

        tree.begin_shared_transition(Transition::SNAPPY);
        // Hero "a" reverses exactly; hero "b" flies somewhere new. One
        // stray morph disqualifies the whole carry — per-morph seeding would
        // desynchronize the set's shared progress.
        tree.set_root(two_hero_tree((100.0, 50.0), (10.0, 10.0)))
            .expect("mixed rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("transition");
        assert_eq!(t.morphs.len(), 2);
        let (p, v) = spring_state(t);
        assert_eq!(p, 0.0, "partial reversal starts from rest");
        assert_eq!(v, 0.0);
    }

    #[test]
    fn rearming_before_set_root_drops_the_carry() {
        let mut tree = mid_flight_tree();
        tree.begin_shared_transition(Transition::SNAPPY);
        // A second arm before any rebuild: the first arm's carry must not
        // survive it (its snap-committed slot is long gone).
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
            .expect("reverse rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("transition");
        let (p, v) = spring_state(t);
        assert_eq!(p, 0.0, "carry did not leak across the re-arm");
        assert_eq!(v, 0.0);
    }

    #[test]
    fn mid_flight_capture_sees_live_destination_opacity() {
        // The interruption order — clear (suppression restored), then arm —
        // means the rebuild's old-side capture reads the element's real
        // opacity, not the suppression's 0 (which the ghost rule would
        // otherwise bake into the new from-snapshot, making the reverse
        // flight invisible).
        let mut tree = mid_flight_tree();
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
            .expect("reverse rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("transition");
        assert_eq!(
            t.morphs[0].from.opacity, 1.0,
            "capture must see the live destination, not the suppressed one"
        );
    }

    // ---- held (gesture-driven) lifecycle ------------------------------------

    #[test]
    fn held_arm_resolves_pinned_at_zero() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("held transition");
        assert_eq!(t.state, TransitionState::Running);
        assert_eq!(t.progress, 0.0);
        assert!(matches!(t.driver, MorphDriver::Held(_)));

        // The finger owns progress: ticks are inert, drags move it.
        assert!(!tree.update_shared_transition(1.0 / 60.0));
        assert_eq!(tree.shared_transition().expect("held").progress, 0.0);
        tree.set_shared_transition_progress(0.4);
        tree.update_shared_transition(1.0 / 60.0);
        assert_eq!(tree.shared_transition().expect("held").progress, 0.4);
    }

    #[test]
    fn held_release_forward_completes() {
        let mut t = SharedElementTransition::held(vec![card_morph()], Transition::SNAPPY);
        t.set_progress(0.7);
        t.release(0.0, 0.5);
        assert!(matches!(t.driver, MorphDriver::Spring(_)), "spring owns it");
        while t.tick(1.0 / 60.0) {}
        assert_eq!(t.state, TransitionState::Completed);
        assert!((t.progress - 1.0).abs() < 1e-3);
    }

    #[test]
    fn held_release_backward_cancels() {
        let mut t = SharedElementTransition::held(vec![card_morph()], Transition::SNAPPY);
        t.set_progress(0.3);
        t.release(0.0, 0.5);
        while t.tick(1.0 / 60.0) {}
        assert_eq!(t.state, TransitionState::Cancelled);
        assert!(t.is_cancelled());
        assert!(t.is_settled());
        assert!(t.progress.abs() < 1e-3, "rested at the origin geometry");
        assert!(!t.tick(1.0 / 60.0), "inert once settled");
    }

    #[test]
    fn held_decisive_fling_beats_position() {
        // Past threshold, flung hard backward: the finger's direction wins.
        let mut t = SharedElementTransition::held(vec![card_morph()], Transition::SNAPPY);
        t.set_progress(0.85);
        t.release(-(FLING_DECISIVE * 2.0), 0.5);
        while t.tick(1.0 / 60.0) {}
        assert_eq!(t.state, TransitionState::Cancelled);

        // Before threshold, flung hard forward: completes.
        let mut t = SharedElementTransition::held(vec![card_morph()], Transition::SNAPPY);
        t.set_progress(0.15);
        t.release(FLING_DECISIVE * 2.0, 0.5);
        while t.tick(1.0 / 60.0) {}
        assert_eq!(t.state, TransitionState::Completed);
    }

    #[test]
    fn held_set_progress_clamps_and_release_is_terminal() {
        let mut t = SharedElementTransition::held(vec![card_morph()], Transition::SNAPPY);
        t.set_progress(1.5);
        assert_eq!(t.progress, 1.0);
        t.set_progress(-0.5);
        assert_eq!(t.progress, 0.0);
        t.set_progress(0.7);
        t.release(0.0, 0.5);
        t.set_progress(0.1);
        assert_eq!(t.progress, 0.7, "the spring owns progress after release");
        t.release(-(FLING_DECISIVE * 2.0), 0.5);
        while t.tick(1.0 / 60.0) {}
        assert_eq!(
            t.state,
            TransitionState::Completed,
            "second release is a no-op; the first decision stands"
        );
    }

    #[test]
    fn cancelled_reverse_arm_commits_instantly() {
        // The cancel contract: the consumer navigates back after a backward
        // release. The carry seeds the reverse arm at 1 − 0 = 1, so the
        // navigate-back is a pixel-exact commit, not a second flight.
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        warm(&mut tree);
        tree.set_shared_transition_progress(0.3);
        tree.release_shared_transition(0.0);
        while tree.update_shared_transition(1.0 / 60.0) {}
        assert!(tree.shared_transition().expect("settled").is_cancelled());

        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(0.0, (100.0, 50.0), 12.0, RED))
            .expect("navigate back");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("reverse transition");
        assert!((t.progress - 1.0).abs() < 1e-5, "seeded at the destination");
        tree.update_shared_transition(1.0 / 60.0);
        assert!(tree.shared_transition().expect("t").is_completed());
    }

    #[test]
    fn interactive_reduced_motion_swaps_instantly() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        tree.set_motion_preference(MotionPreference::Reduce);
        warm(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        let t = tree.shared_transition().expect("completed slot");
        assert_eq!(t.state, TransitionState::Completed);
        assert!(t.morphs.is_empty(), "nothing captured");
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
        assert_eq!(container.style.corner_radii_px(), [6.0; 4]);
        // Background halfway between red and blue.
        assert!((container.style.background.r - 0.5).abs() < 1e-6);
        assert!((container.style.background.b - 0.5).abs() < 1e-6);
    }

    /// A morph whose endpoints carry one content quad each, so both isolated
    /// layers have something to flatten.
    fn card_morph_with_content() -> SharedElementMorph {
        fn content(rect: Rect, color: Color) -> FrozenFragment {
            FrozenFragment {
                quads: vec![
                    Quad::new()
                        .at(rect.x, rect.y)
                        .size(rect.width, rect.height)
                        .with_style(crate::api::Style::new().background(color)),
                ],
                text: Vec::new(),
            }
        }
        let mut m = card_morph();
        m.from.fragment = content(Rect::new(24.0, 180.0, 320.0, 96.0), RED);
        m.to.fragment = content(Rect::new(0.0, 0.0, 800.0, 320.0), BLUE);
        m
    }

    #[test]
    fn clipped_container_is_unclipped_and_fragments_are_isolated_layers() {
        let mut transition = SharedElementTransition::with_spring(
            vec![card_morph_with_content()],
            Transition::SNAPPY,
        );
        transition.progress = 0.25;
        let (groups, _) = collect_shared_element_clipped(&transition);
        let f = transition.morphs[0].sample(0.25);

        assert_eq!(groups.len(), 3, "container + one layer per endpoint");
        assert!(groups.iter().all(|g| g.shared_element));

        // The container carries the rounded box itself and must stay
        // unclipped — a clip sized to that box would cut its shadow off.
        let container = &groups[0];
        assert!(container.isolated_layer.is_none());
        assert_eq!(container.clip_rect, None);
        assert!(container.clip_shapes.is_empty());
        assert_eq!(container.quads.len(), 1);

        let layers: Vec<_> = groups[1..]
            .iter()
            .map(|g| g.isolated_layer.clone().expect("fragment is a layer"))
            .collect();
        assert_eq!(layers[0].sum, layers[1].sum, "the pair sums together");
        assert_ne!(layers[0].id, layers[1].id, "each layer routes its own text");
        assert_ne!(layers[0].id, layers[0].sum, "one id space, no collisions");
        assert_eq!(layers[1].id, layers[1].id);
        assert!(!layers[0].last);
        assert!(layers[1].last, "the sum composites after its last layer");

        for layer in &layers {
            assert_eq!(
                layer.bounds,
                [f.rect.x, f.rect.y, f.rect.width, f.rect.height]
            );
            assert_eq!(layer.corner_radii, f.corner_radii);
        }

        // `to` renders beneath `from`, so it is the first layer; the weights
        // are the cross-fade's and must add to exactly 1 for identical
        // content to reproduce itself.
        assert!((layers[0].weight - f.to_xform.opacity).abs() < 1e-6);
        assert!((layers[1].weight - f.from_xform.opacity).abs() < 1e-6);
        assert!((layers[0].weight + layers[1].weight - 1.0).abs() < 1e-6);
    }

    #[test]
    fn fragments_flatten_at_full_opacity_so_the_weight_applies_once() {
        let mut transition = SharedElementTransition::with_spring(
            vec![card_morph_with_content()],
            Transition::SNAPPY,
        );
        transition.progress = 0.5;
        let (groups, _) = collect_shared_element_clipped(&transition);

        // The cross-fade weight lives on the layer. Folding it into the
        // primitives too would dim each fragment twice — and, worse, blend a
        // fragment's own content against itself before the sum ever sees it.
        for group in &groups[1..] {
            for quad in &group.quads {
                assert!(
                    (quad.style.background.a - 1.0).abs() < 1e-6,
                    "fragment primitives carry no weight, got {}",
                    quad.style.background.a
                );
            }
        }
    }

    #[test]
    fn a_single_visible_endpoint_is_its_own_last_layer() {
        let mut transition = SharedElementTransition::with_spring(
            vec![card_morph_with_content()],
            Transition::SNAPPY,
        );
        transition.progress = 0.0;
        let (groups, _) = collect_shared_element_clipped(&transition);

        // At rest the incoming endpoint is fully transparent and emits
        // nothing, so the outgoing one alone closes the sum — the compositor
        // reads `last` to know when to composite, and a sum that never closes
        // would drop the morph.
        assert_eq!(groups.len(), 2);
        let layer = groups[1]
            .isolated_layer
            .clone()
            .expect("the visible endpoint is a layer");
        assert!(layer.last);
        assert!((layer.weight - 1.0).abs() < 1e-6);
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
        assert!(st.outgoing.shared_element_owns_key("hero"));
        assert!(st.incoming.shared_element_owns_key("hero"));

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

    // ---- live endpoint fragments (5.3) --------------------------------------

    /// Column root whose hero rotates continuously, so its cached fragment's
    /// content is a function of [`InteractionContext::time`].
    fn tree_with_rotating_hero(spacer: f32) -> View {
        // The spacer alone offsets the hero, so the two abut.
        let mut root = View::new().style(
            Style::new()
                .width(400.0)
                .height(400.0)
                .column()
                .gap(Space::Px(0.0)),
        );
        if spacer > 0.0 {
            root = root.child(View::new().style(Style::new().width(10.0).height(spacer)));
        }
        root.child(
            View::new()
                .style(Style::new().width(100.0).height(50.0))
                .background(RED)
                .transition_id("hero")
                .animate(crate::api::ContinuousAnimation::Rotate(1.0)),
        )
    }

    /// The hero's own quad from its cached scene fragment.
    fn hero_fragment_quad(tree: &super::super::view_tree::ViewTree) -> Quad {
        let fragment = tree
            .scene_cache()
            .get("hero")
            .expect("hero fragment cached");
        fragment.raw_quads[0].quad.clone()
    }

    /// Precondition for live endpoint fragments, main-tree context: a hero
    /// suppressed by the morph's opacity-0 [`NodeTransform`] must keep
    /// dirtying and rewriting its scene-cache fragment as its animation
    /// advances — at full alpha (the group-opacity capture rule) — or a
    /// generation-gated rebind would have nothing fresh to bind.
    #[test]
    fn suppressed_animated_hero_keeps_regenerating_in_main_tree() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_rotating_hero(0.0)).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        let mut state = InteractionContext::new();
        state.set_time(0.125);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        let before = hero_fragment_quad(&tree);

        tree.hide_for_morph("hero");
        state.set_time(0.25);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        let after = hero_fragment_quad(&tree);

        assert_ne!(
            after.style.rotation, before.style.rotation,
            "the suppressed hero's fragment must track its animation"
        );
        assert_eq!(
            after.style.background.a, 1.0,
            "fragments beneath a fading key store full-alpha content"
        );

        state.set_time(0.375);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        assert_ne!(
            hero_fragment_quad(&tree).style.rotation,
            after.style.rotation,
            "regeneration continues every frame, not just on the suppression edge"
        );
    }

    /// Precondition for live endpoint fragments, screen-tree context: screen
    /// trees render through the uncached path, which never touches their
    /// persistent fragment caches — the stale-freeze gap — while an explicit
    /// cached generation rewrites the suppressed hero's fragment with
    /// advanced content. The scoped per-tick generation is that write path.
    #[test]
    fn screen_tree_fragment_refreshes_only_through_cached_generation() {
        use super::super::screen_transition::{
            NavDirection, ScreenTransition, ScreenTransitionStyle,
        };
        let screen = |spacer: f32| {
            let mut t = super::super::view_tree::ViewTree::new(tree_with_rotating_hero(spacer))
                .expect("screen tree");
            t.compute_layout(400.0, 400.0).expect("layout");
            t
        };
        let mut tree = super::super::view_tree::ViewTree::new(
            View::new().style(Style::new().width(400.0).height(400.0)),
        )
        .expect("host tree");
        tree.begin_screen_transition(ScreenTransition::new(
            screen(0.0),
            screen(100.0),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        ));

        let st = tree.screen_transition.as_deref_mut().expect("screen slot");
        let frozen = hero_fragment_quad(&st.incoming);
        assert_eq!(
            frozen.style.rotation, 0.0,
            "the eager match-time freeze ran at the neutral clock"
        );

        // The flight renders screens uncached; the persistent cache is inert.
        let mut later = InteractionContext::new();
        later.set_time(0.25);
        let _ = super::super::view_tree_scene::generate_clipped_scene_uncached(
            &st.incoming,
            &later,
            1.0,
        );
        assert_eq!(
            hero_fragment_quad(&st.incoming).style.rotation,
            frozen.style.rotation,
            "uncached rendering must not be counted on to refresh fragments"
        );

        // An explicit cached generation rewrites it, suppression and all.
        let _ = st
            .incoming
            .generate_clipped_scene_with_cache(&later, 1.0, &HashSet::new());
        let refreshed = hero_fragment_quad(&st.incoming);
        assert_ne!(
            refreshed.style.rotation, frozen.style.rotation,
            "an explicit cached generation advances the suppressed hero"
        );
        assert_eq!(refreshed.style.background.a, 1.0);
    }

    /// A rebuild whose destination hero animates: armed from a warm rotating
    /// origin, rebuilt to a rotating destination, laid out.
    fn rebuild_to_rotating_hero() -> super::super::view_tree::ViewTree {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_rotating_hero(0.0)).expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_rotating_hero(100.0))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");
        tree
    }

    /// The morph's currently bound destination-content quad.
    fn bound_to_quad(tree: &super::super::view_tree::ViewTree) -> Quad {
        let m = &tree.shared_transition().expect("running").morphs[0];
        assert!(m.to_content_bound, "destination content bound");
        m.to.fragment.quads[0].clone()
    }

    #[test]
    fn animated_destination_rebinds_across_ticks() {
        let mut tree = rebuild_to_rotating_hero();
        let mut state = InteractionContext::new();

        state.set_time(0.125);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        tree.update_shared_transition(1.0 / 60.0);
        let first = bound_to_quad(&tree);

        state.set_time(0.25);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        tree.update_shared_transition(1.0 / 60.0);
        let second = bound_to_quad(&tree);

        assert_ne!(
            second.style.rotation, first.style.rotation,
            "an animating destination re-binds fresh content each tick"
        );
    }

    #[test]
    fn static_destination_binds_exactly_once() {
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");

        warm(&mut tree);
        tree.update_shared_transition(1.0 / 60.0);
        let bound = tree.shared_transition().expect("running").morphs[0].to_bound_generation;
        assert!(bound.is_some(), "first render binds");

        // Further clean frames neither rewrite the fragment nor re-clone it.
        for _ in 0..3 {
            warm(&mut tree);
            tree.update_shared_transition(1.0 / 60.0);
        }
        assert_eq!(
            tree.shared_transition().expect("running").morphs[0].to_bound_generation,
            bound,
            "a static destination's bound generation never changes after first bind"
        );
    }

    #[test]
    fn initial_bind_gate_refuses_pre_rebuild_fragments() {
        // `transition_id` installs itself as the view key, so the old and new
        // route's heroes collide in the scene cache under "hero". The old
        // route's fragment survives the rebuild (its key is live in the new
        // tree) — without the gate, a tick before the first post-rebuild
        // generation would bind it as destination content.
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_hero(0.0, (100.0, 50.0), 0.0, RED))
                .expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_hero(100.0, (300.0, 150.0), 0.0, BLUE))
            .expect("rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");
        assert!(
            tree.scene_cache().get("hero").is_some(),
            "collision precondition: the old route's fragment is still cached"
        );

        tree.update_shared_transition(1.0 / 60.0);
        let m = &tree.shared_transition().expect("running").morphs[0];
        assert!(!m.to_content_bound, "pre-rebuild content is unbindable");
        assert!(m.to.fragment.quads.is_empty());

        // Once the destination renders, the fresh fragment binds — with the
        // new route's content, not the stale collision.
        warm(&mut tree);
        tree.update_shared_transition(1.0 / 60.0);
        let quad = bound_to_quad(&tree);
        assert_eq!(quad.style.background, BLUE);
        assert_eq!(quad.size, [300.0, 150.0]);
    }

    #[test]
    fn handoff_after_animated_flight_is_seamless() {
        let mut tree = rebuild_to_rotating_hero();
        let mut state = InteractionContext::new();
        let mut time = 0.0;
        for _ in 0..600 {
            time += 1.0 / 60.0;
            state.set_time(time);
            let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
            if !tree.update_shared_transition(1.0 / 60.0) {
                break;
            }
        }
        let t = tree.shared_transition().expect("settled");
        assert_eq!(t.state, TransitionState::Completed);

        // At settle, the bound content is the destination's latest generated
        // frame — `sample(1)` renders it at identity, so un-suppressing the
        // live copy at clear is pixel-identical (the existing handoff
        // invariant, now holding under animation).
        assert_eq!(
            t.morphs[0].to.fragment.quads[0].style.rotation,
            hero_fragment_quad(&tree).style.rotation,
            "settled morph content equals the live destination's"
        );
    }

    #[test]
    fn reversal_seeded_content_rebinds_after_regeneration() {
        // Forward flight between rotating heroes, interrupted mid-air by a
        // reverse navigation. The carry seeds the reverse morph's to-content
        // with the interrupted flight's from-fragment (frozen at time 0)…
        let mut tree =
            super::super::view_tree::ViewTree::new(tree_with_rotating_hero(0.0)).expect("tree");
        warm(&mut tree);
        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_rotating_hero(100.0))
            .expect("rebuild");
        warm(&mut tree);
        for _ in 0..3 {
            tree.update_shared_transition(1.0 / 60.0);
        }

        tree.begin_shared_transition(Transition::SNAPPY);
        tree.set_root(tree_with_rotating_hero(0.0))
            .expect("reverse rebuild");
        tree.compute_layout(400.0, 400.0).expect("layout");
        let m = &tree.shared_transition().expect("reversed").morphs[0];
        assert!(m.to_content_bound, "carry seeded the reverse to-content");
        assert!(
            m.to_bound_generation.is_none(),
            "seeded content is not a cache bind"
        );
        let carried = m.to.fragment.quads[0].clone();

        // …and once the (still animating) destination regenerates, the
        // generation gate replaces the carried freeze with live content.
        let mut state = InteractionContext::new();
        state.set_time(0.5);
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        tree.update_shared_transition(1.0 / 60.0);
        let rebound = bound_to_quad(&tree);
        assert_ne!(rebound.style.rotation, carried.style.rotation);
        assert_eq!(
            rebound.style.rotation,
            hero_fragment_quad(&tree).style.rotation,
            "reversal content tracks the live destination after regeneration"
        );
    }

    #[test]
    fn scoped_generation_refreshes_only_its_target() {
        // Two animated keyed siblings: a scoped refresh of one rewrites its
        // fragment at the given clock and leaves the other untouched — the
        // walk never enters off-path subtrees, so their stamps cannot move.
        let root = View::new()
            .style(Style::new().width(400.0).height(400.0).column())
            .child(
                View::new()
                    .style(Style::new().width(100.0).height(50.0))
                    .background(RED)
                    .transition_id("hero")
                    .animate(crate::api::ContinuousAnimation::Rotate(1.0)),
            )
            .child(
                View::new()
                    .key("other")
                    .style(Style::new().width(100.0).height(50.0))
                    .background(BLUE)
                    .animate(crate::api::ContinuousAnimation::Rotate(1.0)),
            );
        let mut tree = super::super::view_tree::ViewTree::new(root).expect("tree");
        tree.compute_layout(400.0, 400.0).expect("layout");
        let mut state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        let hero_before = tree.scene_cache().get("hero").expect("hero").clone();
        let other_before = tree.scene_cache().get("other").expect("other").clone();

        state.set_time(0.25);
        assert!(tree.generate_scoped_fragment("hero", &state, 1.0));

        let hero = tree.scene_cache().get("hero").expect("hero");
        assert!(hero.generation > hero_before.generation);
        let expected = 0.25 * std::f32::consts::TAU;
        assert!(
            (hero.raw_quads[0].quad.style.rotation - expected).abs() < 1e-5,
            "the scoped walk runs the target at the given clock"
        );
        assert_eq!(
            hero.position, hero_before.position,
            "ancestor context accumulation reproduces the tree-wide walk"
        );
        assert_eq!(hero.size, hero_before.size);

        let other = tree.scene_cache().get("other").expect("other");
        assert_eq!(other.generation, other_before.generation);
        assert_eq!(
            other.raw_quads[0].quad.style.rotation, other_before.raw_quads[0].quad.style.rotation,
            "off-path siblings are skipped, not regenerated"
        );

        assert!(
            !tree.generate_scoped_fragment("nonexistent", &state, 1.0),
            "an unknown key refreshes nothing"
        );
    }

    #[test]
    fn screen_case_both_endpoints_update_mid_slide() {
        use super::super::screen_transition::{
            NavDirection, ScreenTransition, ScreenTransitionStyle,
        };
        let screen = |spacer: f32| {
            let mut t = super::super::view_tree::ViewTree::new(tree_with_rotating_hero(spacer))
                .expect("screen tree");
            t.compute_layout(400.0, 400.0).expect("layout");
            t
        };
        let mut tree = super::super::view_tree::ViewTree::new(
            View::new().style(Style::new().width(400.0).height(400.0)),
        )
        .expect("host tree");
        tree.begin_screen_transition(ScreenTransition::new(
            screen(0.0),
            screen(100.0),
            ScreenTransitionStyle::slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        ));

        let m = &tree.shared_transition().expect("auto-matched").morphs[0];
        let from_frozen = m.from.fragment.quads[0].style.rotation;
        let to_frozen = m.to.fragment.quads[0].style.rotation;
        let from_gen = m.from_bound_generation.expect("eager from bind");
        let to_gen = m.to_bound_generation.expect("eager to bind");

        for _ in 0..2 {
            tree.update_screen_transition(1.0 / 60.0);
            tree.update_shared_transition(1.0 / 60.0);
        }

        let m = &tree.shared_transition().expect("running").morphs[0];
        assert_ne!(
            m.from.fragment.quads[0].style.rotation, from_frozen,
            "the outgoing hero animates mid-slide instead of freezing (corner 3)"
        );
        assert_ne!(
            m.to.fragment.quads[0].style.rotation, to_frozen,
            "the incoming hero animates mid-slide instead of freezing (corner 2)"
        );
        assert!(m.from_bound_generation.expect("rebound") > from_gen);
        assert!(m.to_bound_generation.expect("rebound") > to_gen);
        assert_eq!(
            m.to.fragment.quads[0].style.background.a, 1.0,
            "refreshed content stays full-alpha under suppression"
        );

        // The refresh clock continues the freeze's phase: two ticks of dt.
        let expected = (2.0 / 60.0) * std::f32::consts::TAU;
        assert!((m.to.fragment.quads[0].style.rotation - expected).abs() < 1e-5);
    }

    #[test]
    fn static_screen_heroes_trigger_zero_scoped_generations() {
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

        let m = &tree.shared_transition().expect("auto-matched").morphs[0];
        let (from_gen, to_gen) = (m.from_bound_generation, m.to_bound_generation);
        let st = tree.screen_transition().expect("screen slot");
        let out_counter = st.outgoing.scene_cache_generation();
        let in_counter = st.incoming.scene_cache_generation();

        for _ in 0..3 {
            tree.update_screen_transition(1.0 / 60.0);
            tree.update_shared_transition(1.0 / 60.0);
        }

        let st = tree.screen_transition().expect("screen slot");
        assert_eq!(
            st.outgoing.scene_cache_generation(),
            out_counter,
            "a static hero writes nothing to its screen tree's cache"
        );
        assert_eq!(st.incoming.scene_cache_generation(), in_counter);
        let m = &tree.shared_transition().expect("running").morphs[0];
        assert_eq!(m.from_bound_generation, from_gen, "and re-clones nothing");
        assert_eq!(m.to_bound_generation, to_gen);
    }

    // ---- relayout content morphing (§5.5) -----------------------------------

    /// A char-grid text measurer: every glyph is a fixed cell and a run wraps
    /// at `max_width`, so a paragraph's line count is a pure function of the
    /// box width. This makes the reflow that [`TransitionContent::Relayout`]
    /// buys — line count tracking the interpolated box — a deterministic,
    /// measurer-free layout assertion, no GPU text shaping required.
    struct GridMeasurer;
    const CELL: f32 = 10.0;
    impl crate::layout::TextMeasurer for GridMeasurer {
        fn measure_text(
            &mut self,
            text: &str,
            _font_size: f32,
            line_height: f32,
            max_width: Option<f32>,
            _font_weight: Option<u16>,
            _font_family: Option<&str>,
        ) -> (f32, f32) {
            let chars = text.chars().count().max(1) as f32;
            let full = chars * CELL;
            match max_width {
                Some(mw) if mw > 0.0 => {
                    let per_line = (mw / CELL).floor().max(1.0);
                    let lines = (chars / per_line).ceil().max(1.0);
                    (full.min(mw), lines * line_height)
                }
                _ => (full, line_height),
            }
        }
    }

    const PARA: &str = "the quick brown fox jumps over the lazy dog again";
    const LINE_H: f32 = 16.0;

    /// A hero of the given width carrying one wrapping paragraph, opted into
    /// `content`. Narrow → many lines; wide → one line.
    fn para_route(hero_width: f32, content: TransitionContent) -> View {
        View::new()
            .style(Style::new().width(600.0).height(600.0).column())
            .child(
                View::new()
                    .transition_id("hero")
                    .transition_content(content)
                    .style(Style::new().width(hero_width).column())
                    .child(
                        View::new()
                            .text(PARA)
                            .font_size(12.0)
                            .line_height(LINE_H)
                            .wrap(),
                    ),
            )
    }

    /// Lays a paragraph tree out with the grid measurer and warms its cache.
    fn warm_text(tree: &mut super::super::view_tree::ViewTree) {
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("layout");
        let state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
    }

    /// The laid-out line count of the paragraph inside a fragment: its text run
    /// height over the line height. `0` if the run is absent.
    fn fragment_lines(fragment: &FrozenFragment) -> u32 {
        fragment
            .text
            .iter()
            .find(|t| t.text == PARA)
            .map(|t| (t.height / LINE_H).round() as u32)
            .unwrap_or(0)
    }

    /// Drives a narrow→wide paragraph morph to `progress` and returns the
    /// destination fragment's laid-out line count. Both endpoints opt into the
    /// given `content`.
    fn morph_lines_at(content: TransitionContent, progress: f32) -> u32 {
        let mut tree =
            super::super::view_tree::ViewTree::new(para_route(80.0, content)).expect("tree");
        warm_text(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        tree.set_root(para_route(560.0, content)).expect("rebuild");
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("layout");
        // Bind the cross-fade destination fragment from the warm cache (the
        // Relayout path ignores this and owns its fragment through reflow).
        let state = InteractionContext::new();
        let _ = tree.generate_clipped_scene_with_cache(&state, 1.0, &HashSet::new());
        tree.update_shared_transition(1.0 / 120.0);
        tree.set_shared_transition_progress(progress);
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("reflow layout");
        fragment_lines(
            &tree.shared_transition().expect("running").morphs[0]
                .to
                .fragment,
        )
    }

    #[test]
    fn relayout_destination_reflows_line_count_across_the_flight() {
        // The destination paragraph is one line at its own wide box and many
        // lines at the narrow origin box. Under Relayout the destination
        // fragment is re-laid-out at the interpolated box every frame, so its
        // line count falls monotonically as the box widens — the reflow.
        let start = morph_lines_at(TransitionContent::Relayout, 0.0);
        let mid = morph_lines_at(TransitionContent::Relayout, 0.5);
        let end = morph_lines_at(TransitionContent::Relayout, 1.0);

        assert!(
            start > mid && mid > end,
            "relaid line count must fall through the flight: {start} → {mid} → {end}"
        );
        assert!(
            start >= 4,
            "narrow origin box should wrap to several lines, got {start}"
        );
        assert_eq!(end, 1, "wide destination box should be a single line");
    }

    #[test]
    fn crossfade_destination_does_not_reflow() {
        // The control: identical content, but cross-faded. The destination
        // fragment is frozen once at its own single-line layout and only
        // rect-mapped — its stored line count never changes with progress, so
        // a card whose paragraph is three lines double-exposes against the
        // header's one line instead of reflowing between them.
        let start = morph_lines_at(TransitionContent::CrossFade, 0.0);
        let mid = morph_lines_at(TransitionContent::CrossFade, 0.5);
        let end = morph_lines_at(TransitionContent::CrossFade, 1.0);
        assert_eq!(
            (start, mid, end),
            (1, 1, 1),
            "a frozen destination fragment stays at its own layout at every progress"
        );
    }

    #[test]
    fn relayout_endpoint_reproduces_the_live_destination() {
        // Seamlessness: at progress 1 the relaid destination fragment equals
        // the destination laid out standalone — the hand-off is invisible.
        let end_lines = morph_lines_at(TransitionContent::Relayout, 1.0);
        let mut live =
            super::super::view_tree::ViewTree::new(para_route(560.0, TransitionContent::CrossFade))
                .expect("live");
        live.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("layout");
        let state = InteractionContext::new();
        let scene = live.generate_clipped_scene_uncached(&state, 1.0);
        let live_lines = scene
            .text
            .iter()
            .find(|t| t.text == PARA)
            .map(|t| (t.height / LINE_H).round() as u32)
            .expect("live paragraph");
        assert_eq!(
            end_lines, live_lines,
            "t=1 relaid fragment must match the live destination's line count"
        );
    }

    #[test]
    fn relayout_scratch_tree_does_not_leak_into_the_live_tree() {
        // Isolation: reflowing the scratch subtree must not touch the live
        // tree's scene cache generation for the hero — the scratch tree is a
        // separate ViewTree, so a reflow writes only to its own caches.
        let mut tree =
            super::super::view_tree::ViewTree::new(para_route(80.0, TransitionContent::Relayout))
                .expect("tree");
        warm_text(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        tree.set_root(para_route(560.0, TransitionContent::Relayout))
            .expect("rebuild");
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("layout");
        let before = tree.scene_cache_generation();
        for p in [0.25, 0.5, 0.75] {
            tree.set_shared_transition_progress(p);
            tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
                .expect("reflow");
        }
        assert_eq!(
            tree.scene_cache_generation(),
            before,
            "reflow must not write to the live tree's scene cache"
        );
    }

    #[test]
    fn mixed_opt_in_relays_the_destination_and_freezes_the_origin() {
        // `to` opts into relayout, `from` cross-fades: one relaid layer plus
        // one frozen layer in the sum. The destination reflows; the origin's
        // stored fragment keeps its own captured line count.
        let mut tree =
            super::super::view_tree::ViewTree::new(para_route(80.0, TransitionContent::CrossFade))
                .expect("tree");
        warm_text(&mut tree);
        tree.begin_shared_transition_interactive(Transition::SNAPPY);
        // Destination opts in; origin does not (the from-route above is
        // cross-fade).
        tree.set_root(para_route(560.0, TransitionContent::Relayout))
            .expect("rebuild");
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("layout");

        tree.set_shared_transition_progress(0.5);
        tree.compute_layout_with_text(600.0, 600.0, &mut GridMeasurer)
            .expect("reflow");
        let m = &tree.shared_transition().expect("running").morphs[0];
        assert_eq!(
            m.from_content,
            TransitionContent::CrossFade,
            "origin cross-fades"
        );
        assert_eq!(
            m.to_content,
            TransitionContent::Relayout,
            "destination relays out"
        );
        // The origin froze at its narrow-box layout (several lines); the
        // destination reflowed to the mid box (fewer lines than the origin,
        // more than its own wide single line).
        let from_lines = fragment_lines(&m.from.fragment);
        let to_lines = fragment_lines(&m.to.fragment);
        assert!(
            from_lines > to_lines && to_lines >= 1,
            "origin frozen at {from_lines} lines, destination reflowed to {to_lines}"
        );
    }

    #[test]
    fn morph_z_base_partitions_band_and_clamps_past_tenth_morph() {
        let sub_bands = (SHARED_ELEMENT_BAND_SPAN / MORPH_SPAN) as usize;
        assert_eq!(sub_bands, 10);
        for i in 0..sub_bands {
            let base = SharedElementTransition::morph_z_base(i);
            assert_eq!(base, SHARED_ELEMENT_Z + i as f32 * MORPH_SPAN);
            assert!(base + MORPH_SPAN <= SHARED_ELEMENT_Z + SHARED_ELEMENT_BAND_SPAN);
        }
        // Morphs past the tenth share the final sub-band, staying strictly below overlays (1000).
        let last_base = SHARED_ELEMENT_Z + (sub_bands - 1) as f32 * MORPH_SPAN;
        for i in sub_bands..(sub_bands + 5) {
            assert_eq!(SharedElementTransition::morph_z_base(i), last_base);
        }
    }
}
