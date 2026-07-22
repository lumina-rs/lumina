# Unified (accumulating) `view_tree` API

> **Status:** COMPLETE (2026-07-22, branch `unified-view-tree`). Implemented as
> designed, with one refinement: the explicit-`quads()` seeding lives in
> `extend_quads` (not the tree helper), so `add_render_data` gets the same
> explicit-first merge and quads-only frames keep the zero-copy borrowed-slice
> path. Frame-level unit tests for the four pinned behaviors are not
> constructible headless (`Frame` requires a window `SurfaceTexture`); the
> compositing semantics are pinned by the existing goldens (`z_interleaving`,
> `mixed_trees`, frame-api-path RTT) and the a11y/overlay/RTT union holds by
> construction — all verbs funnel through one `accumulate_tree`.
>
> Original design record follows. Approved (Option 1) for the Health Analysis
> (2026-07-20) below-the-line item: *"`view_tree()` / `add_view_tree()` verb
> pairing enforced by a runtime assert rather than one accumulating API."*
>
> **Goal:** collapse the four frame-builder verbs
> (`view_tree`, `animated_view_tree`, `add_view_tree`, `add_animated_view_tree`)
> into **two accumulating verbs** (`view_tree`, `animated_view_tree`). One call
> renders a single tree with every feature; N calls layer trees by z. The
> `used_view_tree` / `used_add_view_tree` mutual-exclusion `debug_assert!`
> (silent in release) is deleted because there is nothing left to mix.

## Why this is a refactor, not a rename

The two families are **not** the same code with different accumulation. Neither
is a strict superset of the other — each renders things the other drops. A
unified verb must be the **union** of both, so the work is reconciling four real
behavioral divergences, not renaming methods.

### Behavior matrix (as of `main`, `src/backend/renderer.rs`)

| Capability | `view_tree` / `animated_view_tree` (single, **replace**) | `add_view_tree` / `add_animated_view_tree` (multi, **accumulate**) |
|---|---|---|
| Quad storage | `view_tree_quads = Some(..)` (replaces) | `extend_quads` → `accumulated_quads` |
| Per-tree overlays | **YES** — `render_overlays(tree, ..)` | **NO** |
| RTT for transformed trees (`needs_rtt`) | **NO** | **YES** — defers into `rtt_trees` |
| Platform state (cursor/IME) | `capture_platform_state(tree)` (full) | accumulative: `cursor_for_hovered_view` last-wins + any-focused IME |
| a11y bridge (animated only) | **YES** — `a11y_bridge.update(..)` | **NO** — *latent gap, see below* |
| Explicit `.quads()` merge | replace-merge into `quads` | via `.quads()` reconciliation (`extend`) |

**Latent bug this fixes:** `add_animated_view_tree` never calls
`a11y_bridge.update(..)` (verified: zero `a11y_bridge` references in its body),
so a layered/animated UI silently loses AccessKit updates. The unified animated
verb closes this by construction.

**Latent capability this unlocks:** a single transformed tree rendered through
today's `view_tree` gets **no** RTT treatment (only the `add_*` path checks
`needs_rtt`). After unification a lone transformed tree is RTT-composited
correctly — a strict gain, but a behavior change to golden-verify.

### Finalization already tolerates one storage model

`present()` (`renderer.rs:3569`) resolves quads as: `accumulated_quads` if
`Some`, else `view_tree_quads` (`renderer.rs:3614-3622`); `rtt_trees` are
composited separately (`:3720`). So the target — **always accumulate, drop
`view_tree_quads`** — needs no change to `present()`; it already prefers the
accumulator.

## Target design

Two verbs, each **accumulating** and each the union of all capabilities:

```rust
// One tree, every feature (overlays, RTT, platform state, a11y for animated):
frame.view_tree(&mut tree).present()?;

// Layered — same verb, called again; trees composite by z-index:
frame.add_view_tree_becomes_unnecessary; // there is no add_* anymore
frame.view_tree(&mut main).view_tree(&mut modal).present()?;
```

Unified per-call behavior (both `view_tree` and its `animated_view_tree` twin):

1. `layout_view_tree(tree, w, h)` (unchanged).
2. **Accumulative platform state** (the multi-tree model, correct for 1..N
   trees): `cursor_for_hovered_view` last-wins, any-focused-IME. Replaces
   `capture_platform_state` — confirm the single-tree case is behaviorally
   identical (see Open Questions).
3. `sync_foreign_viewports(tree)`.
4. Animated only: `interaction_state.set_time(self.time)`.
5. **RTT branch:** `if tree.needs_rtt()` → push `RttTree` (deferred);
   `else` → generate render data, `queue_scene_text`, and **`render_overlays`
   into that tree's quad batch**, then `extend_quads`.
   - *Design point:* overlays must be rendered into the **per-tree** quad batch
     before it is appended, so each tree carries its own overlays at its own z —
     not into a single shared `Vec` as the single-tree path does today.
6. Animated only: `a11y_bridge.update(tree, focused)` — now on **every**
   animated call (union of the two paths; fixes the gap).
7. Explicit `.quads()` merge: preserve ordering (explicit quads composite with
   tree quads; keep today's "explicit first" order — see `renderer.rs:2796`).

Delete: `add_view_tree`, `add_animated_view_tree`, `view_tree_quads` field, both
`used_view_tree`/`used_add_view_tree` flags and every `debug_assert!` that reads
them.

## Procedure (sequence as behavior-preserving steps, tests as the gate)

1. **Extract shared helpers first** (pure, no behavior change): a
   `accumulate_tree(&mut self, tree, animated: bool)` that does layout →
   platform state → RTT-or-direct(+overlays) → a11y. Both `add_*` verbs already
   *almost* are this; fold their bodies into it and have them delegate. Run the
   suite — output identical.
2. **Give the single-tree verbs the accumulating body.** Point `view_tree` /
   `animated_view_tree` at `accumulate_tree`, switch their storage from
   `view_tree_quads` to `accumulated_quads`. Delete the mutual-exclusion
   asserts and the `used_*` flags. `present()` already prefers the accumulator,
   so a single call is unchanged; a second call now layers instead of
   asserting.
3. **Delete `add_view_tree` / `add_animated_view_tree`** and the
   `view_tree_quads` field. Fix `.quads()` (`renderer.rs:2604`) to always
   accumulate (the `used_add_view_tree` branch condition collapses to always).
4. **Migrate call sites** — mechanical rename `add_view_tree` → `view_tree`,
   `add_animated_view_tree` → `animated_view_tree` (they already accumulate, so
   the rename is behavior-preserving for multi-tree callers). ~32 sites in
   `examples/` + `src/`:
   - `.view_tree(` 6, `.animated_view_tree(` 12, `.add_view_tree(` 6,
     `.add_animated_view_tree(` 8.
5. **Docs pass** — every doc-comment and example snippet that mentions `add_*`
   or "mixing", plus the `# Panics (debug builds)` sections that no longer apply.

## Verification gates

- **All five feature configs compile** (`default`, `--no-default-features`,
  no-text `desktop,a11y,default-fonts`, `--features testing`,
  `wasm32-unknown-unknown --no-default-features --features text,webgpu`), plus
  the `a11y` desktop config (this touches the a11y-bridge path).
- **`cargo clippy --all-targets --features testing`** at the documented
  baseline — no new warnings.
- **Full lib suite green.** Add/keep tests that pin: (a) one `view_tree` call
  renders overlays; (b) two `view_tree` calls layer by z (no panic); (c) an
  animated call updates the a11y bridge whether it is the 1st or 2nd tree
  (the gap fix); (d) a single transformed tree is RTT-composited.
- **Golden suite** for anything overlay/z-order/RTT/transform-bearing —
  `z_order`, overlay, screen-transition, scroll (RTT), and a
  multi-tree/modal fixture. A single-`view_tree` frame must be **pixel-identical**
  to today (the common path is behavior-preserving); the deliberately-changed
  cases are: layered `view_tree` (was an assert), animated-layered a11y (was
  silently absent, not pixel-visible), and single-transformed-tree RTT (new
  compositing — inspect and re-baseline intentionally).

## Risks / gotchas

- **Overlays in an accumulating context.** The single-tree path renders overlays
  into one shared `Vec`; the unified path must render each tree's overlays into
  *that tree's* batch so N trees don't cross-contaminate overlay z. This is the
  crux of the refactor — get the per-tree batching right before deleting the old
  paths.
- **Platform-state model swap.** Moving the single-tree verbs from
  `capture_platform_state` to the accumulative last-wins cursor/IME must be a
  no-op for one tree. Diff the two for the single-tree case before switching; if
  they differ (e.g. IME selection), reconcile in the shared helper.
- **`view_tree` loses replace semantics.** Any caller that today calls
  `view_tree` more than once per frame expecting *replace* would now *layer*.
  Grep confirms the current asserts mean no such caller exists in-tree (it would
  panic in debug today), but call it out in the migration note.
- **lumina-ui (sibling repo) uses these verbs** (4 sites). Do **not** edit the
  sibling from this change; land lumina here first, then migrate lumina-ui as a
  follow-up PR (the `add_*` → base rename is mechanical and behavior-preserving
  there too).

## Open questions for the lead

1. **Name of the animated verb.** Keep `view_tree` / `animated_view_tree`, or is
   there appetite to auto-detect "animated" (a tree with interactive styles /
   continuous animations) and drop the second verb entirely? That would be a
   1-verb API but hides a real cost difference (`generate_animated_render_data`
   walks interaction state). Recommend keeping two verbs for now; note the
   1-verb idea as a later probe.
2. **Adjacent, separate:** the text-queueing 3-call incantation
   (`compute_layout_with_text` → `generate_positioned_text` →
   `queue_positioned_text` before `render`, 9 examples, wrong order = silently
   vanished text) is the **lower-level compositor-direct** path, not this
   `frame()` builder. Fix it in its own change (a single `queue_view_tree_text`,
   or have `render` detect un-queued text). Tracked here only so it is not lost.
