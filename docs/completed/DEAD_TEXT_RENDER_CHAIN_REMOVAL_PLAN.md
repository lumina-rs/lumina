# Dead Legacy Text-Render Chain Removal

> **Status:** COMPLETE (merged to main, 2026-07-21). Executed as committed:
> the call graph was unchanged, the whole chain plus its dead-only tests were
> deleted (`text.rs` 1575 → 233 lines), and one unforeseen consequence surfaced —
> deleting `partition_queued_text` (gated on `text`) exposed that
> `QueuedText::scalable` is read only under `text-sdf`, now annotated
> accordingly. Handover for the deferred third item of Health Analysis
> (2026-07-20) **Finding 14**. Finding 14 landed the two safe deletions
> (tree_helpers cluster, `subtract_origin`); this was the larger, entangled one
> it deliberately left out.
>
> **Scope:** delete the legacy "render queued text on top of the frame" chain in
> `src/compositor/render/text.rs` and its single caller, a `Compositor` method.
> ~950 dead source lines plus ~250 lines of tests that only exercise the dead
> helpers. **Behavior-preserving** — the live text path is untouched.

## Why this is deferred, not skipped

Finding 14 flagged `Compositor::render_queued_text` (`render/mod.rs`) as dead and
"delegating to the free function everyone actually calls." Tracing it showed the
finding had it backwards: the free fn it delegates to (`text::render_queued_text`)
is called **only** from that dead method, and the *entire* render chain beneath
it is reachable from nowhere else. So it is not a thin dead wrapper over live
code — it is the tip of a large dead subsystem.

Deleting the method **alone** breaks the build: `text::render_queued_text` loses
its only referrer and the whole chain lights up `dead_code`, which CI rejects
(`-D warnings`). So it is all-or-nothing, and "all" is big enough to deserve its
own reviewed change.

## The architecture: why the chain is dead

Text used to be rendered by `render_queued_text`, which took `state.queued_text`
and painted it *on top* of the finished frame (raster/SDF/vibrant pipelines,
each in its own pass). That approach can't interleave text between quads by
z-index.

It was superseded by a **z-interleaved** design that both live paths now use:

- **Simple / instance path** (`render/mod.rs`): builds
  `SortedRenderData::from_items(&all_quads, all_text)`, then for each
  `RenderBatch::Text` / `RenderBatch::VibrantText` calls
  `text_helpers::accumulate_text_instances` /
  `accumulate_vibrant_text_instances` into shared buffers, drawn by z-range.
  (See `render/mod.rs` around the "PRE-PASS: Accumulate ALL text glyph
  instances" banner.)
- **Clipped path** (`compositor.rs` `render_clipped_quads`): the phased z-band
  renderer, also via `text_helpers::accumulate_*`.

Both consume `state.queued_text` via their own `std::mem::take` and never touch
`text::render_queued_text`. The glyph-scaling primitives the live path *does*
reuse from `text.rs` are `scale_plain_glyph` / `scale_sdf_glyph` /
`scale_styled_glyph` — **these stay**.

### Proof (re-run before deleting — line numbers drift, the call graph doesn't)

```sh
# 1. Only external touch of the chain is the dead method calling the free fn:
grep -rn "render_queued_text" src/ tests/ | grep -v "//"
#   expect: render/mod.rs (method def + its one call), text.rs (free fn def). Nothing else.

# 2. The live external surface of text.rs is exactly the three scalers:
for s in scale_plain_glyph scale_sdf_glyph scale_styled_glyph \
         render_raster_text render_plain_text render_styled_text render_sdf_text \
         render_vibrant_text partition_queued_text group_by_clip_bounds \
         normalize_text_z_values make_queued_text partition_plain_styled; do
  echo "== $s =="; grep -rn "\b$s\b" src/ tests/ | grep -v "render/text.rs:" | grep -v "//"
done
#   expect: only scale_* have callers outside text.rs (text_helpers.rs, compositor.rs).
#   Every render_*/partition_*/group_by_*/normalize_text_*/make_queued_text: no external hit.

# 3. Confirm live text still renders through text_helpers (the thing that must keep passing):
grep -rn "accumulate_text_instances\|accumulate_vibrant_text_instances" src/compositor/render/mod.rs src/compositor/compositor.rs
```

If proof #1 or #2 shows any *other* caller, stop — something got rewired since
this was written; re-derive the dead set before cutting.

## Exact delete set

Line numbers are as of `main` at the time of writing (`text.rs` = 1585 lines);
**re-confirm by name**, they will have moved.

### `src/compositor/render/text.rs`

**Delete these functions (the render chain + its private helpers):**

| Fn | ~lines | Notes |
|---|---|---|
| `render_queued_text` | 129–207 | chain entry (the only ext. ref is the dead method) |
| `render_raster_text` | 213–262 | |
| `render_plain_text` | 263–479 | |
| `render_styled_text` | 480–697 | |
| `render_sdf_text` | 698–885 | `#[cfg(feature = "text-sdf")]` |
| `render_vibrant_text` | 886–1095 | |
| `partition_queued_text` | 1096–1113 | only caller is `render_queued_text` + its tests |
| `group_by_clip_bounds` | 1114–1157 | only used by the dead render fns + its tests |
| `normalize_text_z_values` | 1158–1192 | dead; **not** `state::normalize_z`, which is live |

**In the `#[cfg(test)] mod tests` block (starts ~1184), delete only the tests of
the above:** `make_queued_text` (test helper, ~1193), and the `partition_*`,
`group_clip_*`, `normalize_z_*`, and `partition_plain_styled_*` test fns
(~1228–1481). `partition_plain_styled` is a test-local helper for those tests.

**KEEP (live — do not touch):**
- `scale_plain_glyph` (~28), `scale_sdf_glyph` (~62, `text-sdf`-gated),
  `scale_styled_glyph` (~81) — called by `text_helpers.rs` and `compositor.rs`.
- Their tests: `scale_plain_glyph_*` (~1482–1553) and `scale_styled_glyph_*`
  (~1554–end).
- Any `use` imports still needed by the scalers or their tests. After deleting,
  fix the import block: several imports (viewport/pipeline/partition types) exist
  only for the dead chain and must go, or `unused_imports` (a `-D warnings`
  failure) will fire. Let the compiler drive this.

### `src/compositor/render/mod.rs`

Delete `Compositor::render_queued_text` (the `#[allow(dead_code)]`
`pub(crate) fn`, ~2641–2653). This is what makes the free fn deletable.

## Procedure

1. Re-run the three proof greps above; abort if the graph changed.
2. Delete `Compositor::render_queued_text` from `render/mod.rs`.
3. Delete the nine chain functions from `text.rs`.
4. Delete the dead-helper tests + `make_queued_text` from the `text.rs` test
   module; keep the `scale_*` tests.
5. Fix the `text.rs` `use` block (compiler-driven: remove now-unused imports;
   keep what the scalers need).
6. Run the gates below.

Do it as pure deletion in one commit — no reshuffling of the surviving scalers,
so review is "did anything live get removed?" and the diff is all `-`.

## Verification gates

- **All five feature configs compile** (the chain has `text` and `text-sdf`
  gates — a wrong cut can break only one):
  `default`, `--no-default-features`, no-text (`desktop,a11y,default-fonts`),
  `--features testing`, and `wasm32-unknown-unknown`
  (`--no-default-features --features text,webgpu`). Also build **with**
  `text-sdf` (e.g. `--features testing,text-sdf`) since `scale_sdf_glyph` /
  `render_sdf_text` live behind it.
- **`cargo clippy --all-targets --features testing` clean** — no new
  `dead_code` / `unused_imports`. (Baseline is 4 pre-existing warnings:
  `grid.rs:9`, `gradients.rs:681`, `text_outline.rs:365`, `config.rs:1235`.)
- **`cargo test --features testing --lib`** — the surviving `scale_*` unit tests
  must pass; total drops by exactly the count of deleted dead-helper tests.
- **Text goldens unchanged** (the real behavior proof — the live path must be
  untouched): run the ignored visual suite for text-bearing fixtures, e.g.
  `cargo test --features testing --test visual -- --ignored --test-threads=1 \
   z_order scalable_text vibrant_text backdrop_text gradients gel overflow_clip`
  and confirm no golden diffs. Also run once with `--features testing,text-sdf`.

## Risk notes

- **The only real hazard is over-cutting into the live scalers.** They sit at the
  *top* of `text.rs` (28–128), the dead chain in the *middle* (129–1095), helpers
  and all tests at the *bottom*. Keep the top; the scalers do not call anything in
  the dead chain (verify: they take a `&QuadInstance` + scale + origin and return
  a scaled instance — no partition/group/normalize/render call inside).
- **`normalize_text_z_values` vs `state::normalize_z`:** the live z-normalization
  is `crate::compositor::state::normalize_z` (called in `render/mod.rs`), a
  different function. Deleting `text.rs::normalize_text_z_values` does not touch
  it. Don't confuse them.
- **Feature interactions:** `render_sdf_text` and `scale_sdf_glyph` are both
  `text-sdf`-gated but only the former is dead. Build both with and without
  `text-sdf` so a gate mistake surfaces.
- If any golden shifts, the cut removed something live — revert and re-derive
  from the call graph. A behavior change here means the analysis was wrong, not
  that the baseline needs updating.

## Payoff

~950 lines of superseded rendering code and ~250 lines of tests-of-dead-code
gone; one `#[allow(dead_code)]` removed; `text.rs` shrinks to just the live
glyph scalers and their tests, ending the "which text renderer is real?"
ambiguity for the next reader.
