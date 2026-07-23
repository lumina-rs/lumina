# Screen Transition Primitive (NavigationStack SlidePush)

> **Status:** **IMPLEMENTED** — Phases 1 & 2 (engine primitive + resolver hook,
> both render paths) shipped in lumina; Phase 3 (lumina-ui wiring) shipped in
> lumina-ui (see its `docs/NAVIGATION_PLAN.md` → "Animated transitions (as
> built)"). Phase 4 (refinements: spatial region clip, reversible interruption,
> interactive swipe) pending. See [Implementation status](#implementation-status)
> for what shipped and how it diverged from this plan.
>
> **Problem:** lumina-ui is adding `NavigationStack<R>` (see lumina-ui
> `docs/NAVIGATION_PLAN.md`). Its default `NavTransition::SlidePush` — the
> iOS-style push where the *incoming* screen slides in over the trailing edge
> while the *outgoing* screen parallaxes out beneath it, then becomes the live
> content — **cannot be expressed with today's overlay animation model.** That
> model animates a *single* tree by a *single* progress, always renders above
> the main content, and (for resolver-driven layers) supports entry animation
> only. A push needs *two* trees cross-animating on one shared progress, with a
> seamless hand-off so the incoming screen becomes ordinary main-tree content
> when the animation settles.
>
> **Solution:** Add a `ScreenTransition` primitive to lumina: a transient,
> two-tree, spring-driven cross-animation with an explicit completion state.
> It reuses the existing independent-tree render path, the `OverlayTransition`
> interpolation math, `Spring1D`, and the per-frame animation tick — it is a
> *generalization* of the overlay compositor to two trees and two transform
> roles, not a parallel system.

---

## Implementation status

Phases 1 (primitive) and 2 (resolver hook) are implemented in lumina and tested
on **both** render paths. The design below is accurate; this section records what
shipped and where reality diverged from the original plan.

### What shipped

| Area | Where |
|------|-------|
| `ScreenTransition`, `ScreenRole`, `NavDirection`, `ScreenTransitionStyle`, `TransitionState`, `away_state`/`role_progress`/`draw_order`/spring lifecycle, the two `collect_*` render-data functions | `src/layout/screen_transition.rs` |
| `LayerTransform` (the per-element transform helper — the plan's `push_transformed_*`); the three overlay render sites refactored onto it | `src/layout/layer_transform.rs` |
| `ViewTree` slot + `begin_screen_transition` / `screen_transition` / `update_screen_transition` / `clear_screen_transition` | `src/layout/view_tree.rs` |
| `OverlayResolver::resolve_screen_transition` (default `Clear`) + `ScreenTransitionResolution`, wired into `compute_layout_with_text` | `src/layout/overlay.rs`, `view_tree.rs` |
| Flat-path compositing + headless mirror | `renderer.rs::render_overlays`, `headless.rs::render_view_tree_with_screen_transition` |
| Clipped-path compositing (see delta below) | `renderer.rs::render_overlay_groups`, `headless.rs::render_clipped_view_tree`, `compositor.rs::render_clipped_quads` |

Verification: 30 unit tests (geometry, `role_progress`, draw-order/z-band, spring
lifecycle, ViewTree slot, resolver Begin/Keep/Clear) + 11 GPU goldens across both
paths (push/pop midpoints, endpoint seamlessness, incoming-occludes-outgoing-text
on each path, and a high-z-index regression). Full lib suite green, no regressions.

### Deltas from this plan

- **The clipped path needed compositor phasing, not just z-sort.** This plan's
  render pseudocode points at `render_overlays` (the flat, non-clipped path),
  which interleaves quads and text by z-index — so per-screen z-banding gives
  correct occlusion there for free. But the modern `animated_clipped_view_tree`
  path renders in *explicit phases with no depth buffer*; two overlapping screens
  in one phase would let the beneath screen's text bleed over the on-top screen.
  So `ClippedQuadGroup` gained a `screen_layer: Option<u8>` marker and
  `render_clipped_quads` now renders dedicated screen-transition phases *between*
  the main phase and the overlay phases (gated on an active transition, so the
  no-transition case is byte-for-byte unchanged).
- **`role_progress` is purely role-based.** `Incoming → progress`,
  `Outgoing → 1 - progress`, for **both** push and pop. The plan's "Note on Pop"
  only mentioned the outgoing-on-pop sign; in fact direction only changes which
  away-state each role gets and the z-order, not the progress sense.
- **`None`-style `away_state` is a true identity.** The plan wrote
  `OverlayTransition::default()` for `None`, but that has `opacity = 0` (fade-in),
  not identity — the implementation returns an explicit identity transition.
- **Per-screen internal-z budget + clamp.** The plan's "+1.0 z nudge" between the
  two screens is insufficient: two whole trees each carry an internal z range, so
  each screen gets a full z-band (`SCREEN_TRANSITION_LAYER_SPAN`, now `250`, the
  full `[500, 1000)` band split in two). Screen content is clamped into its band
  so a screen's own (ancestor-accumulated) `z_index` can never lift content across
  screens — found and fixed in adversarial review.
- **Flat overlay path consistency fix.** Extracting `LayerTransform` and routing
  the flat overlay path through `apply_text` means flat-path overlay text now
  transforms its `clip_bounds` (the clipped paths always did); a latent
  inconsistency, fixed in passing.

---

## Problem Statement

### What NavigationStack needs

`NavigationStack<R>` renders the top of a route stack as the live main-tree
content. On a route change it must animate between two whole screens:

| Operation | Incoming screen | Outgoing screen | After settle |
|-----------|-----------------|-----------------|--------------|
| **Push** A→B | B slides in from the trailing edge, **on top** | A parallaxes ~30% toward the leading edge, dims slightly, **beneath** | B is the live content; A retained in history |
| **Pop** B→A | A parallaxes back from the leading edge, **beneath** | B slides out to the trailing edge, **on top** | A is the live content; B dropped |
| **Fade** | new fades in | old fades out | new is live |

Two invariants fall out of this table:

1. **Both screens are visible simultaneously** during the animation, each with
   its **own** transform derived from **one shared** progress `p ∈ [0,1]`.
2. **The on-top screen flips with direction** — incoming is on top for a push,
   outgoing is on top for a pop. Parallax + dim apply to whichever is beneath.

And one lifecycle requirement:

3. **Seamless commit.** When `p` reaches its terminal value the transient
   screen is dropped and the destination becomes ordinary main-tree content,
   with no flash and no perpetual offscreen cost.

### Why the overlay model can't do this

The overlay system (`src/layout/overlay.rs`, `src/layout/view_tree.rs`,
`src/backend/renderer.rs`) is close — it already renders independent trees with
spring-driven transforms — but three properties block screen transitions:

| Property | Overlay model (verified) | Screen transition needs |
|----------|--------------------------|--------------------------|
| **Trees per progress** | One tree, one `animation_progress` per layer (`OverlayLayer`, `renderer.rs:2482-2488`) | Two trees driven by one shared progress, each with a distinct transform curve |
| **Z placement** | Always **above** main content, `OVERLAY_Z_OFFSET·(i+1)` (`renderer.rs:2480-2483`) | A band that can sit **over** the main tree but **under** overlays, with the two screens ordered by direction |
| **Exit animation** | Resolver-driven layers are **removed instantly** when undeclared (`view_tree.rs:1147-1149`); `is_closing` only fires for *manually* closed overlays (`close_overlay`, `view_tree.rs:2871`) | Both screens animate, then the incoming is *committed* (not removed) as live content |

There is also no main-tree path: in-tree views animate only the fixed
interaction springs — hover / focused / selected / pressed / disabled / value
(`src/layout/animation.rs`, `ViewAnimationState`). There is **no** general
enter/exit or app-driven position animation for ordinary content, and no
existing screen/page-transition type anywhere in lumina. The overlay layer is
the *only* primitive with a controllable position+opacity animation and a
lifecycle — and it is shaped for a single on-top, entry-only layer.

A workaround that coerces overlays into a push (declare the incoming as a
top layer, detect settle via `tree.overlays()`, then swap main content and let
the layer get instantly removed) was prototyped on paper and rejected: it
renders the incoming screen *twice* across the hand-off frame, relies on the
instant-removal being invisible-because-identical, and mutates navigation state
from inside the resolver during layout. Per lumina-ui's "name the missing
primitive, don't hack around it" rule, the right move is a first-class
transition.

---

## What we build on (no new animation machinery)

Everything below already exists and is reused verbatim:

- **`OverlayTransition`** (`src/layout/overlay.rs:185-342`) — `{ opacity, scale,
  scale_anchor, offset }` describing the "away" state at `progress = 0`, with
  `interpolate(progress) -> (opacity, scale, offset_x, offset_y)`. The screen
  transition produces *two* of these per frame (one per role) from one progress.
- **The transform application** (`src/backend/renderer.rs:2545-2601`) —
  scale-around-anchor, then offset, then opacity, applied per-quad and per-text.
  Reused unchanged, run twice (once per screen tree). Headless parity already
  lives at `src/backend/headless.rs:1112`.
- **`Spring1D`** (`src/math/spring.rs`) and **`Transition`** presets
  (`src/api/transition.rs` — `SNAPPY`/`SMOOTH`/`BOUNCY`, stiffness/damping).
  One `Spring1D` per transition drives the shared progress.
- **The per-frame tick** (`ViewTree::update_overlay_animations`,
  `view_tree.rs:2513`, called from the app runner at `app.rs:1562` with
  `animations_active |= …`). The transition tick slots in beside it so redraws
  keep flowing while `is_animating`.
- **`RenderTransform`** (`src/layout/types.rs:257`) — per-tree offset/scale/
  opacity/pivot already used to position overlay trees. Available for the static
  per-screen placement if needed.
- **The resolver lifecycle** (`OverlayResolver`, `view_tree.rs:1136-1158`) — the
  same discover-during-layout hook lumina-ui uses for modals/sheets is extended
  with one optional method, rather than introducing a second discovery pass.

The new code is a data type, a tiny tick, a render arm, and one resolver hook —
not a new subsystem.

---

## Design

### The type

```rust
// src/layout/screen_transition.rs  (new module)

/// Which screen a tree represents in a transition. Drives its transform curve
/// and its z-order relative to the other screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenRole { Incoming, Outgoing }

/// Direction of the navigation that triggered the transition.
/// Decides which screen renders on top and the sign of the slide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavDirection { Push, Pop }

/// How the two screens animate. Each variant maps (role, direction, region
/// width, trailing_sign) -> the away-state OverlayTransition for that screen,
/// which `interpolate(progress)` then animates per frame.
#[derive(Debug, Clone, PartialEq)]
pub enum ScreenTransitionStyle {
    /// iOS-style: on-top screen slides along the trailing edge; the screen
    /// beneath parallaxes by `parallax` of the viewport and dims by `dim`.
    Slide { parallax: f32, dim: f32 },   // defaults: parallax 0.30, dim 0.08
    /// Direction-agnostic cross-dissolve.
    Fade,
    /// Instant swap (reduced-motion / NavTransition::None). progress jumps to 1.
    None,
    /// Caller-supplied away-states per role — the escape hatch behind lumina-ui's
    /// `NavTransition::Custom`. Each role's away-state is an `OverlayTransition`,
    /// so fully custom slide/scale/fade curves reuse the same interpolation path.
    /// (This is why the enum is `Clone`, not `Copy`: `OverlayTransition` is `Clone`.)
    Custom { incoming: OverlayTransition, outgoing: OverlayTransition },
}

/// A transient cross-animation between two whole screens.
///
/// Lives in a single optional slot on `ViewTree`. Created by
/// `begin_screen_transition`, ticked by `update_screen_transition`, rendered
/// above the main tree but below overlays, and cleared by the consumer once
/// `state == Completed`.
pub struct ScreenTransition {
    pub outgoing: ViewTree,
    pub incoming: ViewTree,
    pub style: ScreenTransitionStyle,
    pub direction: NavDirection,
    /// `None` = full viewport. `Some(rect)` clips the transition to a sub-region
    /// (a NavigationStack nested inside a pane). Phase 4.
    pub region: Option<Rect>,
    /// +1.0 in LTR, -1.0 in RTL. Supplied by the caller at `begin` — lumina has
    /// no tree-wide layout direction yet (see Edge cases / RTL).
    pub trailing_sign: f32,
    spring: Spring1D,         // shared progress, target 1.0
    pub progress: f32,        // mirror of spring.current, for the renderer
    pub state: TransitionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionState { Running, Completed }
```

`ScreenTransitionStyle` is the only place the push/pop curves live:

```rust
impl ScreenTransitionStyle {
    /// Returns the "away-state" OverlayTransition for `role`, so the existing
    /// `interpolate(progress)` produces the per-frame transform. `vw` is the
    /// region width; `trailing_sign` is +1.0 in LTR, -1.0 in RTL.
    fn away_state(self, role: ScreenRole, dir: NavDirection, vw: f32,
                  trailing_sign: f32) -> OverlayTransition {
        use ScreenRole::*; use NavDirection::*;
        match (self, dir, role) {
            // PUSH: incoming on top, slides from trailing edge -> identity.
            (Slide{..}, Push, Incoming) =>
                OverlayTransition::offset(trailing_sign * vw, 0.0),
            // PUSH: outgoing beneath, parallaxes toward leading edge + dims.
            (Slide{parallax, dim}, Push, Outgoing) =>
                OverlayTransition { opacity: 1.0 - dim,
                    offset: [-trailing_sign * vw * parallax, 0.0], ..Default::default() },
            // POP is the time-reverse: outgoing on top slides out to trailing,
            // incoming beneath parallaxes back from the leading edge.
            (Slide{..}, Pop, Outgoing) =>
                OverlayTransition::offset(trailing_sign * vw, 0.0), // see note
            (Slide{parallax, dim}, Pop, Incoming) =>
                OverlayTransition { opacity: 1.0 - dim,
                    offset: [-trailing_sign * vw * parallax, 0.0], ..Default::default() },
            (Fade, _, _)        => OverlayTransition::fade(),
            (None, _, _)        => OverlayTransition::default(), // identity
            // Custom: caller pre-baked the away-state per role (absolute offsets;
            // a closure form taking vw/trailing_sign is a possible extension).
            (Custom { incoming, .. }, _, Incoming) => incoming,
            (Custom { outgoing, .. }, _, Outgoing) => outgoing,
        }
    }
}
```

> **Note on Pop.** For Pop the on-top (outgoing) screen must travel from
> identity *out* to the trailing edge as progress goes 0→1, which is the
> opposite sense of an "away state at progress 0." Two equivalent encodings:
> (a) keep progress 0→1 and have the renderer pick `1 - progress` for the
> outgoing-on-pop role, or (b) model Pop as the same spring run with the roles'
> away-states swapped. The implementation picks (a) — a single `role_progress()`
> helper — so there is exactly one spring and one timeline. The plan's pseudocode
> shows the conceptual end-states; `role_progress` is where the sign lives.

### Z-order

A dedicated band between main content and overlays, split into one full-width
sub-band per screen:

```rust
const SCREEN_TRANSITION_Z: f32 = 500.0;            // main tree is ~0..100
const SCREEN_TRANSITION_LAYER_SPAN: f32 = 250.0;   // per-screen z budget
// renderer.rs OVERLAY_Z_OFFSET = 1000.0 stays above, so a modal opened
// during a transition still composites on top. Two layers × 250 fills the
// whole [500, 1000) band.
```

Within the band, the two screens are ordered by direction: **Push → incoming
above outgoing; Pop → outgoing above incoming.** Each screen gets a full
`SCREEN_TRANSITION_LAYER_SPAN` sub-band (back at `SCREEN_TRANSITION_Z`, front at
`SCREEN_TRANSITION_Z + SPAN`), not a `+1.0` nudge — a screen carries a whole
internal z range, so the on-top screen's *entire* content must clear the beneath
screen's. Content is clamped into its sub-band so a screen's internal `z_index`
can't lift it across the boundary. (As-built; this plan originally proposed a
`+1.0` nudge — see [Implementation status](#implementation-status).)

### ViewTree integration

```rust
impl ViewTree {
    /// Starts a screen transition. Replaces any in-flight one (see Interruption).
    pub fn begin_screen_transition(&mut self, t: ScreenTransition);

    /// Read-only access for the renderer and the resolver-driven commit check.
    pub fn screen_transition(&self) -> Option<&ScreenTransition>;

    /// Ticks the shared spring. Sets state = Completed when settled.
    /// Returns true while animating (drives redraw, mirrors
    /// update_overlay_animations' return contract).
    pub fn update_screen_transition(&mut self, dt: f32) -> bool;

    /// Clears the slot. The consumer calls this after observing Completed and
    /// committing the destination as live main-tree content.
    pub fn clear_screen_transition(&mut self) -> Option<ScreenTransition>;
}
```

`begin_screen_transition` stores the slot with `spring = Spring1D::new(0.0)`
configured from the chosen `Transition` preset and `set_target(1.0)`. For
`ScreenTransitionStyle::None`, `state` is set to `Completed` immediately so the
very next frame commits with no animation (reduced-motion / instant tab swap).

The two `ViewTree`s are **snapshots**: the outgoing one is frozen (it is
leaving; its signals will not be re-read), and the incoming one is rendered from
the same build pass and then becomes live on commit. This matches the
NAVIGATION_PLAN.md promise of "no perpetual offscreen cost" — both trees exist
only for the ~250 ms of the animation and are dropped at `clear`.

### Render integration

In the overlay render method (`renderer.rs` ~2470, and the headless mirror at
`headless.rs:1112`), before the overlay loop, add a screen-transition arm:

```text
if let Some(st) = tree.screen_transition() {
    let vw = st.region.map(|r| r.width).unwrap_or(viewport.0);  // region or viewport
    for (role, base_z) in st.draw_order() {           // direction-ordered
        let p     = st.role_progress(role);           // handles Pop sign
        let xform = st.style.away_state(role, st.direction, vw, st.trailing_sign);
        let (op, scale, ox, oy) = xform.interpolate(p);
        if op < 0.001 { continue; }
        let screen = st.tree_for(role);
        // EXACT same per-quad/per-text application as the overlay path
        // (renderer.rs:2545-2601), with base_z = SCREEN_TRANSITION_Z + nudge,
        // clipped to st.region.unwrap_or(full_viewport).
        push_transformed_quads(screen, op, scale, ox, oy, base_z, st.region);
        push_transformed_text(screen, op, scale, ox, oy, base_z, st.region);
    }
}
```

The transform application is *literally the existing overlay code* refactored
into a `push_transformed_*` helper and called twice. This is the bulk of the
reuse and keeps renderer/headless parity automatic (one helper, two call sites
in each backend).

> **As-built.** The helper shipped as `LayerTransform`
> (`src/layout/layer_transform.rs`) with `apply_quad`/`apply_text`/`apply_clip`,
> and the per-role collection lives in
> `collect_screen_transition_render_data` (flat) and
> `collect_screen_transition_clipped` (clipped) rather than inline in the render
> methods. The pseudocode above is the **flat** path; the **clipped** path
> additionally tags each screen's groups with a `screen_layer` marker and the
> compositor renders them in dedicated phases (it has no depth buffer to
> z-interleave) — see [Implementation status](#implementation-status). Region
> *spatial* clipping is deferred to Phase 4; today both paths render
> full-viewport and `region` only sizes the slide.

During a transition, NavigationStack renders an empty placeholder in the main
tree for its region (full-viewport nav → an empty root child), so the screens
are drawn solely by the transition layer; surrounding app chrome (a nav stack
nested in a pane) keeps rendering from the main tree, and the transition is
clipped to `region`.

### Animation + redraw

One line in the app runner beside the overlay tick (`app.rs:1562`):

```rust
animations_active |= tree.update_overlay_animations(dt);
animations_active |= tree.update_screen_transition(dt);   // NEW
```

`animations_active` already gates the redraw / `ControlFlow::WaitUntil` loop, so
a running transition keeps frames flowing with zero further plumbing.

### Completion + commit (the hand-off)

This is the property the overlay model lacks, and the reason the type carries an
explicit `state`. Recommended integration — **extend the resolver**, so screen
transitions ride the one discovery mechanism lumina-ui already drives:

```rust
// src/layout/overlay.rs — additive, default-None (non-breaking).
pub trait OverlayResolver {
    // ...existing resolve() / handle_backdrop_click() / set_hovered() ...

    /// Discover or advance a screen transition. Called each frame during
    /// compute_layout, after resolve(). Returning Begin installs a new
    /// transition; Keep leaves the in-flight one untouched (spring preserved);
    /// Clear removes it. Default: Clear (no transitions).
    fn resolve_screen_transition(
        &self, tree: &ViewTree, measurer: &mut dyn TextMeasurer,
        viewport: (f32, f32),
    ) -> ScreenTransitionResolution { ScreenTransitionResolution::Clear }
}

pub enum ScreenTransitionResolution {
    Begin(ScreenTransition),
    Keep,
    Clear,
}
```

Flow for a push (lumina-ui side detailed in NAVIGATION_PLAN.md §3):

1. `NavPath::push(B)` sets the stack to `[A, B]` and records a pending
   transition `{from: A, to: B, dir: Push}` in NavigationStack's state.
2. Next layout, `resolve_screen_transition` sees a pending transition and no
   live one → returns `Begin(ScreenTransition { incoming: build(B),
   outgoing: build(A), Push, … })`. `ViewTree` installs it; the spring starts.
3. Subsequent frames: a transition is live and not done → returns `Keep`
   (the existing trees and spring are untouched; no per-frame rebuild of both
   full screens). The renderer animates from the preserved spring.
4. When `tree.screen_transition().state == Completed`, the resolver flips the
   registration's completion `Signal` and returns `Clear`. NavigationStack — whose
   `nav` already holds `B` on top — rebuilds the main tree to render `B` as live
   content, and the slot is gone. Because incoming is at identity at `p = 1`,
   the swap is pixel-seamless.

The resolver already has `&ViewTree` and can read live overlay state
(`tree.overlays()`, `view_tree.rs:2934`); reading `tree.screen_transition()` for
the completion check is the same capability. No state is mutated from inside
layout except flipping a `Signal`, which is exactly what the existing backdrop
dismiss path does (`resolver.rs:665` `reg.visible.set(false)`).

> **Alternative integration — ambient controller.** Instead of a resolver hook,
> lumina-ui could expose a thread-local `ScreenTransitionController` (mirroring
> the existing `set_timer`/`current_timer` ambient handle), and the app runner
> would materialize the two screen `View`s into `ViewTree`s and call
> `begin_screen_transition` directly. This keeps lumina's surface to just the
> `ScreenTransition` type + ViewTree slot (no resolver change) but adds a second
> ambient mechanism and moves screen-building into the runner. **Recommended:
> the resolver hook** — one discovery mechanism, content closures type-erased at
> the registration boundary exactly like overlay content (`Arc<dyn Fn() -> View>`).

---

## Edge cases

- **Interrupted transition** (pop during a push, or rapid pushes). Policy:
  `begin_screen_transition` while one is `Running` **snaps the current to its
  terminal state and commits it**, then starts the new one from rest. This
  coalesces bursts (mash the back button) into clean steps and avoids unbounded
  stacking of in-flight trees. A future refinement (Phase 4) can *retarget* the
  existing spring for a true reversible interaction; the data model already
  holds a single spring, so reversal is `set_target(0.0)` + role swap.
- **RTL.** "Trailing edge" is right in LTR, left in RTL. The curves in
  `away_state` are sign-parameterized by `trailing_sign`, so there is no separate
  RTL code path. Today RTL lives at the text level only (start/end alignment,
  `src/api/text_content.rs`); there is **no tree-wide layout-direction primitive**,
  so the caller (lumina-ui) supplies `trailing_sign` at `begin`. Adding a
  tree-wide layout direction so it can be derived automatically is a small,
  optional prerequisite — see `docs/implementation_plans/RTL_SUPPORT.md`.
- **Reduced motion / `NavTransition::None`.** `ScreenTransitionStyle::None`
  begins already `Completed`; the next frame commits with no animation. The
  accessibility "reduce motion" setting maps any style to `None` at the
  lumina-ui layer.
- **Input during the animation.** The transition layer blocks pointer events
  (like a modal, but with no backdrop) so neither half-positioned screen can be
  activated mid-flight. On commit, keyboard focus moves into the incoming tree's
  first focusable (reuse the focus-trap entry logic at `src/layout/focus.rs`).
- **Cost.** Two full screen trees are laid out and rendered only for the
  animation's duration and dropped at `clear` — bounded, no perpetual offscreen
  tree, matching the NAVIGATION_PLAN.md design contract.
- **Region-scoped nav** (a stack inside a split pane). `region: Some(rect)`
  clips both screens to the pane and computes the slide distance from the pane
  width, not the viewport. Deferred to Phase 4; full-viewport is Phase 1.

---

## Test surface

- **`away_state` / `role_progress` math** — incoming offset `trailing·vw → 0`
  and outgoing `0 → -trailing·vw·parallax` for Push; mirrored senses for Pop;
  Fade is opacity-only; None is identity. RTL flips the sign.
- **Spring lifecycle** — `update_screen_transition` advances `progress` 0→1 and
  flips `state` to `Completed` at settle; returns `true` while animating,
  `false` once settled; `None` style begins `Completed`.
- **Z-order** — Push composites incoming above outgoing; Pop composites outgoing
  above incoming; both sit below an overlay opened during the transition.
- **Render parity** — a headless golden of a mid-transition frame (e.g.
  `progress = 0.5`) matches between `renderer.rs` and `headless.rs` (the shared
  `push_transformed_*` helper makes this structural).
- **Interruption** — `begin` during `Running` snaps+commits the prior and starts
  fresh; no leaked in-flight trees (`screen_transition()` is `Some` exactly once).
- **Region clip** — a `Some(rect)` transition never draws outside `rect`.
- **Resolver hook** — default `resolve_screen_transition` returns `Clear`
  (existing resolvers unaffected; the method is additive with a default body, so
  no downstream impl breaks).

---

## Boundary: lumina vs lumina-ui

**lumina owns** (this plan): `ScreenTransition`, `ScreenRole`, `NavDirection`,
`ScreenTransitionStyle`, `TransitionState`, the `ViewTree` slot + tick +
accessors, the renderer/headless compositing of two trees, the
`OverlayResolver::resolve_screen_transition` hook + `ScreenTransitionResolution`,
and the z-band/clip/RTL/interruption render behavior.

**lumina-ui owns** (NAVIGATION_PLAN.md): `NavPath`, `NavigationStack`,
`NavTransition`, the mapping `NavTransition → ScreenTransitionStyle`, the
`NavTransitionRegistration` + `StandardResolver::resolve_screen_transition` arm
that supplies the two type-erased content closures + `NavDirection` + completion
`Signal`, and the commit-on-`Completed` rebuild. lumina-ui never composites or
springs a transition itself — it emits one and observes its completion, the same
way it emits modals today.

---

## Phasing

- **Phase 1 — primitive (lumina only, independently testable). ✅ Done.**
  `screen_transition.rs` type + `ViewTree` slot/tick/accessors + renderer &
  headless compositing (full-viewport) + the `away_state`/`role_progress`/spring
  unit tests + mid-transition goldens. Driven from hand-written tests that call
  `begin_screen_transition` directly — no lumina-ui needed to validate. Shipped on
  **both** the flat and clipped render paths (the latter required compositor
  phasing — see [Implementation status](#implementation-status)).
- **Phase 2 — resolver hook. ✅ Done.** `resolve_screen_transition` (default
  `Clear`) + `ScreenTransitionResolution` + the completion read path, wired into
  `compute_layout_with_text`; covered by stub-resolver tests.
- **Phase 3 — lumina-ui wiring. ✅ Done (in lumina-ui).** `NavigationStack`
  attaches a `NavTransitionRegistration` and
  `StandardResolver::resolve_screen_transition` drives the begin/keep/clear
  handshake against `screen_transition()`. lumina-ui chose to keep the live
  screen rendered throughout (its "Model B") rather than a placeholder — an
  opaque slide always covers the viewport, so commit fires immediately and the
  settle hand-off needs no placeholder. App-runner wiring: a
  `update_screen_transition(dt)` tick beside the overlay tick, plus a force-frame
  after begin (the screen analog of the pending-overlay check). Details in
  lumina-ui `docs/NAVIGATION_PLAN.md`; this doc's Boundary section was the
  contract.
- **Phase 4 — refinements. ⏳ Pending.** Region-scoped *spatial* clipping (today
  `region` only drives the slide distance, not a clip), retarget-based reversible
  interruption, and interactive back-gesture (drive the shared spring from a drag
  — the same gesture→spring coupling the Presentation swipe-to-dismiss needs, so
  the two can share one input primitive). The interactive back-gesture is specced
  in [`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`](INTERACTIVE_GESTURE_TRANSITION_PLAN.md)
  (interactive spring mode + pan recognizer + tentative commit); the exit
  animation its overlay sibling depends on is in
  [`OVERLAY_EXIT_ANIMATION_PLAN.md`](../completed/OVERLAY_EXIT_ANIMATION_PLAN.md).
