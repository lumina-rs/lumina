# Interactive Gesture Follow-ups

> **Status:** Items 1 and 2 done; 3–7 proposed. Items surfaced by the on-device
> verification of
> [`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`](../completed/INTERACTIVE_GESTURE_TRANSITION_PLAN.md)
> (2026-07-23, Android Chrome via the `navigation_demo_web` wasm harness).
> Ordered by priority. Items are independent; none blocks another.

---

## 1. Tint/WGSL validation in CI (not gesture-specific — highest priority)

**Status: DONE** — `tests/wgsl_web_validation.rs`, run by CI's `wasm` job.

**Problem:** native naga does not run WebGPU's uniformity analysis, so a
shader that calls `fwidth`/`dpdx`/`dpdy`/`textureSample` in non-uniform
control flow ships green through the whole native test suite and every
golden, then fails WGSL validation on **every WebGPU browser** at pipeline
creation. This happened: the interior-fill-elision early return (an SDF
fast path) made all downstream flow non-uniform, and a later border-coverage
`fwidth` broke the entire sdf pipeline on web (fixed in `1242959`). The CI
feature matrix builds wasm but never validates shaders against Tint.

**Resolution.** The first option — naga with its uniformity analysis enabled
— is not available to a library consumer, which the plan's ordering assumed
it was. naga *has* the analysis and it is correct, but `valid/analyzer.rs`
opens with `const DISABLE_UNIFORMITY_REQ_FOR_FRAGMENT_STAGE: bool = true`,
and that constant zeroes the `DERIVATIVE` and `IMPLICIT_LEVEL` bits of
`UniformityRequirements` themselves. Every requirement set is empty, so the
enforcement site never fires. It is a private const with no feature flag or
public switch: `ValidationFlags::all()` accepts every violation, verified
against seven hand-written cases (derivative and `textureSample`, each inside
a non-uniform `if`, after a non-uniform early return, after a `discard`,
after a loop break, and through a helper function) plus the real `1242959`
regression, which naga also accepted. Only a fork could re-enable it.

Tint is therefore the only validator, and it is reached most cheaply through
a browser rather than a C++ toolchain. `tests/wgsl_web_validation.rs` serves
`src/backend/shaders/*.wgsl` over an ephemeral loopback port (WebGPU needs a
secure context), runs headless Chrome against a page that calls
`createShaderModule` + `getCompilationInfo()` per shader — module creation is
where WGSL validation happens, so no pipeline or bind-group layout has to be
reconstructed — and POSTs the diagnostics back. std-only, ~1.3 s, no new
dependency. A second test compiles a deliberately non-uniform shader and
requires it to be *rejected*, so a browser or harness change cannot make the
gate pass vacuously.

It found a live one on first run: `sdf_text.wgsl`'s `sample_atlas_safe`
early-returned before its `textureSample`, and its shadow call site sat
inside a per-fragment `if`. SDF text (`text-sdf`) was broken on every browser.
Fixed in the same change; 290 goldens pixel-identical.

The plan also assumed a prelude/composition system that does not exist — each
`.wgsl` is a complete module included verbatim by exactly one pipeline, so
validating the files validates what ships. If that changes, the harness has
to validate the composed text.

## 2. Sheet/drawer pan vs. inner touch drag-scroll coordination

**Problem:** the dismiss pan covers the whole presented surface and steals at
a 5 px axis threshold — below the 8 px touch slop — so a scrollable list
inside a sheet can never be touch-drag-scrolled: the sheet drags instead.
Touch drag-scroll exists (`TouchMode::Scrolling`), so this is a live conflict,
merely invisible in today's demos (no scrollable sheet content).

**Status: DONE** — engine on `lumina` main, widget on `lumina-ui` main
(`scroll_view` returns `Propagate` at its content edge).

**The conflict was total, not marginal.** The 5 px / 8 px gap is not the
mechanism — the scroller was never offered the gesture at all. `drive_pan_move`
runs on *every* pointer move, including those inside the slop, so the pan
claimed at 5 px before `resolve_touch_drag` ever ran; and once there, an armed
pan returned before the scroll offer was reached. That early claim was
deliberate (`1250da0`): offering to the scroll pipeline first let a blocking
overlay swallow the movement, because `handle_scroll_event` returned `true` for
"an overlay was under the finger" — it discarded the inner tree's result
entirely. Two bugs propping each other up.

**Who answers "the scroller is at its edge".** Not the engine. It mirrors
scroll offsets for hit-testing and scene generation, but lumina-ui stores the
offset on a *content wrapper child* while the viewport is its parent, so "the
offset applied to container C's content" has no general definition; a geometric
bounds-union needs a whole-subtree walk that virtualized lists defeat anyway.
The widget owns `Scroller` with real bounds and already has a channel to say
so — `EventResult`. It just always returned `Consume`, even pinned at a bound.
So: `Scroller::can_consume_vertical/horizontal` (judged on the *clamped*
offset, so a rubber-band bounce is not mistaken for room), and `scroll_view`
returns `Propagate` when it cannot move. A third-party scroller that keeps
claiming still scrolls and merely cannot hand off — strictly safer than
today's "can never scroll".

**Design, as built.**
- `TOUCH_SLOP` becomes the arbitration point for touch: a pan armed from a
  touch press gets `with_threshold_floor(TOUCH_SLOP)`, so it cannot settle the
  contest by having a smaller number. The slop test is inclusive for the same
  reason.
- At the slop, when the drag's dominant axis is the armed pan's axis, the
  movement is offered to the scroll pipeline first and the pan waits. Every
  other case keeps the pan's priority, so `1250da0` stays fixed — and it now
  stays fixed honestly, because `handle_scroll_event` reports what *consumed*
  rather than what was routed. Blocked-but-unconsumed is a real state.
- While the scroller consumes, the pan's origin tracks the finger
  (`PanInteraction::rebase`), so the scrolled distance never counts toward its
  threshold. The first move the scroller declines is the first the pan
  measures: the sheet picks up the drag where the list stopped, in one gesture,
  and moves only after the finger travels the threshold *past* that point.
  Reversing back into available content rebases again — no dead zone, no
  latch, no hand-back machinery, no extra `TouchMode`.
- A scroll steal now cancels the pressed child's press without ending gesture
  arbitration (`cancel_press_everywhere`). The full pointer cancel disarmed the
  very pan that was deliberately waiting.
- The grabber needs no special case: nothing scrollable sits under it, so the
  scroll offer declines and the pan claims immediately.
- A *declined* scroll is not a *missing* one: the touch layer distinguishes
  `ScrollDelivery::{NoTarget, Declined, Consumed}`. A standalone list pinned at
  its edge keeps the sequence (the finger can reverse) instead of falling to a
  dead `Owned` pointer drag; only `NoTarget` — no scroll container under the
  finger at all — goes to the pressed view. This is what makes it safe for
  `scroll_view` to `Propagate` at an edge with no pan above it.

**Open:** nested scroll chaining — promoted to its own item (§7).

## 3. Edge-swipe-to-open (drawer)

**Problem:** the shipped gesture is dismiss-only. Android's nav-drawer
pattern opens from an edge swipe; users reach for it (device session:
"from the library page I'm supposed to swipe in from the left edge?").

**Direction:** an edge pan whose completion **presents** rather than pops:
`PresentExt`-level registration of an edge-open gesture that drives the
overlay's entry `animation_progress` interactively (the engine's
`interactive_dismiss` already runs both directions; the missing piece is a
pan armed while the overlay is *closed*, i.e. on the main tree, plus a
resolver mapping into an entering layer). Collides with the NavigationStack
back-swipe on the same edge — the drawer should win where registered
(nearest-pan-config-wins already gives an in-sheet pan priority; here both
live on main-tree ancestors, so precedence needs a rule).

**Design-first — decide before coding.** Trace the flow, then put the open
questions to the project lead (`AskUserQuestion`) rather than picking:
1. *API shape.* Is the edge-open gesture implicit in `.drawer(edge, &visible,
   content)`, or opt-in (a builder flag / separate modifier)? Auto matches the
   Android expectation but sharpens the collision in (3).
2. *Where the open-pan lives.* The dismiss pan (`attach_dismiss_pan`,
   lumina-ui `overlay/resolver.rs`) is on the drawer's *own* surface, which
   exists only while presented. Opening needs a pan on the *host* view's edge,
   armed while closed, that flips `visible` and drives entry progress 0→1.
   `InteractiveDismiss { progress, released }` (lumina `layout/overlay.rs`)
   already means `1.0` = open, so entry is the same field from the other end —
   but the resolver's `pending_swipe_decisions`/`finalize_swipe_dismiss` path
   only finalizes *dismiss* today; decide whether presenting-side needs its own
   finalize, or the spring settling to open suffices.
3. *Precedence.* `NavigationStack` attaches a `Leading`-edge back-swipe to every
   screen (`nav/stack.rs`), the same edge a leading drawer opens from, and
   `arm_pan` (lumina `layout/view_tree_events.rs`) takes the nearest ancestor —
   tree-position-dependent, so it needs an explicit rule.

**Watch for a missing primitive.** The whole dismiss architecture assumes the
pan lives on a surface that *exists*. "A pan armed while the overlay is closed"
may not be a wiring job — it may be an engine primitive we don't have (an edge
pan on the main tree that instantiates a layer on threshold). If it is, **name
it and bring the direction back to the lead** rather than working a surface into
existence just to hang a pan on it. Leading with the real primitive over an
approximation is the standing rule here.

**Test at runtime shape.** Drive real `handle_touch` against a real tree — every
gesture bug so far lived in the gap between recognizer state and the input path
(see the postmortem behind items 1–2). The nav-back-swipe collision must be
tested with both a `NavigationStack` and a drawer on the leading edge, not the
recognizer in isolation. Touch-path only, so no golden.

## 4. Rubber-band overdrag

**Problem:** dragging a surface past its resting point (sheet upward, leading
drawer rightward) pins progress at 1.0 and the surface simply stops following
the finger — reads as "dead" (device session feedback). iOS rubber-bands.

**Direction:** overdrag maps through a resistance curve (e.g.
`x / (1 + x/k)`) into a small offset past rest, springing back on release.
Engine-side: `InteractiveDismiss.progress` could carry values > 1.0 with the
overlay transform applying the resistance; or the resolver clamps but emits a
separate overdrag offset. Small, pure feel-polish; goldens for the curve.

## 5. Platform edge-zone reality (native Android)

**Problem:** mobile browsers and OS gesture navigation own the outermost
~20–30 px, which is why `back_swipe_edge_width` exists (the web demo uses
80 px). Native Android can do better: apps may reclaim edge zones via
`setSystemGestureExclusionRects`.

**Direction:** when `ANDROID_SUPPORT_PLAN.md` reaches its input phase, the
platform layer should publish gesture-exclusion rects for views with
edge-filtered pan configs (the engine knows every armed edge strip). Belongs
in that plan's driver work; recorded here so it isn't lost.

## 6. RTL edge resolution

Already tracked: `PanEdge::Leading` resolves LTR until the engine exposes
`resolved_direction()` — [`RTL_SUPPORT.md`](RTL_SUPPORT.md) Layer 4 covers
the wire-through, and the gesture plan's design anticipates it (one mapping
flip beside `trailing_sign`).

## 7. Nested scroll chaining (continuation of §2)

**Problem:** `deliver_scroll_internal` stops at the *first* scrollable
ancestor. When that scroller declines — pinned at the edge the drag pushes
toward — the event goes nowhere, so an inner list at its top cannot scroll
the page behind it. The web platform does this by default
(`overscroll-behavior: auto`); its absence reads as a scroll that inexplicably
sticks. Invisible today only because no shipped demo nests two scrollers on
the same axis.

**Direction:** on `ScrollDelivery::Declined`, resume the ancestor walk from
the declining container rather than returning — offer the event to the next
scrollable ancestor, and so on, until one consumes or the walk runs out
(`NoTarget`). The tri-state signal §2 introduced is exactly what the loop
branches on; the widget contract (`Propagate` at the edge) is already in
place, so this is engine-only. Watch: the walk is over *scrollable ancestors*
(`find_scrollable_ancestor` already climbs from the hit node), and a chained
event must carry the same phase/precise/momentum so the outer scroller's
physics see a coherent gesture, not a lone `Moved`. `overscroll-behavior:
contain` (a scroller that refuses to chain — modal bodies, map widgets) is
the natural knob once the walk exists; a per-container `Style` flag, defaulting
to chaining.

**Not to be confused with §2's hand-off.** §2 hands a *touch* drag from a
scroller to a *pan recognizer* (sheet dismiss). This chains a *scroll* from
one scroller to another, on every input source including the mouse wheel.
Different targets, same `Declined` signal.
