# Frame Pacing Plan: FramePacer, Compositor Runner, Occlusion-Aware Idle

**Status:** COMPLETE. All 5 phases landed — FramePacer (`src/engine/pacer.rs`), the native `AppLoop` runner (`src/app_loop.rs`), lumina-ui `RunnerState` adoption (lumina-ui `src/app.rs`), the full example sweep (busy-poll extinct except the documented `benchmark` exception), and the docs pass.
**Created:** 2026-07-20
**Depends on:** nothing (61b9fc2 — the `frame().unwrap()` panic fix — already merged)

## Problem

Lumina promises zero-power idle (`PresentationMode::Mailbox` doc,
`src/backend/renderer.rs:158`: "Combined with idle suppression
(ControlFlow::Wait), there is no power waste") but does not own the machinery
that makes it true:

1. **No render-pacing authority exists in lumina.** `ControlFlow` appears in
   no `src/` file. The only idle-suppression primitive is
   `ActivityState` (`src/engine/activity.rs`), and only 1 of ~36 examples uses
   it (`grid_demo`). The rest run `ControlFlow::Poll` plus an
   unconditional `request_redraw()` at the end of every `RedrawRequested` —
   a full-rate busy loop even when nothing changes.
2. **Nothing is occlusion-aware.** `WindowEvent::Occluded` is handled nowhere
   in lumina or lumina-ui. The only occlusion handling is the reactive
   per-frame `RenderError::SurfaceOccluded` skip. A continuous animation
   renders full-rate into a fully hidden window; a Poll example spins acquiring
   an occluded surface forever.
3. **The pacing logic that does exist is duplicated and stranded.**
   lumina-ui's runner (`lumina-ui/src/app.rs`, `about_to_wait` cascade at
   ~1990–2052) implements a good Wait/WaitUntil idle policy — but it is
   occlusion-blind, its logic lives in a 2,800-line file lumina can't reach
   (dependency direction), and every lumina example photocopies its own
   `ApplicationHandler` instead.

Platform reality that shapes the design:

- winit delivers `Occluded(bool)` on **macOS/iOS/web only** — never on
  Wayland or Windows (winit 0.30 docs). macOS emits `Occluded(true)` at
  window open before first visibility (the source of the 61b9fc2 panic).
- wgpu on macOS returns `Occluded`/`Timeout` from `get_current_texture()`
  instead of blocking in `nextDrawable` (wgpu #4779). On Wayland, hidden
  surfaces stop receiving frame callbacks; on Windows, occlusion surfaces
  only via the acquire result.
- Therefore: **the event is authoritative where delivered; the surface
  acquire result is the inference fallback everywhere else — and the
  inference must self-clear**, because on Wayland/Windows nothing will ever
  announce "visible again."

## Design Overview

Three pieces, split along the compositor/toolkit boundary ("when is a frame
worth producing" = lumina; widget deadlines = lumina-ui):

```
┌──────────────────────────────────────────────────────────────┐
│ lumina-ui RunnerState            lumina examples / shells    │
│ (widgets, blink, tooltips,       (lumina::app_loop runner)   │
│  intervals — keeps its loop)                                 │
└───────────────┬──────────────────────────┬───────────────────┘
                │ feeds events+deadlines   │ owned by runner
                ▼                          ▼
┌──────────────────────────────────────────────────────────────┐
│ lumina::engine::FramePacer  (owns ActivityState + PacedClock)│
│   observe_window_event / observe_frame_result / decide()     │
└──────────────────────────────────────────────────────────────┘
```

### Piece 1: `FramePacer` (`src/engine/pacer.rs`)

The single decision point for "render now / wake later / sleep". Owns the
`ActivityState` (callers that hold their own today will delegate) and a
`PacedClock`.

```rust
pub struct FramePacer {
    activity: ActivityState,
    clock: PacedClock,
    visibility: Visibility,
}

enum Visibility {
    Visible,
    /// winit said Occluded(true). Authoritative; cleared only by
    /// Occluded(false) or user input reaching the window.
    HiddenByEvent,
    /// Inferred from a SurfaceOccluded/Timeout acquire. Self-clearing:
    /// decide() keeps a low-cadence heartbeat alive and each heartbeat
    /// frame retries the acquire; any window event also clears it.
    HiddenInferred { last_probe: Instant },
}

pub enum Pace {
    /// Call window.request_redraw() now.
    Render,
    /// Set ControlFlow::WaitUntil(instant). Fires app-logic deadlines
    /// (intervals, blink) and hidden-state probes — the wake does NOT
    /// imply a render; call decide() again on wake.
    WakeAt(Instant),
    /// Set ControlFlow::Wait.
    Sleep,
}

impl FramePacer {
    pub fn new() -> Self;
    pub fn activity(&self) -> &ActivityState;

    /// Feed every WindowEvent. Handles Occluded(bool) internally, marks
    /// input on interactive events (subsumes the manual mark_input calls),
    /// requests a frame on Resized/ScaleFactorChanged.
    pub fn observe_window_event(&mut self, event: &WindowEvent);

    /// Feed every frame result. SurfaceOccluded / SurfaceAcquire(Timeout)
    /// enter HiddenInferred; Ok clears any inferred hidden state.
    pub fn observe_frame_result<T>(&mut self, result: &Result<T, RenderError>);

    /// Seconds of *visible* time — the value to pass as `time` to
    /// Renderer::frame(). Frozen while hidden so continuous animations
    /// (rotate/pulse/breathe) don't teleport on reveal.
    pub fn time(&self) -> f32;

    /// The decision. `external_deadline` is the earliest wall-clock wake
    /// the caller needs regardless of pacing (intervals, cursor blink);
    /// pass None if there is none.
    pub fn decide(&mut self, inputs: DecideInputs) -> Pace;
}

pub struct DecideInputs {
    pub animations_active: bool,        // Engine::tick_animations() et al.
    pub has_continuous: bool,           // ViewTree::has_continuous_animations()
    pub external_deadline: Option<Instant>,
}
```

Decision table for `decide()`:

| Visibility | activity/animations | external_deadline | Result |
|---|---|---|---|
| Visible | needs_frame → true | — | `Render` |
| Visible | false | Some(t) | `WakeAt(t)` |
| Visible | false | None | `Sleep` |
| HiddenByEvent | anything | Some(t) | `WakeAt(t)` — logic fires, no render |
| HiddenByEvent | anything | None | `Sleep` — Occluded(false)/input wakes us |
| HiddenInferred, probe due | anything | any | `Render` — the probe *is* a frame; its acquire result resolves the state |
| HiddenInferred, probe not due | anything | any | `WakeAt(min(deadline, last_probe + HEARTBEAT))` |

Rules encoded by the type (each gets a unit test):

- **Hidden never renders.** Continuous animations and active springs do not
  produce `Render` while hidden. Pending activity is *not* consumed while
  hidden (`needs_frame` must not be called on the hidden path — it clears
  flags); it stays latched so the reveal frame renders immediately.
- **The clock pauses on hide, resumes on reveal.** `PacedClock` accumulates
  only visible time (`web_time::Instant` — wasm-safe). On reveal the pacer
  also flags that the caller should run `Engine::reset_after_idle()`
  (`src/engine/mod.rs:380` — exists today precisely to avoid tick bursts
  after sleep) so springs don't step a giant dt.
- **Inference self-clears.** `HiddenInferred` keeps a `HEARTBEAT` (1 s)
  probe alive; the probe frame's acquire either succeeds (→ Visible, render
  resumes) or re-arms the heartbeat. `HiddenByEvent` needs no heartbeat —
  Occluded(false) is guaranteed on the platforms that emit Occluded(true).
- **Event outranks inference.** An `Occluded(false)` while `HiddenInferred`
  clears it; a `SurfaceOccluded` while `HiddenByEvent` doesn't downgrade the
  state to inferred.
- **First frame always renders** (inherited from `ActivityState::new()`),
  including when macOS opens the window occluded — the latched
  `frame_requested` survives the hidden interval and fires on reveal.

`ActivityState` keeps its API; `mark_signals_dirty` / signal integration is
untouched. `Engine` is untouched except doc cross-references.

### Piece 2: Compositor-level runner (`src/app_loop.rs`, ~300 lines)

The thing 36 examples are photocopying: window + renderer + event loop +
pacer, with the demo reduced to two closures. Deliberately *not* the widget
runner — no tooltips, no scroll physics, no theme. Name it `app_loop` to
avoid colliding with lumina-ui's `app()`.

```rust
lumina::app_loop::AppLoop::new("Vibrancy Demo")
    .size(1280, 800)
    .on_event(|event, cx| { /* input → app state; cx.pacer, cx.renderer */ })
    .run(|frame| {
        // frame.time (PacedClock — already pause-aware)
        // frame.renderer, frame.size, frame.dt
        frame.renderer.frame(clear, frame.time)?
            .quads(&quads)
            .present()
    })?;
```

The runner owns, once, correctly:

- `EventLoop` creation, `ControlFlow` driven exclusively by `Pace`
  (`about_to_wait` = feed `decide()`, act on the result).
- Window/renderer init (`pollster::block_on(Renderer::from_arc_window)`);
  startup errors are captured and surfaced from `run`, never unwrapped.
- `observe_window_event` / `observe_frame_result` wiring — the
  `SurfaceOccluded` handling class of bug (61b9fc2) becomes impossible to
  re-introduce in an example.
- Frame-result classification: transient states silently skipped, real
  errors printed, never a panic.
- `event_loop.exit()`.

**Correction to the original Piece 2 plan (native-only, not wasm):** the web
target does *not* drive a winit event loop — it runs entirely through
`LuminaApp` + `requestAnimationFrame` + a canvas (`src/web/bridge.rs`, and
the `web_demo`/`rich_text_web` examples), with no `ApplicationHandler`
anywhere. A winit-based runner is therefore inherently native; building a
winit-on-wasm path would duplicate the existing first-class web runner and
design for a case that doesn't exist. `AppLoop` is gated
`#[cfg(not(target_arch = "wasm32"))]`. The cross-platform pacing primitive
is `FramePacer` (already compiles on wasm); occlusion-aware pacing for the
web path is a future `LuminaApp` concern, and the browser already throttles
hidden-tab rAF.

**Continuous animation:** the runner owns no spring/timer engine, so
`animations_active` is never set by it. Time-driven demos declare
`App::is_animating() -> bool`; the runner ORs it into `has_continuous`, so
the pacer gates it on visibility like any other frame driver. A paused demo
returns `false` and the loop genuinely idles — strictly better than the old
`ControlFlow::Poll` which spun even while paused. Demos advance their own
`anim_time` by the paced `FrameCx::dt`, which is zero across hidden
intervals, so animation freezes on both pause and occlusion with no
special-casing.

Out of scope for the runner (stated so it doesn't creep): multi-window,
custom surfaces (games embedding the Compositor keep using it directly),
anything ViewTree-specific. ViewTree examples still call
`tree.generate_quads()` inside `render` — the runner doesn't need to know.

### Piece 3: lumina-ui adoption

`RunnerState` stops owning pacing policy and consumes the pacer:

- Replace its `ActivityState` field with `FramePacer`; existing
  `self.activity.*` call sites delegate through `pacer.activity()`.
- `window_event` forwards every event to `observe_window_event` (its manual
  `mark_input` calls collapse into that).
- The `about_to_wait` cascade keeps its lumina-ui-specific inputs — rebuild-
  dirty check, blink/tooltip/interval deadlines merged via the existing
  `earliest_wake` — but the *decision* becomes one `pacer.decide()` call with
  `external_deadline = earliest`. The rebuild-dirty fast path maps to
  `pacer.activity().request_frame()` before deciding.
- `continuous_redraw` mode stops meaning `ControlFlow::Poll`; it means
  `has_continuous = true` every cycle. Visible behavior is identical
  (Mailbox present blocks at refresh rate); hidden behavior becomes correct
  (stops rendering) instead of a busy loop.
- Frame results flow into `observe_frame_result`.
- Timebase: wherever `RunnerState` computes elapsed time for `frame()`, use
  `pacer.time()`.

Behavioral guarantee: when the window is visible, every existing lumina-ui
test and demo behaves identically — the pacer's Visible column reproduces
today's cascade exactly. Occlusion is purely additive.

## Phases

### Phase 1 — FramePacer + PacedClock (lumina)

1. `src/engine/pacer.rs`: `PacedClock` first (pure, tiny), then `FramePacer`
   per the design above. Export from `src/engine/mod.rs` + `src/lib.rs`
   beside `ActivityState`.
2. **Unit tests before wiring anything** (validate-assumptions rule; all
   pure logic, no window needed):
   - Every row of the decision table.
   - Hidden-never-renders with continuous animations active.
   - Activity latched (not consumed) across a hidden interval → reveal
     frame renders.
   - Clock: hide at t=2s, stay hidden 10s, reveal → `time()` ≈ 2s and
     advances again; reset-after-idle flag raised exactly once per reveal.
   - Heartbeat: `HiddenInferred` yields `WakeAt` ≤ 1s; successful acquire
     clears; failed acquire re-arms.
   - Event-outranks-inference transitions (both directions).
   - macOS open-occluded sequence: `Occluded(true)` before first render →
     no render; `Occluded(false)` → immediate render.
3. `cargo test --features testing --lib` green; wasm compile check
   (`cargo check --target wasm32-unknown-unknown` with the usual feature
   set); no-text config check.

### Phase 2 — Compositor runner (lumina)

1. `src/app_loop.rs` per the sketch. Desktop first; wasm path compiles and
   runs the canvas init sequence (verify with one wasm example build).
2. Extract the runner's decision plumbing so it is testable without an event
   loop: a `LoopStep` function `(pending events, pacer, callbacks) → actions`
   unit-tested for the render/skip/exit paths; the winit shell around it
   stays thin and untested by unit tests (that's what the example run
   verifies).
3. Port **vibrancy_demo** and **backdrop_demo** as the proof (they are the
   busy-poll exemplars and already this plan's origin). Verify with
   `./scripts/capture_example.sh` + MCP: renders identically, and process
   CPU drops to ~0% when fully occluded / stays sane when hidden
   (`top -pid` spot check on macOS).

### Phase 3 — lumina-ui adoption

1. Swap `ActivityState` → `FramePacer` in `RunnerState` per Piece 3.
2. Run the full lumina-ui suite against it (worktree pairing rule: lumina
   branch + lumina-ui branch as siblings). All existing tests must pass
   unchanged — any diff is a bug in the pacer's Visible column, not a test
   to update.
3. Add lumina-ui-side tests only for the new seam: occluded → interval
   callbacks still fire, no render requested; reveal → one immediate frame.

### Phase 4 — Example migration sweep (lumina)

Mechanical but large; do it as one sweep so the busy-poll pattern is
extinct, not endangered:

1. Migrate all Poll-based examples to `AppLoop` (audit list: materials
   showcase/comparison/gallery, optical_materials, high_refresh, state
   demos, hdr, refractive_glass, ripple, breakout, desktop_compositor, text
   demos, …). Examples whose point is showing manual Compositor integration
   (`desktop_compositor`, foreign-texture) may keep hand-rolled loops but
   gain `FramePacer` + occlusion handling directly — the primitive is the
   requirement, the runner is the convenience.
2. `grid_demo` migrates off hand-wired `ActivityState` to the
   runner (it shrinks the most — it was the diligent one).
3. Each migrated example: build + launch spot check (capture script);
   the demos with FPS counters must still hit their visible-state numbers.
4. Delete the now-dead per-example boilerplate; examples README note.

### Phase 5 — Truth in docs (DONE)

1. Rewrote the `PresentationMode::Mailbox` idle-suppression comment to
   describe the actual mechanism (FramePacer + app_loop runner), not an
   aspiration. (`src/backend/renderer.rs`)
2. CLAUDE.md gained an "Event Loop & Frame Pacing" section pointing native
   examples at `AppLoop`. **Correction to the original item 2:** the WASM
   init lore does *not* move into the runner — `AppLoop` is native-only (the
   web path is `LuminaApp` + rAF, no winit loop), so the WASM section stays
   as-is and the new section cross-references it.
3. README: occlusion-aware zero-power idle is now a listed capability under
   the Linux/SteamOS section (battery story).

## Test Matrix

| Surface | How |
|---|---|
| Pacer decision table, clock, heartbeat | Unit tests (Phase 1) — pure logic |
| Runner loop step | Unit tests on extracted `LoopStep` (Phase 2) |
| Visible-behavior regression | Full lumina + lumina-ui suites, unchanged baselines |
| Real occlusion (macOS) | Manual: launch example, cover window fully, watch CPU; uncover, animation resumes without jump |
| Wayland inference path | Manual on Linux box: hidden workspace → heartbeat cadence in logs |
| wasm | `cargo check --target wasm32-unknown-unknown`; one `--release` wasm example smoke |
| Feature matrix | no-text config + `--features testing` in CI as today |

Golden tests: none required — no pixel output changes. The reveal-resume
behavior (no animation teleport) is asserted numerically in Phase 1 clock
tests, per the behavioral-verification-before-golden rule.

## Decisions Taken (flag if you disagree)

- **Heartbeat cadence 1 s** for `HiddenInferred`. Cheap (one failed acquire
  per second), bounds worst-case reveal latency on Wayland/Windows to 1 s
  only when the compositor doesn't wake us sooner (any input/expose event
  clears immediately, which is the common path).
- **Clock pauses during hidden** rather than catching up. Catch-up is right
  for FLIP-style layout animation but wrong for ambient rotate/pulse; pause
  is the safe default and matches what the eye expects on reveal. If a
  future consumer needs wall-clock-locked animation it can keep its own
  clock — the pacer doesn't forbid it.
- **`HiddenByEvent` sleeps with no heartbeat.** Trusts winit's guarantee of
  a matching `Occluded(false)`. If a platform bug ever strands us, any input
  event also clears hidden state, so the failure mode is "idle until
  touched", not a hang.
- **Runner is additive, not mandatory.** Compositor-embedding users (game
  engines, shells) get `FramePacer` as a standalone primitive; nothing about
  `Compositor`/`Renderer` changes shape.

## Open Questions (project-lead input wanted)

1. **iOS resource semantics.** winit maps `Occluded(true)` to
   `applicationDidEnterBackground`, whose contract is "free resources", not
   just "stop drawing". Scope here is pacing only; a future
   suspend/resume-resources hook on the runner is named but not designed.
   OK to defer?
2. **Wayland frame-callback-driven continuous animation** (render on
   `pre_present_notify` cadence instead of self-clocked) is the fully-native
   endgame for Wayland pacing. It's a separate protocol-level effort and is
   deliberately out of scope here — the pacer's Visible column leaves room
   for it (swap what drives `Render` re-arming). Agreed to keep out?
3. **`AppLoop` naming/placement** — `src/app_loop.rs` at crate root vs
   `src/engine/`. It orchestrates engine + backend + platform, so root
   module proposed.
