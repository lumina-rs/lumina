# Clipped Pipeline: Z-Banded Text Phases

**Status:** COMPLETE (2026-07-12, branch `text-z-banding`)

**As built — deviations from the plan below:**

- Groups are split at cut boundaries in `render_clipped_quads`' conversion
  loop (one converted tuple per band), not inside the range-building loop.
  Consequence discovered during implementation: the stencil clip-shape
  instances must be accumulated from the *split* group sequence — the range
  loop consumes them with a per-group cursor, and a split group writes its
  clip shapes once per band piece.
- Steps 6 and 7 landed together as one generalization: `PhaseCuts` holds
  per-phase cut lists (main, per screen layer, per overlay, per scroll
  container) and `for_group` routes each group to its phase's cuts. The phase
  text vectors became `[phase][band]` nested vectors, which removed the
  `1 + num_screen_layers + i` offset arithmetic the risk section worried
  about — no `PhaseIndex` helper needed.
- `render_scroll_container_content` gained `z_band` and `clear_rtt`
  parameters; the first band into a container's RTT clears, later bands (and
  text bands between them) compose over it.
- Golden audit result: only the two gel goldens changed. No other stored
  golden had a quad lifted above overlapping text.

**Problem:** In the clipped rendering path, a quad with a z-index above a text
item's z-index still renders *underneath* that text. Painter-correct CSS order
— `z-index: 2` on a decoration paints it over a sibling's label — is silently
ignored between quads and text.

**Motivating case:** the Aqua gel button (`tests/visual/gel.rs`). The CSS
reference's `::before` top shine carries `z-index: 2` so the blurred white
gloss washes over the top of the glyphs — that wash *over the text* is a large
part of the Aqua look. Our recreation sets `z_index(2.0)` on the shine view
(gel.rs:123) and its comment claims the shine "washes the top of the glyphs",
but the rendered golden has the label painted over the shine. The comment
documents intent the pipeline cannot honor today.

This is the same bug class the overlay phases fixed for cross-tree occlusion
(see `CLIPPED_OVERLAY_Z_ORDER_PLAN.md`, now implemented): dropdown backgrounds
occluding page text needed dedicated phases because the clipped path draws all
quads before all text. This plan finishes the job *within* a phase.

## Root Cause

`render_clipped_quads` (compositor.rs:4184) renders in fixed phases
(compositor.rs:4928): main-tree quads (Phase 0a, compositor.rs:5496), then all
main-tree text (`draw_clipped_text_phase`, compositor.rs:5744), then screen
layers, then overlays — each "quads, then text". Within a phase, text
unconditionally paints last. Z-index is honored quad-vs-quad (scene generation
globally z-sorts quads before grouping, view_tree_scene.rs:179) and
text-vs-text, but never quad-vs-text.

The non-clipped path interleaves quads and text by z via
`SortedRenderData::from_items` (state.rs) and does not have this bug. The
clipped path can't use that machinery — each group needs its own scissor /
stencil / alpha-mask / filter context — which is why it renders in phases.
Two precedents already patch instances of this bug with extra phases:

- Edit decorations (caret/selection) get a dedicated post-text pass
  (compositor.rs:5755) because carets must paint over glyphs.
- Overlays and screen-transition layers each get their own quads-then-text
  phase pair so higher trees occlude lower trees' text.

The general primitive is missing: **within one phase, text must render at its
z position among the quads.**

## Design

### Z-bands

For one phase (one set of groups + the text partitioned to that phase):

1. **Cuts** — the sorted, distinct, finite z values `v` of the phase's text
   for which at least one quad in the phase has `z > v`. Text z values with
   nothing above them produce no cut (their text folds into the final band).
2. **Band assignment** — one formula for both item kinds:

   ```
   band(item) = |{ v ∈ cuts : v < item.z }|
   ```

3. **Render order** — `quad band 0, text band 0, quad band 1, text band 1, …,
   quad band N` where `N = |cuts|`.

Strict `<` gives ties to the quad band below the cut, so text at the same z as
a quad still paints over it — a view's label stays above its own background,
exactly today's behavior.

Worked example, the gel button (all z values effective, i.e. accumulated down
the tree): pinstripe root z 0, button pill + shadows z 0, bottom-glow filter
layer z 0, label text z 0, top-shine filter layer z 2. Cuts = {0} (the shine
sits above the label's z; no text above z 0 means no further cuts). Bands:
quad band 0 = root, pill, shadows, glow (z ≤ 0) → text band 0 = "Save" →
quad band 1 = the shine layer. The shine composites over the glyphs. Focus
state is unchanged wiring — the fifth shadow is still just band-0 content.

### Degeneracy: the common case costs nothing

A scene whose quads never rise above its text z values (the overwhelmingly
common case — everything at z 0, or raised cards that carry their own text at
the raised z) produces **zero cuts**, one band, and the exact phase sequence
the compositor executes today. The banding machinery only spends passes where
someone actually lifted a quad above text.

### Isolation groups are atomic

A group carrying a `filter` or an `alpha_mask` is a stacking-context isolation
layer (its subtree renders to an RTT and composites as one unit — CSS paints
filtered elements atomically at their stacking position). Such groups are
never split across bands: the whole group takes
`band(min quad z in the group)`. This is both CSS-correct and required — the
filter dispatch arm owns the group's full instance range.

Plain groups **are** split at cut boundaries. Scene generation globally
z-sorts quads before grouping and both `add_quad_to_group_with_scroll_key` and
`merge_clip_groups` only coalesce adjacent same-state runs
(view_tree_render.rs:845, :930), so a group's instances are already
z-ascending and a split is a stable partition of one instance vec into
consecutive runs. Splitting a group into two ranges with identical clip state
is semantically free — it costs one extra draw call, only in scenes that
actually interleave.

### Why not alternatives

- **Depth testing** — same verdict as the overlay plan: no clipped pass uses a
  depth buffer; both quad and text pipelines would need depth writes plus
  stencil interaction. Far more invasive than extending the existing phase
  machinery, for no additional capability.
- **`SortedRenderData` in the clipped path** — loses per-group clip context;
  already rejected with rationale in `CLIPPED_OVERLAY_Z_ORDER_PLAN.md`.
- **Special-casing filtered layers only** (composite filter groups above text
  the way edit decorations do) — fixes the gel shine but leaves plain lifted
  quads broken, and adds a third ad-hoc "after text" mechanism instead of the
  primitive all three cases (carets, overlays, lifted quads) are
  approximating. Rejected: workaround, not primitive.

### Correctness side effects (intended)

- A backdrop-blur quad banded above text now samples a `scene_tex` that
  already contains that text — glass over a label finally blurs the label.
  Strictly more correct; previously main-tree backdrops could never see
  main-tree text.
- Any existing scene that lifts a quad above overlapping text (z > text z)
  changes from "text bleeds through" to "quad occludes" — the bug fix itself.
  The golden audit (Step 8) owns reviewing every such diff.

## Implementation

Slice 1 (Steps 1–5) delivers the primitive in the main phase and the gel
golden. Slices 2–3 (Steps 6–7) extend it to the remaining phase drivers so the
primitive holds in every render path, per the completion criteria.

### Step 1: Failing behavioral test first

**File:** `src/compositor/compositor_tests.rs` (or the harness's home for
pipeline tests)

Before touching the pipeline, pin the contract with a headless pixel test
(validate-assumptions rule; golden images are not behavioral verification):

- Black background; white text at z 0; an opaque red quad at z 1 fully
  covering the glyph box; both in one clipped scene. Assert the covered pixels
  are red (fails on main: text pokes through).
- Control: the same scene with the quad at z 0 — glyph pixels stay white
  (text above its own-z quads, unchanged behavior).
- Filter case: red quad replaced by a `Filter::Blur` subtree at z 1 — asserts
  isolation groups band correctly (fails on main).

### Step 2: The pure banding module

**New file:** `src/compositor/z_band.rs`

Pure, unit-tested functions — no GPU types:

```rust
/// Distinct, finite text z values that have at least one quad strictly above.
pub(crate) fn compute_cuts(text_z: impl Iterator<Item = f32>,
                           quad_z: impl Iterator<Item = f32> + Clone) -> Vec<f32>;

/// |{ v ∈ cuts : v < z }| — band index for a quad or a text item.
pub(crate) fn band_of(cuts: &[f32], z: f32) -> u32;
```

Non-finite z values never become cuts (mirror the scene walk's
`partial_cmp`-with-fallback tolerance). Note in the module docs why exact
float comparison is sound here: a view's label and its quads derive z from the
same `effective_z` accumulation (view_tree_scene.rs:684), so ties are
bit-exact; drift from *distinct* sources merely lands the item in a
deterministic adjacent band.

Unit tests: no text; no quads above any text (zero cuts); ties at the cut;
multiple cuts; pruned cut folding text into the last band; non-finite inputs.

### Step 3: Band the group ranges

**File:** `src/compositor/compositor.rs`

- Add `z_band: u32` to `ClippedGroupRange` (compositor.rs:154). Non-main
  groups (overlay / screen / scroll) set 0 until Steps 6–7.
- In `render_clipped_quads`, before converting groups (~line 4260), compute
  the main-phase cuts: text source is `self.state.queued_text` filtered by
  the *main text* predicate, quad source is the main-tree groups
  (`overlay_index.is_none() && screen_layer.is_none() &&
  scroll_container_key.is_none()`).
- **Shared predicate:** the main-text predicate currently lives inline in the
  partition cascade (filtered-text carve-out at compositor.rs:4981, overlay
  split at :4993, screen band at :5001, scroll split at :5010). Extract it —
  `fn is_main_phase_text(t: &QueuedText, num_screen_layers: usize) -> bool` —
  and use it both for cut computation and the existing partition, so the two
  can never drift.
- While building `group_ranges` (loop at compositor.rs:4505): for an
  isolation group (filter or alpha-mask present), assign
  `z_band = band_of(cuts, min instance z)`. For a plain main-tree group, walk
  its (already z-ascending) instances, and emit one `ClippedGroupRange` per
  contiguous band run — identical clip state, split instance range, split
  strata bookkeeping. The stratum walk already iterates instances in order;
  band boundaries become stratum-range boundaries the same way backdrop
  boundaries already do.
- `max_z` normalization (compositor.rs:4487) is computed from all instances
  before banding and is unaffected.

The `AppendWriter` / `begin_frame` machinery already supports N
`render_clipped_quad_groups` invocations per frame (the overlay loop relies on
it — see the comment at compositor.rs:4250); bands add invocations, not new
buffer semantics.

### Step 4: Band the main text phase

**File:** `src/compositor/compositor.rs`

- Partition `main_text` by `band_of(cuts, t.z_index)` and run
  `accumulate_phase` once per band, in band order (accumulation order defines
  buffer ranges; bands are contiguous like today's phases). The phase vectors
  become `[main band 0 … main band B, screen …, overlay …]`; the screen/
  overlay indexing offsets change from `1 +` to `(B + 1) +`
  (compositor.rs:5843, :5871).
- Replace the single Phase 0a + text pair (compositor.rs:5496, :5744) with:

  ```
  for band in 0..=num_cuts {
      render_clipped_quad_groups(…, |gr| main-tree && gr.z_band == band)
      draw_clipped_text_phase(…, main band `band` groups …)
  }
  ```

  Empty quad bands match no groups and empty text bands draw nothing — both
  are cheap no-ops, so no special-casing.
- Ordering invariants to preserve, stated here so review can check them:
  scroll RTT rendering (Phase 0b) and blits (0c) currently run between main
  quads and main text; they must run after the **band 0** quad pass and
  before the **band 0** text pass only if their content z belongs there — in
  practice scroll containers are main-content (band 0 until Step 6), so keep
  0b/0c between quad band 0 and text band 0, i.e. run bands ≥ 1 after the
  blits. Edit decorations and main-tree fade composites stay after the *last*
  main band (they are top-of-main-content by design).

### Step 5: Gel goldens + doc truth

- `UPDATE_GOLDEN=1 cargo test --features testing golden_gel -- --ignored`,
  then **visually inspect**: the white gloss must wash the upper third of
  "Save", glyph bottoms staying dark — compare against the CSS reference
  screenshot. Both resting and focus goldens change identically.
- The gel.rs shine comment (tests/visual/gel.rs:122) now states rendered
  truth; extend the module header's §6 table note to record that the shine
  overlaying the glyphs is exercised here.
- Run the Step 1 tests — now green.

### Step 6: Scroll container RTTs (slice 2)

**File:** `src/compositor/compositor.rs` —
`render_scroll_container_content` (compositor.rs:9532) and the scroll text
accumulation (compositor.rs:5161).

Same helper, per container: cuts from that container's text
(`scroll_text_phases` input, compositor.rs:5168) against that container's
groups; band the group ranges (they were built in Step 3 with `z_band = 0`;
extend the builder to compute per-container cuts in the same pre-conversion
step), split `scroll_text_phases` per band, and interleave inside the RTT
render exactly as Step 4 does for the main scene. A gel button inside a
scrollable form renders identically to one outside — add a behavioral test
mirroring Step 1 inside a scroll container.

Cache note: banding changes how the RTT is *produced*, not its pixels'
meaning; content-layer cache keys and blit-scroll replay are untouched.

### Step 7: Screen-transition layers and overlays (slice 3)

**File:** `src/compositor/compositor.rs` — the loops at :5823 and :5852.

Per layer/overlay: cuts from that phase's text partition against that phase's
groups, band both, interleave. The phase-vector bookkeeping from Step 4
generalizes: each phase contributes `num_cuts + 1` text bands instead of 1.
Behavioral test: lifted quad above text inside an overlay (a gel button in a
modal).

### Step 8: Golden audit

Run the full golden suite (`cargo test --features testing -- --ignored`).
Every diff must be explainable as "a quad with z above overlapping text now
correctly occludes it" — investigate each one individually before
regenerating; anything else is a regression in the banding math. Record the
audited list in the PR description.

## Testing Summary

| Test | Kind | Proves |
|------|------|--------|
| z_band unit tests (Step 2) | pure | cut/band math incl. ties, pruning, non-finite |
| lifted-quad pixel tests (Steps 1, 6, 7) | behavioral, headless | quads above text occlude, per render path |
| same-z control test (Step 1) | behavioral | labels still paint over their own backgrounds |
| filtered-layer test (Step 1) | behavioral | isolation groups band atomically |
| gel goldens (Step 5) | golden | the capstone: shine over glyphs, resting + focus |
| full golden suite (Step 8) | golden | no unintended reordering anywhere else |

## Risks

- **Behavioral change is user-visible.** Scenes that (accidentally)
  relied on text always winning now render painter-correct. Pre-1.0, this is
  a fix, not a break; the audit in Step 8 bounds the blast radius.
- **Pass-count growth.** Each cut adds one quad invocation and up to three
  text passes (plain/styled/vibrant). Bounded by distinct lifted-text z
  values — in real UIs a handful; zero in the common case. If a pathological
  scene ever matters, adjacent-band coalescing is a contained follow-up.
- **Index drift in phase vectors.** The `[main…, screen…, overlay…]` phase
  indexing is stringly-ordered; Step 4 should introduce a small
  `PhaseIndex`-style helper (or at minimum debug asserts on vector lengths)
  rather than more `1 + num_screen_layers + i` arithmetic.

## Non-Goals

- **Depth-buffer z testing** — rejected above.
- **Interleaving inside isolation layers** — a filtered/masked subtree
  composites atomically by design (CSS stacking context); text inside it
  already renders into the layer's RTT at the right order.
- **The non-clipped path** — `SortedRenderData` already interleaves.
- **Per-glyph granularity** — text items band as whole runs; glyphs within
  one run share one z by construction.
