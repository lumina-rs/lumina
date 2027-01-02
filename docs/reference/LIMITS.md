# Limits

Every limit in lumina's `src/`: a number that caps a count, a size, a retry or
an age. Each entry says what it bounds and in which unit, where its value comes
from, what a user or caller sees one past it, and the test that drives it there.
Where going past a limit drops or approximates what a frame draws, **Past it**
names the `Dropped` or `Degraded` kind the frame's fidelity report counts.

`tests/limits_register.rs` holds this file and the code together. It fails when
a numeric constant whose name marks it a limit (`MAX`, `CAPACITY`, `LIMIT`,
`BUDGET`, `POOL`, `SLOTS`, `FRAMES`, `SPAN`, … — the list is in the test) has no
entry here; when an entry's constant is gone or its **Value** no longer matches
the code; when an entry lacks a field, names a test that does not exist, or
rests its value on "typical use"; and when a cap is written inline (`for _ in
0..16`, `.min(4096)`, `max_x: 64`) instead of as a named constant, unless
`tests/limit_literal_allowlist.txt` says why it bounds nothing.

**Derived from** is a derivation (a device or WebGPU limit, an alignment, a
standard, a measurement, an invariant in the code, or why any value is
harmless) or `none`, followed by the reason the code gave. **Tested by** names
the tests that drive the quantity past the limit and assert what happens, or
says `untested`. The test counts `none` and `untested` entries against two
ceilings that only go down: a new limit arrives derived and tested, and fixing
an old one lowers its ceiling.

To add a limit, name it, add its entry, and write the test that drives it past.
To change a limit's value, change its derivation too: the test compares the
number here with the number in the code so that one cannot move without the
other. A limit that is hit is redesigned, not raised.

The keys are the item's path within its file: `CONST`, `Type::CONST`, or
`fn_name::CONST` for a constant inside a function.

## Instance buffers

### `STAGING_BELT_CHUNK_SIZE`

`src/backend/staging.rs`

- **Value:** `256 * 1024`
- **Unit:** bytes (size of one reused mapped staging chunk in `StagingUploader`)
- **Bounds:** maximum single buffer upload routed through the pooled `wgpu::util::StagingBelt`
  rather than falling back to `queue.write_buffer`
- **Derived from:** 256 KiB holds ~3,700 `CompactInstance` rows (68 B) or ~2,000 `InstanceStyle`
  rows (128 B) plus every per-frame uniform update in one pooled `MAP_WRITE | COPY_SRC` chunk
  (~512–768 KiB total with 2–3 frames in flight), eliminating per-write transient staging buffers
  while preventing a one-off multi-megabyte upload from pinning a giant chunk in the free list
- **Past it:** aligned writes larger than the active chunk size (`min(256 KiB, device.limits().max_buffer_size)`)
  fall back to `queue.write_buffer` directly; nothing drawn changes
- **Tested by:** `staging_threshold_accepts_aligned_writes_up_to_chunk_size`,
  `chunk_size_clamps_to_device_max_buffer_size`

### `DEFAULT_BUFFER_CAPACITY`

`src/compositor/builder.rs`

- **Value:** `1024`
- **Unit:** count (instances, starting capacity)
- **Bounds:** first size of the quad and text instance buffers for a `CompositorBuilder` given no
  `buffer_capacity()`
- **Derived from:** any value works: `InstanceBuffer::upload`, `upload_delta` and
  `AppendWriter::write` grow the quad and text buffers within the frame (audit: harmless)
- **Past it:** the buffer grows to twice the need in the same frame, past what one device buffer
  holds into further buffers, and everything draws
- **Tested by:** `upload_overflow_grows_and_uploads_full_data`,
  `upload_delta_overflow_is_the_regression_path`,
  `text_past_the_starting_buffer_all_draws_on_the_first_frame`,
  `instances_past_one_buffer_continue_in_the_next`, `a_scene_past_one_instance_buffer_draws_whole`

### `DEFAULT_BUFFER_CAPACITY`

`src/compositor/state.rs`

- **Value:** `1024`
- **Unit:** count (instances, starting capacity)
- **Bounds:** the same first size for compositors made by `Compositor::from_device` and
  `CompositorState::new`; a second copy of the builder's literal
- **Derived from:** any value works: `InstanceBuffer::upload`, `upload_delta` and
  `AppendWriter::write` grow the quad and text buffers within the frame (audit: harmless)
- **Past it:** the buffer grows to twice the need in the same frame, past what one device buffer
  holds into further buffers, and everything draws
- **Tested by:** `upload_overflow_grows_and_uploads_full_data`,
  `upload_delta_overflow_is_the_regression_path`,
  `text_past_the_starting_buffer_all_draws_on_the_first_frame`,
  `instances_past_one_buffer_continue_in_the_next`, `a_scene_past_one_instance_buffer_draws_whole`

### `DEFAULT_SOLID_REGION_CAPACITY`

`src/compositor/resources.rs`

- **Value:** `64`
- **Unit:** count (instances, starting capacity)
- **Bounds:** first size of the instance buffer holding reduced-transparency backdrop fallbacks
- **Derived from:** any value works: the buffer is written through `InstanceBuffer::upload_delta`,
  which grows it within the frame (audit: harmless)
- **Past it:** the 65th solid region grows the buffer to twice the need in the same frame; every
  region draws
- **Tested by:** `upload_delta_overflow_is_the_regression_path`

### `COALESCE_GAP_THRESHOLD`

`src/compositor/resources.rs`

- **Value:** `4`
- **Unit:** count (unchanged instances between two dirty ranges)
- **Bounds:** largest run of unchanged instances a delta upload rewrites to merge two dirty ranges
  into one `write_buffer`
- **Derived from:** any value draws the same frame; the doc's costs (a write call ~0.5–1 µs, an
  instance ~0.05 µs) put break-even at 10–20 instances, above 4 (audit: harmless)
- **Past it:** dirty ranges five or more unchanged instances apart go up as separate writes
- **Tested by:** `dirty_ranges_does_not_coalesce_large_gaps`

### `DELTA_UPLOAD_MAX_INSTANCES`

`src/compositor/state.rs`

- **Value:** `8_192`
- **Unit:** count (68-byte `CompactInstance` rows per flat-path upload)
- **Bounds:** largest compact-instance batch that runs byte-level delta comparison and mirrors the
  previous frame on the flat render path
- **Derived from:** measurement on Apple M4: `upload_delta` reads/writes 4× the buffer (compare +
  write + previous-frame clone, 27.2 MB at 100k quads ≈ 1.5 ms) whereas a direct `upload` writes
  once; 8,192 instances (557 KiB) stays above UI frame sizes while bypassing delta overhead on
  particle/plot workloads; any value draws the same frame
- **Past it:** the flat path uploads the contiguous buffer directly via `InstanceBuffer::upload`,
  clearing `previous` so a later smaller frame cleanly re-seeds delta tracking; nothing drawn changes
- **Tested by:** `compact_and_upload_past_delta_limit_uploads_in_full_and_recovers`

### `AUTO_DAMAGE_MAX_QUADS`

`src/compositor/render/damage_eval.rs`

- **Value:** `8_192`
- **Unit:** count (quads per unclipped flat frame)
- **Bounds:** largest quad count on the unclipped flat path that runs automatic per-item damage
  hashing and paint-order diffing when no explicit damage is given
- **Derived from:** measurement on Apple M4: per-quad hashing + diffing costs ~40 ns/quad (4.0 ms at
  100k quads, ~0.33 ms at 8,192 quads) while the flat path submits the full instance buffer to the
  vertex shader regardless of scissor; any value draws the same frame
- **Past it:** automatic damage tracking short-circuits to a full-viewport redraw and resets
  previous-frame history so dropping back below the limit cleanly re-enables diffing; caller-supplied
  explicit damage still passes through, and nothing drawn changes
- **Tested by:** `compute_simple_frame_damage_past_auto_limit_forces_full_redraw_and_recovers`

## Layer and target pools

### `TARGETS_PER_FILTER`

`src/compositor/clipped/filter_layer.rs`

- **Value:** `3`
- **Unit:** count (scratch targets one filter layer holds at once)
- **Bounds:** targets the layer-filter pool hands out between two `release_active` calls: one layer
- **Derived from:** the widest chain step, a drop shadow's composite-under, reads two targets and
  writes a third; a pass cannot sample its own target, and each layer releases before acquiring
- **Past it:** unreachable: a layer asks for one target (a fade) or three; a refusal would fail the
  frame (`RenderFailed`), and a frame holds any number of layers
- **Tested by:** `eight_filter_layers_all_draw_on_the_first_frame`,
  `layers_whose_chain_changes_every_frame_all_draw_every_frame`

### `TARGETS_PER_VIEW_MASK`

`src/compositor/clipped/filter_layer.rs`

- **Value:** `1`
- **Unit:** count (scratch targets one view-masked layer holds at once from `view_mask_pool`)
- **Bounds:** targets `view_mask_pool` hands out between two `release_active` calls: one offscreen
  mask RTT
- **Derived from:** a `View::mask` layer renders its mask subtree into one element-sized offscreen
  RTT and feeds that texture view into `TextureMaskPipeline` (which blurs and composites using
  `layer_filter_pool`'s targets); each masked layer releases the previous target before acquiring
- **Past it:** unreachable: each view-masked layer asks for one target; a refusal would fail the
  frame (`RenderFailed`), and a frame holds any number of view-masked layers
- **Tested by:** `multiple_view_masked_layers_in_one_frame`

### `CACHED_LAYER_SCREENS`

`src/compositor/compositor.rs`

- **Value:** `4`
- **Unit:** screens of texels (physical window width × height)
- **Bounds:** texels the `LayerFilterCache` holds across frames
- **Derived from:** a screen of layers and their blur reach, a screen-sized layer on each side of a
  transition, and layers reaching past the window (doc comment; audit: reasoned)
- **Past it:** a miss evicts unpinned layers, oldest first; once layers drawn this frame or last
  fill it, new ones render each frame uncached; a layer alone past it is cut to what shows
- **Tested by:** `layers_past_the_budget_keep_what_fits_cached`,
  `a_layer_past_the_budget_is_cut_to_what_shows_and_cached`,
  `a_working_set_past_the_budget_keeps_a_stable_cached_subset`

### `IDLE_SCRATCH_SCREENS`

`src/compositor/compositor.rs`

- **Value:** `1`
- **Unit:** screens of texels (physical window width × height)
- **Bounds:** texels of idle scratch a frame did not use that the layer-filter, isolation scratch,
  isolation sum and alpha-mask pools each keep for reuse (`IdleLimit::Texels`)
- **Derived from:** idle scratch saves only an allocation, and `end_frame` never drops a target the
  frame used, so a layer, morph sum or mask drawn every frame keeps its own targets however many
  there are (audit: reasoned)
- **Past it:** at the end of a frame, unused idle targets past one screen are dropped, least
  recently released first; a later layer, sum or mask of a dropped size allocates anew. Nothing
  drawn changes
- **Tested by:** `a_texel_limit_drops_the_least_recently_released_unused_first`,
  `the_targets_a_frame_used_are_kept_past_any_limit`,
  `alpha_masks_keep_a_frames_pairs_and_let_go_of_unused_ones`

### `IDLE_SCROLL_CACHE_SCREENS`

`src/compositor/compositor.rs`

- **Value:** `3`
- **Unit:** screens of texels (physical window width × height)
- **Bounds:** total texels of recently unmounted cached scroll-container RTTs that
  `ContentLayerCache::retain_drawn_with_grace` keeps warm across workspace/panel switches
- **Derived from:** a single full-viewport scrolled container with `DEFAULT_OVERSCAN_FACTOR = 0.5`
  spans `2×` viewport height plus 64 px bucket rounding (just over two screens of texels), so three
  screens of headroom guarantees at least one outgoing full-screen scroll container stays warm for
  immediate tab switches before `IDLE_SCROLL_CACHE_FRAMES` evicts it
- **Past it:** undrawn entries are evicted least-recently-drawn first until inactive texels fit
  within the budget; active containers drawn on the current frame are never evicted
- **Tested by:** `retain_drawn_with_grace_keeps_recent_entries_and_evicts_past_texels_and_age`,
  `removing_last_cached_container_empties_cache`

### `IDLE_SCROLL_CACHE_FRAMES`

`src/compositor/compositor.rs`

- **Value:** `300`
- **Unit:** frames
- **Bounds:** maximum frames an unmounted cached scroll-container RTT remains in the grace cache
  when below `IDLE_SCROLL_CACHE_SCREENS`
- **Derived from:** ~2.5 s at 120 Hz / 5 s at 60 Hz — long enough for rapid tab/workspace switches
  to hit warm RTTs while ensuring truly removed views release their GPU textures deterministically
- **Past it:** the undrawn entry and its `Arc<ViewTreeTarget>` are dropped at frame end and
  address-keyed blit bind groups are cleared; if the container later returns it renders afresh
- **Tested by:** `retain_drawn_with_grace_keeps_recent_entries_and_evicts_past_texels_and_age`,
  `removing_last_cached_container_empties_cache`

### `IDLE_BLUR_POOL_FRAMES`

`src/compositor/compositor.rs`

- **Value:** `300`
- **Unit:** frames
- **Bounds:** consecutive render calls with zero backdrop-blur regions after which the lazily
  allocated `RegionBlurPool` drops its GPU texture arrays
- **Derived from:** matches `IDLE_SCROLL_CACHE_FRAMES` (~2.5 s at 120 Hz / 5 s at 60 Hz), keeping
  rapid modal open/close transitions warm while releasing 80–224 MiB of half-res blur arrays once
  a blurred overlay has been dismissed
- **Past it:** `RegionBlurPool` and its blur bind-group caches are dropped and lazily recreated on
  the next frame that blurs a backdrop region; nothing drawn changes
- **Tested by:** `idle_region_blur_pool_releases_after_idle_blur_pool_frames`

### `IDLE_AUX_TARGET_FRAMES`

`src/compositor/compositor.rs`

- **Value:** `300`
- **Unit:** frames
- **Bounds:** consecutive render calls without vibrant text or clip-shape stencil masks after which
  their lazily allocated full-viewport auxiliary targets (`text.vibrant_backdrop` and
  `clip_stencil_buffer`) are dropped
- **Derived from:** matches `IDLE_BLUR_POOL_FRAMES` (~2.5 s at 120 Hz / 5 s at 60 Hz), keeping
  intermittent vibrant-text or stencil-clip toggles warm while reclaiming full-viewport VRAM once
  those effects leave the scene
- **Past it:** `text.vibrant_backdrop` (and its cached bind group) and `clip_stencil_buffer` are
  dropped and lazily reallocated on the next frame that draws vibrant text or stencil clips;
  nothing drawn changes
- **Tested by:** `idle_aux_targets_release_after_idle_aux_target_frames`

### `TARGETS_PER_SUM`

`src/compositor/clipped/isolated_layer.rs`

- **Value:** `1`
- **Unit:** count (targets one morph sum holds at once from each isolation pool)
- **Bounds:** targets each isolation pool (the render-format scratch, the half-float sums) hands
  out between two `release_active` calls: one sum
- **Derived from:** a sum flattens each layer into its scratch and adds it into its accumulation,
  sampling the one while writing the other, so a sum needs one of each; they come from separate
  pools because the accumulation is half floats; each sum releases the previous one's before
  acquiring
- **Past it:** unreachable: a sum asks each pool for one target at most (a single layer takes no
  accumulation); a refusal would fail the frame (`RenderFailed`), and a frame holds any number of
  morphs
- **Tested by:** `every_morph_fragment_draws_however_many_morphs`,
  `an_isolated_sum_of_one_content_is_that_content`

### `TRANSFORMED_TREE_SCREENS`

`src/compositor/transformed_tree.rs`

- **Value:** `4`
- **Unit:** screens of texels (physical window width × height)
- **Bounds:** texels the images of one frame's transformed trees take together; they stay alive
  until the main pass samples them, so they cannot share targets as filter layers do. The pool
  keeps as much again of released images for the next frame
- **Derived from:** any value draws every tree, since past it a tree draws primitive by primitive;
  four holds a cross-fade between two window-sized trees with a window-sized sheet fading over
  each, at the layer cache's budget (audit: reasoned)
- **Past it:** the tree draws primitive by primitive (`Degraded::TransformedTree`): its opacity
  applies to each primitive, so translucent content shows through itself, and its text rasterizes
  at the scaled size. Its transition, morphs and overlays draw, which an image leaves out. A tree
  with a side past the device's longest texture draws the same way, whatever the budget
- **Tested by:** `a_transformed_tree_past_the_image_budget_draws_primitive_by_primitive`,
  `twelve_small_transformed_trees_all_draw_as_images`,
  `a_transformed_tree_wider_than_the_device_draws_primitive_by_primitive`

### `MAX_IDLE_FRAMES`

`src/compositor/resources.rs`

- **Value:** `4`
- **Unit:** frames (`ViewTreeTargetPool::end_frame` calls)
- **Bounds:** how long an idle target in a `ViewTreeTargetPool` (transformed trees, filter scratch,
  isolation, alpha masks) waits unused before its texture is dropped
- **Derived from:** any value draws the same frame: past it a texture is freed and the next request
  for its size allocates one, so the value trades held memory against reallocation (audit: harmless)
- **Past it:** a target idle for four frames is dropped at the next `end_frame`; reuse restarts its
  age
- **Tested by:** `idle_targets_expire_after_unused_frames`

### `MIN_POOLED_TARGET_SIZE`

`src/compositor/resources.rs`

- **Value:** `64`
- **Unit:** texels (target side)
- **Bounds:** the smallest side `AlphaMaskTargets` allocates
- **Derived from:** any value draws the same frame: the pool rounds sides up to a power of two and
  samples only the content's corner (`texture_dims_for`) (audit: harmless)
- **Past it:** below it, a side is raised to 64 before power-of-two rounding, which stops at the
  device's longest texture side
- **Tested by:** `pooled_target_size_has_a_minimum`, `alpha_mask_rounding_stays_within_the_device`

### `AlphaMaskTargets::texture_dims_for::LARGE_BUCKET`

`src/compositor/resources.rs`

- **Value:** `256`
- **Unit:** texels (target side / bucket step)
- **Bounds:** the power-of-two ceiling and linear bucket step `AlphaMaskTargets::texture_dims_for`
  uses above 256 px
- **Derived from:** any value draws the same frame: power-of-two rounding up to 256 px keeps small
  masks pooled while 256 px steps above it avoid wasting power-of-two VRAM on large masks (e.g.
  1050×1250 rounds to 1280×1280 instead of 2048×2048); callers sample only the content corner
  through `texture_dims_for` (audit: harmless)
- **Past it:** above 256 px, each side rounds up to the next multiple of 256 px, clamped to the
  device's longest texture side (and left unshrunk if already past it for the device to refuse)
- **Tested by:** `alpha_mask_rounding_stays_within_the_device`

## Scroll content cache

### `DEFAULT_OVERSCAN_FACTOR`

`src/compositor/content_layer.rs`

- **Value:** `0.5`
- **Unit:** viewports (per side of a scrolled axis)
- **Bounds:** how far a cached scroll container's texture reaches past its visible window, clamped
  to the content that exists
- **Derived from:** half a viewport on each side (540–720 logical px on 1080p–1440p logical desktop
  viewports) absorbs a `MAX_MOMENTUM_VELOCITY` fling (~600 px) inside the cached RTT with zero
  mid-scroll re-render, while bounding worst-case single-axis height to `2×` the viewport (saving
  33% scroll RTT VRAM on 4K/5K HiDPI displays)
- **Past it:** scrolling past the coverage re-renders the container. The texture, up to twice
  the container per scrolled axis, is fitted to the device's `max_texture_dimension_2d`
  (`content_layer::fit_to_device`): the overscan shrinks first, and a container longer than the
  device allows renders only what shows of it, re-rendered every frame
- **Tested by:** `overscan_clamps_to_content_edges`, `invalid_when_scroll_past_overscan`,
  `a_scroll_cache_past_the_device_side_draws_and_serves_scrolling`,
  `a_scroller_longer_than_the_device_side_draws_what_shows`

## Backdrop blur

### `DEFAULT_MAX_REGIONS`

`src/compositor/region_blur_pool.rs`

- **Value:** `8`
- **Unit:** count (backdrop regions blurred per frame, per stratum on the clipped path)
- **Bounds:** the default region budget: blur-pool layers, each a whole-scene slot, and material
  uniform slots (`backdrop_region_capacity` takes the smaller)
- **Derived from:** half-resolution `Rgba16Float` blur pool memory budget — each layer holds array
  A with mips (`4/3×`) plus array B (`1×`), totaling `~38.7 MiB` at 4K (`~9.7 MiB` at 1080p); 8
  layers cap default pool VRAM at `~310 MiB` at 4K (`~77 MiB` at 1080p)
- **Past it:** the ninth region keeps its shape, border and lighting but loses its blur
  (`Dropped::BackdropBlur`, warned once per overflow); `max_backdrop_regions()` raises it
- **Tested by:** `budget_backdrop_regions_clamps_over_budget_scene`,
  `over_budget_backdrop_regions_still_render_a_frame`,
  `clipped_path_over_budget_trims_regions_not_the_frame`

### `MAX_REGIONS_LIMIT`

`src/compositor/region_blur_pool.rs`

- **Value:** `16`
- **Unit:** count (backdrop regions blurred per frame)
- **Bounds:** the most regions any caller may configure, through `clamp_max_regions`
- **Derived from:** twice `DEFAULT_MAX_REGIONS` (`~620 MiB` half-res 4K `Rgba16Float` pool VRAM
  ceiling) and `16 × 256 B = 4 KiB` of dynamic `MaterialUniforms` slots (within WebGPU's `16 KiB`
  minimum `maxUniformBufferBindingSize` floor)
- **Past it:** a larger request is clamped to 16 silently (`round_capacity_to_bucket` buckets at
  `4`, `DEFAULT_MAX_REGIONS`, and `MAX_REGIONS_LIMIT`)
- **Tested by:** `builder_max_backdrop_regions_clamped_max`,
  `state_set_max_backdrop_regions_clamps_to_supported_range`,
  `runtime_setter_clamps_instead_of_panicking`

### `MIN_ATLAS_SIZE`

`src/compositor/builder.rs`

- **Value:** `256`
- **Unit:** texels (atlas side)
- **Bounds:** the smallest initial or maximum glyph and SDF atlas side `CompositorBuilder` accepts
- **Derived from:** smallest power-of-two texture (`64 KiB` in `R8Unorm`, `256 KiB` in `Rgba8Unorm`)
  that fits at least two 48 px heading glyphs at 2× HiDPI (~98 px padded each) on one shelf or a
  single 128–254 px hero glyph without overflowing on the first miss
- **Past it:** below it, a requested side is raised to 256 silently
- **Tested by:** `builder_glyph_atlas_size_clamped_min`, `builder_glyph_atlas_max_size_clamped_min`,
  `builder_sdf_atlas_max_size_clamped_min`

## Profiling

### `MAX_PENDING_FRAMES`

`src/compositor/gpu_timestamps.rs`

- **Value:** `4`
- **Unit:** frames (profiler frames awaiting readback)
- **Bounds:** ring-buffer slots of `wgpu::QuerySet` + resolve/readback buffers awaiting readback
- **Derived from:** only timings depend on it; 4 covers double/triple-buffered presentation plus one
  in-flight async readback frame without stalling or affecting rendering (audit: harmless)
- **Past it:** if all 4 slots are busy when `begin_frame` runs, that frame skips GPU timing while
  already-pending slots finish readback
- **Tested by:** `max_pending_frames_and_queries_per_frame_stay_within_wgpu_limits`

### `MAX_QUERIES_PER_FRAME`

`src/compositor/gpu_timestamps.rs`

- **Value:** `256`
- **Unit:** timestamp query slots (2 per timed render pass = 128 passes/frame)
- **Bounds:** per-slot slice of the shared `wgpu::QuerySet` (`4 * 256 = 1024` total queries, 8 KiB
  resolve buffer, 2 KiB per readback buffer)
- **Derived from:** `wgpu::QUERY_SET_MAX_QUERIES` (`4096`) and Apple Metal's hardware limit on
  simultaneous `MTLCounterSampleBuffer` allocations (sharing 1 `QuerySet` across all 4 ring slots
  uses 1 hardware buffer per device while covering 128 render passes/frame) (audit: harmless)
- **Past it:** passes beyond the 128th in a single frame run normally with `timestamp_writes: None`
- **Tested by:** `max_pending_frames_and_queries_per_frame_stay_within_wgpu_limits`

### `MAX_SPANS`

`src/compositor/profiler/cpu_spans.rs`

- **Value:** `32`
- **Unit:** count (CPU spans per frame)
- **Bounds:** CPU timing spans one frame's `SpanCollector` records
- **Derived from:** it bounds profiling records only, never what draws, and the `Vec` is
  preallocated to it so `record` never allocates (audit: harmless)
- **Past it:** the 33rd span in a frame is dropped silently and missing from its `FrameProfile`
- **Tested by:** `capacity_limit`

### `DEFAULT_CAPACITY`

`src/compositor/profiler/history.rs`

- **Value:** `300`
- **Unit:** frames (profiles kept)
- **Bounds:** the window `ProfileHistory` summarizes (min, max, mean, p95, fps)
- **Derived from:** any value works: it only sets the statistics' window; "300 frames (5 seconds at
  60fps)" is 1.25 s at 240 Hz (audit: harmless)
- **Past it:** each new profile evicts the oldest; summaries cover the latest 300 frames
- **Tested by:** `evicts_oldest_at_capacity`

## Device and surface

### `PORTABLE_TEXTURE_LIMIT`

`src/backend/mod.rs`

- **Value:** `4096`
- **Unit:** texels (side of a 2D texture)
- **Bounds:** the default maximum side of the glyph and SDF atlases, which are sized before a
  device is known
- **Derived from:** V3DV on Raspberry Pi reports `max_texture_dimension_2d` 4096, below WebGPU's
  default of 8192; `device_limits` takes texture limits from the adapter for the same reason
- **Past it:** atlases stop doubling at 4096²; a full atlas evicts what the frame does not draw, and
  skips only glyphs the frame's own cannot make room for (audit L11). A larger requested maximum is
  kept up to the device's limit, clamped with a warning
- **Tested by:** `atlases_fit_a_device_with_a_small_texture_limit`

### `MAX_FRAME_LATENCY`

`src/backend/mod.rs`

- **Value:** `2`
- **Unit:** frames (display refreshes between acquiring a surface texture and presenting it)
- **Bounds:** frames a window or canvas surface queues ahead of the display
  (`desired_maximum_frame_latency`, native `Renderer` and web)
- **Derived from:** wgpu's documented default (`Surface::get_default_config`): 1 fits CPU and GPU
  work into one refresh with no overlap, 2 gives each a full refresh; each frame more adds latency
- **Past it:** Vulkan and Metal size the swapchain at latency + 1, so acquiring past it waits for
  the display to free a texture; wgpu clamps the hint per backend and OpenGL ignores it
- **Tested by:** `max_frame_latency_enables_cpu_gpu_overlap`

## Uniform alignment

### `UNIFORM_ALIGNMENT`

`src/backend/pipelines/material.rs`

- **Value:** `256`
- **Unit:** bytes (alignment)
- **Bounds:** the stride between backdrop regions' dynamic offsets in the material pipeline's
  uniform buffer
- **Derived from:** `minUniformBufferOffsetAlignment` is at most 256 on every device (WebGPU's
  default, and Vulkan's required maximum), so multiples of 256 align without querying the device
- **Past it:** nothing at runtime, since no device requires more; a stride below a device's
  alignment would fail `set_bind_group` validation
- **Tested by:** `material_uniforms_size`

### `ALIGNED_UNIFORM_SIZE`

`src/backend/pipelines/material.rs`

- **Value:** `UNIFORM_ALIGNMENT`
- **Unit:** bytes (one region's uniform slot)
- **Bounds:** the size `MaterialUniforms` may reach, and each region's slot in the dynamic uniform
  buffer (`max_regions` slots)
- **Derived from:** one alignment step holds the 240-byte `MaterialUniforms`; a larger struct needs
  the slot rounded up to the next multiple of `UNIFORM_ALIGNMENT`
- **Past it:** a struct past 256 bytes fails `material_uniforms_size`; shipped, each region's write
  would run into the next slot and the last slot's binding past the buffer's end
- **Tested by:** `material_uniforms_size`

## GPU tables

### `INITIAL_INSTANCE_CAPACITY`

`src/backend/renderer.rs`

- **Value:** `1024`
- **Unit:** count (instances per frame: quads, and glyphs per text kind)
- **Bounds:** the starting capacity of a windowed `Renderer`'s quad and text instance buffers
- **Derived from:** any value works: it is only a first size, and `InstanceBuffer::upload`,
  `upload_delta` and `AppendWriter::write` grow the quad and text buffers within the frame (audit:
  harmless)
- **Past it:** the buffer grows to twice the need in the same frame, past what one device buffer
  holds into further buffers, and everything draws
- **Tested by:** `a_scene_past_one_instance_buffer_draws_whole`

### `GlyphStyleBuffer::INITIAL_CAPACITY`

`src/backend/glyph_style_buffer.rs`

- **Value:** `64`
- **Unit:** count (96-byte `GlyphStyle` rows)
- **Bounds:** the starting size of the per-frame table of distinct appearances of outlined and
  distance-field text
- **Derived from:** any value works: `sync` replaces the buffer with one of twice the row count
  before it uploads, in the same frame, and each pass makes its bind group over the buffer of
  the moment; the table is emptied every frame
- **Past it:** a 65th distinct appearance replaces the buffer once, and the capacity is kept. A
  pass recorded before that goes on reading the buffer it was recorded against, which holds
  every row its glyphs name. The table grows to what one storage binding holds (1.3 million rows
  in the 128 MiB lumina asks for); a text whose appearance is past that draws its glyphs in the
  table's first appearance and counts as `Dropped::TableFull`
- **Tested by:** `the_table_grows_within_a_frame_and_uploads_only_what_is_new`,
  `a_full_table_gives_new_appearances_the_first_row_and_counts_them`

### `StyleBuffer::INITIAL_CAPACITY`

`src/backend/style_buffer.rs`

- **Value:** `64`
- **Unit:** count (160-byte `InstanceStyle` rows)
- **Bounds:** the starting size of the per-frame table of distinct quad appearances
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  in the same frame, and the caller rebuilds the bind group; the table is cleared every frame
- **Past it:** a 65th distinct appearance reallocates the buffer once and rebuilds a bind group,
  and the capacity is kept. The table grows to what one storage binding holds (a million rows in
  the 128 MiB lumina asks for); a quad whose appearance is past that is not drawn and counts as
  `Dropped::TableFull`, keeping its place so the draw ranges hold
- **Tested by:** `flat_quad_edge_cases_render_correctly`,
  `a_full_table_drops_new_appearances_and_keeps_their_place`,
  `quads_past_a_full_table_are_dropped_and_reported`

### `MaterialCache::INITIAL_CAPACITY`

`src/backend/materials.rs`

- **Value:** `64`
- **Unit:** count (rows: 656-byte `QuadMaterial`s, and 48-byte `ShadowInstance`s)
- **Bounds:** the starting size of the material table and of the box-shadow table beside it
- **Derived from:** any value works: `sync` reallocates either table at twice its rows before it
  uploads, in the same frame, and reports `Reallocated` so `sync_tables` rebuilds the SDF bind group
- **Past it:** a 65th material or shadow reallocates once; nothing is dropped. A material lives
  while render calls draw it or while pinned, so the table holds one call's materials plus the
  pinned ones. It grows to what one storage binding holds (204 thousand materials, 2.8 million
  shadows in 128 MiB); a new material past that gets `NO_ROW`, and its quad counts as
  `Dropped::TableFull`
- **Tested by:** `animated_materials_keep_the_table_at_one_calls_rows`,
  `materials_past_what_the_device_binds_have_no_row`,
  `quads_past_a_full_table_are_dropped_and_reported`

### `GradientBuffer::INITIAL_CAPACITY`

`src/backend/gradients.rs`

- **Value:** `32`
- **Unit:** count (64-byte gradient records)
- **Bounds:** the starting size of the gradient record table
- **Derived from:** any value works: `sync` reallocates at twice the record count before it uploads,
  in the same frame, and `sync_tables` rebuilds the SDF bind group on `Reallocated`
- **Past it:** a 33rd record reallocates once and every gradient draws. Records are interned, and a
  gradient lives while render calls register it or draw a material that reads it, or while pinned
  through `GradientBuffer::add`, so an animated gradient frees the last frame's record for this
  frame's. The table grows to what one storage binding holds (two million records in 128 MiB); a
  new gradient past that gets `NO_ROW`, as does a material reading it, and its quad counts as
  `Dropped::TableFull`
- **Tested by:** `gradient_tables_and_brightness_parity`,
  `gradients_live_while_registered_read_or_pinned`,
  `gradients_past_what_the_device_binds_have_no_row`

### `GradientBuffer::INITIAL_STOP_CAPACITY`

`src/backend/gradients.rs`

- **Value:** `2 * Self::INITIAL_CAPACITY`
- **Unit:** count (32-byte gradient stops)
- **Bounds:** the starting size of the table holding every gradient's stops
- **Derived from:** any value works: `sync` reallocates at twice the stop count before it uploads, in
  the same frame, and reports `Reallocated` so the bind group is rebuilt; two stops for each starting
  record is the fewest a blend has.
- **Past it:** a 65th stop reallocates once and every gradient draws. A gradient holds any number of
  stops; there is no cap per gradient. Identical stops share one run, laid out from the live
  gradients, so the table holds their stops; it grows to what one storage binding holds (four
  million stops in 128 MiB), and a gradient whose stops are past that gets `NO_ROW` and its quad
  counts as `Dropped::TableFull`
- **Tested by:** `gradient_tables_and_brightness_parity`,
  `a_gradient_keeps_its_stops_as_the_stop_table_is_laid_out_again`,
  `quads_past_a_full_table_are_dropped_and_reported`

### `PolygonBuffer::INITIAL_CAPACITY`

`src/backend/polygon_buffer.rs`

- **Value:** `64`
- **Unit:** count (48-byte `PolygonRecord` rows)
- **Bounds:** the starting size of the table that polygon, polyline, line and arc shapes index into
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  in the same frame, and `sync_tables` rebuilds both bind groups that read it
- **Past it:** a 65th row reallocates once and every shape draws. Identical rows share one, and a
  row lives while render calls register or draw it, or while pinned through `PolygonBuffer::add`, so
  the table holds one render call's rows plus the pinned ones. It grows to what one storage binding
  holds (2.8 million rows in 128 MiB); a new shape past that gets `NO_ROW`, and its quad is not
  drawn and counts as `Dropped::TableFull`
- **Tested by:** `a_frame_of_more_polygons_than_the_tables_first_size_draws_every_one`,
  `a_full_table_has_no_row_for_new_content_until_one_is_freed`,
  `quads_past_a_full_table_are_dropped_and_reported`

### `PolygonBuffer::INITIAL_VERTEX_CAPACITY`

`src/backend/polygon_buffer.rs`

- **Value:** `8 * Self::INITIAL_CAPACITY`
- **Unit:** count (16-byte `[f32; 4]` vertex entries)
- **Bounds:** the starting size of the flat vertex storage table holding polygon vertices and
  polyline points
- **Derived from:** any value works: `sync` reallocates at twice the vertex count before it uploads,
  in the same frame, and reports `Reallocated` so both bind groups are rebuilt; 8 vertices per
  initial record (8 KiB total) holds an octagon, arrow, or callout per starting record without
  reallocating on the first frame
- **Past it:** a 513th vertex reallocates once and every shape draws. A polygon or polyline holds
  any number of vertices; there is no fixed per-shape vertex cap. Identical vertex lists share one
  run, laid out from the live shapes, so the table holds their vertices; it grows to what one
  storage binding holds (8.3 million vertices in 128 MiB), and a shape whose vertices are past that
  gets `NO_ROW` and its quad counts as `Dropped::TableFull`
- **Tested by:** `a_frame_past_the_vertex_tables_first_size_draws_every_shape`,
  `quads_past_a_full_table_are_dropped_and_reported`

## Blur, bloom and dither

### `KAWASE_MAX_ITERATIONS`

`src/backend/pipelines/blur_plan.rs`

- **Value:** `8`
- **Unit:** count (blur passes)
- **Bounds:** Kawase passes one backdrop blur runs before the planner hands it to DualFilter
- **Derived from:** any value keeps σ exact, since past it the plan escalates to DualFilter at the
  asked σ; eight passes reach σ ≈ 11.7 slot texels, √(0.8 × 172), at physical px × capture scale
- **Past it:** a larger σ renders with DualFilter instead (logged at debug); with no DualFilter
  pipeline, Kawase runs eight passes, short of σ (`Degraded::BlurReach`)
- **Tested by:** `kawase_escalates_past_eight_iterations`

### `DUAL_FILTER_MAX_LEVELS`

`src/backend/pipelines/blur_plan.rs`

- **Value:** `super::dual_filter::MAX_MIP_LEVELS as u32`
- **Unit:** count (pyramid levels)
- **Bounds:** the deepest DualFilter chain the planner asks for
- **Derived from:** the pipeline's depth, `dual_filter::MAX_MIP_LEVELS`, which
  `encode_blur_isolated` clamps a plan to: the planner never asks for a chain it cannot build
- **Past it:** a σ beyond six levels at unit offset (≈ 37.7 slot texels) draws at that σ: the plan
  clamps there and the frame reports `Degraded::BlurReach`
- **Tested by:** `dual_filter_plan_lands_on_the_requested_variance_and_clamps`,
  `a_blur_past_the_chains_reach_is_reported_approximated`

### `MAX_MIP_LEVELS`

`src/backend/pipelines/dual_filter.rs`

- **Value:** `6`
- **Unit:** count (pyramid levels)
- **Bounds:** the mip chain one DualFilter region builds, and so the largest σ DualFilter reaches
- **Derived from:** its reach by the planner's variance model: σ ≈ 37.7 slot texels (√(0.98 × 1451))
  at unit offset, never stretched, since wider taps "skip source texels and the blur turns blocky"
- **Past it:** `encode_blur_isolated` clamps deeper plans to six levels, and a σ past the reach
  draws at ≈ 37.7 slot texels (`Degraded::BlurReach`)
- **Tested by:** `dual_filter_plan_lands_on_the_requested_variance_and_clamps`,
  `a_blur_past_the_chains_reach_is_reported_approximated`

### `MAX_PROGRESSIVE_LEVELS`

`src/backend/pipelines/mip_pyramid.rs`

- **Value:** `9`
- **Unit:** count (mip levels)
- **Bounds:** the progressive-blur pyramid's depth (`0..9`, max LOD `8`), and so the largest σ a
  blur ramp reaches
- **Derived from:** under the calibrated variance model
  `σ(l) = sqrt(0.984 · (7 · 4^l / 12 − 1/4))`, level 7 reaches `97.0` physical px (short of
  `MAX_PROGRESSIVE_SIGMA = 64.0` at 2×/3× HiDPI), whereas level 8 (`9` levels) reaches `194.0`
  physical px, covering `MAX_PROGRESSIVE_SIGMA` up to `3×` display scale (`192.0` physical px)
- **Past it:** the resolve clamps its level of detail to `max_lod` (`8` on textures ≥ 256 px,
  smaller on smaller layers), so a σ beyond ≈ 194 physical px draws at ≈ 194
- **Tested by:** `pyramid_levels_caps_at_max_progressive_levels_and_covers_3x_sigma`

### `MIN_MIP_EXTENT`

`src/backend/pipelines/bloom.rs`

- **Value:** `8`
- **Unit:** texels (shorter side of a bloom mip)
- **Bounds:** how far the bloom chain halves: its depth is `ilog2(shorter side) − 3`, capped at
  `max_mip_levels`
- **Derived from:** the chain stops where a mip "is a handful of texels whose blur adds radius but
  no shape"; at the default `max_mip_levels` of 5 it binds only below a 256-px shorter side
- **Past it:** a scene under 16 px on its shorter side gets no bloom (`encode_bloom` returns
  `None`); one under 256 px gets a shallower chain, so its bloom spreads less, silently
- **Tested by:** `depth_grows_with_the_viewport_and_caps_at_max`,
  `the_deepest_mip_stays_at_least_the_minimum_extent`

### `BLUE_NOISE_SIZE`

`src/backend/blue_noise.rs`

- **Value:** `64`
- **Unit:** texels (side of the square dither tile)
- **Bounds:** the blue-noise texture's side, and so the period at which the dither repeats
- **Derived from:** the precomputed `BLUE_NOISE_DATA`: 4096 bytes, 64², checked by
  `blue_noise_data_size`; `sample_blue_noise` in `material.wgsl` repeats it as `/ 64.0`
- **Past it:** nothing is capped: the repeat sampler tiles the texture over any surface. Another
  value without a regenerated table fails the upload, which expects side² bytes
- **Tested by:** `blue_noise_data_size`

## Render targets

### `BUCKET_SIZE`

`src/backend/render_targets.rs`

- **Value:** `64`
- **Unit:** physical px (rounding step of a target's side)
- **Bounds:** the step `RegionBlurPool` rounds its blur arrays' sides up to; no bucket passes the
  device's longest texture side. The scene targets are not bucketed: a capture larger than its
  frame is drawn stretched over it, which moves every edge off the pixel grid
- **Derived from:** any value works: it trades up to 63 unused px per axis of each array against
  how often a window drag allocates a new one; the blur pool's placement reads the bucketed slot
  size (`RegionBlurPool::size` into `SlotPlacement`), so its frames draw the same at any value
- **Past it:** a resize within one 64-px step keeps the arrays; crossing a step allocates them at
  the next bucket and frees the old; a bucket that would pass the device's side stops at it
- **Tested by:** `round_to_bucket_rounds_up`, `a_bucket_stops_at_the_device_side`,
  `a_resize_within_a_bucket_keeps_the_arrays`,
  `a_resize_across_a_bucket_replaces_the_arrays_at_the_new_bucket`

## Images

### `RASTER_DECODE_FLOOR`

`src/backend/raster_decode.rs`

- **Value:** `256`
- **Unit:** physical px (longest edge of a decode)
- **Bounds:** the smallest size a raster image decodes to; the sizes above it double up to the
  device's `max_texture_dimension_2d`, and a draw takes the first at or above what its box needs
- **Derived from:** a 256×256 `Rgba8Unorm` texture with mips costs `256² × 4 × 4/3 = 341 KiB` and
  serves every thumbnail/avatar from 1 px to 128 logical px at 2× via hardware trilinear mips
  without re-decoding on small layout resizes, keeping the doubling ladder to five rungs up to 4K
  (`256, 512, 1024, 2048, 4096`)
- **Past it:** below the floor, a decode is 256 px whatever its box, and its mip chain keeps it from
  aliasing. A box needing more than the device's side decodes at that side, and the frame reports
  `Degraded::Image`
- **Tested by:** `ladder_step_climbs_with_the_box`, `the_ladder_tops_out_at_the_devices_side`,
  `an_image_view_past_the_device_side_draws_at_the_devices_side`

### `BOX_AVERAGE_RATIO`

`src/backend/raster_decode.rs`

- **Value:** `1.5`
- **Unit:** ratio (source longest edge ÷ decode step)
- **Bounds:** the downscale ratio at which `downscale_to_step` switches from Lanczos3 to a box
  average
- **Derived from:** below 1.5 the box spans one or two source pixels and aliases; above it Lanczos3
  costs 4–28× the box average for a shrinking gain, measured in `benches/raster_image.rs`
- **Past it:** at 1.5 or more the decode is box-averaged (`image::imageops::thumbnail`); below
  it, resampled with Lanczos3
- **Tested by:** `downscale_switches_between_lanczos_and_box_at_box_average_ratio`

### `MAX_DECODE_WORKERS`

`src/backend/raster_decode.rs`

- **Value:** `4`
- **Unit:** count (threads)
- **Bounds:** image decode worker threads: one fewer than the host's cores, clamped to 1–4
- **Derived from:** any value of 1 or more decodes every image: jobs wait on an unbounded channel,
  so it sets how many decode at once, never which
- **Past it:** a fifth concurrent decode waits for a free worker; its view draws without the image
  until the decode lands and wakes the host
- **Tested by:** `decode_worker_count_clamps_and_pool_drains_past_max_workers`

### `MAX_ANIMATED_FRAMES`

`src/backend/textures/animated.rs`

- **Value:** `512`
- **Unit:** count (frames per decoded animated image)
- **Bounds:** maximum frames decoded from an untrusted GIF, APNG, or animated WebP container
- **Derived from:** 512 frames covers 51 seconds at 10 FPS or 21 seconds at 24 FPS for UI
  reactions/stickers/clips while bounding decode CPU time and preventing multi-thousand-frame
  container bombs from exhausting host memory
- **Past it:** decoding stops cleanly at frame 512 with a warning log and plays the decoded prefix
- **Tested by:** `animated_gif_truncates_past_max_animated_frames_and_byte_budget`

### `MAX_ANIMATED_DECODED_BYTES`

`src/backend/textures/animated.rs`

- **Value:** `64 * 1024 * 1024`
- **Unit:** bytes (uncompressed RGBA8 frame pixels per decoded animated image)
- **Bounds:** maximum CPU pixel buffer memory decoded for a single animated image (matches
  `RASTER_CACHE_DEFAULT_BUDGET`)
- **Derived from:** equals the 64 MiB default `raster_cache` byte budget so one untrusted
  high-resolution animated image cannot exceed the entire raster cache budget on decode; frame 0
  always decodes so the image still renders
- **Past it:** decoding stops cleanly at the last frame that fits within 64 MiB with a warning log
- **Tested by:** `animated_gif_truncates_past_max_animated_frames_and_byte_budget`

### `MAX_ANIMATED_TICK_DT`

`src/backend/textures/animated.rs`

- **Value:** `Duration::from_secs(1)`
- **Unit:** duration (seconds per automatic resolve tick)
- **Bounds:** maximum wall-clock elapsed delta applied in one `TextureManager::tick_animated_textures`
  step
- **Derived from:** bounds the step after OS sleep or background tab suspension so finite
  animations (`Once`, `OnceAndHold`, `Repeat`) do not silently finish offscreen during a multi-minute
  suspend while still covering any normal multi-frame hitch under 1 second
- **Past it:** any elapsed interval longer than 1 second clamps to 1 second for that tick
- **Tested by:** `animated_tick_dt_clamps_past_max_animated_tick_dt`

### `MAX_SDF_WORKERS`

`src/text/sdf_generator.rs`

- **Value:** `16`
- **Unit:** count (threads)
- **Bounds:** dedicated rayon pool worker threads (`lumina-sdf-glyph-{i}`) for batched MTSDF glyph
  generation: disabled (`None`) on 1-core hosts, otherwise `available_parallelism - 1` clamped at
  16
- **Derived from:** `benches/sdf_glyph.rs` shows MTSDF generation is ALU-bound (~1.2 ms/glyph
  Latin, ~2.4–3.2 ms/glyph CJK) and scales across cores up to desktop/workstation widths while
  bounding thread count on 64/128-core hosts; rayon's indexed `par_iter().collect()` preserves
  exact input order regardless of thread count
- **Past it:** batches with more than 16 glyphs work-steal across the 16 pool threads in exact
  collection order; nothing drawn or packed changes
- **Tested by:** `sdf_worker_count_clamps_to_max_and_disables_pool_on_single_core`

### `SVG_CACHE_DEFAULT_BUDGET`

`src/backend/textures.rs`

- **Value:** `16 * 1024 * 1024`
- **Unit:** bytes (GPU texture memory)
- **Bounds:** rasterized SVG textures kept resident after they stop being drawn
- **Derived from:** bytes against the case its doc names: a 96×96 icon is 36 KiB, so about 450
  stale icon sizes fit, while a resize drag's one texture per size over a large SVG is trimmed
- **Past it:** after each resolve pass, entries not requested in it are evicted LRU-first until
  their bytes fit, and re-rasterize when asked for again; entries in use are never evicted and
  never count against it
- **Tested by:** `svg_cache_evicts_stale_lru_within_budget`,
  `svg_cache_keeps_stale_entries_however_much_is_in_use` (at test budgets)

### `SVG_ATLAS_MAX_SIDE`

`src/backend/textures.rs`

- **Value:** `1024`
- **Unit:** texels (atlas side)
- **Bounds:** the side length of the shared RGBA8 SVG icon atlas (4 MiB at 1024², clamped to the
  device's max texture side)
- **Derived from:** 4 MiB fits 600+ 36×36 HiDPI UI icons with 1px gutters in one texture while
  staying well inside `SVG_CACHE_DEFAULT_BUDGET` (16 MiB) and every device's texture limit
- **Past it:** once the atlas shelves are full, subsequent icons fall back to standalone
  `load_svg_cached` textures without dropping any icon
- **Tested by:** `svg_atlas_packs_shelves_and_returns_none_when_full`

### `SVG_ATLAS_MAX_ICON_SIDE`

`src/backend/textures.rs`

- **Value:** `128`
- **Unit:** physical pixels (longest SVG side)
- **Bounds:** the largest SVG side eligible for packing into the shared icon atlas
- **Derived from:** covers UI icons up to 64×64 logical pixels at 2× HiDPI while preventing large
  illustrations from consuming whole atlas shelves
- **Past it:** SVGs larger than 128 physical pixels on either side bypass the atlas and allocate a
  standalone texture managed by `svg_cache`
- **Tested by:** `svg_atlas_rejects_slot_larger_than_atlas`

### `RASTER_CACHE_DEFAULT_BUDGET`

`src/backend/textures.rs`

- **Value:** `64 * 1024 * 1024`
- **Unit:** bytes (GPU texture memory, mip chains included)
- **Bounds:** decoded raster images kept resident after they stop being drawn
- **Derived from:** bytes for "a few no-longer-displayed photos": a 4:3 photo at the ladder's
  2048-px step is 16 MiB with its mips, so four stay
- **Past it:** after each resolve pass, stale entries are evicted LRU-first until their bytes fit;
  a photo shown again re-decodes on a worker. Entries in use are never evicted and never count
  against it
- **Tested by:** `raster_cache_evicts_stale_lru_within_budget`,
  `raster_cache_keeps_stale_entries_however_much_is_in_use` (at test budgets)

## Frame scene and cursor

### `OVERLAY_Z_STEP`

`src/backend/frame_scene.rs`

- **Value:** `1000.0`
- **Unit:** z units
- **Bounds:** the z band each overlay owns on the flat path: overlay `i`'s backdrop draws at
  `1000 × (i + 1)`, its content from one above
- **Derived from:** exact sum of the pre-overlay z bands — main content `[0, 500)`, two transition
  screens `[500, 900)` (`SCREEN_TRANSITION_Z = 500`, `2 × SCREEN_TRANSITION_LAYER_SPAN = 400`),
  and shared-element morphs `[900, 1000)` (`SHARED_ELEMENT_Z + SHARED_ELEMENT_BAND_SPAN = 1000`),
  giving each overlay an equal 1000-unit band above `[0, 1000)`
- **Past it:** base content at z ≥ 1000 sorts among overlay 0 on the flat path. On the clipped path
  overlays are routed by explicit phase tag, so base quads and text stay in the main phase
- **Tested by:** `text_only_overlay_and_high_z_main_text_both_draw`

### `OVERLAY_MIN_OPACITY`

`src/backend/frame_scene.rs`

- **Value:** `0.001`
- **Unit:** opacity (fraction)
- **Bounds:** the opacity below which an overlay is skipped for the frame
- **Derived from:** skipping changes no pixel by more than 0.001 × |src − dst|: a quarter of an
  8-bit level blending in gamma, but up to 3 levels near black in linear light (sRGB slope 12.92)
- **Past it:** an overlay posed under 0.001 opacity is neither walked nor drawn that frame: no
  backdrop, quads, text or cursor
- **Tested by:** `draws_threshold_respects_overlay_min_opacity`

### `SmoothedCursor::MAX_STEP`

`src/backend/cursors.rs`

- **Value:** `0.1`
- **Unit:** seconds
- **Bounds:** the time step one frame advances the cursor-smoothing spring
- **Derived from:** above the longest ordinary frame (50 ms at the 20 fps floor springs are tested
  to), so normal frames are never clamped; `Spring::update` is exact over any step, so it is no
  stability bound
- **Past it:** a frame longer than 0.1 s advances the spring by 0.1 s, so after a stall the
  highlight glides the rest of the way over the next frames instead of jumping
- **Tested by:** `smoothed_cursor_clamps_hitched_frames`

## API

### `DEFAULT_MAX_MIP_LEVELS`

`src/api/bloom.rs`

- **Value:** `5`
- **Unit:** count (bloom mip levels)
- **Bounds:** depth of the bloom blur chain when `BloomConfig::max_mip_levels` is left at default
- **Derived from:** any value is safe: `chain_depth` also stops before a mip drops under 8 px, and the
  mips' area sums to under a third of the scene's at any depth. The value sets the glow's reach.
- **Past it:** scenes whose shorter side is 256 px or more stop at five halvings, so the glow's reach
  is fixed in physical px: half as many logical px at 2× as at 1×. No warning; callers raise it.
- **Tested by:** `depth_grows_with_the_viewport_and_caps_at_max`

### `MAX_PROGRESSIVE_SIGMA`

`src/api/filter.rs`

- **Value:** `64.0`
- **Unit:** logical px (Gaussian σ)
- **Bounds:** σ of `Filter::ProgressiveBlur` at the ramp's blurred end
- **Derived from:** the pyramid's reach: its top level, 7, blurs to σ ≈ √(0.984·(7·4⁷/12 − ¼)) ≈ 97
  physical px, which holds 64 logical px at device scales up to ≈ 1.5 but not above (audit L30).
- **Past it:** `Filter::progressive_blur` clamps σ to 64 silently. The variant's fields are public: a
  directly built one skips the clamp, its padding grows 3σ a side, and its blur stops at the top level.
- **Tested by:** `progressive_blur_sigma_is_clamped`

### `MAX_MASK_BLUR_RADIUS`

`src/api/mask.rs`

- **Value:** `64.0`
- **Unit:** logical px (Gaussian blur radius, σ = radius / 2)
- **Bounds:** blur radius of `TextureMaskConfig::blur` and `ViewMaskConfig::blur` applied to a mask
  before compositing
- **Derived from:** bounds the separable Gaussian blur kernel (`3 * σ * scale`) on mask scratch targets
  so a single large mask blur cannot stall the GPU pass while covering soft UI vignettes and glow
  falloffs
- **Past it:** `TextureMaskConfig::blur`, `ViewMaskConfig::blur`, and their
  `effective_blur_radius` helpers clamp radii above `64.0` to `64.0` (and negative or non-finite
  radii to `0.0`) silently
- **Tested by:** `texture_mask_blur_radius_clamps_to_max_mask_blur_radius`,
  `view_mask_config_defaults_builders_and_blur_clamping`

### `MAX_STENCIL_MASK_DEPTH`

`src/api/mask.rs`

- **Value:** `u8::MAX`
- **Unit:** count (nested `Style::clip_shape` levels in one clip stack)
- **Bounds:** maximum stencil-clip nesting depth written into the `Stencil8` attachment (`1..=255`,
  reserving `0` for cleared pixels outside the clip)
- **Derived from:** `wgpu::TextureFormat::Stencil8` stores an 8-bit unsigned integer (`0..=255`)
  with `0` reserved for cleared exterior pixels; each nested `clip_shape` increments matching pixels
  by `1` via `StencilOperation::IncrementClamp`, making `255` (`u8::MAX`) the exact hardware ceiling
- **Past it:** any `clip_shape` nested past depth `255` is dropped from the stencil stack — content
  still draws clipped to the first `255` ancestor shapes without wrapping or panicking, and the
  frame counts the excess in `Dropped::StencilMaskDepth`
- **Tested by:** `stencil_mask_depth_overflow_drops_excess_and_preserves_content`

### `POLYLINE_MITER_LIMIT`

`src/api/shape.rs`

- **Value:** `4.0`
- **Unit:** ratio (outer miter length ÷ half stroke width)
- **Bounds:** the sharpest corner angle `Shape::Polyline` (`Shape::polyline`) renders with a miter
  join before falling back to a flat bevel in `sd_polyline_join`
- **Derived from:** SVG 1.1, HTML Canvas 2D, and CSS `stroke-miterlimit` standard default `4.0`
  (bevels bends with interior angle below `2 * asin(1 / 4) ≈ 28.96°`)
- **Past it:** an outer miter past `4.0 × half_width` falls back to a flat bevel join (`JoinStyle::Bevel`)
- **Tested by:** `polyline_miter_limit_falls_back_to_bevel_on_acute_hairpin`

### `PATH_MAX_SEGMENTS`

`src/math/path.rs`

- **Value:** `512`
- **Unit:** count (lowered line or quadratic Bézier segments per `VectorPath`)
- **Bounds:** total lowered segments stored in `polygon_vertices` (`2 × 512 × 16 B = 16 KiB` per
  path) and evaluated per fragment in `sd_vector_path_buf`
- **Derived from:** analytical per-fragment evaluation loop ceiling: caps single-path storage at
  `16 KiB` and keeps worst-case shader work bounded well below GPU watchdog timeouts on complex
  inputs while accommodating UI icons, logos, connectors, charts, and `clip-path: path(...)`
- **Past it:** `lower_commands` returns `Err(PathMathError::TooManySegments { segments, max })`
  (surfaced as `PathError::TooManySegments`) rather than truncating or stalling the GPU
- **Tested by:** `path_segment_budget_rejects_past_max`

### `PATH_MAX_CUBIC_SUBDIVISIONS`

`src/math/path.rs`

- **Value:** `16`
- **Unit:** count (uniform quadratic sub-segments per cubic Bézier)
- **Bounds:** maximum number of quadratic Bézier pieces emitted when lowering a single cubic Bézier
  in `lower_cubic_to_quads`
- **Derived from:** uniform cubic-to-quadratic error scales as `1 / n³`; `16³ = 4096` reduces a
  worst-case `0.8`-unit third derivative below `PATH_CURVE_TOLERANCE` (`2e-4` normalized units)
  while preventing pathological cusp coordinates from exhausting `PATH_MAX_SEGMENTS` in one cubic
- **Past it:** `lower_cubic_to_quads` clamps the subdivision count to `16` and emits `16` quadratic
  segments
- **Tested by:** `cubic_subdivision_caps_at_max_cubic_subdivisions`

### `CALLOUT_POSITION_MAX`

`src/api/shape.rs`

- **Value:** `0.9`
- **Unit:** fraction of the pointer's edge
- **Bounds:** how far along its edge a callout's pointer may sit
- **Derived from:** symmetric mirror of `CALLOUT_POSITION_MIN` (`1.0 - 0.1 = 0.9`), enforcing a
  10% margin from each end of the edge so even a zero-radius minimum-width (`2 px`) callout
  pointer never collapses the adjacent straight body segment to zero length
- **Past it:** a position above `min(0.9, 1 − reach)` clamps there silently; when the corner plus half
  the pointer passes half the edge, the clamp range is empty and the pointer centres at 0.5.
- **Tested by:** `test_callout_position_clamping`

### `MAX_FLUSH_WAVES`

`src/api/state/node.rs`

- **Value:** `100`
- **Unit:** count (flush waves per `flush()`)
- **Bounds:** waves of effect re-runs one reactive flush processes
- **Derived from:** convergence: a convergent cascade of depth n settles in n waves, so only cascades
  over 100 effects deep in series reach it; the doc cites Preact and Vue capping the same loop at 100.
- **Past it:** debug builds panic ("reactive flush aborted after 100 waves"); release builds stop
  flushing and keep the effects marked and queued, so the next transaction's flush runs them.
- **Tested by:** `oscillating_effect_pair_hits_wave_backstop`

### `MAX_RIPPLES_PER_VIEW`

`src/ripple.rs`

- **Value:** `3`
- **Unit:** count (ripples per view)
- **Bounds:** concurrent ink ripples on one view
- **Derived from:** the three `vec4<f32>` ripple slots (`ripple_0`–`ripple_2`, 48 B) packed in the
  fixed-size `QuadMaterial` GPU record; at a 0.57 s ripple lifetime (60% of 0.45 s expand + 0.3 s
  fade), 3 slots sustain `3 / 0.57 ≈ 5.2` taps/s without growing every material row by 16 bytes
- **Past it:** a fourth ripple while three live removes the oldest at once, mid-fade: a visible snap
  when taps come under ~0.19 s apart (a tap's ripple lives ~0.57 s: 60% of 0.45 s, then 0.3 s fade).
- **Tested by:** `view_ripples_eviction`

## Text

### `MAX_STYLISTIC_SET`

`src/api/text_content.rs`

- **Value:** `20`
- **Unit:** count (OpenType stylistic sets)
- **Bounds:** the set number `FontFeatures::stylistic_set` turns into an `ssNN` feature tag
- **Derived from:** OpenType registers stylistic sets `ss01` through `ss20`; there is no `ss21`.
- **Past it:** `stylistic_set(25)` enables `ss20`, and `stylistic_set(0)` enables `ss01`, silently.
- **Tested by:** `font_features_stylistic_set_clamped`

### `GlyphAtlas::DEFAULT_MAX_SIZE`

`src/text/atlas.rs`

- **Value:** `crate::backend::PORTABLE_TEXTURE_LIMIT`
- **Unit:** texels (atlas side per array layer)
- **Bounds:** how far page 0 of the R8 glyph atlas grows by doubling before spilling to additional
  `texture_2d_array` layers: 4096², 16 MiB per page
- **Derived from:** `PORTABLE_TEXTURE_LIMIT`, 4096: V3DV on Raspberry Pi caps 2D textures there, below
  WebGPU's default 8192. `GlyphAtlas::new` also clamps to the device's own limit, with a warning.
- **Past it:** page 0 stops growing; cold shelves (`>= HOT_SHELF_GRACE_FRAMES` frames idle) are
  reclaimed on existing pages first, then a new `max_size²` array layer is allocated up to
  `GlyphAtlas::DEFAULT_MAX_PAGES`, and once all pages are full the least recently used unpinned
  shelves across all pages are evicted. Only when the glyphs one frame draws fill every page — or a
  glyph alone is larger than `max_size` — is a glyph skipped, counted as `Dropped::Glyph` every
  frame it is missing (audit L11). A skipped glyph is rasterized once: the atlas remembers its size
  while frames keep asking for it, and it is rasterized again only in a frame that has room for it.
  No glyph's raster is larger than `MAX_RASTER_PX_PER_EM`, so one is larger than a page only where
  the atlas was made or clamped smaller than its default.
- **Tested by:** `atlases_fit_a_device_with_a_small_texture_limit`, `extent_clamps_to_the_device_limit`,
  `growth_doubles_up_to_the_max`, `the_previous_frames_glyphs_make_room_for_this_frames`,
  `still_text_draws_as_itself_while_the_atlas_evicts`, `glyphs_past_the_atlas_are_reported_dropped`,
  `a_glyph_the_atlas_has_no_room_for_is_rasterized_once`,
  `a_glyph_larger_than_the_atlas_is_rasterized_once`,
  `a_refused_glyph_draws_in_the_frame_that_has_room_for_it`

### `GlyphAtlas::DEFAULT_MAX_PAGES`

`src/text/atlas.rs`

- **Value:** `4`
- **Unit:** `texture_2d_array` layers (pages)
- **Bounds:** maximum number of `GlyphAtlas::DEFAULT_MAX_SIZE`² R8 pages held by the monochrome glyph
  atlas: 4 × 4096² × 1 B = 64 MiB worst-case VRAM (starting at 1 page and spilling only on demand)
- **Derived from:** WebGPU's minimum `maxTextureArrayLayers` (256) allows hundreds of layers, so the
  ceiling is set by VRAM budget: a multi-script CJK + Latin + multi-weight UI burst can outgrow one
  16 MiB 4096² page within a single frame, whereas 4 pages (64 MiB) covers 4× the glyph area while
  staying well within integrated/mobile GPU budgets. `GlyphAtlas::with_max_pages` also clamps to the
  device's `max_texture_array_layers` (at least 1).
- **Past it:** no further array layers are allocated; the packer falls back to global LRU eviction
  across all pages, and glyphs that still cannot fit alongside current-frame glyphs are skipped and
  counted as `Dropped::Glyph`.
- **Tested by:** `default_max_pages_bounds_raster_atlas_memory`,
  `multi_page_plain_text_matches_single_page_in_one_draw_call`,
  `multi_page_styled_text_matches_single_page`,
  `multi_page_vibrant_text_matches_single_page`,
  `page_cap_degradation_reports_dropped_glyph_without_panicking`,
  `shared_gpu_resources_shares_multi_page_atlas_across_sibling_compositors`

### `HOT_SHELF_GRACE_FRAMES`

`src/text/shelf_packer.rs`

- **Value:** `4`
- **Unit:** rendered frames
- **Bounds:** minimum idle age (in frames) a shelf must reach before `PagedShelfPacker` will reclaim
  it in preference to spilling a new array page when page budget remains
- **Derived from:** triple-buffered / swapchain-in-flight frame pipelines plus one frame of transient
  view-switching overlap (3 frames in flight + 1 frame margin = 4 frames). Shelves touched within the
  last 4 frames represent active working-set text (e.g. scrolling lists or alternating tabs) that
  would immediately re-rasterize if evicted; shelves older than 4 frames are genuinely cold and
  reclaiming them first avoids allocating spill pages for one-off spikes.
- **Past it:** shelves aged `>= 4` frames are reclaimed on existing pages before allocating a spill
  page; shelves aged `< 4` frames trigger a spill page when `page_count < max_pages`, and still yield
  to global LRU eviction (age `>= 1`) once `page_count == max_pages`.
- **Tested by:** `hot_shelf_grace_protects_recent_shelves_and_reclaims_cold_before_spilling`,
  `global_lru_evicts_across_pages_at_page_cap_and_refuses_when_all_pinned`

### `IDLE_ATLAS_PAGE_FRAMES`

`src/text/shelf_packer.rs`

- **Value:** `300`
- **Unit:** rendered frames
- **Bounds:** consecutive frames a trailing spill page (`page > 0`) must go completely untouched
  before `PagedShelfPacker::end_frame` drops it and `compact` shrinks the GPU `texture_2d_array`
- **Derived from:** 5 seconds at 60 Hz (`5 s × 60 fps = 300 frames`), matching the hysteresis window
  used for transient UI bursts (opening a dense CJK document, emoji picker, or large-type modal and
  closing it) without thrashing GPU texture reallocations during brief tab switches. Page 0 stays
  permanently resident.
- **Past it:** trailing spill pages (`page > 0`) whose `frame - last_used >= 300` are popped at
  `end_frame()`, bumping the packer's `generation` so `TextInstanceCache` invalidates cleanly, and
  `compact(&queue)` copies remaining live layers into a smaller `texture_2d_array` so VRAM returns to
  the OS/driver. Non-trailing idle pages stay allocated until higher pages also become idle so live
  page indices never shift mid-session.
- **Tested by:** `idle_spill_pages_release_after_grace_and_keep_pins_them`,
  `idle_spill_page_compacts_gpu_texture_and_preserves_page_zero`

### `MAX_RASTER_PX_PER_EM`

`src/text/raster_placement.rs`

- **Value:** `512.0`
- **Unit:** device pixels per em (the size a glyph's raster is filled at)
- **Bounds:** the largest raster a glyph is given in the R8 glyph atlas. A glyph drawn larger shares
  the raster of this size, in no subpixel bin, whatever its size and place between pixels
- **Derived from:** the atlas, one texture of at most 4096² texels that every raster glyph a frame
  draws has to fit together. Measured with lumina's packer on an empty atlas, Inter, one frame:
  the 92 printable ASCII glyphs of one weight that have texels all fit at 512, in 44% of the atlas
  (they fit up to 544, lose one at 560 and two at 640). The value was chosen among 256, 384, 512,
  640 and 1024 as the largest of them that keeps a weight of ASCII whole, so that text up to it is
  drawn texel for pixel; a smaller one softens text that draws whole at its own size
- **Past it:** the glyph is drawn from its raster at 512, stretched by its size over 512: in its own
  place, size and shape, each edge that many pixels wide, counted as `Degraded::Glyph` every frame
  it is drawn. A stretched raster is hinted and dilated as a glyph of 512 is, so every size shares
  it on a Mac too; its dilation is enlarged with it, under a third of an edge's width. A raster the
  atlas still has no room for (the frame's glyphs at 512 fill it) is skipped as
  `GlyphAtlas::DEFAULT_MAX_SIZE` says. Scalable text is drawn from distance fields and has no such
  size
- **Tested by:** `a_weight_of_ascii_fits_the_atlas_at_the_largest_raster_and_draws_at_any_size_past_it`,
  `a_glyph_past_the_largest_raster_is_drawn_at_its_own_size_from_that_raster`,
  `a_larger_glyph_is_drawn_from_the_largest_raster_stretched`,
  `every_size_and_place_past_the_limit_shares_one_raster`,
  `a_stretched_glyph_the_atlas_has_no_room_for_is_left_out`,
  `a_stretched_glyphs_raster_is_dilated_as_a_glyph_of_its_own_size_is`,
  `the_largest_raster_is_measured_in_device_pixels`,
  `text_past_the_largest_raster_keeps_every_glyph_and_is_reported_approximated`,
  `text_past_the_largest_raster_draws_on_every_raster_path`,
  `a_letter_past_the_largest_raster_is_that_raster_enlarged`

### `MAX_PEN_PX`

`src/text/raster_placement.rs`

- **Value:** `2_147_483_648.0`
- **Unit:** device pixels from the render target's origin, along each axis (where a raster glyph's
  pen is placed)
- **Bounds:** how far from its target's origin a raster glyph's pen is put on the pixel grid
- **Derived from:** `PhysicalGlyph`, which keeps a placed glyph's pixel coordinate in an `i32` and
  steps one pixel past it when binning the pen's fraction: 2³¹ is the farthest pen that does not
  overflow that arithmetic, which panics in a build that checks overflow and wraps to the far side
  otherwise
- **Past it:** the pen is held at the limit, so the glyph is drawn 2³¹ pixels out rather than
  where it was put. No frame shows the difference that is not already counted: a target's side is
  a texture's, tens of thousands of pixels at most, so a glyph held here reaches one of its pixels
  only if it is itself billions of pixels across, and a glyph that size is past
  `MAX_RASTER_PX_PER_EM`, drawn stretched and counted as `Degraded::Glyph`. Scalable text places
  its glyphs in `f32` and has no such limit
- **Tested by:** `a_pen_past_its_reach_is_held_at_it`,
  `a_glyph_is_put_on_the_grid_with_rounded_baseline`,
  `text_placed_past_its_pens_reach_leaves_the_frame_whole`,
  `text_at_a_size_past_any_surface_draws_a_frame`

### `SdfAtlas::DEFAULT_MAX_SIZE`

`src/text/sdf_atlas.rs`

- **Value:** `crate::backend::PORTABLE_TEXTURE_LIMIT`
- **Unit:** texels (atlas side per array layer)
- **Bounds:** how far page 0 of the RGBA8 SDF glyph atlas grows by doubling before spilling: 4096²,
  64 MiB per page
- **Derived from:** `PORTABLE_TEXTURE_LIMIT`, 4096: V3DV on Raspberry Pi caps 2D textures there, below
  WebGPU's default 8192. `SdfAtlas::new` also clamps to the device's own limit, with a warning.
- **Past it:** as `GlyphAtlas::DEFAULT_MAX_SIZE`: both atlases page and evict through
  `PagedShelfPacker`. Only when the glyphs one frame draws fill every page is a glyph skipped,
  counted as `Dropped::Glyph` every frame it is missing (audit L11), its distance field generated
  once.
- **Tested by:** `atlases_fit_a_device_with_a_small_texture_limit`, `extent_clamps_to_the_device_limit`,
  `growth_doubles_up_to_the_max`, `a_full_square_evicts_a_shelf_only_last_frame_used`,
  `a_shelf_the_frame_uses_is_never_evicted`,
  `a_distance_field_the_atlas_has_no_room_for_is_generated_once`

### `SdfAtlas::DEFAULT_MAX_PAGES`

`src/text/sdf_atlas.rs`

- **Value:** `2`
- **Unit:** `texture_2d_array` layers (pages)
- **Bounds:** maximum number of `SdfAtlas::DEFAULT_MAX_SIZE`² RGBA8 MTSDF pages: 2 × 4096² × 4 B =
  128 MiB worst-case VRAM (starting at 1 page and spilling only on demand)
- **Derived from:** RGBA8 MTSDF pages cost 4 bytes per texel (64 MiB at 4096²), 4× the R8 raster
  atlas, and scalable SDF glyphs are size-independent (one glyph entry serves every font size and
  zoom level). Capping at 2 pages (128 MiB) doubles worst-case scalable glyph capacity for dense
  multi-script scenes while bounding VRAM on 4–8 GiB GPUs. Clamped to `max_texture_array_layers`.
- **Past it:** no further array layers are allocated; the packer falls back to global LRU eviction
  across both pages and reports unplaceable glyphs via `Dropped::Glyph`.
- **Tested by:** `default_max_pages_bounds_sdf_atlas_memory`,
  `multi_page_sdf_text_matches_single_page`

### `ColorGlyphAtlas::DEFAULT_MAX_SIZE`

`src/text/color_atlas.rs`

- **Value:** `2048`
- **Unit:** texels (atlas side per array layer)
- **Bounds:** how far page 0 of the `Rgba8UnormSrgb` color glyph atlas grows by doubling before
  spilling: 2048², 16 MiB per page
- **Derived from:** matching the R8 mask atlas's 16 MiB per-page ceiling (`4096² × 1 B`) at 4 bytes
  per texel (`2048² × 4 B = 16 MiB`), well within `PORTABLE_TEXTURE_LIMIT` (4096).
  `ColorGlyphAtlas::new` also clamps to the device's 2D texture limit with a warning, and allocates
  no GPU texture until the first color glyph is inserted.
- **Past it:** page 0 stops growing; cold shelves are reclaimed first, then additional 2048² layers
  are allocated up to `ColorGlyphAtlas::DEFAULT_MAX_PAGES`, and at the page cap global LRU eviction
  applies through `PagedShelfPacker`. Only when a single frame's color glyphs fill every page or a
  glyph alone exceeds 2048² is the glyph skipped and counted as `Dropped::Glyph`, and remembered in
  the refusal set so it is not re-rasterized until a frame has room.
- **Tested by:** `color_atlas_constants_match_budget`, `extent_clamps_to_the_device_limit`,
  `growth_doubles_up_to_the_max`, `a_full_square_evicts_a_shelf_only_last_frame_used`,
  `a_shelf_the_frame_uses_is_never_evicted`

### `ColorGlyphAtlas::DEFAULT_MAX_PAGES`

`src/text/color_atlas.rs`

- **Value:** `4`
- **Unit:** `texture_2d_array` layers (pages)
- **Bounds:** maximum number of `ColorGlyphAtlas::DEFAULT_MAX_SIZE`² `Rgba8UnormSrgb` pages:
  4 × 2048² × 4 B = 64 MiB worst-case VRAM (allocating 0 bytes until the first color glyph, then 1
  page growing on demand)
- **Derived from:** matching `GlyphAtlas::DEFAULT_MAX_PAGES`'s 64 MiB total VRAM ceiling at 16 MiB
  per 2048² RGBA8 page (4 × 16 MiB = 64 MiB), enough for an emoji-heavy chat or picker across
  multiple font sizes without dropping color glyphs. Clamped to `max_texture_array_layers`.
- **Past it:** no further array layers are allocated; the packer falls back to global LRU eviction
  across all pages and reports unplaceable color glyphs via `Dropped::Glyph`.
- **Tested by:** `color_atlas_constants_match_budget`,
  `multi_page_color_emoji_matches_single_page`

### `UNUSED_INSTANCE_BUDGET`

`src/text/instance_cache.rs`

- **Value:** `(SCREEN_GLYPHS * GlyphLayer::PAINT_ORDER.len() * std::mem::size_of::<StyledTextInstance>()) as u64`
- **Unit:** bytes (CPU memory: glyph instances and their cache slots)
- **Bounds:** text instance cache entries kept for runs the last frame did not draw; runs it drew
  are kept however many there are
- **Derived from:** a screen of the densest text, so a screen that leaves (a page scrolled past, a
  closed panel, the route navigated away from) draws again without regenerating:
  `SCREEN_GLYPHS` = 274 columns × 67 lines = 18,358 glyphs, a 1920 × 1080 logical viewport (4K at
  2× HiDPI or 1080p at 1×) filled with 12 px text (7 px advance, 16 px lines), at the larger cost
  per glyph: styled, an instance of 124 bytes for each of its three layers (shadow, outline ring,
  fill): 6.5 MiB
- **Past it:** at the start of each frame's text, runs the previous frame did not draw are evicted,
  least recently drawn first, until their bytes fit; an evicted run regenerates its instances
  (glyph iteration and atlas lookups) when next drawn. Nothing drawn changes
- **Tested by:** `a_frame_keeps_every_run_it_draws_however_many`,
  `runs_a_frame_did_not_draw_are_held_to_the_budget_oldest_first`,
  `a_run_within_the_budget_is_kept_however_long_it_goes_undrawn`,
  `a_table_of_600_cells_is_shaped_and_prepared_once_on_view_tree`,
  `a_table_of_600_cells_is_shaped_and_prepared_once_on_animated_view_tree`

### `UNUSED_BUFFER_BUDGET`

`src/text/renderer.rs`

- **Value:** `(SCREEN_GLYPHS * 64) as u64`
- **Unit:** bytes (CPU memory: each run's text, shaped and laid-out `parley::Layout` storage, and
  cache slot)
- **Bounds:** shaped buffers kept for runs the last frame did not shape, measure or draw; runs it
  used are kept however many there are. `TextRenderer::set_unused_buffer_budget` changes it
- **Derived from:** a screen of the densest text, as `UNUSED_INSTANCE_BUDGET`: 18,358 glyphs ×
  ~64 bytes per glyph across `parley::Layout`'s compact glyph, cluster, and line storage: ~1.1 MiB
- **Past it:** at the end of each render call (`Compositor::end_render_call`), runs the frame did not
  use are evicted, least recently used first, until their bytes fit; an evicted run is shaped
  again when next measured or drawn. Nothing drawn changes
- **Tested by:** `a_frame_keeps_every_run_it_shapes_however_many`,
  `runs_no_frame_uses_are_held_to_the_budget_oldest_first`, `a_relayout_recounts_the_bytes_of_a_run`,
  `a_run_the_last_frame_did_not_use_is_held_to_the_budget`,
  `a_table_of_600_cells_is_shaped_and_prepared_once_on_view_tree`

### `MEASURE_MEMO_SLOTS`

`src/text/renderer.rs`

- **Value:** `4`
- **Unit:** count (widths per run)
- **Bounds:** width → size results each cached run remembers
- **Derived from:** taffy's probes: it measures a leaf at min-content, max-content and its definite
  width in one layout, three widths in four slots; max-content never reaches the memo (`taffy_layout`).
- **Past it:** a fifth width replaces the oldest (FIFO); a later query at the replaced width lays the
  buffer out again (the `relayouts` stat). Results stay exact.
- **Tested by:** `measure_memo_evicts_oldest_width_first`

### `FIRST_RETRY_DELAY`

`src/text/fallback/mod.rs`

- **Value:** `Duration::from_secs(1)`
- **Unit:** seconds
- **Bounds:** wait before the first retry of a font slice or family CSS whose fetch failed transiently
  (web font fallback: no connection, a dropped body, HTTP 408, 425, 429 or 5xx); each further
  consecutive failure doubles it, up to `MAX_RETRY_DELAY`
- **Derived from:** any value keeps fallback correct: a transient failure is retried until it
  succeeds. The value trades how soon a momentary drop (a network handoff) is retried against how
  hard a server answering 429 or 503 is pressed.
- **Past it:** the resource is fetched again once the delay has passed, at the next frame start
  (`FallbackEngine::poll`); a timer wakes an idle page for it. Its codepoints draw as missing glyphs
  until a retry succeeds.
- **Tested by:** `transient_failure_waits_its_backoff_then_retries`,
  `css_network_failure_is_retried_when_due_without_a_rereport`,
  `retry_delay_doubles_from_the_first_delay_to_its_ceiling`

### `MAX_RETRY_DELAY`

`src/text/fallback/mod.rs`

- **Value:** `Duration::from_secs(30)`
- **Unit:** seconds
- **Bounds:** longest wait between retries of a font slice or family CSS that keeps failing
  transiently (web font fallback)
- **Derived from:** any value keeps fallback correct: retries never stop while failures are
  transient. The value trades recovery against load: glyphs appear at most 30 s after the network
  returns, and an outage costs two requests a minute per waiting resource.
- **Past it:** from the sixth consecutive failure (whose doubling would be 32 s) every retry waits
  30 s, for as long as the outage lasts. A refusal (any other HTTP error, such as 404, or a body that
  is no font or manifest) is never retried, and its codepoints draw as missing glyphs.
- **Tested by:** `transient_failures_back_off_to_the_ceiling_and_never_give_up`,
  `css_outage_is_retried_at_the_ceiling_for_as_long_as_it_lasts`,
  `retry_delay_doubles_from_the_first_delay_to_its_ceiling`,
  `refused_slice_is_never_fetched_again`

### `DEFAULT_GROUP_TIMEOUT_MS`

`src/text/undo.rs`

- **Value:** `500`
- **Unit:** milliseconds
- **Bounds:** the pause after which `UndoManager` closes the current undo group
- **Derived from:** any value keeps undo correct: it only sets how many edits one undo step reverts;
  callers pass their own (`with_timeout`, `set_group_timeout`, `with_undo_timeout`), and 0 disables it.
- **Past it:** an edit 500 ms or more after the previous one starts a new undo step (`check_timeout`,
  run per frame by the caller or by `execute_at`).
- **Tested by:** `test_timeout_grouping`

### `DEFAULT_MAX_HISTORY`

`src/text/undo.rs`

- **Value:** `100`
- **Unit:** count (undo steps)
- **Bounds:** undo steps `UndoManager::default()` keeps
- **Derived from:** any value is safe: it bounds the stack's memory, overflow drops only the oldest
  step, and `UndoManager::new` and `TextField::with_undo` take the caller's own.
- **Past it:** the 101st step drops the oldest (`Vec::remove(0)`), which can no longer be undone. A
  limit of 0 keeps no step: edits apply and nothing can be undone.
- **Tested by:** `test_history_limit`, `zero_history_applies_edits_and_keeps_no_steps`

## Layout and input

### `MAX_MOMENTUM_VELOCITY`

`src/layout/scroll.rs`

- **Value:** `1200.0`
- **Unit:** px/s (scroll offset)
- **Bounds:** the velocity a scroll fling or a mouse-wheel burst starts its momentum at
- **Derived from:** under `DECELERATION_NORMAL = 0.998`/ms, coasting distance to
  `VELOCITY_THRESHOLD` (`0.5 px/s`) is `v₀ / (-1000 · ln(0.998)) ≈ v₀ / 2.002`; capping `v₀` at
  `1200 px/s` bounds a single synthetic fling or clustered wheel burst to `~600 px` of coast over
  `~3.9 s` (one viewport page, matching `DEFAULT_OVERSCAN_FACTOR = 1.0`), preventing multi-thousand
  px velocity-estimator spikes on 1 ms wheel bursts
- **Past it:** a faster release starts momentum at ±1200 px/s, silently: long lists take more flicks.
  OS momentum (macOS) is not capped, nor is `set_velocity`/`set_velocity_x`.
- **Tested by:** `momentum_velocity_clamps_fast_fling_to_max`

### `IME_SURROUNDING_RADIUS`

`src/layout/view_tree_winit.rs`

- **Value:** `512`
- **Unit:** bytes (each side of the caret)
- **Bounds:** text mirrored to platform text services around the caret (web input value, Android)
- **Derived from:** a trade-off the doc states: wide enough to give autocorrect the caret's sentence,
  narrow enough that a large document is not cloned into `PlatformOutput` on every input event.
- **Past it:** text more than 512 bytes from the caret is not mirrored, so autocorrect cannot see it; a
  selection reaching past the window is clamped to the window's edge in the mirror.
- **Tested by:** `large_field_windows_around_caret`

### `FADE_OPACITY_MAX`

`src/layout/types.rs`

- **Value:** `0.999`
- **Unit:** opacity
- **Bounds:** the opacity from which a fading subtree or exit ghost renders inline, with no
  group-opacity layer
- **Derived from:** inline and group opacity then differ by at most 1 − 0.999 = 0.001 of full scale,
  under half an 8-bit step (0.5/255 ≈ 0.002); on a 10-bit surface it is about one step.
- **Past it:** a subtree at opacity 0.999 to 1 draws inline, faded per element: overlapping translucent
  children differ from true group opacity by that 0.001. Below it, it takes a layer.
- **Tested by:** `fade_opacity_max_renders_inline_while_below_captures_layer`

## Accessibility

### `MAX_CHAR_BYTES`

`src/a11y/text_runs.rs`

- **Value:** `u8::MAX as usize`
- **Unit:** bytes (UTF-8, of one published character)
- **Bounds:** how long one character of a text field's published text run is
- **Derived from:** AccessKit's format: `Node::character_lengths` holds each character's length in a
  `u8`
- **Past it:** a grapheme cluster longer than 255 bytes (a base under many combining marks) is
  published as several characters of at most 255 bytes, cut between chars, its advance shared by
  bytes; a reader steps through it in more stops than the editor's caret takes. Nothing is dropped.
- **Tested by:** `an_overlong_cluster_is_published_in_pieces`, `a_piece_never_splits_a_char`

### `MAX_RUN_CHARS`

`src/a11y/text_runs.rs`

- **Value:** `u8::MAX as usize + 1`
- **Unit:** count (characters in one published text run)
- **Bounds:** characters one AccessKit `TextRun` node holds
- **Derived from:** AccessKit's format: `Node::word_starts` holds character indices in a `u8`, so a
  run's indices reach 255
- **Past it:** a longer stretch of a row is published as several runs on the same line, linked by
  `next_on_line`; its text, caret and word starts read the same.
- **Tested by:** `a_long_row_is_published_as_runs_on_one_line`

### `FIRST_READING_TIMEOUT`

`src/platform/preferences/portal.rs`

- **Value:** `Duration::from_millis(250)`
- **Unit:** milliseconds, from the moment a renderer starts its preference watcher
- **Bounds:** how long a renderer on Linux, or `SystemPreferences::detect`, waits for the XDG
  desktop portal's first answer before it reads every display preference as its default
- **Derived from:** a measurement on a KDE Plasma 6.8.2 desktop with xdg-desktop-portal 1.22.1: a
  cold portal, started by D-Bus activation together with KDE's backend on a private bus, answered
  `ReadAll` in 89, 97 and 112 ms; one already running answers in about 2 ms. 250 ms is a little
  over twice the slowest cold start. A renderer starts the watcher before it creates its GPU device,
  which took 177 to 187 ms on the same desktop with the shader cache warm, so a portal that answers
  in time adds nothing to startup and one that hangs adds at most the rest of the 250 ms.
- **Past it:** the renderer starts with every preference at its default. The portal's answer, when
  it comes, arrives as a change: the window is woken and the next frame takes it, so the first
  frames can draw light before a dark scheme reaches them. Nothing is dropped. `detect` returns the
  defaults.
- **Tested by:** `a_reading_past_the_timeout_arrives_as_a_change`

## Shared elements and transitions

### `SCREEN_TRANSITION_LAYER_SPAN`

`src/layout/screen_transition.rs`

- **Value:** `200.0`
- **Unit:** z units
- **Bounds:** each transition screen's z band, and so a screen's internal z budget
- **Derived from:** the two screens split the band between `SCREEN_TRANSITION_Z` (500) and
  `SHARED_ELEMENT_Z` (900): (900 − 500) / 2, pinned by `clamp_bands_are_contiguous_and_below_overlays`.
- **Past it:** screen content 200 z or more above its base clamps to 0.01 below the band top: it stays
  in its own screen, but the clamped elements tie and lose their relative z order.
- **Tested by:** `high_z_back_text_stays_in_layer_both_paths`

### `SHARED_ELEMENT_BAND_SPAN`

`src/layout/shared_element.rs`

- **Value:** `100.0`
- **Unit:** z units
- **Bounds:** the shared-element morph band, `[900, 1000)`
- **Derived from:** the gap between `SHARED_ELEMENT_Z` (900, above both transition screens) and the
  first overlay band at `OVERLAY_Z_STEP` (1000, `backend/frame_scene.rs`): 1000 − 900.
- **Past it:** nothing reaches past it: each morph's content clamps below its sub-band's top, and
  morphs past the tenth (100 / `MORPH_SPAN`) share the last sub-band.
- **Tested by:** `morph_z_base_partitions_band_and_clamps_past_tenth_morph`

### `MORPH_SPAN`

`src/layout/shared_element.rs`

- **Value:** `10.0`
- **Unit:** z units
- **Bounds:** each morph's sub-band in the shared-element band: ten morphs, a third per fragment
- **Derived from:** partitioning `SHARED_ELEMENT_BAND_SPAN` (`100.0`) into `10` equal sub-bands
  gives each morph 3 equal thirds (`container`, `to`, `from` = `3.33` z units each, leaving 3
  integer internal z levels per fragment above `MORPH_Z_EPSILON = 0.01`)
- **Past it:** morphs past the tenth share the tenth sub-band, so overlapping heroes interleave by
  internal z (still drawn); a fragment's internal z past ≈ 3.33 clamps, merging its top elements.
- **Tested by:** `morph_z_base_partitions_band_and_clamps_past_tenth_morph`

## Engine and tools

### `Engine::MAX_FRAME_TIME`

`src/engine/mod.rs`

- **Value:** `Duration::from_millis(100)`
- **Unit:** milliseconds (wall time per frame)
- **Bounds:** the wall time one `Engine::update`/`update_timing` adds to the simulation, and with it
  the ticks one frame runs (24 at 240 Hz)
- **Derived from:** twice the 50 ms frame at the 20 fps floor springs are tested to
  (`spring_step_converges`), so every supported rate keeps its time with a whole frame of slack for
  jitter or a missed vsync; past 0.1 s a response no longer reads as immediate, so a longer frame is
  a stall already seen. Bounding a frame's simulated time bounds its work: a simulation slower than
  real time settles at a fixed frame time instead of lengthening every frame. Replaces a cap of four
  ticks, 16.7 ms at 240 Hz, which slowed every animation below 60 Hz (audit L20).
- **Past it:** the frame simulates 100 ms and drops the rest; animations resume from 100 ms past
  where the stall caught them, behind wall-clock time by the excess (logged at debug).
- **Tested by:** `frames_up_to_the_cap_keep_all_their_time`,
  `jittered_60hz_frames_keep_all_their_time`, `a_frame_past_the_cap_keeps_only_the_cap`

### `SHADER_TIME_PERIOD`

`src/backend/pipelines/mod.rs`

- **Value:** `4096.0`
- **Unit:** seconds
- **Bounds:** the frame time shaders read (`SdfFrameUniforms::time`, the material displacement's
  time), which starts again at 0 every period; frame time itself is `f64` on the CPU
- **Derived from:** `f32`'s step at `t` seconds is 2^(⌊log₂ t⌋ − 23); below 4096 s it is at most
  2⁻¹² s (0.24 ms), a seventeenth of a 240 Hz frame, where one period longer (8192 s) doubles it.
  The restart then comes about once an hour, as Godot's shader `TIME` does (3600 s).
- **Past it:** the shader clock restarts at 0, so time-driven shader effects (animated lighting,
  surface waves, displacement ripple, heat haze and swirl) jump once every 68 minutes. Continuous
  animations and everything else on the CPU keep `f64` time and never jump.
- **Tested by:** `shader_time_steps_by_the_frame_after_a_week`,
  `shader_time_starts_again_each_period`

### `HIDDEN_PROBE_INTERVAL`

`src/engine/pacer.rs`

- **Value:** `Duration::from_secs(1)`
- **Unit:** seconds
- **Bounds:** time between probe frames while a window is hidden by inference (a failed acquire)
- **Derived from:** the reveal latency it bounds is paid only when a reveal brings no window event
  (focus, input and `Occluded(false)` reveal at once); each probe costs one surface acquire.
- **Past it:** a hidden window renders one probe frame a second; one revealed without an event shows
  its stale frame for up to a second before a probe succeeds and rendering resumes.
- **Tested by:** `failed_acquire_enters_inferred_hidden_with_probe_cadence`,
  `failed_probe_rearms_successful_probe_reveals`

### `MAX_FRAMES`

`src/continuity.rs`

- **Value:** `600`
- **Unit:** frames (presented)
- **Bounds:** frames a `ContinuityRecorder` keeps for one interaction
- **Derived from:** any value works: recording stops at the cap and the report says so (`truncated`,
  printed "(truncated)"); 600 is 10 s at 60 Hz.
- **Past it:** frames past 600 are ignored; the report judges the first 600 and is marked truncated.
- **Tested by:** `a_recording_past_the_cap_says_so`

### `MAX_STEP`

`src/continuity.rs`

- **Value:** `4.0 * NOMINAL_DT`
- **Unit:** seconds (4/60 s ≈ 67 ms)
- **Bounds:** the longest frame step a change's speed is divided by when judging jumps
- **Derived from:** `JUMP_RATIO` (`4.0`) nominal 60 Hz frames (`66.7 ms`, 15 fps floor): up to 3
  dropped frames still divide displacement by true elapsed `dt` so brief hitches do not
  false-positive, while any idle gap longer than `JUMP_RATIO × NOMINAL_DT` (where dividing by raw
  `dt` would shrink a single-frame snap below the jump ratio) clamps to `4 * NOMINAL_DT`
- **Past it:** a step longer than ≈ 67 ms counts as 67 ms, so a change ending an idle gap is judged a
  jump; smooth motion across a longer stall reads faster than it moved and can be reported too.
- **Tested by:** `a_jump_on_the_first_frame_after_idling_is_a_jump`

### `TEXT_PREVIEW_MAX_GRAPHEMES`

`src/tools/inspector.rs`

- **Value:** `80`
- **Unit:** count (grapheme clusters)
- **Bounds:** the copy of an element's text the F12 inspector's info panel shows, elision mark included
- **Derived from:** any value draws correctly: the panel's row wraps to its 320 px width, and the
  element's full text stays in the tree; the cap only keeps a long paragraph from growing the panel.
- **Past it:** the row shows the first 77 clusters and `...`, cut between clusters, never inside one.
- **Tested by:** `text_preview_keeps_text_that_fits`, `text_preview_elides_between_grapheme_clusters`

### `MAX_SPRINGS`

`src/tools/physics_recorder.rs`

- **Value:** `64`
- **Unit:** count (springs)
- **Bounds:** springs each recorded frame holds (`PhysicsFrame::springs`, a fixed array)
- **Derived from:** inline fixed-array budget on `PhysicsFrame` for zero-allocation 240 Hz
  recording — `64 × 28 B` (`SpringSnapshot`) = `1,792 B` per frame (`~4.3 MB` across `MAX_FRAMES`
  = 2400 preallocated frames); changing the array length breaks `PhysicsFrame::springs` in `0.2.x`
- **Past it:** springs past the 64th register and get an index but are never sampled, silently; an
  imported recording keeps its first 64 springs.
- **Tested by:** `physics_recorder_ignores_springs_past_max_springs`

### `MAX_FRAMES`

`src/tools/physics_recorder.rs`

- **Value:** `2400`
- **Unit:** frames (samples)
- **Bounds:** samples the recorder's preallocated ring keeps (~4.3 MB with `MAX_SPRINGS`)
- **Derived from:** any value works: the ring keeps the latest samples, so a longer session loses its
  start, not its end; 2400 is 10 s at 240 Hz and 40 s at the default 60 Hz sample rate.
- **Past it:** each new sample overwrites the oldest; nothing flags the loss beyond the first kept
  timestamp being later than 0.
- **Tested by:** `ring_buffer_wraps`, `iter_frames_chronological_after_wrap`

### `DEFAULT_HARNESS_REGIONS`

`src/testing/compositor_harness.rs`

- **Value:** `crate::compositor::MAX_REGIONS_LIMIT`
- **Unit:** count (backdrop regions)
- **Bounds:** the backdrop-region budget a `CompositorTestHarness` builds with unless told otherwise
- **Derived from:** the compositor's ceiling, `MAX_REGIONS_LIMIT` (16), so no visual test meets the
  budget by accident; tests of the budget pass their own to `with_backdrop_regions`.
- **Past it:** a harness scene's 17th region draws unblurred, warned once and counted as
  `Dropped::BackdropBlur`; the budget cannot be raised past 16 (`clamp_max_regions`).
- **Tested by:** `over_budget_backdrop_regions_still_render_a_frame`

### `TEXT_MEASUREMENT_CACHE_MAX_RETAINED_ENTRIES`

`src/layout/view_tree.rs`

- **Value:** `2_048`
- **Unit:** count (inactive cached text measurement entries)
- **Bounds:** number of unmounted keyed text-measurement entries `ViewTree::measure_text_runs`
  retains across rebuilds so workspace/tab switches avoid re-measuring unchanged labels
- **Derived from:** ~200 B per entry (~400 KB worst-case) covers the text runs of 2–3 complex
  editor workspaces while bounding heap usage regardless of how many ephemeral keys are created;
  active views in the current tree are never evicted
- **Past it:** inactive entries with the oldest `last_used_rebuild` stamp are dropped via O(N)
  selection (`select_nth_unstable_by`); a later remount re-measures normally with identical layout
- **Tested by:** `text_measurement_cache_retains_across_unmount_and_evicts_past_limit`

### `MAX_TAFFY_LENGTH_PX`

`src/layout/style_convert.rs`

- **Value:** `1.0e7`
- **Unit:** logical pixels
- **Bounds:** magnitude of any pixel length (`width`, `height`, `min`/`max`, `padding`, `margin`, `border`, `inset`, `gap`) forwarded from `Style` into Taffy layout
- **Derived from:** accommodates multi-hundred-thousand-row virtualized scroll containers (~300k rows × 32 px) while staying 31 orders of magnitude below `f32::MAX` so flex/grid sums and percentage multiplications can never overflow to `Inf`/`NaN` and trip Taffy's layout assertions
- **Past it:** finite lengths clamp to `±MAX_TAFFY_LENGTH_PX` (or `0.0..=MAX_TAFFY_LENGTH_PX` for non-negative fields like sizes, padding, borders, and gaps); non-finite (`NaN`/`Inf`) dimensions fall back to `auto` (`0.0` for scalar fields)
- **Tested by:** `replay_layout_tree_corpus`

### `MAX_TAFFY_PERCENT`

`src/layout/style_convert.rs`

- **Value:** `1.0e5`
- **Unit:** percent (`1000×`)
- **Bounds:** magnitude of any `Dimension::Percent` forwarded from `Style` into Taffy layout
- **Derived from:** paired with `MAX_TAFFY_LENGTH_PX` (`1e7 × 1e3 = 1e10 ≪ f32::MAX`) so percentage resolution in Taffy never overflows `f32` to `Inf`/`NaN`
- **Past it:** finite percentages clamp to `±MAX_TAFFY_PERCENT`; non-finite (`NaN`/`Inf`) percentages fall back to `auto`
- **Tested by:** `replay_layout_tree_corpus`

## 3D Perspective & `preserve-3d`

### `NEWELL_PAIRWISE_LIMIT`

`src/math/transform3d.rs`

- **Value:** `256`
- **Unit:** count (participating 3D plane atoms in one `TransformStyle::Preserve3d` context)
- **Bounds:** maximum atom count sorted with exact `O(N²)` Newell plane-side pairwise tests and Kahn's topological sort before switching to `O(N log N)` centroid-Z depth sorting
- **Derived from:** at `N = 256`, the worst-case pairwise check budget is `256 × 255 / 2 = 32,640` 2D AABB comparisons (~30 µs on CPU, keeping 120 Hz frame pacing budgets intact) while covering every UI card deck, cube, carousel, or layered 3D hierarchy
- **Past it:** `sort_3d_atoms` falls back to `O(N log N)` ascending `center_3d.z` (tie-broken by `dom_order`); every atom still renders in valid back-to-front centroid order
- **Tested by:** `sort_3d_atoms_above_newell_limit_uses_centroid_depth`

### `PRESERVE_3D_Z_SLOTS`

`src/layout/view_tree_scene.rs`

- **Value:** `4`
- **Unit:** count (sibling `TransformStyle::Preserve3d` contexts sharing the exact same authored `base_z`)
- **Bounds:** number of disjoint micro-z sub-bands carved inside `(base_z, base_z + 0.00045]` so sibling `preserve-3d` containers at the same `z_index` never interleave and stay strictly below `OUTLINE_Z_LIFT` (`0.001`)
- **Derived from:** the `[base_z, base_z + 0.0005)` sub-band (half of `OUTLINE_Z_LIFT = 0.001`) fits 4 slots of width `0.00010` separated by `0.00001` gaps (`0.00001 + 4 × 0.00011 = 0.00045 < 0.0005`), leaving `base_z + 0.0005` for DOM-later flat siblings
- **Past it:** a 5th+ sibling `preserve-3d` container sharing the exact same `base_z` reuses the 4th micro-z slot (`slot = 3`); all atoms still paint and DOM-later non-3D siblings still sort after them at `base_z + 0.0005`
- **Tested by:** `preserve_3d_sibling_z_slots_preserve_order_past_limit`

## Display preferences

### `MAX_TEXT_SCALE`

`src/api/preferences.rs`

- **Value:** `4.0`
- **Unit:** multiplier (ratio of scaled font size to neutral font size)
- **Bounds:** upper clamp on `SystemPreferences::text_scale`, `PreferenceOverrides::text_scale`, `TextTierStyle::scaled`, `TypeRamp::scaled`, and `TypeScale::scaled`
- **Derived from:** WCAG 2.1 SC 1.4.10 Reflow requires legibility up to 400% zoom (`4.0×`), exceeding iOS Dynamic Type AX5 (~3.1×), Android `fontScale`, and GNOME `text-scaling-factor`, while keeping the largest neutral tier (`Display` 28 px × 4.0 = 112 logical px, 336 physical px at 3× HiDPI) well within `PORTABLE_TEXTURE_LIMIT` (4096 px) so glyph rasterization never overflows the atlas
- **Past it:** finite scale factors above `4.0` clamp to `4.0` (and below `MIN_TEXT_SCALE` = `0.5` clamp to `0.5`); non-finite or non-positive values fall back to `1.0`
- **Tested by:** `text_scale_clamps_to_bounds_and_sanitizes_invalid_values`,
  `text_tier_style_and_type_scale_scaled_preserve_identity_and_sanitize`

## Desktop notifications

### `DBUS_NOTIFY_TIMEOUT`

`src/platform/notifications/linux.rs`

- **Value:** `Duration::from_secs(2)`
- **Unit:** seconds (wall-clock wait for a single D-Bus `org.freedesktop.Notifications.Notify` round-trip)
- **Bounds:** maximum time `send_notification` waits for the Linux session notification daemon before cancelling the worker and returning `NotificationError::DeliveryFailed`
- **Derived from:** matches `crates/lumina-macos-shell/src/notifications.rs`'s 2 s `UNUserNotificationCenter` delivery wait, covering cold D-Bus service activation (~50–500 ms) while bounding caller stall when no session daemon answers
- **Past it:** the caller receives `Err(NotificationError::DeliveryFailed(_))` and the cancel callback closes the worker's `async_channel`, cancelling the pending D-Bus future so the worker thread exits cleanly
- **Tested by:** `dbus_notify_timeout_cancels_worker_and_returns_delivery_failed`

### `MAX_TOAST_TAG_UTF16_UNITS`

`src/platform/notifications/windows.rs`

- **Value:** `64`
- **Unit:** UTF-16 code units (WinRT `HSTRING` length)
- **Bounds:** maximum length passed to `ToastNotification::SetTag` when mapping `Notification::identifier` to a Windows toast replacement tag
- **Derived from:** Windows 10/11 WinRT `ToastNotification.Tag` contract, which enforces a hard 64-character (UTF-16 code unit) ceiling and rejects longer tags with `E_INVALIDARG`
- **Past it:** `truncate_toast_tag` trims the identifier on a Unicode scalar boundary at or below 64 UTF-16 code units (never splitting a UTF-16 surrogate pair) so replacement delivery succeeds instead of failing WinRT validation
- **Tested by:** `truncate_toast_tag_respects_utf16_limit_and_surrogate_pairs`

## Vector PDF export

### `MAX_PDF_SVG_RASTER_DIM`

`src/pdf/geometry.rs`

- **Value:** `2048.0`
- **Unit:** pixels (maximum width or height when rasterizing an inline SVG into a PDF `/Image` XObject)
- **Bounds:** per-axis pixel dimensions passed to `resvg::tiny_skia::Pixmap::new` inside `decode_view_image`, capping a single inline SVG's temporary RGBA allocation at `2048 × 2048 × 4` = 16 MiB before RGB/SMask Flate compression
- **Derived from:** 2× print density on up to a 1024 logical-px SVG (exceeding a full US Letter / A4 page width at ~250–300 DPI) while preventing a pathological multi-thousand-pixel SVG container from causing an OOM spike during headless or WASM PDF export
- **Past it:** `clamp_pdf_svg_raster_dim` clamps either edge above `2048.0` down to `2048` px (and below `1.0` up to `2` px) so the SVG still embeds at full 2048 px detail without allocation failure
- **Tested by:** `svg_raster_dim_clamps_to_max_pdf_svg_raster_dim`
