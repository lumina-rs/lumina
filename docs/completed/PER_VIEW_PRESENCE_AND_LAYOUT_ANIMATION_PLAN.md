# Per-View Presence + Layout Animation (`animate_children` / `ViewTransition`)

> **Status:** **COMPLETE (2026-07-02).** Design approved 2026-06-06 with all
> [open decisions](#open-decisions-for-the-lead) signed off, including opacity =
> group-opacity-via-RTT with a per-quad-premultiply fallback at the default pool
> cap (`max_active = 4`). All [phases](#implementation-phases) are committed on
> branch `presence-layout-animation` (`87e8628`, `0700eab`, `a5463d8`,
> `1c337ca`, `9fdeaa3`, `6a697ed`, `91bffb0`, `22fcccb`, `702b733`): substrate,
> `ViewTransition`, the full reconcile/tick/GC controller + public API, the
> ghost render pass, group-opacity fade compositing (pooled RTT with automatic
> premultiply fallback), frame-loop wiring with reduced-motion exit
> suppression, overlay-rebuild exit capture, and four frame-series goldens —
> verified down to GPU pixel-sampling tests. As-built deviations from this
> plan are folded into the relevant sections below and marked "as built";
> deferred follow-ups are listed in the footer.
>
> **Problem:** lumina animates presence (mount/unmount) and layout-position only
> at the **overlay-layer** granularity. There is no **per-view** enter/exit or
> layout ("reflow"/FLIP) animation for keyed views inside a `ViewTree` across
> rebuilds. A lumina-ui toast host (corner notification stack) needs toasts that
> slide+fade in, linger and slide+fade out after they're gone from the rebuilt
> tree, and — when a middle toast dismisses — glide survivors to their new
> positions. The same primitive unlocks animated lists, reorderable rows, and
> filtered grids across the whole widget set.
>
> **Solution:** A spring-driven, lifecycle-managed layer that sits **on top of**
> the per-view render-transform substrate from
> [`NODE_TRANSFORM_PLAN.md`](NODE_TRANSFORM_PLAN.md): a container opts in with
> `.animate_children(spec)`; the engine reconciles its keyed children across each
> rebuild into four states (enter / exit / move / re-enter), driving each with a
> `Spring`/`Spring1D` toward identity. It reuses the overlay reconciliation
> pattern (mark-closing on undeclare, cancel-close on re-declare, retain-then-GC),
> the `OverlayTransition` away-state vocabulary (generalized to `ViewTransition`),
> `Transition` presets, and the shared per-frame animation tick. It is a
> *generalization* of the overlay presence model to per-view granularity, not a
> parallel system.

---

## Companion documents

| Document | Relationship |
|---|---|
| [`NODE_TRANSFORM_PLAN.md`](NODE_TRANSFORM_PLAN.md) | **Prerequisite substrate.** Per-view `offset`+`scale` render transform with hit-test/bounds/persistence. This plan **depends on it and extends it with an opacity channel** (the use case that plan deferred). See [Dependency on NodeTransform](#dependency-on-nodetransform-and-the-opacity-amendment). |
| [`OVERLAY_EXIT_ANIMATION_PLAN.md`](OVERLAY_EXIT_ANIMATION_PLAN.md) | **The template (implemented).** Layer-level presence: undeclared→`is_closing`, re-declared→cancel, retain frozen tree, drop when settled, reduced-motion INSTANT. This plan is the per-view analog. |
| [`SCREEN_TRANSITION_PLAN.md`](SCREEN_TRANSITION_PLAN.md) | Sibling generalization of overlay presence (two-tree). Source of `LayerTransform` (the shared transform helper this plan reuses). |
| [`AUTOMATIC_SCENE_CACHING_AND_GRANULAR_REBUILD_PLAN.md`](AUTOMATIC_SCENE_CACHING_AND_GRANULAR_REBUILD_PLAN.md) | Scene-fragment cache that presence must stay correct against. See [Scene-cache correctness](#scene-cache-correctness). |
| [`CSS_VISUAL_PARITY_AUDIT.md`](../analyses/CSS_VISUAL_PARITY_AUDIT.md) | North star. This is the lumina answer to CSS `@starting-style` / Web Animations / FLIP / "magic move within a list." |
| `lumina-ui/docs/TOAST_HOST_PLAN.md` | **Downstream reader (BUILT 2026-07-05).** Conforms to the [API surface](#api-surface) below; shipped on lumina-ui main against this plan's merged primitive, plus two engine additions it surfaced (`OverlayLayer::hit_test_content`, `View::live`). Idle-loop wakefulness for auto-dismiss timers is handled there via the ambient timer, as predicted. |

---

## Changes on main since this plan's baseline

Drafted against `61fa6c2`; re-checked against `d4d286c`. **None of the structural
dependency files changed** (`view_tree.rs`, `view_tree_scene.rs`,
`view_tree_render.rs`, `view_tree_hit_test.rs`, `interaction_state.rs`,
`animation.rs`, `spring.rs`, `layer_transform.rs`, `types.rs`, `overlay.rs`), so
every file:line citation below holds and the architecture is unaffected. Two
landed fixes are directly relevant:

- **RTT/blit opacity now composites correctly** (`ebf890b`, `d4d286c`). Whole-tree
  `RenderTransform.opacity` on an RTT'd `ViewTree` was a silent no-op — `opacity`
  was passed as `tint=[1,1,1,opacity]` where `tint.rgb=[1,1,1]` made it inert, and
  every RTT golden cleared to black so the bug was invisible. `BlitUniforms` now
  has a dedicated `opacity` field applied to **output alpha**, so src-over yields
  `content*opacity + bg*(1-opacity)`. This is the **"flatten-then-fade" group-
  opacity mechanism**, and its correctness is load-bearing for how presence fade
  should work — see [Opacity: group vs. per-quad](#opacity-group-vs-per-quad-premultiply-css-parity).
- **Visual goldens now `compare()` instead of self-overwriting** (`927df8b`); the
  earlier "stored goldens are GPU-env-sensitive" caveat was **debunked** (stale
  baselines + the now-fixed `ebf890b` alpha-readback, not GPU drift). Stored
  goldens are the reliable primary regression gate again — reflected in
  [Tests plan](#tests-plan).

---

## What exists today (and the precise gap)

Presence/layout animation exists at **overlay-layer** granularity only:

- `OverlayLayer` (`src/layout/overlay.rs:367`) carries `entry_transition`,
  `exit_transition`, an `animation_spring: Spring1D`, `animation_progress`, and
  `is_closing`. `OverlayResolver` rebuilds overlay content into a fresh
  `ViewTree::new` each frame; `ViewTree::compute_layout_with_text`
  (`view_tree.rs:1242-1276`) reconciles the declared set against live layers,
  flipping `is_closing`, retaining frozen exits, and dropping settled ones in
  `update_overlay_animations` (`view_tree.rs:2643-2671`). `set_overlay`
  (`view_tree.rs:2946-2990`) migrates the spring + pointer state across the
  rebuild by key.

Per-view animation exists, but **only blends interaction-state style overrides**:

- `ViewAnimationState` (`src/layout/animation.rs:46`) holds hover/focus/
  selected/pressed/disabled/value springs, keyed by stable key in
  `InteractionContext.animations` (`interaction_state.rs:87`), ticked by
  `update_animations` (`interaction_state.rs:468`), consumed by
  `compute_effective_style` (`view_tree.rs:2854`) which `apply_override`s style
  deltas at the spring's progress.

The gap, precisely:

| Capability | Overlay layer | Per view |
|---|---|---|
| Mount (enter) animation | ✅ `entry_transition` | ❌ |
| Unmount (exit) animation with retained render | ✅ `is_closing` + frozen tree | ❌ |
| Layout-position (FLIP/reflow) animation | ❌ (whole layer moves rigidly) | ❌ |
| State survives per-frame rebuild by key | ✅ `set_overlay` migration | ✅ (interaction only) |

There is **no per-view mount, unmount, or layout-position transition.** Building
one is this plan.

### Why the two near-miss mechanisms don't suffice

- `Style.translation` (`view_tree_render.rs:567-571`, `view_tree_scene.rs:351-354`)
  is a render-time per-view offset that cascades to the subtree — but it is baked
  into `Style` (changing it is a rebuild), it is **not hit-tested**
  (`NODE_TRANSFORM_PLAN.md` confirms), and it carries no opacity. Good precedent,
  wrong layer.
- `RenderTransform` (`types.rs:265`) is offset+scale+opacity+hit-test — but
  **whole-tree only**, recomputed identically per node, not per-view.

The per-view substrate that bridges these is exactly `NodeTransform`.

---

## Goals / Non-goals

**Goals**

1. A container opt-in (`.animate_children(spec)`) that auto-animates enter, exit,
   and layout-move for all keyed children — the ergonomic default the toast host
   wants.
2. Per-child overrides of the enter/exit transition and the layout-animation
   toggle.
3. Exit "graveyard": retain + render an exited subtree until its spring settles,
   then GC — the per-view analog of the overlay frozen-tree retain.
4. FLIP: survivors glide to new laid-out positions when siblings enter/leave.
5. Works **uniformly** for the main tree and for overlay content (the toast host
   lives inside an overlay), with **no special-casing** in the consumer — see
   [Overlay-content integration](#overlay-content-integration-constraint-4).
6. Correct hit-testing at the **rendered** (transformed) position.
7. Honors reduced motion (collapse to instant).
8. Keeps the frame loop awake while animating; settles cleanly to idle.

**Non-goals (scope discipline)**

- **Springs only.** No keyframe/timeline/easing-curve system.
- **Single-tree presence + reflow only.** No cross-tree shared-element / matched-
  geometry / "magic move" between different views — a separate, larger primitive.
- **No exit-by-collapse in v1.** Exiting items float out at their last position
  while survivors FLIP into the gap (toast semantics). Animating the *layout slot*
  closed (a collapsing list row) needs Taffy size animation — a distinct
  capability, documented as [`ExitMode::Collapse` (deferred)](#exit-layout-treatment-the-graveyard).
- **Stagger only if free.** A per-index delay falls out of the spring seed
  trivially; anything more is deferred. (**As built:** the free version shipped —
  a delay countdown before the enter spring starts, indexed over keyed children.)
- **Don't fork overlay/screen systems.** Reuse `LayerTransform`, `Spring`,
  `Transition`, `ViewTransition`, and the reconcile/retain/GC pattern.

---

## The four-state per-view lifecycle

For each keyed child of an `animate_children` container, across a rebuild, by
comparing the **previous** presence snapshot to the **current** tree.
**As built:** only **user-provided** keys participate — an auto-key
(`__`-prefixed, derived from tree position) names a slot, not an identity, so
removing one sibling would re-key the rest and misread the whole list as exits
and enters:

| Transition | Detected when | Seed | Target | Render effect |
|---|---|---|---|---|
| **ENTER** | key present now, absent before | spring at away-state (`enter.opacity/scale/offset`) | identity | child fades/slides/scales from away → in place |
| **EXIT** | key absent now, present before | spring at identity, **ghost captured** | away-state | retained frozen subtree fades/slides out, then dropped |
| **MOVE** (FLIP) | key present both, laid-out box moved | move spring at `oldPos − newPos` | `(0,0)` | child renders at old position, glides to new |
| **RE-ENTER** | key reappears while its ghost is mid-exit | ghost cancelled; enter spring seeded **from the ghost's current progress** | identity | reverses out → in seamlessly |

This mirrors `OverlayLayer` exactly: ENTER ≙ entry spring → 1; EXIT ≙ `is_closing`
+ frozen tree, spring → 0, drop at `<0.01`; RE-ENTER ≙ the
`is_closing && declared → is_closing = false` cancel (`view_tree.rs:1257`). MOVE
is the genuinely new state, expressible because the substrate (`NodeTransform`)
can offset a node without a rebuild.

---

## Architecture

Three layers, each in its semantically correct home:

```
 ┌──────────────────────────────────────────────────────────────────────┐
 │  API (api/)                                                            │
 │  View::animate_children(ChildAnimation) · View::transition_in/out      │
 │  ChildAnimation { enter, exit, spring, layout, exit_mode }            │
 │  ViewTransition { opacity, scale, scale_anchor, offset }  (shared)    │
 └──────────────────────────────────────────────────────────────────────┘
                                   │ drives
                                   ▼
 ┌──────────────────────────────────────────────────────────────────────┐
 │  Presence controller (layout/presence.rs — NEW)                       │
 │  • per-key PresenceState { enter/move springs, prev_bounds } in the   │
 │    shared InteractionContext (free overlay-rebuild persistence)       │
 │  • exit Ghosts (frozen primitives + exit spring) on the ViewTree      │
 │  • reconcile (detect 4 states) + tick (advance springs, drop ghosts)  │
 └──────────────────────────────────────────────────────────────────────┘
                                   │ writes per-frame
                                   ▼
 ┌──────────────────────────────────────────────────────────────────────┐
 │  Substrate (NODE_TRANSFORM_PLAN + opacity amendment)                  │
 │  NodeTransform { offset, scale, opacity } applied in the recursion    │
 │  (render), node_at_recursive (hit-test), get_bounds_recursive (bounds)│
 └──────────────────────────────────────────────────────────────────────┘
```

The controller is pure policy; the substrate is pure mechanism. The render path
stays presence-agnostic — it applies whatever `NodeTransform` is set, exactly as
`NODE_TRANSFORM_PLAN.md` already designs.

### Dependency on NodeTransform, and the opacity amendment

`NODE_TRANSFORM_PLAN.md` defines `NodeTransform { offset: (f32,f32), scale: f32 }`,
applied by folding into `base_x/base_y` and `accumulated_scale` at the top of
`generate_clipped_scene_recursive`, mirrored in `node_at_recursive` and
`get_bounds_recursive`, persisted by key in `set_root`. That plan explicitly
deferred opacity ("add later if use cases emerge"). **Presence is that use case**
— enter/exit fade requires subtree-wide opacity. This plan therefore amends the
substrate to:

```rust
pub struct NodeTransform {
    pub offset: (f32, f32),
    pub scale: f32,
    pub opacity: f32, // NEW: multiplier in [0,1], accumulates down the subtree
}
```

Opacity rides the **already-existing** `opacity_mult` cascade. Today
`opacity_mult` is sourced only from the whole-tree `RenderTransform`
(`view_tree_scene.rs:318-337`) and applied at every emit site —
`background.a *= opacity_mult` (`:357`), borders (`:358`), outline (`:388`), text
(`:582`). The amendment threads an `accumulated_opacity` through `TraversalContext`
(`types.rs:967` — the existing "inherited visual state that propagates" struct),
multiplies the node's `NodeTransform.opacity` into it on entry, and folds it into
`opacity_mult`. Children inherit it because `TraversalContext` is passed down. No
new emit-site code; the multiply points already exist.

#### Opacity: group vs. per-quad premultiply (CSS parity)

The `opacity_mult` cascade above is **per-quad premultiply**: each primitive's
alpha is scaled independently. This is what `Style.opacity` does today
(`quad.rs::to_instance`), and it is **not** what CSS `opacity` on a parent does.
CSS group opacity *flattens* the subtree, then fades the flattened result — so two
overlapping translucent children don't double-blend through each other as they
fade. Per the project's "design the proper primitive, not the approximation"
principle, the **exact** semantic this primitive targets is **group opacity**.

The engine now has the mechanism for it. The whole-tree modal path already fades
by rendering the tree to a texture and blitting it with opacity, and `d4d286c`
just made that blit-opacity actually work. The same per-subtree RTT machinery
already exists for scroll-content caching (`cache_scroll_content`) and overlays.
So the exact path is: when an animating subtree's opacity drops below 1, render it
to an RTT region and fade the blit — `content*opacity + bg*(1-opacity)`,
identical to CSS.

Per-quad premultiply is the **fast path**: it costs nothing extra (rides the
existing cascade), but it is pixel-exact only for a single flat layer — any subtree
with overlapping content (text/icon on a card, the AA edges of that text) differs
subtly from group opacity as it fades. So it is the cheap *approximation*, not an
equivalent; RTT-per-subtree is the exact path, at the cost of a pooled texture + a
blit per animating subtree (quantified below).

**Decision (chosen): group opacity via RTT is the default fade semantic**, with an
automatic per-quad-premultiply fallback past the RTT budget. Rationale and cost
below.

##### Cost model and the bounded fallback

The mechanism already exists: `ViewTreeTargetPool` (`resources.rs:96`) hands out
offscreen targets (`DEFAULT_MAX_ACTIVE_TARGETS = 4`, power-of-2/64-bucketed,
reused across frames via `available`); `content_layer.rs` establishes
render-once-blit-many (fill the texture once, re-blit each frame, re-render only on
rebuild); the blit is one `encode_positioned` draw into the main pass carrying the
now-working `opacity` (`d4d286c`). The whole-tree modal path already pays exactly
this per animating modal (`force_rtt` at `opacity < 0.999`,
`view_tree.rs:1828`).

Per animating subtree, per frame (steady state):

| | Per-quad premultiply | Group-opacity RTT |
|---|---|---|
| Extra render passes (target switches) | 0 | 0 steady (1 one-time fill; per-frame only if the subtree's *content* rebuilds) |
| Extra GPU draws | 0 | 1 blit |
| Texture memory | 0 | `pow2(bounds)·4 B`, pooled, ≤ `max_active` concurrent |
| CPU/frame | re-gen subtree quads every frame (a pure fade misses the scene cache) | frozen ghost: none (render-once); live enter: same as premultiply |
| Correctness | approximate (differs at AA edges + overlapping translucency) | exact CSS |

Key consequences that keep this cheap for the real workloads:

- **Only fades (`opacity < 1`) touch RTT.** MOVE/FLIP and any opaque (`opacity = 1`)
  transition never allocate a target — survivors gliding into a dismissed toast's
  gap are free.
- **Exit ghosts are the cheap path and are cheaper than premultiply on CPU** —
  frozen content renders once, then one blit/frame; premultiply would re-gen the
  subtree's quads every frame (lost cache).
- **A toast stack fits the default cap of 4** (usually 1–2 toasts *fading* at once;
  the rest move or idle).

The expensive case is **many simultaneous fades** (e.g. a 100-row filter): ~N
small textures + up to N target switches if rows rebuild — past the cap and past
the < 4 ms frame budget. Bounded by:

1. **Automatic fallback.** `acquire()` already returns `None` past `max_active`
   (logging "skipping RTT"); presence falls back to per-quad premultiply for the
   overflow. Mass fades degrade to the cheap approximation rather than dropping
   frames — and the per-item visual difference is least perceptible exactly when
   there are many small, fast-fading items.
2. **Configurable budget.** `set_max_active` lets an app that wants exact large-list
   fades raise the cap and pay the memory. Default stays at 4 (see
   [open decisions](#open-decisions-for-the-lead) #6).

> **Coordination:** if `NodeTransform` lands first (it has independent value:
> pan/zoom/drag/parallel), presence consumes it + the opacity amendment. If not,
> presence implements the substrate as Phase 1, and `NodeTransform`'s imperative
> `set_node_transform_by_key` API (pan/zoom) becomes a thin public wrapper over
> the same store. Either way there is **one** per-view transform store, not two.
> This is an [open decision](#open-decisions-for-the-lead).

### Where presence state lives, and why

| State | Home | Rationale |
|---|---|---|
| Enter spring, Move spring (`Spring`/`Spring1D`), `prev_bounds` per key | **`InteractionContext`** (new `presence: HashMap<key, PresenceState>`) | IC is the existing key-stable store the renderer already drives across **both** the main tree and every `overlay.tree` (`renderer.rs:1692-1697`). Live views keep their key in the tree, so this state is correctly retained and correctly GC'd by tree-presence. **This is what makes [#4](#overlay-content-integration-constraint-4) free.** |
| Exit **Ghost** (frozen quads+text + exit spring + away-state + last bounds) | **`ViewTree`** (new `presence_ghosts: Vec<Ghost>`) | A ghost is tree-scoped render content with a z-band, and it has **no key in the tree** — so it must not live in IC's keyed maps, which `prune_animations` (`interaction_state.rs:506`) retains *by tree presence* and would GC the instant the view leaves (killing the exit). Mirrors `OverlayLayer`'s frozen tree living in `self.overlays`. |

The split is by lifetime: live-view state where keys are stable (IC); dead-view
render content where the overlay precedent already keeps it (the tree).

### Render integration

**Live views.** The presence controller writes each animating child's
`NodeTransform { offset, scale, opacity }` once per frame from its springs (see
[the sampling math](#sampling-a-viewtransition)). The recursion applies it via
the substrate fold — offset → position, scale → `accumulated_scale`, opacity →
`accumulated_opacity`. Because it folds at the *top* of the recursion before the
node's own quads, the whole subtree moves/scales/fades together, which is exactly
the toast (icon+title+body) requirement.

**Ghosts.** Emitted in a dedicated pass after the live tree (and after overlay
content, in the same z-band as the container that owned them). A ghost holds the
primitives it had on its last live frame; each frame the interpolated exit
`ViewTransition` is realized as a `LayerTransform` (`layout/layer_transform.rs`)
and applied to those frozen primitives via the already-tested `apply_quad` /
`apply_text`. Ghosts re-use the **overlay/independent-tree compositing path** — a
ghost is, by construction, "a frozen set of primitives transformed by one
`LayerTransform`," which is precisely what that path already does per overlay.

#### Considered alternative: range post-process via `LayerTransform`

Instead of folding into the recursion, bracket each animating view's emitted
primitive range (`view_tree_scene.rs:312-315` already tracks `quads_start` /
`text_start` for the scene cache) and apply one `LayerTransform` to that range
after recursion.

| | Accumulate-down fold (**recommended**) | Range post-process |
|---|---|---|
| Reuses substrate | ✅ identical to `NodeTransform` | ⚠️ second mechanism |
| Hit-test | ✅ mirror the same fold in `node_at_recursive` | ❌ needs separate inverse anyway |
| Scene cache (offset) | regenerates animating subtree (position changed) | cache stays valid (presence applied post-cache) |
| Scene cache (pure fade) | needs dirty-mark | stays valid |
| Anchored subtree scale | via decomposition (scale + comp. offset) | native (`LayerTransform` anchor) |
| Consistency w/ approved plan | ✅ exactly `NODE_TRANSFORM_PLAN` | ✗ diverges |

**Decision: accumulate-down fold.** It is the already-approved substrate
mechanism, gives hit-testing for free via the symmetric fold, and reuses the
existing emit-site `opacity_mult` handling. The range approach's only real win is
scene-cache validity during a pure in-place fade; that case is handled by
dirty-marking (below) and is rare for presence (enter/exit almost always move).
Ghosts use `LayerTransform` because they are genuinely separate primitives — the
one place the range/independent-tree shape is the right fit.

#### Anchored scale without per-quad anchor math {#sampling-a-viewtransition}

A `ViewTransition` away-state at spring progress `p` interpolates to
`(opacity, scale, off_x, off_y)` exactly as `OverlayTransition::interpolate`
(`overlay.rs:336`) already does. To realize a `scale` `k` anchored at fraction
`a` of a box of size `S` using only the substrate's origin-relative scale + offset
(no new anchor plumbing in the recursion):

```
scale_around_anchor(k, a) ≡ scale k (origin)  +  offset S∘a∘(1 − k)
```

because scaling a point `x` around `A = O + S∘a` by `k` is
`A + (x−A)k = x·k + A(1−k)`, i.e. uniform scale + a constant translate. The
controller computes the compensation offset at sample time and adds it to the
move/enter offset — both land in the one `NodeTransform`. (Uniform-scale +
translate is closed under composition, so nested animating containers compose
correctly: `child.scale·parent.scale`, offsets accumulate.) For toasts/lists
`k = 1` and this term vanishes.

---

## Hard problems

### Exit graveyard — capture, render, GC, re-entry

**Capture.** Exit = a presence key present last frame, absent now. The exiting
subtree is gone from the rebuilt tree, so its last-frame primitives and bounds
must be captured before they're discarded. The **scene-fragment cache already
holds them**: a keyed fragment stores `raw_quads`, `text`, `scroll_containers`,
`position`, `size` (`view_tree_scene.rs:287-307`). The controller seeds a `Ghost`
from that fragment:

```rust
struct Ghost {
    key: Cow<'static, str>,
    quads: Vec<Quad>,            // frozen from last live frame (scene-cache fragment)
    text: Vec<PositionedText>,
    anchor_bounds: Rect,         // last laid-out box → scale anchor + slide basis
    away: ViewTransition,        // resolved exit transition
    spring: Spring1D,            // current = 1.0 → target 0.0
    z_band: f32,                 // owning container's effective z (overlay band if any)
}
```

Capture happens in `set_root`, where both the old root and the still-warm cache
are available, *before* the cache prunes the removed key. **As built:** capture
runs before `build_layout_tree` — the rebuild's `finish_rebuild(&live_keys)`
evicts removed keys' fragments, the very primitives the ghosts freeze — so at
capture time `key_to_id` is stale and exits are detected by comparing the old
root's presence children against the **incoming root `View`'s own keys**
(sufficient because presence identity is explicit keys only; auto-keys aren't
assigned until build). `patch_subtree` capture is a **named follow-up** — the
driving use cases (lists, the overlay-resolver toast host) rebuild through
`set_root`. **Invariant:** presence-managed children are cacheable so a fragment
always exists to freeze; if none does (caching disabled / never rendered), the
exit **snaps** (graceful degradation, logged — never a silent no-op; see
CLAUDE.md "no silent caps").

**Render + GC.** `update_presence_animations(dt)` ticks each ghost's spring toward
0 and `retain`s `progress >= 0.01` — byte-for-byte the overlay rule
(`view_tree.rs:2668`). The ghost pass emits transformed frozen primitives until
drop.

**Re-entry mid-exit.** If a captured-ghost key reappears in the new tree, the
controller removes the ghost and seeds that key's **enter** spring from the
ghost's current progress (not from 0), so the view reverses from wherever it was.
Mirrors the overlay `is_closing → declared` cancel (`view_tree.rs:1257`).
**As built, two subtleties:** (1) the exit-aware prune deliberately keeps the
exiting key's settled `PresenceState` alive, so reconcile must reseed-from-ghost
on the *occupied*-entry path too — a live ghost for a live key **is** the
re-enter signal, whether or not the presence entry survived; (2)
`update_presence_ghosts` must run **after** `reconcile_presence` each frame,
since the re-enter seed reads the ghost's progress before the ghost is dropped
as redundant.

### Exit layout treatment (the graveyard)

The exiting view **leaves layout flow immediately** (default `ExitMode::Float`):
its slot collapses the same frame, survivors FLIP into the gap, and the ghost —
positioned by its frozen `anchor_bounds` — floats out independently. This is the
toast requirement and the natural consequence of ghosts being out-of-tree frozen
primitives.

`ExitMode::Collapse` (a list row that shrinks its slot before vanishing) is
**deferred**: it requires keeping the item in Taffy and animating its
height/width to zero — layout-size animation, a separate capability — rather than
freezing primitives. The `exit_mode` field reserves the API so adding it later is
not a breaking change. Calling it out explicitly per CLAUDE.md ("cut whole
capabilities cleanly").

### FLIP bounds — cache, capture, invalidate

Per presence key, `PresenceState.prev_bounds: Rect` holds the previous frame's
laid-out absolute box. Each frame, **after layout** (`compute_layout_with_text`):

1. For each current presence key, read its new bounds (`get_bounds`).
2. If `prev_bounds` exists and `new != prev` (beyond an epsilon): seed the move
   spring `current = prev − new`, `target = (0,0)`. The node renders at
   `prev` and glides to `new`.
3. Write `prev_bounds = new` for next frame.

Bounds are diffed in **layout space** (pre-`NodeTransform`), so an in-flight glide
never feeds back into detection. A new key has no `prev_bounds` → ENTER, not MOVE.

### State persistence + GC

- **Live springs + `prev_bounds`** (IC, keyed): persist across rebuilds for free
  (IC is external + key-stable). GC'd by extending `prune_animations`
  (`interaction_state.rs:506`) to drop a key only when it is absent from the tree
  **and** has no live ghost — the exit-aware guard the current retain lacks.
- **Ghosts** (tree): GC'd by the `retain(progress >= 0.01)` tick. Migrated across
  overlay rebuilds by `set_overlay` (next section).

### Overlay-content integration (constraint #4)

The toast stack lives inside an overlay layer (corner, high z, above modals).
`StandardResolver` rebuilds overlay content into a fresh `ViewTree::new` every
resolve; `set_overlay` migrates only the **layer** spring + pointer state by key.
For per-view presence to work there, per-view state must survive that inner-tree
rebuild **by key**.

**Chosen: option (a) — the engine migrates; the consumer does nothing.** It
splits cleanly because of where state lives:

- **Live springs + `prev_bounds` need zero migration.** They are in the single
  shared `InteractionContext` that the renderer already drives through every
  `overlay.tree` (`renderer.rs:1697`: `init_animations_from_tree(&overlay.tree…)`).
  Keyed by stable string, they survive the resolver's `ViewTree::new` exactly as
  hover/focus/ripple state does today (`set_overlay` comment, `view_tree.rs:2949`:
  "Interaction state is managed externally via InteractionContext, so it persists
  automatically").
- **Ghosts need one new migration line** in `set_overlay`, beside the existing
  spring/pointer migration (`view_tree.rs:2952-2977`): move the old layer tree's
  `presence_ghosts` onto the freshly built one. Same shape as the overlay
  spring/pointer migrations already there.

**As built (phase 7), migration alone wasn't enough — capture had to move
too.** Ghost *capture* lived only in `set_root`, which never runs on a
resolver-rebuilt tree, and the renderer generated overlay scenes through the
uncached walk, so no fragments existed to freeze even for a persistent overlay
tree driven via `overlay_mut().set_root()`. Two additions close it:
`set_overlay`'s replace branch diffs the outgoing tree's presence children
against the incoming tree and captures ghosts from the outgoing tree's warm
scene cache (with the same reduced-motion snap and already-ghosted dedup as
`set_root`), and the renderer's overlay pass generates each overlay tree's
scene through its own persistent cache. Dropped overlay layers also hand their
presence keys to the host tree so the interaction context can release them.

The result is **uniform**: presence works for any tree — main or overlay — and
toasts are not special-cased. (Option (b), requiring the consumer to drive a
persistent inner tree, is rejected: it special-cases the consumer and contradicts
the resolver's rebuild-every-frame model.)

### Hit-testing

`node_at` (`view_tree_hit_test.rs:25`) already inverse-transforms the test point
by the whole-tree `RenderTransform`. The substrate adds the symmetric per-node
fold in `node_at_recursive` (`NODE_TRANSFORM_PLAN.md` §2) so an entering/moving
view is hittable at its **rendered** position. Decisions:

- **Entering / moving views: interactive at rendered position** (the fold handles
  it). A user can click a toast mid-slide; the click lands where they see it.
- **Exiting ghosts: not interactive.** They are out-of-tree frozen primitives
  with no `ViewId`; `node_at` never visits them. A dismissed toast stops
  responding the instant it leaves — correct.
- **`opacity` does not gate hits** (matches CSS: `opacity:0` ≠ `pointer-events:none`).
  An item that has faded to 0 but not yet dropped is the ghost case (already
  non-interactive); a live faded-in-progress item stays clickable.

### Continuous-frame integration

The engine already ORs the per-frame animating flags to decide whether to keep
drawing (`update_animations` + `update_overlay_animations`). Presence adds one
term: `update_presence_animations(dt) -> bool` returns `true` while any live
spring animates or any ghost exists. `ViewTree::has_active_presence()` (ghosts
non-empty ∥ any presence spring animating) joins `has_continuous_animations`
(`view_tree.rs:2795`) in the redraw decision. When the last spring settles and the
last ghost drops, all flags read `false` and the loop idles — no spin.

**As built (phase 7):** `update_presence_animations` lives on
`InteractionContext` taking `(&mut ViewTree, dt)`, covers the tree's overlay
trees, and first drains the tree's exit records to release state for departed
keys — the piece that makes "the loop idles" true for a key removed
mid-animation (its frozen spring would otherwise report `is_animating()`
forever). `has_active_presence` also counts overlay-tree ghosts, and the
clipped frame path bypasses scroll content-layer caches while presence
animates, alongside the other per-frame animation sources.

### Reduced motion

No global motion plumbing exists (`MotionPreference` lives in
`platform/desktop/preferences.rs`; nothing in `src` consumes it outside that
file). Screen transitions honor it consumer-side via `ScreenTransitionStyle::None`
→ snap. Presence mirrors that: `reconcile` takes a `MotionPreference` (the app
sets it; default `NoPreference`). **As built (phase 7):** the preference is
stored on the `ViewTree` (`set_motion_preference`, propagated to overlay trees)
because exit suppression must reach `set_root`'s ghost capture, which never
sees the interaction context; the renderer and the per-frame composite read it
from the tree. Under `Reduce`:

- ENTER seeds **at identity** (no away-state) — appears instantly in place.
- EXIT **drops immediately** (no ghost) — disappears instantly.
- MOVE seeds offset `(0,0)` — snaps to new position.

Implemented by configuring the springs `INSTANT` (`Transition::INSTANT`,
stiffness 15800 → `Spring1D::update` snaps, `spring.rs:326`) and skipping ghost
capture — the same lever screen transitions and `resolve_presentation` already
pull.

### Scene-cache correctness

The fragment cache validates a replay by `(position, size, context_hash)`
(`view_tree_scene.rs:253-255`); opacity is not in that key. Two cases:

- **Offset/scale changes** (enter slide, move glide): position/size change →
  cache miss → regenerate with the live transform. Correct, and only for the
  ~300 ms the spring runs.
- **Pure in-place fade** (opacity only): position unchanged → stale replay risk.
  The controller marks every presence-animating key dirty
  (`scene_cache` invalidate) while its spring is active, so it regenerates each
  frame. Bounded: presence is transient and opt-in; this is the same "animating
  content isn't cached" rule continuous animations already imply.

---

## API surface

> This is the surface lumina-ui's toast host conforms to. Naming is this plan's to
> own; alternatives noted under [open decisions](#open-decisions-for-the-lead).

### Shared away-state vocabulary

`OverlayTransition` (`overlay.rs:186`) is **generalized/renamed to
`ViewTransition`** — the single away-state type for overlays, screen transitions,
and per-view presence (pre-1.0: rename, don't fork). Identical fields/methods:

```rust
pub struct ViewTransition {
    pub opacity: f32,         // at progress 0 (default 0.0 → fade in)
    pub scale: f32,           // at progress 0 (default 1.0)
    pub scale_anchor: [f32; 2], // default [0.5, 0.5]
    pub offset: [f32; 2],     // logical px at progress 0 (default [0,0])
}
// constructors carried over: fade(), scale(s), scale_and_fade(s), offset(x,y),
// with_offset, with_anchor, combined, is_identity, interpolate
// + slide-from-edge helper for the common toast case:
impl ViewTransition { pub fn slide(edge: Edge, distance: f32) -> Self; }
```

`OverlayLayer.entry_transition/exit_transition` change type to `ViewTransition`
(mechanical; same shape).

### Container opt-in

```rust
pub struct ChildAnimation {
    pub enter: ViewTransition,          // away-state for mounts
    pub exit: Option<ViewTransition>,   // None → enter reversed (overlay convention)
    pub spring: Transition,             // SMOOTH/SNAPPY/INSTANT/… → spring config
    pub layout: bool,                   // FLIP reflow on moves (default true)
    pub exit_mode: ExitMode,            // Float (default) | Collapse (deferred)
    pub stagger: f32,                   // per-index enter delay seconds (default 0.0)
}

impl ChildAnimation {
    pub fn new() -> Self;                       // fade enter, SMOOTH, FLIP on
    pub fn slide(edge: Edge, dist: f32) -> Self; // toast preset: slide+fade both ways
    pub fn enter(self, t: ViewTransition) -> Self;
    pub fn exit(self, t: ViewTransition) -> Self;
    pub fn spring(self, t: Transition) -> Self;
    pub fn layout(self, on: bool) -> Self;
    pub fn stagger(self, secs: f32) -> Self;
}

impl View {
    /// Auto-animate enter/exit/move for all keyed direct children.
    pub fn animate_children(self, spec: ChildAnimation) -> Self;
}
```

### Per-child overrides (optional)

```rust
impl View {
    pub fn transition_in(self, t: ViewTransition) -> Self;  // override container enter
    pub fn transition_out(self, t: ViewTransition) -> Self; // override container exit
    pub fn animate_layout(self, on: bool) -> Self;          // opt this child out of FLIP
}
```

### Engine entry points (driven by the app runner, like the overlay tick)

```rust
impl InteractionContext {
    /// The per-frame composite (as built, phase 7): release exited keys,
    /// reconcile, advance springs, tick ghosts — for `tree` AND its overlay
    /// trees, in the load-bearing order. Call once per frame after layout;
    /// OR the return into the redraw decision.
    pub fn update_presence_animations(&mut self, tree: &mut ViewTree, dt: f32) -> bool;

    // Fine-grained entry points the composite is built from:
    /// Detect enter/move, seed springs, refresh prev_bounds. After layout.
    pub fn reconcile_presence(&mut self, tree: &ViewTree, motion: MotionPreference);
    /// Advance live springs; write NodeTransforms; returns true while animating.
    pub fn update_presence(&mut self, tree: &mut ViewTree, dt: f32) -> bool;
}
impl ViewTree {
    /// Tick exit ghosts, drop settled. Returns true while any ghost lives.
    pub fn update_presence_ghosts(&mut self, dt: f32) -> bool;
    /// Live spring, or ghost here or in an overlay tree (as built).
    pub fn has_active_presence(&self, state: &InteractionContext) -> bool;
    /// Motion preference, honored by presence; propagated to overlay trees.
    /// On the tree so exit suppression reaches `set_root` (as built, phase 7).
    pub fn set_motion_preference(&mut self, preference: MotionPreference);
    pub fn motion_preference(&self) -> MotionPreference;
}
```

(Exit detection + ghost capture hook inside `set_root`/`patch_subtree`, where the
old tree + warm cache are available — not a public call. As built, `set_overlay`'s
replace branch is the same hook for resolver-rebuilt overlay trees.
`Renderer::layout_view_tree` auto-reconciles after layout, so a Renderer app's
only new per-frame call is `update_presence_animations`.)

---

## Worked examples

### A. Animated toast stack (the driving consumer)

```rust
// lumina-ui toast host (conforms to this API). One keyed child per toast.
fn toast_host(toasts: &[ToastModel]) -> View {
    let mut col = View::new()
        .key("toast-host")
        .style(Style::new().column().gap(8.0).items_end())
        .animate_children(
            ChildAnimation::slide(Edge::Trailing, 24.0) // slide in/out from right + fade
                .spring(Transition::SNAPPY)
                .layout(true),                            // survivors glide on dismiss
        );
    for t in toasts {
        col = col.child(
            View::new()
                .key(t.id.clone())                        // stable key = presence identity
                .child(/* icon + title + body, variable height */),
        );
    }
    col
}
```

Behavior, all from the engine: a new toast id appears → ENTER (slide+fade from
+24px right). A 3 s toast below a 10 s sticky one dismisses → its id drops from
the rebuilt tree → EXIT ghost slides/fades out at its last spot while the sticky
toast FLIPs up into the gap. Re-raising a just-dismissed id mid-exit → RE-ENTER
reverses it. Reduced motion → all instant. The host lives in an overlay; nothing
above is overlay-aware.

### B. Generic animated list (the parity payoff)

```rust
fn filterable_list(rows: &[Row]) -> View {
    let mut list = View::new()
        .key("list")
        .style(Style::new().column().gap(4.0))
        .animate_children(ChildAnimation::new().spring(Transition::SMOOTH)); // fade + FLIP
    for r in rows.iter().filter(|r| r.matches_filter) {
        list = list.child(View::new().key(r.id.clone()).child(row_view(r)));
    }
    list
}
```

Filtering out a row → EXIT fade; remaining rows FLIP to close the gap. Reordering
`rows` → every moved row FLIPs to its new slot. Inserting → ENTER fade + neighbors
FLIP. No per-widget animation code.

---

## Tests plan

Unit + lifecycle tests in the spirit of the overlay `is_closing` tests; visual
goldens for the rendered motion (mandatory for visual features, per CLAUDE.md).
**As built:** every group below is green. Mechanics as unit tests in
`layout/presence_tests.rs` (split out when `presence.rs` crossed the module
size limit); the lifecycle through the public flow — including the phase-7
pipeline (`update_presence_animations` settling to idle, mid-enter-removal
release, restored-key survival, reduced motion end-to-end via the tree
preference, `set_overlay` exit capture and reduce-snap, dropped/closed
overlay release, overlay-aware prune), the stacked-independent-lifetimes
case, and both hit-test cases — in `view_tree_tests.rs`; pixel exactness and
the multi-RTT clobber regressions in `tests/features/presence.rs`; the four
frame-series goldens in `tests/visual/animations.rs`.

**Substrate (if implemented here):** `NodeTransform` offset/scale/**opacity** in
render, hit-test, bounds; opacity accumulates to children; persistence by key
across `set_root`. (Behavioral unit tests *before* building on the assumption —
CLAUDE.md "validate assumptions with unit tests first".)

**Reconciliation lifecycle (no GPU):**
- enter detection: new key → enter spring seeded at away-state, target identity.
- exit detection: removed key → ghost captured from cache fragment; spring 1→0;
  dropped at `<0.01`; one extra frame of rendering after removal (the lingering).
- move/FLIP: sibling removed → survivor `prev_bounds ≠ new` → move spring seeded
  `old−new`; `prev_bounds` updated; settles to new (assert quad/`get_bounds`
  positions across ticks — not just images).
- re-enter: key returns mid-exit → ghost removed, enter seeded from ghost progress.
- stacked independent lifetimes: middle of three exits; outer two unaffected /
  FLIP correctly (the overlay "stacked-independent exit" test, per view).

**Persistence / GC:**
- live spring + `prev_bounds` survive a `set_root` rebuild by key.
- `prune_animations` keeps an exiting key while its ghost lives; drops it after.
- overlay path: per-view spring survives a resolver `ViewTree::new`; ghost
  migrates across `set_overlay` and finishes its exit.

**Reduced motion:** `Reduce` → enter at identity within one tick, exit removed
within one tick, move offset zero (mirror the lumina-ui reduced-motion exit test).

**Hit-test:** click on a mid-slide entering view hits it at rendered position; a
ghost is never hit; a faded-but-live view is still hit.

**Continuous-frame:** `has_active_presence` true while animating, false once
settled + ghosts gone (asserts the loop idles).

**Visual goldens (headless animation frames):** toast enter, middle-dismiss +
FLIP, list filter, reorder — via `dump_animation_frames` into
`tests/visual/animations.rs`, asserted with `GoldenTest::compare` against
committed baselines (the primary regression gate now that `927df8b` made
`tests/visual` compare rather than self-overwrite). Pair each with a deterministic
**pixel-sampling** assertion of the fade/slide math — model it on
`rtt_opacity_composites_over_nonblack_background` (`tests/features/rtt.rs`, added
in `d4d286c`): clear to a non-black color and assert the exact linear-space blend
`content*opacity + bg*(1-opacity)` at a sampled interior, so a dropped or wrong
opacity can't hide. If the group-opacity (RTT) path ships, add the overlapping-
translucent-children case that distinguishes it from per-quad premultiply.

---

## Implementation phases

1. **Substrate.** ✅ `87e8628`. `NodeTransform { offset, scale, opacity }` +
   render/hit-test fold + `accumulated_opacity` in `TraversalContext` + by-key
   persistence; `get_bounds` stays layout-space (the FLIP invariant);
   `accumulated_opacity` added to the scene-cache traversal hash. 14 validation
   tests.
2. **`ViewTransition`.** ✅ `0700eab` (generalize/rename `OverlayTransition`,
   retype `OverlayLayer`, add `slide`/`Edge`); moved from `layout/` to `api/` in
   `1c337ca` so `ChildAnimation` can name it without an api→layout dependency.
3. **Presence state + sampling.** ✅ `a5463d8` (`anchored_scale_offset` in
   `math/transform.rs`, proptested) + `1c337ca` (`PresenceState` in IC; `Ghost`
   on `ViewTree`; spring→`NodeTransform` sampling).
4. **Reconcile + tick + GC.** ✅ `1c337ca`. Enter/move detection post-layout;
   exit capture in `set_root` (**before** `build_layout_tree` — see
   [Capture](#exit-graveyard--capture-render-gc-re-entry); `patch_subtree`
   capture is a named follow-up); `update_presence`/`update_presence_ghosts`;
   `prune_animations` exit-aware; `set_overlay` ghost migration;
   `has_active_presence`. Stagger implemented here (per-index delay countdown in
   `PresenceState::tick` with mid-frame dt handoff; skipped on re-enter and
   reduced motion).
5. **Ghost render pass + fade compositing.** ✅ `9fdeaa3` + `6a697ed`.
   - **Ghost pass** (`9fdeaa3`): frozen primitives transformed by a
     `LayerTransform` from `away`+`progress`, emitted into the clipped scene
     after the live walk (stable z-sort keeps ghosts on top within their own
     band — the separate `z_band` field proved unnecessary and was dropped).
     Ancestor clips stay frozen in place (the clipping ancestors are live and
     haven't moved); scroll/content-cache routing keys and the text `view_key`
     are stripped (a ghost is render-only). Overlay trees get ghosts free —
     they generate through the same walk.
   - **Group-opacity fades** (`6a697ed`): a `NodeTransform` opacity `< 0.999`
     in an unclipped context lifts its subtree into a `FadeLayer` (full-alpha
     content, offset/scale folded); the renderer flattens it through
     `ViewTreeTargetPool` and `render_clipped_quads` blits it with the group
     opacity — main-tree layers after the main text phase, overlay layers
     after their overlay's phase. Past the pool cap, `acquire()` → `None` and
     the layer premultiplies back inline (byte-identical to the fold).
     MOVE/opaque transitions never touch RTT. One level flattens
     (`FadeCapture::{None, LiftRoot, Inside}`): nested fading descendants
     premultiply inside the outer layer. Clipped contexts and clip/mask/scroll-
     carrying content always premultiply — a clip can't ride a blit. Ghosts
     take the same fork, so a toast fades identically in and out; since
     fragments under a fading key now store full-alpha content, a view removed
     mid-fade seeds its ghost from the opacity captured at removal
     (`Ghost::captured_opacity`).
     **Superseded by `docs/completed/FADES_AS_FILTER_LAYERS_PLAN.md`:**
     every app root sits in a clipping viewport, so under the rule above no
     app fade ever flattened. A fade is now a layer-filter region with an
     opacity, composited in paint order: rectangle and rounded ancestor clips
     ride the composite; stencil clips, clips inside the subtree and filtered
     ancestors premultiply. `FadeLayer` is gone.
   - **As-built deviations:** (1) ghosts re-render their frozen content into a
     pooled target each frame instead of render-once-blit-many — correct and
     pool-bounded; the cross-frame ghost texture cache is a deferred cost
     optimization. (2) Exactness testing exposed a pre-existing blit flaw:
     transparent-cleared RTTs hold premultiplied alpha but `fs_copy` blended
     them as straight — `source_premultiplied` on `BlitUniforms` fixes it for
     fade composites; the whole-tree RTT and scroll blits likely want the same
     flag for translucent content (follow-up; left off to avoid golden churn).
   - **Scene-cache dirty-marking:** already covered — the keyed `NodeTransform`
     setters invalidate per animating frame, and the pure-in-place-fade
     freshness is asserted through the cached scene path.
6. **API.** ✅ `1c337ca` (folded into phase 4 — reconcile isn't testable without
   it): `animate_children`, `ChildAnimation`/`ExitMode`, per-child overrides
   (`transition_in`/`transition_out`/`animate_layout`) on an optional boxed
   `ViewPresence`; canonical `MotionPreference` moved to `api/` (desktop keeps
   `detect()`). Remaining: confirm the surface against
   [API surface](#api-surface) at the phase-9 report.
7. **Reduced motion + continuous-frame wiring.** ✅ `91bffb0`.
   - **One per-frame entry point:**
     `InteractionContext::update_presence_animations(&mut tree, dt) -> bool`
     drives release-exited-keys → reconcile → advance springs → tick ghosts,
     for the tree **and its overlay trees**; its return joins
     `update_animations` / `update_overlay_animations` in the redraw decision.
     `Renderer::layout_view_tree` additionally auto-reconciles after layout
     (main + overlays) so `has_active_presence` — now overlay-ghost-aware —
     is truthful immediately after a rebuild. The clipped frame path bypasses
     content-layer caches while presence animates.
   - **Motion preference lives on the tree** (`ViewTree::set_motion_preference`,
     propagated to overlay trees), not the interaction context, because exit
     suppression must reach `set_root`'s ghost capture, which never sees the
     context. Under `Reduce`, exits snap: the capture records the departure
     but freezes no ghost.
   - **Exits release their interaction state** (as-built addition): exit
     detection runs where the IC isn't reachable, so trees record departed
     keys (`presence_exited_keys`) and the IC drains them on its next
     presence tick, guarded by liveness anywhere in the tree family. Without
     this, a key removed mid-enter froze its spring with
     `is_animating() == true` forever and held the redraw loop open. Dropped
     overlays (settled close / `remove_overlay` / `clear_overlays`) absorb
     their tree's keys into the host record; `prune_animations` now sees
     overlay-resident views instead of GC'ing their state against the main
     tree only.
   - **Overlay rebuilds capture exits** (as-built addition, completing the
     [overlay-content integration](#overlay-content-integration-constraint-4)
     contract): the resolver builds overlay content into a fresh tree every
     resolve, so `set_root` never runs on it — `set_overlay`'s replace **is**
     that tree's rebuild. It now diffs the outgoing tree's presence children
     against the incoming tree and freezes ghosts from the outgoing tree's
     scene cache; to keep those fragments warm, the renderer generates
     overlay scenes through each overlay tree's own persistent cache
     (`generate_clipped_scene_for_overlay`, same scroll-key stripping as the
     uncached path). Before this, no production path left fragments for
     overlay exit capture to freeze — a dismissed toast could only snap.
8. **Tests + goldens.** ✅ `702b733` (+ `22fcccb`). Four frame-series goldens
   (10 frames each, 20 fps) through the headless clipped path driven by
   `update_presence_animations`: toast enter (staggered slide+fade),
   middle-dismiss + FLIP glide, list filter (two simultaneous in-place fade
   ghosts), reorder (pure FLIP). The stacked-independent-lifetimes and
   mid-slide hit-test cases landed as unit tests. The list-filter golden —
   the first frame ever holding **two** fade composites — exposed a
   pre-existing RTT deferred-write clobber (every
   `render_quads_and_text_to_texture` call wrote the shared rtt instance
   buffer, RTT text buffer, and RTT text viewport uniform at offset 0);
   fixed in `22fcccb` via the append-cursor pattern + per-pass uniform bind
   groups, with two GPU regression tests. The pixel-sampling fade-exactness
   assertions had already landed in phase 5's `tests/features/presence.rs`.
   **Discovered limitation (pre-existing, by the phase-5 flattenable rule):**
   text always carries its local overflow clip, and clip-carrying content
   premultiplies inline — so text-bearing subtrees take the per-quad fade
   path, never the group-opacity RTT flatten. Correct rendering, but group
   fade semantics currently apply only to text-free content; lifting local
   text clips into the flatten pass (the RTT text path already translates
   `clip_bounds`, but drops them when preparing instances) is a named
   follow-up.
9. **Report final API back; cross-link `lumina-ui/docs/TOAST_HOST_PLAN.md`.**
   ✅ Surface confirmed against [API surface](#api-surface); as-built
   additions: `InteractionContext::update_presence_animations`,
   `ViewTree::{set_motion_preference, motion_preference}`, and
   `has_active_presence` covering overlay ghosts. `reconcile_presence` /
   `update_presence` / `update_presence_ghosts` remain public as the
   fine-grained entry points the composite is built from.
   `lumina-ui/docs/TOAST_HOST_PLAN.md` is authored against this surface
   (host structure, frame-loop wiring, auto-dismiss keep-awake) and waits
   on this branch merging.

---

## Open decisions for the lead

1. **NodeTransform ownership/sequencing.** Implement the substrate (incl. opacity)
   as Phase 1 here, or land `NODE_TRANSFORM_PLAN.md` first and consume it? (Either
   way: one store. Recommend opacity be added to `NodeTransform` regardless, since
   it's the cascade's natural home and matches `RenderTransform`/`LayerTransform`.)
2. **Naming.** `animate_children` / `ChildAnimation` / `ViewTransition` vs.
   alternatives (`presence`/`AnimatePresence`, `LayoutAnimation`). Recommendation
   as written — `ViewTransition` reads correctly next to the existing
   `OverlayTransition` lineage.
3. **Rename vs. alias `OverlayTransition`.** Recommend rename to `ViewTransition`
   with a deprecated alias dropped before 1.0; confirm acceptable churn.
4. **Ghost capture source.** Scene-cache fragment (recommended; zero extra work)
   vs. on-demand regeneration of the exiting subtree at `set_root`. Confirm the
   "presence children are cacheable; else snap-exit" invariant is acceptable.
5. **`ExitMode::Collapse` timing.** Reserve the field now (recommended) and defer
   the layout-size-animation capability, or cut the field until built?
6. **Opacity mechanism for v1.** **RESOLVED — group opacity via RTT is the default
   fade semantic, with automatic per-quad-premultiply fallback past the
   `ViewTreeTargetPool` budget** (see [Cost model and the bounded
   fallback](#cost-model-and-the-bounded-fallback)). MOVE/opaque transitions never
   use RTT. Pool cap **stays at the default `max_active = 4`**: it covers
   toasts/modals/small lists exactly, and mass simultaneous fades — where the
   premultiply fallback's per-item difference is least perceptible — degrade
   gracefully rather than spending memory on exactness no one can see. Apps that
   want exact large-list fades can still raise it via `set_max_active`.

---

*Approved 2026-06-06; all phases (1–9) implemented 2026-07-02 (branch
`presence-layout-animation`). Named follow-ups, deliberately deferred:
`patch_subtree` exit capture (both driving use cases rebuild through
`set_root` / `set_overlay`); cross-frame ghost texture cache (ghosts
re-render into a pooled target per frame — correct, pool-bounded);
`source_premultiplied` for the whole-tree RTT and scroll blits; group-opacity
flattening for text-bearing content (text's local overflow clip currently
routes it to the per-quad premultiply fade); `ExitMode::Collapse`.*
