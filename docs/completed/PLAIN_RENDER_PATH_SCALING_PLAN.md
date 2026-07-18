# Plain Render Path Scaling Plan

**Status: COMPLETE — merged to main 6157867 (2026-07-17).** Both fixes landed (b327ccc): batches break only at render-layer transitions (with exact composite mid-batch splitting), and every direct entry begins a guarded per-frame style epoch. Validated live: the stock 10,000-quad benchmark sustains 82.6 FPS over 13,187 frames with flat frame times, versus one frame then device-lost before. 3,559 unit tests (3 new), 275 goldens bit-identical. The diagnostics hardening section (example device-lost recovery, CLI quad count) remains open follow-up.

## Context

The flagship benchmark (`cargo run --release --example benchmark`, 10,000 quads) renders one frame and then black-screens on macOS/Metal. Investigation (2026-07-17) found **two independent bugs in the plain `Compositor::render(RenderRequest)` path**, both invisible to the golden suite (headless, few quads, one frame) and both scaling with properties real apps have: animated styles and interleaved materials.

Neither bug touches the ViewTree/clipped path, which has its own frame lifecycle (`prepare_frame_resources`).

### Bug 1 — StyleBuffer never clears on the plain path (leak → panic)

`StyleBuffer` (Phase 15 style-indexed instancing, `src/backend/style_buffer.rs`) is documented "call `clear()` at the start of each frame." The clipped path does, via `prepare_frame_resources` (`compositor.rs:9637`). The plain path never does: `render()` (`render/mod.rs:310`) calls only `resources.begin_frame()`, then `scale_and_upload_to_buffer_with_z_range` feeds every quad through `styles.add_or_get`.

With per-frame-unique appearance (any animated color — `InstanceStyle` is color + radii + material refs), every frame appends ~N new entries that are never dropped:

- `sync()` rewrites the **entire** accumulated buffer every frame → per-frame cost grows linearly with elapsed frames. Measured: 2,000 animated-color quads decay 179 → 104 → 87 → 73 FPS over ~15s.
- At 2,097,152 entries × 64 B the bind group hits wgpu's 128 MiB `max_*_buffer_binding_size` and **`create_bind_group` panics** (observed at 162,424,640 bytes ≈ 2.54 M entries ≈ 2,000 × 1,270 frames). A hard crash in a no-panics library.

With fully static styles the dedup map absorbs everything (1 entry, stable 180 FPS indefinitely) — which is why this survived: demos have static styles.

### Bug 2 — quad batches split on material_id (pass shredding → device lost)

`SortedRenderData::from_items` (`state.rs`, step 5) extends a `RenderBatch::Quads` **only when the next quad's `material_id` matches the previous quad's**. The executor (`render/executor.rs:668`) then issues **one full render pass per batch** (`simple::render_quad_batch` opens its own `begin_render_pass`).

Consequences for a z-tied scene with materials sprinkled through it (the benchmark: shadow material every 10th quad, border material every 7th):

- 2,000 quads → ~970 material-run boundaries → ~970 render passes/frame → ~40–80 ms/frame immediately (measured; ~0.2–0.4 ms per material island). Same scene with one shared material: 1 pass, 5.5 ms.
- 10,000 quads → ~4,700 passes in the **first frame** → wgpu-hal Metal: `4097 outstanding command buffers exceeds the limit of 4096. Treating this as device lost` → every subsequent `get_current_texture()` returns `Validation` → permanent black window. The observed numbers match the arithmetic exactly.

The split exists for "correct z-threshold selection" (per the comment) — but `material_id` is **per-instance data**: the SDF fragment shader indexes `MaterialBuffer` by each instance's `material_id` within a single draw. Splitting draws on it buys nothing for quad-only runs; the z-threshold machinery matters where text/vibrant batches interleave.

## Goal

The plain path scales like the architecture table promises: one render pass for contiguous quad runs regardless of material mix, and bounded style memory under animation. 10,000 uniquely-styled, material-mixed quads render at full speed indefinitely.

## Non-goals

- No changes to the clipped/ViewTree path lifecycle (already correct).
- No change to `MaterialCache` non-clearing on the plain path — user-held `material_id`s must stay valid (documented contract). Its unbounded growth under per-frame-unique *materials* is real but separate; note it, don't fix it here.
- No batching redesign beyond removing the material split — text interleave and texture-quad batch boundaries stay as they are.

## Fix 1: style lifecycle on the plain path

`resources.begin_frame()` is the plain path's de-facto frame boundary (it already resets the per-frame instance buffer append cursors — two `render()` calls per encoder already clobber instance buffers, so each `render()` call *is* a frame by contract). Add `styles.clear()` to `CompositorResources::begin_frame()`:

- Clipped path: `prepare_frame_resources` clears styles then calls `begin_frame()` — double clear is harmless (idempotent, before any `add_or_get`). Optionally drop the now-redundant explicit `styles.clear()` there.
- Fade/RTT prepass ordering: `prepare_fade_composites` calls `prepare_frame_resources` first; its style slots must survive the terminal render call — verify the terminal `render_clipped_quads` path's guard (`frame_resources_prepared`) still prevents a second clear. The plain path has no equivalent prepass, so no guard is needed there — but **check `render_to_view` / `render_to_view_with_rtt` / feedback paths** for any that record style ids in one `render()` call and draw them in a later one.

Also bound the rewrite: `sync()` currently rewrites the full buffer whenever dirty. After clearing per frame this is the working set (correct), so no change needed — but assert the fix with a regression test, not eyeballs.

## Fix 2: stop splitting quad batches on material_id

In `from_items` step 5, extend `RenderBatch::Quads` across material changes. Read the z-threshold selection logic first (`render_quad_batch`'s uniform selection and the text interleave in the executor) and document what actually requires batch boundaries — expected answer: only transitions between batch *kinds* (Quads ↔ Text ↔ VibrantText ↔ TextureQuad), not material runs within a quad batch.

If something genuinely consumes per-batch material uniformity (e.g. a per-batch uniform offset chosen from the batch's material), that is the missing primitive to fix — per-instance data must not leak into per-batch state. Name it and fix it; do not keep the split as a workaround.

Mirror the same rule at the other three `RenderBatch::Quads` construction/consumption sites (`compositor.rs:3463`, `:3745`, executor, and the no-text variant) — the batching rule lives in one place (`from_items`), but verify no consumer assumes single-material batches.

## Validation

Unit tests:
1. `styles_clear_per_frame_on_plain_path` — two `render()` calls with disjoint unique styles; assert `styles.len()` equals the second frame's unique count, not the sum.
2. `quad_batches_span_material_changes` — `from_items` over quads with alternating material_ids; assert one `Quads` batch, not N.
3. Existing `from_items`/batch tests updated for the new rule.

Empirical (the bugs are invisible to goldens — verify against the live failure modes):
- Benchmark at 10,000 quads: renders past frame 1, no `wgpu_hal` command-buffer warning under `RUST_LOG=wgpu_hal=warn`, sustained FPS flat over 60+ s (no decay).
- Benchmark at 2,000 quads with animated colors: FPS flat over 5 minutes (style leak would decay it), memory flat.
- Full golden suite unchanged — batching and style dedup are behavior-neutral for static scenes.

## Diagnostics worth keeping

The example only surfaced `Validation` after device-lost. Two cheap hardenings, separate commit:
- The benchmark's error recovery reconfigures only on `"lost"` — extend the example (and audit `Renderer`'s equivalent) to surface device-lost distinctly rather than spamming acquire errors.
- `QUAD_COUNT` const → CLI arg, so the next perf investigation doesn't need to patch source.

## Sequencing

Fix 2 first (batching) — it's the crash and the 10× frame cost, and it's a localized rule change with a clear test. Fix 1 second (lifecycle) — small edit, but its blast radius (multi-call render sequences) needs the path audit above. Both fit in a day together with tests; benchmark before/after on a quiet machine.

## Evidence log (2026-07-17, M-series Mac, 2,000 quads unless noted)

| Configuration | Result |
|---|---|
| 10,000 quads, stock | 1 frame (253 ms), then device lost → black; `4097 outstanding command buffers` |
| Unique styles + materials (stock mix) | 15–19 FPS immediately, stable-ish |
| Unique colors, no materials (variant A) | 179 → 73 FPS decay, then `create_bind_group` panic at 162 MB styles binding |
| Constant color, 200 shadow-material quads (variant D) | 12–27 FPS immediately, no decay |
| One shared style+material for all 2,000 | ~180 FPS indefinitely |
| hello_lumina (Renderer path) | renders correctly |
