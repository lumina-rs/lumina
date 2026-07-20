# Glitch-Free Reactive Core Plan

**Status: COMPLETE (2026-07-18, branch `reactive-core`).** Implemented as specified: audit recorded below (no consumers rely on nested execution, so phases 2–4 landed as one rewrite commit), `src/api/state.rs` became the `src/api/state/` module (node/signal/computed/effect), all semantics-change tests flipped, new diamond/laziness/re-tracking/cycle/drop tests plus the randomized-DAG proptest are in `state/tests.rs` and `state/proptests.rs`, and lumina-ui's RESPONSIVE_DESIGN.md rebuild-granularity note was updated (lumina-ui 688034c). One deliberate deviation from the Design section: the `ReactiveNode` trait exposes `state`/`set_state`/`for_each_observer` accessors and the mark phase lives in free functions (`mark_dirty`/`mark_check`) rather than a `mark()` method — same algorithm, less duplication across the three node types. The original trigger analysis is kept below for context.

**Original trigger (for the record):** whichever comes first: (a) lumina-ui's build path starts mixing raw-signal and derived reads in the same build closures (the moment both `viewport()` and a `Computed<SizeClass>` are readable, a diamond is one innocent line away), or (b) the first double-triggered presence/FLIP/spring side effect traced to a glitch run.

## Context

The reactive core (`src/api/state.rs`) propagates **push-only, synchronously, depth-first, in subscription order**. `Signal::set` (`state.rs:144`) walks its observer list via `notify_observers` (`:207`) and runs each effect to completion before the next; a `Computed` (since c8b44aa) is an internal effect that recomputes on source change and writes an internal signal whose `PartialEq` skip gates downstream notification.

### The diamond glitch

For A→B, A→C (both `Computed`), effect E reading B and C:

1. `A.set()` runs B's internal effect first → B's value changes → `B.value.set()` fires **nested**, immediately running E — which reads new-B and **stale-C**. E has observed a state that never logically existed.
2. Control returns to A's observer walk; C recomputes → E runs a second time.

`batch()` does not help: the pending queue (`:589`) is flat and order-blind — B's effect, C's effect, and E drain in insertion order with the same nested-notification problem during the flush. The same shape occurs without any `Computed` at all when an effect reads both a signal and anything derived from it.

Because every run completes before the next frame, **pixels are never wrong** — the glitch run's output is overwritten before presentation. The real hazards are:

- **Wasted work**: rebuilds double per upstream change and multiply through diamond depth.
- **Side-effectful rebuilds**: presence enter/exit triggers, FLIP captures, and spring restarts keyed off a rebuild can double-fire or fire off a phantom intermediate state. This is the failure mode that will eventually be user-visible.

### Two adjacent defects the same rewrite removes

- **Additive dependency tracking**: `Signal::get` (`:116`) only ever *adds* observer edges; nothing removes a subscription when a run stops reading a signal. `effect_retracks_dynamic_dependencies` passes because the stale source's notification recomputes to an unchanged value — the dead edge still costs a wake-up per stale-source change, forever.
- **The eager-memo trade-off**: `Computed` recomputes per source change even if never read, because in a push-only world notification *is* execution — you must recompute to know whether to notify. This was documented as fundamental at merge time. It is fundamental *to push-only propagation*, not to the problem.

### Why this is not patchable

A two-tier flush (computed-effects drain before plain effects) fixes only depth-2 diamonds and silently breaks on computed-of-computed. Height-based priority scheduling (MobX-style) generalizes but requires dynamic height maintenance under re-tracking (heights can increase mid-flush, forcing re-queues) and stays eager. Every mature system (Solid, Reactively, Vue 3.4+, Angular signals, the TC39 signals proposal) converged on the same endpoint; build that endpoint directly.

## Goal

Rebuild propagation as **push-pull mark-and-sweep**:

- **Push (cheap)**: `set()` runs no user code. It marks direct observers `Dirty`, transitively marks their observers `Check` (stopping at existing marks), and appends encountered *effects* to a flush queue. O(edges) flag flips.
- **Pull (consistent)**: when an effect flushes — or anyone reads a `Computed` — the node resolves itself first: if `Check`, resolve each dependency in read order (recursively); recompute only if some dependency's **value version** bumped; compare with `PartialEq` and bump own version only on real change. If everything resolves clean, the effect's callback is skipped.

Resulting invariants, per transaction (one `set()` outside `batch`, or one `batch`):

1. Every effect callback runs **at most once**.
2. Every value an effect reads is the transaction's **settled** value (glitch-freedom).
3. A node recomputes **at most once**, and only if actually reachable from a live effect or read (laziness — an unread `Computed` costs one flag write per upstream change).
4. Equality cuts propagate transitively: a recompute-to-equal value stops the wave.

Public API is unchanged: `Signal`, `Effect`, `Computed`, `batch`, `memo`, `effect` keep their signatures. Semantics only strengthen.

## Non-goals

- No async/frame-deferred effect scheduling — `set()` still flushes before returning when not batched (code relies on "effects have run when `set()` returns").
- No cross-thread reactivity; the core stays thread-local (wasm-compatible by construction).
- No effect priorities or user-visible scheduler API.
- No height/topological scheduler — explicitly rejected above.

## Design

### Node model

One type-erased trait unifies anything that can be depended on:

```rust
trait ReactiveNode {
    /// Resolve this node to the current transaction: if Check, resolve
    /// sources; if Dirty (or a resolved source's version bumped), recompute.
    /// Returns true if this node's value version changed.
    fn resolve(self: Rc<Self>) -> bool;
    fn state(&self) -> NodeState;            // Clean | Check | Dirty | Computing
    fn mark(&self, state: NodeState);        // mark-phase entry; recurses to observers
    fn version(&self) -> u64;
}
```

Three implementors: `SignalInner<T>` (source: `resolve` is a no-op returning whether its version bumped this transaction), `ComputedInner<T>` (derived: stored compute closure, cached value, version), `EffectInner` (sink: callback; "recompute" = run the callback). `Computed` stops being effect-plus-signal — it becomes a first-class node.

### Edges

- **Sources (downward, strong, ordered)**: each derived/effect node holds `Vec<Rc<dyn ReactiveNode>>` of what it read last run, *in read order* — resolution must follow read order so short-circuit logic (`if flag.get() { a.get() } else { b.get() }`) resolves the branch signal before the branch body.
- **Observers (upward, weak)**: unchanged direction — `Vec<Weak<dyn ReactiveNode>>`. Ownership stays acyclic; dropping the last `Computed`/`Effect` handle still releases everything.
- **Re-tracking**: each run rebuilds the source list; edges present in the old list but not the new one remove their observer back-edge. This deletes the additive-tracking defect. `CURRENT_EFFECT` (`:42`) generalizes to the currently-resolving node; the save/restore discipline of `with_tracking` (`:328`) carries over unchanged.

### Transactions

Every `set()` becomes an implicit transaction: bump a global transaction counter, run the mark phase, then flush the effect queue — unless `BATCH_DEPTH > 0`, in which case marks accumulate and the outermost `batch` exit flushes. `batch()`'s dedup machinery (`:220`-ish) disappears: marking an already-marked node is a no-op, and the flush queue naturally holds each effect once.

Signal write variants map cleanly:
- `set`: `PartialEq` check → store, bump version, mark (current behavior preserved, `mark_signals_dirty` stays here).
- `set_unchecked` (`:167`): store, bump version unconditionally, mark.
- `set_quiet` (`:178`): store only — no version bump, no mark. Document loudly: a later resolve will *not* see the quiet write as a change (identical to today's contract).

### Reads

- `Signal::get`: track edge (as today) + return value. Sources never resolve.
- `Computed::get`: track edge, `resolve()`, return cached value. **Untracked reads still resolve** — `get_untracked` returns a settled value, it just adds no edge. `Debug` for `Computed` reads the cached value *without* resolving (must not run user code from `fmt`).

### Corners that need explicit decisions

- **Writes during flush**: an effect callback calling `set()` marks and appends to the *live* flush queue (same transaction). Terminates unless there is a true cycle; the existing `running` guard becomes the `Computing` state.
- **Cycles**: a node reached while `Computing` (computed reading itself, mutually recursive computeds) returns its cached value, skips the recompute, and `debug_assert!`s with a message naming the cycle. No panic in release — no-panics is crate law.
- **Drop during flush**: queue holds `Weak`; dead entries skip (as `flush_pending_effects` does today).
- **RefCell discipline**: never hold a value or source-list borrow across recursive `resolve()` calls — resolution re-enters user code. Take/clone, recurse, write back. This is the highest-risk implementation detail; every borrow in the resolve path gets a comment stating why it cannot be live across recursion.
- **Effect skip semantics**: an effect marked `Check` whose sources all resolve clean does *not* run its callback — this preserves "observers notified only on value change" at zero recomputes, which is the whole point.

### Deliberate semantics changes

| Today | After | Why |
|---|---|---|
| `Computed::new` computes immediately | First `get()` or first flush computes | Laziness; construction inside build closures gets cheaper |
| Unread `Computed` recomputes per source change | Never recomputes | The eager-memo trade-off dissolves |
| Diamond: effect runs twice, once inconsistent | Runs once, consistent | The point |
| Stale dependencies wake nodes forever | Edges removed on re-track | Additive-tracking fix |
| Nested effect runs mid-`set()` | Effects run from the flush queue, still before `set()` returns | Ordering contract preserved; *nesting* is not |

The last row needs a **pre-implementation audit**: grep every `Effect::new`/`Signal::set` consumer (`src/web/bridge.rs`, `src/layout/timer.rs`, `src/math/animation_events.rs`, `src/api/events.rs`, `src/api/view.rs`; lumina-ui `app.rs`, `component.rs` (7 sites), `theme/mod.rs`, `widgets/`) for reliance on *nested* execution order — effect X observing effect Y's writes mid-run. Expected: none, since batching already defers nesting today and nothing may depend on non-batched nesting specifically. Verify, don't assume.

### Audit findings (2026-07-18)

Both repos swept exhaustively; **no SUSPECT sites**. The semantics changes above are unobservable to all current consumers.

**lumina**: `Effect`/`Computed` are instantiated in exactly one place — `state.rs`'s own `#[cfg(test)]` module. Zero production creation sites. The `Effect` in `compositor/render/*` is an unrelated render-plan enum. Apparent usage in `web/bridge.rs`, `api/view.rs`, `api/events.rs`, `layout/timer.rs` is doc examples or tests. The only production signal writes (`math/animation_events.rs` `emit_*` → `set_unchecked`) fire from frame-loop tick code at top level, never inside an effect callback.

**lumina-ui**: zero `Computed`/`memo` sites (so the laziness changes have no consumers). Exactly two production effects, both build effects — `component.rs:162` and `app.rs:1086` — plus five test effects. Every effect callback writes only non-reactive `Cell`/`RefCell` state (`pending_view`, `dirty`, `needs_rebuild`, `first_run`); all 402 `Signal` write sites live in event handlers or per-frame/lifecycle code running from top-level dispatch. The one behavior lumina-ui depends on — top-level `set()` synchronously re-running build effects before returning — is preserved by the rewrite.

Consequence for sequencing: with no external consumers to keep afloat mid-migration, phases 2–4 need no intermediate scaffolding (there is nothing to break between commits); they land as one coherent rewrite commit, with the test suite as the gate.

## Validation

Port every existing test; the ones that change encode the semantics table above (e.g. `computed_caches_value_between_reads` asserts compute count 0 after construction, 1 after first read).

New unit tests:
- Diamond A→B, A→C, E(B,C): one E run per `A.set`, values consistent.
- Deep chain and computed-of-computed diamond (the case tier hacks fail).
- Transitive equality cut: A→B→C→E where B recomputes equal — C never recomputes, E never runs.
- Laziness: unread computed's compute count stays 0 across source changes; first read computes once.
- Re-tracking removes edges: after a branch switch, the stale source's `set` neither recomputes nor wakes anything (assert via compute count *and* observer-list length — tests live in-module).
- Writes inside effects: convergent cascade settles in one flush; cycle hits the `Computing` guard without panic.
- Drop mid-flush; drop releases all edges both directions.
- `set_quiet`/`set_unchecked`/`get_untracked` contracts under the new model.

Property test (the highest-value item): generate random DAGs (signals → computeds → effects, random fan-in/out, random dynamic-branch computeds) and random update sequences, half wrapped in `batch`. Assert per transaction: each effect ran at most once; every value each effect read equals that value's settled post-transaction value; compute counts never exceed reachable-dirty counts; after dropping random nodes, no callback fires from dropped subgraphs. Run alongside the existing spring proptests in CI.

Perf sanity (not a benchmark): mark phase touches each edge at most once per transaction — assert with an instrumented counter on the proptest DAGs.

## Sequencing

Single branch, phases keep the suite green throughout:

1. **Audit** consumers for nested-execution reliance (above). Half a day; findings recorded here before any code.
2. **Versions + trait under current behavior**: introduce `ReactiveNode`, versions, and bidirectional edges on `SignalInner`/`EffectInner` while keeping push-only propagation. Pure refactor, tests identical.
3. **Transactions**: implicit mark-and-flush for plain effects (no `Computed` change yet). Diamond-of-effects tests land here.
4. **`Computed` as first-class lazy node**: delete the internal effect+signal pair; pull-based resolve; semantics-change tests flip here.
5. **Proptests + docs**: DAG property test; rewrite module docs (the glitch caveat in `Computed`'s rustdoc becomes a glitch-freedom guarantee); update lumina-ui's RESPONSIVE_DESIGN.md rebuild-granularity note.

Estimate: the core is a focused rewrite of one file growing it roughly 3–5×, pure logic, no GPU surface — the best test-to-effort ratio in the codebase. The risk lives entirely in the corners list and the audit, not in the algorithm.
