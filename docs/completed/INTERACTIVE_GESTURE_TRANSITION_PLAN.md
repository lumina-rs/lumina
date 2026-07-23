# Interactive Gesture Transitions (swipe-back + swipe-to-dismiss)

> **Status:** **IMPLEMENTED + DEVICE-VERIFIED** (2026-07-23). All four phases
> shipped: lumina main `f5c4c16` (spring mode + pan recognizer) with
> device-session fixes `1242959`/`1250da0`; lumina-ui main `f8b1270`
> (back-swipe tentative commit + sheet/drawer swipe-dismiss). Verified with
> real touch on Android Chrome via the `navigation_demo_web` wasm harness.
>
> **Implementation notes — where the build deviated from this plan:**
> - Drag signals carry **pixels**, not progress-units: handlers don't know the
>   slide width / surface extent; the resolvers own the conversion where the
>   viewport / layout box is known.
> - Gesture Begin needs a **reactive bridge** (`NavPath::pending_rev`): the
>   tentative commit deliberately mutates nothing observable, so without it no
>   rebuild runs and the registration never reaches the resolver.
> - Completion returns **`Keep` until the commit's rebuild lands** — an
>   interactive pop's live tree still shows the origin at settle; clearing
>   immediately flashes it for a frame (the discrete path commits up front and
>   never hits this).
> - The dismiss pan rides a **filling keyed wrapper**, not the app's content
>   view: the gesture must cover the whole presented box, and the engine
>   migrates in-flight pans across per-frame `set_overlay` rebuilds by key.
> - The touch state machine gives an **armed pan first claim** before the
>   scroll-pipeline offer — a fast swipe's first move jumps past the touch
>   slop, and a blocking overlay would otherwise swallow it as a "scroll".
> - `NavigationStack::back_swipe_edge_width` exists because mobile browsers
>   and OS gesture navigation own the outermost ~20–30 px of the screen.
>
> Follow-ups: [`INTERACTIVE_GESTURE_FOLLOWUPS_PLAN.md`](../implementation_plans/INTERACTIVE_GESTURE_FOLLOWUPS_PLAN.md).
>
> This was the larger half of the remaining navigation/presentation runtime
> work; the smaller, self-contained half is
> [`OVERLAY_EXIT_ANIMATION_PLAN.md`](OVERLAY_EXIT_ANIMATION_PLAN.md). Realizes
> [`SCREEN_TRANSITION_PLAN.md`](../implementation_plans/SCREEN_TRANSITION_PLAN.md) Phase 4's
> interactive-swipe bullet and lumina-ui `docs/NAVIGATION_PLAN.md` (→ "Deferred —
> Interactive swipe-back").
>
> **Problem:** two navigation affordances — interactive **back-swipe** (drives a
> `ScreenTransition`) and sheet/drawer **swipe-to-dismiss** (drives an
> `OverlayLayer`) — both need to drive a spring's progress *directly from a drag*
> and then hand off to the spring on release. Today every spring in the engine is
> time-driven toward a fixed target; there is no way to set progress from a drag,
> start a transition paused, or recognize an edge pan. And the navigation runtime
> commits *immediately* on a pop (Model B), which is wrong for a gesture that may
> rebound.
>
> **Solution:** three coordinated primitives. (1) An **interactive spring mode**
> for `ScreenTransition` and `OverlayLayer` dismissal — begin paused, `set_progress`
> from the drag, `release(velocity)` to complete or cancel. (2) An engine
> **pan-gesture recognizer** with edge/axis filtering and velocity estimation,
> built on the existing pointer-capture path. (3) A lumina-ui **tentative commit**
> — defer the actual navigation mutation to gesture completion, leaving the
> instant-commit path intact for discrete navigation.

---

## Problem statement

### Two consumers, one missing coupling

| Consumer | Drives | Completion = | Cancel = |
|----------|--------|--------------|----------|
| Interactive back-swipe | `ScreenTransition` progress | pop committed | stay on current screen |
| Sheet/drawer swipe-to-dismiss | `OverlayLayer` dismiss progress | overlay dismissed | overlay snaps back open |

Both are the same interaction: a finger drags a spring-backed progress value, and
on lift the spring finishes the gesture (complete) or undoes it (cancel),
carrying the finger's velocity so a fast flick completes a short drag. The only
differences are *which* spring is driven and *what* completion means.

### Why the engine can't do this yet

Three gaps, each verified against the current code:

1. **Springs are time-driven only.** `Spring1D` (`src/math/spring.rs:262`)
   exposes `set_target` + `update(dt)` + `snap_to_target`; `current` and
   `velocity` are public fields but there is no method to *set* the position from
   a drag mid-flight or to seed velocity for a release fling. `ScreenTransition`
   (`src/layout/screen_transition.rs:275`) configures its spring to target `1.0`
   at construction and only ever advances toward it via `tick(dt)` — there is no
   paused start and no `set_progress`.

2. **No pan-gesture recognizer.** Pointer **capture** exists
   (`EventResult::ConsumeAndCapture` / `Release`, `src/api/events.rs:192-196`;
   `ViewTree::captured_view`, preserved across rebuilds, `view_tree.rs:203,
   581-625`), and `split_view`'s divider drag
   (lumina-ui `src/widgets/split_view.rs:335-366`) is the precedent — but there is
   no reusable recognizer that filters on a starting edge, tracks an axis, and
   estimates release velocity. (`src/api/drag.rs` is drag-*and-drop* with typed
   payloads and drop targets — a different gesture.) `PointerEvent`
   (`src/api/events.rs:32`) carries no timestamp, so velocity must be estimated
   where frame time is available: the engine. And the recognizer *must* live in
   engine dispatch, not in the pan view's own handlers: pointer-down routes to
   exactly one view — the topmost interactive view at the point
   (`interactive_view_at`, `handle_pointer_event_internal`) — and
   `EventResult::Propagate` does not re-dispatch to ancestors. A press on a
   list row at the leading edge would never reach the screen container's
   handler.

3. **Navigation commits immediately (Model B).** A discrete `pop()` mutates the
   stack, advances `committed_top`, fires `on_disappear`/`on_appear`, and moves
   focus *the moment the diff is observed* (lumina-ui `NavigationStack::build` →
   `commit_navigation`), then animates over the already-live destination. Correct
   for a button, wrong for a cancellable gesture: a back-swipe that rebounds must
   not have committed, fired lifecycle hooks, or moved focus.

The three gaps are independent additions; none breaks an existing path.

---

## What we build on

- **`Spring1D`** (`src/math/spring.rs`) — `current` / `velocity` / `target`
  public, `set_target` / `update` / `snap_to_target`, and the `> 5000` stiffness
  snap (`spring.rs:326`). Interactive mode adds two setters; the integrator is
  unchanged.
- **`ScreenTransition`** (`src/layout/screen_transition.rs`) — `role_progress`,
  `draw_order`, `tree_for`, `tick`, the `TransitionState` enum, and the
  `away_state`/interpolation render path. Interactive mode adds a paused start, a
  `set_progress`, a `release`, and a `Cancelled` outcome.
- **`OverlayLayer`** (`src/layout/overlay.rs`) — `animation_spring`,
  `animation_progress`, `is_closing`, and the
  spring-to-`0`-then-remove exit (`update_overlay_animations`,
  `view_tree.rs:2561`). Swipe-to-dismiss drives `animation_progress` directly,
  then releases into the existing closing path. Builds directly on
  [`OVERLAY_EXIT_ANIMATION_PLAN.md`](../completed/OVERLAY_EXIT_ANIMATION_PLAN.md) — the exit
  animation *is* the release tail of the gesture.
- **Pointer capture** — `ConsumeAndCapture` / `Release` and `captured_view`,
  preserved across the per-frame rebuilds (`view_tree.rs:581-625`) so a drag that
  started on a view surviving the rebuild keeps receiving moves. The recognizer
  packages this; it does not reinvent it.
- **The resolver protocol** (`ScreenTransitionResolution::{Begin, Keep, Clear}`,
  `screen_transition.rs:397`; applied in `compute_layout_with_text`,
  `view_tree.rs:1181-1189`) — interactive mode adds `Drive` and `Release` arms,
  symmetric with the existing three.
- **`NavPath` pending record** (lumina-ui `src/nav/path.rs`) — `PendingTransition
  { id, from, to, completed }` and `committed`. The tentative-commit record is a
  sibling variant, recorded *without* mutating the entries stack.

---

## The three primitives

### Primitive 1 — interactive spring mode

#### `Spring1D` (two setters)

```rust
impl Spring1D {
    /// Jams the current position (drag-driven), leaving target/velocity untouched.
    /// The next `update` springs from here toward `target`.
    pub fn set_position(&mut self, position: f32) { self.current = position; }

    /// Seeds velocity — e.g. the fling velocity at the end of a drag, so a fast
    /// flick completes a short drag.
    pub fn set_velocity(&mut self, velocity: f32) { self.velocity = velocity; }
}
```

(`current` and `velocity` are already `pub`; these name the intent and keep
callers off the raw fields, matching `set_target`.)

#### `ScreenTransition` (paused start, drive, release, cancel)

A transition can now begin *interactive*: paused at `progress = 0`, its spring
inert until released. The drag sets progress each move; release hands off to the
spring with a target chosen by threshold + fling.

```rust
// screen_transition.rs

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransitionState {
    /// Spring driving toward 1.0 (time-driven), or paused under a finger
    /// (interactive, pre-release).
    Running,
    /// Settled at 1.0 — commit the destination as live content (unchanged meaning).
    Completed,
    /// Settled at 0.0 after an interactive cancel — drop the transition, keep the
    /// origin. The consumer must NOT commit.
    Cancelled,
}

pub struct ScreenTransition {
    // ...existing fields...
    /// `true` between `new_interactive` and `release`: the spring is inert and
    /// `progress` is driven by `set_progress`. `tick` is a no-op while set.
    interactive_held: bool,
}

impl ScreenTransition {
    /// Begins a transition paused at `progress = 0` under direct (drag) control.
    /// No spring target until `release`. Same two laid-out trees as `new`.
    pub fn new_interactive(
        outgoing: ViewTree, incoming: ViewTree,
        style: ScreenTransitionStyle, direction: NavDirection, transition: Transition,
    ) -> Self { /* like `new`, but spring has no target, state Running, interactive_held = true */ }

    /// Drives progress directly from a drag. Clamped to `[0, 1]`. No-op once released.
    pub fn set_progress(&mut self, p: f32) {
        if self.interactive_held {
            self.progress = p.clamp(0.0, 1.0);
            self.spring.set_position(self.progress);
        }
    }

    /// Ends the drag. A decisive fling wins in its own direction — forward
    /// completes (→1, Completed), backward cancels (→0, Cancelled), regardless
    /// of position; only a slow release falls back to position vs `threshold`.
    /// (Position-OR-velocity would complete a past-threshold drag flicked hard
    /// backward — the opposite of what the finger said.) `velocity` is in
    /// progress-units/sec (drag pixels / slide width / dt); `threshold` is
    /// defaulted by the `ViewTree` release accessor.
    pub fn release(&mut self, velocity: f32, threshold: f32) {
        let complete = if velocity.abs() > FLING_DECISIVE {
            velocity > 0.0
        } else {
            self.progress >= threshold
        };
        self.spring.set_velocity(velocity);
        self.spring.set_target(if complete { 1.0 } else { 0.0 });
        self.interactive_held = false;   // tick now runs the spring
    }
}
```

`tick` gains two guards: it is a no-op while `interactive_held`, and on settle it
flips to `Completed` if the spring rested at `1.0`, `Cancelled` if at `0.0`:

```rust
pub(super) fn tick(&mut self, dt: f32) -> bool {
    if self.interactive_held || self.state != TransitionState::Running { return false; }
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
```

Discrete transitions never set `interactive_held` and always target `1.0`, so
they reach only `Completed` — **backward compatible**. `is_completed()` keeps its
meaning; add `is_cancelled()` / `is_settled()` (`Completed || Cancelled`).

#### `OverlayLayer` (interactive dismiss)

Swipe-to-dismiss drives `animation_progress` directly, then releases into the
existing closing path (`OVERLAY_EXIT_ANIMATION_PLAN`'s exit *is* the release
tail). Overlays are rebuilt every frame via `resolve()` → `set_overlay`, which
*migrates* spring/progress/`is_closing` — so the drive value must survive that
migration. It does, because it arrives **fresh from the registration each frame**
on a field `set_overlay` does not migrate:

```rust
// overlay.rs
pub struct OverlayLayer {
    // ...existing...
    /// Live drag state for swipe-to-dismiss, set fresh from the registration each
    /// frame (NOT migrated by `set_overlay` — the registration's signal is the
    /// source of truth while a finger is down). `None` outside a drag.
    pub interactive_dismiss: Option<InteractiveDismiss>,
}

#[derive(Debug, Clone, Copy)]
pub struct InteractiveDismiss { pub progress: f32, pub released: Option<f32> /* velocity */ }
```

`update_overlay_animations` honors it: while held, pin `animation_progress` to the
drag (no spring); on release, seed the spring and convert to the normal closing
path (the exit-animation plan's lifecycle):

```rust
for overlay in &mut self.overlays {
    match overlay.interactive_dismiss {
        Some(InteractiveDismiss { progress, released: None }) => {
            overlay.animation_progress = progress.clamp(0.0, 1.0);   // finger-driven
            overlay.animation_spring.set_position(overlay.animation_progress);
            any_animating = true;                                    // keep frames flowing
        }
        Some(InteractiveDismiss { released: Some(v), .. }) => {
            // Same decisive-fling rule as `ScreenTransition::release`, in this
            // progress sense: v < 0 is toward dismiss. An almost-dismissed
            // sheet flicked sharply upward springs back open.
            let dismiss = if v.abs() > FLING_DECISIVE {
                v < 0.0
            } else {
                overlay.animation_progress < DISMISS_THRESHOLD
            };
            overlay.animation_spring.set_velocity(v);
            overlay.is_closing = dismiss;          // dismiss → spring to 0 → remove; else → 1
            overlay.interactive_dismiss = None;    // spring owns it from here
            // Target/update resume via the `None` arm next frame — a one-frame
            // handoff, intentional, not a dropped tick.
        }
        None => { /* existing entry/exit spring path */ }
    }
}
```

Dismiss-complete reuses the closing removal (`is_closing && progress < 0.01`) from
`OVERLAY_EXIT_ANIMATION_PLAN`; dismiss-cancel springs back to `1.0`.

### Primitive 2 — pan-gesture recognizer

A reusable recognizer on the pointer path, filtered by starting edge and axis,
estimating release velocity. Both consumers attach it; future gestures (pull-to-
refresh, pannable panes) reuse it. Modeled on the `DragInteraction` state machine
(`src/layout/drag.rs`) and the divider-drag pattern.

```rust
// src/api/gesture.rs (new) — public types
#[derive(Clone, Copy)] pub enum PanAxis { Horizontal, Vertical }

/// A logical edge a pan must start within. Resolved to a physical side via the
/// transition region's direction (`trailing_sign`); LTR until the engine exposes
/// `resolved_direction()` (see `RTL_SUPPORT.md`).
#[derive(Clone, Copy)] pub enum PanEdge { Leading, Trailing, Top, Bottom }

#[derive(Clone, Copy)]
pub struct PanGesture {
    pub axis: PanAxis,
    /// `Some` → the press must land within `edge_width` of this edge (back-swipe);
    /// `None` → a pan anywhere in the view (sheet body).
    pub edge: Option<PanEdge>,
    pub edge_width: f32,     // default 20.0
    pub threshold: f32,      // movement before begin; default DEFAULT_DRAG_THRESHOLD (5.0)
}

/// Phases delivered to the handler. `translation` is signed pixels from the press
/// point; `velocity` (End only) is pixels/sec, sign-consistent with translation.
pub enum PanPhase {
    Begin    { x: f32, y: f32 },
    Update   { translation_x: f32, translation_y: f32 },
    End      { translation_x: f32, translation_y: f32, velocity_x: f32, velocity_y: f32 },
    Cancel,  // capture lost / Escape — treat as release-to-cancel
}
```

`View` builder:

```rust
impl View {
    /// Recognizes a pan. The recognizer owns arming, capture-stealing, and
    /// velocity; the handler only drives a transition/overlay. Returning
    /// `Propagate` from `Begin` declines the gesture (recognizer disarms, the
    /// child's press continues undisturbed); `Consume` accepts it.
    pub fn on_pan(self, gesture: PanGesture, handler: impl Fn(PanPhase) -> EventResult + 'static) -> Self;
}
```

Engine internals (in the event path, where `web_time::Instant` is already used
for `pointer_down_time`). Because pointer-down dispatch targets a single view
(see gap 2), the recognizer is engine-owned state armed inside
`handle_pointer_down` — the `drag_interaction` pattern, not handler plumbing:

- **Arming (ancestor scan).** In `handle_pointer_down`, before the hit view's
  handlers run, walk the hit view's **ancestors** for a pan config whose filter
  matches: if `edge` is set, the press must land within `edge_width` of that
  edge of the *pan view's* bounds (physical side from `PanEdge` + direction).
  Arm a *pending* pan on that ancestor; do not fire `Begin`. The child's press
  proceeds normally — pressed state, ripple, focus all unaffected.
- **Threshold + steal.** On `on_pointer_move`, once movement on `axis` exceeds
  `threshold`, fire `Begin` on the pan view. If the handler accepts, the pan
  **steals the sequence**: set `captured_view` to the pan view and cancel the
  child's in-flight press — `clear_press_feedback` (already shared by release
  and cancel) plus clearing `pointer_down_view`, so no click synthesizes on
  lift. If the handler declines (`Propagate`), disarm and leave the sequence
  alone. A press that never crosses threshold disarms on lift; the child's
  tap/click is untouched.
- **Update.** After the steal, fire `Update` each move; capture keeps moves
  arriving outside the view.
- **Velocity.** Sample `(position, Instant::now())` per move into a small ring;
  on `on_pointer_up`, estimate velocity over the last ~50 ms window and fire
  `End`. (The recognizer owns time; handlers stay timeless.)
- **Cancel.** Capture lost or Escape → `Cancel` (the drag-and-drop state
  machine's Escape handling is the precedent).

This lives beside the drag-and-drop state machine, reusing capture; it does not
touch hit-testing.

### Primitive 3 — tentative commit (lumina-ui)

The subtle one. Model B commits a discrete pop immediately; an interactive pop
must defer commit to *completion* and do *nothing* on cancel. The key insight:
**an interactive pop never mutates the entries stack until it completes**, so
there is no partial state to roll back — cancel is free.

For an interactive *pop* (the v1 gesture; push-by-gesture is a non-goal):

- The live top stays `B` throughout (stack unchanged). The transition composites
  outgoing `B` (on top for Pop) over incoming `A` (the previous entry, beneath).
  As progress rises, `B` slides toward the trailing edge, revealing `A`.
- **Complete:** spring `→ 1` (`B` off, `A` in), `state = Completed`. *Now*
  lumina-ui performs the real commit — but a **silent** one: pop the stack,
  advance `committed_top`, fire `on_disappear(B)`/`on_appear(A)`, move focus —
  *without* recording a new discrete `PendingTransition` (the animation already
  happened). The live tree rebuilds to `A` at identity → seamless.
- **Cancel:** spring `→ 0` (`B` back, `A` hidden), `state = Cancelled`. Drop the
  transition. Stack, `committed_top`, lifecycle, focus all untouched. The live
  content was `B` at identity throughout → seamless.

One caveat to state plainly: compositing `A` requires running its build closure
at gesture *Begin*, before any commit — so `A`'s component body executes even
for a gesture that rebounds. "Zero lifecycle on cancel" covers
`on_appear`/focus/announcements, which stay deferred to commit; it does not
cover build-time side effects, which the framework's build-is-cheap model
already assumes are safe to run speculatively.

Where the tentative state lives — extend `NavPath`'s pending record into one slot
that is either discrete or interactive (mutual exclusion is real: you cannot have
both at once):

```rust
// nav/path.rs
enum Pending<R> {
    /// Discrete nav: stack already mutated, animating over the live destination.
    Discrete(PendingTransition<R>),
    /// Interactive pop: stack NOT yet mutated; commit deferred to completion.
    Interactive(InteractivePop<R>),
}

struct InteractivePop<R> {
    id: u64,
    from: NavEntry<R>,                 // current top (outgoing) — still on the stack
    to:   NavEntry<R>,                 // previous entry (incoming) — the pop target
    progress: Signal<f32>,             // written by the pan handler each move
    released: Signal<Option<f32>>,     // velocity on release; None while dragging
    outcome:  Signal<Option<bool>>,    // Some(true)=committed, Some(false)=cancelled
}
```

`NavPath` gains `begin_interactive_pop(from, to)` (records the record; **does not
touch `entries`**), `commit_interactive_pop()` (the silent pop above), and
`cancel_interactive_pop()` (drop the record). The discrete `push`/`pop` path and
`begin_pending_transition` are **unchanged** — the instant, fail-safe path stays
exactly as built.

#### Data flow (interactive pop)

```
pan Begin    → NavPath::begin_interactive_pop(top, prev)   [no stack mutation]
               → build emits an interactive NavTransitionRegistration
               → resolver: last != id → Begin(ScreenTransition::new_interactive(B, A, Pop))
pan Update   → InteractivePop.progress.set(translation_x / slide_width)
               → resolver: last == id, released None → ScreenTransitionResolution::Drive(p)
               → compute_layout applies tree.set_screen_transition_progress(p)
pan End      → InteractivePop.released.set(Some(velocity))
               → resolver: released Some(v) → ScreenTransitionResolution::Release(v)
               → compute_layout applies tree.release_screen_transition(v)
spring runs  → resolver: Keep  (until settled)
settle       → Completed → outcome.set(Some(true))  → build: commit_interactive_pop(); Clear
               Cancelled → outcome.set(Some(false)) → build: cancel_interactive_pop();  Clear
```

Two new resolver-protocol arms carry the drag and the release across the
`&ViewTree`-only resolver boundary (the resolver cannot mutate the tree; it
returns a resolution that `compute_layout_with_text` applies, exactly like
`Begin`):

```rust
pub enum ScreenTransitionResolution {
    Begin(Box<ScreenTransition>),
    Drive(f32),     // NEW — set interactive progress this frame
    Release(f32),   // NEW — end the drag with this velocity
    Keep,
    Clear,
}
```

The overlay swipe (sheet/drawer) needs no resolution arms: its drag flows through
the registration's signal into `OverlayLayer.interactive_dismiss`, which the
resolver sets on the freshly-built layer each frame (the asymmetry is intrinsic —
overlays use `resolve()`→`set_overlay`, screens use `Begin/Keep/Clear`).

---

## lumina-ui consumers

### NavigationStack — interactive back-swipe

Attach `on_pan` to the screen container; only arm it when `can_pop()`:

```rust
.on_pan(
    PanGesture { axis: PanAxis::Horizontal, edge: Some(PanEdge::Leading),
                 edge_width: 20.0, threshold: DEFAULT_DRAG_THRESHOLD },
    move |phase| match phase {
        // Accepting Begin makes the recognizer steal the sequence (capture +
        // child-press cancel); !can_pop() falls to Propagate = decline, so a
        // press on an edge-adjacent button stays an ordinary tap.
        PanPhase::Begin { .. } if path.can_pop() => {
            path.begin_interactive_pop(path.top_entry(), path.prev_entry());
            EventResult::Consume
        }
        PanPhase::Update { translation_x, .. } => {
            ip.progress.set((translation_x / slide_width).clamp(0.0, 1.0));
            EventResult::Consume
        }
        PanPhase::End { translation_x, velocity_x, .. } => {
            ip.released.set(Some(velocity_x / slide_width));   // progress-units/sec
            EventResult::Release
        }
        PanPhase::Cancel => { ip.released.set(Some(0.0)); EventResult::Release }
        _ => EventResult::Propagate,
    },
)
```

The pop guard still applies: an interactive pop consults `block_pop` at *Begin*
(don't arm if blocked) so swipe and button share one guard
(NAVIGATION_PLAN §3). `commit_interactive_pop` routes through the guard like every
other pop.

### Presentation — sheet/drawer swipe-to-dismiss

`resolve_presentation` attaches a vertical pan to a sheet (downward) and an
edge-ward pan to a drawer; the handler writes to the registration's drag signal,
which the resolver maps onto `OverlayLayer.interactive_dismiss`:

```rust
PanPhase::Update { translation_y, .. } =>  // sheet: down = dismiss
    reg.drag.set(Some((1.0 - (translation_y / sheet_height)).clamp(0.0, 1.0))),
PanPhase::End { velocity_y, .. } =>
    reg.drag_release.set(Some(-velocity_y / sheet_height)),
```

On dismiss-complete, also flip `visible.set(false)` (so the registration stops
re-emitting and the `OVERLAY_EXIT_ANIMATION_PLAN` reconciliation finalizes the
removal) and fire `on_dismiss(UserDismissReason::Swiped)` — a new variant
alongside `ClickedOutside` / `PressedEscape` / `Programmatic`.

---

## Edge cases

- **Threshold + fling.** A decisive fling (`|velocity| > FLING_DECISIVE`,
  progress-units/sec — one constant shared by both consumers) wins in its own
  direction; otherwise position vs `threshold` (default `0.5`) decides. So: a
  fast short flick completes; a slow long drag past half completes; a slow short
  drag rebounds; and a past-threshold drag flicked hard *backward* cancels —
  velocity must be able to override position in both directions.
- **Reduced motion.** **Decided (2026-07-23): keep the gesture, make the release
  instant.** Direct manipulation (the screen tracking the finger 1:1) is not
  "motion" — it is the user moving it — and disabling a primary back affordance
  harms usability and accessibility more than the motion it removes; iOS keeps
  interactive back under Reduce Motion. So under `reduce_motion()`, still drive
  progress from the drag, but on release `snap_to_target` instead of springing
  (no rebound easing, no parallax/dim curve — `away_state` already collapses for
  `Fade`/`None`).
- **RTL.** `PanEdge::Leading` and the slide sign both resolve from the region's
  direction. LTR (`trailing_sign = +1.0`, Leading = left) until the engine exposes
  `resolved_direction()` — one wire-through, identical to the discrete path
  (`RTL_SUPPORT.md` Layer 4).
- **Interruption.** A discrete nav during an interactive drag, or a second drag:
  `begin_*` replaces the pending slot; the engine's `begin_screen_transition`
  already snaps+commits any in-flight transition (SCREEN_TRANSITION_PLAN "Edge
  cases"). An interactive pop that is mid-release (spring running) when a discrete
  nav arrives is replaced the same way.
- **Capture loss.** A lost capture (window blur, Escape) delivers `Cancel` →
  release-to-cancel; no stuck transition.
- **Focus on completion only.** `commit_interactive_pop` moves focus to the
  revealed screen; `cancel_interactive_pop` does not. Focus never moves mid-drag.
- **a11y.** A cancelled gesture emits no screen-change announcement and fires no
  `on_appear`/`on_disappear`; a completed one announces and moves focus exactly
  like a button pop (NAVIGATION_PLAN §3 completion criterion).

---

## Boundary: lumina vs lumina-ui

**lumina owns:** `Spring1D::{set_position, set_velocity}`; `ScreenTransition`
interactive mode (`new_interactive` / `set_progress` / `release` /
`TransitionState::Cancelled`) and the `ViewTree` drive/release accessors;
`OverlayLayer::interactive_dismiss` + its `update_overlay_animations` handling;
the `ScreenTransitionResolution::{Drive, Release}` arms; the **pan-gesture
recognizer** (`PanGesture` / `PanPhase` / `View::on_pan`, with ancestor arming,
capture stealing, child-press cancellation, and velocity estimation).

**lumina-ui owns:** the `NavPath` tentative-commit record (`Pending` enum,
`InteractivePop`, `begin/commit/cancel_interactive_pop`); the interactive
`NavTransitionRegistration` and the resolver's interactive arm (Begin/Drive/
Release/commit-on-Completed/clear-on-Cancelled); the `NavigationStack` and
`Presentation` `on_pan` wiring; `UserDismissReason::Swiped`; and the parity-doc
flips. lumina-ui never springs or composites — it emits a registration and
observes outcome, exactly as for discrete nav.

---

## Test surface

- **Engine unit — interactive spring math.** `set_progress` pins `progress` and
  the mirrored spring; `release` past threshold targets `1.0` → `Completed`, below
  → `Cancelled`; a sub-threshold but fast forward release completes via velocity;
  a **past-threshold but fast backward release cancels** (the decisive-fling
  regression anchor); `tick` is inert while `interactive_held`. (No GPU.)
- **Engine unit — overlay interactive dismiss.** Driven `interactive_dismiss`
  pins `animation_progress`; release past threshold sets `is_closing` and removes
  on settle; below threshold springs back to `1.0`; an almost-dismissed sheet
  flicked sharply back open springs back to `1.0`.
- **Engine unit — recognizer.** Edge filter rejects a press outside `edge_width`;
  threshold gates `Begin`; velocity sign matches drag direction; `Cancel` on
  capture loss.
- **Engine unit — arbitration.** Press an interactive child (button at the
  leading edge) and swipe past threshold: the pan steals — capture moves to the
  pan view, the child's pressed state clears, **no click fires on lift**. Tap
  the same child with sub-threshold movement: click fires normally. `Begin`
  returning `Propagate` declines: no steal, child press and click undisturbed.
- **Golden — mid-drag frame.** A back-swipe at `progress ≈ 0.4` composites `B`
  partway off over `A` (headless dump).
- **lumina-ui unit — tentative commit.** Drag past threshold → exactly one
  silent pop, `committed_top` advanced, one `on_appear`/`on_disappear` pair, focus
  moved. Short drag → **zero** stack mutation, **zero** lifecycle, **zero** focus
  move (the regression anchor for the rebound case). Fling completes a short-but-
  fast drag.
- **Visual — `navigation_demo`** (`--features overlays`): edge-swipe back
  (threshold completes, short rebounds, flick completes); swipe a sheet/drawer
  out (same three).

---

## Phasing

- **Phase 1 — engine interactive spring.** `Spring1D` setters;
  `ScreenTransition` interactive mode + `Cancelled`; `OverlayLayer.
  interactive_dismiss`; the `Drive`/`Release` resolution arms + `ViewTree`
  accessors; unit tests. No gesture input yet — driven from tests calling
  `set_progress`/`release` directly (the SCREEN_TRANSITION_PLAN Phase 1 pattern).
- **Phase 2 — engine pan recognizer.** `PanGesture` / `PanPhase` / `View::on_pan`
  with capture + velocity; recognizer unit tests. Validate against a throwaway
  example before any nav wiring.
- **Phase 3 — lumina-ui back-swipe.** `Pending` enum + `InteractivePop` +
  tentative-commit methods; interactive registration + resolver arm;
  `NavigationStack.on_pan`; tentative-commit unit tests; `navigation_demo` visual.
- **Phase 4 — lumina-ui swipe-to-dismiss.** `Presentation.on_pan` →
  `interactive_dismiss`; `UserDismissReason::Swiped`; visual. Lands on top of
  `OVERLAY_EXIT_ANIMATION_PLAN` (its exit is the release tail), so that plan ships
  first.

---

## Key decisions to call out

1. **Tentative-commit location.** Recommended: a `Pending::{Discrete, Interactive}`
   enum on `NavPath` (one slot, one discovery path, real mutual exclusion). The
   interactive variant records `from`/`to` but **never mutates `entries`** until
   completion, so cancel is a no-op rollback and the discrete path is untouched.
2. **Reduced motion.** Decided (2026-07-23): keep the gesture (direct
   manipulation), instant release. Disabling the gesture entirely was
   considered and rejected — it removes a primary back affordance.
3. **RTL.** LTR `trailing_sign = +1.0` and `PanEdge::Leading = left` until the
   engine exposes `resolved_direction()`; one wire-through, same as the discrete
   slide.
4. **Push-by-gesture is a non-goal (v1).** Only interactive *pop* (back-swipe) and
   overlay dismiss are in scope — matching iOS/Android, where forward navigation
   is never a free-drag.
