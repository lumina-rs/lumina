# Limits audit — 2026-10-08

Every count, size, retry and age cap in `src/`, at `83dfdc95`: what each one bounds, where its
number came from, and what the user sees one past it. Line numbers are as of that commit; search
by name when they drift. Point-in-time: fixes land as their own commits and plans, and this file
is not updated as they do.

## Why

The filter-layer path capped a frame at twelve offscreen targets: four layers of three. The cap
was never chosen for filter layers. `ViewTreeTargetPool` had been written for transformed trees,
with `DEFAULT_MAX_ACTIVE_TARGETS = 4` ("4 targets × ~2MB each = ~8MB max for typical modals"),
holding each target to frame end because the scene samples it afterwards. When the filter arm
adopted the pool in `7494760d`, it took that lifetime and a capacity of 4 × 3. A bound on
textures alive at once became a count of layers per frame, and layers past it vanished with a
warning nobody's tests listened for. lumina-ui's `aqua_buttons` baseline recorded the missing
highlights as correct. Its successor, a cache of "32 live layers", had no stated reason, and its
LRU thrashed past 32: eighty static layers re-rendered 66 of themselves every frame.
`LAYER_POOL_OVERFLOW_PLAN.md` and `LAYER_MEMORY_BUDGET_PLAN.md` (both in `docs/completed/`)
replaced both with a texel budget measured in screens.

This audit asks how many more there are.

## Method

Three read-only passes, split as `src/backend/`, `src/compositor/` and everything else, over
named constants whose names cap something (`MAX_*`, `*_CAPACITY`, `*_LIMIT`, `*_BUDGET`,
`POOL_*`, `*_SLOTS`, function-local ones included), inline literal caps (`max_x: 64`,
`.take(16)`, `if n >= 8`, `.min(4096)`, `end_frame(_, 4)`), and fixed arrays that bound how many
of something can exist. Mathematical constants and growable `with_capacity` hints were skipped.

Each limit was classified:

- **reasoned**: derived from a real constraint (a WebGPU or device limit, alignment, a numerical
  precision bound, a measurement, an invariant traced upstream), with overflow handled sensibly;
- **harmless**: any reasonable value works, and overflow is invisible (it grows, or costs a
  reallocation);
- **suspect**: the resource is bytes, texels or time but the limit counts items; or the reason
  is missing, "typical", or inherited from another use; or overflow drops content, fails the
  frame, panics or falls off a performance cliff; or nothing tests it.

**Checked** says how far each finding was confirmed:
**GPU**, reproduced headless; **code**, re-read and confirmed in the code by the session lead;
**agent**, read by an audit pass only, with its overflow path traced but not re-verified.
Treat **agent** rows as leads to confirm before fixing.

## Counts

108 limits: 33 reasoned, 40 harmless, 35 suspect (below, `L1`–`L35`; L8 and L9 were already
known), plus related findings that are not limits.

| Area | Suspect | Reasoned | Harmless |
|---|---|---|---|
| `src/compositor/` | 10 (2 known) | 3 | 14 |
| `src/backend/` | 9 | 16 | 12 |
| everything else | 16 | 14 | 14 |

## Suspects

### Crashes

The project's rule is no panics outside tests; each of these panics on public or user-reachable
input.

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L1 | `max_points = MAX_POLYGON_VERTICES / 2 + 1` (13) | `api/shape.rs:1862`, index `:1897` | `Shape::polyline` with 13 points writes `vertices[25]` of a 24-slot array: panic. The bound should be `/ 2`. The test tries 20 points, never the boundary. | `c90b93e8`; the `+ 1` survived the 12 → 24 raise in `6bc956b8` | code |
| L2 | `MAX_GRADIENT_STOPS` 8 | `backend/gradients.rs:51`, `assert!` in `build()` `:700` | A gradient with a ninth stop panics; `test_too_many_stops_panics` asserts the panic. Reason given: "8 stops is sufficient for 99% of use cases. CSS gradients rarely exceed 6." | `cf990806` | code |
| L3 | undo `max_history` | `text/undo.rs:195` | `UndoManager::new(0)` / `with_undo(0)`: the first edit runs `while 0 >= 0 { remove(0) }` on an empty stack. | `653ab6bc` | code |
| L4 | inspector preview `len() > 80` → `&content[..77]` | `tools/inspector.rs:419` | Byte-slices text: panics on non-ASCII text whenever byte 77 is not a character boundary. | `e08234e4` | code |

### Wrong output: content dropped or misdrawn

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L5 | isolation pool `POOL_CAPACITY` 24 | `compositor/compositor.rs:6959`; returned only in `end_frame` `:5871`; skips at `:7033`, `:7150` | Shared-element morph fragments are skipped with a warning past twelve two-layer sums in a frame: the filter-layer bug's exact twin (same pool type, same hold-to-frame-end, same skip). Its reason, "the ten concurrent morphs the shared-element band allows", is false: `morph_z_base` clamps the index, and morphs past the tenth still render. `LAYER_POOL_OVERFLOW_PLAN.md` accepted that reason on 2026-10-05; corrected there. | `f1259741` | code |
| L6 | "no clip" sentinel `[0, 0, 100_000, 100_000]` | `compositor.rs:4114` (also `:4118`, `:6076`, `:6117`, `:10828`); test in `sdf.wgsl:2019` | Written for screen space, reused as the clip of filter, alpha-mask and isolated groups, whose layers render through `viewport_offset`. A layer with a negative origin has real content at negative coordinates, and the shader discards it. The cache key is relative to the layer's origin, so a blurred element that slides in from the left or top keeps the hole after it is fully on screen. Probe: a box slid from `left: -40` to `60` read red 0 at x 64–90 where a fresh render reads 228. | `09cf6f46`; comment `backend/buffers.rs:115` | GPU |
| L7 | uniform-slot ring: `MAX_FRAME_UNIFORMS_SLOTS` 64, and `MAX_UNIFORM_SLOTS` 64 four more times | `pipelines/sdf.rs:892` (wrap `:934`), `text.rs:408`, `:786`, `sdf_text.rs:288`, `vibrant_text.rs:376` | Passes per frame that share one dynamic-offset ring: the main pass, each fresh scroll content-layer render, two per alpha-masked group. Past 64 the index wraps (`% 64`) and later writes overwrite earlier passes' viewports in release builds; debug builds `debug_assert!` with advice to raise the constant. Was 16 (`8fe8eac8`), raised to 64 (`8e0a7097`) after lumina-builder overflowed it. Filter layers left the ring in `c2c58eb6`; `VibrantTextPipeline` has no isolated path. Untested past 64. | `8fe8eac8` | code |
| L8 | transformed-tree pool `DEFAULT_MAX_ACTIVE_TARGETS` 4 *(known)* | `compositor/resources.rs:188` | The fifth transformed tree in a frame is not drawn (`FrameScene` warns `transformed view tree not drawn`). Its targets are alive together, so a cap on targets at once is the right shape, in texels. | `96024237` | code |
| L9 | alpha-mask pool `DEFAULT_MAX_ALPHA_MASK_TARGETS` 64 *(known)* | `compositor/resources.rs:484` | Exhaustion fails the whole frame (`CompositorError`), in the scene arm and the layer-target arm. | `8ee64bcd` | code (open-gaps ledger) |
| L10 | text instances: `DEFAULT_MAX_TEXT_BUFFER_CAPACITY` 65536, starting at the quad buffer's `DEFAULT_BUFFER_CAPACITY` 1024 | `compositor/state.rs:1054`, `:1048` → `:1373`; `clamp_text_instances` `:1434` | Glyphs past the buffer are truncated for that frame and the buffer grows next frame; at the maximum the truncation is permanent, warned on the main path, silent on the RTT path (`compositor.rs:10657`). Quads grow within the frame; text took their starting size without their growth. "65536 instances = ~5.1 MB" states a size, not a constraint. | `56f16f6c` | agent |
| L11 | glyph atlases at their maximum: `EVICTION_MIN_AGE_FRAMES` 300, two eviction rounds | `text/atlas.rs:128`, `:210`, `:604`; `text/sdf_atlas.rs:147`, `:227`, `:594`; skips in `text/renderer.rs:1496`, `:1596`, `:1751`, `:2775`, `:2887` | When the working set fills the atlas, glyphs are skipped (a warning per failed insert, every frame), and the partial instances are cached under an unchanged generation, so the gap outlives the pressure. Same values pasted into both atlases. No eviction test. | `c66eecd2` | agent |
| L12 | font fallback `MAX_FETCH_ATTEMPTS` 3 | `text/fallback/mod.rs:38`, `:187`; `engine.rs:159` | Retries fire on the next frames with no backoff, so about a second offline marks a slice failed for the session: permanent missing glyphs. | `b7f8f5fc` | agent |
| L13 | overlay ancestor walk `for _ in 0..16` | `layout/view_tree.rs:3848` | Past 16 levels a child overlay is inserted at the wrong z, under deep descendants. Also serves as a cycle guard. | `6c71fb68` | agent |
| L14 | `OVERLAY_Z_STEP` 1000; the z bands generally | `backend/frame_scene.rs:26`; z accumulates `parent_z + z_index` unclamped (`layout/view_tree_scene.rs:1048`) | Base content reaching z 1000 sorts into the overlay band. The bands (content, screens 500–900, morphs 900–1000, overlays 1000+) assume main-tree z stays near 0–100; nothing enforces it. Inferred from the contract, not rendered. | `29a0a50c` | agent |
| L15 | physics recorder `MAX_SPRINGS` 64 | `tools/physics_recorder.rs:48`, `:433` | Springs past 64 register but are never recorded, silently. `max_duration_secs` (`:59`) is read by nothing. | `4afaa51e` | agent |

### Sizes never held against the device's limits

Each can produce a texture or buffer the device refuses. No `on_uncaptured_error` handler is
installed, so the outcome is wgpu's default for a validation error. None of these were probed.

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L16 | `DEFAULT_OVERSCAN_FACTOR` 1.0 | `compositor/content_layer.rs:79`; `scroll_rtt_geometry` `compositor.rs:4744` | A scroll cache up to three times the container on each scrolled axis, never clamped to `max_texture_dimension_2d`: a full-height container at 1440p exceeds a Pi's 4096, at 5K the web's 8192. | `8b59917c` | agent |
| L17 | `RASTER_DECODE_LADDER` top step 2048 | `backend/raster_decode.rs:28`, `:128` | Past 2048 an image decodes at native size, and the upload (`textures.rs:569`) never checks the device limit. | `4293660b` | agent |
| L18 | power-of-two rounding in the transformed-tree and alpha-mask pools | `resources.rs:268`, `:511` | Rounds sizes up without checking the device limit. | — | agent |
| L19 | `Renderer::resize`; growable storage buffers | `backend/renderer.rs:1167`; storage buffer growth | Never checked against `max_texture_dimension_2d` / `max_storage_buffer_binding_size`. | — | agent |

Only `FilterLayer::plan` and the atlases read the device limit today.

### Timing

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L20 | engine catch-up cap `tick_rate * 4` | `engine/mod.rs:106`, `:194` | lumina-ui runs `Engine::new(240)` (`app.rs:932`) and advances springs by the ticks the accumulator yields, so a frame keeps at most 16.7 ms of simulated time. Every frame longer than that loses time: animations run at 67% speed at 40 Hz (Steam Deck), 50% at 30 Hz, and a 60 Hz display sits on the edge. Reason given: "brief hitches"; a cap sized for 240 Hz displays became a time budget at every other rate. Not measured on a device. | `21966c22` | code |
| L21 | frame counts standing in for time | atlas eviction age 300 (L11); scroll velocity `MAX_SAMPLES` 10 for a 100 ms window (`layout/scroll.rs:89`) | 300 frames is 1.25 s at 240 Hz and 5 s at 60 Hz; above 100 Hz input the velocity window shrinks below 100 ms and the estimate gets noisier. | `c66eecd2`; lumina-ui `3bb1074` → `58c35092` | agent |

### Performance cliffs

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L22 | `BUFFER_CACHE_MAX_ENTRIES` 512 | `text/renderer.rs:14`, `:932`, `:1008` | Shaped buffers counted, not bytes. Past 512 runs in a frame (a 600-cell table) the 25% LRU sweep evicts runs the frame is using, and they are reshaped every frame: the layer cache's thrash again. | `e86910a6` | agent |
| L23 | instance cache `MAX_ENTRIES` 512 | `text/instance_cache.rs:26`, `:170`, `:196` | An O(n) scan per insert and cyclic-LRU misses past 512. The 512 and its wording were copied from L22. | `50847c62` | agent |
| L24 | Gaussian blur taps, uncapped | `backend/shaders/blur.wgsl:91` | `ceil(3σ)` taps per fragment: cost grows without bound in σ. Whether σ is capped upstream was not checked. | — | agent |

### Memory held or unbounded

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L25 | cosmic-text `SwashCache::get_image`, no limit | `text/renderer.rs:1457`, `:1566`, `:1721` | Every (glyph, size, subpixel bin) CPU image is kept for the process's life; the GPU atlas evicts, this cache does not, and lumina never clears it. | `b178bbd9` | agent |
| L26 | region blur pool `DEFAULT_MAX_BUCKETS` 4 | `compositor/region_blur_pool.rs:146` | Idle texture-array pairs kept across resizes and capture-scale changes, counted in buckets and never aged: roughly 134 MB a pair at 4K by the auditor's arithmetic, so up to ~400 MB after a window drag. `clear_pool()` (`:668`) has no caller. Copied with `BUCKET_SIZE` from L27. | `04e7b04e` | agent |
| L27 | render targets `DEFAULT_MAX_BUCKETS` 4 | `backend/render_targets.rs:250` | Four buckets of idle full-screen targets, per-bucket lists unbounded: memory held is "four stale screens" in a count. | `04e7b04e` | agent |
| L28 | `evict_stale(rebuild_counter, 60)` | `compositor/compositor.rs:5886` | A removed scroll container's texture (up to three viewports per axis) lives 60 more rebuilds: indefinitely in an app that rarely rebuilds. Chosen as 60 frames (~1 s, `f82d0c1b`); `5945684d` changed the counter to rebuilds and kept the 60. | `f82d0c1b` | agent |

### Bounded and visible, with no derivation

These degrade gracefully, or are limited by a fixed GPU struct, but the numbers rest on "typical
use". Each needs a derivation, or a documented reason for the value.

| ID | Limit | Where | Past it | Origin | Checked |
|---|---|---|---|---|---|
| L29 | backdrop regions: `DEFAULT_MAX_REGIONS` 8, `MAX_REGIONS_LIMIT` 16, and a literal 16 | `compositor/region_blur_pool.rs:32`, `:35`, `:160` | Regions past the budget lose their blur (warned once; tested by `over_budget_backdrop_regions_still_render_a_frame`). Each region costs a whole-scene slot, so the resource is texels. 16 is clamped silently, and the literal 16 in `round_capacity_to_bucket` would cap a raised limit. "Matches typical desktop UI maximum." | `f4291dac` | agent |
| L30 | `MAX_PROGRESSIVE_LEVELS` 8 | `backend/pipelines/mip_pyramid.rs:29` | Caps progressive blur at σ ≈ 97 physical px, while the API allows σ 64 logical: 128 px at 2×, 192 at 3×. Past ~48 logical px at 2× the blur stops growing, silently. Its doc says it reaches `MAX_PROGRESSIVE_SIGMA` "at any scale a display uses", which is false past ~1.5×. | `2f0b9faa` | agent |
| L31 | 24 polygon vertices | `api/shape.rs:43`; `backend/polygon_buffer.rs:54`; `sdf.wgsl:1169`; `material.wgsl:1099` | Custom polygons get `TooManyVertices` (tested); `regular_polygon` and `star` clamp silently (documented). "Covers most practical UI shapes." | `c90b93e8` | agent |
| L32 | 3 ripple slots; `MAX_RIPPLES_PER_VIEW` 3 | `backend/materials.rs:670`, `:1910`; `ripple.rs:22`, `:138` | The oldest ripple is removed mid-animation: a visible snap at about four taps a second. The real bound is the three material slots, which the comment does not say. | `f866bf03` | agent |
| L33 | text-shadow 32 Vogel taps, outline 16 taps | `backend/shaders/styled_text.wgsl:269`, `:219` | Fixed regardless of radius or width: grain in large shadows, holes in wide outlines. Inferred from the kernel, not rendered. | `67a74b9b` | agent |
| L34 | `MORPH_SPAN` 10 → ten morph sub-bands | `layout/shared_element.rs:81`, `:925` | Morphs past the tenth share the last sub-band, so overlapping heroes interleave by internal z (they still render). Tests use two morphs. | `d56c65e8` | code |
| L35 | `MAX_MOMENTUM_VELOCITY` 1200 px/s | `layout/scroll.rs:86`, `:396`, `:421` | Touch and wheel flings clamp at 1200 px/s; long lists take many flicks. "iOS typically caps around 1000–1500 px/s." | lumina-ui `3bb1074` → `58c35092` | agent |

### Related, found on the way

- **Nine bind-group caches keyed on a view's address** (`view as *const _ as usize`), which
  CLAUDE.md forbids, and none of them bounded: `pipelines/blit.rs:423`, `feedback.rs:332`,
  `material.rs:993`, `:1065`, `text.rs:312`, `:690`, `sdf_text.rs:355`, `vibrant_text.rs:425`,
  `:452`. *(agent)*
- **Tests that pin a number instead of a behaviour**: `max_active_targets_constant` asserts
  `DEFAULT_MAX_ACTIVE_TARGETS == 4` "for documentation"; `alpha_mask_pool_max_active_constant`
  the same for 64. They make the arbitrary number look intended and test nothing a user sees.
- **Duplicated literals**: `DEFAULT_BUFFER_CAPACITY` (`state.rs:1048`, `builder.rs:85`);
  `next_power_of_2` in both pools; the `[0.125, 1]` capture-scale clamp (`config.rs:902`,
  `region_blur_pool.rs:1127`); `BUCKET_SIZE` / `DEFAULT_MAX_BUCKETS` (L26, L27).
- **Dead or misleading**: `RenderLayer::z_threshold` / `base_offset` (`buffers.rs:56`) reach
  production only through `#[allow(dead_code)]` selectors (`compositor/render/plan.rs:181`);
  `INITIAL_INSTANCE_CAPACITY` (`renderer.rs:519`) calls itself the maximum per draw call but is
  an initial size. *(agent)*

## Reasoned and harmless

**Reasoned.** `TARGETS_PER_FILTER` 3 (structural; a layer's scratch is returned before the next
layer acquires); `CACHED_LAYER_SCREENS` / `IDLE_SCRATCH_SCREENS` (texel budgets in screens);
glyph and SDF atlas maximum 4096 (the Pi's texture limit, clamped to the device's; tested by
`atlases_fit_a_device_with_a_small_texture_limit`); `backdrop_region_capacity` = min(pool,
pipeline slots); SVG and raster cache byte budgets (16 / 64 MiB, evicting only stale entries);
`BOX_AVERAGE_RATIO` 1.5 (measured in `benches/raster_image.rs`); `anisotropy_clamp` 16 (WebGPU
maximum); `OVERLAY_MIN_OPACITY` 0.001 (below half an 8-bit step); `KAWASE_MAX_ITERATIONS` 8
(escalates to the dual filter; tested); dual-filter `MAX_MIP_LEVELS` 6 (warned clamp; tested);
bloom `MIN_MIP_EXTENT` 8; `UNIFORM_ALIGNMENT` / `ALIGNED_UNIFORM_SIZE` 256 (WebGPU's alignment
ceiling); `QuadInstance` flag bitfields; `COVERAGE_CELLS` 3 and the 12- and 24-step bisections;
`COPY_BYTES_PER_ROW_ALIGNMENT`; `TextureArray` `max_layers` and `MaterialPipeline`
`max_regions` (caller-chosen, return errors); `MAX_FLUSH_WAVES` 100 (convergence argument, queue
kept; tested); `IME_SURROUNDING_RADIUS` 512; `MEASURE_MEMO_SLOTS` 4 (taffy's probe count);
pan `MAX_SAMPLES` 16 (240 Hz × 50 ms); `HIDDEN_PROBE_INTERVAL` 1 s; `MAX_PROGRESSIVE_SIGMA` 64
(but see L30); `stylistic_set` 1–20 (OpenType ss01–ss20); `buttons_down < 8` (u8 mask); spring
sub-steps (from the stability bound, uncapped); `CubicBezier` 8 Newton + 20 bisection steps;
DRM's two dumb buffers (double buffering); `SCREEN_TRANSITION_LAYER_SPAN` 200.

**Harmless.** Quad `DEFAULT_BUFFER_CAPACITY` (grows in-frame); `DEFAULT_SOLID_REGION_CAPACITY`
64; `COALESCE_GAP_THRESHOLD` 4; `BUCKET_SIZE` 64; the 4 / 8 / 16 capacity buckets;
`MAX_IDLE_FRAMES` 4; the layer cache's age of 4; initial atlas sizes; profiler `MAX_SPANS` 32
and history 300; wgpu-profiler's 4 pending frames; the capture-scale clamp; the Balanced
preset's `sample_radius.min(1.5)`; `next_power_of_2`'s minimum of 64; `BLUE_NOISE_SIZE`;
`MAX_DECODE_WORKERS`; `SmoothedCursor::MAX_STEP`; the raster-intrinsics sweep threshold;
`INITIAL_INSTANCE_CAPACITY`; material, shadow, style, polygon and gradient initial capacities;
the 4-sample box-shadow and shadow quadratures; `STALE_FRAME_THRESHOLD` 120;
`DEFAULT_MAX_HISTORY` 100; `ViewPool` `max_capacity`; bloom `max_mip_levels`;
`DamageTracker` `merge_threshold`; `DEFAULT_CAPTURE_AFTER`; continuity and physics-recorder
`MAX_FRAMES` (truncation reported); `click_count.min(3)`; `DEFAULT_HARNESS_REGIONS`;
`SdfGenerator` `glyph_size` 48.

## How these limits go wrong

Not one lapse but a handful of mechanisms, each seen several times:

1. **A reused mechanism brings its old limit along.** `ViewTreeTargetPool` serves transformed
   trees, filter layers and morph sums, each inheriting its hold-to-frame-end lifetime and a
   capacity sized for the first (L5, L8). The clip sentinel moved from screen space to layer
   space (L6). Text buffers took the quad buffer's starting size but not its in-frame growth
   (L10).
2. **The value stays while its unit changes.** `evict_stale`'s 60 went from frames to rebuilds
   (L28). The engine cap was four ticks at 240 Hz and became a time budget at every other rate
   (L20). Frame counts stand in for durations, meaning four times as long at 60 Hz as at 240
   (L21).
3. **Counts stand in for the resource.** The pools, the 512-entry text caches, region buckets,
   backdrop regions: items counted where the resource is bytes, texels or time (L5, L22, L23,
   L26, L27, L29).
4. **Copy-paste.** The 512 and 512, the atlases' 300 and 300, the bucket constants twice, the
   uniform ring in five pipelines (L7, L11, L22, L23, L26, L27).
5. **"Typical use" stands in for a derivation**, and nobody checks it: "99% of use cases",
   "typical desktop UI maximum", "typical modals", "well above any realistic pass count". Two stated
   reasons are simply false (L5's ten morphs, L30's "any scale"), and one is wrong arithmetic
   (L1). When a limit was hit, it was raised (L7, 16 → 64), which moves the cliff.
6. **The overflow path is untested and invisible.** Overflow logs a warning that no harness
   subscribes to; tests assert the constant's value, or the count bound, never what the user
   sees past it; and goldens then record the wrong frame as the baseline.

## Preventing new ones

Ordered by leverage. CLAUDE.md already asks for correctness over expedience, and these got
through anyway: a constant looks harmless in review, and an agent writing code borrows the
nearest plausible one. The first four make an unreasoned limit fail mechanically; the fifth
states the standard they enforce.

1. **Dropped content fails the tests.** Route every skip, truncation and degradation through one
   per-frame diagnostic on the compositor, distinguishing *dropped* (content missing) from
   *degraded* (drawn at lower quality). The headless harness and golden comparison, in lumina
   and lumina-ui, fail any frame that dropped content unless the test declares it expects to.
   This alone would have kept `aqua_buttons` from recording missing highlights.
2. **Every limit is tested one past it, asserting what the user sees.** Each pool and cache gets
   a scale fixture at 1, 8, 64 and 512 items that asserts everything draws and that steady-state
   work is bounded by what changed (`tests/features/layer_pool.rs` is the model). Tests that only
   pin a constant's value are deleted.
3. **Shared mechanisms take their limits from the caller, typed in their resource's unit.** No
   pool or cache has a default capacity, so adopting one means choosing its limit for the new
   use. Budgets are texels, bytes or `Duration`, not a bare `usize` or a frame count, unless
   the thing bounded really is a count (bind-group slots, vertex attributes) or really is per
   frame. Every texture and buffer size passes through one helper that holds it against the
   device's limits.
4. **A limits register, enforced by a test.** `docs/reference/LIMITS.md` lists every limit with
   what it bounds, its unit, where the number comes from, what happens past it, and the test
   that drives it there. A test scans `src/` for limit-shaped constants and literals (the
   patterns in *Method*) and fails on any without an entry. Seed it from this audit. It runs in
   `cargo test`, so it holds while CI is billing-blocked.
5. **CLAUDE.md states the rule**, under Code Standards:
   - A limit names the resource it bounds, in that resource's unit, and how its value was
     derived. "Typical", "sufficient for most", or another component's number is not a
     derivation.
   - Content past a limit still draws. Degrade (and count it); never skip content, fail the
     frame or panic.
   - Reusing a type re-derives its limits for the new use, along with any lifetime it implies.
   - A limit that is hit is redesigned, not raised.

## Suggested order for the fixes

1. **Gates first** (prevention 1 and 4), so each fix below lands under them.
2. **Crashes**: L1–L4. Each is a few lines; L2 becomes an error (or a stop count derived from the
   gradient table's layout).
3. **Content loss**: L6 (a "no clip" that admits negative coordinates), L5 (return a sum's
   targets once composited, as `c2c58eb6` did for filter layers), L7 (isolated bindings for the
   ring's remaining users, as `c2c58eb6` did for layers), L8 (a texel budget), L10 (grow text
   within the frame), L11, L12 (backoff in time).
4. **Timing**: L20 (cap in seconds) and the frame-for-time constants (L21).
5. **Caches in bytes**: L22, L23, L25, L26, L27, L28.
6. **Device ceilings**: L16–L19 through one size helper.
7. **Derive or document** L29–L35, L13–L15.
