# Scroll Content-Layer Cache: Correctness + Blit-Scrolling Plan

**Status:** COMPLETE — all five phases implemented and merged; per-slice notes below record
as-built deviations from the original design.
**Worktree:** `<workspace>/lumina-scroll-blit-cache`, branch `scroll-blit-cache`
**Golden-suite baseline (main @ 59b519d):** all golden image tests pass. Known failures under
`cargo test --features testing --no-fail-fast -- --ignored`: 1 environmental
(`test_clipboard_text_roundtrip`, macOS pasteboard read-back) and 28 `ignore`-doctests that are
expected noise (rustdoc maps `ignore` blocks to `#[ignore]` tests that fail to compile). Slice 0
fixed two stale tests to reach this baseline.

### Slice 0 — green baseline *(7f34348)*
- `tests/overflow_clip_corner_radius.rs` had missed the `fade_composites` parameter added to
  `render_clipped_quads` by the presence-animation merge (didn't compile).
- `tests/performance.rs::text_pipeline_bind_group_caching` still expected the pre-split
  `create_atlas_bind_group` to cache; updated to `ensure_atlas_bind_group_cached`.

## Problem

A code review of the scroll content-layer cache (`src/compositor/content_layer.rs` and its
integration) found six bugs. The unifying defect: cache validity is **edge-triggered**
("did something change this frame?") where correctness requires a **level check** ("does the
cached texture match what this frame should look like?").

1. **The settled frame is never rendered.** The bypass in `renderer.rs:2426`
   (`is_animating() || has_continuous_animations() || scroll_offsets_changed()`) re-renders the
   RTT every in-motion frame *and* marks it valid (`mark_rendered`, `compositor.rs:5252`). On the
   first frame after motion stops all flags are false, so the cache — a snapshot of the *last
   in-motion frame* — is served forever. Scroll content rests `(1−alpha) × (current−prev)` short
   of the true offset (worst: fling clamped at scroll bounds, or direct wheel-stepping with alpha
   near 0). Springs rest at the pre-snap value. `Transition::INSTANT` springs (stiffness > 5000,
   `spring.rs:326`) snap before `is_animating()` is ever observed true, so instant hover/pressed
   styles inside cached containers **never** update.
2. **GPU texture leak.** `evict_stale` only runs when `!scroll_keys.is_empty()`
   (`compositor.rs:5491`). Removing the last cached container leaves its full-window textures
   (~14 MB each at 1440p) alive until a resize clears the cache.
3. **Silent content loss in cached containers** (every frame, not just cache hits): vibrant text
   accumulated then discarded (`let _ = vg;`, `compositor.rs:5242`); stencil/`clip_shape` groups
   skipped by the RTT helper (`compositor.rs:8360`) and excluded from Phase 0a — rendered
   nowhere; alpha-mask groups degraded to scissor-only clipping (rounded clips go square).
4. **Nested containers lose the inner blit rect on the direct-walk skip path.** The
   fragment-replay skip emits descendant `ScrollContainerInfo`s (`view_tree_scene.rs:273`); the
   direct-walk skip pushes only the outer container's and returns (`view_tree_scene.rs:629-638`),
   so Phase 0c finds no clip rect for the inner container and skips its blit.
5. **The module docs describe an unimplemented design.** `content_layer.rs` promises
   overscan blit-scrolling; in reality every offset change re-renders, and `is_valid`,
   `needs_offset_rerender`, `source_uv_rect`, `overscan`, `rendered_offset` are
   `#[allow(dead_code)]` — `rendered_offset` is always `(0,0)`. The unit tests test the dead code.
6. **Scrolling to exactly `(0,0)` snaps.** `set_scroll_offset_raw` removes the
   `InterpolatedOffset` entry (`view_tree.rs:1591-1595`), discarding `prev`, so the final step of
   a scroll-to-top doesn't interpolate.

This plan fixes all six, and implements #5's promised design for real: render content once at a
canonical offset into a container-sized texture with overscan margins, then serve scrolling by
blitting a moving source rect — no re-render while the offset stays within the overscan.

## Constraint

`cache_scroll_content` must be **visually invisible**: a frame rendered through the cache must be
indistinguishable from the same frame rendered fresh. That is the master invariant, and every
phase adds tests that enforce it. No silent content drops, no "renders ≠ done" approximations.
Web (`wasm32-unknown-unknown`) stays first-class — all WGSL changes follow the WebGPU rules in
CLAUDE.md.

## Architecture decisions

These are locked in; everything below cascades from them.

1. **Validity is level-based and per-container.** An entry is valid for a frame iff
   *(a)* its content epoch matches (rebuild counter + descendant-offset snapshot),
   *(b)* it was rendered on a **quiescent** frame (no animation/interaction/continuous-animation
   bypass active — guarantees the texture holds settled values), and
   *(c)* the current interpolated scroll offset is within the texture's recorded coverage.
   Edge-triggered flags remain only as *bypass* signals during motion; they are never the sole
   validity gate. This single decision fixes bug #1 in all its variants.

2. **Quiescent-frame marking + settle re-render.** `mark_rendered` gains a `quiescent: bool`;
   non-quiescent renders produce an entry that serves this frame's blit but is *not* valid for
   reuse. The first quiescent frame after motion therefore re-renders once with exact settled
   values, then caches. In Phase 3, scroll motion itself no longer re-renders (that's the point),
   so a dedicated settle trigger re-renders once when offsets stop moving (see decision 7).

3. **Content-space RTTs via the existing `viewport_offset` primitive.** `SdfFrameUniforms`
   already has `viewport_offset` applied in the vertex shader (`sdf.wgsl:402`) and proven by the
   alpha-mask RTT path (`compositor.rs:6217`). Scroll RTTs become container-sized
   (clip + overscan per side, clamped to content bounds) instead of full-window, rendered with
   `viewport_offset` = the texture's content-space origin and `viewport_size` = texture size.
   Quad/text instance data is untouched — the translation is per-pass uniform state. Memory
   improves as a side effect (≤ 3× viewport per scrolled axis vs full-window per container).

4. **Text uniforms must become per-pass before RTT text can use a different origin.**
   `TextUniforms` is one shared buffer written via `queue.write_buffer` per phase — writes are
   immediate, passes are deferred, so two passes needing different values is the classic
   last-write-wins clobber (CLAUDE.md "wgpu Execution Model"). Convert the text, styled-text, and
   vibrant-text pipelines to dynamic-offset uniform slots, mirroring
   `SdfPipeline::write_frame_uniforms`. Today every write is identical (full viewport), which is
   why the bug is latent; Phase 2 makes it real, so the conversion lands first as a
   behavior-preserving slice. `TextUniforms._padding` becomes `viewport_offset: [f32; 2]` — this
   extends the struct's own purpose (per-pass render parameters), not slot-smuggling.

5. **The blit-delta offset is the container view's own scroll offset.** Only a uniform
   translation of the whole subtree can be served by moving a source rect. Offsets on
   *descendant* views inside the subtree (nested wrappers, inner non-cached scrollers) are
   content: the entry records a snapshot of them at render time, and any change → content epoch
   mismatch → re-render. Strict and exact; no approximation.

6. **Nesting rule.** A container may be skipped only if every descendant cached container is
   also valid (an outer skip makes inner re-render impossible). The direct-walk skip path emits
   descendant `ScrollContainerInfo`s via a light collect-only walk, unifying it with the
   fragment-replay path.

7. **Integer-snapped blits in motion, exact render at rest.** Fractional source rects resample
   the texture (bilinear blur on glyphs). During motion the blit delta snaps to whole physical
   pixels — sub-pixel error, imperceptible at scroll speeds. On the first quiescent frame after
   motion the RTT re-renders at the exact rest offset, so resting content is pixel-perfect,
   including subpixel-positioned text.

8. **Past-overscan = full re-render at the new canonical offset.** Edge-strip incremental
   rendering is explicitly rejected for now: it's an optimization on top of a correct design,
   adds scissored partial-render complexity, and the full re-render already amortizes (one render
   per ~viewport of travel at the default overscan factor of 1.0).

9. **Full fidelity inside RTTs.** Stencil groups get a stencil attachment on the RTT pass;
   alpha-mask groups get the real SDF mask path; vibrant text renders into the RTT sampling the
   RTT's own prior content (same precedent as in-scroll backdrop quads, `compositor.rs:5146`).
   Nothing inside a cached container is silently dropped or degraded.

## Slices

Each slice is one commit; the full test suite (including `-- --ignored` goldens) passes after
every slice. Record the golden-suite baseline failure count on `main` before slice 1.1 — any
change in that count after a slice is a signal. Update this section on every commit: move the
slice to its phase's checklist with the hash.

### Phase 1 — Fix the validity model (bugs #1, #2, #6, half of #4)

No rendering or architecture changes. Make the cache stop lying under the current full-window
RTT design. Independently shippable; everything here survives Phases 2–3 intact.

- [x] **Slice 1.1** — Interaction-change edge detection. *(6f2bfad)*
  As planned: `InteractionContext::state_changed` raised only on real mutations (idempotent
  per-pointer-move re-sets don't invalidate), cleared by the renderer after scene generation;
  the whole bypass decision extracted into `ViewTree::should_bypass_content_caches` (testable
  without GPU) which also folds in `has_active_ripples_or_reveals()` — ripples/reveals are
  time-driven and were invisible to `is_animating()`, the same freeze class as instant hovers.
  **Discovered & fixed inline:** every view is auto-keyed, so on quiescent frames the *root's*
  scene fragment replays the whole tree and the scroll-container skips at the container level
  are unreachable — replayed scroll-keyed quads leaked into the scene and forced an RTT
  re-render every frame. Fragment replay now drops quads/text belonging to containers in
  `cached_scroll_keys` (keeping their `ScrollContainerInfo`s), matching the live walk's skip.
  Unit tests: `instant_hover_flip_inside_cached_container_bypasses_cache` (the plan's scenario,
  plus steady-state skip through ancestor replay), `state_changed_*`, ripple/reveal reporting.
- [x] **Slice 1.2** — Quiescent-frame marking. *(d3e7093)*
  As planned: `render_clipped_quads` gains a `quiescent` parameter
  (`!should_bypass_content_caches`, stashed on the frame builder), `mark_rendered(offset,
  rebuild, quiescent)`, `valid_keys` requires `quiescent`. `ScrollContainerInfo` now carries the
  container's interpolated offset at scene-generation time, so the compositor records the real
  rendered offset. **Discovered & fixed inline:** the settled frame was also stale through the
  *scene fragment* cache — fragments bake positions from the interpolated offset, and nothing
  invalidated them on the settle frame (offsets stop changing, so no `invalidate_key` fires);
  the root fragment then replayed in-motion positions forever. `InterpolatedOffset` now records
  the offset the last scene was `baked` with; `generate_clipped_scene_with_cache` invalidates a
  container's fragments whenever this frame's interpolated offset differs — during motion and
  once more on the settle frame — which is exactly what makes the settle re-render happen at
  the exact rest offset, for cached *and* uncached containers. Frame-sequence tests
  (`content_layer.rs::frame_sequence`): scroll-settle re-renders exactly once at the final
  offset; spring-settle re-renders exactly once; steady state serves the cache.
- [x] **Slice 1.3** — Eviction fix. *(919206d)*
  As planned: `evict_stale` gated on cache non-emptiness, returns the dropped count, doc
  corrected to rebuilds; the blit bind-group cache is cleared whenever eviction drops entries.
  Tests: `cache_evict_stale` (drop count) and
  `removing_last_cached_container_empties_cache` (GPU feature test).
- [x] **Slice 1.4** — Zero-offset interpolation. *(e2252a1)*
  As planned, in both `set_scroll_offset_raw` and `set_scroll_offset_current_raw`; GC in
  `tick_scroll_offsets` retains entries still approaching the origin and drops fully-rested
  ones. Tests: `scroll_to_top_interpolates_like_any_other_offset`,
  `zero_offset_on_never_scrolled_view_is_a_noop`.
- [x] **Slice 1.5** — Direct-walk skip emits descendant infos. *(ea415bb)*
  As planned: `collect_descendant_scroll_containers` mirrors the main walk's position math
  (layout, node transforms, root render transform, effective translation, interpolated offsets,
  visibility culling) and stops at containers in `cached_scroll_keys` like the live walk.
  Test `direct_walk_skip_emits_descendant_scroll_container_infos` reproduces the inner-blit loss
  (verified to fail without the fix) and pins bounds equality with the full walk.

### Phase 2 — Content-space RTTs (behavior-preserving)

The structural change, executed with zero visual difference so the existing golden suite proves
the coordinate transform exact. Refactor rule applies: run goldens before and after every slice.

- [x] **Slice 2.1** — Per-pass text uniforms. *(397fd7c)*
  `TextPipeline`, `StyledTextPipeline`, `VibrantTextPipeline` converted to dynamic-offset slots
  (`write_uniforms(queue, &u) -> offset`, 64 aligned slots, wrap-around counter — matching
  `SdfPipeline::write_frame_uniforms`, which has no explicit per-frame reset either; 64 slots
  because Phase 2.3 spends one per scroll container per pipeline). All 18 call sites converted.
  The pre-existing `create_rtt_uniform_resources` workaround (fresh buffer+bind group per RTT
  pass, in fade-layer and layer-filter text) is deleted — dynamic offsets subsume it. Goldens
  pixel-identical.
- [x] **Slice 2.2** — Text `viewport_offset`. *(f507095)*
  `TextUniforms._padding` → `viewport_offset`; `VibrantTextUniforms` had no padding, so it
  gained a proper `viewport_offset: [f32; 2]` + `_padding` (64 → 80 bytes, WGSL struct updated
  to match). All three vertex shaders subtract it before NDC; the vibrant shader's
  backdrop-sampling `screen_pos` is target-local (`view_pos / viewport_size`) so it stays
  aligned with the backdrop copy in offset targets. All passes send `[0,0]`. Goldens
  pixel-identical.
- [x] **Slice 2.3** — Container-sized scroll RTTs, overscan 0. *(98f9eee)*
  Validation test first as planned: `sdf_viewport_offset_is_crop_equivalent` proves the
  primitive byte-exact (offset render == cropped full render). `scroll_rtt_geometry` maps each
  container to (texture origin floored to physical px, size ceiled) so RTT texels stay aligned
  with window texels — fractional-DPI clip rects resample in the blit exactly as before.
  Phase 0b writes a per-container SDF frame-uniform slot and text slots with the container's
  origin/size; texture reuse is size-checked. Clipping needed **no rect translation anywhere**:
  quads clip in the fragment shader against screen-space rects, so `sdf.wgsl` now maps
  `clip_position` back to content space (`+ frame.viewport_offset`) before the test — a no-op
  for every (0,0)-offset pass. Backdrop regions inside scroll subtrees are shifted into their
  RTT's space up front (before the once-per-frame uniform prep), so blur source UVs, composite
  geometry, and `ScrollRtt` dims all agree; text clips ride the blit window as before. Phase 0c
  samples texture-space `(clip - origin)`. Memory drops from full-window to clip-sized per
  container as a side effect. Goldens pixel-identical.
- [x] **Slice 2.4** — Overscan rendering. *(a3e4765)*
  `ScrollContainerInfo` gains `overscan: [l,t,r,b]` (per-axis margins, factor 1.0, clamped to
  content extent from the current offset; zero on unscrollable axes) and `clip` (bounds ∩
  ancestor clips — the blit destination). Cached containers clip children to the *coverage
  window* (bounds + margins) and deliberately **not** the ancestor chain: overscanned content
  changes window position when blit-scrolled, so ancestor clipping moved to the Phase 0c blit
  dest (`info.clip`), which also fixes the pre-existing skip-frame blits that used unclipped
  bounds. Textures cover the expanded window; `ContentLayerEntry.overscan: f32` →
  `coverage: [f32; 4]`, `mark_rendered` records it, and the coverage-based `is_valid` /
  `needs_offset_rerender` / `source_uv_rect` formulas are written now (still dormant until 3.1/
  3.2). Unit tests: margins at top/mid/bottom of list, near-edge clamping, unscrollable ⇒ zero,
  overscan content surviving culling with the coverage-window group clip. Goldens
  pixel-identical.

### Phase 3 — Blit-scrolling (bug #5's promised design)

- [x] **Slice 3.1** — Per-container validity. *(25b97ff)*
  `ContentLayerCache::valid_keys_for_frame(tree, alpha, rebuild)` is the per-frame decision:
  `is_valid` (now epoch + quiescent + offset-within-coverage) at each container's interpolated
  offset, descendant-offset staleness via the level-based `baked` comparison from slice 1.2
  (a stale descendant offset ⇒ the container's texture holds stale content), and the nesting
  rule as a retain pass (one pass suffices: any ancestor of a removed outer is an ancestor of
  the invalid inner). `should_bypass_content_caches` drops `scroll_offsets_changed`; the settle
  loop in scene generation leaves blit-served containers' `baked` untouched (it must keep
  describing what their fragments hold — the canonical offset). New tree helpers:
  `scroll_views_with_unbaked_offsets`, `view_is_strict_descendant_of` /
  `key_has_strict_ancestor` (keyed-ancestor chain from the scene cache's parent map).
  Behavioral tests, all four from the plan, in `content_layer.rs::frame_sequence`. Between this
  slice and 3.2 the blit shows the canonical window during in-coverage scrolls — no golden
  animates a cached container, and 3.2's moving source rect lands next.
- [x] **Slice 3.2** — Moving source rect. *(95784ed)*
  `source_uv_rect` (logical UV, unsnapped) replaced by the live
  `ContentLayerEntry::blit_source_window`: texture-space physical-pixel window derived from the
  *entry's* recorded canonical offset + coverage (this frame's geometry can't serve blit frames
  — the current offset differs from the canonical one), position delta snapped to whole
  physical pixels (decision 7), `debug_assert!` inside recorded coverage. Phase 0c uses it;
  fresh renders have a zero delta and reproduce the plain crop. **Master invariant test**
  (`blit_scrolled_frame_matches_fresh_render`): a blit-scrolled frame at an integer offset is
  byte-identical (max channel diff 0) to an independent fresh render at the same offset.
- [x] **Slice 3.3** — Settle re-render. *(66eb13c)*
  Implemented as a *level* check rather than the planned edge, and sharper than planned: a
  container at rest (`prev == current` — `scroll_offset_at_rest`) whose position delta from the
  canonical offset is a **fractional** physical-pixel count re-renders once at the exact rest
  offset and re-marks the canonical. Integer-delta rests keep serving — the snapped blit is
  already a 1:1 texel copy, and a wheel-stepped scroll that pauses between events must not
  re-render on every pause. Tests: `fractional_rest_rerenders_exactly_once_at_rest_offset`
  (frame sequence) and `fractional_rest_frame_matches_fresh_render` (GPU: the settle frame
  *and* the cache-served frame after it are byte-identical to an independent fresh render at
  the rest offset).
- [x] **Slice 3.4** — Boundary sweep + frame scheduling. *(8270fb4)*
  `scroll_across_coverage_boundary_matches_fresh_render_every_frame`: a five-step integer sweep
  crossing the coverage boundary asserts *every* frame byte-identical to an independent fresh
  render, and that exactly the crossing frame re-renders — stronger than a stored golden
  ("seamless" as enforceable equality). Frame scheduling: the clipped render path never gates
  on damage, so blit-only frames render whenever scheduled; `scroll_offsets_changed()` is now
  documented as the scheduling signal (its old "renderer bypass" purpose is gone) and
  `scroll_offsets_changed_schedules_blit_only_frames` pins that it raises per change and clears
  once the scene consumes it.

### Phase 4 — Full fidelity in RTTs (bug #3)

Each sub-slice ships with a **cached-vs-uncached equivalence golden**: the same tree rendered
with and without `cache_scroll_content` must match (SSIM via `compute_ssim`, threshold per the
glass-parity precedent; exact compare where the path is resample-free).

- [x] **Slice 4.1** — Stencil groups in RTTs. *(fd866e7)*
  Phase 0b's per-container body restructured into `render_scroll_container_content`: one
  document-ordered dispatch per group (plain pass / backdrop strata / stencil write-then-test),
  reusing the existing stencil pipelines against a transient stencil buffer sized to the RTT
  (the window-sized `clip_stencil_buffer` can't attach to a container-sized color target).
  `BackdropCompositeTarget::ScrollRtt` gained `stencil_test` so backdrop blur inside a
  stencil-clipped group can't spill outside the clip shape. Both `has_stencil` skips removed;
  the old batched `render_clipped_quad_groups_to_target` deleted. **Discovered & fixed inline:**
  the Phase 0c blit treated the RTT's premultiplied fringes as straight alpha (`c·α²` on AA
  edges, visibly darker translucent content) — `source_premultiplied: true` now matches direct
  rendering exactly; the `clipped_backdrop_scroll/single_panel` baseline was re-captured (it
  had recorded the darker composite). Equivalence test `stencil_content_matches_uncached_render`:
  cached vs uncached exact except ±1 fringe quantization and ≤8 binary-stencil edge pixels.
- [x] **Slice 4.2** — Real alpha masks in RTTs. *(9287c29)*
  `render_scroll_container_content` gains a standalone (uncoalesced — re-renders are rare under
  coverage validity) alpha-mask arm mirroring the main pass: content into a pool RTT in
  mask-local space, mask shape written with the feather-in-alpha contract, masked blit into the
  scroll RTT at the origin-translated dest. Rounded clips inside cached containers render
  rounded. Backdrop blur *inside* an alpha-masked group of a cached container renders unblurred
  with a `tracing::warn` naming the workaround (disable `cache_scroll_content`) — the one named
  fidelity gap left in Phase 4. Equivalence test `alpha_mask_content_matches_uncached_render`
  (verified to fail with 848 divergent pixels pre-fix; ≤16 mask-edge pixels post-fix).
- [x] **Slice 4.3** — Vibrant text in RTTs. *(9b3a16c)*
  `let _ = vg;` deleted: Phase 0b now copies the container RTT to the scene scratch texture
  (a texture can't be sampled while it's the render target) and runs
  `render_vibrant_text_instance_range` into the RTT with the container's `viewport_offset` —
  the helper gained that parameter (main-pass callers send `[0,0]`), riding the slice 2.2
  uniforms whose backdrop `screen_pos` is already target-local. The stale doc on
  `render_text_groups_to_target` now says why vibrant isn't handled there (needs
  `&mut Compositor` for the backdrop copy). Test
  `vibrant_text_renders_inside_cached_container` (verified: 0 bright pixels pre-fix). Note:
  no view-tree API produces vibrant text yet (`PositionedText.vibrant` is always `None` from
  layout) — the compositor-level plumbing is complete for when one does.

### Phase 5 — Docs and dead-code cleanup

- [x] **Slice 5.1** — Docs and dead-code cleanup. *(final commit on the branch)*
  Module docs rewritten to the as-built design (canonical offset, coverage, quiescence rules
  1–5, settle re-render, integer-snap blits, full-fidelity re-renders). Both
  `#[allow(dead_code)]`s removed; genuinely dead machinery deleted
  (`needs_content_rerender`, `needs_offset_rerender`, `texture_width/height`) along with its
  tests; `get_mut`/`len` gated `#[cfg(test)]`. Full suite + ignored goldens green.

## Testing strategy

- **Frame-sequence unit harness** (Phase 1): drive (rebuild counter, bypass flags, offsets,
  alpha) through `ContentLayerEntry`/renderer decision logic and assert validity transitions —
  this is the data-pipeline check the review found missing; the existing tests only exercised
  dead code.
- **Pixel-identity through Phase 2**: the entire phase is a refactor; the existing golden suite
  is the proof. Any golden diff in Phase 2 is a bug in the coordinate transform, full stop.
- **Master invariant golden** (Slice 3.2) and **equivalence goldens** (Phase 4): cache on vs
  cache off must match. These are the tests that make "visually invisible" enforceable forever.
- Spring convergence proptest (`spring_step_converges`) must stay green — Phase 1 touches
  interaction-state observation, not spring math.

## Risks / notes for anyone picking this up

- **The deferred-write clobber (Slice 2.1) is the load-bearing prerequisite.** If you skip it
  and give scroll-RTT text passes a different `TextUniforms` value, every text pass in the frame
  renders with the scroll pass's origin. It will look like a text-positioning bug far from the
  cause.
- **Fractional DPI**: coverage, snapping, and source rects are computed in physical pixels;
  logical-pixel offsets multiply by `scale` before snapping. Watch macOS live-resize
  (`set_physical_size` without `resize`) — the cache clear on resize (`compositor.rs:1793`)
  is the protection; don't lose it when target sizing changes in Slice 2.3.
- **Blit bind-group address aliasing** (see project memory): bind groups keyed by texture-view
  stack address go stale when `Arc<ViewTreeTarget>`s drop and reallocate. Slice 1.3 clears the
  cache on eviction; if Slice 2.3 ends up creating per-entry bind groups, own them on the entry
  beside the texture instead (CLAUDE.md invariant) and delete the clears.
- **Engine loop ordering** assumed by Phase 1: events → physics ticks (spring `update`) →
  render. `state_changed` must be observable at render time regardless of whether a tick ran
  between the event and the render.
- **Where the scroll offset lives** (decision 5): hit-test/wheel dispatch should set the offset
  on the `cache_scroll_content` view itself for the blit fast path to engage. Offsets on inner
  wrappers stay correct (snapshot → re-render) but forfeit the optimization; document this on
  `Style::cache_scroll_content` in Slice 3.1.
- The per-frame `valid_keys` `HashSet<String>` clone is measurable overhead with many
  containers; acceptable now, candidate for a later borrow-based API. Out of scope here.
