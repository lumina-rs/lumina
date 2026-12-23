# Interactive Gesture Follow-ups

> **Status:** Items 1–3 done; 4–7 proposed. Items surfaced by the on-device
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

**Regression this caused, found on-device 2026-07-24 and fixed (`13e1ece`).**
"Offer the scroll pipeline first when the drag shares the pan's axis" was
applied to *every* armed pan, and that killed **all edge swipes on touch** —
the navigation back-swipe included — while a desktop mouse kept working,
because only touch reaches this arbitration.

The rule's reasoning holds only for a pan that *blankets* a scrollable area: a
sheet's body pan covers its own list, position cannot tell the two gestures
apart, so the scroller goes first and the pan waits for the list's edge. An
edge-filtered pan is the opposite — it already disambiguated by where the press
landed, inside a strip the user had to aim for, so a scroller underneath has no
claim on the drag. `armed_pan_is_edge_filtered()` now exempts it and the
sheet-body rule is otherwise untouched (all eleven of its tests still pass).

What made it total rather than marginal: the app runner wraps every root in a
scroll viewport that consumes whenever content outgrows the window. On a
phone-shaped page that is always, so the wrapper ate every edge swipe in the
app. Nothing caught it because no fixture had that wrapper in it — the same
fixture-gap the postmortem behind items 1–2 is about, and the third instance of
it in this feature. `lumina-ui` now has one (`edge_swipe_survives_the_app_scroll_wrapper`).

**Adjacent, fixed** (`lumina-ui` `8ca12e1`): that wrapper consumed horizontal
scroll events although it only ever applied them vertically. A horizontal
wheel/trackpad scroll vanished, and on touch that `Consume` became
`ScrollDelivery::Consumed`, turning a contested *non-edge* horizontal pan (a
carousel body, a swipeable card — not covered by `13e1ece`'s edge exemption)
into `TouchMode::Scrolling` and starving it. The wrapper now claims only a
vertically-dominant event with room left to travel (`can_consume_vertical` on
the clamped offset); a horizontal-dominant event or one pinned at the vertical
bound propagates. That edge propagation is the same `Declined` contract §7 will
chain on, and the removed `content <= viewport` guard folds into
`can_consume_vertical`. Tested at runtime shape in `app.rs`'s `root_fill_tests`
(real `handle_scroll_event` for the axis/edge cases; a real `handle_touch` drag
proving a non-edge horizontal pan under the real wrapper claims the drag). Still
touch-path, so no on-device pass yet — the navigation demo has no horizontal
scroller to exercise it.

**Open:** nested scroll chaining — promoted to its own item (§7).

## 3. Edge-swipe-to-open (drawer)

**Problem:** the shipped gesture is dismiss-only. Android's nav-drawer
pattern opens from an edge swipe; users reach for it (device session:
"from the library page I'm supposed to swipe in from the left edge?").

**Status: DONE** — engine on `lumina` main (`9a64fb7`, `9c8a3fd`), widget on
`lumina-ui` main (`dbad774`).

**Design, as built** (the three open questions went to the lead; all three
answers below are theirs).

- *API shape: automatic, gated on the existing flag.* `.drawer()` arms an
  edge-open pan whenever `dismiss_on_swipe` is on — one flag for both
  directions, so a drawer you can swipe shut you can swipe open, and
  `.dismiss_on_swipe(false)` opts out of both. No new API surface.
- *Plumbing: the dismiss path, reused whole.* `InteractiveDismiss` already
  means `1.0` = open, so entry is that field from the other end. The open pan
  writes the *same* `drag`/`drag_release` signals, and the resolver maps
  translation against a **base progress** captured once per drag
  (`swipe_base`): `0` opening from closed (no prior overlay), `~1` dismissing
  from open, or a mid-animation grab's actual position — so one mapping,
  `base + (-sign · t)/extent`, serves both directions and the surface never
  jumps. No present-side finalize was needed: a release that falls short *is*
  a dismiss, and `finalize_swipe_dismiss` already flips `visible` and reports
  `Swiped`. The drawer therefore never rests half-open.
- *Precedence: the engine yields, nobody configures.* A declined `Begin` no
  longer ends the sequence — it re-arms the next edge-matching ancestor with
  the original press origin and replays the move against it, until one accepts
  or the chain runs out (`yield_pan_to_next_ancestor`). This is the pan mirror
  of §7's scroll chaining. With the drawer wrapping the stack
  (`nav.build().drawer(…)`), the nearer back-swipe is offered the drag first
  and its existing "no pop to make" decline hands it out to the drawer: **back
  where a pop exists, drawer at the navigation root**, with no per-app rule.

**No missing primitive after all — but two real engine gaps, both found by the
runtime-shape tests, not by reading.**

1. *The open-pan wraps the host; it may not ride it.* A view carries one pan
   config, and `NavigationStack::build()` returns the screen *with* its
   back-swipe attached, so `host.on_pan(…)` silently **replaced** back-swiping
   with drawer-opening. The wrapper is not packaging — its position as an
   ancestor is what encodes the precedence above.
2. *Capture had to outrank overlay routing* (`9c8a3fd`). An overlay tree
   holding capture already skipped hit-testing; the main tree holding it did
   not. So the drawer, presented at `Begin`, intercepted the very moves
   driving it from the next event on — the surface froze under the finger at
   progress 0. Fixed as the general invariant (capture owns the sequence until
   lift, whatever was since laid on top), which any main-tree gesture that
   presents an overlay mid-drag needed.

**Device-verified 2026-07-24** (Android Chrome via the wasm harness): edge-open
and back-swipe both confirmed working. Getting there needed one unrelated fix —
§2's scroll-first rule was swallowing every edge swipe on touch, see its entry —
found by temporarily instrumenting the engine's input path and rendering the log
on screen, since a phone has no reachable console. One round trip; the probe was
removed afterwards (`da4edbe`, reverted in `69ba738`).

**Tested at runtime shape**, per the items 1–2 postmortem: real `handle_touch`
against a real `NavigationStack` + `.drawer()` tree — open-at-root,
pop-on-deep-screen, and released-short-dismisses (`resolver.rs`, mod
`drawer_edge_open`), plus engine-level yield tests (`view_tree_events.rs`, mod
`pan_gesture`). Both gaps above were caught by these and would have shipped
green under recognizer-level tests. Touch-path only, so no golden; the
lumina-ui golden suite is broadly stale on main (128/136 failing before and
after this change, identical sets).

**Mismatched strip widths — fixed at the hand-off, not with a knob.** The
open-pan uses the default 20 px strip while an app may widen the back-swipe
strip for mobile browsers (the web demo uses 80 px). A press between the two
armed the back-swipe, was declined, and then reached nothing: the yield
re-tested the same press against the narrower number, and the band died.

The fix is that strip width stops being a per-recognizer filter at hand-off. A
pan filtering the **same side** as the declining one is now eligible however
narrow its own strip: width answers "is this an edge drag?", arming already
answered it for this side, and re-asking with a different recognizer's number
re-litigates a settled fact. A *different* side still passes its own filter, and
an edgeless decline certifies no side so everything behind it is filtered
normally. Net effect: the widest strip on a side defines that side's catch zone
and every recognizer on it participates. No second knob to keep in sync — the
correct width is a platform fact, not an app preference.

The same asymmetry has a second site: `arm_pan` returns at the first pan config
it finds whether or not the filter matched, so a *narrow* nearer strip shadows a
wider ancestor one (the reverse pairing). Left deliberately alone — that early
return is what lets a sheet's body pan shadow the stack's edge pan — and it is
unreachable today, since only the ancestor-side width is app-configurable.

**Still owned by §5.** Both strips are local guesses at one platform fact: how
much of an edge can actually receive presses. The real fix is a single resolved
edge inset per side, published by the engine from gesture-exclusion rects, after
which `back_swipe_edge_width` stops being an app-tuned number at all.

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
`resolved_direction()` — [`RTL_SUPPORT.md`](../completed/RTL_SUPPORT.md) Layer 4 covers
the wire-through, and the gesture plan's design anticipates it (one mapping
flip beside `trailing_sign`).

## 7. Nested scroll chaining (continuation of §2)

> **Built** as stage 2 of [`POINTER_BUBBLING_PLAN.md`](../completed/POINTER_BUBBLING_PLAN.md), on its hit-path
> walker, with two refinements recorded there: a gesture latches onto the scroller that takes it
> (chaining happens between gestures, not mid-fling), and `overscroll-behavior: contain` is
> `Style::contain_scroll`. The problem statement below is kept as the reason.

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
