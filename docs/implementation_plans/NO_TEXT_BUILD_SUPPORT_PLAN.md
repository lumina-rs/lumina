# Support text-less builds end-to-end (`embedded-minimal`)

**Status:** Proposed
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

### Partial progress already landed

Commit on `fix-followup-issues` contains:
1. **`VibrantTextConfig` ungated** (`compositor/state.rs`, `compositor/mod.rs`).
   It's a plain POD with 5 `f32` fields and zero cosmic-text dependency.
   This eliminates the need to cfg-gate ~30 `vibrant: None` construction
   sites across the codebase. *One of the best leverage moves discovered
   during the attempt.*
2. **`backend/renderer.rs:3231`** — the broken `crate::compositor::request::RttComposite`
   private-path reference in the `#[cfg(not(feature = "text"))]` fallback
   stub is fixed to use the public re-export.
3. **`plans.rs` and `executor.rs`** — the top-level `SortedRenderData`
   imports are now gated.
4. **`compositor/render/mod.rs:472-484`** — the `queued_text` mutation loop
   in `update_backdrop_layers` is gated.
5. **`compositor/compositor.rs:1937, 3196`** — two `tracker.add_text_regions`
   sites in `render_to_view` and `render_clipped_quads` are gated.

### Remaining work (for a fresh session)

The bulk of the work is in three files:

**`compositor/compositor.rs` (hardest)**
- Lines ~3556–4089 of `render_clipped_quads`: the text accumulation,
  z-normalization, buffer upload, and draw phases. This block is
  interleaved with quad work that must continue to function without
  text. The cleanest fix is to extract the entire text pipeline into a
  `#[cfg(feature = "text")]` helper method on `Compositor`
  (e.g., `run_clipped_text_phases`) that the main function calls when
  text is enabled, and skip in the no-text path. This is a 400–500
  line refactor of the function itself.
- Lines ~3575 (VibrantTextConfig type alias): already works now.

**`compositor/render/mod.rs`**
- `render_simple` (lines ~559–625 and ~928–1007): text path already
  gated with `#[cfg(feature = "text")]` but uses `TextBatchRange` in
  the non-text fallback path as a hashmap value type. Either ungate
  `TextBatchRange` or use a different placeholder.
- `render_with_feedback` / `render_with_solid_backdrop` (lines
  ~1287–1420): similar structure, similar fix needed.

**`backend/renderer.rs`**
- The `Frame<'r, 'window>` struct has `view_tree_quads`,
  `accumulated_quads`, `used_view_tree`, `used_add_view_tree` all
  cfg-gated to `text`. These are POD fields (`Option<Vec<Quad>>`, `bool`)
  with no cosmic-text dependency — the gate is conservative and
  probably wrong. **Ungating these four fields** is likely the
  correct fix, eliminating the `view_tree_quads` errors at lines
  ~1591, ~2238, ~2308, ~2318 in one shot.

### Revised line-count estimate

| Area | Lines touched |
|---|---:|
| Already landed (partial) | ~15 |
| `compositor.rs::render_clipped_quads` extraction | ~400–500 |
| `render/mod.rs` text path gating | ~60 |
| `backend/renderer.rs` Frame field ungating | ~15 |
| Cascading fixes revealed after the above | ~50 unknown |
| **Total** | **~540–640** |

### Recommendation for next session

Start by ungating the Frame fields in `backend/renderer.rs` (15 lines,
probably eliminates 4+ errors in one edit). Then tackle `render/mod.rs`
(~60 lines, fairly mechanical). Leave `render_clipped_quads` for last
— it's the most involved, and you want the other files already clean
so cascading errors are easier to attribute.

The CI job to exercise `cargo check --no-default-features --features "testing"`
should be added in the same PR so the fix doesn't immediately rot
again.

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

A CI job exercising whichever no-text configuration is chosen is the
only way to prevent this kind of rot from recurring. Without that,
every path through the codebase that adds a text-dependent field will
silently break the no-text build again.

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
