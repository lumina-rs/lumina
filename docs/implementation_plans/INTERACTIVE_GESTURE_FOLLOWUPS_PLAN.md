# Interactive Gesture Follow-ups

> **Status:** Item 1 done; 2–6 proposed. Items surfaced by the on-device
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
