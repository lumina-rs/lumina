# Support text-less builds end-to-end (`embedded-minimal`)

**Status:** COMPLETE (Direction B — Phases 1–4 done, 2026-07-14)
**Blocks:** Nothing load-bearing. The WASM build with default features works today.
**Corrects:** `FIND_VIEW_RECURSIVE_RETIREMENT_PLAN.md` — that plan's WASM validation command was wrong.

## Why this plan exists

`Cargo.toml` declares two profiles that build *without* the `text` feature:

```toml
embedded-minimal = ["platform-drm"]
testing = []  # can be combined with --no-default-features
```

The `text` feature description (line 168-169) says it's "Disabled only for
embedded-minimal builds with pre-rendered text assets" — so text-less
builds are an explicit target, not an accident.

Today those builds **do not compile**. `cargo check --no-default-features
--features "testing"` produces ~24 errors across 8 files. The errors
are pure feature-gating rot: the text-only types and fields are cfg-gated
correctly, but their *callers* in `compositor/compositor.rs`,
`compositor/render/mod.rs`, `backend/renderer.rs`, and `layout/types.rs`
are not, so they dangle when text is absent.

The breakage has been latent for some unknown time because nothing in CI
or the regular developer loop exercises the no-text configuration.

### The correction this plan makes to the previous PR

`FIND_VIEW_RECURSIVE_RETIREMENT_PLAN.md`'s completion criterion (8) said:

> ```bash
> cargo build --release --target wasm32-unknown-unknown --no-default-features --features "testing"
> ```

That command is wrong on two counts:

1. `--no-default-features` strips `text`, which is required for the
   codebase to compile today regardless of target. The command therefore
   tests "no-text native code cross-compiled to WASM", not "WASM
   viability with a reasonable feature set".
2. Every real WASM consumer wants `text` on — `CLAUDE.md`'s WASM section
   describes bundled fonts via `default-fonts` which implies `text`.

**The correct WASM validation command is:**

```bash
cargo check --target wasm32-unknown-unknown --features "testing"
```

…or simply `cargo check --target wasm32-unknown-unknown` (default
features include `text` + `default-fonts` already). This passes today
at `main @ 685b885` with only two unrelated unused-variable warnings in
`web/clipboard.rs`.

The previous PR's perceived "14 WASM build errors" were actually the
no-text errors scoped above. They have nothing to do with WASM.

## Current error inventory

From `cargo check --no-default-features --features "testing"` at HEAD:

### Private module reaching (1 site)

| File | Line | Fix |
|---|---:|---|
| `src/backend/renderer.rs` | 3231 | Change `crate::compositor::request::RttComposite` → `crate::compositor::RttComposite` (public re-export exists at `compositor/mod.rs:79-81`) |

This is the simplest fix — one path substitution. Caught by the error
message's own suggestion.

### Text-gated types referenced without cfg

| File | Line | Symbol |
|---|---:|---|
| `src/layout/types.rs` | 16 | `crate::compositor::VibrantTextConfig` import |
| `src/compositor/mod.rs` | 85 | `VibrantTextConfig` re-export |
| `src/compositor/render/plans.rs` | 15 | `SortedRenderData` import |
| `src/compositor/render/executor.rs` | 39 | `SortedRenderData` import |
| `src/compositor/render/mod.rs` | 1111, 1412, 1818 | `SortedRenderData` imports |
| `src/compositor/render/mod.rs` | 1123, 1418, 1845 | `TextBatchRange` type use |
| `src/compositor/compositor.rs` | 3575 | `VibrantTextConfig` type use |
| `src/compositor/compositor.rs` | 3593 | `QueuedText` type use |
| `src/compositor/compositor.rs` | 3610, 3631 | `text_helpers` module reach |

All need `#[cfg(feature = "text")]` around the containing block, or a
matching `#[cfg(not(feature = "text"))]` stub that doesn't reference the
text-only types.

### Text-gated fields accessed without cfg

`CompositorState` has these fields gated behind `text`:

- `queued_text`
- `scaled_text_buffer`
- `scaled_styled_text_buffer`
- `scaled_vibrant_text_buffer`

They are read in `compositor/compositor.rs` at lines:

| Line | Field |
|---:|---|
| 1937 | `queued_text` |
| 3196 | `queued_text` |
| 3555 | `queued_text` |
| 3581 | `scaled_text_buffer` |
| 3582 | `scaled_styled_text_buffer` |
| 3583 | `scaled_vibrant_text_buffer` |
| 3604 | `scaled_text_buffer` |
| 3605 | `scaled_styled_text_buffer` |
| 3609 | `scaled_vibrant_text_buffer` |
| 3613 | `scaled_vibrant_text_buffer` |
| 3621 | `scaled_vibrant_text_buffer` |
| 3628 | `scaled_text_buffer` |
| 3629 | `scaled_styled_text_buffer` |

Every use site needs the same cfg treatment.

### Frame field on backend renderer

`backend/renderer.rs:2318` reads `view_tree_quads` on `renderer::Frame<'r, 'window>`, but that field is only present when text is enabled. The downstream type-annotation error at 2319 is a consequence.

### Summary

**~25 concrete error sites across 8 files.** After fixing the top-level errors, more will cascade as the borrow checker gains visibility into previously-broken code. Realistic scope: **60–120 touched lines**.

## Scope reassessment (2026-04-09, after initial attempt)

An initial pass at Direction B revealed the plan's "~80–120 touched lines"
estimate was significantly low. The true scope is closer to **~400–600
touched lines spread across 10+ files**, with a required refactor of
`Compositor::render_clipped_quads` (~900 lines) that interleaves text
and quad work so deeply that surgical cfg gates aren't enough — the
text pipeline needs to be extracted into helper methods that can be
compiled out wholesale.

### Progress log

#### Commit 1 (52b50f9) — initial fixes

1. **`VibrantTextConfig` ungated** (`compositor/state.rs`, `compositor/mod.rs`).
   Plain POD with 5 `f32` fields and zero cosmic-text dependency.
   Eliminates the need to cfg-gate ~30 `vibrant: None` construction
   sites across the codebase.
2. **`backend/renderer.rs:3231`** — broken `crate::compositor::request::RttComposite`
   private-path reference fixed to use the public re-export.
3. **`plans.rs` and `executor.rs`** — `SortedRenderData` imports gated.
4. **`compositor/render/mod.rs:472-484`** — `queued_text` mutation loop
   in `update_backdrop_layers` gated.
5. **`compositor/compositor.rs:1937, 3196`** — two `tracker.add_text_regions`
   sites gated.
6. **`backend/renderer.rs`** — `Frame` POD fields ungated (`view_tree_quads`,
   `accumulated_quads`, `used_view_tree`, `used_add_view_tree`).

#### Session 2 (2026-04-10) — SortedRenderData decoupling (Phases 1–3)

Reduced no-text errors from 57 → 45. The approach: decouple the
plan/execute render pipeline from text so embedded builds retain
backdrop blur, feedback, and texture compositing.

**Phase 1: `compositor/state.rs` — ungate core types**
- Extracted `LayerOffsets` struct + `compute_layer_offsets()` helper
  (shared z-offset arithmetic, ~65 lines).
- `RenderBatch` enum ungated; only `Text`/`VibrantText` variants
  remain `#[cfg(feature = "text")]`. Match arms in `min_z()` similarly
  gated.
- `SortedRenderData` struct + impl block ungated.
- Added `from_quads(&[QuadInstance]) -> Self` — quad-only constructor
  with zero cosmic-text dependency (~90 lines). Uses
  `compute_layer_offsets` for identical offset arithmetic.
- `from_items` refactored to use `compute_layer_offsets`, kept
  text-gated.
- `select_batches` kept text-gated (depends on `TextBatchRange`/`BatchRef`).
- 6 new tests: `from_quads_empty`, `from_quads_single_batch_same_material`,
  `from_quads_different_materials_split_batches`, `from_quads_sorts_by_z`,
  `from_quads_layer_offsets_separate_bg_fg`,
  `from_quads_matches_from_items_with_empty_text` (equivalence proof).

**Phase 2: `executor.rs`, `plans.rs` — ungate imports**
- `SortedRenderData` import ungated in both files.
- `RenderBatch` import ungated in executor.rs.

**Phase 3: `render/mod.rs` — fix no-text fallback blocks**
- All 3 `#[cfg(not(feature = "text"))]` blocks (render_feedback,
  render_with_backdrop, render_with_backdrop_regions) updated:
  `from_items(quads, Vec::new())` → `from_quads(quads)`, dead
  `TextBatchRange` HashMap removed, `text_ranges` tuple element removed.
- Fixed `scale_and_upload_to_buffer` / `_with_z_range` calls at 4 sites
  (missing `styles` arg added post-StyleBuffer refactor).
- Added module-level `SortedRenderData` import gated to no-text builds.

**Validation:** 3322 tests pass (6 new), clippy clean, default build clean.

### Remaining work — Phase 4 (deferred)

**Blocked on:** `clipped-backdrop-blur` branch merging to main. That
branch restructures `render_clipped_quads` with multi-stratum rendering,
phase reordering, and backdrop sub-passes — 22 diff hunks spanning the
same lines where the text pipeline cfg-gating needs to happen. Doing
Phase 4 now would create unresolvable merge conflicts.

**45 remaining errors**, all in `compositor/compositor.rs`:

| Category | Count |
|---|---:|
| `scaled_text_buffer` / `scaled_styled_text_buffer` / `scaled_vibrant_text_buffer` field access | 25 |
| `clamp_text_instances` method | 3 |
| `draw_clipped_text_phase` method | 2 |
| `text_helpers` module resolution | 2 |
| `queued_text` field access | 1 |
| `QueuedText` type | 1 |
| `text_instance_buffer` / `styled_text_instance_buffer` / `vibrant_text_instance_buffer` | 3 |
| Type annotations needed (inference failures from missing text path) | 2 |
| Unused `RenderBatch` import in executor.rs | 1 |
| **Total** | **45** |

**Approach for Phase 4 (post-merge):** Wrap the text pipeline section of
`render_clipped_quads` (~500 lines) in `#[cfg(feature = "text")]`. The
exact line numbers will shift after the clipped-backdrop-blur changes,
but the pattern is the same: everything from `queued_text` extraction
through the final `draw_clipped_text_phase` call.

The CI job to exercise `cargo check --no-default-features --features "testing"`
should be added once Phase 4 lands so the fix doesn't rot again.

#### Session 3 (2026-07-14) — Phase 4 complete, plan closed

The clipped-backdrop-blur work had merged to main (its branch and
worktree are gone; slices like `fd866e7` are on main), so Phase 4 was
unblocked. Error count at start: 49, all inside `render_clipped_quads`.

**Commit 1 — `ClippedTextPlan` extraction.** Rather than indenting ~500
lines into a cfg block, the text partition/accumulate/upload section of
`render_clipped_quads` moved wholesale into a new
`#[cfg(feature = "text")]` method, `accumulate_clipped_text`, returning
a `ClippedTextPlan` — per-phase, per-z-band instance ranges into the
shared text buffers (`plain`/`styled`/`vibrant`, indexed
`[phase][band]`) plus per-scroll-container bands. The move was
mechanical (scripted, verbatim body; only `queue_arc` → the `queue`
param and three now-redundant nested cfg attributes changed), so the
text-enabled behavior is the identical code path. Without the feature,
`ClippedTextPlan::empty()` yields one empty band per phase — no text
means no z-band cuts, so the single-band phase structure is preserved —
and a no-op `draw_clipped_text_phase` stub keeps the interleaved
quad/text draw loops free of cfg islands.

**Commit 2 — items surfaced by the now-compiling build.** Gated the
items whose last ungated user moved into the extracted method
(`OVERLAY_Z_OFFSET`, `in_screen_transition_band`, the `filter_text_*`
fields on `ClippedGroupRange`, `clear_text_bind_group_caches`, several
imports), gated the whole `render/feedback` module (every caller is on
the text path), and pinned the fade-composite invariant with a
`debug_assert` (`prepare_fade_composites` is text-only because a
`FadeLayer` capture carries its text, so no composite can exist in a
no-text build).

**Validation results:** every gate in the list below passes except the
clippy one, which turned out to be broken on main independently — see
the note in the Validation section. Full test suite: 3,674 passed /
0 failed; golden suite: identical pass/fail sets on main and the
branch (28 pre-existing failures, zero introduced).

**Known remaining state:** the no-text build compiles with ~41
warnings, all pre-existing "text-idle machinery" — items Session 2
deliberately ungated for structural sharing (`RenderBatch::min_z`,
`SortedRenderData.batches`, the feedback params structs, `z_band::compute_cuts`,
unused variables in shared fns whose text arm is gated, …). Each needs
an individual gate-vs-restructure judgment; none block the CI gate,
which checks for errors. A follow-up cleanup can chase zero warnings if
the no-text config ever wants a `-D warnings` gate.

## The fix

Three viable directions, in order of increasing investment:

### Direction A — Remove the half-finished no-text stub and surrender the target (minimal)

Accept that text-less builds don't work. Delete the `#[cfg(not(feature = "text"))]` stub at `backend/renderer.rs:3230-3231` (it was never wired up correctly). Remove `embedded-minimal` from `Cargo.toml`'s features table, and add `required-features = ["text"]` to the `[features]` block implicitly by making `text` non-optional.

**Cost:** ~10 lines deleted, 1 feature removed.
**Loses:** The `embedded-minimal` aspiration, which is in the project's stated roadmap.
**Gains:** Honest build matrix. No more "this should work but doesn't."

### Direction B — Gate every caller properly (full fix, matches project intent)

Walk every error site and add `#[cfg(feature = "text")]` where the code is text-specific, plus `#[cfg(not(feature = "text"))]` stub blocks where the call graph needs a null implementation. This is the direction that matches `embedded-minimal`'s documented purpose.

**Concrete steps:**
1. **`backend/renderer.rs:3231`** — change to `crate::compositor::RttComposite`. (5 seconds.)
2. **`layout/types.rs:16`** — gate the import and every type that transitively references it.
3. **`compositor/mod.rs:85`** — gate the re-export.
4. **`compositor/render/plans.rs`, `compositor/render/executor.rs`, `compositor/render/mod.rs`** — gate `SortedRenderData` and `TextBatchRange` imports and usages; provide empty/identity stubs for the no-text path.
5. **`compositor/compositor.rs`** — the heaviest file. Every block that touches `queued_text`, `scaled_text_buffer`, `scaled_styled_text_buffer`, `scaled_vibrant_text_buffer`, `VibrantTextConfig`, `QueuedText`, or `text_helpers` needs wrapping. The callers of `text_helpers::*` at lines 3610 and 3631 need matching no-op stubs.
6. **`backend/renderer.rs:2318–2319`** — gate the `view_tree_quads` access.

After each file is fixed, re-run `cargo check --no-default-features --features "testing"` and iterate on the new errors the fix reveals (usually downstream type-inference failures that become visible only when the earlier errors are resolved).

**Cost:** ~80–120 lines touched across 8 files. Realistically needs a second pass after each file to catch cascading errors.
**Gains:** `embedded-minimal` compiles. Lumina's "Linux First, Web First-Class" principle gains a genuine embedded target.

### Direction C — Make text non-optional (remove the feature entirely)

If Direction B is too much investment and Direction A loses too much, the honest middle ground is to drop the `text` feature entirely. `cosmic-text` and `fontdb` become unconditional dependencies. The ~3MB binary size impact is real but acceptable for most targets, and truly embedded text-less builds can fork if they need to.

**Cost:** Delete the `text = ["cosmic-text", "fontdb"]` line, move deps to unconditional, remove every `#[cfg(feature = "text")]` in the codebase (~40 sites based on a rough grep).
**Gains:** One build matrix. No rot.
**Loses:** The embedded-minimal story entirely.

### Recommendation

**Direction B** if the `embedded-minimal` target is genuinely load-bearing (per `docs/MASTER_IMPLEMENTATION_PLAN.md` Phase 13, which lists "Embedded Optimization" as planned). This matches the stated project direction.

**Direction C** if the target is aspirational and the line-by-line gating burden isn't justified yet. This is the simplest honest state.

**Direction A** only as a stopgap — it trades honesty in the Cargo manifest for the minimum of churn. Not recommended as a permanent resting place because it leaves `embedded-minimal` declared but broken.

## Validation

Whichever direction is chosen, the end state must pass:

```bash
# Currently works, must continue to work:
cargo check --target wasm32-unknown-unknown --features "testing"
cargo check --features "testing"
cargo check --features "testing dev-tools a11y"
cargo test --features "testing" --lib
cargo test --features "testing dev-tools a11y" --lib
cargo clippy --all-targets --features "testing" -- -D warnings

# Currently broken, must be unambiguous:
cargo check --no-default-features --features "testing"
# Direction A: remove support — this gate goes away.
# Direction B: this passes after the fix.
# Direction C: this passes trivially because text is no longer a feature.
```

**Session 3 result:** all of the above pass except the clippy line,
whose "currently works" claim had rotted: main @ `45e7800` fails it
with 5 pre-existing `expect()`/`unwrap()`-on-`Option` errors
(`material.rs:1839,1841`, `compositor.rs:4979,5634,10348` in main's
numbering), and the CI `clippy --all-features` job fails with 22.
Clippy output on the branch is **identical** to main's (verified by
line-number-insensitive diff), so this plan neither fixes nor worsens
it. Those panic-lint violations are a separate cleanup.

A CI job exercising whichever no-text configuration is chosen is the
only way to prevent this kind of rot from recurring. Without that,
every path through the codebase that adds a text-dependent field will
silently break the no-text build again.

**Session 3:** CI's `feature-matrix` job (which already ran
`cargo hack check --each-feature` plus a no-text canary, non-blocking)
had its `continue-on-error` dropped and now also checks
`--no-default-features --features testing` — the configuration this
plan fixed, as a hard gate. `cargo hack check --each-feature
--no-dev-deps` passes locally across the whole matrix.

## Scope boundaries

### In scope
- Everything in the error inventory above.
- Adding a CI matrix entry for the no-text configuration (wherever CI is configured — look in `.github/workflows/` or equivalent).
- Updating any documentation that references the old `--no-default-features --features "testing"` WASM command.

### Out of scope
- Refactoring the `text` module internals.
- Changing the public API of text-rendering code.
- Addressing the two pre-existing unused-variable warnings in `web/clipboard.rs` (separate cleanup).
- The drag dispatch cleanup in `view_tree_events.rs` (landed separately).
- The physics recorder stack overflow fix (landed separately).

## Related work

- `FIND_VIEW_RECURSIVE_RETIREMENT_PLAN.md` — shipped at `main @ 25bbaf2` (plan) and `685b885` (implementation). Its WASM gate command was incorrect; this plan supersedes that gate.
- The physics_recorder and drag dispatch fixes land in the same PR as this plan document.

---

*The embedded-minimal profile is a promise. Either fulfill it (Direction B) or retract it (Direction C). The current half-state is the worst option.*
