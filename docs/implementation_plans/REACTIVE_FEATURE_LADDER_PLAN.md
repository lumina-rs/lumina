# Reactive Feature Ladder Plan

**Status: IMPLEMENTING (branch `reactive-ladder`, target: next release).** All
five rungs plus the zero-clone ergonomics pass are scheduled together as one
cohesive, SemVer-additive upgrade on top of the glitch-free push-pull core
(`docs/completed/GLITCH_FREE_REACTIVE_CORE_PLAN.md`).

## Architectural position (settled)

Lumina remains **single-threaded and `Rc`-backed** on the UI thread rather than
moving reactive values into an arena behind `Copy` handles:

- **Zero stale-handle panics:** Any event closure holding a `Signal`, `Computed`,
  `LinkedSignal`, `Store`, or `Resource` holds a strong `Rc`, so handles cannot
  point to freed arena slots.
- **Explicit clones, minimized:** Closure captures still clone handles (aided by
  `lumina::clone!`), while this plan eliminates the remaining practical friction
  of `Rc`-based reactivity:
  1. **Value-clone friction** (`Signal::mutate`, `Signal::update_unchecked`,
     `Computed::with` / `with_untracked`, and per-field `Store` lenses).
  2. **Handle sprawl** (`Store<T>` collapses a struct of many signals into one
     handle; `LinkedSignal<T>` collapses source + override + flag into one).
  3. **Effect/cleanup lifecycle leaks** (`Owner` + `on_cleanup` auto-dispose
     child effects and cleanups without invalidating `Signal<T>` handles).
  4. **Async staleness** (`Resource<T, E>` with generation-stamped cancellation
     and `Reloading(T)` previous-value retention).

## Rung 0: Zero-clone ergonomics & docs

Small additive methods closing the remaining value-clone gaps:

- `Signal::update_unchecked(&self, f: impl FnOnce(&mut T))` — in-place mutation
  with unconditional notification (no `T: PartialEq`, no `T::clone()`).
- `Signal::mutate(&self, f: impl FnOnce(&mut T) -> bool) -> bool` — in-place
  mutation where the closure reports whether the value changed; notifies iff
  `true`, avoiding the `let old = value.clone();` that `Signal::update` performs.
- `Computed::with(&self, f: impl FnOnce(&T) -> R) -> R` and
  `Computed::with_untracked(&self, f: impl FnOnce(&T) -> R) -> R` — resolve and
  borrow the cached value without cloning `T`.
- `Computed::version(&self) -> u64` — mirrors `Signal::version()`.
- Update `lumina-website/docs/getting-started.html` to surface `clone!`,
  `Signal::with`, `StateStore`, and the new reactive primitives.

## Rung 1: `untrack(fn)` — scoped untracked reads

Run a closure with dependency tracking suspended so tracked reads inside
helpers add no edges to the enclosing `Effect` or `Computed`:

```rust
pub fn untrack<R>(f: impl FnOnce() -> R) -> R
```

- Implemented in `src/api/state/node.rs` via an unwind-safe `UntrackScope` guard
  that takes `ACTIVE_SOURCES` and restores it on drop.
- Nested `Computed` resolution inside `untrack` still calls `run_tracked`, so a
  stale memo recomputes and tracks *its own* sources without subscribing the
  caller.

## Rung 2: Ownership scopes + `on_cleanup` — disposal as a graph property

`src/api/state/owner.rs` adds hierarchical ownership scopes for `Effect`s and
cleanup callbacks while keeping `Signal<T>` values `Rc`-owned (so captured
signals never panic as stale):

- `Owner` — RAII handle (`!Clone`, disposes on `Drop` or explicit `dispose()`).
- `create_root<R>(f: impl FnOnce() -> R) -> (R, Owner)` — runs `f` under a
  fresh detached root `Owner` (escaping any enclosing owner) and returns `(R, Owner)`.
- `on_cleanup(f: impl FnOnce() + 'static)` — registers a teardown callback on
  the current `Owner` (no-op with `debug_assert!` outside any owner).
- `Effect::dispose(&self)` — immediately disposes an effect (detaching its
  sources, disposing child owners depth-first, running cleanups in reverse
  order) even if an outer handle still exists.
- Every `Effect` owns an `OwnerNode`:
  - Child `Effect`s created while an `Owner` is active attach to that `Owner`
    (staying alive even if the caller ignores the returned `Effect` handle).
  - Before an `Effect` re-runs (and when it drops or is disposed), its child
    owners dispose **depth-first**, child effects detach from their sources,
    and registered `on_cleanup` callbacks run in **reverse registration order**
    — all with zero `RefCell` borrows held across user callbacks.
  - `Computed` also owns a local `OwnerNode` for cleanups registered during a
    compute run, disposed before recompute and on drop.
- **Safety corners:**
  - Dropping an owner mid-flush is safe because `FLUSH_QUEUE` holds `Weak`
    references and disposed effects check `disposed` before running.
  - An owner disposing itself or an ancestor from inside a cleanup is guarded
    against re-entrant double-disposal via the `disposed` flag (already-disposed
    owners are idempotent no-ops).
- **lumina-ui integration:** `component()` runs its inner `Effect` under an
  isolated `Owner` (via `create_root`) stored on `ComponentState`, so `on_cleanup`
  and nested `Effect::new` inside any `component()` build closure automatically
  dispose on component rebuild and unmount without leaking.

## Rung 3: `Store<T>` + `#[derive(Store)]` — per-field reactivity

Per-path fine-grained reactivity without `std::any::Any`, downcasting, `unsafe`,
or panicking collection access:

- **Core (`src/api/state/store.rs`):**
  - `Store<T>` wraps `Rc<StoreInner<T>>` holding the single source-of-truth
    `value: RefCell<T>` plus a lazy `TriggerTree` of valueless `TriggerNode`s
    implementing `ReactiveNode`.
  - Paths use a compact static enum `PathSegment::Field(u16) | PathSegment::Index(usize)`.
  - Each path has a value trigger; collection paths also carry a separate
    `len` (structural) trigger so `todos.len()` wakes on `push`/`pop`/`remove`
    without waking on leaf edits like `todos.at(3).done().set(true)`, and
    `push` wakes `len` without waking existing elements `0..old_len`.
  - Whole-store / parent reads subscribe to a subtree-dirty trigger notified on
    any write inside that prefix; leaf writes notify the leaf trigger plus
    ancestor subtree triggers, and whole-parent replacement notifies all
    existing descendant triggers under that prefix.
  - Typed lenses:
    - `StoreField<Root, V>` (for direct struct fields — infallible borrow/get/set/update/mutate).
    - `OptionField<Root, V>` (for `Vec<T>` `.at(i)` and `Option<T>` `.as_some()` —
      infallible API returning `Option<V>` / `Option<R>` / `bool`, never panics
      when an index is removed or `None`).
    - Collection helpers on `StoreField<Root, Vec<E>>` (and `OptionField<Root, Vec<E>>`):
      `len()`, `is_empty()`, `at(index)`, `push(item)`, `pop()`, `remove(index)`,
      `clear()`, `swap_remove(index)`.
- **Proc-macro (`crates/lumina-macros`):**
  - Workspace member `lumina-macros` (re-exported by `lumina` behind default
    feature `macros`) provides `#[derive(Store)]` for named structs.
  - Generates an extension trait (`<StructName>StoreFields`) implemented for
    `Store<S>`, `StoreField<Root, S>`, and `OptionField<Root, S>`, giving
    ergonomic chained access (`state.todos().at(3).done().get()`).

## Rung 4: `Resource<T, E>` — async derived state

Async derived state (`src/api/state/resource.rs`) that works identically across
native desktop, WASM/browser, and deterministic unit tests with zero new
external crate dependencies:

- `#[non_exhaustive] pub enum ResourceState<T, E = String>`:
  - `Loading` (initial fetch in flight, no prior value)
  - `Ready(T)` (latest fetch settled)
  - `Reloading(T)` (new fetch in flight while preserving the previous value)
  - `Error(E)` (latest fetch failed)
- `Resource<T, E>` wraps an internal `Signal<ResourceState<T, E>>`, a monotonic
  `generation: Rc<Cell<u64>>`, a `disposed: Rc<Cell<bool>>`, and a tracked
  `Effect` (automatically owned by the enclosing `Owner` if present):
  - `source: impl Fn() -> S + 'static` runs synchronously on the UI thread (can
    read `!Send` signals/stores).
  - `fetcher: impl Fn(S) -> Fut + 'static` produces the `Future<Output = Result<T, E>>`.
  - When `source` changes (or `refetch()` is called), `generation` increments,
    state transitions `Ready(v) -> Reloading(v)` (or stays `Loading`), and the
    future is spawned; completion writes back iff `!disposed && gen == current`.
- **Executor story (zero lock-in, zero new deps):**
  - **WASM (`wasm32`):** spawns directly on `wasm_bindgen_futures::spawn_local`
    and writes back on the UI thread.
  - **Native:** pluggable thread-local `TaskSpawner` hook (`set_task_spawner` +
    `set_task_waker`) with a built-in default that runs `Send + 'static` futures
    on a background thread via `pollster::block_on` and delivers results into a
    thread-local completion queue drained by `drain_async_tasks()` (called by
    `AppLoop` and `lumina-ui::AppRunner` each frame, waking the event loop via
    `EventLoopProxy`). Apps using Tokio/smol can call `set_task_spawner` once at
    startup; unit tests can install a deterministic manual spawner or call
    `drain_async_tasks()`.

## Rung 5: `LinkedSignal<T>` — derived until locally written

`src/api/state/linked.rs` provides writable derived signals:

- `LinkedSignal::new(compute: impl Fn() -> T + 'static)` (shorthand: `linked_signal(...)`)
- `LinkedSignal::from_source(source: impl Fn() -> S + 'static, compute: impl Fn(&S, Option<&T>) -> T + 'static)` —
  passes the previous settled value when re-deriving (e.g., preserving list
  selection if the previously selected item still exists in a refreshed list).
- Composed over Lumina's glitch-free `Computed` + version-stamped override
  `Signal`:
  - Equality-cut upstream changes do *not* bump source version and therefore
    preserve the local override.
  - Output equality cuts propagate downstream (if a source refresh happens to
    derive the same value as the override, downstream effects do not re-run).
  - Supports `get()`, `get_untracked()`, `with()`, `with_untracked()`, `set()`,
    `update()`, `mutate()`, `reset()`, and `is_overridden()`.

## Non-goals

- No `Copy` arena-allocated signal handles — `Rc` lifetime safety is preserved.
- No `Send + Sync` reactive graph — thread-local single-window reactivity stays
  the model; off-thread work crosses via `Resource` / `MainThreadSender`.
- No effect priority scheduler — the synchronous push-pull flush contract stays.
