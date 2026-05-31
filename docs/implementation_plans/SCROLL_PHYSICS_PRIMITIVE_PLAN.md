# Scroll Physics Primitive — Relocate `ScrollState` into Lumina as `Scroller`

**Status:** ✅ Stage 1 complete — merged to `main` (lumina + lumina-ui), 2026-05-31. Stage 2 still proposed.
**Date:** 2026-05-30
**Repos touched:** `lumina` (gains the primitive + the fix), `lumina-ui` (becomes a reader)

> **Stage 1 shipped.** The physics lives in `lumina/src/layout/scroll.rs` as
> `lumina::Scroller` (with `OverscrollMode`); `ScrollEvent.momentum` is
> reconstructed in `view_tree_winit.rs` and replaces the dead predicate; lumina-ui
> re-exports `Scroller`/`ScrollState` and rewires its widgets to `apply_event*`.
>
> The momentum reconstruction was then refined against a **ground-truth macOS
> trackpad trace** — the gap-only heuristic sketched below proved insufficient — which
> surfaced and fixed three issues beyond the original overscroll runaway:
> - **delta gate** — a re-touch mid-glide is no longer misread as momentum (a
>   touch-down begins at ~0 movement, momentum begins at the flick's velocity), so a
>   reversing drag isn't dropped at an edge (the felt "halt");
> - **once-only velocity zero** — OS momentum disables our integrator at the
>   momentum-begin, not every frame, so the bounce spring isn't restarted (a sawtooth jitter);
> - **absorb latch** — a stream that overshoots is absorbed for its remainder, so the
>   spring's return in-bounds isn't shoved back over by leftover momentum (a second, delayed bounce).
>
> Deterministic tests (injectable clock) replay the captured streams. Stage 2
> (engine-managed scrolling) remains future work.

## Summary

The scroll *physics* — momentum, velocity estimation, rubber-band overscroll, and
the bounce spring — currently lives in **lumina-ui** (`src/widgets/list.rs`, ~900
lines). It belongs in **Lumina**: it is "how things move," not "what users touch,"
and Lumina already owns every adjacent piece (the `ScrollEvent`, the winit
translation that produces it, `spring_step`, and the `ViewTree` offset application
it ultimately writes to). The physics is the one part of the loop sitting a layer
too high.

This plan:

1. Relocates the physics state machine into Lumina as a primitive, `lumina::Scroller`.
2. **Fixes a long-standing overscroll bug at its source** by adding a real
   OS-momentum signal (`ScrollEvent.momentum`) reconstructed in Lumina's winit
   layer, replacing a dead heuristic in lumina-ui that can never fire.
3. Rewires lumina-ui's scroll/list widgets to *read* the primitive, keeping the
   scrollbar visuals, theme glue, and reactive wiring where they belong.

The bug fix and the relocation are coupled because the correct home for the fix
(the event source) is exactly the boundary this refactor establishes.

---

## Motivating bug: runaway overscroll

### Symptom

In `scroll_demo` (and any `Bounce`-overscroll scroll view), flicking past the top
edge on a macOS trackpad overscrolls to **~−100px** and holds there for the length
of the momentum glide before springing back. The rubber band is meant to cap a
normal drag at **~−23px**.

There are two regimes, and only one obeys the rubber band:

| Regime | What drives the offset | Overscroll depth |
|---|---|---|
| **Active drag** (finger down) | `apply_delta` → rubber-band compresses it | **−23px** ✓ (intended) |
| **OS momentum** (finger up) | `apply_delta` → *accumulates unbounded* into `raw_offset` | **−106px** ✗ (bug) |

### Root cause: a guard that can never fire

`AxisState::apply_delta` (`lumina-ui/src/widgets/list.rs:833`) tries to detect
OS-provided momentum so it can stop feeding it past the edge and let the bounce
spring take over:

```rust
// list.rs:833
let is_os_momentum = precise && phase == ScrollPhase::Unknown;
```

```rust
// list.rs:835-849 (Bounce arm)
let is_overscrolled = self.raw_offset < 0.0 || self.raw_offset > max_scroll;
if is_overscrolled && is_os_momentum {
    // intended: drop the delta, let the spring bounce back
} else {
    self.raw_offset += delta;               // accumulates with NO bound but the rubber band
    self.sync_display_offset(max_scroll, viewport_size);
}
```

The intent is correct; the predicate is **dead code**. Lumina's winit translation
never produces `ScrollPhase::Unknown` for a real trackpad event:

- `lumina/src/layout/view_tree_winit.rs:285-290` maps `winit::TouchPhase`
  exhaustively to `Started / Moved / Ended / Cancelled`. `Unknown` is only the
  default for synthetic / mouse-wheel events.
- winit's macOS backend (`winit-0.30.12 .../macos/view.rs`, `scroll_wheel`) maps
  momentum events by `momentumPhase`: `Began → Started`, `Changed → Moved`,
  `Ended → Ended` — all `PixelDelta`, so `precise = true`.

So every post-lift momentum event arrives as `(precise = true, phase = Moved)`,
`is_os_momentum` is **always false**, the guard is skipped, and momentum deltas
pour into `raw_offset` for the whole glide (~0.5s). The rubber band faithfully maps
that deep raw offset (~−270px) to ~−100px of display. It is "consistent" because a
full flick always dumps a similar amount of momentum past the edge.

The code comment at `list.rs:831` ("these arrive as precise events with Unknown
phase on macOS") is simply factually wrong about the platform. That single false
assumption is the entire bug.

### Evidence

A deterministic probe replayed the exact macOS event stream through the public
`ScrollState` API (active `Started`/`Moved` to ~−23px, `Ended`, then a decaying
`Started`→`Moved`×N momentum stream interleaved with `tick()`):

```
== Phase 1: active drag UP past the top edge (finger on trackpad) ==
after Moved(-30)       offset =   -23.31   velocity =      0.00   <- rubber band cap
after Ended (lift)     offset =   -23.31   velocity =  -1200.00

== Phase 2: OS momentum glide (finger UP) interleaved with tick() ==
momentum #00 d=-20.0   offset =   -32.82   velocity =      0.00
momentum #12 d=-6.4    offset =   -86.95   velocity =      0.00
momentum #24 d=-2.1    offset =  -101.16   velocity =      0.00   <- the "~100px"
after momentum Ended   offset =  -106.54   velocity =    -33.43

Active-drag overscroll peak  :   -23.31 px  (matches the intended ~23)
Overall overscroll peak      :  -106.54 px  (matches the reported ~100)
```

`velocity` sits at **0 for the entire glide** — the depth is not the spring
overshooting; it is momentum deltas being *applied as position* instead of
*absorbed*. Both numbers reproduce exactly. (The probe was a throwaway; it becomes
the deterministic regression test in this plan — see Testing.)

### Secondary latent bug (fix alongside)

`AxisState::tick`'s in-bounds momentum branch (`list.rs:1053-1064`) writes the
display offset straight from the raw offset:

```rust
self.raw_offset += self.velocity * dt;
// ...
self.offset = self.raw_offset;   // line 1063 — no rubber band
```

When *our own* momentum (the non-macOS fallback path) carries `raw_offset` across
the edge in a single frame, that frame shows an uncompressed offset before the next
tick's spring catches it — a one-frame jump past the rubber-band envelope. It does
not cause the −100px (that is pure OS-momentum accumulation), but it is the same
class of "raw leaks into display" error and should be corrected in the move:
overscrolled frames must always route through the rubber-band display mapping.

---

## Why this belongs in Lumina

lumina-ui's own rule of thumb: *"If it's about what users interact with, it's
lumina-ui. If it's about how pixels reach the screen, it's Lumina."* Momentum decay,
velocity estimation, rubber-band curves, and bounce springs are mechanics — the same
category as `spring_step`, which already lives in `lumina/src/math/spring.rs`.

Lumina already owns the entire rest of the scroll loop:

- **Event in:** `ScrollEvent` / `ScrollPhase` (`lumina/src/api/events.rs`) and the
  winit translation (`lumina/src/layout/view_tree_winit.rs:274-303`).
- **Spring math:** `spring_step` (`lumina/src/math/spring.rs:192`).
- **Offset out:** `ViewTree::set_scroll_offset_by_key`,
  `set_scroll_offset_current_by_key`, `tick_scroll_offsets`
  (`lumina/src/layout/view_tree.rs:1546-1677`).
- **Clipping / content-size / RTT cache** for `Overflow::Scroll`.

The state machine that turns the event into the offset is the missing middle. With
it in Lumina, the momentum fix lands at the source (the winit layer can populate
momentum directly), and every future consumer — not just lumina-ui — inherits
correct physics.

---

## Current boundaries (what's where today)

All within `lumina-ui/src/widgets/list.rs` unless noted:

| Lines | Item | Nature | Destination |
|---|---|---|---|
| 632–668 | physics constants (`DECELERATION_*`, `RUBBER_BAND_COEFFICIENT`, `VELOCITY_*`, `MAX_MOMENTUM_VELOCITY`, glow consts) | physics | **→ lumina** |
| 678–683 | `ScrollSample` | physics | **→ lumina** |
| 691–1109 | `AxisState` (the engine: rubber band, momentum, spring, velocity estimation) | physics | **→ lumina** |
| 1125–1529 | `ScrollState` (two-axis facade over `AxisState`) | physics | **→ lumina** (renamed `Scroller`) |
| `theme/mod.rs:1001` | `ScrollOverscroll` enum (`Bounce`/`Clamp`/`Glow`) | pure behavior enum | **→ lumina** as `OverscrollMode` |
| 63–146 | `ScrollbarState` (opacity, hover, drag, fade timing) | widget/visual | **stays** |
| 154–240 | `ScrollbarConfig` (theme-derived colors/metrics) | widget/theme | **stays** |
| 242–483 | `scrollbar_view` (+ horizontal variant in `scroll_view.rs`) | widget | **stays** |
| 616–624 | `ScrollAxis` enum | shared | **stays** in lumina-ui, re-used (small; not worth moving) |
| 1571–2253 | `ScrollController` (physics glue + scrollbar fade + `ThemeContext` + rebuild detection) | hybrid | **stays**, wraps `Scroller` |
| 2259+ | `ListView`, `SelectionState`, `ListItem` | widget | **stays** |

The physics block has **no lumina-ui dependencies**: `AxisState`/`ScrollState` use
only `spring_step` (lumina), `ScrollPhase` (lumina), `web_time::Instant`, and the
`ScrollOverscroll` enum (moves with them). `ScrollController` is the only piece that
touches `ThemeContext` — which is exactly why it stays in lumina-ui.

---

## Target design

### `lumina::Scroller`

New module `lumina/src/layout/scroll.rs`, beside `view_tree` (which applies offsets)
and `view_tree_winit` (which produces events). It is the relocated `ScrollState`,
renamed for a less generic engine-level name:

```rust
let mut scroller = Scroller::new().with_overscroll(OverscrollMode::Bounce);
scroller.set_bounds(content_w, viewport_w, content_h, viewport_h);

scroller.apply_event(&scroll_event);   // reads delta / precise / phase / momentum
scroller.tick(dt);                     // momentum decay, rubber band, bounce spring
let (x, y) = scroller.offset_2d();     // widgets just read this
```

- `apply_event(&ScrollEvent)` is the new primary entry point: the scroller reads
  the delta, `precise`, `phase`, **and `momentum`** straight off the event, so
  consumers stop re-deriving direction (`scroll_up_amount()`) and momentum at the
  call site. The lower-level `apply_delta(delta, precise, phase)` / axis variants
  remain for non-event callers (programmatic scroll, tests).
- `tick(dt)` uses the bounds it already stores (today's `ScrollState::tick`
  redundantly re-takes `content`/`viewport` — drop those params).
- Accessors unchanged: `offset()`, `offset_x()`, `velocity()`, `glow_vertical()`,
  `glow_horizontal()`.

### `OverscrollMode`

Move the `Bounce`/`Clamp`/`Glow` enum down to `lumina` (it is pure behavior, no
theme data). lumina-ui's `theme::ScrollOverscroll` becomes
`pub use lumina::OverscrollMode as ScrollOverscroll;` — identical variants, so theme
code and the `Theme::scroll_overscroll()` method are untouched.

### `ScrollEvent.momentum` + the winit lifecycle reconstruction

Add one field:

```rust
// lumina/src/api/events.rs
pub struct ScrollEvent {
    // ...existing...
    /// True if this event is OS-provided post-lift momentum rather than an active
    /// finger drag. On macOS this is reconstructed from the event lifecycle because
    /// winit collapses NSEvent.momentumPhase into plain TouchPhase. Defaults false.
    pub momentum: bool,
}
```

winit discards the one field that would make this trivial (`momentumPhase`), so
Lumina reconstructs it from **event ordering, timing, and movement** in
`view_tree_winit.rs` — the only place that sees the full, ordered phase stream.
macOS emits momentum as a `Started` (momentumPhase `Began`) immediately after the
finger-lift `Ended`, then `Moved`s until a final `Ended`.

The decisive signal — ground-truthed against a real trackpad, after timing alone
proved insufficient — is the **first-event delta**. A touch-down `Started` reports
~0 movement (observed ≤4px); a momentum-begin `Started` already carries the flick's
velocity (observed ≥60px). Timing alone fails because a *reversing re-touch* also
trails the previous glide's `Ended` within the gap, yet must stay an active gesture;
the delta gate is what separates them.

State added to the winit handler: `scroll_momentum: bool`, `last_scroll_phase`,
`last_scroll_at: Instant`.

```text
on MouseWheel -> ScrollEvent (compute `momentum` before dispatch):
  gap = now - last_scroll_at
  delta_mag = hypot(delta_x, delta_y)
  match phase:
    Started:
      // momentum-begin trails a lift AND already carries the flick's velocity;
      // a touch-down / reversal trails it too but begins at ~0 movement.
      scroll_momentum = (last_phase == Ended)
                        && (gap < MOMENTUM_BEGIN_GAP)            // ~100ms (generous)
                        && (delta_mag >= MOMENTUM_BEGIN_MIN_DELTA) // ~8px (the real gate)
    Moved:
      scroll_momentum = scroll_momentum            // carry
    Ended:
      momentum_flag = scroll_momentum              // finger-lift carries false;
      scroll_momentum = false                      // momentum-end carries true, then clears
    Cancelled:
      scroll_momentum = false
  event.momentum = scroll_momentum && precise      // momentum is always precise
  last_scroll_phase = phase; last_scroll_at = now
```

`Scroller` then replaces the dead predicate with the real signal:

```rust
let is_os_momentum = event.momentum;   // was: precise && phase == ScrollPhase::Unknown
```

**Resulting behavior (the fix):** in-bounds OS momentum scrolls normally
(`momentum` events apply until the edge); once overscrolled, momentum events are
dropped and `tick`'s bounce spring eases the ~−23px active-drag overshoot back to
0. In-bounds momentum past the edge no longer accumulates. This is precisely what
the original guard intended.

**Scroller-side momentum handling (refined from the trackpad trace).** OS momentum
drives position directly and never feeds velocity estimation. Two subtleties the
trace exposed:

- *Disable our integrator once, not per event.* The active finger-lift `Ended` arms
  a fallback velocity (for platforms with no OS momentum). On macOS the OS stream
  supersedes it, so the momentum-begin (`Started`) zeroes velocity **once** — re-zeroing
  on every momentum event restarts the bounce spring ~60×/s (a visible sawtooth).
- *Absorb the overshoot.* A flick streams momentum for ~0.5s. The bounce spring can
  return the offset in-bounds while the stream is still arriving, which would shove it
  back past the edge — a second, delayed bounce. So once a stream overshoots, an
  `momentum_absorbed` latch drops the remainder of *that* stream (reset at the next
  momentum-begin or any active gesture).

### Secondary bug fix

In the relocated `tick`, overscrolled frames must route through the rubber-band
display mapping rather than `self.offset = self.raw_offset`. Concretely: when
`raw_offset` is outside `[0, max_scroll]`, set `offset` via
`display_offset(max_scroll, viewport)` (the rubber-band map), never the raw value —
closing the one-frame raw leak on the own-momentum fallback path.

---

## What stays in lumina-ui

### `ScrollController`

Stays. It is the reactive/widget glue: it owns the `Signal<ScrollState>` (now
`Signal<Scroller>`) plus `Signal<ScrollbarState>`, resolves auto-hide/fade from
`ThemeContext`, runs rebuild detection, and reads viewport/content bounds out of the
laid-out tree (`update_bounds`). Its physics calls (`tick`, `apply_delta`) delegate
to the wrapped `Scroller`. Public API is unchanged, so its many consumers
(`scroll_view`, `list`, `table`, `tree_view`, inspector/profiler panels) don't move.

### Scrollbar visuals + theme mapping

`ScrollbarState`, `ScrollbarConfig`, `scrollbar_view`, the glow overlay views in
`scroll_view.rs`, and the `ScrollAxis` enum stay. The scroller exposes glow
intensities; the widget renders the gradient overlays from them (already structured
this way).

### Re-export strategy (no consumer churn)

- `pub use lumina::Scroller;` and `pub use lumina::Scroller as ScrollState;`
  (alias retained pre-1.0 so the ~20 files importing `ScrollState` compile
  unchanged; can be retired later).
- `pub use lumina::OverscrollMode as ScrollOverscroll;` from the theme module.
- Physics constants (`DECELERATION_*`, etc.) re-exported from lumina-ui where
  currently public.

Consumers to verify compile after re-export (from a repo-wide search):
`app.rs`, `widgets/{scroll_view,list,table,tree_view}.rs`,
`example_scenes/{scroll_demos,list_demo,tree_demo,widgets_demo}.rs`,
`theme/{mod,ember,solstice}.rs`, `tools/{inspector,profiler,property}_panel.rs`,
and the `examples/*` scroll/list demos.

---

## Migration plan

### Stage 1 — Relocate physics + fix the bug at the source (this pass)

**Lumina**

1. Add `OverscrollMode` (`Bounce`/`Clamp`/`Glow`) — likely in `layout/scroll.rs`.
2. Create `layout/scroll.rs`: move `ScrollSample`, `AxisState`, the physics
   constants, and `ScrollState` (→ `Scroller`). Apply the secondary-bug fix
   (overscrolled frames use the rubber-band display map).
3. Add `apply_event(&ScrollEvent)`; simplify `tick(dt)` to use stored bounds.
4. Add `ScrollEvent.momentum` (default `false`; update the `Default`/builder so
   existing constructors keep compiling) and the winit lifecycle reconstruction in
   `view_tree_winit.rs`. Swap the `is_os_momentum` predicate to read `event.momentum`.
5. Export `Scroller` / `OverscrollMode` from `lumina::lib` (and `api` as fitting).

**lumina-ui**

6. Delete the moved code from `list.rs`; re-export `Scroller` (+ `ScrollState`
   alias) and `OverscrollMode` (as `ScrollOverscroll`).
7. Point `ScrollController` at the wrapped `Scroller`; have the `scroll_view`
   `on_scroll` handler call `apply_event` where it currently hand-derives delta +
   direction.
8. Compile-check all consumers; run the suite + scroll/list golden tests.

**Risk:** low. Mechanical move of dependency-free code; behavior changes only where
intended (momentum now absorbed at the edge). `ScrollEvent` gains a defaulted field
(additive). Blast radius is contained by the re-exports.

### Stage 2 — Engine-managed scrolling (follow-up; north star)

The fullest expression of "widgets just read it": Lumina auto-manages a `Scroller`
per `Overflow::Scroll` view — creating it on first scroll, ticking it during
animation, and applying the offset itself via the existing
`set_scroll_offset_current_by_key`. Widgets would set `Overflow::Scroll` + an
overscroll mode and *read* `tree.scroll_offset(key)` only when they need it (e.g. a
scrollbar thumb). This deletes the boilerplate every consumer copies today — the
`on_tick` / `after_layout` / `after_tick` / `after_build` quartet in
`scroll_demo.rs:61-84`.

This touches Lumina's event/animation loop and the bounds-measurement flow, so it is
deliberately a **separate pass** after Stage 1 has settled. Out of scope here beyond
naming it as the destination.

---

## Testing

- **Deterministic regression test** (Lumina, `layout/scroll.rs` tests): formalize
  the probe — replay `Started`/`Moved`→`Ended`→momentum-`Started`/`Moved`×N→`Ended`
  and assert the post-`Ended` overscroll peak stays within the active-drag rubber-
  band envelope (no momentum accumulation past the edge). Requires injectable time:
  the physics uses `web_time::Instant` for the grace period and velocity window, so
  thread a clock/`now` parameter (or a small `Clock` seam) through `apply_delta`/
  `tick` instead of `Instant::now()`. This also removes the real-`sleep` dependency
  the throwaway probe needed.
- **Momentum-detection unit tests** (winit layer): feed phase/timing sequences and
  assert `event.momentum` for: clean flick, slow drag (no momentum), and the
  back-to-back-flick edge case.
- **Behavioral check:** `scroll_demo` on a real trackpad — overscroll caps near
  −23px and springs back; in-bounds momentum still glides; `Clamp`/`Glow` modes
  unaffected.
- Existing scroll/list golden tests must stay green (visuals unchanged).

---

## Open decisions (with recommendations)

- **Naming.** `lumina::Scroller` with a retained `ScrollState` alias in lumina-ui.
  *Recommended* over keeping `ScrollState` in Lumina — `Scroller` reads as an engine
  primitive and won't be confused with `ScrollEvent`/`ScrollPhase`.
- **Scope.** Stage 1 now; Stage 2 (engine-managed scrolling) as a follow-up.
  *Recommended* — Stage 1 fixes the bug and relocates the tooling at low risk; Stage
  2's event-loop changes deserve their own pass.
- **Dual momentum sources, selected by capability not OS.** Two momentum sources
  coexist: our own velocity-momentum (estimated at `Ended`, integrated in `tick`)
  and consumed OS momentum. Which one drives a given gesture is decided *per gesture
  from the event stream*, never by a platform `cfg`: the physics always arms the
  estimated-velocity fallback at finger-lift, and if a momentum-begin event arrives
  it supersedes it. So a source that emits OS momentum uses it; one that doesn't
  falls back — and a source whose behavior changes (e.g. a future Linux/Windows
  compositor that starts emitting momentum) is picked up automatically, no code
  change. macOS is simply the source that emits OS momentum *today*. The signal is
  layered by confidence and "unifies upward": an authoritative platform flag (winit
  exposing `momentumPhase`, if it ever does) would slot in *above* the shape-based
  reconstruction, both writing the same `ScrollEvent.momentum`, with `Scroller`
  unchanged. The detector is biased toward false-negatives (miss → graceful
  fallback) over false-positives (misread active drag → the halt), which is what
  makes deferring to it across unknown future sources safe.

## Known limitation

Because winit collapses `momentumPhase`, `momentum` is *reconstructed*, not read.
With the delta gate, the gap-only misclassification (every reversal trailing a glide
within ~100ms) is gone. The one remaining ambiguity is a re-touch whose **first event
already moves ≥`MOMENTUM_BEGIN_MIN_DELTA`** within the gap of a glide's `Ended` —
i.e. slamming the trackpad mid-motion the instant momentum ends. It's far rarer than
the every-reversal misread the gap-only heuristic produced, and the impact is one
event treated as momentum. The principled fix would be upstream winit exposing
`momentumPhase`; the delta-gated reconstruction is the pragmatic stand-in until then.
