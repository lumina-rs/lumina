//! Screen transitions: a transient cross-animation between two whole screens.
//!
//! A [`ScreenTransition`] animates from one full screen to another — the
//! Slide-over push where the incoming screen slides in over the trailing edge
//! while the outgoing screen parallaxes out beneath it, and its time-reverse for
//! pop. It is the primitive a navigation stack emits on a route change.
//!
//! # Why this isn't an overlay
//!
//! An [`OverlayLayer`](super::OverlayLayer) animates *one* tree by *one*
//! progress, always renders above the main content, and (for resolver-driven
//! layers) only animates on entry. A screen push needs *two* trees
//! cross-animating on *one* shared progress, sitting in a band *between* the
//! main content and the overlays, with a seamless hand-off so the incoming
//! screen becomes ordinary main-tree content once the animation settles. So a
//! screen transition is a *generalization* of the overlay compositor to two
//! trees and two transform roles — it reuses [`ViewTransition`]'s
//! interpolation math, [`Spring1D`], and the same per-element transform
//! application ([`LayerTransform`](super::LayerTransform)).
//!
//! # Lifecycle
//!
//! 1. Build the two screen [`ViewTree`]s and call
//!    [`ViewTree::begin_screen_transition`].
//! 2. Tick [`ViewTree::update_screen_transition`] each frame; it advances the
//!    shared spring and flips [`state`](ScreenTransition::state) to
//!    [`Completed`](TransitionState::Completed) once settled.
//! 3. The renderer composites both screens from the live progress.
//! 4. When the state is `Completed`, the consumer commits the destination as
//!    live main-tree content and calls
//!    [`ViewTree::clear_screen_transition`]. Because the incoming screen is at
//!    identity when `progress == 1`, the swap is pixel-seamless.
//!
//! Both `ViewTree`s exist only for the ~250 ms of the animation and are dropped
//! at `clear` — there is no perpetual offscreen cost.

use crate::api::{Transition, ViewTransition};
use crate::math::Spring1D;

use super::types::Rect;
use super::view_tree::ViewTree;

/// Z-depth band base for screen transitions.
///
/// Screen transitions composite **above** main content (whose z budget is
/// ~`0..100`, like any tree) and **below** the overlay band
/// (`OVERLAY_Z_OFFSET = 1000.0` in the renderer), so a modal opened during a
/// transition still composites on top of the sliding screens.
pub const SCREEN_TRANSITION_Z: f32 = 500.0;

/// Z-span allocated to each of the two screens within the band.
///
/// The on-top screen's base z is `SCREEN_TRANSITION_Z +
/// SCREEN_TRANSITION_LAYER_SPAN`, so its entire content composites above the
/// beneath screen's — the two screens overlap spatially during a slide, and the
/// front one must win everywhere.
///
/// This doubles as each screen's **internal z-index budget**: the two collectors
/// clamp every screen quad/text into `[base_z, base_z + SCREEN_TRANSITION_LAYER_SPAN)`
/// so a screen's content can never escape its own layer (which would tear it from
/// its layer's quads in the clipped path, or sort it over the other screen in the
/// flat path). A screen's own z budget is ~`0..100` (it is itself a main-tree-shaped
/// tree), so a screen would need cumulative `z_index` past this span — multiple
/// deeply-stacked elements — before clamping merges their relative order. The
/// two layers fill `[SCREEN_TRANSITION_Z, 900)`; the band above, `[900, 1000)`,
/// belongs to shared-element morphs
/// ([`SHARED_ELEMENT_Z`](super::shared_element::SHARED_ELEMENT_Z)), which must
/// clear both screens while staying below the overlay band at `1000`.
pub const SCREEN_TRANSITION_LAYER_SPAN: f32 = 200.0;

/// Epsilon below a layer's upper z bound that screen content is clamped to, so a
/// clamped value stays strictly inside `[base_z, base_z + SCREEN_TRANSITION_LAYER_SPAN)`
/// (and out of the next layer's / the overlay band).
const SCREEN_LAYER_Z_EPSILON: f32 = 0.01;

/// Hands out [`ScreenTransition::id`]s. Wrapping would take 2^64 transitions in
/// one process; at one per frame at 240 Hz that is longer than the age of the
/// universe.
static NEXT_TRANSITION_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn next_transition_id() -> u64 {
    NEXT_TRANSITION_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Which screen a tree represents in a transition.
///
/// The role drives both the screen's transform curve (via
/// [`ScreenTransitionStyle::away_state`]) and its progress sense (via
/// [`ScreenTransition::role_progress`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenRole {
    /// The screen being navigated *to* — it ends as the live content.
    Incoming,
    /// The screen being navigated *from* — it is dropped (push) or retained in
    /// history (pop) once the animation settles.
    Outgoing,
}

/// Direction of the navigation that triggered the transition.
///
/// Decides which screen renders on top and which screen gets the slide vs the
/// parallax curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection {
    /// A→B: B slides in on top, A parallaxes out beneath.
    Push,
    /// B→A: B slides out on top, A parallaxes back in beneath (the time-reverse
    /// of a push).
    Pop,
}

/// How the two screens animate.
///
/// Each variant maps `(role, direction, region width, trailing_sign)` to the
/// "away state" [`ViewTransition`] for that screen — the state at the screen's
/// own progress `0`, which [`ViewTransition::interpolate`] then animates to
/// identity at progress `1`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ScreenTransitionStyle {
    /// Slide-over: the on-top screen slides along the trailing edge; the screen
    /// beneath parallaxes by `parallax` of the region width toward the leading
    /// edge and dims by `dim`.
    Slide {
        /// Fraction of the region width the beneath screen shifts (0.30 ≈ iOS).
        parallax: f32,
        /// Opacity drop applied to the beneath screen (0.08 ≈ iOS).
        dim: f32,
    },
    /// Direction-agnostic cross-dissolve.
    Fade,
    /// Instant swap (reduced-motion / `NavTransition::None`): the transition
    /// begins already [`Completed`](TransitionState::Completed), so the next
    /// frame commits with no animation.
    None,
    /// Caller-supplied away-states per role — the escape hatch for fully custom
    /// slide/scale/fade curves. Each away-state reuses the same interpolation
    /// path as the built-in styles. (This is why the enum is `Clone`, not
    /// `Copy`: [`ViewTransition`] is `Clone`.)
    Custom {
        /// Away-state for the incoming screen (animates away → identity).
        incoming: ViewTransition,
        /// Away-state for the outgoing screen (animates identity → away).
        outgoing: ViewTransition,
    },
}

impl Default for ScreenTransitionStyle {
    fn default() -> Self {
        Self::slide()
    }
}

impl ScreenTransitionStyle {
    /// The default slide-over transition: 30% parallax, 8% dim on the beneath screen.
    pub fn slide() -> Self {
        Self::Slide {
            parallax: 0.30,
            dim: 0.08,
        }
    }

    /// Returns the away-state [`ViewTransition`] for `role`.
    ///
    /// The away-state is the transform at the screen's *own* progress `0`;
    /// `interpolate(role_progress)` animates it toward identity at progress `1`.
    /// `vw` is the region width (full viewport unless region-scoped);
    /// `trailing_sign` is `+1.0` in LTR, `-1.0` in RTL.
    ///
    /// For a push the incoming screen is on top and gets the slide-from-trailing
    /// curve while the outgoing screen beneath gets parallax + dim; a pop is the
    /// time-reverse with the roles' curves swapped. The progress *sense* (which
    /// way each screen travels over the shared timeline) lives in
    /// [`ScreenTransition::role_progress`], so this returns end-states only.
    pub fn away_state(
        &self,
        role: ScreenRole,
        dir: NavDirection,
        vw: f32,
        trailing_sign: f32,
    ) -> ViewTransition {
        use NavDirection::{Pop, Push};
        use ScreenRole::{Incoming, Outgoing};

        match (self, dir, role) {
            // The on-top screen slides along the trailing edge.
            (ScreenTransitionStyle::Slide { .. }, Push, Incoming)
            | (ScreenTransitionStyle::Slide { .. }, Pop, Outgoing) => {
                ViewTransition::offset(trailing_sign * vw, 0.0)
            }
            // The beneath screen parallaxes toward the leading edge and dims.
            (ScreenTransitionStyle::Slide { parallax, dim }, Push, Outgoing)
            | (ScreenTransitionStyle::Slide { parallax, dim }, Pop, Incoming) => ViewTransition {
                opacity: 1.0 - dim,
                scale: 1.0,
                scale_anchor: [0.5, 0.5],
                offset: [-trailing_sign * vw * parallax, 0.0],
            },
            (ScreenTransitionStyle::Fade, _, _) => ViewTransition::fade(),
            // Identity: instant swap, no transform.
            (ScreenTransitionStyle::None, _, _) => ViewTransition {
                opacity: 1.0,
                scale: 1.0,
                scale_anchor: [0.5, 0.5],
                offset: [0.0, 0.0],
            },
            (ScreenTransitionStyle::Custom { incoming, .. }, _, Incoming) => incoming.clone(),
            (ScreenTransitionStyle::Custom { outgoing, .. }, _, Outgoing) => outgoing.clone(),
        }
    }
}

/// A release fling faster than this — in progress-units/sec, i.e. full slide
/// widths (or dismiss distances) per second — is decisive: its direction alone
/// chooses complete vs cancel, overriding the position threshold. Only a slower
/// release falls back to position. Shared by [`ScreenTransition::release`] and
/// the overlay interactive-dismiss release so both gestures feel the same.
pub const FLING_DECISIVE: f32 = 1.0;

/// Default completion threshold for [`ScreenTransition::release`]: a slow
/// release past this progress completes, below it cancels. Used by
/// [`ViewTree::release_screen_transition`](super::ViewTree::release_screen_transition).
pub const DEFAULT_RELEASE_THRESHOLD: f32 = 0.5;

/// Whether a transition is still running or has settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionState {
    /// The shared spring is still advancing toward its target, or progress is
    /// pinned under a finger (interactive, pre-release).
    Running,
    /// Settled at `1.0`; the consumer should commit the destination and clear
    /// the transition.
    Completed,
    /// Settled at `0.0` after an interactive release chose cancel; the consumer
    /// must NOT commit — it drops the transition and keeps the origin screen
    /// live. Only interactive transitions can reach this state.
    Cancelled,
}

/// A transient cross-animation between two whole screens.
///
/// Lives in a single optional slot on [`ViewTree`]. Created via
/// [`ViewTree::begin_screen_transition`], ticked by
/// [`ViewTree::update_screen_transition`], composited above the main tree but
/// below overlays, and cleared by the consumer once
/// [`state`](Self::state) has settled — [`Completed`](TransitionState::Completed)
/// (commit the destination) or [`Cancelled`](TransitionState::Cancelled) (keep
/// the origin; interactive transitions only).
pub struct ScreenTransition {
    /// The screen being navigated away from.
    pub outgoing: ViewTree,
    /// The screen being navigated to (becomes live content on commit).
    pub incoming: ViewTree,
    /// How the two screens animate.
    pub style: ScreenTransitionStyle,
    /// The navigation direction.
    pub direction: NavDirection,
    /// `None` = full viewport. `Some(rect)` scopes the transition to a pane:
    /// slide distance is measured from `rect.width`, both screens are anchored
    /// at `(rect.x, rect.y)`, and compositing clips them to `rect`.
    pub region: Option<Rect>,
    /// Optional rounded clip `(rect, [tl, tr, br, bl])` in logical coordinates,
    /// evaluated via SDF during screen compositing alongside the rectangular
    /// [`region`](Self::region) scissor so pane-scoped transitions inside a
    /// rounded ancestor frame preserve its curved corners.
    pub region_rounded_clip: Option<(Rect, [f32; 4])>,
    /// `+1.0` in LTR, `-1.0` in RTL. Derived automatically from the resolved
    /// direction in [`ViewTree::begin_screen_transition`] unless explicitly
    /// overridden via [`trailing_sign`](Self::trailing_sign).
    pub trailing_sign: f32,
    /// Whether the caller explicitly set [`trailing_sign`](Self::trailing_sign)
    /// (suppresses automatic direction derivation in `begin_screen_transition`).
    trailing_sign_explicit: bool,
    /// The shared progress spring. A discrete transition targets `1.0` from
    /// construction; an interactive one is inert until
    /// [`release`](Self::release) picks `1.0` or `0.0`.
    spring: Spring1D,
    /// `true` between [`new_interactive`](Self::new_interactive) and
    /// [`release`](Self::release): the spring is inert and `progress` is driven
    /// by [`set_progress`](Self::set_progress); `tick` is a no-op while set.
    interactive_held: bool,
    /// Process-unique identity, so a replacement transition is never mistaken
    /// for the one it replaced. Paired with
    /// [`content_generation`](Self::content_generation) it answers "are these
    /// screens still the ones that were rendered?".
    id: u64,
    /// Bumped whenever something mutates a screen tree's content — today, the
    /// renderer's SVG resolve pass writing rasterized textures into their
    /// styles.
    ///
    /// A screen is otherwise static for the ~250 ms it exists: nothing ticks a
    /// screen tree's own animations ([`update_screen_transition`] advances only
    /// the shared spring), and the transient screens receive no pointer events.
    /// So this counter, not a per-frame diff, is what a consumer caching a
    /// screen's rendered pixels watches.
    ///
    /// [`update_screen_transition`]: super::ViewTree::update_screen_transition
    content_generation: u64,
    /// Mirror of `spring.current` for the renderer to read without touching the
    /// spring. In `[0, 1]` for a critically-damped `Transition` (SMOOTH/SNAPPY/…);
    /// an under-damped one (e.g. `Transition::BOUNCY`, damping `0.7`) may overshoot
    /// past `1.0` transiently, which simply carries the on-top screen a touch past
    /// identity before settling — the seamless-commit invariant still holds because
    /// `tick` only flips to `Completed` once the spring is at rest exactly at `1.0`.
    pub progress: f32,
    /// Whether the transition is still running or has settled.
    pub state: TransitionState,
}

impl std::fmt::Debug for ScreenTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenTransition")
            .field("style", &self.style)
            .field("direction", &self.direction)
            .field("region", &self.region)
            .field("region_rounded_clip", &self.region_rounded_clip)
            .field("trailing_sign", &self.trailing_sign)
            .field("progress", &self.progress)
            .field("state", &self.state)
            .field("interactive_held", &self.interactive_held)
            .field("outgoing", &"<ViewTree>")
            .field("incoming", &"<ViewTree>")
            .finish()
    }
}

impl ScreenTransition {
    /// Creates a screen transition between two already-laid-out screen trees.
    ///
    /// The shared spring is configured from `transition` and targets `1.0`. For
    /// [`ScreenTransitionStyle::None`] the transition begins already
    /// [`Completed`](TransitionState::Completed) at `progress = 1`, so the next
    /// frame commits with no animation.
    ///
    /// Defaults: full-viewport (`region = None`) and LTR (`trailing_sign =
    /// +1.0`). Use [`region`](Self::region) / [`trailing_sign`](Self::trailing_sign)
    /// to override.
    pub fn new(
        outgoing: ViewTree,
        incoming: ViewTree,
        style: ScreenTransitionStyle,
        direction: NavDirection,
        transition: Transition,
    ) -> Self {
        let mut spring = Spring1D::new(0.0).configure(transition);
        spring.set_target(1.0);

        let instant = matches!(style, ScreenTransitionStyle::None);
        if instant {
            spring.snap_to_target();
        }

        Self {
            outgoing,
            incoming,
            style,
            direction,
            region: None,
            region_rounded_clip: None,
            trailing_sign: 1.0,
            trailing_sign_explicit: false,
            progress: if instant { 1.0 } else { 0.0 },
            state: if instant {
                TransitionState::Completed
            } else {
                TransitionState::Running
            },
            spring,
            interactive_held: false,
            id: next_transition_id(),
            content_generation: 0,
        }
    }

    /// Creates a screen transition paused at `progress = 0` under direct drag
    /// control.
    ///
    /// The spring stays inert — `tick` is a no-op — until
    /// [`release`](Self::release) hands the gesture off to it; drive progress
    /// each pointer move with [`set_progress`](Self::set_progress). Unlike
    /// [`new`](Self::new) there is no instant-complete special case for
    /// [`ScreenTransitionStyle::None`]: an interactive transition must be able
    /// to cancel, so it resolves only through `release`. Pass
    /// [`Transition::INSTANT`] to make that resolution settle on the first tick
    /// (the reduced-motion path).
    ///
    /// Same defaults as `new`: full-viewport (`region = None`), LTR
    /// (`trailing_sign = +1.0`).
    pub fn new_interactive(
        outgoing: ViewTree,
        incoming: ViewTree,
        style: ScreenTransitionStyle,
        direction: NavDirection,
        transition: Transition,
    ) -> Self {
        Self {
            outgoing,
            incoming,
            style,
            direction,
            region: None,
            region_rounded_clip: None,
            trailing_sign: 1.0,
            trailing_sign_explicit: false,
            progress: 0.0,
            state: TransitionState::Running,
            spring: Spring1D::new(0.0).configure(transition),
            interactive_held: true,
            id: next_transition_id(),
            content_generation: 0,
        }
    }

    /// This transition's process-unique identity.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// How many times a screen tree's content has been mutated since this
    /// transition was created. See [`content_generation`](Self::content_generation).
    pub fn content_generation(&self) -> u64 {
        self.content_generation
    }

    /// Records that a screen tree's content changed, invalidating anything
    /// cached from its rendered pixels.
    pub fn mark_content_changed(&mut self) {
        self.content_generation += 1;
    }

    /// Drives progress directly from a drag, clamped to `[0, 1]`. The spring's
    /// position follows so a release springs from where the finger left it.
    /// No-op once released — the spring owns progress from then on.
    pub fn set_progress(&mut self, progress: f32) {
        if self.interactive_held {
            self.progress = progress.clamp(0.0, 1.0);
            self.spring.set_position(self.progress);
        }
    }

    /// Ends the drag, handing progress off to the spring.
    ///
    /// A decisive fling (`|velocity| > `[`FLING_DECISIVE`]) wins in its own
    /// direction — forward completes, backward cancels, regardless of position;
    /// only a slower release falls back to position vs `threshold`.
    /// (Position-or-velocity would complete a past-threshold drag flicked hard
    /// backward — the opposite of what the finger said.) `velocity` is in
    /// progress-units/sec: drag pixels per second divided by the slide width.
    /// No-op unless interactively held.
    pub fn release(&mut self, velocity: f32, threshold: f32) {
        if !self.interactive_held {
            return;
        }
        let complete = if velocity.abs() > FLING_DECISIVE {
            velocity > 0.0
        } else {
            self.progress >= threshold
        };
        self.spring.set_velocity(velocity);
        self.spring.set_target(if complete { 1.0 } else { 0.0 });
        self.interactive_held = false;
    }

    /// Clips the transition to a sub-region (builder).
    pub fn region(mut self, region: Rect) -> Self {
        self.region = Some(region);
        self
    }

    /// Applies an SDF rounded clip `(rect, [tl, tr, br, bl])` in logical
    /// coordinates when compositing the transition screens (builder).
    pub fn region_rounded_clip(mut self, rect: Rect, corner_radii: [f32; 4]) -> Self {
        self.region_rounded_clip = Some((rect, corner_radii));
        self
    }

    /// Sets the trailing-edge sign: `+1.0` for LTR (default), `-1.0` for RTL
    /// (builder). Overrides automatic derivation from the tree's resolved
    /// direction in [`ViewTree::begin_screen_transition`].
    pub fn trailing_sign(mut self, sign: f32) -> Self {
        self.trailing_sign = sign;
        self.trailing_sign_explicit = true;
        self
    }

    /// Returns `true` if [`trailing_sign`](Self::trailing_sign) was set
    /// explicitly by the caller.
    pub(crate) fn has_explicit_trailing_sign(&self) -> bool {
        self.trailing_sign_explicit
    }

    /// The screen's own progress for `role`.
    ///
    /// The incoming screen travels away → identity as the shared progress goes
    /// `0 → 1` (so it uses `progress` directly); the outgoing screen travels
    /// identity → away (so it uses `1 - progress`). This holds for both push and
    /// pop — the direction only changes *which* away-state each role gets, not
    /// the sense in which it travels.
    pub fn role_progress(&self, role: ScreenRole) -> f32 {
        match role {
            ScreenRole::Incoming => self.progress,
            ScreenRole::Outgoing => 1.0 - self.progress,
        }
    }

    /// The screen tree for `role`.
    pub fn tree_for(&self, role: ScreenRole) -> &ViewTree {
        match role {
            ScreenRole::Incoming => &self.incoming,
            ScreenRole::Outgoing => &self.outgoing,
        }
    }

    /// The two screens in back-to-front draw order, each paired with its base z
    /// within the screen-transition band.
    ///
    /// Push puts the incoming screen on top; pop puts the outgoing screen on
    /// top. The front screen's base z is offset by
    /// [`SCREEN_TRANSITION_LAYER_SPAN`] so its whole content composites above the
    /// screen beneath it.
    pub fn draw_order(&self) -> [(ScreenRole, f32); 2] {
        let (back, front) = match self.direction {
            NavDirection::Push => (ScreenRole::Outgoing, ScreenRole::Incoming),
            NavDirection::Pop => (ScreenRole::Incoming, ScreenRole::Outgoing),
        };
        [
            (back, SCREEN_TRANSITION_Z),
            (front, SCREEN_TRANSITION_Z + SCREEN_TRANSITION_LAYER_SPAN),
        ]
    }

    /// The region width used to size the slide, or the viewport width when
    /// full-viewport.
    pub fn slide_width(&self, viewport: (f32, f32)) -> f32 {
        self.region.map(|r| r.width).unwrap_or(viewport.0)
    }

    /// Where the `role` screen is painted this frame: its away-state
    /// interpolated at the role's progress, scaling about the away-state's
    /// anchor on the screen's laid-out bounds, at base z `base_z`.
    ///
    /// Every consumer that places a screen reads it from here, so the flat
    /// and clipped render paths and the painted-region walk agree on where a
    /// screen is.
    pub fn layer_transform(
        &self,
        role: ScreenRole,
        base_z: f32,
        viewport: (f32, f32),
    ) -> super::layer_transform::LayerTransform {
        use super::layer_transform::LayerTransform;

        let away = self.style.away_state(
            role,
            self.direction,
            self.slide_width(viewport),
            self.trailing_sign,
        );
        let (opacity, scale, offset_x, offset_y) = away.interpolate(self.role_progress(role));
        let bounds = self.tree_for(role).cached_bounds().unwrap_or_else(|| {
            self.region
                .map(|r| Rect::new(0.0, 0.0, r.width, r.height))
                .unwrap_or_else(|| Rect::new(0.0, 0.0, viewport.0, viewport.1))
        });
        let (origin_x, origin_y) = self.region.map_or((0.0, 0.0), |r| (r.x, r.y));
        LayerTransform {
            scale: LayerTransform::uniform_scale(scale),
            anchor: [
                bounds.x + bounds.width * away.scale_anchor[0],
                bounds.y + bounds.height * away.scale_anchor[1],
            ],
            offset: [origin_x + offset_x, origin_y + offset_y],
            opacity,
            z_offset: base_z,
        }
    }

    /// Whether the transition has settled at `1.0` and is awaiting commit +
    /// clear.
    pub fn is_completed(&self) -> bool {
        self.state == TransitionState::Completed
    }

    /// Whether an interactive release settled at cancel — the consumer drops
    /// the transition without committing.
    pub fn is_cancelled(&self) -> bool {
        self.state == TransitionState::Cancelled
    }

    /// Whether the transition has settled either way
    /// ([`Completed`](TransitionState::Completed) or
    /// [`Cancelled`](TransitionState::Cancelled)).
    pub fn is_settled(&self) -> bool {
        self.state != TransitionState::Running
    }

    /// Advances the shared spring by `dt`, mirroring it into `progress` and,
    /// once settled, flipping `state` to
    /// [`Completed`](TransitionState::Completed) (rested at `1.0`) or
    /// [`Cancelled`](TransitionState::Cancelled) (rested at `0.0` after an
    /// interactive cancel). Returns `true` while still animating. A no-op while
    /// interactively held — the finger owns progress until
    /// [`release`](Self::release).
    ///
    /// Called by [`ViewTree::update_screen_transition`]; not public on its own
    /// because the slot lives on the tree.
    pub(super) fn tick(&mut self, dt: f32) -> bool {
        if self.interactive_held || self.state != TransitionState::Running {
            return false;
        }
        let animating = self.spring.update(dt);
        self.progress = self.spring.current;
        if !animating {
            self.state = if self.spring.target >= 0.5 {
                TransitionState::Completed
            } else {
                TransitionState::Cancelled
            };
        }
        animating
    }
}

/// How an [`OverlayResolver`](super::OverlayResolver) wants the in-flight screen
/// transition advanced this frame.
///
/// Returned from
/// [`resolve_screen_transition`](super::OverlayResolver::resolve_screen_transition),
/// which is called once per layout. The default resolver returns
/// [`Clear`](Self::Clear), so existing resolvers opt out for free.
#[non_exhaustive]
pub enum ScreenTransitionResolution {
    /// Install a new transition (replacing any in-flight one — see
    /// [`ViewTree::begin_screen_transition`]). Boxed because a transition owns
    /// two whole `ViewTree`s.
    Begin(Box<ScreenTransition>),
    /// Set the interactive transition's progress to this value this frame (the
    /// finger moved). Applied via [`ScreenTransition::set_progress`]; the
    /// resolver returns this because it cannot mutate the tree itself.
    Drive(f32),
    /// End the interactive drag with this release velocity (progress-units/sec).
    /// Applied via [`ScreenTransition::release`] with
    /// [`DEFAULT_RELEASE_THRESHOLD`].
    Release(f32),
    /// Leave the in-flight transition untouched (spring and trees preserved); no
    /// per-frame rebuild of both screens.
    Keep,
    /// Remove the transition slot (the default — no transitions).
    Clear,
}

impl std::fmt::Debug for ScreenTransitionResolution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Begin(t) => f.debug_tuple("Begin").field(t).finish(),
            Self::Drive(p) => f.debug_tuple("Drive").field(p).finish(),
            Self::Release(v) => f.debug_tuple("Release").field(v).finish(),
            Self::Keep => f.write_str("Keep"),
            Self::Clear => f.write_str("Clear"),
        }
    }
}

/// Collects the composited render data for both screens of a transition.
///
/// Generates each screen's quads and text, applies that screen's
/// [`LayerTransform`](super::LayerTransform) (derived from the away-state and
/// role progress), and returns the combined, depth-banded data in back-to-front
/// order.
///
/// `animated` selects animated vs static render data for the screen trees,
/// mirroring the overlay paths' `animated` flag.
pub fn collect_screen_transition_render_data(
    transition: &ScreenTransition,
    state: &super::InteractionContext,
    viewport: (f32, f32),
    animated: bool,
) -> (Vec<crate::api::Quad>, Vec<super::types::PositionedText>) {
    let mut quads = Vec::new();
    let mut text = Vec::new();

    for (role, base_z) in transition.draw_order() {
        let xform = transition.layer_transform(role, base_z, viewport);

        // Fully transparent screen contributes nothing.
        if xform.opacity < 0.001 {
            continue;
        }

        let screen = transition.tree_for(role);
        let (screen_quads, screen_text) = if animated {
            screen.generate_animated_render_data(state)
        } else {
            screen.generate_render_data()
        };

        // Clamp content into this layer's z-band so a screen's own z-index can
        // never lift it over the other screen (the flat path sorts by z; the
        // clipped path routes text by z-band).
        let z_ceiling = base_z + SCREEN_TRANSITION_LAYER_SPAN - SCREEN_LAYER_Z_EPSILON;
        for mut quad in screen_quads {
            xform.apply_quad(&mut quad);
            quad.position[2] = quad.position[2].min(z_ceiling);
            quads.push(quad);
        }
        for mut t in screen_text {
            xform.apply_text(&mut t);
            t.z_index = t.z_index.min(z_ceiling);
            text.push(t);
        }
    }

    (quads, text)
}

/// One screen's clipped content, in the screen's own coordinate space, paired
/// with the transform that places it on screen.
///
/// Splitting the two is what lets a screen be rendered *once* into its own
/// target and composited many times: the content is what a snapshot captures,
/// the transform is what moves every frame. A consumer that has no target to
/// render into folds the transform back into the content with
/// [`apply_to_content`](Self::apply_to_content).
#[non_exhaustive]
pub struct ScreenLayerRenderData {
    /// Which screen this is — back = 0, front = 1, matching
    /// [`ClippedQuadGroup::screen_layer`](super::ClippedQuadGroup::screen_layer).
    pub layer: u8,
    /// Whether this screen is the one being navigated to or from.
    pub role: ScreenRole,
    /// The screen's clipped quad groups, untransformed and already tagged with
    /// [`layer`](Self::layer).
    pub groups: Vec<super::types::ClippedQuadGroup>,
    /// The screen's text, untransformed.
    pub text: Vec<super::types::PositionedText>,
    /// Where this screen's image goes, how much it is scaled, and how
    /// transparent it is this frame.
    pub transform: super::layer_transform::LayerTransform,
    /// The screen's laid-out extent — what an offscreen target for it covers.
    pub bounds: Rect,
    /// Optional spatial clip in window logical pixels `[x, y, w, h]`, set when
    /// the transition is scoped to a sub-region of the viewport.
    pub clip_rect: Option<[f32; 4]>,
    /// Optional rounded SDF clip `(rect, [tl, tr, br, bl])` in window logical
    /// pixels, set when a pane-scoped transition sits inside a rounded frame.
    pub clip_rounded: Option<([f32; 4], [f32; 4])>,
    /// Whether this screen looks the same on every frame it exists for, so a
    /// consumer may render it once and reuse the image.
    ///
    /// False when the screen carries a [`ContinuousAnimation`] — a rotation,
    /// pulse or breathe, which advances with the clock rather than with a tree
    /// rebuild — or shows a foreign texture, which its producer redraws without
    /// one; reusing an image would freeze either. Everything *else* about
    /// a screen is static for the ~250 ms it exists: nothing ticks a screen
    /// tree's own springs, and the transient screens receive no pointer events.
    ///
    /// [`ContinuousAnimation`]: crate::api::ContinuousAnimation
    pub content_is_static: bool,
}

impl ScreenLayerRenderData {
    /// Bakes the transform into the content, reproducing what a screen looked
    /// like before screens had targets of their own.
    ///
    /// Two things are lost by doing it this way, which is why it is not the
    /// preferred path. Opacity multiplies each primitive's alpha separately, so
    /// overlapping translucent content darkens twice instead of fading as one
    /// image. And every primitive lands in the shared scene, so a backdrop-blur
    /// surface inside the screen samples whatever is beneath the screen rather
    /// than the screen's own content.
    pub fn apply_to_content(
        mut self,
    ) -> (
        Vec<super::types::ClippedQuadGroup>,
        Vec<super::types::PositionedText>,
    ) {
        // Content is clamped into this layer's z-band (see
        // SCREEN_TRANSITION_LAYER_SPAN): a screen's own z-index must not lift it
        // over the other screen, and text must stay inside the band the
        // compositor partitions each screen's phase by.
        let z_ceiling =
            self.transform.z_offset + SCREEN_TRANSITION_LAYER_SPAN - SCREEN_LAYER_Z_EPSILON;
        for group in &mut self.groups {
            self.transform.apply_group(group);
            if let Some(clip) = self.clip_rect {
                group.clip_rect = Some(super::view_tree_render::intersect_clip_rects(
                    group.clip_rect,
                    clip,
                ));
            }
            for quad in &mut group.quads {
                quad.position[2] = quad.position[2].min(z_ceiling);
            }
            group.prelowered.clear();
        }
        for t in &mut self.text {
            self.transform.apply_text(t);
            t.z_index = t.z_index.min(z_ceiling);
        }
        (self.groups, self.text)
    }
}

/// Collects each screen's clipped content and the transform that places it.
///
/// The clipped-path analog of [`collect_screen_transition_render_data`]: it
/// generates each screen's *clipped* groups (preserving overflow clipping within
/// a screen) and tags each group with its
/// [`screen_layer`](super::ClippedQuadGroup::screen_layer) (back = 0, front = 1)
/// so the compositor renders the two screens in dedicated phases between the
/// main phase and the overlays.
///
/// Layers come back in back-to-front order. A screen whose interpolated opacity
/// has reached zero contributes nothing and is omitted entirely.
pub fn collect_screen_transition_layers(
    transition: &ScreenTransition,
    state: &super::InteractionContext,
    viewport: (f32, f32),
) -> Vec<ScreenLayerRenderData> {
    let mut layers = Vec::new();

    for (layer_idx, (role, base_z)) in transition.draw_order().into_iter().enumerate() {
        let transform = transition.layer_transform(role, base_z, viewport);

        // Fully transparent screen contributes nothing.
        if transform.opacity < 0.001 {
            continue;
        }

        let screen = transition.tree_for(role);
        // One walk produces the screen's clipped quads and text. Screen trees are
        // borrowed immutably from the transition, so this uses the uncached scene
        // path (which also excludes them from scroll content-layer caching).
        let scene = screen.generate_clipped_scene_uncached(state, 1.0);
        let mut groups = scene.quad_groups;

        let bounds = screen.cached_bounds().unwrap_or_else(|| {
            transition
                .region
                .map(|r| Rect::new(0.0, 0.0, r.width, r.height))
                .unwrap_or_else(|| Rect::new(0.0, 0.0, viewport.0, viewport.1))
        });
        let clip_rect = transition.region.map(|r| [r.x, r.y, r.width, r.height]);
        let clip_rounded = transition
            .region_rounded_clip
            .map(|(r, radii)| ([r.x, r.y, r.width, r.height], radii));

        let layer = layer_idx as u8;
        for group in &mut groups {
            group.screen_layer = Some(layer);
        }
        let mut text = scene.text;
        for t in &mut text {
            t.screen_layer = Some(layer);
        }

        layers.push(ScreenLayerRenderData {
            layer,
            role,
            groups,
            text,
            transform,
            bounds,
            clip_rect,
            clip_rounded,
            content_is_static: !screen.has_continuous_animations()
                && !screen.has_foreign_textures()
                && !state.has_active_style_transition_in(screen),
        });
    }

    layers
}

/// Collects both screens as clipped quad groups with their transforms already
/// baked in — the pre-target compositing path.
///
/// Returns the groups in back-to-front order plus the composited text (z-banded
/// so the compositor routes each screen's text into its own phase). See
/// [`ScreenLayerRenderData::apply_to_content`] for what baking costs.
pub fn collect_screen_transition_clipped(
    transition: &ScreenTransition,
    state: &super::InteractionContext,
    viewport: (f32, f32),
) -> (
    Vec<super::types::ClippedQuadGroup>,
    Vec<super::types::PositionedText>,
) {
    let mut groups = Vec::new();
    let mut text = Vec::new();
    for layer in collect_screen_transition_layers(transition, state, viewport) {
        let (layer_groups, layer_text) = layer.apply_to_content();
        groups.extend(layer_groups);
        text.extend(layer_text);
    }
    (groups, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::View;

    const VW: f32 = 800.0;

    fn screen() -> ViewTree {
        ViewTree::new(View::new()).expect("tree")
    }

    fn slide() -> ScreenTransitionStyle {
        ScreenTransitionStyle::slide()
    }

    // ---- away_state geometry -------------------------------------------------

    #[test]
    fn push_incoming_slides_from_trailing_to_identity() {
        let away = slide().away_state(ScreenRole::Incoming, NavDirection::Push, VW, 1.0);
        // away-state at the screen's own progress 0: offset by +full width.
        assert_eq!(away.interpolate(0.0), (1.0, 1.0, VW, 0.0));
        // identity at progress 1.
        assert_eq!(away.interpolate(1.0), (1.0, 1.0, 0.0, 0.0));
    }

    #[test]
    fn push_outgoing_parallaxes_and_dims() {
        let away = slide().away_state(ScreenRole::Outgoing, NavDirection::Push, VW, 1.0);
        // Away-state (own progress 0): shifted toward the leading edge, dimmed.
        let (op0, sc0, ox0, _) = away.interpolate(0.0);
        assert!(
            (op0 - 0.92).abs() < 1e-6,
            "dim 0.08 → opacity 0.92, got {op0}"
        );
        assert_eq!(sc0, 1.0);
        assert!((ox0 - (-0.30 * VW)).abs() < 1e-4, "parallax 30%, got {ox0}");
        // Identity at own progress 1.
        assert_eq!(away.interpolate(1.0), (1.0, 1.0, 0.0, 0.0));
    }

    #[test]
    fn pop_swaps_which_screen_slides() {
        // On pop the *outgoing* screen gets the slide curve, the *incoming* the
        // parallax curve — the mirror image of push.
        let out = slide().away_state(ScreenRole::Outgoing, NavDirection::Pop, VW, 1.0);
        assert_eq!(out.interpolate(0.0), (1.0, 1.0, VW, 0.0));

        let inc = slide().away_state(ScreenRole::Incoming, NavDirection::Pop, VW, 1.0);
        let (op, _, ox, _) = inc.interpolate(0.0);
        assert!((op - 0.92).abs() < 1e-6);
        assert!((ox - (-0.30 * VW)).abs() < 1e-4);
    }

    #[test]
    fn rtl_flips_the_slide_sign() {
        let ltr = slide().away_state(ScreenRole::Incoming, NavDirection::Push, VW, 1.0);
        let rtl = slide().away_state(ScreenRole::Incoming, NavDirection::Push, VW, -1.0);
        assert_eq!(ltr.offset[0], VW);
        assert_eq!(rtl.offset[0], -VW);
        // Beneath-screen parallax also flips.
        let out_ltr = slide().away_state(ScreenRole::Outgoing, NavDirection::Push, VW, 1.0);
        let out_rtl = slide().away_state(ScreenRole::Outgoing, NavDirection::Push, VW, -1.0);
        assert_eq!(out_ltr.offset[0], -0.30 * VW);
        assert_eq!(out_rtl.offset[0], 0.30 * VW);
    }

    #[test]
    fn fade_is_opacity_only() {
        for (role, dir) in [
            (ScreenRole::Incoming, NavDirection::Push),
            (ScreenRole::Outgoing, NavDirection::Pop),
        ] {
            let away = ScreenTransitionStyle::Fade.away_state(role, dir, VW, 1.0);
            assert_eq!(away.offset, [0.0, 0.0]);
            assert_eq!(away.scale, 1.0);
            assert_eq!(away.opacity, 0.0);
        }
    }

    #[test]
    fn none_is_identity() {
        let away = ScreenTransitionStyle::None.away_state(
            ScreenRole::Incoming,
            NavDirection::Push,
            VW,
            1.0,
        );
        assert!(away.is_identity());
    }

    #[test]
    fn custom_passes_through_per_role() {
        let inc = ViewTransition::scale_and_fade(0.8);
        let out = ViewTransition::offset(10.0, 20.0);
        let style = ScreenTransitionStyle::Custom {
            incoming: inc.clone(),
            outgoing: out.clone(),
        };
        assert_eq!(
            style.away_state(ScreenRole::Incoming, NavDirection::Push, VW, 1.0),
            inc
        );
        assert_eq!(
            style.away_state(ScreenRole::Outgoing, NavDirection::Push, VW, 1.0),
            out
        );
    }

    // ---- role_progress -------------------------------------------------------

    #[test]
    fn role_progress_is_role_based() {
        let t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        // At rest (progress 0): incoming hasn't entered, outgoing fully present.
        assert_eq!(t.role_progress(ScreenRole::Incoming), 0.0);
        assert_eq!(t.role_progress(ScreenRole::Outgoing), 1.0);
    }

    #[test]
    fn role_progress_at_midpoint() {
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Pop,
            Transition::SMOOTH,
        );
        t.progress = 0.5;
        assert_eq!(t.role_progress(ScreenRole::Incoming), 0.5);
        assert_eq!(t.role_progress(ScreenRole::Outgoing), 0.5);
    }

    #[test]
    fn incoming_lands_at_identity_when_complete() {
        // The seamless-commit invariant: at progress 1 the incoming screen is at
        // identity, so swapping it for live content is pixel-seamless.
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        t.progress = 1.0;
        let away = t
            .style
            .away_state(ScreenRole::Incoming, t.direction, VW, t.trailing_sign);
        let p = t.role_progress(ScreenRole::Incoming);
        assert_eq!(away.interpolate(p), (1.0, 1.0, 0.0, 0.0));
    }

    // ---- draw order / z-band -------------------------------------------------

    #[test]
    fn push_draws_incoming_on_top() {
        let t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        let [(back, back_z), (front, front_z)] = t.draw_order();
        assert_eq!(back, ScreenRole::Outgoing);
        assert_eq!(front, ScreenRole::Incoming);
        assert_eq!(back_z, SCREEN_TRANSITION_Z);
        assert_eq!(front_z, SCREEN_TRANSITION_Z + SCREEN_TRANSITION_LAYER_SPAN);
        assert!(front_z > back_z);
    }

    #[test]
    fn pop_draws_outgoing_on_top() {
        let t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Pop,
            Transition::SMOOTH,
        );
        let [(back, _), (front, _)] = t.draw_order();
        assert_eq!(back, ScreenRole::Incoming);
        assert_eq!(front, ScreenRole::Outgoing);
    }

    #[test]
    fn clamp_bands_are_contiguous_and_below_overlays() {
        // Each screen's content is clamped into [base, base + SPAN). The two
        // bands must be contiguous (back's top == front's base, so the front
        // screen's whole band sits above the back's), the front band's top
        // must meet the shared-element band (flying heroes clear both
        // screens), and the shared band's top must meet the overlay band at
        // 1000 — guaranteeing correct layering regardless of a screen's or a
        // morph's internal z-index.
        use super::super::shared_element::{SHARED_ELEMENT_BAND_SPAN, SHARED_ELEMENT_Z};
        const OVERLAY_Z: f32 = 1000.0;
        let back_base = SCREEN_TRANSITION_Z;
        let front_base = SCREEN_TRANSITION_Z + SCREEN_TRANSITION_LAYER_SPAN;
        let front_top = front_base + SCREEN_TRANSITION_LAYER_SPAN;
        assert!(back_base > 100.0, "band must sit above typical main-tree z");
        assert_eq!(
            back_base + SCREEN_TRANSITION_LAYER_SPAN,
            front_base,
            "back band top must meet front band base (contiguous, non-overlapping)"
        );
        assert_eq!(
            front_top, SHARED_ELEMENT_Z,
            "front screen band top must meet the shared-element band base"
        );
        assert_eq!(
            SHARED_ELEMENT_Z + SHARED_ELEMENT_BAND_SPAN,
            OVERLAY_Z,
            "shared-element band top must meet the overlay band"
        );
    }

    // ---- spring lifecycle ----------------------------------------------------

    #[test]
    fn tick_advances_progress_and_completes() {
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        );
        assert_eq!(t.state, TransitionState::Running);
        assert_eq!(t.progress, 0.0);

        let mut animating = true;
        let mut frames = 0;
        while animating && frames < 600 {
            animating = t.tick(1.0 / 60.0);
            assert!(t.progress >= 0.0 && t.progress <= 1.0 + 1e-3);
            frames += 1;
        }
        assert!(!animating, "spring should settle");
        assert_eq!(t.state, TransitionState::Completed);
        assert!((t.progress - 1.0).abs() < 1e-3);
        // Further ticks are inert.
        assert!(!t.tick(1.0 / 60.0));
    }

    #[test]
    fn none_style_begins_completed() {
        let t = ScreenTransition::new(
            screen(),
            screen(),
            ScreenTransitionStyle::None,
            NavDirection::Push,
            Transition::SMOOTH,
        );
        assert_eq!(t.state, TransitionState::Completed);
        assert_eq!(t.progress, 1.0);
    }

    #[test]
    fn builders_set_region_and_sign() {
        let r = Rect::new(10.0, 20.0, 300.0, 400.0);
        let t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        )
        .region(r)
        .trailing_sign(-1.0);
        assert_eq!(t.region, Some(r));
        assert_eq!(t.trailing_sign, -1.0);
        assert_eq!(
            t.slide_width((VW, 600.0)),
            300.0,
            "region width drives the slide"
        );
    }

    #[test]
    fn full_viewport_slide_width_is_viewport() {
        let t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        assert_eq!(t.slide_width((VW, 600.0)), VW);
    }

    // ---- interactive lifecycle -----------------------------------------------

    fn interactive() -> ScreenTransition {
        ScreenTransition::new_interactive(
            screen(),
            screen(),
            slide(),
            NavDirection::Pop,
            Transition::SNAPPY,
        )
    }

    fn settle(t: &mut ScreenTransition) {
        let mut frames = 0;
        while t.tick(1.0 / 60.0) {
            frames += 1;
            assert!(frames < 600, "spring must settle");
        }
    }

    #[test]
    fn interactive_hold_pins_progress_and_tick_is_inert() {
        let mut t = interactive();
        assert_eq!(t.state, TransitionState::Running);
        assert!(!t.is_settled());

        t.set_progress(0.4);
        assert_eq!(t.progress, 0.4);
        for _ in 0..10 {
            assert!(!t.tick(1.0 / 60.0), "tick must be inert while held");
        }
        assert_eq!(t.progress, 0.4, "tick must not move a held transition");
        assert_eq!(t.state, TransitionState::Running);

        t.set_progress(1.5);
        assert_eq!(t.progress, 1.0, "progress clamps to [0, 1]");
        t.set_progress(-0.5);
        assert_eq!(t.progress, 0.0);
    }

    #[test]
    fn slow_release_past_threshold_completes() {
        let mut t = interactive();
        t.set_progress(0.7);
        t.release(0.0, 0.5);
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Completed);
        assert!((t.progress - 1.0).abs() < 1e-3);
        assert!(t.is_completed() && t.is_settled() && !t.is_cancelled());
    }

    #[test]
    fn slow_release_below_threshold_cancels() {
        let mut t = interactive();
        t.set_progress(0.3);
        t.release(0.0, 0.5);
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Cancelled);
        assert!(t.progress.abs() < 1e-3);
        assert!(t.is_cancelled() && t.is_settled() && !t.is_completed());
    }

    #[test]
    fn forward_fling_completes_a_short_drag() {
        let mut t = interactive();
        t.set_progress(0.15);
        t.release(FLING_DECISIVE * 2.0, 0.5);
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Completed);
    }

    #[test]
    fn backward_fling_cancels_a_long_drag() {
        let mut t = interactive();
        t.set_progress(0.85);
        t.release(-FLING_DECISIVE * 2.0, 0.5);
        settle(&mut t);
        assert_eq!(
            t.state,
            TransitionState::Cancelled,
            "a decisive backward fling must override position"
        );
    }

    #[test]
    fn set_progress_after_release_is_ignored() {
        let mut t = interactive();
        t.set_progress(0.7);
        t.release(0.0, 0.5);
        t.set_progress(0.1);
        assert_eq!(t.progress, 0.7, "the spring owns progress after release");
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Completed);
    }

    #[test]
    fn release_is_idempotent() {
        let mut t = interactive();
        t.set_progress(0.7);
        t.release(0.0, 0.5);
        // A second release (e.g. a duplicate End event) must not re-decide.
        t.release(-FLING_DECISIVE * 2.0, 0.5);
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Completed);
    }

    #[test]
    fn instant_transition_release_settles_in_one_tick() {
        // The reduced-motion path: Transition::INSTANT snaps on the first tick.
        let mut t = ScreenTransition::new_interactive(
            screen(),
            screen(),
            slide(),
            NavDirection::Pop,
            Transition::INSTANT,
        );
        t.set_progress(0.3);
        t.release(0.0, 0.5);
        assert!(!t.tick(1.0 / 60.0));
        assert_eq!(t.state, TransitionState::Cancelled);
        assert_eq!(t.progress, 0.0);
    }

    #[test]
    fn discrete_transition_never_cancels() {
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SNAPPY,
        );
        // Interactive entry points are no-ops on a discrete transition.
        t.set_progress(0.2);
        assert_eq!(
            t.progress, 0.0,
            "set_progress must not touch a discrete transition"
        );
        t.release(-FLING_DECISIVE * 2.0, 0.5);
        settle(&mut t);
        assert_eq!(t.state, TransitionState::Completed);
    }

    /// A screen tree laid out at `VW`×600, so the collector has real bounds.
    fn laid_out(view: View) -> ViewTree {
        let mut tree = ViewTree::new(view).expect("tree");
        tree.compute_layout(VW, 600.0).expect("layout");
        tree
    }

    fn layers_of(t: &ScreenTransition) -> Vec<ScreenLayerRenderData> {
        collect_screen_transition_layers(t, &crate::layout::InteractionContext::new(), (VW, 600.0))
    }

    /// The assumption the whole snapshot cache rests on: an ordinary screen
    /// looks the same on every frame it exists for.
    #[test]
    fn an_ordinary_screen_reports_static_content() {
        let t = ScreenTransition::new(
            laid_out(View::new()),
            laid_out(View::new()),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        assert!(
            layers_of(&t).iter().all(|l| l.content_is_static),
            "nothing ticks a screen tree's own animations, so a plain screen \
             is reusable"
        );
    }

    /// A screen carrying a rotation advances with the clock, so reusing one
    /// rendered image would freeze it mid-spin.
    #[test]
    fn a_screen_with_a_continuous_animation_reports_non_static_content() {
        use crate::api::ContinuousAnimation;

        let spinner = View::new()
            .with_style(|s| s.width(40.0).height(40.0))
            .animate(ContinuousAnimation::Rotate(1.0));
        let t = ScreenTransition::new(
            laid_out(View::new()),
            laid_out(View::new().child(spinner)),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );

        let layers = layers_of(&t);
        let incoming = layers
            .iter()
            .find(|l| l.role == ScreenRole::Incoming)
            .expect("incoming screen composites");
        let outgoing = layers
            .iter()
            .find(|l| l.role == ScreenRole::Outgoing)
            .expect("outgoing screen composites");

        assert!(
            !incoming.content_is_static,
            "the spinning screen must re-render every frame"
        );
        assert!(
            outgoing.content_is_static,
            "one animated screen must not cost the other its reuse"
        );
    }

    /// A foreign texture's producer redraws it every frame without a rebuild,
    /// so a screen showing one is never served from a snapshot.
    #[test]
    fn a_screen_showing_a_foreign_texture_reports_non_static_content() {
        let viewport = View::new()
            .foreign_texture(crate::api::ForeignTextureId(1))
            .with_style(|s| s.width(40.0).height(40.0));
        let t = ScreenTransition::new(
            laid_out(View::new().child(viewport)),
            laid_out(View::new()),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );

        let layers = layers_of(&t);
        let outgoing = layers
            .iter()
            .find(|l| l.role == ScreenRole::Outgoing)
            .expect("outgoing screen composites");
        assert!(
            !outgoing.content_is_static,
            "a snapshot would freeze the foreign content mid-transition"
        );
    }

    /// A `Relayout` hero reflows its subtree at the interpolated box every
    /// frame — but into a *scratch* tree cloned from the endpoint, not into the
    /// screen the endpoint lives in. So the screen itself stays static and its
    /// rendered image stays reusable.
    ///
    /// This is the one place the snapshot cache's staticness claim meets
    /// something that genuinely re-lays-out per frame, so it is asserted rather
    /// than argued from reading the code. The collector returns untransformed
    /// content, so the slide's own motion cannot mask a mutation.
    #[test]
    fn a_relayout_hero_does_not_mutate_the_screen_it_flew_from() {
        use crate::api::{Color, TransitionContent};

        let hero = |size: f32| {
            View::new()
                .with_style(move |s| s.width(size).height(size).background(Color::RED))
                .transition_id("hero")
                .transition_content(TransitionContent::Relayout)
        };
        let geometry = |t: &ScreenTransition| -> Vec<(u8, [f32; 3], [f32; 2])> {
            layers_of(t)
                .iter()
                .flat_map(|l| {
                    l.groups
                        .iter()
                        .flat_map(|g| &g.quads)
                        .map(move |q| (l.layer, q.position, q.size))
                })
                .collect()
        };

        // The heroes are suppressed in their screens while the morph flies, so
        // each screen also carries ordinary content — otherwise there would be
        // nothing left to compare and the test would pass vacuously.
        let screen_with = |size: f32, page: Color| {
            View::new()
                .with_style(move |s| {
                    s.width_percent(100.0)
                        .height_percent(100.0)
                        .column()
                        .background(page)
                })
                .child(hero(size))
                .child(View::new().with_style(|s| {
                    s.width(120.0)
                        .height(40.0)
                        .background(Color::srgb(0.2, 0.6, 0.9))
                }))
        };

        let mut tree = ViewTree::new(View::new()).expect("host tree");
        tree.compute_layout(VW, 600.0).expect("layout");
        tree.begin_screen_transition(ScreenTransition::new(
            laid_out(screen_with(80.0, Color::srgb(0.1, 0.1, 0.12))),
            laid_out(screen_with(200.0, Color::srgb(0.1, 0.2, 0.15))),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        ));
        assert_eq!(
            tree.shared_transition().map(|t| t.morphs.len()),
            Some(1),
            "the tagged heroes must match, or this test proves nothing"
        );

        let before = geometry(tree.screen_transition().expect("running"));
        assert!(!before.is_empty(), "the screens must contribute quads");

        // Five ticks of the morph, each running the endpoint refresh.
        for _ in 0..5 {
            tree.update_screen_transition(1.0 / 60.0);
            tree.update_shared_transition(1.0 / 60.0);
        }

        assert_eq!(
            geometry(tree.screen_transition().expect("running")),
            before,
            "a Relayout endpoint reflows a scratch clone; the screen tree it \
             was cloned from must be untouched, or a cached screen image would \
             go stale without anything marking it so"
        );
    }

    /// Identity is per transition, so a replacement can never be served the
    /// screens it interrupted.
    #[test]
    fn each_transition_gets_a_distinct_id() {
        let a = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        let b = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        assert_ne!(a.id(), b.id());
        assert_eq!(a.content_generation(), 0, "a fresh transition starts at 0");
    }

    /// The generation is what an SVG resolve bumps to invalidate a cached
    /// screen image.
    #[test]
    fn marking_content_changed_advances_the_generation() {
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        let id = t.id();
        t.mark_content_changed();
        assert_eq!(t.content_generation(), 1);
        t.mark_content_changed();
        assert_eq!(t.content_generation(), 2);
        assert_eq!(t.id(), id, "identity is stable across content changes");
    }

    #[test]
    fn region_anchors_transform_and_sets_clip_rect() {
        let region = Rect::new(200.0, 80.0, 320.0, 500.0);
        let filled = || {
            let mut tree = ViewTree::new(
                View::new().style(
                    crate::api::Style::new()
                        .fill()
                        .background(crate::api::Color::WHITE),
                ),
            )
            .expect("tree");
            tree.compute_layout(region.width, region.height).unwrap();
            tree
        };
        let outgoing = filled();
        let incoming = filled();

        let mut t = ScreenTransition::new(
            outgoing,
            incoming,
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        )
        .region(region);
        t.progress = 0.5;

        let layers = collect_screen_transition_layers(
            &t,
            &crate::layout::InteractionContext::new(),
            (1200.0, 800.0),
        );
        assert_eq!(layers.len(), 2);
        for layer in &layers {
            assert_eq!(layer.clip_rect, Some([200.0, 80.0, 320.0, 500.0]));
            assert_eq!(layer.bounds, Rect::new(0.0, 0.0, 320.0, 500.0));
        }

        // Incoming at progress 0.5 slides from +region.width toward 0, anchored at region.x.
        let incoming_layer = layers
            .iter()
            .find(|l| l.role == ScreenRole::Incoming)
            .expect("incoming layer");
        let dest = incoming_layer
            .transform
            .apply_rect([0.0, 0.0, 320.0, 500.0]);
        assert!((dest[0] - (200.0 + 160.0)).abs() < 0.01, "dest={dest:?}");
        assert!((dest[1] - 80.0).abs() < 0.01, "dest={dest:?}");

        // Outgoing at progress 0.5 parallaxes -0.30 * 320 * 0.5 = -48 px from region.x.
        let outgoing_layer = layers
            .iter()
            .find(|l| l.role == ScreenRole::Outgoing)
            .expect("outgoing layer");
        let out_dest = outgoing_layer
            .transform
            .apply_rect([0.0, 0.0, 320.0, 500.0]);
        assert!(
            (out_dest[0] - (200.0 - 48.0)).abs() < 0.01,
            "out_dest={out_dest:?}"
        );

        // Pre-target apply_to_content intersects group clip rects with region.
        let (groups, _) = collect_screen_transition_clipped(
            &t,
            &crate::layout::InteractionContext::new(),
            (1200.0, 800.0),
        );
        assert!(!groups.is_empty());
        for g in &groups {
            assert_eq!(g.clip_rect, Some([200.0, 80.0, 320.0, 500.0]));
        }
    }

    #[test]
    fn screen_layer_with_active_style_transition_is_not_static() {
        let mut state = crate::layout::InteractionContext::new();
        let make_tree = |color: crate::api::Color| {
            let mut tree = ViewTree::new(
                View::new()
                    .key("chip-1")
                    .style(
                        crate::api::Style::new()
                            .width(80.0)
                            .height(32.0)
                            .background(color),
                    )
                    .animate_style_changes(),
            )
            .expect("tree");
            tree.compute_layout(200.0, 100.0).unwrap();
            tree
        };

        let first = make_tree(crate::api::Color::rgb(30, 30, 35));
        state.init_animations_from_tree(&first, Transition::SMOOTH);

        // Reusing the same key with a new color starts a BaseStyleTransition.
        let second = make_tree(crate::api::Color::rgb(20, 120, 250));
        state.init_animations_from_tree(&second, Transition::SMOOTH);
        assert!(state.has_active_style_transition_in(&second));

        let mut t = ScreenTransition::new(
            screen(),
            second,
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        );
        t.progress = 0.5;
        let layers = collect_screen_transition_layers(&t, &state, (200.0, 100.0));
        let incoming = layers
            .iter()
            .find(|l| l.role == ScreenRole::Incoming)
            .expect("incoming layer");
        assert!(
            !incoming.content_is_static,
            "an active style transition must prevent freezing the screen layer at t=0"
        );
    }

    #[test]
    fn layout_frame_purges_retired_screen_transition_keys_from_interaction_context() {
        struct NoText;
        impl crate::layout::TextMeasurer for NoText {
            fn measure_text(
                &mut self,
                _: &str,
                _: f32,
                _: f32,
                _: Option<f32>,
                _: Option<u16>,
                _: Option<&str>,
            ) -> (f32, f32) {
                (40.0, 14.0)
            }
        }

        let mut host = ViewTree::new(View::new().key("host-root")).expect("host");
        let mut state = crate::layout::InteractionContext::new();
        let mut measurer = NoText;

        let make_snapshot = |key: &'static str, color: crate::api::Color| {
            let mut tree = ViewTree::new(
                View::new()
                    .key(key)
                    .style(
                        crate::api::Style::new()
                            .width(80.0)
                            .height(32.0)
                            .background(color),
                    )
                    .animate_style_changes(),
            )
            .expect("snapshot");
            tree.compute_layout(200.0, 100.0).unwrap();
            tree
        };

        let outgoing = make_snapshot("snap-out", crate::api::Color::rgb(20, 20, 24));
        let incoming = make_snapshot("snap-in", crate::api::Color::rgb(20, 120, 250));
        host.begin_screen_transition(ScreenTransition::new(
            outgoing,
            incoming,
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        ));
        state.set_selected("snap-in", true);
        if let Some(st) = host.screen_transition() {
            state.init_animations_from_tree(&st.outgoing, Transition::SMOOTH);
            state.init_animations_from_tree(&st.incoming, Transition::SMOOTH);
        }

        // Clearing the screen transition retires its keys; the next layout_frame
        // must purge them so a later reuse never cross-fades from stale state.
        let _ = host.clear_screen_transition();
        state
            .layout_frame(&mut host, 200.0, 100.0, 0.016, &mut measurer)
            .unwrap();
        assert!(!state.is_selected("snap-in"));

        let reused = make_snapshot("snap-in", crate::api::Color::rgb(240, 60, 60));
        state.init_animations_from_tree(&reused, Transition::SMOOTH);
        assert!(
            !state.has_active_style_transition_in(&reused),
            "retired snapshot key must start at rest without blending from the old transition"
        );
    }

    #[test]
    fn rounded_clip_for_view_insets_ancestor_border_and_propagates_to_screen_layer() {
        let pane = View::new().key("route-pane").style(
            crate::api::Style::new()
                .width(300.0)
                .height(200.0)
                .overflow(crate::api::Overflow::Hidden),
        );
        let sidebar = View::new().style(crate::api::Style::new().width(100.0).height(200.0));
        let frame = View::new()
            .style(
                crate::api::Style::new()
                    .row()
                    .width(402.0)
                    .height(202.0)
                    .corner_radius(crate::api::Radius::Px(10.0))
                    .border(1.0, crate::api::Color::WHITE)
                    .overflow(crate::api::Overflow::Hidden),
            )
            .child(sidebar)
            .child(pane);
        let root = View::new()
            .style(
                crate::api::Style::new()
                    .width(600.0)
                    .height(400.0)
                    .padding_left(crate::api::Space::Px(50.0))
                    .padding_top(crate::api::Space::Px(40.0)),
            )
            .child(frame);
        let mut tree = ViewTree::new(root).expect("tree");
        tree.compute_layout(600.0, 400.0).unwrap();

        let pane_id = tree.find_view_by_key("route-pane").expect("pane id");
        let (clip_rect, radii) = tree
            .rounded_clip_for_view(pane_id)
            .expect("rounded ancestor clip");
        assert_eq!(clip_rect, Rect::new(51.0, 41.0, 400.0, 200.0));
        assert_eq!(radii, [9.0, 9.0, 9.0, 9.0]);

        let pane_bounds = tree.get_bounds(pane_id).expect("pane bounds");
        let mut t = ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        )
        .region(pane_bounds)
        .region_rounded_clip(clip_rect, radii);
        t.progress = 0.5;
        let layers = collect_screen_transition_layers(
            &t,
            &crate::layout::InteractionContext::new(),
            (600.0, 400.0),
        );
        assert_eq!(layers.len(), 2);
        for layer in &layers {
            assert_eq!(
                layer.clip_rounded,
                Some(([51.0, 41.0, 400.0, 200.0], [9.0; 4]))
            );
        }
    }

    #[test]
    fn begin_screen_transition_and_set_scale_factor_propagate_scale_to_screen_trees() {
        let mut host = ViewTree::new(View::new()).expect("host");
        host.set_scale_factor(2.0);
        host.begin_screen_transition(ScreenTransition::new(
            screen(),
            screen(),
            slide(),
            NavDirection::Push,
            Transition::SMOOTH,
        ));
        let st = host.screen_transition().expect("transition");
        assert_eq!(st.outgoing.scale_factor(), 2.0);
        assert_eq!(st.incoming.scale_factor(), 2.0);

        host.set_scale_factor(1.5);
        let st = host.screen_transition().expect("transition");
        assert_eq!(st.outgoing.scale_factor(), 1.5);
        assert_eq!(st.incoming.scale_factor(), 1.5);
    }
}
