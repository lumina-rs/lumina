# Parallel SDF Glyph Generation Plan

> **Status:** IMPLEMENTED (2026-12-23 — Phases 0–5 shipped: `benches/sdf_glyph.rs`, `sdf_face_cache` + `FaceInfo::index`, chunked Collect/Generate/Insert + frame-level batching, target-gated `parallel` feature with lazy `lumina-sdf-glyph-{i}` pool capped at `MAX_SDF_WORKERS = 16`, and startup default-font ASCII warmup; measured 5.35× speedup on M4 for 94 Inter ASCII glyphs (`132.4 ms` → `24.7 ms`), 0 glyphs generated on Frame 1 of scalable Latin text, and 0 golden drift across all `text-sdf` visual tests.)
>
> **Problem:** Every SDF atlas miss generates an MTSDF inline, on the render thread, inside the frame that first draws the glyph. One glyph costs 1.18 ms for Inter and 3.25 ms for Noto Sans JP — 360× a coverage raster of the same glyph. A first screen of scalable Latin text stalls for ~112 ms; a Japanese one for roughly a second. Each miss also copies the whole font file (1.34 ms for the 19.5 MB Noto Sans CJK collection) and reads it at face index 0, which is the wrong face for every CJK face in that collection.
>
> **Solution:** Resolve font bytes once per face and at the face's real index; lift generation out of the instance-building loop into an explicit batch that dedupes, generates, and inserts in a fixed order; generate that batch across threads behind a `parallel` feature; and warm the default font's Latin set before first paint. `.scalable()` does not change, and the serial arm stays byte-identical so goldens hold on every feature combination.

---

## The path today

`accumulate_sdf_text_instances` (`compositor/render/text_helpers.rs:478`) runs once per queued scalable text item inside the frame's text pass (`compositor/compositor.rs:6431`). It shapes a buffer and hands it to `TextRenderer::prepare_buffer_sdf` (`text/renderer.rs:2713`), which walks every glyph of every layout run and, on an atlas miss, generates the distance field then and there:

```rust
let (uv, metrics) = match sdf_atlas.get_uv_and_metrics(&sdf_key) {
    Some(result) => result,
    None => {
        let font_data = self.get_font_data(cache_key.font_id)?;      // renderer.rs:2987
        let generated = sdf_generator.generate_glyph(&font_data, 0, cache_key.glyph_id)?;
        sdf_atlas.insert(queue, sdf_key, .., &generated.data, metrics)?
    }
};
```

`prepare_buffer_sdf_styled` (`renderer.rs:2834`) carries the same arm. The SDF cache key is `(font_id, glyph_id)` and size-independent, so a glyph is generated once per font — until a shelf is evicted (`text/sdf_atlas.rs:144`), after which it is generated again.

The work itself is `fontdf::MsdfGenerator::generate_glyph` at Lumina's defaults — 48 px em, range 4, MTSDF (`text/sdf_generator.rs:38`). `MsdfGenerator` is a unit struct with no state, and `SdfGenerator::generate_glyph` takes `&self`.

### Where it breaks

**1. The distance field is three orders of magnitude dearer than a raster glyph.** Measured on this workstation, release build, after warmup:

| Path | Per glyph | ASCII set (95 glyphs) |
|---|---|---|
| `fontdf` MTSDF, Inter Regular, 48 px em, range 4 | **1.18 ms** mean (5.15 ms worst, `@`) | **112.3 ms** |
| `fontdf` MTSDF, Noto Sans JP, 100 CJK glyphs | **3.25 ms** mean | 325.1 ms per 100 |
| `swash` coverage raster, Inter Regular @48 px | 0.0033 ms | 0.32 ms |
| `swash` coverage raster, Inter Regular @16 px | 0.0019 ms | 0.18 ms |

A first paint of scalable Latin body text drops thirteen frames at 120 Hz. A Japanese screen with 300 unique kanji is a full second of a frozen render thread. This is not an edge case of the feature — it *is* the feature's first frame.

**2. Every miss copies the entire font.** `get_font_data` returns `Option<Vec<u8>>` built from a fresh `std::fs::read(path)` for `Source::File`, or `.to_vec()` of the whole face data for the other two source kinds. All 1014 system faces on this machine are `Source::File`. Cost per miss:

| Font | Size | Warm-cache read |
|---|---|---|
| Inter Regular (`Source::Binary`, bundled) | 0.4 MB | 0.01 ms |
| Noto Sans CJK Regular (`Source::File`, system) | 19.5 MB | 1.34 ms |

The 300-kanji screen therefore also spends ~400 ms re-reading one file 300 times and churns ~5.8 GB of allocation, all on the render thread. Nothing caches the result.

**3. The face index is hardcoded to zero.** `generate_glyph(&font_data, 0, glyph_id)` ignores `FaceInfo::index`. 66 of the 1014 system faces here have a non-zero index — every CJK face in the Noto collections (`Noto Sans CJK KR` is index 1, `SC` index 2, `TC` index 3, `HK` index 4). Glyph IDs come from shaping against the face cosmic-text selected; resolving them against face 0 of the collection yields *different glyphs*. Scalable text under CJK fallback renders the wrong characters, silently.

**4. Generation is interleaved with instance building, so it cannot be batched.** Repeated glyphs within one paragraph already collapse — the second `e` hits the atlas — but the misses are discovered one at a time in run order, with an atlas insert between each. There is no point at which the set of glyphs this frame needs is known.

**5. There is no warmup.** Nothing pre-populates the SDF atlas, so the cost lands on whichever frame first shows the text, which is reliably the frame the user is watching for.

Costs 1–3 compound in exactly the case internationalised scalable text creates: many unique glyphs, a large collection font, all arriving on one frame.

All figures are medians over the full character set, release profile, on a 32-thread workstation, against `fontdf` at `8756d19` — after the per-edge bounds pruning that made the distance scan 2.5-4.2x faster. These are the post-optimization costs.

---

## Design

### 1. Resolve font bytes once, at the right face index

`TextRenderer` gains a face-data cache keyed on `fontdb::ID`:

```rust
face_data: HashMap<fontdb::ID, (Arc<dyn AsRef<[u8]> + Send + Sync>, u32)>,
```

populated from `FaceInfo` without copying wherever the source already owns shared data:

- `Source::Binary(data)` and `Source::SharedFile(_, data)` — clone the `Arc`. Zero copy, which covers every bundled `default-fonts` face and every face loaded through `load_font_data`.
- `Source::File(path)` — read once, wrap in an `Arc<Vec<u8>>`, cache it. This is the only read that ever happens for that face.

The second element is `FaceInfo::index`, passed to `generate_glyph` in place of the literal `0`. That is the whole fix for the collection bug.

fontdb offers `Database::make_shared_face_data`, which would hand back an mmap and convert the source in place. It is `unsafe` (the mapping aliases a file another process may truncate), and Lumina is `#![deny(unsafe_code)]`, so the cache reads instead. One read per face is the cost; a 19.5 MB resident collection is the price of drawing text from it.

The cache is invalidated by the existing `font_generation` counter, which already bumps on every successful `load_font_data`.

### 2. Lift generation out of the instance loop

`prepare_buffer_sdf` and `prepare_buffer_sdf_styled` currently discover and resolve a miss in the same step. Split that:

1. **Collect.** Walk the layout runs and gather the `SdfCacheKey`s the atlas does not hold, deduplicated, in first-appearance order.
2. **Generate.** Produce `Option<GeneratedSdfGlyph>` for each key. Pure: reads font bytes and the stateless generator, writes nothing shared.
3. **Insert.** Fold the results into the atlas in collection order, then build instances exactly as today.

The instance loop keeps its inline miss arm. After step 3 it cannot fire for a glyph the batch resolved, but `SdfAtlas::insert` can still refuse when the atlas is full (`sdf_atlas.rs:616`), and today's response to that is to skip the glyph. Keeping the arm keeps that behaviour identical rather than inventing a second one.

Deduplication is what makes the batch worth having even before any threading: a paragraph with forty `e`s collects one key, and the collect/insert split is where that becomes expressible.

What the batch does not need to hoist is font parsing. `swash::FontRef::from_index` and `SwashFontSource::new` together cost 0.0001 ms per glyph — they wrap a table directory without reading it — so rebuilding them per glyph, as the code does today, is free even for a 16.5 MB face. The 1.34 ms in gap 2 is the byte copy alone, and caching the bytes is the whole of that fix.

Step 3 is where determinism lives. Insertion order fixes shelf packing, which fixes UVs, which fixes every golden. Collection order is layout-run order, and it does not depend on how step 2 ran.

Steps 2 and 3 interleave in chunks rather than running to completion, which bounds two things at once. Generated MTSDF bitmaps are held resident until inserted — measured at 4.8 KB mean and 10.0 KB largest for Inter, 10.5 KB mean for CJK, so 0.45 MB for a Latin batch and 3.14 MB for 300 kanji. That is nothing on a workstation and not nothing on an embedded panel. More to the point, `SdfAtlas::insert` can refuse when the atlas is full, and a batch that generates three hundred glyphs before discovering it filled at the fortieth has thrown away two hundred and sixty generations. Chunking costs a loop; insertion was already serial.

### 3. Generate the batch in parallel

Step 2 becomes, behind a feature:

```rust
#[cfg(all(feature = "parallel", not(target_arch = "wasm32")))]
let generated: Vec<Option<GeneratedSdfGlyph>> = pool.install(|| {
    keys.par_iter().map(|k| generate_one(k)).collect()
});
#[cfg(not(all(feature = "parallel", not(target_arch = "wasm32"))))]
let generated: Vec<Option<GeneratedSdfGlyph>> = keys.iter().map(|k| generate_one(k)).collect();
```

`par_iter().map(..).collect::<Vec<_>>()` on an indexed parallel iterator preserves input order, so the two arms produce identical vectors and step 3 cannot tell them apart. This is the same shape `fontdf` uses twice over — for its atlas generator (`src/atlas/generator.rs:193`) and for GPOS kerning extraction (`src/ttf_parser_bridge.rs:530`, which restores order by sorting afterwards where this restores it by construction) — and for the same reason.

Sharing one `SwashFontSource` across the batch is safe by contract, not by inspection: `fontdf::FontSource` is declared `Sync` (`src/font.rs:38`).

Batches of one skip the pool; the crossover is measured in Phase 0 but is around two glyphs, since a task is ~1 ms and rayon's overhead is microseconds.

**Fork-join, not deferral.** `backend/raster_decode.rs` defers: a decode runs on a worker, the view renders without its texture, and the finished pixels wake the host. That is right for images, because a view's own background is an acceptable placeholder for two frames. It is wrong for glyphs — text arriving letter by letter is worse than a hitch, and the placeholder for a missing glyph is nothing at all. So the frame blocks on the batch; it just blocks for a thirtieth as long. This is the one place in the engine where rayon's model is the fit rather than a convenience.

**A dedicated pool, not the global one.** `rayon::ThreadPoolBuilder` with `thread_name` `lumina-sdf-glyph-{i}`, sized `available_parallelism() - 1`, built lazily on the first batch and held by `SdfGenerator`. Two reasons: a host embedding Lumina (a game engine, an OS shell) may have saturated rayon's global pool with its own work, and the render thread should not queue behind it; and a named thread is what makes the cost legible in a profiler next to `lumina-image-decode-{i}`.

The cap is the open number. `MAX_DECODE_WORKERS` is 4 because decode is memory-bandwidth bound and four saturates it. MTSDF generation is ALU-bound over a small bitmap and should scale much further. With the batch spread across `N` lanes the frame cost becomes `max(total / N, slowest glyph)`:

| Batch | Serial | N=8 | N=16 | N=31 |
|---|---|---|---|---|
| Inter ASCII (95 glyphs, worst 5.15 ms) | 112.3 ms | 14.0 ms | 7.0 ms | 5.2 ms |
| 300 CJK glyphs (Noto Sans JP) | 975 ms | 122 ms | 61 ms | 31 ms |

Phase 0 measures the real curve and sets the cap from it. The starting proposal is `clamp(1, 16)`.

**Two gates, not one.** The feature decides whether the parallel arm is *compiled*; `available_parallelism()` decides whether it *runs*. At one usable core the generator builds no pool and takes the serial arm, because a one-worker pool plus a calling thread that steals from it is two lanes on one core — the same work, plus context switches. `available_parallelism` is the right question to ask because it already accounts for `sched_getaffinity` and cgroup CPU quotas on Linux, so a one-CPU CI container answers 1 without Lumina knowing it is in a container.

**The serial arm is not a fallback; it is a shipping configuration.** Web never has rayon at all, `embedded` and `embedded-minimal` do not list `parallel`, and a single-core panel gates itself out at runtime. So the serial path carries every DRM/KMS kiosk and every browser, and the plan is only worth what it delivers there: Phase 1's face-data cache and face-index fix, which need no threads and are the larger win on CJK anyway, and Phase 2's deduplication. Phase 3 adds nothing to any of those targets. What actually shortens their first frame of scalable text is Phase 4 — which is why warming is not a nicety.

### 4. Warm the Latin set before first paint

Parallelism shortens the hitch; warming removes it for the common case. `SdfGenerator` gains a batch entry point that takes a face and a set of glyph IDs and fills the atlas, and the renderer calls it once at initialisation for the default font's printable ASCII — the same 95 glyphs measured above, which after Phase 3 cost single-digit milliseconds during startup rather than on the first frame of text.

This is init-time work on a thread that is not yet pacing frames, so it is the cheapest possible place to spend it. It does not generalise: warming CJK would mean generating thousands of glyphs for a screen that shows three hundred, and the ladder there is the batch, not the warm.

Warming is skipped when `default-fonts` is off — there is no font to warm until the application loads one — and when the atlas is absent.

### 5. Frame-level batching (conditional, Phase 5)

After Phase 2, batches are per text item. A screen of fifty short labels yields fifty batches of a few glyphs each, which parallelises fifty times over five lanes rather than once over thirty-one. Hoisting collection to the frame — one pass over `items` (`compositor.rs:6397`) that collects every miss across every queued scalable text, generates once, then lets the per-item pass run against a warm atlas — recovers the full width.

The obstacle is shaping. `create_sdf_text_buffer` (`text_helpers.rs:444`) returns an owned `Buffer` and scalable text re-shapes every frame by design, so a naive prepass shapes everything twice. Doing this properly means shaping each item once into a frame-local `Vec<Buffer>` handed to both passes. That is a real refactor of the text pass, and it should only happen if Phase 0's instrumentation shows per-item batches are actually the limit.

---

## API surface

No public API changes. `View::scalable()`, `TextRenderer::prepare_buffer_sdf`, and `SdfGenerator::generate_glyph` keep their signatures.

One new feature and one new dependency:

```toml
[target.'cfg(not(target_arch = "wasm32"))'.dependencies]
rayon = { version = "1.12", optional = true }

[features]
parallel = ["dep:rayon"]
default = ["desktop", "a11y", "text", "default-fonts", "parallel"]
full = [.., "parallel"]
```

The target gate is what keeps web honest. Rayon on `wasm32-unknown-unknown` needs `+atomics,+bulk-memory` (nightly, `-Zbuild-std`), `wasm-bindgen-rayon`, and cross-origin isolation for `SharedArrayBuffer` — none of which Lumina requires of a web consumer. Declaring the dependency only for non-wasm targets means enabling `parallel` on a wasm build resolves to nothing and the serial arm compiles, verified: `cargo check --target wasm32-unknown-unknown` with `default = ["parallel"]` succeeds with rayon never entering the graph.

`embedded` and `embedded-minimal` do not list `parallel`. A single-core DRM/KMS panel wants neither the threads nor the bytes.

New transitive crates: `rayon-core`, `crossbeam-deque`, `crossbeam-epoch`, `crossbeam-utils`, `either`. All MIT/Apache-2.0, all already permitted by `deny.toml`; none are currently in the tree.

---

## Phases

### Phase 0 — Measure
A `benches/sdf_glyph.rs` alongside `benches/raster_image.rs`, printing per-glyph and per-set generation cost for a Latin face and a CJK face, the face-data resolution cost by source kind, and the scaling curve from 1 to `available_parallelism` lanes. Prints a table; asserts nothing. Sets the worker cap and the batch-size crossover.

### Phase 1 — Face data resolved once, at the right index
The `face_data` cache, `FaceInfo::index` threaded through both `prepare_buffer_sdf*` call sites, `font_generation` invalidation. Ships alone: it is a correctness fix for collections and removes 1.34 ms per miss on CJK regardless of anything below it.

### Phase 2 — Collect / generate / insert
The three-step split in both `prepare_buffer_sdf` and `prepare_buffer_sdf_styled`, with deduplication. Serial. No dependency. Output byte-identical to today — this is the phase the equivalence tests are written against.

### Phase 3 — `parallel` feature
Rayon, the dedicated pool, the `#[cfg]` pair over step 2, the Cargo wiring above, and a `parallel` column in the CI feature matrix.

### Phase 4 — Startup warm of the default Latin set
Batch entry point on `SdfGenerator`; called once from renderer init when `default-fonts` and an SDF atlas are both present.

### Phase 5 — Frame-level batching
Conditional on Phase 0. Shape once into a frame-local buffer list, collect misses across all queued scalable text, generate one batch, then build instances.

---

## Testing

**Equivalence is the whole test burden.** Phases 2 and 3 must not change a pixel.

- A unit test that generates the same glyph set through the serial and batched paths and asserts identical bitmaps, dimensions, and `plane_bounds`, and identical atlas UVs after insertion. Run under both feature settings; it is the same assertion either way, which is the point.
- A proptest over shuffled glyph-key sets asserting that insertion order — and therefore the atlas layout — depends only on collection order, never on generation order.
- A unit test that a paragraph with repeated glyphs collects each key once.
- A unit test that face resolution returns `FaceInfo::index` rather than 0, and that a glyph ID resolves against that face. `tests/fixtures/fonts/` holds no collection today, so this needs either a small `.ttc` fixture or a test that drives the resolution function against a synthetic `FaceInfo`. The first is the honest regression for gap 3 and is worth the fixture bytes.
- A unit test that `Source::Binary` resolution clones rather than copies — assert `Arc::ptr_eq` against the database's own data.
- Existing `text-sdf` goldens are the backstop and must pass unchanged on every combination of `parallel` on/off. Per `tests/golden/BASELINE.toml` discipline, no regeneration: if a golden moves, the change is wrong.
- `cargo check --target wasm32-unknown-unknown --features parallel` in the wasm CI job, proving the target gate holds.
- `cargo check --no-default-features --features text-sdf` proving the serial arm stands alone.

Phase 4 needs one test that the atlas holds the Latin set after renderer init and that the first frame of scalable text performs no generation.

---

## Risks

| Risk | Severity | Handling |
|---|---|---|
| Batched insertion changes atlas packing | High | It cannot if collection order is preserved; the proptest and the goldens are both aimed at exactly this. Order preservation of `par_iter().collect()` into a `Vec` is a documented rayon guarantee, not an observation. |
| Worker threads contend with the render thread | Medium | Pool sized `available_parallelism() - 1`, matching `raster_decode`'s reservation. The render thread participates in the fork-join, so it is never idle while the batch runs. |
| Host has its own rayon pool | Low | Dedicated pool, not the global one. |
| Font bytes held resident | Low | One `Arc` per face actually drawn from, not per glyph. A 19.5 MB collection resident is strictly less than the 19.5 MB re-read per miss it replaces. |
| A worker panics | Low | Production code is `unwrap`/`expect`-denied and `generate_glyph` returns `Option`. `panic = "abort"` in release means a panic is fatal either way, threaded or not. |
| `parallel` in `default` surprises a web consumer | Low | Target-gated dependency; verified to resolve to nothing on wasm32. CI checks the combination. |

---

## Out of scope

- **Parallel text shaping and parallel raster glyph rasterization.** Both go through `&mut FontSystem` (`renderer.rs:999`, `renderer.rs:1455`), so parallelising either needs one `FontSystem` per thread — duplicating the shape-plan cache — or a cosmic-text fork. Neither is worth it at 1.9 µs per raster glyph. The reason the SDF path *can* be parallelised is that it already extracts font bytes and calls a stateless generator; that asymmetry is the whole opportunity.
- **Replacing the raster decode pool with rayon.** It is a persistent, wake-driven, deduplicating queue that must never block the frame. Rayon's fork-join is the wrong model for it, and the existing pool is correct.
- **Parallel layout.** Already a Non-Goal in `PERFORMANCE_UPGRADES_PLAN.md`; Taffy is single-threaded by construction.
- **Parallel scene generation.** Order-dependent tree walk with per-node work in the tens of nanoseconds, where task overhead dominates.
- **Parallel golden comparison.** `compare_pixels` is a memory-bandwidth-bound byte loop, ~1 ms at 800×600, and `cargo test` already parallelises across test functions.
- **Enabling `image`'s `rayon` feature.** It gates `buffer_par` and exr only; it parallelises neither decoding nor `imageops::resize`, so it would buy nothing without hand-written `par_rows`.
- **Offline atlas generation.** Precomputing an MTSDF atlas as a build artifact is what every other MSDF consumer does, and it forecloses the runtime font fallback Lumina already has. Generating at runtime is the design; making it affordable is this plan.

---

## Open questions

1. **Worker cap.** Phase 0's scaling curve decides. If MTSDF scales near-linearly to 31 lanes, a cap of 16 leaves half the win on a workstation; if it flattens at 8, a higher cap is idle threads. The decode pool's answer (4) does not transfer — that ceiling is bandwidth, this work is ALU.
2. **Whether Phase 5 is needed.** Depends entirely on whether real screens produce one large batch or many small ones. Instrument first; the refactor is not free.
3. **Eviction storms.** A shelf eviction under atlas pressure re-generates its glyphs on a later frame, at full cost. The batch makes that recovery cheaper but does not prevent it. Whether the SDF atlas needs a different eviction policy than the raster atlas is a separate question this plan does not answer.
4. **Whether `.scalable()` should fall back to raster where there is no parallelism.** On one core or on web the Latin batch costs ~113 ms against 0.18 ms to rasterize the same glyphs as coverage, and the SDF lane already falls back to raster for styled text. But scalable text exists precisely so that size animation does not raster-thrash, so a silent fallback would remove the feature to save its cost. This is a policy question with a real tension in it, not an optimization, and it should be answered deliberately rather than by whichever phase lands first.
5. **`prepare_buffer_sdf_styled` has no call site outside its own module.** It is public API and carries the same miss arm, so it gets the same treatment — but whether styled scalable text is ever wired to the SDF lane (today it deliberately falls through to raster, whose stroke is exact) determines whether that work is live or speculative.
