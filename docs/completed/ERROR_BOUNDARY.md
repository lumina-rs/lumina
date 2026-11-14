# Catching error boundary — design of record

**Status: withdrawn 2026-11-13.** Built as designed on 2026-07-23 (lumina-ui
`09cb936`) and removed again. Nothing replaced it: no part of lumina or
lumina-ui catches a panic, their release profiles set `panic = "abort"`, and
`error_state` remains the display for an error an app holds as a value. Why it
went:

- **Its consumer's failures are not what it catches.** lumina-builder runs no
  authored code. An authored tree is data that the builder's own interpreter
  turns into views, and what crashes that interpreter is a project-file value
  it never validated. Each such failure repeats on every rebuild until the
  value changes; some are aborts, hangs, or panics outside any build closure;
  and validation at load and in the editors removes them on every target. The
  builder never called `error_boundary`.
- **It was inert on the web**, a first-class target, so one app had two crash
  behaviours.
- **One guarantee below does not hold.** "A `set` inside the running effect
  only marks and queues" is true of a rebuild, which runs inside a flush. A
  boundary first built outside a flush is not in one, so a write in its closure
  flushes other effects inside the catch, and a panic in one of those crosses
  the reactive core before the boundary catches it. The app then carries on
  with that effect dead and the effects queued behind it never run. This path
  was read in the code and not reproduced through a boundary; the two holes it
  lands in were measured, with a panic caught around a `set`: the panicking
  effect and the one queued behind it stayed dead across two further writes.
- **Keeping it honest costs every frame.** The boundary is only as sound as the
  core is coherent at each unwind edge, and "Wiring" below already declines to
  harden those paths.

It is not to be proposed again without a consumer whose failures are panics in
code it cannot validate first, and a way to contain them on the web.

The design follows as it was built: `error_boundary` in lumina-ui's
`src/widgets/error_boundary.rs` with the `error_boundary_demo` example, zero
engine changes, verified live (a rebuild panic contained, retry re-caught with
a bumped count, reset-and-recover restoring the subtree while sibling scopes
kept running). V1 resolutions of the open questions: re-arm on parent rebuild
(Q1), event-handler tier deferred (Q2), runner-installed hook with public
`install_panic_capture()` for custom loops (Q3), no built-in escalation policy
(Q4), named `error_boundary` (Q5).

## Problem

A panic in one widget's build closure takes down the whole window. The panic
unwinds out of the build `Effect`, through the reactive flush, through winit's
event loop, and the process dies. lumina-ui ships `error_state(..)` — the
presentational half, for errors the app *holds* as values — but nothing
*contains* a panic raised while a subtree builds. The failure class is bugs
(`unwrap` on `None`, index out of bounds), not expected errors; expected errors
are `Result`/`Option` → `Signal<Option<E>>` → `error_state`, and that path is
correct and stays as-is.

The motivating consumer is lumina-builder: it renders user- and AI-authored
widget trees. An authored subtree with a bug must not crash the editor — the
editor needs the panic message surfaced in place of the subtree and a way to
retry after the user edits the offending code.

Two facts make a naive fix a lie:

- **Rebuild, not initial build, is the common failure site.** Panics
  overwhelmingly come from a reactive rebuild triggered by changed data — the
  `unwrap` that held on frame one fails when the list empties. A `View` is a
  value; a one-shot `catch_unwind` around `error_boundary(|| subtree)` at
  view-construction time guards only the first build. Rebuilds are invoked by
  the reactive runtime inside the component's `Effect` — the widget-tier
  wrapper is no longer on the stack. The catch must re-wrap the closure on
  *every* (re)build, which means it must live inside the reactive scope.

- **A panic that escapes the closure poisons the reactive graph.** The core is
  panic-hardened at its edges (`TrackingScope` restores the parent tracking
  scope on drop, `FlushGuard` clears the flushing flag, `batch` lowers its
  depth on drop), but two holes remain, by design — the core treats an escaping
  panic as unrecoverable:
  - `EffectInner::run` (`api/state/effect.rs`) sets `Computing`, runs the
    callback, then retracks and sets `Clean`. A panic in the callback skips
    both: the effect is left `Computing` forever. `mark_dirty`/`mark_check` on
    a `Computing` node are no-ops, so the effect is permanently dead — it
    never re-runs, and nothing reports why.
  - `flush()` (`api/state/node.rs`) takes each wave with `mem::take`. A panic
    escaping one callback drops the rest of the wave: those effects stay
    marked but unqueued, and the mark phase never re-enqueues a marked effect
    — stranded until their next direct write.

  So the only sound placement for the catch is *inside* the effect callback,
  before the panic reaches the machinery. Caught there, the run completes
  normally from the graph's perspective: retrack runs, state returns to
  `Clean`, the flush proceeds, sibling effects are untouched.

## Prior art (honestly)

- **React error boundaries** exist because JS exceptions are routine control
  flow and a thrown render corrupts React's internal tree state; the boundary
  (`componentDidCatch`) discards the subtree and renders a fallback. We take
  the containment shape but not the premise: in Rust, a panic is a bug, and
  the boundary is a crash-container, not an error channel.
- **Leptos and Dioxus** both ship an `ErrorBoundary`, and both catch *thrown
  `Result`s* collected through their reactive graphs — errors as values, our
  `error_state` tier. Neither catches panics. No Rust UI toolkit we know of
  recovers from a panicking component; the universal stance is "the app dies."
- **Flutter** replaces a widget whose build throws with `ErrorWidget` — the
  closest behavioral match, again resting on recoverable Dart exceptions.

We can do what the Rust toolkits don't because the two prerequisites recently
landed: `component()` gives a per-subtree reactive scope with its own `Effect`
and subtree patching, and the push-pull core's panic guards make "catch inside
the callback" leave the graph coherent. The `error_state` module docs
predicted this layering ("when the engine grows a real recovery scope") — it
turns out the recovery scope is `component()` itself; no engine change is
needed.

## Primitive

An **error boundary is a component whose build closure runs under
`catch_unwind`, with a quarantine state machine deciding what the closure
does**. It is a closure combinator over `component()` in lumina-ui — not a new
engine scope type, not a registry of its own. Everything load-bearing is
already built: tracking isolation, subtree patching via `patch_subtree`,
widget-key scoping (`enter_component_scope`'s guard already pops on panic, and
`reset_widget_keys` already clears the stack defensively), and eviction on
parent rebuild.

```rust
error_boundary("authored-canvas", move || render_authored_tree(&doc))
```

builds the subtree normally. If the closure panics — on the initial build or
any signal-driven rebuild — the boundary catches, records the panic payload,
and returns a fallback view in the same run. The failing closure is
quarantined: subsequent rebuilds render the fallback without re-entering it,
until an explicit reset re-arms the boundary.

## Shape

```rust
/// A panic caught by an error boundary, surfaced to the fallback.
pub struct CaughtPanic {
    /// Best-effort message: the payload downcast to `String`/`&str`
    /// (covers `panic!("..")`, `unwrap`, `expect`, slice indexing),
    /// else "<non-string panic payload>".
    pub message: String,
    /// `file:line` from the panic hook, when the runner's hook is installed.
    pub location: Option<String>,
    /// Catches since the boundary was created (1 on first catch),
    /// surviving resets — that survival is what lets a fallback
    /// distinguish "failed" from "failed again after retry".
    pub count: u32,
}

/// Re-arms the boundary. Clone-able, cheap, callable from event handlers.
#[derive(Clone)]
pub struct BoundaryReset { /* Rc<BoundaryState> + re-arm Signal */ }
impl BoundaryReset {
    pub fn reset(&self);
}

/// Builder, mirroring `component()`'s key contract (stable, unique).
pub fn error_boundary<K, F>(key: K, build_fn: F) -> ErrorBoundary
where
    K: Into<Cow<'static, str>>,
    F: Fn() -> View + 'static;

impl ErrorBoundary {
    /// Custom fallback. Without it, the default is
    /// `error_state("Something went wrong")
    ///     .description(&caught.message)
    ///     .retry("Try again", move || reset.reset())`.
    pub fn fallback<FB>(self, fb: FB) -> Self
    where
        FB: Fn(&CaughtPanic, BoundaryReset) -> View + 'static;

    pub fn build(self) -> View;
}
```

`error_state` is the default fallback, exactly as its module docs anticipated
— the boundary supplies containment, `error_state` supplies presentation, and
`retry` drives `reset()`. A consumer like lumina-builder passes its own
fallback to render the message in editor chrome instead.

### State machine

```
        panic caught                    reset()
Armed ───────────────► Caught(payload) ─────────► Armed
  ▲                        │  rebuild (any dep change,
  │                        │  parent patch): render
  └── initial state        └► fallback, no user closure
```

The state lives in a **non-reactive** `Rc<RefCell<BoundaryState>>` plus a
separate re-arm `Signal<u64>` (an epoch counter). This split is forced by the
core's self-write guard: an effect that writes a signal it reads is
`Computing` at write time, and `mark_dirty` on a `Computing` node is
deliberately a no-op — a boundary storing caught-state in a tracked signal and
writing it mid-catch would record the catch but never reschedule, and relying
on that would couple the boundary to a subtle core behavior. Instead:

- The boundary's build closure (the one handed to `component()`) first reads
  the epoch signal (tracked — this is the reset edge), then checks the
  `RefCell` state:
  - **Armed** → run `catch_unwind(AssertUnwindSafe(build_fn))`. `Ok(view)` →
    return it. `Err(payload)` → write `Caught` into the `RefCell` (no reactive
    write), build and return the fallback *in the same run*.
  - **Caught** → build and return the fallback. The user closure is not
    entered, so it cannot re-panic.
- `reset()` flips the `RefCell` to `Armed` and bumps the epoch signal from
  outside the effect (an event handler), which marks and re-runs the boundary
  effect through the normal flush — the retry is an ordinary reactive rebuild.

Quarantine falls out of dependency retracking rather than any bespoke
mechanism. The catching run recorded whatever sources `build_fn` read before
panicking (a partial set — see below); a later change to one of those sources
re-runs the boundary effect, which now takes the **Caught** branch, rebuilds
the fallback, and — because the run completed — retracks its dependencies down
to {epoch signal} ∪ {fallback's reads}. The failing closure's subscriptions
evaporate after at most one extra fallback rebuild. It cannot "panic every
frame": after the catch it is never on any code path until reset.

### Nesting and parent rebuilds

- **Nesting:** boundaries nest like components (they *are* components). A
  panic unwinds to the innermost enclosing `catch_unwind`, so the innermost
  boundary catches; outer subtrees are untouched.
- **Parent rebuild** re-runs `error_boundary(..)` at its callsite, which —
  like `component()` — replaces the registry entry, drops the old effect, and
  creates fresh state: the boundary re-arms and retries. This is a decision,
  not an accident: a parent rebuild means upstream data changed, the failure
  may be gone, and re-trying is self-healing. The cost is one caught panic per
  parent rebuild while the bug persists (cheap; parent rebuilds are rare under
  the component architecture). The alternative — persisting `Caught` across
  parent rebuilds keyed by boundary key — is listed under open questions.

## Unwind safety and blast radius

`catch_unwind` requires `UnwindSafe`; the closure captures `Signal`s,
`Rc<RefCell<..>>`, and thread-local context, so the implementation will use
`AssertUnwindSafe`. That assertion silences the compiler; it does not make
recovered state coherent. The honest contract, layer by layer:

**Guaranteed coherent after a catch** (each verified against current code):

- *Reactive graph.* The catch completes the effect run normally: retrack runs,
  state returns to `Clean`, the flush queue is intact, sibling and parent
  effects unaffected. `TrackingScope` (`api/state/node.rs`) restores the
  parent tracking scope even on unwind, so a panic inside a *nested* tracked
  computation cannot corrupt outer tracking.
- *Partial dependency set.* The catching run's recorded sources are whatever
  `build_fn` read before panicking. This is not corruption — it is a valid
  subscription set that triggers at most one harmless fallback rebuild before
  retracking narrows it (previous section).
- *Signal values.* Writes committed before the panic point are settled,
  complete transactions (an unbatched `set` finishes its flush before
  returning; a `set` inside the running effect only marks and queues). No
  half-propagated derived state exists — that is the core's glitch-freedom
  invariant, which the catch preserves by keeping the panic out of the flush.
- *Widget-key scope stack.* `ComponentScopeGuard` pops on drop during unwind;
  `reset_widget_keys` additionally hard-clears at every full build.
- *The `ViewTree`.* The panicking closure was producing a `View` value that
  never existed; the tree still holds the previous frame's subtree until the
  fallback patches in through the ordinary partial-update path. No tree
  mutation happens mid-build, so no tree mutation can be interrupted.

**Explicitly not guaranteed — the user's own captured state.** If `build_fn`
panics halfway through mutating an `Rc<RefCell<AppState>>`, the borrow guard
is dropped during unwind (no `RefCell` poisoning), and the data holds
whatever partial mutation was applied. The boundary bounds the *blast radius*
— the discarded subtree and the reactive graph stay coherent — but it cannot
know the app's data invariants. This is the same contract React documents
("may leave shared state corrupted") and the reason the API docs must say:
build closures should read state and produce views; a boundary is not a
transaction for your mutations. For the motivating consumer this is
acceptable: lumina-builder's authored subtrees are render-only over a
document model the closure doesn't mutate.

**Aborts remain aborts.** A panic while unwinding (a panicking `Drop`), or in
any build with `panic = "abort"`, terminates the process. The boundary
depends on `panic = "unwind"` and does not pretend otherwise (next sections).

## Tiers: what the boundary covers, and what it deliberately doesn't

**Tier 1 — build/rebuild (this design).** App-authored closures: the initial
build and every signal-driven rebuild. This is where user code runs and where
the bugs live; it is the tier the builder use case needs.

**Tier 2 — layout / quad generation / text shaping: recommend *don't build*.**
A panic in `layout_view_tree` or the frame's tree walk happens in the runner,
in *engine* code operating on a caught boundary's already-validated `View`
output. Three reasons to refuse this tier rather than defer it:

1. The engine's covenant is already "no panics" (`#![deny(unsafe_code)]`,
   clippy denies `unwrap`/`expect` in production code, `Result` everywhere).
   A layout panic is an engine bug; a per-subtree catch there would *mask*
   engine bugs as per-subtree fallbacks — precisely the failures we most need
   reported loudly.
2. Unlike a build closure (pure value production), layout mutates the
   `ViewTree` arena in place through `&mut self`. A panic mid-layout leaves
   the tree genuinely half-mutated; `AssertUnwindSafe` there would be the
   dishonest kind. Recovery would require transactional layout or a subtree
   snapshot/rollback — real machinery serving only already-buggy engine code.
3. The boundary already prevents the *data-driven* route into layout panics:
   a subtree that would have fed garbage to layout panicked (or didn't) while
   building, inside the catch.

Bad-but-panic-free authored data (NaN sizes, absurd dimensions) is engine
robustness work — layout should clamp or error — and is orthogonal to this
primitive.

**Event handlers are a named gap, not silently absent.** `on_click` closures
run during event dispatch, outside any build effect; a panic there unwinds
into the event loop exactly as today. Routing handler panics to the nearest
enclosing boundary would require mapping a `ViewId` to its boundary at
dispatch time — tree nodes carrying boundary identity, an engine-side
addition. Deferred; see open questions.

## wasm, and the panic-strategy dependency

The boundary only exists under `panic = "unwind"`:

- **`wasm32-unknown-unknown`: the boundary is inert, documented as such.**
  Panics on this target abort (trap) regardless of profile settings;
  `catch_unwind` never catches. Until Rust's wasm exception-handling support
  stabilizes, the honest story is: on web, the boundary builds, runs its
  closure un-caught, and a panic kills the app as today, with
  `console_error_panic_hook` (already installed by both the engine bridge and
  the app runner) printing the message to the console. This mirrors the
  existing platform-honesty precedent (e.g. clipboard gating): degrade
  loudly in docs, not silently in behavior.
- **Native:** compile the catch under `#[cfg(panic = "unwind")]` (stable
  cfg) with a pass-through arm otherwise, so `panic = "abort"` builds compile
  and behave identically to no-boundary. Note that **lumina's own
  `[profile.release]` sets `panic = "abort"`** — release-profile runs of
  *lumina's* examples cannot demo the boundary. The primitive and its demo
  live in lumina-ui, whose profile unwinds; downstream apps (lumina-builder
  has no panic override) unwind in dev and release by default. We do not
  propose changing lumina's release profile: abort+strip is a deliberate
  choice for benchmark/example binaries.

**Panic-hook etiquette.** Even a caught panic runs the global panic hook
first, so the default hook would spam stderr with a backtrace per catch, and
the hook is also the only source of `Location` (file:line) for
`CaughtPanic::location`. Proposal: the **app runner** (which owns the
process's UX, unlike the library) installs a hook once at startup that stashes
message+location in a thread-local for the boundary to collect, and delegates
to the previous hook only when no boundary is armed on the current thread
(thread-local armed-depth counter, incremented around the `catch_unwind`).
Libraries must not silently take the global hook — this stays an opt-out
runner behavior, and headless/custom-loop users who never enter the runner
simply get `location: None` and default hook noise.

## Wiring

- **lumina (engine): no changes.** The primitive composes `Effect`,
  `Signal`, `catch_unwind`, and lumina-ui's `component()` machinery. The
  effect-stuck-in-`Computing` and stranded-wave behaviors documented above are
  the *reasons* for closure-interior catching, not defects to fix — an
  escaping panic remains unrecoverable by design, and hardening those paths
  further would add cost to every non-panicking frame.
- **lumina-ui:** new `error_boundary` in `src/widgets/error_boundary.rs`
  beside `error_state` (whose module docs already point here — update them to
  describe the layering as shipped rather than hypothetical). Implementation
  is a combinator: `error_boundary(key, f)` constructs the state
  (`Rc<RefCell<BoundaryState>>` + epoch `Signal`) and delegates to
  `component(key, wrapped_closure)`. Quarantine, patching, key scoping,
  installation gating, and eviction are inherited, not re-implemented.
- **Frame flow:** unchanged. A catch stashes the fallback as the component's
  pending view; `process_partial_updates` patches it in via `patch_subtree`
  like any other partial update.
- **Tests** (all under the default test profile, which unwinds):
  - catch on initial build and on signal-driven rebuild (the load-bearing
    case a one-shot wrapper misses);
  - quarantine: after a catch, firing the failing closure's dependencies
    re-renders the fallback without re-entering the closure (run-count
    assertion, like `component.rs`'s isolation tests);
  - reset re-arms and re-runs; a second panic re-catches with `count = 2`;
  - nested boundaries: inner catches, outer subtree unaffected;
  - sibling isolation: a caught panic leaves sibling components' effects
    live and flushing (guards the stranded-wave hazard);
  - payload extraction for `panic!("msg")`, `String`, and non-string payloads.
  - Golden coverage comes free if the default fallback is `error_state`,
    which is already goldened; a boundary-specific golden is warranted only
    if the fallback gains boundary-specific chrome.

## Open questions

1. **Persist `Caught` across parent rebuilds?** V1 re-arms (registry
   replacement, self-healing, matches `component()` semantics). If builder
   telemetry shows panic-per-parent-rebuild spam in practice, add a
   registry-keyed `Caught` carry-over — it's a contained change to the
   combinator.
2. **Event-handler tier.** Worth doing eventually for the builder (authored
   `on_click` closures are as untrusted as authored build closures), but it
   needs view→boundary attribution at dispatch time — an engine touch. Decide
   when builder actually authors handlers, not before.
3. **Panic-hook ownership.** Runner-installed hook as proposed, or a
   `lumina_ui::install_panic_capture()` the app calls explicitly? The latter
   is cleaner etiquette, one more line of boilerplate (against the
   ergonomics-first rule). Leaning runner-installed with an opt-out.
4. **Escalation on repeated failure.** Should a boundary that catches N times
   without a successful build stop offering retry (fallback knows via
   `count`, so this may be purely the consumer's choice)? V1: consumer's
   choice; no built-in policy.
5. **Naming.** `error_boundary` collides conceptually with React (which
   catches *expected* exceptions too). `panic_boundary` is more honest to the
   bugs-only framing; `error_boundary` is more discoverable. The module doc
   already promised `error_boundary`, and discoverability wins unless the
   bugs-only framing proves confusing in review.

## Recommendation

**Build it now, at tier 1, in lumina-ui.** The case: (a) the motivating
consumer is real and current — lumina-builder renders untrusted authored
subtrees today, and "one bad authored widget kills the editor" is its single
worst failure mode; (b) the cost is small and honest — a combinator over
`component()` plus a state struct, zero engine changes, no new registry, no
new render path; (c) the prerequisites are fresh — the push-pull core's panic
guards and `component()`'s subtree patching are exactly the foundation this
needs, and building the boundary now doubles as a consumer test of both;
(d) deferral buys nothing — no planned work changes the design, and the wasm
limitation is a property of the platform, not of timing.

Scope discipline for the implementation PR: tier 1 only, `error_state` as
default fallback, runner panic-hook capture, the test list above, and a
lumina-ui example that panics on the Nth click and recovers. Explicitly not
in scope: layout-tier catching (refused, not deferred), event-handler tier
(open question 2), and any wasm-side catch.
