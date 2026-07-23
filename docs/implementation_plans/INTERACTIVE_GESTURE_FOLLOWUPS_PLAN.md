# Interactive Gesture Follow-ups

> **Status:** Proposed, not started. Items surfaced by the on-device
> verification of
> [`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`](../completed/INTERACTIVE_GESTURE_TRANSITION_PLAN.md)
> (2026-07-23, Android Chrome via the `navigation_demo_web` wasm harness).
> Ordered by priority. Items are independent; none blocks another.

---

## 1. Tint/WGSL validation in CI (not gesture-specific — highest priority)

**Problem:** native naga does not run WebGPU's uniformity analysis, so a
shader that calls `fwidth`/`dpdx`/`dpdy`/`textureSample` in non-uniform
control flow ships green through the whole native test suite and every
golden, then fails WGSL validation on **every WebGPU browser** at pipeline
creation. This happened: the interior-fill-elision early return (an SDF
fast path) made all downstream flow non-uniform, and a later border-coverage
`fwidth` broke the entire sdf pipeline on web (fixed in `1242959`). The CI
feature matrix builds wasm but never validates shaders against Tint.

**Direction:** a CI step that validates each composed shader with a
Tint-equivalent validator. Options, in order of fidelity:
- `naga` with its uniformity analysis enabled (it has one; check coverage
  against Tint's — if sufficient, this is a pure-Rust test target:
  `cargo test shader_uniformity`),
- Dawn's standalone `tint` CLI in CI (exact-Chrome semantics, but a C++
  toolchain dependency — weigh against the no-C-deps-in-core rule; CI-only
  tooling may be acceptable),
- a headless-Chrome smoke that creates every pipeline (heaviest, also covers
  device-lost paths).

Whatever the validator, it must see the **composed** shader text (after the
prelude system), not the raw files.

## 2. Sheet/drawer pan vs. inner touch drag-scroll coordination

**Problem:** the dismiss pan covers the whole presented surface and steals at
a 5 px axis threshold — below the 8 px touch slop — so a scrollable list
inside a sheet can never be touch-drag-scrolled: the sheet drags instead.
Touch drag-scroll exists (`TouchMode::Scrolling`), so this is a live conflict,
merely invisible in today's demos (no scrollable sheet content).

**Direction:** iOS-style coordination — the inner scroller owns the drag
until it is at its content edge in the dismiss direction; only then does the
surface pan claim it. Mechanically: the recognizer's threshold race needs an
"is there a scrollable under the press that can scroll in this direction?"
consult, or the surface pan's threshold rises above `TOUCH_SLOP` when the
press lands on a scrollable. Design before code — this is the hard one.
The grabber must always drag the sheet regardless.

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
