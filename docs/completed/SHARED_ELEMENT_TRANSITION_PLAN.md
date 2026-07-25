# Shared Element Transition Primitive (Hero Animation)

> **Status:** **IMPLEMENTED (engine + lumina-ui)** — Phases 1–3 (interpolator
> + substrate, slot + rebuild lifecycle, screen-transition composition)
> shipped in lumina on both render paths; Phase 4 (lumina-ui wiring:
> `SharedTransition` builder, `transition_group`, runner handshake, demo,
> goldens) merged to lumina-ui main. Phase 5 refinements are designed below
> ([Phase 5 — refinement designs](#phase-5--refinement-designs)); 5.1
> (shadow lerp), 5.2 (reversal continuity + held driver), 5.3 (live
> endpoint fragments), 5.4 (`plus-lighter` fragment blend, built as an
> isolated-layer primitive after the prescribed in-place design was
> falsified by measurement), and 5.5 (per-frame relayout content morphing)
> are shipped. **Phase 5 is complete; the primitive is done.** See
> [Implementation status](#implementation-status) for as-built deltas.
>
> **Problem:** lumina-ui Phase 5.4 (Shared Element Transitions) needs the
> classic hero animation: a card in a list morphs into the header of a detail
> view when the route changes. An element with a stable identity exists in
> both the old and new tree; it should animate smoothly from its old laid-out
> geometry to its new one — position, size, corner radius, background — while
> its content cross-fades. **No existing model can express this.** Presence
> FLIP animates a surviving key only within one tree family and only by
> translation; a `ScreenTransition` moves two *whole* trees rigidly; both
> ride transforms (`ViewTransition`, `NodeTransform`, `LayerTransform`) that
> describe *one* geometry displaced toward identity — never an interpolation
> between *two arbitrary* laid-out geometries with different aspect ratios,
> radii, and content.
>
> **Solution:** A `SharedElementTransition` primitive: a transient set of
> per-element morphs, each interpolating between two concrete geometry+style
> snapshots, rendered in a dedicated z-band above the screen-transition band
> and composed through the same `LayerTransform` path (extended to
> anisotropic scale). It is the **fourth generalization of the same
> compositor vocabulary** — after overlays (one tree, entry), screen
> transitions (two trees, one progress), and presence (per-view
> enter/exit/FLIP) — and it deliberately reuses their parts: stable string
> keys for identity, scene-fragment freezing for snapshots that outlive the
> old tree, `Spring1D` for progress, `NodeTransform` for suppressing the live
> destination, and the begin/update/clear slot lifecycle.

---

## Implementation status

Phases 1–3 are implemented and tested on **both** render paths. The design
below is accurate; this section records where reality diverged.

### What shipped

| Area | Where |
|------|-------|
| `SharedElementSnapshot`, `BorderSnapshot`, `FrozenFragment`, `SharedElementMorph::sample` → `MorphFrame`, `MorphDriver`, `SharedElementTransition`, both collect functions, the matching walk, capture/resolve/screen-match | `src/layout/shared_element.rs` |
| `View::transition_id` (installs itself as the key when none set) | `src/api/view.rs` |
| `LayerTransform.scale: f32 → [f32; 2]` + `uniform_scale` helper; per-axis `apply_quad`/`apply_text`/`apply_clip` via a shared `scale_rect` | `src/layout/layer_transform.rs` |
| `ViewTree` slot + `begin/shared_transition/update/clear_shared_transition`, capture inside `set_root`, resolution at both layout tails, suppression bookkeeping, `shared_element_owns_key` | `src/layout/view_tree.rs` |
| `SCREEN_TRANSITION_LAYER_SPAN` 250 → 200; three-band invariant test | `src/layout/screen_transition.rs` |
| Flat + clipped render arms (renderer and headless mirrors) | `renderer.rs::render_overlays` / `render_overlay_groups`, `headless.rs` |
| `ClippedQuadGroup.shared_element` marker + the dedicated compositor phase (cuts, text partition, draw loop between screens and overlays) | `src/layout/types.rs`, `src/compositor/clip_planning.rs`, `src/compositor/compositor.rs` |
| Presence guard (morph-owned keys skipped) | `src/layout/presence.rs` |

Verification: 23 unit tests (interpolation endpoints/midpoint, rect-map,
radius clamp, border growth, matching order/duplicates/key-install, rebuild
lifecycle, suppression + restore, lazy binding, reduced motion, interruption,
band containment, clipped tagging, screen auto-match) + 4 GPU tests through
the headless renderer on both paths (flight-start hides the destination,
settled morph matches the plain destination tree, reduced-motion pixel-exact
swap, hero riding a push above both screens), fixtures carrying text. Two golden
frame sequences (10 frames each, `tests/golden/animations/shared_element_*`):
the card→detail rebuild morph and the hero riding a push over two visibly
sliding screens — baselines visually inspected. Full
suite green: 3767 lib + 284 stored goldens + 91 GPU feature tests, no
regressions; clippy clean; no-text and wasm32 configs build.

### Deltas from this plan

- **The flat path needed an invisibility gate.** The plan assumed opacity-0
  `NodeTransform` suppression "reuses existing plumbing" — true on the
  clipped path, but the flat quad/text walks never consulted the
  `NodeTransform` substrate at all (presence has the same gap), so the
  destination double-rendered. Rather than folding the whole substrate into
  the flat path, the flat walks now skip subtrees at `opacity == 0.0`
  exactly: full invisibility is path-independent correctness; partial
  fades/offsets remain clipped-path features.
- **Screen-case fragments freeze eagerly, not lazily.** Screen trees render
  through the *uncached* scene path, so lazy binding would never complete.
  `match_screen_shared_elements` populates both screens' fragment caches
  with one cached scene generation each at match time, run with a neutral
  interaction state — a hero's hover styling is not carried into the flight
  (v1 limit, disclosed).
- **Per-morph sub-bands.** The band splits into `MORPH_SPAN = 10` sub-bands
  (10 concurrent morphs; later ones share the top sub-band). Within a
  sub-band the draw order container → `to` content → `from` content is
  realized as z-thirds, with each fragment's internal z rebased to its own
  minimum and clamped — the screen-transition clamp rule, applied per morph.
- **`clear_screen_transition` clears a screen-synced shared slot.** Their
  lifetimes are one; the suppressed trees live inside the screen slot being
  dropped.
- **Suppression restores the prior transform.** The suppressed key's
  previous `NodeTransform` (if any) is recorded and reinstated at clear, not
  merely removed.

---

## Problem Statement

### What lumina-ui Phase 5.4 needs

On a route change (or any `set_root` the app opts into), every element
tagged with the same `transition_id` in the old and new tree morphs from its
old laid-out box to its new one:

| Aspect | Old endpoint | New endpoint | During flight |
|---|---|---|---|
| Bounds | card at `(24, 180, 320×96)` | detail header at `(0, 0, 800×320)` | rect lerp, non-uniform |
| Corner radius | `12` | `0` | per-corner lerp |
| Background | card surface color | header color | color lerp |
| Content | card title + thumbnail | full-bleed image + large title | cross-fade |
| Rest of screen | old route | new route | whatever transition the route uses |

Three invariants:

1. **Endpoint seamlessness.** At progress `0` the morph is pixel-identical
   to the old element's last live frame; at progress `1` it is
   pixel-identical to the live destination element, so dropping the morph
   and revealing the destination is invisible.
2. **Exactly one copy visible.** While the morph flies, the live destination
   (and, when riding a screen transition, the source in the outgoing
   screen) must not also render — no double image.
3. **Bounded lifetime.** Snapshots exist only for the duration of the
   animation and are dropped at `clear` — no perpetual offscreen cost
   (the `ScreenTransition` rule).

And one compositional requirement: **the common case is a shared element
riding on top of a screen push.** The card lives in the outgoing screen, the
detail header in the incoming screen, both mid-slide; the morph must fly
*above both screens*, on the *same* progress as the push, and land exactly
where the incoming screen's header will be when the slide settles.

### Why the existing models can't do this

Every animation primitive in lumina today interpolates **one geometry toward
identity**. None interpolates **between two geometries**:

| Model | What it animates | Why it falls short |
|---|---|---|
| `ViewTransition` (`src/api/view_transition.rs`) | away-state → identity: offset, uniform scale-around-anchor, opacity | Describes a displacement of one laid-out box. A morph between a 320×96 box and an 800×320 box is not expressible as a uniform scale + offset of either — the aspect ratio changes, and radius/background aren't in its vocabulary at all. |
| Presence FLIP (`src/layout/presence.rs`) | a surviving key's *translation* from old to new laid-out position (`PresenceState::mv`) | Move is translation-only by design ("no scale or fade"), scoped to keyed direct children of one `animate_children` container within one tree family. No size, radius, or background interpolation; no cross-tree matching; no content cross-fade. |
| `ScreenTransition` (`src/layout/screen_transition.rs`) | two whole trees, each rigidly transformed by one `ViewTransition`, on one shared spring | The screens move as units. An element inside a screen inherits the screen's transform; it cannot simultaneously fly its own path from a box in one screen to a box in the other. |
| Overlays (`src/layout/overlay.rs`) | one independent tree, entry animation, always above main content | One tree, one progress, entry-shaped lifecycle — the same gaps the screen-transition plan already catalogued. |
| `NodeTransform` (`src/layout/types.rs`) | per-view offset + uniform scale + opacity substrate | The right *application* substrate for displacing a live view, but it has no second geometry to aim at, no anisotropic scale, and no radius/background channel. |

The missing piece is precisely a **two-snapshot interpolator**: a type that
holds two concrete `Rect` + style captures and produces, at any progress,
one blended geometry plus a pair of content transforms. Everything around it
— identity, springs, transform application, z-banding, lifecycle — already
exists and is reused.

A workaround that coerces presence into this (tag both elements with the
same key, let FLIP glide the position) was considered and rejected: FLIP is
translation-only, both endpoints must live in the *same* tree family (a
screen push puts them in two different transient trees), and the exiting
card would ghost while the entering header enters — two independent
animations, not one morph. Per the "name the missing primitive" rule, the
primitive is named here instead.

---

## What we build on (no new animation machinery)

Everything below already exists and is reused:

- **Stable string keys** — the engine's one identity system.
  `ViewTree::set_root` already restores captured views, scroll offsets, and
  node transforms across rebuilds by key (`view_tree.rs:651-746`), and
  `drag.rs::remap_view_ids` remaps live interactions the same way.
  `transition_id` joins this system rather than inventing a second one (see
  Identity below).
- **Scene-fragment freezing** — presence exit ghosts
  (`presence.rs::Ghost::from_fragment`) already freeze a keyed subtree's
  last-frame quads and text out of the scene-fragment cache
  (`scene_cache_fragment(key)`) at the moment the old tree is swapped out,
  *before* `build_layout_tree` evicts them (`capture_presence_exits`,
  called from `set_root` at `view_tree.rs:701`). The old-endpoint snapshot
  uses this exact capture path and timing.
- **`Spring1D`** (`src/math/spring.rs`) + **`Transition`** presets
  (`src/api/transition.rs`) — one spring per transition drives the shared
  progress, exactly as `ScreenTransition` does.
- **`LayerTransform`** (`src/layout/layer_transform.rs`) — the one place
  composited-layer transform application lives (`apply_quad` / `apply_text`
  / `apply_clip`), shared by overlays, screen transitions, and presence
  ghosts. The morph's content transforms render through it, extended to
  anisotropic scale (the one substrate change this design requires — see
  Rendering).
- **`NodeTransform`** (`src/layout/types.rs:597`) — per-view offset / scale
  / opacity written by key (`set_node_transform_by_key`). Suppressing the
  live destination while the morph flies is `opacity: 0.0` through this
  existing substrate — no new render-path plumbing.
- **The slot lifecycle** — `begin_* / update_*(dt) -> bool / clear_*` on
  `ViewTree`, ticked beside `update_overlay_animations` and
  `update_screen_transition` in the app runner, ORed into
  `animations_active`. The shared-element slot is the third instance of
  this shape.
- **`MotionPreference`** (`tree.motion_preference`) — presence already
  routes reduced motion through the tree so it reaches capture inside
  `set_root`; shared elements read the same flag at the same point.
- **The clipped compositor's phase machinery** — `ClippedQuadGroup` markers
  (`screen_layer`) already let `render_clipped_quads` insert dedicated
  phases between main content and overlays; the morph band slots in the
  same way.

The new code is: one matching walk, one snapshot type, one interpolator,
two collect functions (flat + clipped, mirroring
`collect_screen_transition_*`), a slot + tick, and a two-component `scale`
on `LayerTransform`. Not a new subsystem.

---

## Design

### Identity: `View::transition_id`

```rust
// src/api/view.rs
impl View {
    /// Tags this view as a shared element. Views carrying the same id in the
    /// old and new tree of an armed rebuild (or in the outgoing and incoming
    /// screens of a screen transition) morph from one to the other.
    ///
    /// A transition id must be unique within its tree; a duplicated id
    /// disqualifies that id from matching for that rebuild (logged, never a
    /// guess). If the view has no `key`, the transition id becomes its key —
    /// shared elements ride the engine's one identity system (scene-fragment
    /// cache, interaction state, node transforms are all key-addressed).
    pub fn transition_id(self, id: impl Into<Cow<'static, str>>) -> Self;
}
```

Design decisions:

- **Separate field, same system.** `transition_id` is stored as its own
  field (matching is opt-in and cross-*role* — a list card and a detail
  header are different widgets with different keys' worth of interaction
  state), but when the view has no explicit key the id is installed as the
  key. This gives every tagged view a key without asking users to write the
  same string twice, and it is what makes the snapshot capture work: scene
  fragments are cached **by key**, so a keyless tagged view would have
  nothing to freeze. When the view *does* have an explicit key, the
  fragment is captured under that key and the transition id is only the
  match label.
- **Interaction with `set_root`'s key restore.** When the id doubles as
  the key on both sides, `set_root`'s existing by-key restore (scroll
  offsets, node transforms, `InteractionContext` springs) will carry state
  from the card to the header. This is accepted and documented: it is the
  same continuity contract keys have always had, and for hero pairs it is
  usually desirable (a hover-brightened card hands its brightness to the
  header rather than popping). Apps that need isolation give the two views
  distinct explicit keys and share only the `transition_id`.
- **Matching outcomes.** For each id present in either tree:
  - **matched** (exactly one old, exactly one new) → a morph is created;
  - **exit-only** (old only) → no morph; the element simply leaves with
    whatever presence exit its container declares — shared elements do not
    replace presence;
  - **enter-only** (new only) → no morph; presence enter applies if
    configured;
  - **ambiguous** (an id appears more than once in *either* tree) → that id
    is skipped for this rebuild and logged at debug level. Deterministic
    non-participation beats guessing which of two cards is "the" hero.

### Snapshot

```rust
// src/layout/shared_element.rs (new module)

/// One endpoint of a morph: the element's laid-out geometry, the visual
/// style of its own quad, and its frozen subtree content.
pub struct SharedElementSnapshot {
    /// Absolute laid-out bounds (layout space, post-scroll).
    pub bounds: Rect,
    /// Per-corner radii of the element's own quad.
    pub corner_radii: [f32; 4],
    /// Background color of the element's own quad.
    pub background: Color,
    /// Border edges of the element's own quad (width + color per edge).
    pub border: BorderSnapshot,
    /// The element's effective opacity at capture (its `NodeTransform`
    /// opacity — a card removed mid-fade morphs from the opacity it
    /// actually had, the same rule as `Ghost::captured_opacity`).
    pub opacity: f32,
    /// Frozen subtree primitives (quads + text) from the scene-fragment
    /// cache, in layout space. Content the morph cross-fades.
    pub fragment: FrozenFragment,
}
```

**What is captured and when:**

- **Old endpoint (rebuild case).** Captured inside `set_root`, immediately
  after the root swap and beside `capture_presence_exits` — the same point
  in the frame lifecycle, for the same reason: `build_layout_tree`'s cache
  cleanup evicts removed keys' fragments, and these are the very primitives
  the snapshot freezes. Bounds and the quad style are read from the old
  tree's last layout (still valid at that point); the fragment comes from
  `scene_cache_fragment(key)`. A tagged element whose fragment was never
  cached (never rendered) cannot morph — the pair is skipped and logged,
  mirroring the ghost rule ("snapping, never a silent freeze").
- **New endpoint.** Bounds are not known until the *next layout* of the new
  tree, so matching completes lazily: the slot holds the old snapshots in a
  `Pending` state, and the first `compute_layout_with_text` after the armed
  `set_root` resolves each new endpoint (bounds by key, style off the live
  `View`) and flips the slot to `Running`. The new fragment is generated
  eagerly at that moment via the scene-fragment path (the fresh tree's
  cache is cold; the engine populates the tagged subtrees' fragments once
  rather than racing the first rendered frame).
- **Screen-transition case.** Both trees are alive and laid out at
  `begin_screen_transition`, so both endpoints resolve immediately — the
  outgoing tree supplies old, the incoming tree supplies new, fragments
  generated on the spot from each tree. No `Pending` state.

**Why frozen fragments (v1) and not live content.** The web View
Transitions API freezes old and keeps new live; Flutter re-lays the hero
out per frame. v1 freezes **both** endpoints: it is symmetric, is exactly
the machinery ghosts already have, makes goldens deterministic, and the
cross-fade masks endpoint staleness (each fragment is near-invisible except
near its own endpoint, where it is by definition fresh). Live-new-endpoint
(regenerating the destination subtree's fragment per frame) is a named v2
refinement for heroes containing running animations; nothing in the data
model blocks it — `FrozenFragment` just gets refreshed each frame.

### The interpolator: two geometries, one progress

This is the new vocabulary — the piece none of the existing transforms can
express:

```rust
/// One matched element's morph: two snapshots and their blend.
pub struct SharedElementMorph {
    pub id: Cow<'static, str>,
    pub from: SharedElementSnapshot,
    pub to: SharedElementSnapshot,
}

/// The morph sampled at a progress: one container geometry plus the two
/// content transforms and their cross-fade weights.
pub struct MorphFrame {
    /// Interpolated container: rect (x/y/w/h lerped independently),
    /// per-corner radii (lerped, clamped to the rect's half-min-extent),
    /// background + border colors/widths (lerped), opacity (lerped).
    pub rect: Rect,
    pub corner_radii: [f32; 4],
    pub background: Color,
    pub border: BorderSnapshot,
    pub opacity: f32,
    /// Rect-map transform for the `from` fragment: `from.bounds → rect`
    /// (anisotropic scale + translate), with alpha `1 - progress`.
    pub from_xform: LayerTransform,
    /// Rect-map transform for the `to` fragment: `to.bounds → rect`,
    /// with alpha `progress`.
    pub to_xform: LayerTransform,
}

impl SharedElementMorph {
    pub fn sample(&self, progress: f32, z_base: f32) -> MorphFrame;
}
```

Decisions:

- **Container morph + content cross-fade.** The element's *own quad*
  (background, radii, border) interpolates **geometrically** — this is what
  makes the silhouette continuous: a `12 → 0` radius sweeps smoothly
  instead of two differently-rounded backgrounds cross-fading. The
  *subtree content* (text, images, child quads — anything whose "in
  between" has no geometric meaning: text reflow, aspect-ratio'd images)
  **cross-fades**: the `from` fragment rect-mapped onto the interpolated
  rect fading out, the `to` fragment rect-mapped the same way fading in.
  This is the web View Transitions model with the container morph layered
  on top of it, and it is the v1 scope decision for question 3: geometric
  morph for the element's own box, cross-fade for everything inside it.
  True content morphing (re-laying the subtree out at the interpolated
  size each frame) is the named v2 extension; the data model already holds
  the live keys it would need.
- **Rect lerp is per-component.** Lerping x/y/w/h independently is exact
  for boxes (equivalent to lerping opposite corners) — no
  scale-around-anchor approximation involved.
- **Radius clamp.** Interpolated radii are clamped to
  `min(rect.w, rect.h) / 2` so mid-flight rects never carry invalid radii.
- **Color lerp** happens component-wise in the same space the styles are
  stored in (linear), consistent with how interaction-spring style
  animation already blends colors. Per-op gamma compositing
  (`css_compat_colors`) applies at composite time as it does everywhere
  else — the morph introduces no new color-space rule.
- **Draw order within a morph:** container quad, then `to` fragment, then
  `from` fragment, all clipped to the interpolated rounded rect. With
  opaque endpoint backgrounds the container quad shows only at the
  silhouette edge (the radius-interpolation region) — exactly where it is
  needed. Cross-fading two 50%-alpha copies of near-identical content
  dims slightly at midpoint (the standard cross-fade artifact; the web
  solves it with `plus-lighter` blending). v1 accepts it; a
  `plus-lighter`-style blend for the fragment pair is a named follow-up
  that would light up the currently dormant `BlendMode::Additive` lane.

### Rendering

**The `LayerTransform` extension (the one substrate change).** Rect-mapping
`from.bounds → rect` is `scale (w/w₀, h/h₀)` + translate — an *anisotropic*
scale, which `LayerTransform` (uniform `scale: f32`) cannot express. The
field becomes `scale: [f32; 2]`; `apply_quad`/`apply_text`/`apply_clip`
scale x and y through their respective components; existing callers pass
`[s, s]` and are behaviorally unchanged. For text, `font_size` and
`line_height` scale by `scale[1]` and x-advance positions by `scale[0]` —
under anisotropic scale glyphs are positioned correctly but not
anisotropically stretched, an approximation that the cross-fade masks (a
fragment is only strongly visible near its own endpoint, where its
rect-map is near-identity). This is disclosed as a v1 limit, not hidden;
the exact path is the v2 re-layout extension. Extending the one shared
transform keeps renderer/headless parity structural, exactly as the
screen-transition refactor did.

**Collect functions, both paths.** Mirroring
`collect_screen_transition_render_data` / `collect_screen_transition_clipped`:

```text
collect_shared_element_render_data(&SharedElementTransition, viewport)
    -> (Vec<Quad>, Vec<PositionedText>)            // flat path
collect_shared_element_clipped(&SharedElementTransition, viewport)
    -> (Vec<ClippedQuadGroup>, Vec<PositionedText>) // clipped path
```

For each morph, `sample(progress)` produces the container quad + the two
transformed fragments. On the **clipped path** each morph emits one
`ClippedQuadGroup` whose `clip_shapes` carry the interpolated rounded rect
(content cannot spill during an aspect change) and a new
`shared_element: bool` phase marker; the compositor renders the
shared-element phase **after** the screen-transition phases and **before**
the overlay phases (same mechanism as `screen_layer`, one more phase slot,
gated on an active transition so the idle case is byte-for-byte
unchanged). On the **flat path**, z-interleaving gives correct occlusion
for free (as it did for screens), and clipping is rectangular
(`clip_bounds` on text, scissor-less quads) — rounded-rect content clip on
the flat path is an open question below.

**Suppression of the live copies.** While the slot is `Running`:

- rebuild case: the destination view gets
  `set_node_transform_by_key(key, NodeTransform { opacity: 0.0, .. })`;
- screen case: the destination in the incoming tree **and** the source in
  the outgoing tree are suppressed the same way (both screens render during
  the slide; both would otherwise double the hero).

`clear` removes the node transforms (or restores a pre-existing one — a
destination that already carried a presence transform gets it back).
Presence skips keys owned by an active morph so the two systems never
fight over one `NodeTransform` slot; the morph wins for its duration.
Reusing the substrate means zero new render-path branches for hiding.

**Hit testing** is untouched: the morph is render-only. The live
destination is hit-testable at its resting bounds from frame one (visually
suppressed, interactively present) — the same contract the web API has.
Morphs are brief; this is acceptable and documented.

### Z-order

Shared elements must clear **both** screens of a simultaneous push. The
screen band today is `[500, 1000)` split into two × 250. The morph band is
carved from its top:

```rust
pub const SCREEN_TRANSITION_LAYER_SPAN: f32 = 200.0;  // was 250: screens now [500, 900)
pub const SHARED_ELEMENT_Z: f32 = 900.0;              // morph band [900, 1000)
// Overlays stay at OVERLAY_Z_OFFSET = 1000 — a modal opened mid-morph
// still composites on top of the flying hero.
```

Shrinking the per-screen span is an honest constant change with its
invariant test updated (`clamp_bands_are_contiguous_and_below_overlays`
gains the third band); a screen needs > 200 cumulative internal z — deep
stacks of explicit `z_index` — before clamping merges relative order, same
order of headroom as before. Within the morph band, morphs stack in old-tree
document order with a small per-morph z step, and each morph's fragment
content is clamped into the band (the screen-transition clamp rule,
applied a third time) so a hero's internal `z_index` can never lift it over
another morph or into the overlay band. This band placement answers "how
does it compose with a ScreenTransition": the hero flies above whichever
screen is on top, for push and pop alike.

### The type and ViewTree integration

```rust
/// A transient set of shared-element morphs, driven by one progress.
///
/// Lives in a single optional slot on `ViewTree`, beside (and composable
/// with) the screen-transition slot.
pub struct SharedElementTransition {
    pub morphs: Vec<SharedElementMorph>,
    pub driver: MorphDriver,
    pub progress: f32,
    pub state: TransitionState,       // reuses screen_transition::TransitionState
    /// Keys whose NodeTransform suppression this transition owns, per home
    /// (main tree / incoming screen / outgoing screen), restored at clear.
    suppressed: Vec<SuppressedKey>,
}

/// Where progress comes from.
pub enum MorphDriver {
    /// Standalone: the transition owns its spring (targets 1.0).
    Spring(Spring1D),
    /// Riding a screen transition: progress mirrors
    /// `ViewTree::screen_transition().progress` each tick, completing when
    /// the screen transition completes. One timeline, by construction —
    /// the hero cannot drift from the push it is riding.
    ScreenSync,
}

impl ViewTree {
    /// Arms shared-element matching for the NEXT `set_root`: old-side
    /// snapshots are captured during that rebuild, new endpoints resolve at
    /// the following layout, and the slot begins `Running` (or `Completed`
    /// immediately under reduced motion / when nothing matched).
    pub fn begin_shared_transition(&mut self, transition: Transition);

    /// Read access for the renderer and the consumer's completion check.
    pub fn shared_transition(&self) -> Option<&SharedElementTransition>;

    /// Ticks the driver (spring, or mirrors the screen transition). Flips
    /// state to Completed on settle. Returns true while animating.
    pub fn update_shared_transition(&mut self, dt: f32) -> bool;

    /// Drops the slot, restores suppressed NodeTransforms, frees snapshots.
    pub fn clear_shared_transition(&mut self) -> Option<SharedElementTransition>;
}
```

- **Rebuild case flow:** `begin_shared_transition(SMOOTH)` →
  `set_root(new)` (captures old snapshots, beside presence exit capture) →
  next layout resolves new endpoints, suppresses destinations, spring
  starts → renderer composites morphs → `update_shared_transition` ticks →
  `Completed` → consumer calls `clear`. An armed begin with no matches
  (or where every match resolves degenerate — identical rects and styles)
  completes immediately: no slot lingers, no suppression happens.
- **Screen case flow:** `begin_screen_transition` **automatically** matches
  `transition_id`s between the outgoing and incoming trees and, when any
  match, installs the shared slot with `MorphDriver::ScreenSync` and
  suppresses both live copies. Tag your views and navigation heroes just
  work — no second call. `clear_screen_transition` also clears a
  `ScreenSync` shared slot (their lifetimes are one). Interrupting the
  screen transition (snap-commit policy) snap-commits the riding morphs
  with it.
- **Interruption (standalone):** `begin_shared_transition` while a
  transition is `Running` snaps the current one to its terminal state
  (destination unsuppressed, snapshots dropped) and arms fresh — the
  screen-transition coalescing policy. Retargeting a live morph back
  toward its origin (tap the header to collapse mid-flight) reuses the
  single-spring shape (`set_target(0.0)` + endpoint swap) and is the same
  Phase-4-class refinement as reversible screen transitions; v1 ships
  snap-commit.
- **Reduced motion:** under `MotionPreference::Reduce`, `begin` installs
  the slot already `Completed` with no snapshots captured and no
  suppression — an instant swap, both directions, matching presence's
  "exits snap, no ghost" rule and reading the same tree-level flag so the
  decision reaches capture inside `set_root`.
- **Tick wiring:** one line in the app runner beside the existing ticks —
  `animations_active |= tree.update_shared_transition(dt);` — so a running
  morph keeps frames flowing through the existing pacing machinery.

### Boundary: lumina vs lumina-ui

**lumina owns** (this plan): `View::transition_id`, the matching walk and
its outcome rules, `SharedElementSnapshot` capture (both timings),
`SharedElementMorph`/`MorphFrame` interpolation, the `LayerTransform`
anisotropic extension, both collect functions and the compositor phase,
the z-band constants, the `ViewTree` slot + `MorphDriver` + lifecycle, the
screen-transition auto-match, suppression bookkeeping, and reduced motion.

**lumina-ui owns** (Phase 5.4): the `SharedTransition` builder —
`.duration(f32)` / `.curve(...)` map onto a `Transition` (its
stiffness/damping vocabulary; duration→stiffness via the existing
response-time constructor), `.on_complete(fn)` fires when it observes
`state == Completed` before calling `clear` — and the route-level
`transition_group(old_view, new_view)`, which is
`begin_shared_transition` + `set_root` for state-driven swaps, and nothing
at all for `NavigationStack` routes (the screen-transition auto-match
covers them). lumina-ui never interpolates or composites a morph itself —
it tags views, arms transitions, and observes completion, exactly its
relationship to screens and overlays.

---

## Test surface

Unit tests (matching, snapshot, lifecycle — no GPU):

- **Matching:** matched pair produces one morph; exit-only and enter-only
  produce none; a duplicated id in either tree disqualifies that id only;
  `transition_id` installs itself as key only when no key exists.
- **Snapshot:** old capture freezes bounds/radii/background/fragment before
  cache eviction; mid-fade capture inherits `NodeTransform` opacity (the
  ghost rule); uncached fragment → pair skipped, logged; pending → running
  resolution picks up new-endpoint bounds at first layout.
- **Interpolation:** `sample(0)` reproduces `from` exactly and `sample(1)`
  reproduces `to` exactly (the seamlessness invariant, asserted on rect,
  radii, colors, and both fragment transforms); radius clamp on skinny
  mid-flight rects; rect-map transforms map source corners onto
  interpolated corners; cross-fade weights sum correctly.
- **Lifecycle:** spring drives `Running → Completed`, further ticks inert;
  `ScreenSync` mirrors the screen transition's progress and completion;
  reduced motion begins `Completed` with nothing captured; interruption
  snap-commits (no leaked snapshots, suppression restored); `clear`
  restores pre-existing node transforms.
- **Suppression:** destination invisible (opacity-0 transform present)
  exactly while `Running`; screen case suppresses both copies; presence
  leaves morph-owned keys alone.
- **Z:** three bands contiguous and below overlays (updated invariant
  test); morph content clamped into `[900, 1000)`.
- **`LayerTransform` anisotropy:** `[s, s]` reproduces today's uniform
  behavior bit-for-bit on quads, text, and clips; `[sx, sy]` maps rects
  exactly.

Golden-image tests (mandatory — visual feature), both render paths, with
text in the fixtures (per the render-fixture rule):

- card→detail morph at `progress = 0.5` — the canonical mid-flight frame
  (rect, radius sweep, cross-fade all visible);
- endpoint seamlessness: frame at `progress = 1.0` byte-identical to the
  plain new tree with no transition;
- hero riding a push at `progress = 0.5` — morph above both sliding
  screens, below an overlay opened mid-flight;
- reduced-motion swap — identical to the no-transition golden.

---

## Open questions (with recommendations)

1. **Anisotropic `LayerTransform` vs a separate rect-map type.**
   *Recommend extending `LayerTransform` to `scale: [f32; 2]`.* It is the
   single shared application path; a parallel transform type would
   reintroduce exactly the drift the `LayerTransform` refactor eliminated.
   Uniform callers pass `[s, s]`; the diff is mechanical and the parity
   tests above pin it.
2. **Text under anisotropic scale.** Glyphs position-map but don't
   stretch; the cross-fade masks it at the only times a distorted fragment
   is visible. *Recommend shipping v1 with this disclosed*, with per-frame
   subtree re-layout at interpolated size as the named v2 for true
   geometric content morphing.
3. **Cross-fade midpoint dimming.** *Recommend accepting for v1* and
   naming a `plus-lighter` fragment blend as the follow-up — it is the
   first real consumer for the dormant `BlendMode::Additive` lane.
4. **Flat-path rounded content clip.** The clipped path clips morph content
   to the interpolated rounded rect via `clip_shapes`; the flat path has
   only rectangular text `clip_bounds` and no quad scissor. *Recommend
   rectangular clip on the flat path for v1* (screen transitions set the
   precedent by deferring region clip entirely); full parity rides the
   flat path's general clip story, not this feature.
5. **Reversal/retarget mid-flight.** *Recommend snap-commit for v1*
   (screen-transition policy, coalesces taps), with spring retarget +
   endpoint swap as the same Phase-4-class refinement as reversible
   screen transitions — the single-driver data model is already shaped
   for it, and the interactive back-gesture plan
   (`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`) would drive both from one
   pan.
6. **Key-state continuity between hero pairs** (when the id doubles as the
   key): scroll offsets and interaction springs transfer old→new.
   *Recommend accepting and documenting* — it is the standing key
   contract, usually reads as continuity, and distinct explicit keys opt
   out per pair.
7. **Shadows and filters on the container.** v1 morphs background, radii,
   border, opacity; shadows/filters live in the fragments and cross-fade.
   *Recommend deferring geometric shadow lerp* until a demo shows the
   cross-fade reading poorly — adding `shadow` to the snapshot later is
   additive.

---

## Phasing

- **Phase 1 — interpolator + substrate (lumina, independently testable).**
  `shared_element.rs`: snapshot, morph, `sample`; `LayerTransform`
  anisotropy + parity tests; z-band constants + updated invariant test.
  Pure math/unit tests, no tree integration yet.
- **Phase 2 — slot + rebuild lifecycle.** `View::transition_id`, the
  matching walk, capture inside `set_root`, pending→running resolution,
  suppression, tick, clear; both collect functions + compositor phase;
  goldens for the standalone morph on both paths. Driven from hand-written
  tests calling `begin_shared_transition` directly — no lumina-ui needed.
- **Phase 3 — screen-transition composition.** Auto-match in
  `begin_screen_transition`, `MorphDriver::ScreenSync`, dual suppression,
  the riding-a-push golden.
- **Phase 4 — lumina-ui wiring (in lumina-ui). SHIPPED.** `SharedTransition`
  builder (`.duration` → `Transition::response(d/3, damping)`, `.curve`
  takes `Transition` presets directly), `transition_group(transition, swap)`
  (the runner owns `set_root`, so the API wraps the state change), app-runner
  arm/tick/completion handshake (`is_screen_synced` made `pub` so the
  consumer clears only the slots it owns), `shared_transition_demo.rs`,
  two goldens + 10 unit tests. Merged to lumina-ui main.
- **Phase 5 — refinements: SHIPPED (5.1–5.5).** All five refinements landed
  in lumina; see [Phase 5 — refinement designs](#phase-5--refinement-designs).
  The primitive is complete.

---

## Phase 5 — refinement designs

Five independent refinements, each triggered by a concrete gap the v1 scope
disclosed. Recommended order — smallest and most user-visible first, the
one that supersedes another last:

1. [Geometric shadow lerp](#51-geometric-shadow-lerp--shipped) (small, additive) — SHIPPED
2. [Reversal continuity](#52-reversal-continuity-retarget-on-reverse-interruption--shipped) (interaction quality; composes with the landed pan-gesture work) — SHIPPED
3. [Live endpoint fragments](#53-live-endpoint-fragments-generation-stamped-freshness--shipped) (generation-stamped freshness; closes the stale-freeze bug at every corner with a live source — scope expanded 2026-07-24 from the original to-side-only slice) — SHIPPED
4. [`plus-lighter` fragment blend](#54-plus-lighter-fragment-blend--shipped) (render-path work; built the compositor's isolated-layer primitive — `BlendMode::Additive` turned out to be the wrong operator and stays dormant) — SHIPPED
5. [Per-frame relayout content morphing](#55-per-frame-re-layout-content-morphing--shipped) (opt-in text reflow through the flight; a scratch `ViewTree` per opted endpoint, composited through the isolated-layer sum with a unit-scale rect-map) — SHIPPED
5. [Per-frame re-layout content morphing](#55-per-frame-re-layout-content-morphing) (largest; supersedes cross-fade — and 5.3 — for opted-in heroes)

None changes the public arming surface: lumina-ui's `SharedTransition` /
`transition_group` and the slot lifecycle stay as shipped.

### 5.1 Geometric shadow lerp — SHIPPED

Implemented as designed, with three as-built notes:

- **The silhouette strip matches by bounds, not identity.** A frozen quad
  whose rect spans the fragment's own bounds (±0.1px) loses its shadows in
  `FrozenFragment::from_cached` — the element's own quad and any full-bleed
  wrapper would each double the container's elevation; descendants keep
  theirs.
- **It uncovered a general opacity bug:** `LayerTransform::apply_quad` and
  every generation-path opacity fold dimmed backgrounds and borders but not
  box shadows (style list *or* inline-material copy) — so a suppressed hero
  destination, a presence fade, or any faded overlay cast its shadow at
  full strength. Fixed in `apply_quad` (which also now scales shadow
  geometry with the quad) and mirrored at the three generation sites; a
  scene-level regression test pins both fade-capture routes.
- **Flattened fade layers cropped shadows:** `FadeLayer::from_content`
  bounds ignored shadow extent; they now expand by the shader's reach
  formula (`|offset| + 3σ + spread`).

**Trigger** (open question 7): a shadowed hero's elevation currently lives in
its fragments, so it cross-fades — two soft shadows at different geometries
blended, instead of one shadow tracking the flying box. Deferred until a demo
reads poorly; the design is settled now so the capture format doesn't churn
twice.

**Design.** `SharedElementSnapshot` gains `box_shadows: Vec<Shadow>`
(`backend/materials.rs::Shadow`: offset / blur / spread / color / inset),
captured at both existing capture sites exactly where radii and background
are read today (rebuild resolve reads the live `View`'s style; screen match
reads each screen's tree). `sample` lerps the stacks pairwise **within paint
order, outer paired with outer and inset with inset**; when the lists differ
in length, the shorter side pads with that position's identity shadow — the
partner's offset/blur/spread with a zero-alpha color — the CSS
box-shadow-transition rule, so a shadow appearing on one endpoint fades in
rather than popping. `MorphFrame` carries the interpolated stack and the
collectors attach it to the container quad through the same material path
styled quads use (a per-morph transient material, rebuilt per frame like the
rest of the morph's data; the fragments' own quads keep their original
material shadows and cross-fade as today — with the container now carrying
the interpolated stack, endpoint fragments SHOULD drop their root-quad
shadow at capture so elevation isn't double-painted: strip `box_shadows`
from the element's own quad when freezing, keep descendants').

**Tests.** `sample(0)`/`sample(1)` reproduce each endpoint stack exactly
(the seamlessness invariant extended); length-mismatch padding lerps from
zero-alpha; inset/outer pairing stable under reordering; a golden of a
shadowed card→header morph at `t = 0.5` (one coherent shadow under the
mid-flight box, no double-darkening at the endpoints).

### 5.2 Reversal continuity (retarget on reverse interruption) — SHIPPED

**Trigger** (open question 5): tap the header to collapse mid-flight. Today
`begin_shared_transition` while `Running` snap-commits — correct for
coalescing unrelated taps, but a reverse navigation visually teleports to
the settled state and then starts a fresh morph from rest. The box should
turn around in the air.

**Design.** Keep the interruption order exactly as-is —
`begin` → `clear` (snap-commit, suppression restored) → arm — because the
new old-side capture must see a *live* destination (a mid-flight capture
would otherwise inherit the suppression's opacity-0 through the ghost rule).
The refinement is one addition: `begin` records a **carry** from the slot it
just cleared — `(from_key, to_key, progress, velocity)` per morph, plus the
spring's state — and at resolution, when the fresh morph set
**reverse-matches** the carry (every new morph's `(from, to)` key pair
equals a carried morph's `(to, from)`), the new transition's spring is
seeded at `1 − carried.progress` with velocity `−carried.velocity`
(`Spring1D::set_position` + `set_velocity`) instead of starting at rest.
Geometrically the new endpoints are the old pair swapped, so seeding the
single transition-level spring makes the container's path continuous through
the turnaround. A partially-matching or unrelated arm drops the carry and
starts fresh (today's behavior); the carry also drops if no `set_root`
arrives before the next frame's resolution window closes.

**Gesture-driven standalone morphs** ride the same shape the screen slot
already shipped: a `MorphDriver::Held` variant mirroring
`ScreenTransition::new_interactive` / `set_progress` / `release` (same
`FLING_DECISIVE` thresholds so every gesture in the engine feels identical),
with `TransitionState::Cancelled` joining the shared slot's vocabulary for a
released-backward morph. Screen-synced morphs need nothing — `ScreenSync`
already mirrors an interactively held or cancelled screen transition frame
by frame.

**As-built notes:**

- **Reverse-matching needs geometry, not just keys.** `transition_id`
  installs itself as the view key when none is set, so a morph's two keys
  are usually *identical* — key pairs alone would classify **any** same-id
  navigation as a reversal and seed its spring mid-flight between the wrong
  endpoints. The carry therefore records each morph's endpoint bounds, and
  a reverse match additionally requires the new endpoints to reproduce the
  carried geometry (±0.5 px). A viewport resize between navigations fails
  the match and starts fresh — continuity is best-effort, correctness isn't.
- **The carry transports the interrupted from-fragment.** A from-rest
  morph's destination content binds lazily one frame late, hidden behind a
  near-zero cross-fade alpha. A seeded reversal starts at *mid* alpha, where
  an unbound — or stale-cached, under the colliding installed-id key —
  fragment would visibly pop. The interrupted flight's `from` fragment *is*
  the reversal's `to` fragment (same element, same geometry — the reverse
  match just verified it), so `seed_reversed` installs it and marks the
  content bound. The reversal golden's first post-arm frame renders before
  any scene regeneration to pin exactly this.
- **The sketched cancel bookkeeping was a design contradiction, resolved as
  a consumer contract.** "The origin must un-hide on cancel" is incoherent
  for rebuild morphs: the origin element lives only in the old tree, which
  `set_root` already dropped — there is nothing in the live tree to un-hide.
  (The screen slot, which owns both whole trees, is the primitive for fully
  engine-cancellable route gestures; standalone Held is for apps that manage
  the route state themselves.) `Cancelled` therefore obliges the consumer to
  navigate back — re-arm and `set_root` the origin route — rather than clear
  in place, mirroring the screen slot's "must NOT commit" contract. The
  carry makes that navigate-back seamless: a cancelled flight rests at `0`,
  so the reverse arm seeds at `1` and commits pixel-exactly on its first
  tick, no second flight. Documented on
  `ViewTree::release_shared_transition`.
- **Held mirrors the screen slot's shape, with one divergence.** No
  instant-complete case even when nothing matches (an interactive
  transition resolves only through `release`, so the cancel decision always
  arrives) — but under reduced motion the interactive arm degrades to the
  shared slot's uniform instant swap (no snapshots, no suppression) rather
  than the screen slot's caller-passes-`INSTANT` rule; apps offering a
  drag-preview gesture should gate it on the motion preference.
- **Observation feeding §5.4:** at the straddle the container *geometry* is
  continuous but its perceived fill shifts slightly even at the mirrored
  progress, because the cross-fade draws `from` content above `to` content
  and that order swaps with the endpoints — src-over is order-dependent.
  `plus-lighter` is commutative and would make the straddle exactly
  color-continuous; one more reason for §5.4. **Closed by §5.4**: measured
  across the reverse arm, the straddle's mean |Δ| over the container fell
  from 37.85 levels (99.5% of pixels past golden tolerance) to 0.98 (0.1%).
- **lumina-ui needs nothing for the carry** (the interruption upgrade is
  transparent to `transition_group`). The Held driver wants a lumina-ui
  gesture hookup eventually — it composes with the interactive-gesture
  vocabulary (`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`), e.g. a
  drag-to-expand card driving `set_shared_transition_progress`.

**Verification.** Unit: reverse-arm seeds `1 − progress` with negated
velocity and a continuous sampled container rect; unrelated / partially
reversing / re-armed-before-`set_root` arms start from rest; the
capture-sees-live-destination invariant (mid-flight re-arm captures opacity
`1`, not the suppression's `0`); held lifecycle — pinned at `0`, inert
ticks, drag, clamp, release-forward completes, release-backward cancels,
decisive fling beats position, release is terminal; cancelled-then-reverse
commits instantly; interactive arm under reduced motion swaps instantly.
Golden `shared_element_reversal_00..05`: frames 00/01 straddle the reverse
arm (container box continuous, both contents present at mid-alpha), 02–05
fly back to the card.

### 5.3 Live endpoint fragments (generation-stamped freshness) — SHIPPED

**Trigger:** a hero whose endpoint contains a running animation (spinner,
progress bar, signal-driven color) flies a stale freeze. The bug has four
corners:

1. **Rebuild case, `to` side** — the fragment binds once from the scene
   cache (`update_shared_transition`'s `to_content_bound` one-shot) and
   never refreshes: the animation stutters for the flight and jumps on
   handoff.
2. **Screen case, `to` side** — the incoming screen's hero is frozen
   eagerly at match time; an animated hero riding a push stutters for the
   whole slide.
3. **Screen case, `from` side** — the *most* visible corner, unlisted in
   v1: the outgoing screen's hero freezes at **full alpha** the instant the
   push starts, while its live (suppressed, still animating) copy sits
   right there in the outgoing tree.
4. **Rebuild case, `from` side** — frozen **by definition**, not a bug:
   after `set_root` the source element exists nowhere; the frozen fragment
   is a ghost by the same rule presence exits follow, and it fades out.
   Nothing to close here (5.5's opt-in relayout is the only thing that ever
   supersedes it, under a different, paid-for model).

Corners 1–3 are in scope: everywhere a live source exists, the flight
tracks it. This section fully closes the bug, not the cheapest slice of it.

**Design — the freshness primitive.** `CachedSceneFragment` gains a
`generation: u64` stamped by `SceneCache::insert` from a monotonically
increasing per-cache counter (one write point, no wraparound concern). The
morph records, per bound endpoint, the generation it bound; a tick whose
cached generation is newer re-clones (`FrozenFragment::from_cached`).
Static heroes bind exactly once and thereafter pay one map lookup plus a
`u64` compare per tick; animated heroes track at cache-refresh rate.

The stamp **complements `dirty_keys`, never replaces it** — they answer
different questions. `dirty_keys` is the producer-side invalidation signal
("regenerate this key this frame"), per-frame and cleared by design; the
generation is the consumer-side freshness ledger ("has this been rewritten
since I sampled it"), cross-frame by design. `dirty_keys` is specifically
the *wrong* signal here: the tick runs before scene generation, so a
per-frame flag races its own frame. The generation comparison is
order-independent — a fragment regenerated after this frame's tick is
picked up next tick, one frame of animation lag, not a pop.

**Design — gate the initial bind too.** Resolution records the cache's
current counter on the morph; the lazy bind accepts only fragments stamped
*after* it. This retires the last ordering assumption: today a tick that
runs between `set_root` and the first post-rebuild generation would bind
the **old route's** fragment under the colliding installed-id key (§5.2
found this; the reversal work routes around it via the carry, but from-rest
morphs still lean on blessed frame order). With the gate, pre-rebuild
content is structurally unbindable; the one-shot flag reduces to the
"bound empty" distinction. Reversal seeding (§5.2's carried fragment)
records the resolve-time generation on its seeded bind, so a reversed
morph whose destination animates still refreshes once it regenerates.

**Design — screen endpoints (corners 2–3).** The eager freeze stays as the
baseline. Per tick, for each screen-synced morph endpoint whose key is
animation-dirty in its screen tree, refresh via a **subtree-scoped cached
generation** — generate one keyed subtree with a neutral interaction
state into that tree's fragment cache. This is a named missing primitive,
not a workaround: the match-time freeze already runs exactly this
generation tree-wide; the scoped variant is the same operation bounded to
the hero. Cost: a static hero adds zero; an animated hero pays one
hero-sized generation per frame, only during the flight. (Fallback if
scoping proves hairy: regenerate that screen's cached scene only on ticks
where its hero key is dirty — bounded by dirtiness, but name the tradeoff
in the doc if taken.) Both endpoints refresh through the same path; each
screen tree's cache has its own counter, so the morph records
`(endpoint, generation)` per side.

**Precondition (validated with unit tests FIRST, both contexts).** The
feature is moot unless a *suppressed* subtree's animation keeps dirtying
and regenerating its fragment. **Outcomes:** the main tree holds — a
suppressed (opacity-0 `NodeTransform`) animated hero keeps rewriting its
fragment every cached generation, at full alpha (the group-opacity capture
rule; the fade-capture re-entry passes through the cache insert). Screen
trees fail exactly as suspected: the uncached flight render never touches
their persistent fragment caches, and an explicit cached generation
rewrites the suppressed hero fine — so "keeping suppressed subtrees
generating" for screens *is* the scoped generation itself, already in
scope. Both pinned by the `suppressed_animated_hero_keeps_regenerating…` /
`screen_tree_fragment_refreshes_only_through_cached_generation` pair.

**As-built notes:**

- **The scoped primitive shipped, not the fallback.**
  `ViewTree::generate_scoped_fragment(key, state, alpha)` runs the
  tree-wide cached walk bounded by a `ScopedTarget` (the root→target
  `ViewId` chain from `view_paths`): ancestors accumulate traversal
  context exactly as the full walk would but neither replay from nor
  write to the cache — an ancestor replay would stop the walk above the
  target, and an ancestor insert would store a fragment missing its
  off-path siblings' content; off-path subtrees return before their
  layout lookup; the target subtree runs the normal cache gates
  (including the fade-capture path when the hero is suppressed) and
  re-inserts with a fresh stamp. Same dirty bookkeeping as the tree-wide
  entry (`force_dirty_animated` → walk → `clear_dirty`); the per-frame
  scroll-settle logic is deliberately absent — it refreshes content in a
  static-layout tree, it is not a frame pipeline.
- **Animation-dirtiness is `SceneCache::key_has_animated_content`** —
  the persistent `animated_keys` set plus the keyed-ancestor relation.
  For a screen tree this signal is *complete*: it renders with a fixed
  neutral interaction state and receives no Signal-driven rebuilds, so
  only time advances, and only continuous animations consume time.
- **The screen refresh clock is flight-relative.**
  `SharedElementTransition::flight_time` accumulates tick `dt`s and is
  stamped on the neutral `InteractionContext` each refresh. The eager
  match-time freeze runs at a fresh neutral context (time `0`), so the
  clock continues each hero's animation phase from exactly the frozen
  frame; at commit the app's own clock takes over, and any phase offset
  there predates 5.3 (v1's freeze had the same seam, plus a frozen
  flight).
- **`update_shared_transition`'s documented lifecycle changed.** The
  one-shot lazy bind became the generation-gated bind/rebind described
  above; `to_content_bound` now means "content present (cache-bound or
  reversal-seeded)" and the stamps live in `to_min_generation` /
  `to_bound_generation` / `from_bound_generation`. Screen-synced morphs
  are excluded from the main-cache bind loop entirely — generations are
  per-cache and never comparable across trees — and refresh inside the
  screen-synced arm instead, which runs until *clear*, not completion:
  a settled morph still renders while awaiting the consumer's clear, and
  its content keeps matching the (still animating) live copy the clear
  un-hides. `from_bound_generation` stays `None` for rebuild morphs —
  corner 4 remains a ghost by definition.
- **Reversal seeding composes with the gate for free.** The seeded bind
  leaves `to_bound_generation` at `None`; the carried fragment predates
  the resolution-recorded `to_min_generation` by construction, so it
  survives exactly until the destination's first post-rebuild generation
  and then refreshes — no special casing.

**Verification.** Unit: the precondition pair; generation stamping
(monotonic, survives eviction/clear); animated destination re-binds
across ticks; static destination's bound generation never changes after
first bind; the initial-bind gate refuses the colliding pre-rebuild
fragment and then binds the new route's content; handoff after an
animated flight is seamless (settled morph content equals the live
destination's latest fragment); reversal-seeded content rebinds after its
destination regenerates; scoped generation refreshes only its target
(off-path sibling stamps untouched, target content matches the given
clock, position/size reproduce the tree-wide walk); screen case — both
endpoints update mid-slide on the flight clock at full alpha, static
heroes leave both screen caches' write counters untouched. Golden
`shared_element_live_push_00..09`: rotating bars inside both heroes
advance through the slide and keep turning after the geometry settles —
frames that frozen endpoints rendered pairwise identical.

### 5.4 `plus-lighter` fragment blend — SHIPPED

**Trigger** (open question 3): cross-fading two src-over layers at
complementary alphas dims the midpoint — `0.5·c + 0.5·(0.5·c + 0.5·bg)` ≠
`c` — visible as a pulse when both endpoints carry similar content; and
(open question 5's closing observation) src-over is order-dependent, so a
reversal's straddle shifts hue as the endpoints swap. The web solves both
with `mix-blend-mode: plus-lighter` on the two view-transition images.

**The design of record was falsified before it was built.** The plan
prescribed binding an additive pipeline variant to the two fragment z-thirds
while the container kept drawing src-over. Measured, that breaks the
primitive's first invariant. `FrozenFragment::from_cached` deliberately keeps
the hero's own silhouette quad — it strips only *that* quad's shadows
(`spans_fragment_bounds` → `strip_shadows`) — so the container's fill and the
fragment's own background are coincident and both opaque. Under src-over the
duplication is a no-op; under addition it doubles. Wired up naively, the card
fill at **progress 0** read `(255,55,55)` against a true `(229,38,38)` —
blown out and clamped, with 32% of the frame wrong.

`plus-lighter` is correct on the web only because `::view-transition-group`
paints nothing and `::view-transition-image-pair` carries
`isolation: isolate`. **The isolation is not incidental to the operator; it
is what makes it correct.** Adding into a scene that already contains the
backdrop counts the backdrop twice.

**Design as built — the isolated layer.** A new compositor primitive,
[`IsolatedLayer`](../../src/layout/types.rs) on `ClippedQuadGroup`: a group
whose primitives render into their own offscreen target, *flattened*, and
whose finished image is then scaled by a `weight` and **added** into a shared
accumulation identified by `sum`. The sum's last layer composites the total
into the scene source-over through the layer's rounded clip. Per morph the
collector now emits three groups — the container, then one isolated layer per
visible endpoint fragment — where it used to emit one.

```
layer  = t·premul(to) + (1−t)·premul(from)   [added, over transparent black]
alpha  = t·a_to + (1−t)·a_from
scene  = layer OVER container OVER screen    [source-over, rounded clip]

identical content, any t:  layer = a·c, alpha = a
                        →  a·c + (1−a)·container  ==  the endpoint. exact.
```

Both halves are load-bearing. Isolation keeps the scene out of the sum, so
nothing beneath is double-counted. Flattening applies the weight to each
endpoint's *finished* image rather than to its individual primitives, so
content inside one fragment never blends against itself — the fragments
therefore emit at full opacity and the cross-fade weight rides the layer.
(This also moves an endpoint's own `opacity` onto its flattened image, which
is the CSS group-opacity semantic and strictly more correct than the
per-primitive fold it replaces.)

**As-built notes:**

- **The container left the clip, and that fixed an invisible §5.1.** The
  fragments' clip now travels with their layers and applies at the composite,
  so the container group carries no clip at all — it *is* the rounded box the
  SDF shader draws. It previously shared a group whose `clip_rect` and
  rounded `clip_shapes` were sized to the container box exactly, which cut
  **the container's own box-shadow away**: a golden scan across the box edge
  went `(248,250,254)` → `(224,229,235)` in a single pixel, no falloff. 5.1's
  shadow lerp has been shipping invisible on the clipped path — the default
  path for every lumina-ui runner app — and renders for the first time here.
  This is why `shared_element_shadow_*` re-baselines 98% *darker*.
- **Only one new pipeline variant, and no additive quad or text pipelines.**
  Because each layer flattens source-over internally, addition happens
  exactly once per layer, at the blit — so the whole change needs
  `BlitPipeline::create_premult_add_variant` (premultiplied `src + dst`) and
  nothing else. Note this is *not* `BlendMode::Additive`, which is
  `{SrcAlpha, One}` — right for a straight-alpha shader output, wrong for a
  premultiplied layer. `BlendMode::Additive` stays dormant; the tidepool/HDR
  plan should inherit the `create_premult_*_variant` split (a shared private
  builder taking a `BlendState`) rather than the enum.
- **A sum with one visible layer skips the accumulation** and composites its
  scratch at the layer's weight — identical arithmetic, one target and one
  pass cheaper, and it is the common case at both ends of a flight. Peak cost
  is two exact-size targets per concurrent sum (scratch + accumulation), the
  scratch reused across a sum's layers.
- **Layers of one sum must share a z-band.** Bands render in separate passes
  over the group ranges and the accumulation lives inside one such pass, so a
  split pair would each composite alone — silently degrading back to
  source-over. Their z values genuinely differ (`to` stacks beneath `from`),
  so a text cut between them is possible; a unification pass assigns every
  layer of a sum its lowest layer's band.
- **Three ways a group can be swallowed, all found by test, not by reading.**
  The isolation arm is bypassed unless the group also (a) breaks the
  non-stencil batching run, (b) is excluded from band-splitting, and (c) takes
  the no-op per-instance clip sentinel. Missing (a) alone made every probe
  *pass for the wrong reason* — fragments drew at full opacity straight into
  the scene, which for identical endpoints happens to reproduce the endpoint
  exactly. A test that passes is not evidence the code under it ran.
- **The isolation pool needs a per-frame reset**, like the filter pool's. It
  is not gated on a `needs_` flag: isolated layers are discovered inside the
  draw loop, and an unreturned pool fills over a handful of frames and then
  refuses targets mid-flight, dropping a fragment silently.
- **Hash order in the text carve was a real nondeterminism.** Routing each
  layer's glyphs through a `HashMap` made atlas insertion order vary per
  process, and with it every glyph's texel sampling: the push goldens flaked
  13–34 px on frame 0, passing maybe two runs in three. Keyed `BTreeMap`
  order — which is paint order, since ids are handed out in paint order —
  makes it deterministic. The filtered-text carve above it has the same shape
  and the same latent exposure with two text-carrying filtered subtrees in one
  frame; left alone here so filter goldens do not move in this change.
- **Vibrant text is excluded from the carve**, on the filter arm's precedent:
  it samples the live backdrop, which does not exist inside an isolated layer.
  A flying hero's vibrant glyphs stay in normal flow and composite above the
  finished sum — cross-fading source-over, outside the sum. Documented, v1.

**Flat path:** stays src-over, disclosed, and now pinned by
`flat_path_crossfade_still_sags_at_the_midpoint`. It is one z-interleaved
instanced draw with no offscreen isolation; this joins its existing
divergences (rectangular clip, no partial-fade substrate). Every lumina-ui
runner app renders on the clipped path.

**Verification.** Four GPU tests, each falsifiable — all four were run
against a deliberately broken build (forcing per-layer source-over) and all
four failed there:

| Test | Before | After |
|---|---|---|
| Identical trees at `t=0.5`, white block on red | `(246,208,208)` vs a true `(255,255,255)` | pixel-equal |
| Same endpoints morphed each way at `t=0.5` | `(202,46,127)` vs `(127,59,202)` — a full hue swap | equal within 1 level |
| Two opaque white endpoints, five progresses | — | exactly white, no overshoot |
| Flat path at `t=0.5` | sags | sags (pinned) |

Plus three structural unit tests (container unclipped and fragments isolated;
fragments flatten at full opacity; a single visible endpoint is its own last
layer).

**The straddle is now colour-continuous** — the §5.2 observation, closed and
measured. Across the reverse arm (`shared_element_reversal` frames 00→01),
over the container's ~21,400 px: mean |Δ| **37.85 levels with 99.5% of pixels
beyond golden tolerance, before**; **0.98 levels with 0.1% beyond, after**.
The centre pixel goes from `(158,78,168) → (120,84,194)` to
`(145,80,179) → (146,80,179)`.

**Goldens: the shifts are not lighter-only**, and the expectation that they
would be was itself downstream of the falsified design. Under isolation the
change is a *weight correction*, not an addition: the incoming endpoint now
arrives at its true weight `t` instead of the under-weighted `t²`-ish share
source-over gave it, so pixels move toward the incoming content in whichever
direction that content lies. Re-baselined, counting only pixels past golden
tolerance: `morph` / `push` / `live_push` ≈ 18% of pixels, mean |Δ| ≈ 11,
split 44% lighter / 56% darker; `reversal` 20.7%, 58% lighter; `shadow`
14.8%, **98% darker** — the newly-visible container shadow, above. All
changes lie inside the flying container's bounding box, which tracks the
morph frame by frame. Full suite green: 3878 lib, 304 goldens (stable over
three consecutive runs), 95 GPU feature tests; clippy clean; no-text 3353;
wasm32 builds. No `.wgsl` changed.

**Residual, disclosed:** a *translucent* hero is still double-painted — the
container and the fragment silhouette both paint the element's own fill, so
two 50% reds compose to 75%. This predates 5.4 and is unchanged by it
(isolation makes the duplication harmless only where the silhouette is
opaque). Closing it means stripping the silhouette's background at capture
the way its shadow already is, and is not in this change.


### 5.5 Per-frame re-layout content morphing — SHIPPED

**Trigger** (open question 2): cross-fade is honest for images but wrong for
text-heavy heroes — a paragraph that is three lines in the card and one
line in the header should *reflow* through the flight, not double-expose.
This is the Flutter model (re-lay the hero out each frame) grafted onto the
frozen-fragment substrate, and it is opt-in per hero because its cost is
real.

**Opt-in.** `View::transition_content(TransitionContent::Relayout)` (default
`CrossFade`), stored beside `transition_id`, read at match time. Per
endpoint: the origin view's flag is read at capture (`capture_shared_elements`
/ the outgoing screen tree), the destination's at resolution (`resolve_shared_pending`
/ the incoming screen tree). Both matching sites (rebuild + screen) record
`from_content` / `to_content` on the `SharedElementMorph`.

**As built — the composition (the settled decision).** Relayout does **not**
remove the cross-fade; it changes only how one endpoint's *fragment is
produced*. A cross-fade endpoint freezes its content and rect-maps it
anisotropically onto the interpolated box (5.1–5.4, unchanged). A relaid
endpoint regenerates its fragment by laying its subtree out at the
interpolated box every frame, and the morph places that fragment with a
**unit-scale** rect-map (`content_src` returns `(0,0,w,h)` for a relaid
endpoint, so `rect_map` yields scale `[1,1]` + a translation onto `rect` —
no anisotropic stretch). Everything downstream is unchanged: a relaid
fragment flows through the **exact** isolated-layer sum a frozen one does
(`collect_shared_element_clipped` did not change at all), so:

- **both-endpoint opt-in** → two relaid layers, summed and cross-faded;
- **mixed opt-in** → one relaid layer + one frozen layer in the sum;
- **neither** → today's two-frozen-layer cross-fade.

The cross-fade is retained in every case because it is what guarantees the
first invariant (endpoint seamlessness) for the *different-content* heroes
this feature targets — the plan's own note that "a 15px card title and a
24px header title still cross-fade" is load-bearing. The alternative
considered — a single relaid destination fragment with *no* cross-fade
(pure Flutter) — was rejected: it is only seamless when the two endpoints
are the same content, and would pop at `t=0` for the card→header case the
plan is built around. What relayout buys at the endpoints is that the
visible relaid fragment is laid out at the exact endpoint box, so it is
*more* seamless than the stretched frozen one, not less.

**As built — the scratch tree is the isolation boundary.** Each opted
endpoint owns a standalone scratch `ViewTree` (`MorphScratch { from, to }`,
`Vec` index-aligned with the morphs on the transition), rooted at a
`View::clone_structural()` of the hero subtree. This is the precedent
`ScreenTransition` already sets — it owns two `ViewTree`s. `clone_structural`
is a new render-and-layout-faithful deep copy that **drops** handlers,
`user_data` (component registrations), interactive style overrides,
drag/pan configs, and the hit-test opt-in (`View` is not `Clone` — closures
and `dyn Any` — so this is a purpose-built copy, not a derive). Because the
scratch tree carries none of that and lays out under a neutral interaction
state (the screen-freeze rule), it *cannot* leak interaction state or
component registrations into the live tree — **the scratch-key namespacing
the design sketch proposed (`shared-relayout-<id>`, the `nav-transition-*`
precedent) is unnecessary and was not built**; the precedent did not exist
on main anyway (a grep found nothing), and rekeying the subtree would have
broken the t=1 seamlessness the same keys give it. The scratch tree keeps
the hero's own keys and is isolated by being a *separate tree*, not by
renaming.

**As built — where reflow runs and what the no-text tail does.** The reflow
pass (`reflow_shared_morphs`) runs at the **text-layout tail only**
(`compute_layout_with_text_internal`, right after `resolve_shared_pending`),
because reflow *is* text shaping and needs the measurer. Each frame it
samples every opted morph at the current progress, forces its scratch root's
width/height to `frame.rect`, lays it out (`compute_layout_with_text_internal`
on the scratch tree) and regenerates its scene **uncached**
(`generate_clipped_scene_uncached` — the scratch tree's layout positions
change every frame, so a fragment-cache replay would bake stale positions),
then freezes it via `FrozenFragment::from_scene` (flatten quad groups, strip
the silhouette shadow at `(0,0,w,h)`, detach cache keys). The text-free
`compute_layout` tail has no measurer and no text to reflow, so it runs *no*
reflow — an opted hero degrades to cross-fade there (documented on
`TransitionContent::Relayout`). This is not a real degradation: the whole
value of relayout is text reflow, which the text-free path has none of.

  A consequence worth stating: **a relayout hero requires the app to run
  layout every frame during the flight.** The app runner already does
  (`is_animating` → `compute_layout_with_text` → render); the cross-fade
  golden harness, which only ticked + rendered, needed a
  `compare_hero_frames_relayout` variant that re-lays-out each frame for the
  reflow to advance.

**As built — the cross-fade rebinds are guarded.** A relaid endpoint owns
its fragment through the reflow, so the two paths that rebind a frozen
fragment from a scene cache — `update_shared_transition`'s main-tree rebind
and `refresh_screen_morph_fragments`' per-screen re-clone — skip endpoints
whose content is `Relayout`, or they would clobber the reflow with the
frozen destination. (The reflow also runs *after* the tick within a frame,
so the guard is belt-and-suspenders, but it is the correct invariant.)

**Supersedes 5.3 for opted heroes** — a relaid fragment is regenerated from
the (cloned) live view each frame, so live-endpoint freshness falls out for
free; cross-fade heroes keep 5.3's generation rebind. Both retained.

**What does not interpolate:** font size (unchanged from the sketch). Reflow
keeps each endpoint's own text styles and buys line-breaking + child layout
tracking the box; a font-size delta between endpoints still cross-fades.

**Cost.** Measured on the demo hero: **0.076 ms/frame** for the reflow
(layout + uncached scene generation of one hero subtree, debug build) —
comfortably inside the 4ms design budget. The `CrossFade` default is
unchanged and pays nothing; the escape hatch for a hero that blows the
budget is that default, documented on the API.

**Verification.**

- Falsifiable pipeline probe (lib, mock grid measurer, no GPU):
  `relayout_destination_reflows_line_count_across_the_flight` asserts the
  relaid destination fragment's laid-out line count falls monotonically
  through the flight; `crossfade_destination_does_not_reflow` is the control
  (a frozen fragment's line count is constant — the double-exposure the
  reflow removes). The probe was run against a build with the reflow call
  removed and failed there (line count stuck), per the "probe the mechanism,
  not the symptom" rule.
- `relayout_endpoint_reproduces_the_live_destination` (lib): the `t=1` relaid
  fragment matches the standalone destination's line count.
- `relayout_scratch_tree_does_not_leak_into_the_live_tree` (lib): the live
  tree's scene-cache generation is unchanged across a reflowing flight
  (isolation, asserted on state not pixels).
- `mixed_opt_in_relays_the_destination_and_freezes_the_origin` (lib) +
  `mixed_opt_in_renders_relaid_destination_over_frozen_origin` (GPU): one
  relaid layer + one frozen layer render together.
- `relayout_settled_morph_matches_plain_destination` (GPU): `t=1`
  pixel-seamlessness against the plain destination tree.
- `relayout_frame_time_stays_within_budget` (GPU): the budget probe above.
- `golden_shared_element_relayout` (10-frame golden sequence): the paragraph
  reflows multi-line → single-line as the box widens; verified numerically
  (text span 72px → 33px across the frames), not eyeballed.

Full suite green: 3884 lib, 305 goldens, 98 GPU feature tests; clippy clean;
no-text builds + passes; wasm32 checks. No `.wgsl` changed (layout/scene
work, not shader work).
