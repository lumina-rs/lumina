# Reactive Feature Ladder Plan

**Status: TRACKING — five independently-triggerable rungs, each with a hard
trigger and a backstop review date.** This plan exists so that none of these
rot as "someday" items: if a rung's trigger hasn't fired by its backstop
date, it gets an explicit go/no-go decision at that date, recorded here.
Nothing in this plan blocks anything else; rungs land in any order.

Prerequisite context: the glitch-free push-pull core
(docs/completed/GLITCH_FREE_REACTIVE_CORE_PLAN.md, merged a81ff05
2026-07-19). The flush-wave backstop, dependency batch, and lumina-ui
`width_class()` are already handed off separately and are not part of this
plan.

## Why this plan exists

Survey of the landscape (2026-07-19; TC39 proposal, Solid 2.0, Angular
v19/v20, Vue 3.5+, Preact Signals, Leptos `reactive_graph`, Sycamore 0.9,
Floem) shows every maturing signal system climbing the same ladder after
glitch-freedom: untrack → ownership/cleanup → stores → async resources →
linked signals. Competitive positions worth knowing:

- **Leptos** is the only Rust system with stores (`reactive_stores`) and
  resources. Its `Owner::with_cleanup` disposal order (children depth-first
  → cleanup callbacks → owned values) is the de-facto spec for rung 2.
- **Floem** froze at roughly the pre-0.7 leptos_reactive feature set: no
  stores, no resources, no linked signals. Matching Floem is table stakes;
  rungs 3/5/6 are differentiation.
- **No Rust system has linked signals** (Angular stabilized `linkedSignal`
  v20; Solid 2.0 ships writable memos). First-mover slot is open, and its
  natural home is exactly lumina-ui's widget state.

## Rung 1: `untrack(fn)` — scoped untracked reads

**What:** run a closure with dependency tracking suspended, so tracked reads
inside helpers you don't control add no edges. Completes the story started
by `get_untracked` (which covers direct reads and already guarantees
untracked-never-means-stale for `Computed`).

**Design:** in `src/api/state/node.rs`, tracking state is the thread-local
`ACTIVE_SOURCES: RefCell<Option<Vec<SourceEdge>>>`. `untrack` replaces the
current value with `None` and restores on exit through a drop guard (same
unwind discipline as `TrackingScope`):

```rust
pub fn untrack<R>(f: impl FnOnce() -> R) -> R {
    let prev = ACTIVE_SOURCES.with(|a| a.borrow_mut().take());
    // drop guard restores prev, then f(), guard fires
}
```

Nested `Computed` resolution inside the untracked scope must still track
*its own* sources — `run_tracked` installs a fresh `Some(vec)` regardless of
the current scope, so this works without special cases. Test exactly that:
an untracked read of a stale memo recomputes, subscribes the memo to its
sources, and adds no edge to the caller.

- **Size:** ~20 lines + ~40 test lines. Public fn on the state module,
  re-export from `api` and `lib`.
- **Trigger:** the first consumer helper that does tracked reads internally
  and gets called from an effect that must not subscribe (grep signal:
  someone writes `let _ = x.get_untracked();` three times in a row to
  launder one helper call).
- **Backstop: 2026-08-15** — or fold into whichever state-module change
  lands first; it is too small to deserve its own branch.

## Rung 2: Ownership scopes + `on_cleanup` — disposal as a graph property

**What:** every `Effect`/`Computed` created *while a computation is running*
is registered as a child of that computation. Before a computation re-runs
(and when it is dropped), its child subtree is disposed depth-first and
registered `on_cleanup` callbacks run. This is what makes dynamically
created effects safe:

```rust
Effect::new(move || {
    for item in items.get() {
        Effect::new(move || drive_hover_spring(item));  // leaks today
        on_cleanup(move || cancel_spring(item));         // impossible today
    }
});
```

Today the inner effects from the *previous* run stay alive (anything holding
their handle keeps them subscribed), and there is nowhere to hang teardown.
lumina-ui currently avoids this with manual ownership (the component
registry keys effects by widget id) — which works, but only for the
component system's own effects, and it is the reason `component.rs` carries
its own lifecycle machinery.

**Design sketch (Leptos `Owner::with_cleanup` is the reference spec):**

- Thread-local `CURRENT_OWNER: RefCell<Option<Weak<OwnerNode>>>`.
- `OwnerNode { children: RefCell<Vec<OwnerChild>>, cleanups: RefCell<Vec<Box<dyn FnOnce()>>> }`
  where `OwnerChild` holds a strong ref to a child node's disposal handle.
- `EffectInner`/`ComputedInner` gain an owner node; `run_tracked` (or a
  sibling `run_owned`) installs it as `CURRENT_OWNER` for the duration.
- Re-run path: **dispose children depth-first → run cleanups (reverse
  registration order) → then run the callback.** Disposal must not run user
  code while any RefCell in the resolve path is borrowed — same clone-first
  discipline the core already documents.
- `on_cleanup(f)` registers into the current owner; a documented no-op
  (debug_assert) outside any owner.
- `create_root(f)` escape hatch for children that must outlive parent
  re-runs (returns a disposal handle; this is also what the app runner would
  wrap the build effect in).
- Decide explicitly: does the lumina-ui component registry migrate onto
  owners, or coexist? Default answer: coexist first (owners are additive),
  migrate `component.rs` in a follow-up once owners have soaked.

Corners to settle in the real design: dropping an owner mid-flush (queue
holds weak refs — already safe); an effect disposing its own ancestor
(disallow via debug_assert, degrade to deferred disposal in release);
interaction with `Computing` state when a cleanup writes signals.

- **Size:** the largest rung. Estimate 300–500 lines in the state module +
  a design pass on `component.rs` interaction. Its own plan doc when
  triggered; this section is the seed.
- **Trigger (hard):** any of —
  (a) a build closure in lumina or lumina-ui stores dynamically-created
  `Effect`/`Computed` handles in a collection rebuilt per run (the
  `created.push(effect)` pattern — this is the leak);
  (b) the presence/toast host or any per-item animation needs teardown on
  item removal;
  (c) `component.rs` lifecycle code grows again (its manual ownership is
  this rung done by hand — third expansion means build the primitive).
- **Backstop: 2026-09-30.**

## Rung 3: Stores — per-field reactivity for nested state

**What:** one nested value, per-path subscriptions. `Signal<Vec<Todo>>`
today means toggling one checkbox clones the vec and re-runs every reader —
the 500-row list rebuilds for one row's flag. A store tracks reads at field
granularity:

```rust
#[derive(Store, Clone, PartialEq)]
struct Todo { done: bool, title: String }

let todos: Store<Vec<Todo>> = Store::new(vec![...]);
// row effect: reads todos.at(3).done() — re-runs only when that flips
// count label: reads todos.len() — re-runs only on push/remove
```

**Design direction (Leptos `reactive_stores` is the Rust precedent):** a
derive macro generates typed subfield lenses; leaf signals are created
lazily per accessed path and cached; writes notify the leaf plus a
structural version on ancestors (so `.len()`/iteration readers wake on
shape changes but not on leaf edits). No proxies in Rust — the macro *is*
the mechanism, which is why hand-rolling per-field signals doesn't scale
and why Floem/Sycamore never shipped this.

- **Size:** a real project — proc-macro crate + store runtime. Needs its own
  plan when triggered; do not start it casually.
- **Trigger (hard):** any of —
  (a) the inspector property panel (one struct, dozens of independently
  edited fields) starts causing visible rebuild cost;
  (b) any lumina-ui list/table example exceeds ~100 rows with per-row
  editing and profiling shows build-effect time dominated by unaffected
  rows;
  (c) a consumer asks for fine-grained collection state (watch
  lumina-builder — canvas object trees are the natural first customer).
- **Backstop: 2026-10-31.**

## Rung 4: Async resources — derived state that takes time

**What:** a computed whose computation is async, with the lifecycle state
machine built in: `Loading / Ready(T) / Error`, automatic re-fetch when the
fetcher's tracked sources change, previous value held while refetching (no
flash-of-blank on keystroke), stale in-flight responses discarded by
generation counter, and eventually suspense boundaries (subtree shows
fallback until resources under it resolve).

**Design direction:** `Resource<T>` = an internal `Signal<ResourceState<T>>`
plus a tracked effect that reads sources, bumps a generation, and spawns the
fetcher; completion writes back iff its generation is current. The hard
prerequisite is an **executor story**: wasm has `spawn_local`; native needs
a deliberate choice (Leptos abstracts this as `any_spawner` — either depend
on it or mirror it). That decision is the actual first task of this rung and
must precede any API.

- **Size:** moderate once the executor question is answered (~200–300 lines
  + executor plumbing). Suspense boundaries are a separate, later step that
  belongs to lumina-ui.
- **Trigger (hard):** the first async-derived UI need — texture-loading
  widget state, font-availability-driven UI, or any network-backed demo. Do
  **not** build ahead of this; the executor choice should be forced by a
  real consumer.
- **Backstop: 2026-12-31** (Q4 review alongside the wasm demo roadmap).

## Rung 5: Linked signals — derived until touched, resets on source change

**What:** a signal that follows a derivation until locally written, and
re-derives (discarding the local write) when the source changes:

```rust
// Selection follows the list: defaults to first item, user may pick
// another, and a list refresh resets it instead of dangling.
let selected = linked_signal({
    let items = items.clone();
    move || items.get().first().cloned()
});
selected.set(Some(items.get()[4].clone())); // user click — sticks
items.set(fetch());                          // source changed — re-derives
```

Without the primitive this is the two-signals-plus-`user_overrode`-flag
dance, hand-written per widget, with the reset case reliably wrong
somewhere. Widget state is its home turf: list/table/dropdown selection,
text inputs following a prop until edited, "custom" overrides of computed
defaults. Angular stabilized `linkedSignal` in v20; Solid 2.0 ships writable
memos; **no Rust system has it** — the reason to take this rung early.

**Design sketch:** `LinkedSignal<T>` wraps an internal `Computed<T>`
(the derivation) plus an override `Signal<Option<T>>` and the source
version observed at override time. `get()` resolves the computed; if its
version is newer than the override stamp, the override is cleared (the
derivation wins); otherwise the override wins. `set()` stores the override
stamped with the computed's current version. All pieces exist in the core
already — this is a composition, not a core change, which also answers
where it lives: `src/api/state/linked.rs`, ~150–250 lines with tests.
Semantic decisions to pin in tests: equality-cut sources do *not* reset an
override (version didn't bump — correct and desirable); `PartialEq` skip on
`set`; interaction with `batch`.

- **Trigger:** the next lumina-ui widget-state work that touches selection
  or prop-following inputs. Given `width_class()` is already handed off,
  the realistic slot is the selection-bearing widgets after that.
- **Backstop: 2026-08-31** — deliberately early; this is the competitive
  first-mover rung and the cheapest of the meaningful ones.

## Non-goals (for the ladder as a whole)

- No effect priorities or frame-scheduled flushing. The synchronous flush
  contract stays; if a render-phase tier is ever wanted, that is its own
  plan with its own audit (Solid 2.0 / Angular moved this way — noted, not
  adopted).
- No Send+Sync core. Thread-local single-window reactivity remains correct
  for a compositor; Leptos' dual-handle model solves a server-rendering
  problem Lumina does not have.
- No speculative implementation ahead of triggers for rungs 2–4. The
  backstop dates force a *decision*, not a build.

## Review protocol

At each backstop date (or when a trigger fires, whichever is first): update
this file — either mark the rung IMPLEMENTING with a link to its branch or
plan doc, or push the backstop with one recorded sentence of justification.
A rung whose backstop is pushed twice without a trigger firing gets demoted
to an explicit WON'T-DO-UNTIL-ASKED note so the list stays honest.

| Rung | Trigger class | Backstop | Est. size |
|---|---|---|---|
| 1. `untrack(fn)` | first laundering of `get_untracked` | 2026-08-15 | ~20 lines |
| 5. Linked signals | selection/prop-following widget work | 2026-08-31 | ~200 lines |
| 2. Ownership scopes | dynamic effects in build closures / component.rs growth | 2026-09-30 | 300–500 lines |
| 3. Stores | inspector panel or >100-row editing cost | 2026-10-31 | own plan |
| 4. Async resources | first async-derived UI consumer | 2026-12-31 | executor first |
