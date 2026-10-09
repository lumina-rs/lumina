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

### `DEFAULT_BUFFER_CAPACITY`

`src/compositor/builder.rs`

- **Value:** `1024`
- **Unit:** count (instances, starting capacity)
- **Bounds:** first size of the quad and text instance buffers for a `CompositorBuilder` given no
  `buffer_capacity()`
- **Derived from:** any value works for quads: `InstanceBuffer::upload` and `upload_delta` grow the
  buffer within the frame (audit: harmless); text starts here but grows a frame late (audit L10)
- **Past it:** quads grow to twice the need in the same frame and all draw; glyphs past it are cut
  for that frame (`Dropped::TextInstance`) and the text buffers grow before the next
- **Tested by:** `upload_overflow_grows_and_uploads_full_data`,
  `upload_delta_overflow_is_the_regression_path`, `clamp_text_instances_overflow_flags_growth`,
  `text_past_the_first_frames_buffer_is_reported_dropped_once`

### `DEFAULT_BUFFER_CAPACITY`

`src/compositor/state.rs`

- **Value:** `1024`
- **Unit:** count (instances, starting capacity)
- **Bounds:** the same first size for compositors made by `Compositor::from_device` and
  `CompositorState::new`; a second copy of the builder's literal
- **Derived from:** any value works for quads: `InstanceBuffer::upload` and `upload_delta` grow the
  buffer within the frame (audit: harmless); text starts here but grows a frame late (audit L10)
- **Past it:** quads grow to twice the need in the same frame and all draw; glyphs past it are cut
  for that frame (`Dropped::TextInstance`) and the text buffers grow before the next
- **Tested by:** `upload_overflow_grows_and_uploads_full_data`,
  `upload_delta_overflow_is_the_regression_path`, `clamp_text_instances_overflow_flags_growth`

### `DEFAULT_MAX_TEXT_BUFFER_CAPACITY`

`src/compositor/state.rs`

- **Value:** `65536`
- **Unit:** count (text instances per text buffer, one capacity shared by every text lane)
- **Bounds:** how far `grow_text_buffers_if_needed` grows the text instance buffers; overridden by
  `CompositorBuilder::max_text_buffer_capacity`
- **Derived from:** none. "At 80 bytes per `TextInstance`, 65536 instances = ~5.1 MB" (audit L10;
  `TextInstance` is 112 bytes, the styled and SDF instances 192)
- **Past it:** glyphs past it in one buffer are cut off every frame and no growth is scheduled
  (`Dropped::TextInstance`)
- **Tested by:** `clamp_text_instances_at_max_does_not_flag_growth`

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

## Layer and target pools

### `TARGETS_PER_FILTER`

`src/compositor/compositor.rs`

- **Value:** `3`
- **Unit:** count (scratch targets one filter layer holds at once)
- **Bounds:** targets the layer-filter pool hands out between two `release_active` calls: one layer
- **Derived from:** the widest chain step, a drop shadow's composite-under, reads two targets and
  writes a third; a pass cannot sample its own target, and each layer releases before acquiring
- **Past it:** unreachable: a layer asks for one target (a fade) or three; a refusal would fail the
  frame (`RenderFailed`), and a frame holds any number of layers
- **Tested by:** `eight_filter_layers_all_draw_on_the_first_frame`,
  `layers_whose_chain_changes_every_frame_all_draw_every_frame`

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
- **Bounds:** texels of released scratch the layer-filter pool keeps for reuse (`IdleLimit::Texels`)
- **Derived from:** idle scratch saves only an allocation, and `release_active` never drops the set
  it just released, so a layer drawn every frame keeps its own targets (audit: reasoned)
- **Past it:** idle targets past one screen are dropped, least recently released first, never the
  set just released; a later layer of a dropped size allocates anew. Nothing drawn changes
- **Tested by:** `a_texel_limit_drops_the_least_recently_released_first`,
  `the_targets_just_released_are_kept_past_any_limit`

### `Compositor::render_clipped_quad_groups::POOL_CAPACITY`

`src/compositor/compositor.rs`

- **Value:** `24`
- **Unit:** count (isolation targets alive at once, held to frame end)
- **Bounds:** shared-element morph sums in a frame: a target per one-layer sum, two per larger sum
- **Derived from:** none. "for the ten concurrent morphs the shared-element band allows, plus
  slack" (audit L5; false: `morph_z_base` clamps the index, and morphs past ten still render)
- **Past it:** the 25th acquisition is refused and that morph fragment is not drawn
  (`Dropped::MorphFragment`); two-layer cross-fades reach it at the thirteenth morph
- **Tested by:** `morph_fragments_past_the_isolation_pool_are_reported_dropped`

### `DEFAULT_MAX_ACTIVE_TARGETS`

`src/compositor/resources.rs`

- **Value:** `4`
- **Unit:** count (transformed-tree targets alive at once, held to frame end)
- **Bounds:** transformed trees drawn in one frame, one `view_tree_targets` target each
- **Derived from:** none. "4 targets × ~2MB each = ~8MB max for typical modals" (audit L8)
- **Past it:** the fifth transformed tree in a frame is not drawn (`ResourcePoolExhausted`,
  `Dropped::TransformedTree`); `Compositor::set_max_view_tree_targets` raises it
- **Tested by:** `a_fifth_transformed_tree_is_reported_dropped`

### `MAX_IDLE_FRAMES`

`src/compositor/resources.rs`

- **Value:** `4`
- **Unit:** frames (`ViewTreeTargetPool::end_frame` calls)
- **Bounds:** how long an idle target in a `ViewTreeTargetPool` (transformed trees, filter scratch,
  isolation) waits unused before its texture is dropped
- **Derived from:** any value draws the same frame: past it a texture is freed and the next request
  for its size allocates one, so the value trades held memory against reallocation (audit: harmless)
- **Past it:** a target idle for four frames is dropped at the next `end_frame`; reuse restarts its
  age
- **Tested by:** `idle_targets_expire_after_unused_frames`

### `MIN_POOLED_TARGET_SIZE`

`src/compositor/resources.rs`

- **Value:** `64`
- **Unit:** texels (target side)
- **Bounds:** the smallest side `ViewTreeTargetPool::acquire` and `AlphaMaskTargetPool` allocate
- **Derived from:** any value draws the same frame: both pools round sides up to a power of two and
  sample only the content's corner (`texture_scale`, `texture_dims_for`) (audit: harmless)
- **Past it:** below it, a side is raised to 64 before power-of-two rounding
- **Tested by:** `pooled_target_size_has_a_minimum`

### `DEFAULT_MAX_ALPHA_MASK_TARGETS`

`src/compositor/resources.rs`

- **Value:** `64`
- **Unit:** count (alpha-mask target pairs alive at once, held to frame end)
- **Bounds:** alpha-masked sets (rounded `overflow: hidden` clips) in one frame, scene and layer
  targets together
- **Derived from:** none. "This needs to be large enough to handle all `overflow:hidden +
  corner_radius` containers in a single frame." (audit L9)
- **Past it:** the 65th fails the frame (`RenderFailed`); the error skips the end-of-frame `reset`,
  so every later frame drawing a mask fails too, until the compositor is initialized again
- **Tested by:** untested

## Scroll content cache

### `DEFAULT_OVERSCAN_FACTOR`

`src/compositor/content_layer.rs`

- **Value:** `1.0`
- **Unit:** viewports (per side of a scrolled axis)
- **Bounds:** how far a cached scroll container's texture reaches past its visible window, clamped
  to the content that exists
- **Derived from:** none. "1.0 = up to one full viewport before and after the visible window"
  states the size, not a reason (audit L16)
- **Past it:** scrolling past the coverage re-renders the container; the texture, up to three times
  the container per scrolled axis, is never held against `max_texture_dimension_2d`
- **Tested by:** `overscan_clamps_to_content_edges`, `invalid_when_scroll_past_overscan`

## Backdrop blur

### `DEFAULT_MAX_REGIONS`

`src/compositor/region_blur_pool.rs`

- **Value:** `8`
- **Unit:** count (backdrop regions blurred per frame, per stratum on the clipped path)
- **Bounds:** the default region budget: blur-pool layers, each a whole-scene slot, and material
  uniform slots (`backdrop_region_capacity` takes the smaller)
- **Derived from:** none. "Matches Apple's typical maximum (menu bar, dock, sidebar, windows,
  popovers, etc.)" (audit L29)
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
- **Derived from:** none. "Absolute maximum regions supported (for validation)." (audit L29); not a
  device limit: 16 slots of 256-byte uniforms are 4 KiB
- **Past it:** a larger request is clamped to 16 silently; `round_capacity_to_bucket`'s literal 16
  would also cap a raised limit
- **Tested by:** `builder_max_backdrop_regions_clamped_max`,
  `state_set_max_backdrop_regions_clamps_to_supported_range`,
  `runtime_setter_clamps_instead_of_panicking`

### `DEFAULT_MAX_BUCKETS`

`src/compositor/region_blur_pool.rs`

- **Value:** `4`
- **Unit:** count (size, format, capacity and mip keys remembered)
- **Bounds:** keys a `RegionBlurPool`'s `TextureArrayPool` keeps; idle scene-sized array pairs under
  them stay allocated
- **Derived from:** none. "Default number of size buckets to keep in the pool." gives no reason;
  copied with `BUCKET_SIZE` from the render-target pool (audit L26)
- **Past it:** a fifth key drops the least recently used key's idle pairs. Within it, up to three
  idle pairs outlive their size: never aged, and `RegionBlurPool::clear_pool` has no caller
- **Tested by:** `texture_array_pool_lru_eviction`

### `BUCKET_SIZE`

`src/compositor/region_blur_pool.rs`

- **Value:** `64`
- **Unit:** texels (rounding step of an array side)
- **Bounds:** granularity of blur texture-array sides, so nearby sizes share one allocation
- **Derived from:** any value draws the same frame: placement reads the bucketed slot size
  (`RegionBlurPool::size` into `SlotPlacement`) (audit: harmless)
- **Past it:** not a cap: a side one past a multiple of 64 rounds up to the next (65 to 128), and a
  resize within one bucket keeps the arrays
- **Tested by:** `round_to_bucket_basic`

## Text atlases

### `MIN_ATLAS_SIZE`

`src/compositor/builder.rs`

- **Value:** `256`
- **Unit:** texels (atlas side)
- **Bounds:** the smallest initial or maximum glyph and SDF atlas side `CompositorBuilder` accepts
- **Derived from:** none. No reason is given: "a smaller request is raised to it" (the literal it
  replaced carried "Minimum 256x256")
- **Past it:** below it, a requested side is raised to 256 silently
- **Tested by:** `builder_glyph_atlas_size_clamped_min`, `builder_glyph_atlas_max_size_clamped_min`,
  `builder_sdf_atlas_max_size_clamped_min`

## Profiling

### `GpuTimestamps::new::MAX_PENDING_FRAMES`

`src/compositor/gpu_timestamps.rs`

- **Value:** `4`
- **Unit:** frames (profiler frames awaiting readback)
- **Bounds:** GPU timer-query frames wgpu-profiler queues unresolved (`max_num_pending_frames`)
- **Derived from:** only timings depend on it; wgpu-profiler 0.28 suggests "2-4" and drops frames
  past it without touching rendering (audit: harmless)
- **Past it:** a frame ending with four pending drops the most recent pending frame's queries, so
  that frame reports no GPU timing; the oldest still completes
- **Tested by:** untested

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
- **Past it:** atlases stop doubling at 4096²; a full atlas evicts stale shelves, then skips glyphs
  (audit L11). A larger requested maximum is kept up to the device's limit, clamped with a warning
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
- **Tested by:** untested

## Uniform rings and alignment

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
- **Tested by:** untested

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
- **Tested by:** untested

### `SdfPipeline::MAX_FRAME_UNIFORMS_SLOTS`

`src/backend/pipelines/sdf.rs`

- **Value:** `64`
- **Unit:** count (frame-uniform writes per frame)
- **Bounds:** SDF passes per frame: the main pass, each scroll content layer, screen layer and
  transformed tree rendered offscreen, and two per alpha-masked group
- **Derived from:** none. "the budget is sized well above any realistic pass count" (audit L7)
- **Past it:** debug builds panic in a `debug_assert!`; release builds wrap (`% 64`) onto the
  frame's first slot, and that pass draws with the 65th's viewport: zoomed, misplaced quads
- **Tested by:** untested

### `TextPipeline::MAX_UNIFORM_SLOTS`

`src/backend/pipelines/text.rs`

- **Value:** `64`
- **Unit:** count (plain-text uniform writes per frame)
- **Bounds:** plain-text draws per frame: one per text batch on the flat path, one per phase and
  z-band holding text on the clipped path, one per offscreen text pass (scroll, screen, tree)
- **Derived from:** none. "the budget is sized well above any realistic pass count per frame"
  (audit L7)
- **Past it:** debug builds panic in a `debug_assert!`; release builds wrap onto the frame's first
  slot. Main-pass draws share one viewport, so only an offscreen pass's text visibly moves
- **Tested by:** untested

### `StyledTextPipeline::MAX_UNIFORM_SLOTS`

`src/backend/pipelines/text.rs`

- **Value:** `64`
- **Unit:** count (styled-text uniform writes per frame)
- **Bounds:** styled-text draws per frame: one per text batch on the flat path, one per phase and
  z-band holding text on the clipped path, one per offscreen text pass (scroll, screen, tree)
- **Derived from:** none. "the budget is sized well above any realistic pass count per frame"
  (audit L7)
- **Past it:** debug builds panic in a `debug_assert!`; release builds wrap onto the frame's first
  slot. Main-pass draws share one viewport, so only an offscreen pass's text visibly moves
- **Tested by:** untested

### `SdfTextPipeline::MAX_UNIFORM_SLOTS`

`src/backend/pipelines/sdf_text.rs`

- **Value:** `64`
- **Unit:** count (scalable-text uniform writes per frame)
- **Bounds:** scalable-text draws per frame: one per phase and z-band holding it on the clipped
  path, one per offscreen text pass (scroll, screen, tree)
- **Derived from:** none. "Upper bound on SDF text passes per frame" is all its doc says (audit L7)
- **Past it:** debug builds panic in a `debug_assert!`; release builds wrap onto the frame's first
  slot. Main-pass draws share one viewport, so only an offscreen pass's text visibly moves
- **Tested by:** untested

### `VibrantTextPipeline::MAX_UNIFORM_SLOTS`

`src/backend/pipelines/vibrant_text.rs`

- **Value:** `64`
- **Unit:** count (vibrant-text uniform writes per frame)
- **Bounds:** vibrant-text draws per frame: one per vibrant text item on the clipped path, one per
  vibrant batch on the flat path, each slot holding that draw's colours and thresholds
- **Derived from:** none. "the budget is sized well above any realistic pass count per frame"
  (audit L7)
- **Past it:** the 65th vibrant label in a frame panics debug builds in a `debug_assert!`; release
  builds wrap, and the frame's first vibrant label draws with the 65th's colours and viewport
- **Tested by:** untested

## GPU tables

### `INITIAL_INSTANCE_CAPACITY`

`src/backend/renderer.rs`

- **Value:** `1024`
- **Unit:** count (instances per frame: quads, and glyphs per text kind)
- **Bounds:** the starting capacity of a windowed `Renderer`'s quad and text instance buffers
- **Derived from:** none. "Maximum number of quad instances that can be rendered in a single draw
  call" is its doc, and false: it is a starting size, the text buffers' too (audit L10)
- **Past it:** quads grow their buffer within the frame; glyphs past 1024 are cut from that frame
  (`Dropped::TextInstance`) and the text buffers grow to fit the next, up to 65536
- **Tested by:** untested

### `StyleBuffer::INITIAL_CAPACITY`

`src/backend/style_buffer.rs`

- **Value:** `64`
- **Unit:** count (128-byte `InstanceStyle` rows)
- **Bounds:** the starting size of the per-frame table of distinct quad appearances
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  in the same frame, and the caller rebuilds the bind group; the table is cleared every frame
- **Past it:** a 65th distinct appearance reallocates the buffer once and rebuilds a bind group;
  nothing is dropped, and the capacity is kept
- **Tested by:** `golden_many_overlapping_quads`

### `MaterialBuffer::INITIAL_CAPACITY`

`src/backend/materials.rs`

- **Value:** `64`
- **Unit:** count (`QuadMaterial` rows)
- **Bounds:** the starting size of the material table
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  in the same frame, and `sync_tables` rebuilds the SDF bind group on `Reallocated`
- **Past it:** a 65th material reallocates once; nothing is dropped. The clipped path clears the
  table each frame; the direct render entry points never do, so animated materials pile up there
- **Tested by:** untested

### `ShadowBuffer::INITIAL_CAPACITY`

`src/backend/materials.rs`

- **Value:** `64`
- **Unit:** count (`ShadowInstance` rows)
- **Bounds:** the starting size of the box-shadow table; each material reads a range of it
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  and `MaterialCache::sync` reports either buffer's reallocation, so the bind group is rebuilt
- **Past it:** a 65th shadow instance reallocates once; nothing is dropped. The table is cleared
  with the material cache
- **Tested by:** untested

### `GradientBuffer::INITIAL_CAPACITY`

`src/backend/gradients.rs`

- **Value:** `32`
- **Unit:** count (64-byte gradient records)
- **Bounds:** the starting size of the gradient record table
- **Derived from:** any value works: `sync` reallocates at twice the record count before it uploads,
  in the same frame, and `sync_tables` rebuilds the SDF bind group on `Reallocated`
- **Past it:** a 33rd record reallocates once and every gradient draws. Records are interned and never
  cleared, so a gradient that animates adds a record (and its stops) each frame it changes, for the
  compositor's life
- **Tested by:** `gradients_past_the_tables_first_size_all_draw`

### `GradientBuffer::INITIAL_STOP_CAPACITY`

`src/backend/gradients.rs`

- **Value:** `2 * Self::INITIAL_CAPACITY`
- **Unit:** count (32-byte gradient stops)
- **Bounds:** the starting size of the table holding every gradient's stops
- **Derived from:** any value works: `sync` reallocates at twice the stop count before it uploads, in
  the same frame, and reports `Reallocated` so the bind group is rebuilt; two stops for each starting
  record is the fewest a blend has.
- **Past it:** a 65th stop reallocates once and every gradient draws. A gradient holds any number of
  stops; there is no cap per gradient.
- **Tested by:** `gradients_past_the_tables_first_size_all_draw`,
  `every_stop_of_a_many_stop_gradient_draws`

### `PolygonBuffer::INITIAL_CAPACITY`

`src/backend/polygon_buffer.rs`

- **Value:** `64`
- **Unit:** count (288-byte `PolygonData` rows)
- **Bounds:** the starting size of the table that polygon, line and arc shapes index into
- **Derived from:** any value works: `sync` reallocates at twice the row count before it uploads,
  in the same frame, and `sync_tables` rebuilds both bind groups that read it
- **Past it:** a 65th row reallocates once. Rows are neither deduplicated nor cleared
  (`clear_polygons` has no caller), so each polygon, line or arc quad adds one every frame
- **Tested by:** untested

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

- **Value:** `8`
- **Unit:** count (mip levels)
- **Bounds:** the progressive-blur pyramid's depth, and so the largest σ a blur ramp reaches
- **Derived from:** none. "past MAX_PROGRESSIVE_SIGMA at any scale a display uses" (audit L30):
  level 7 reaches σ ≈ 97 px, not 90, which covers σ 64 logical only up to scale 1.5
- **Past it:** the resolve clamps its level of detail to `max_lod` (7), so a σ beyond ≈ 97
  physical px draws at ≈ 97, silently
- **Tested by:** untested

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
- **Tested by:** untested

## Render targets

### `BUCKET_SIZE`

`src/backend/render_targets.rs`

- **Value:** `64`
- **Unit:** physical px (rounding step of a target's side)
- **Bounds:** the step `TexturePool` rounds scene and normal target sides up to
- **Derived from:** any value works: it trades up to 63 unused px per axis of each target against
  how often a window drag allocates a new one
- **Past it:** a resize within one 64-px step keeps the scene texture; crossing a step takes the
  next bucket's texture, pooled or new
- **Tested by:** `round_to_bucket_rounds_up`

### `DEFAULT_MAX_BUCKETS`

`src/backend/render_targets.rs`

- **Value:** `4`
- **Unit:** count (texture size buckets)
- **Bounds:** sizes of scene and normal targets the render-target pool keeps across resizes, the
  live one included
- **Derived from:** none. "Default number of size buckets to keep in the pool" (audit L27): a count
  standing in for bytes
- **Past it:** touching a fifth bucket frees the least recently used one's idle textures, and a
  resize back to it allocates again; until then up to three stale screen-sized textures stay held
- **Tested by:** `texture_pool_lru_eviction_order` (at a limit of 2)

## Images

### `RASTER_DECODE_LADDER`

`src/backend/raster_decode.rs`

- **Value:** `&[256, 512, 1024, 2048]`
- **Unit:** physical px (longest edge of a decode)
- **Bounds:** the sizes a raster image decodes to; a draw takes the first step at or above what
  its box needs
- **Derived from:** none. "the ladder buys both, at the cost of at most one step of oversampling"
  (audit L17): doubling keeps a decode within 2× of its draw; 256 and 2048 are not derived
- **Past it:** a box needing more than 2048 px decodes at the image's native size, which reaches
  texture creation unchecked against the device's `max_texture_dimension_2d`
- **Tested by:** `ladder_step_climbs_with_the_box`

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
- **Tested by:** untested

### `MAX_DECODE_WORKERS`

`src/backend/raster_decode.rs`

- **Value:** `4`
- **Unit:** count (threads)
- **Bounds:** image decode worker threads: one fewer than the host's cores, clamped to 1–4
- **Derived from:** any value of 1 or more decodes every image: jobs wait on an unbounded channel,
  so it sets how many decode at once, never which
- **Past it:** a fifth concurrent decode waits for a free worker; its view draws without the image
  until the decode lands and wakes the host
- **Tested by:** untested

### `SVG_CACHE_DEFAULT_BUDGET`

`src/backend/textures.rs`

- **Value:** `16 * 1024 * 1024`
- **Unit:** bytes (GPU texture memory)
- **Bounds:** rasterized SVG textures kept resident after they stop being drawn
- **Derived from:** bytes against the case its doc names: a 96×96 icon is 36 KiB, so about 450
  stale icon sizes fit, while a resize drag's one texture per size over a large SVG is trimmed
- **Past it:** after each resolve pass, entries not requested in it are evicted LRU-first until
  resident bytes fit, and re-rasterize when asked for again; entries in use are never evicted
- **Tested by:** `svg_cache_evicts_stale_lru_within_budget` (at a test budget)

### `RASTER_CACHE_DEFAULT_BUDGET`

`src/backend/textures.rs`

- **Value:** `64 * 1024 * 1024`
- **Unit:** bytes (GPU texture memory, mip chains included)
- **Bounds:** decoded raster images kept resident after they stop being drawn
- **Derived from:** bytes for "a few no-longer-displayed photos": a 4:3 photo at the ladder's
  2048-px step is 16 MiB with its mips, so four stay
- **Past it:** after each resolve pass, stale entries are evicted LRU-first until resident bytes
  fit; a photo shown again re-decodes on a worker. Entries in use are never evicted
- **Tested by:** `raster_cache_evicts_stale_lru_within_budget` (at a test budget)

## Frame scene and cursor

### `OVERLAY_Z_STEP`

`src/backend/frame_scene.rs`

- **Value:** `1000.0`
- **Unit:** z units
- **Bounds:** the z band each overlay owns: overlay `i`'s backdrop draws at `1000 × (i + 1)`, its
  content from one above
- **Derived from:** none. "which leaves room for a whole UI below each" (audit L14). It must equal
  `OVERLAY_Z_OFFSET` in `compositor/clip_planning.rs`, which routes text by z; nothing ties them
- **Past it:** base content at z ≥ 1000 sorts among overlay 0 on the flat path. On the clipped path
  its quads stay below, but its text joins overlay ⌊z/1000⌋ − 1, or is not drawn if there is none
  (`Dropped::OverlayText`)
- **Tested by:** `text_above_every_overlay_is_reported_dropped`

### `OVERLAY_Z_OFFSET`

`src/compositor/clip_planning.rs`

- **Value:** `1000.0`
- **Unit:** z units
- **Bounds:** the z at which the clipped path routes text out of the main phase into an overlay's:
  overlay `i` takes text in `[1000 × (i + 1), 1000 × (i + 2))`
- **Derived from:** none. It must equal `OVERLAY_Z_STEP` in `backend/frame_scene.rs`, which places
  the overlays, and nothing ties the two (audit L14)
- **Past it:** base text at z 1000 or more joins an overlay's phase, above that overlay's backdrop;
  with no overlay at its band it is not drawn (`Dropped::OverlayText`)
- **Tested by:** `text_above_every_overlay_is_reported_dropped`

### `OVERLAY_MIN_OPACITY`

`src/backend/frame_scene.rs`

- **Value:** `0.001`
- **Unit:** opacity (fraction)
- **Bounds:** the opacity below which an overlay is skipped for the frame
- **Derived from:** skipping changes no pixel by more than 0.001 × |src − dst|: a quarter of an
  8-bit level blending in gamma, but up to 3 levels near black in linear light (sRGB slope 12.92)
- **Past it:** an overlay posed under 0.001 opacity is neither walked nor drawn that frame: no
  backdrop, quads, text or cursor
- **Tested by:** untested

### `SmoothedCursor::MAX_STEP`

`src/backend/cursors.rs`

- **Value:** `0.1`
- **Unit:** seconds
- **Bounds:** the time step one frame advances the cursor-smoothing spring
- **Derived from:** above the longest ordinary frame (50 ms at the 20 fps floor springs are tested
  to), so normal frames are never clamped; `Spring::update` sub-steps, so it is no stability bound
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

### `MAX_POLYGON_VERTICES`

`src/api/shape.rs`

- **Value:** `24`
- **Unit:** count (vertices per polygon)
- **Bounds:** a polygon's vertices: `Shape::Polygon`'s fixed arrays and the GPU record's 24 slots
- **Derived from:** none. "24 covers: triangles (3), quads (4), pentagons-dodecagons (5-12), callouts
  (7), stars (up to 12-pointed), and most practical UI shapes." (audit L31)
- **Past it:** `polygon`/`polygon_rounded` return `TooManyVertices`, as does `polyline` past 12 points
  (its outline takes two vertices a point); `regular_polygon` (24 sides) and `star` (12 points) clamp
  silently.
- **Tested by:** `test_polygon_validation`, `test_regular_polygon_vertices`, `test_star_vertices`,
  `polyline_holds_twelve_points_and_refuses_thirteen`

### `CALLOUT_POSITION_MAX`

`src/api/shape.rs`

- **Value:** `0.9`
- **Unit:** fraction of the pointer's edge
- **Bounds:** how far along its edge a callout's pointer may sit
- **Derived from:** none. "Maximum position along edge for callout pointer (prevents clipping at
  corners)."; the `reach` term beside it already keeps the pointer off the corner arcs exactly.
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
- **Derived from:** none. "Maximum number of concurrent ripples per view."; it matches the material's
  three ripple slots (`ripple_0`–`ripple_2`), whose count is itself unexplained (audit L32).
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
- **Unit:** texels (atlas side)
- **Bounds:** how far the R8 glyph atlas grows by doubling: 4096², 16 MiB
- **Derived from:** `PORTABLE_TEXTURE_LIMIT`, 4096: V3DV on Raspberry Pi caps 2D textures there, below
  WebGPU's default 8192. `GlyphAtlas::new` also clamps to the device's own limit, with a warning.
- **Past it:** growth stops; a full atlas evicts shelves unused for 300 frames, and when none is that
  old the glyph is skipped (`EVICTION_MIN_AGE_FRAMES`).
- **Tested by:** `atlases_fit_a_device_with_a_small_texture_limit`, `extent_clamps_to_the_device_limit`,
  `growth_doubles_up_to_the_max`

### `EVICTION_MIN_AGE_FRAMES`

`src/text/atlas.rs`

- **Value:** `300`
- **Unit:** frames (compositor render calls)
- **Bounds:** how long a glyph-atlas shelf must go unused before a full atlas may evict it
- **Derived from:** none. "Minimum number of frames a shelf must be unused before it can be evicted."
  A frame count standing in for time: 5 s at 60 Hz, 1.25 s at 240 Hz (audit L11, L21).
- **Past it:** at full size with every shelf used within 300 frames, a new glyph is skipped
  (`Dropped::Glyph`); the run's partial instances stay cached until the atlas generation moves.
- **Tested by:** untested

### `GlyphAtlas::try_evict_and_allocate::MAX_EVICTION_ROUNDS`

`src/text/atlas.rs`

- **Value:** `2`
- **Unit:** count (shelf evictions per insert)
- **Bounds:** shelves a full glyph atlas evicts to place one glyph
- **Derived from:** none. "Tries up to 2 eviction rounds (in case the first evicted shelf is too short
  for the requested glyph)."; a second shelf can be too short as well (audit L11).
- **Past it:** if neither evicted shelf fits, the glyph is skipped, counted but not warned, after both
  shelves' glyphs were dropped; the generation bump makes the next frame retry and evict two more.
- **Tested by:** untested

### `SdfAtlas::DEFAULT_MAX_SIZE`

`src/text/sdf_atlas.rs`

- **Value:** `crate::backend::PORTABLE_TEXTURE_LIMIT`
- **Unit:** texels (atlas side)
- **Bounds:** how far the RGBA8 SDF glyph atlas grows by doubling: 4096², 64 MiB
- **Derived from:** `PORTABLE_TEXTURE_LIMIT`, 4096: V3DV on Raspberry Pi caps 2D textures there, below
  WebGPU's default 8192. `SdfAtlas::new` also clamps to the device's own limit, with a warning.
- **Past it:** growth stops; a full atlas evicts shelves unused for 300 frames, and when none is that
  old the glyph is skipped and retried next frame (`EVICTION_MIN_AGE_FRAMES`).
- **Tested by:** `atlases_fit_a_device_with_a_small_texture_limit`, `extent_clamps_to_the_device_limit`,
  `growth_doubles_up_to_the_max`

### `EVICTION_MIN_AGE_FRAMES`

`src/text/sdf_atlas.rs`

- **Value:** `300`
- **Unit:** frames (compositor render calls)
- **Bounds:** how long an SDF-atlas shelf must go unused before a full atlas may evict it
- **Derived from:** none. "Minimum number of frames a shelf must be unused before it can be evicted."
  Pasted from the glyph atlas; 5 s at 60 Hz, 1.25 s at 240 Hz (audit L11, L21).
- **Past it:** at full size with every shelf used within 300 frames, a new glyph is skipped
  (`Dropped::Glyph`); SDF runs are not instance-cached, so it retries every frame.
- **Tested by:** untested

### `SdfAtlas::try_evict_and_allocate::MAX_EVICTION_ROUNDS`

`src/text/sdf_atlas.rs`

- **Value:** `2`
- **Unit:** count (shelf evictions per insert)
- **Bounds:** shelves a full SDF atlas evicts to place one glyph
- **Derived from:** none. "A second round covers a first evicted shelf too short for the glyph."; a
  second shelf can be too short as well (audit L11).
- **Past it:** if neither evicted shelf fits, the glyph is skipped, counted but not warned, after both
  shelves' glyphs were dropped; it retries next frame and evicts two more.
- **Tested by:** untested

### `MAX_ENTRIES`

`src/text/instance_cache.rs`

- **Value:** `512`
- **Unit:** count (cached text runs)
- **Bounds:** text runs whose glyph instances are kept between frames
- **Derived from:** none. "Maximum number of entries before LRU eviction kicks in."; the number and
  wording were copied from `BUFFER_CACHE_MAX_ENTRIES` (audit L23).
- **Past it:** each insert past 512 evicts one entry found by an O(n) scan; entries touched this frame
  tie, so with over 512 runs on screen, runs in use are evicted and regenerated every frame.
- **Tested by:** `cache_lru_eviction`

### `STALE_FRAME_THRESHOLD`

`src/text/instance_cache.rs`

- **Value:** `120`
- **Unit:** frames (compositor render calls)
- **Bounds:** how long an unused text-instance cache entry is kept
- **Derived from:** any value is safe: an evicted entry costs one regeneration (glyph iteration and
  atlas lookups) on its next use, and `MAX_ENTRIES` bounds the memory regardless.
- **Past it:** an entry unused for 120 frames (2 s at 60 Hz, 0.5 s at 240 Hz) is dropped at the next
  `advance_frame`; text that comes back regenerates its instances once.
- **Tested by:** `cache_stale_eviction`

### `BUFFER_CACHE_MAX_ENTRIES`

`src/text/renderer.rs`

- **Value:** `512`
- **Unit:** count (shaped text runs)
- **Bounds:** shaped cosmic-text buffers the text renderer keeps
- **Derived from:** none. "Maximum number of cached text buffers before LRU eviction kicks in."
  (audit L22)
- **Past it:** the 513th run evicts 128 entries. Nothing calls `TextRenderer::advance_frame`, so all
  share frame 0 and the choice is arbitrary: on-screen runs are evicted and reshaped on next use.
- **Tested by:** untested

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

### `MAX_FETCH_ATTEMPTS`

`src/text/fallback/mod.rs`

- **Value:** `3`
- **Unit:** count (fetches per resource)
- **Bounds:** fetches of one font slice or one family's CSS (web font fallback) before it is given up
- **Derived from:** none. "Fetch attempts per resource (slice or family CSS) before it is permanently
  skipped." (audit L12)
- **Past it:** the resource is skipped for the session and its codepoints draw as missing glyphs. CSS
  retries fire inside the failure callback, slices on the next missing report; there is no backoff.
- **Tested by:** `failed_slice_retries_up_to_cap_then_stops`, `css_failure_retries_then_exhausts`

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

### `MAX_SAMPLES`

`src/layout/pan.rs`

- **Value:** `16`
- **Unit:** count (pointer samples)
- **Bounds:** samples a pan keeps for its release velocity
- **Derived from:** the 50 ms `VELOCITY_WINDOW` at 240 Hz input: 16 samples span 15 intervals, 62.5 ms,
  so the window stays covered up to 300 Hz input. The doc's "~67 ms" counts 16 intervals.
- **Past it:** the oldest sample is dropped. Above 300 Hz input the samples span under 50 ms, and the
  fling velocity is measured over that shorter span, so it is noisier.
- **Tested by:** `sample_buffer_is_bounded`

### `MAX_MOMENTUM_VELOCITY`

`src/layout/scroll.rs`

- **Value:** `1200.0`
- **Unit:** px/s (scroll offset)
- **Bounds:** the velocity a scroll fling or a mouse-wheel burst starts its momentum at
- **Derived from:** none. "iOS typically caps around 1000-1500 px/s for comfortable scrolling."
  (audit L35)
- **Past it:** a faster release starts momentum at ±1200 px/s, silently: long lists take more flicks.
  OS momentum (macOS) is not capped, nor is `set_velocity`/`set_velocity_x`.
- **Tested by:** untested

### `MAX_SAMPLES`

`src/layout/scroll.rs`

- **Value:** `10`
- **Unit:** count (scroll-event samples)
- **Bounds:** samples a scroll axis keeps for its release velocity over the 100 ms `VELOCITY_WINDOW`
- **Derived from:** none. "Maximum samples to keep in the ring buffer." gives no reason; ten samples
  cover the 100 ms window only up to 90 Hz input (audit L21).
- **Past it:** the oldest sample is overwritten. Above 90 Hz the window shrinks to nine intervals
  (37.5 ms at 240 Hz) and the fling velocity gets noisier.
- **Tested by:** untested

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

### `ViewTree::overlay_descends_from::MAX_OVERLAY_NESTING`

`src/layout/view_tree.rs`

- **Value:** `16`
- **Unit:** count (overlay parent hops)
- **Bounds:** how deep below a parent overlay a layer is still recognised as its descendant
- **Derived from:** none. "Also ends the walk on a parent cycle." gives no reason for 16 (audit L13).
- **Past it:** a new child of a parent is inserted before any descendant 17 or more levels down, so it
  paints under that layer instead of above the parent's whole subtree. A parent cycle ends the walk.
- **Tested by:** untested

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
- **Tested by:** untested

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
- **Tested by:** untested

### `MORPH_SPAN`

`src/layout/shared_element.rs`

- **Value:** `10.0`
- **Unit:** z units
- **Bounds:** each morph's sub-band in the shared-element band: ten morphs, a third per fragment
- **Derived from:** none. "Z-span allocated to each morph within the band." gives no reason for ten
  sub-bands (audit L34).
- **Past it:** morphs past the tenth share the tenth sub-band, so overlapping heroes interleave by
  internal z (still drawn); a fragment's internal z past ≈ 3.33 clamps, merging its top elements.
- **Tested by:** untested

## Engine and tools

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

### `DEFAULT_CAPTURE_AFTER`

`src/app_loop.rs`

- **Value:** `Duration::from_millis(1000)`
- **Unit:** milliseconds
- **Bounds:** delay from renderer ready to the frame a `LUMINA_CAPTURE_PNG` self-capture writes
- **Derived from:** any value works: it only picks which frame is captured, and
  `LUMINA_CAPTURE_AFTER_MS` overrides it per run.
- **Past it:** the first frame presented at or after ready + 1 s is written and the app exits; content
  still settling then (a slow decode, a long spring) is captured unsettled.
- **Tested by:** untested

### `MAX_FRAMES`

`src/tools/continuity.rs`

- **Value:** `600`
- **Unit:** frames (presented)
- **Bounds:** frames a `ContinuityRecorder` keeps for one interaction
- **Derived from:** any value works: recording stops at the cap and the report says so (`truncated`,
  printed "(truncated)"); 600 is 10 s at 60 Hz.
- **Past it:** frames past 600 are ignored; the report judges the first 600 and is marked truncated.
- **Tested by:** `a_recording_past_the_cap_says_so`

### `MAX_STEP`

`src/tools/continuity.rs`

- **Value:** `4.0 * NOMINAL_DT`
- **Unit:** seconds (4/60 s ≈ 67 ms)
- **Bounds:** the longest frame step a change's speed is divided by when judging jumps
- **Derived from:** none. "The longest step a change is spread over when judging its speed: a few
  dropped frames."; the cap exists for idle gaps, but its four frames are not derived.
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
- **Derived from:** none. "Maximum springs that can be tracked simultaneously." (audit L15)
- **Past it:** springs past the 64th register and get an index but are never sampled, silently; an
  imported recording keeps its first 64 springs.
- **Tested by:** untested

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
