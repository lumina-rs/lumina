# Retire `ViewTree::find_view_recursive` in Favor of `view_at`

**Status:** Complete — `find_view_recursive` is fully retired (implementation landed in `685b885`); `view_at` / `view_at_mut` are the replacements
**Depends on:** `view-paths-fix` branch (view_paths index landed in lumina)
**Not blocking:** §4d benchmark — not in the partial-update hot path

## Context

The `view_paths` work on branch `view-paths-fix` added an O(depth)
`HashMap<ViewId, Vec<usize>>` index to `ViewTree` and the public helpers
`view_at` / `view_at_mut` that descend it. `patch_subtree` and `find_parent`
were rewritten against the index; the legacy `find_in` free function was
deleted.

A second O(tree) DFS helper — `ViewTree::find_view_recursive` — survives
unchanged because it is not on the partial-update hot path that the §4d
benchmark measures. It is still the only id→`&View` path used by event
dispatch, winit integration, and several lumina-internal accessors. As
of `view-paths-fix @ dbdad27` there are **28 production call sites** and
**3 test call sites** (31 total) distributed across three files.

Leaving it in place creates semantic drift: the codebase has two ways to
resolve a `ViewId` to a `&View`, and the wrong one is the shorter name
to reach for. This plan retires `find_view_recursive` and migrates every
caller to `view_at`.

## Why this matters

### Architectural coherence

The entire motivation for `view_paths` was "ViewId→View should be
O(depth), not O(tree)." The plan that introduced it explicitly noted
that event-dispatch and a11y call sites would benefit from the same
index "even though those weren't in the perf budget." Keeping a second
DFS helper alive contradicts the primitive we just built.

### Clippy already noticed the shape problem

`find_view_recursive` is annotated `#[allow(clippy::only_used_in_recursion)]`
at `src/layout/view_tree.rs:2144`. The `self` parameter is unused inside
the recursion — clippy flagged it because the signature lies. The method
lives on `ViewTree` but only needs the tree root, which it takes as an
explicit `view: &View` argument that every production caller passes as
`&self.root`. No caller ever passes a sub-tree. The parameter is a fossil.

### Event dispatch can walk the tree N times per event

Grep of `view_tree_events.rs` shows several code paths that call
`find_view_recursive` multiple times for different ids in one dispatch.
Examples:

- `view_tree_events.rs:1329, 1352, 1371, 1383` — four separate DFS walks
  inside a single `DragAction` match arm, one per action variant. A
  single drag operation can trigger 4+ full-tree walks per frame.
- `view_tree_events.rs:416, 440, 452, 488` — hover/pointer routing does
  repeated lookups for the hovered view, previously hovered view, and
  pressed view in the same dispatch.

Human-input rates mean this is invisible today. It is still waste, and
it grows with tree size at the same rate as the bug the §4d work fixed.

### Public API symmetry

`view_at(id)` is the public name. `find_view(id)` is a `pub(crate)`
wrapper at `view_tree.rs:1005` that just forwards to `find_view_recursive`.
This is three names for the same operation. The target state is one:
`view_at`.

## Current state

### Helper definition

```rust
// src/layout/view_tree.rs:2144
#[allow(clippy::only_used_in_recursion)]
pub(super) fn find_view_recursive<'a>(
    &'a self,
    view: &'a View,
    target_id: ViewId,
) -> Option<&'a View> {
    if view.id() == target_id {
        return Some(view);
    }
    for child in &view.children {
        if let Some(found) = self.find_view_recursive(child, target_id) {
            return Some(found);
        }
    }
    None
}
```

Plus the `pub(crate)` forwarder at `view_tree.rs:1005`:

```rust
pub(crate) fn find_view(&self, view_id: ViewId) -> Option<&View> {
    self.find_view_recursive(&self.root, view_id)
}
```

### Call sites (post-`view-paths-fix`)

All in `src/layout/`, all `pub(super)`-contained:

| File | Production callers | Test callers | Notes |
|---|---:|---:|---|
| `view_tree.rs` | 6 | 0 | Includes `find_view`, `get_style`, `get_type_name` (a11y-gated), and similar accessors |
| `view_tree_events.rs` | 20 | 3 | Event dispatch, drag actions, focus navigation, keyboard routing |
| `view_tree_winit.rs` | 2 | 0 | Winit pointer/focus integration |
| **Total** | **28** | **3** | |

Exact line numbers (from `view-paths-fix @ dbdad27`):

```
src/layout/view_tree.rs:1007       find_view wrapper
src/layout/view_tree.rs:2140       get_style
src/layout/view_tree.rs:2219       get_type_name (a11y-gated)
src/layout/view_tree.rs:2266       (accessibility helper)
src/layout/view_tree.rs:2413       (inspector/type helper)
src/layout/view_tree.rs:2448       (accessibility helper)

src/layout/view_tree_winit.rs:126  pointer routing
src/layout/view_tree_winit.rs:414  focus routing

src/layout/view_tree_events.rs:147, 192, 205, 218, 240,
                                416, 440, 452, 488, 564,
                                756, 788, 908, 1112, 1147,
                                1219, 1329, 1352, 1371, 1383
(tests at 2870, 2900, 2944)
```

Every single production caller passes `&self.root` — none uses the
second parameter to walk a sub-tree. The `view: &'a View` argument is
dead weight at every site.

## The fix

### Step 1 — Replace callers with `self.view_at(id)`

All 28 production call sites become:

```rust
// Before
let view = self.find_view_recursive(&self.root, view_id)?;

// After
let view = self.view_at(view_id)?;
```

Identical return type (`Option<&View>`), identical semantics,
O(depth) lookup via `view_paths`.

Inside `view_tree.rs` the `find_view` wrapper at line 1005 becomes
either (a) a one-line forward to `view_at` or (b) deleted in favor of
inlining `view_at` at its six callers. **Preferred: delete it.** Two
names for the same public operation is the confusion we're fixing.

### Step 2 — Replace test callers with `view_at`

The three test callers at `view_tree_events.rs:2870, 2900, 2944` use
the form `tree.find_view_recursive(tree.root(), id)`. They become
`tree.view_at(id)`.

### Step 3 — Delete `find_view_recursive`

Once no callers remain, delete the definition at `view_tree.rs:2144`
along with its `#[allow(clippy::only_used_in_recursion)]` annotation.
Delete the `find_view` wrapper at `view_tree.rs:1005`.

### Step 4 — Verify nothing else references it

```bash
cd <workspace>/lumina
grep -rn "find_view_recursive" src/ tests/ benches/ examples/
grep -rn "\.find_view(" src/ tests/ benches/ examples/  # the wrapper
```

Should return zero matches.

### Step 5 — Run the test suite

```bash
cargo test --features "testing" --lib
cargo test --features "testing dev-tools a11y" --lib
```

Behavior is bitwise identical — `view_at` uses the same
`view_paths` index that every other post-`view-paths-fix` operation
uses, and `view_paths` is already validated by the
`debug_verify_view_paths` invariant + 10 unit tests + 3 proptest runs.
No new tests required for this change; regressions would show up in
the existing event-dispatch and winit test suites.

## Why this is safe

### Containment

`find_view_recursive` is `pub(super)` — visibility ends at the
`layout` module. No external crate, example, bench, or test outside
`src/layout/` references it. The blast radius is the three files
already listed.

### API equivalence

`ViewTree::view_at(id)` → `Option<&View>` and
`ViewTree::find_view_recursive(&self.root, id)` → `Option<&View>` are
return-type and lifetime identical. The latter's lifetime ties to
`&'a self.root`, which is equivalent to the former's `&self`.

### Maintenance pressure drops

`view_paths` is the *single* index maintained across mutations
(`set_root` repopulates it; `patch_subtree` targets descendants). Every
additional consumer that reaches into the tree via `view_at` rather
than a bespoke DFS concentrates reads on the same index, making future
invariant bugs cheaper to catch (they show up in the
`debug_verify_view_paths` assertion rather than as silent "wrong view"
results).

### No behavioral change

Both implementations locate the same `View` in the same tree. The
difference is cost and clarity. No caller observes anything except the
return value. There is no ordering, no iteration, no side effect to
diverge on.

## Risk analysis

| Risk | Likelihood | Mitigation |
|---|---|---|
| A caller actually uses the `view: &View` parameter to walk a sub-tree | **Very low** — grep confirms all 28 production sites pass `&self.root` | Read every call site during the migration; do not assume |
| `view_paths` is out of sync at the moment of a migrated lookup | Very low — the invariant check catches this in debug, and the only mutators (`set_root`, `patch_subtree`) already maintain it | Existing `#[cfg(debug_assertions)] debug_verify_view_paths` guards both mutation points |
| Clippy or rustc emits new warnings after deletion | Low | `cargo clippy --all-targets -- -D warnings` as a gate |
| A a11y-feature-gated caller is missed in the migration pass | Moderate (gated code is easy to overlook) | Compile with `--features a11y` explicitly in the verification step |
| Event-dispatch tests regress due to unrelated reason while this PR is open | Low | Migration is mechanical — if tests fail, revert one file and bisect |

## Scope boundaries

### In scope
- `find_view_recursive` definition and its `find_view` wrapper
- All 28 production call sites in `src/layout/`
- All 3 test call sites in `src/layout/view_tree_events.rs`

### Out of scope
- **Any other O(tree) walk in the codebase.** `view_tree_hit_test::find_interactive_ancestor` is a separate primitive (it walks the tree looking for a predicate match, not an id lookup) and is not affected. Leave it alone.
- **`collect_keys_recursive` / `record_visual_hashes` / `view_has_continuous_animation`.** These are intentional *full* walks — they visit every node to do work at each one. They are not id lookups and `view_paths` doesn't help them.
- **The `view_tree_events.rs` multi-lookup dispatch shapes** (e.g., the 4 sequential DFS walks in the drag `match`). After migration these become 4 O(depth) walks, which is correct. Restructuring to cache a single lookup across arms is a *separate* ergonomic cleanup that should not be bundled here.
- **Benchmarking.** This change is not in the §4d hot path. No bench numbers need to move for this PR to land. If anything measurable changes, it's a bonus.

## Completion criteria

A PR implementing this plan is **not done** until:

1. `grep -rn "find_view_recursive" src/ tests/ benches/ examples/` returns zero matches.
2. `grep -rn "\.find_view(" src/ tests/ benches/ examples/` returns zero matches (the wrapper is gone).
3. `cargo build --features "testing"` succeeds.
4. `cargo build --features "testing dev-tools a11y"` succeeds.
5. `cargo test --features "testing" --lib` runs clean.
6. `cargo test --features "testing dev-tools a11y" --lib` runs clean (modulo the pre-existing stack-overflow in `tools::physics_recorder` / `tools::timeline_overlay` that are tracked separately on `main`).
7. `cargo clippy --all-targets --features "testing" -- -D warnings` runs clean.
8. WASM build: `cargo build --release --target wasm32-unknown-unknown --no-default-features --features "testing"` succeeds. (Event dispatch lives in `view_tree_events.rs` which is compiled on WASM; verify no `#[cfg(not(target_arch = "wasm32"))]` gate gets broken.) **Correction (see `NO_TEXT_BUILD_SUPPORT_PLAN.md`):** this command was wrong — `--no-default-features` strips `text` and tests the no-text configuration, not WASM viability. The correct gate is `cargo check --target wasm32-unknown-unknown --features "testing"`.

## Estimated scope

~60 lines touched across three files, almost all single-line substitutions. The definition + wrapper deletion removes roughly 20 lines net. No new tests, no new types, no new invariants. Read-review should be straightforward: every diff hunk is of the form `find_view_recursive(&self.root, X)` → `view_at(X)`.

## Follow-ups surfaced by this work

These are observations, not work items this plan commits to:

- **Drag dispatch redundancy** (`view_tree_events.rs:1329–1391`). Four sequential `view_at` lookups in the same action loop could become one cached `Option<&View>` resolved at match entry, if a future ergonomics pass wants to tighten the hot path further.
- **`find_interactive_ancestor`** (`view_tree_hit_test.rs:165`) is still a DFS because it takes a `&View` root and walks looking for a predicate. It's not an id→view lookup, so `view_paths` doesn't apply, but a separate "walk ancestors by `parent_of`" rewrite could make it O(depth × matches) instead of O(tree). Tracked separately if and when it shows up in a profile.
- **`get_type_name` and friends in `view_tree.rs:2210+`** currently call `find_view_recursive` followed by more work on the returned view. Post-migration they become `view_at(id)?` — same shape, just faster. No structural cleanup needed.

---

*The primitive is `view_paths`. Every id→view lookup in the codebase should route through it. This plan finishes that job in the part of the codebase the §4d plan explicitly left alone.*
