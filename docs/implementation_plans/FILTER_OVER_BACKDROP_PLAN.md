# Filter Over Backdrop

> **Status:** Slices 1–4 landed — a filtered layer over a backdrop renders correctly in the main
> tree, overlays, and screens, and is pinned by goldens. **Slice 5 is stopped at its decision
> gate** (evidence below); the branch is ready to merge as-is or to continue once decided.
> **Worktree:** `<workspace>/lumina-filter-over-backdrop` (branch `filter-over-backdrop`)
> **Created:** 2026-07-21
> **Repos touched:** `lumina` only
> **Promotes:** `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §7.3 item 1
> (the largest capability gap that plan left: frosted glass *plus* a content
> filter). The design ordering was specified in that plan's §5.5 but never
> built; this plan builds it.

## Problem — the concrete mechanism

The broken case is a **single isolation group that carries both a
`FilterChain` and backdrop regions** — a filtered element whose subtree uses
backdrop blur. (Two *sibling* elements — a filtered view merely overlapping
a separate glass view — already compose correctly via group paint order;
that is not this plan.)

What happens today, traced through `render_clipped_quad_groups`
(`compositor.rs:6836`):

1. Group conversion builds the backdrop strata and regions correctly
   (`compositor.rs:5170–5218`), and the once-per-frame
   `prepare_region_uniforms` call even allocates `RegionIndex` slots for
   them (`:5465–5514`) — but with screen-space uniforms only.
2. The filter arm takes dispatch precedence over every other arm
   (`:7160`, `:7166–7168`), emits
   `tracing::warn!("layer filter over a backdrop region is not supported
   yet (§5.5)…")` at `:7206–7211`, and renders the **whole content range in
   one RTT pass, ignoring the strata** (`:7369–7370`).
3. `run_backdrop_sub_pass` never runs for those regions. The glass quad
   renders as its bare SDF fill over a *transparent* RTT — inside an
   isolation layer there is no scene behind it to blur even if it tried.
4. The strata and their pre-allocated region indexes ride along as dead
   data.

Separately, the **cross-frame cache is structurally wrong** for this case:
`layer_filter_cache_key` (`compositor.rs:414–440`) fingerprints only the
subtree's own content. A backdrop-dependent layer's correct output depends
on the scene behind it, which the key never sees — a cached hit would serve
a stale backdrop forever.

## The specified semantics (LAYER plan §5.5, now normative)

> An element's backdrop effect resolves into its backdrop first; the
> element + content (including that result) is the `filter` input.

Concretely, inside the filter layer's RTT: for each stratum, content below
the backdrop boundary renders first; the backdrop sub-pass blits the
**already-composed scene behind the layer** (paint order guarantees
everything beneath the group is in `clipped_scene_target` by dispatch
time — §7 of the pipeline survey), blurs it, and composites the glass
result **into the filter RTT**; the glass quad's own SDF (border,
glass_fill) then renders in the next stratum on top of it — exactly the
stratum contract the stencil and plain arms already implement
(`:8460–8592`). Only then does the filter chain run over the RTT. A
`filter: blur()` on a frosted-glass card therefore blurs the frost itself,
matching CSS (`backdrop-filter` resolves before the ancestor `filter`
sees the element).

## Architecture decisions

1. **New composite target variant: `BackdropCompositeTarget::FilterRtt`.**
   `run_backdrop_sub_pass` (`backdrop_subpass.rs:301`) already dispatches on
   a target enum; `AlphaMaskRtt` + `RttCoordinateTransform`
   (`backdrop_subpass.rs:71–76, 196–216`) is the plumbing precedent. The
   filter variant differs in two ways: origin = the **padded layer origin**
   (element box minus `chain.spatial_padding()`), and scale is exactly 1:1 —
   the filter RTT is exact-size, unlike the pow2 alpha-mask pool, so no
   scale term. The blit **source** is unchanged (`clipped_scene_target`
   sub-rect, blur-padded AABB); only the composite destination and its
   coordinate transform are new.

2. **The filter arm's Pass 1 becomes per-stratum.** Replace the single
   `content_start()..content_count()` draw (`:7369–7370`) with the stratum
   loop shape from the plain arm (`:8540–8591`): draw stratum content into
   the RTT with `viewport_offset`, run the backdrop sub-pass targeting
   `FilterRtt`, repeat. Groups with a single stratum and no regions (the
   overwhelmingly common case) take the exact current single-pass path —
   this must be a structural no-op for them.

3. **Region uniforms join the existing single upfront call.**
   `prepare_region_uniforms` runs **exactly once per frame**
   (`compositor.rs:5436–5447`; rationale in `backdrop_subpass.rs:16–28` —
   immediate `write_buffer` vs deferred passes). It already iterates filter
   groups and already applies an `rtt_transform` for `has_alpha_mask`
   groups (`:5480–5493`); teach it to apply the filter-RTT transform for
   regions belonging to filtered groups. No second prep call, ever.

4. **Backdrop-dependent layers don't cache (v1).** When
   `gr.has_backdrop()`, set `filter_cache_key = None`: the layer re-renders
   and re-filters every frame, like every other backdrop surface in the
   engine. Correctness first; a scene-region fingerprint or damage-driven
   invalidation is a named follow-up, not a silent assumption. The
   `LayerFilterCache` retirement path (`end_frame(frame, 4)`) needs no
   change — keyless groups simply never enter it.

5. **Drop the warn, keep a narrower one.** The `:7206–7211` warn dies with
   the gap. What remains logged: adaptive vibrancy inside the clipped
   sub-pass is unsupported (`backdrop_subpass.rs:30–35`) — a filtered glass
   element using *adaptive* vibrancy stays a logged sub-gap (see Out of
   scope).

## Reuse map

| Need | Reuse | New |
|---|---|---|
| Strata + regions on filter groups | built by group conversion (`:5170–5218`) — currently dead in the filter arm | consume them |
| Region uniform slots | upfront `prepare_region_uniforms` (`:5436–5524`) | filter-RTT transform arm |
| Blit → blur → composite | `run_backdrop_sub_pass` (`backdrop_subpass.rs:301`) | `FilterRtt` target variant |
| RTT coordinate transform | `RttCoordinateTransform` (alpha-mask arm) | 1:1-scale construction |
| Stratum interleave loop | plain/stencil arms (`:8460–8592`) | adopt in filter Pass 1 |
| Region blur pool | `region_blur_pool.rs` (8 slots, bucketed) | none — existing budget |

## Slices

Each slice compiles clean, existing golden suite passes, one commit; slice
N's completion hash lands in slice N+1's commit (house workflow).

- [x] **Slice 1 — offscreen target transform, filter-layer construction.**
  Built as one variant, not two: `BackdropCompositeTarget::Rtt { view,
  transform }` replaces `AlphaMaskRtt`, because the alpha-mask pool and the
  filter RTT differ only in how their `RttCoordinateTransform` is built
  (`alpha_mask_pool` / `alpha_mask_pool_px` vs `filter_layer`, the latter
  1:1 from the padded layer origin). The transform now also carries
  `target_dims` and re-anchors the composite's `source_rect` on the
  target-space scissor — the effect-free copy pipeline samples through a
  full-viewport UV map, so a screen-anchored rect read the wrong slice of
  the blur inside any RTT (latent in the alpha-mask arm; only the
  displacement path, which addresses through `clip_rect`, was correct).
  Alpha-mask rounding is single-sourced through the pool
  (`AlphaMaskTargetPool::texture_dims_for`; the prep had skipped the pool's
  64 px floor). The filter arm already takes its layer frame from
  `filter_layer`, so Slice 2's uniform transform cannot drift from it.
  Unit tests cover the re-anchoring, both pool constructors agreeing, the
  padded filter frame at HiDPI, and pixel-rect rounding. No sub-pass
  caller for the filter variant yet. Goldens unchanged. → **`af3e6f6`**
- [x] **Slice 2 — uniform prep + cache opt-out.** The upfront prep picks
  the filter-layer transform for a filtered group's regions ahead of any
  inherited alpha mask (the filter arm applies that clip at the composite,
  after the chain); groups inside a scroll or screen subtree keep their
  pre-shifted subtree space until slice 5. `filter_cache_key` is dropped at
  group conversion when the strata carry any backdrop region.
  `tests/visual/filter_over_backdrop.rs`: a filtered glass card records
  neither a hit nor a miss on two frames, while the same card without a
  backdrop misses then hits. → **`3db345f`**
- [x] **Slice 3 — per-stratum filter Pass 1, warn removed.** The filter
  arm's Pass 1 walks the strata: content, then `run_backdrop_sub_pass` into
  the layer through `BackdropCompositeTarget::Rtt`, then the next stratum;
  an empty first stratum (a glass card is usually its group's first quad)
  clears the layer before the composite, and a text-only layer still gets
  its clear. Single-stratum groups take exactly the old single pass — every
  existing layer-filter, gel, clipped-backdrop and parity golden unchanged.
  Two goldens, each a control card beside the same card under
  `filter: blur(4)`, with text beneath and labels above:
  `filtered_dark_glass_card` (`glass_regular_dark()`, the material
  composite path) and `filtered_light_frost_card` (a plain 20 px Kawase
  frost, the effect-free copy path whose UV re-anchoring slice 1 fixed —
  the checkerboard under the filtered card lines up with the grid around
  it). Relationship assertions: both cards frost the checkerboard; the
  filtered card's smear into the 2–12 px band beyond its edge deviates from
  the known checkerboard by more than twice the control's.
  *Found on the way, not fixed here:* a Gaussian backdrop region silently
  runs as Kawase until something creates `blur_pipeline` — the harness's
  rich set and the Renderer's default set omit it (it is opt-in via
  `enable_all_blur_algorithms`), but the filter arm creates it lazily, so
  the first filtered group in a process flips every later Gaussian
  backdrop from Kawase to true Gaussian. Frame-order-dependent output;
  see Out of scope. → **`dffa02d`**
- [x] **Slice 4 — ordering + z-band pins.** Golden
  `layer_strata_interleave`: one filtered layer holding a red quad beneath a
  frosted card and a blue quad above it, each reaching past the card. The
  red survives the chain where bare and sits under the frost composite
  where covered; the blue draws on top of the composite unattenuated. A
  behavioral test with text pins the z-band contract: a label below the
  card's z is covered by the (opaque) frost, a label above paints crisp on
  top, and swapping the two swaps the outcome. *Semantics pinned, not
  extended:* a backdrop inside the layer samples the scene behind the
  layer, so the red beneath the card is covered at the frost's opacity
  rather than blurred into it — see Out of scope. → **`b03f77f`**
- [ ] **Slice 5 — scroll-subtree filtered glass.** Scroll-internal backdrop
  regions are pre-shifted into RTT space (`:5399–5434`) and their sub-pass
  source is the scroll RTT, not the scene. Wire source selection to follow
  where the group's content renders; golden inside a scroll container.
  *Decision gate at slice time:* if the source plumbing proves to need more
  than the transform threading above, stop, present the evidence, and
  decide promotion-vs-logged-deferral explicitly — do not absorb a
  half-built third coordinate space silently.

  **Gate reached — stopped.** The premise ("wire the source to follow the
  content") assumed the scroll phase renders filtered groups through the
  same arm as the main phase. It does not. Phase 0b renders each cached
  container through `render_groups_to_layer_target`, whose arm chain is
  stencil / alpha-mask (which explicitly excludes `filter.is_some()`) /
  backdrop / plain — there is no filter arm, so a filtered group inside a
  scroll container falls into the plain arm and **renders with its filter
  dropped**, with no warn. Measured (a 100×80 opaque red card under
  `filter: blur(6)`, edge ramp = pixels between 15 % and 85 % across the
  left edge on a white cell): 14 px in the main tree, **0 px inside a
  scroll container**, interior `(255, 26, 26)`. This predates this plan and
  has nothing to do with backdrops; it is not recorded in
  `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §7.3 or either scroll
  cache plan.

  So "scroll-subtree filtered glass" needs, in order: (1) a filter arm in
  the layer-target renderer — the main arm's ~500 lines, or a refactor that
  lets one arm target either the scene or a container texture, taking the
  target's origin into account at the final composite (the main arm
  composites at window coordinates, correct only because its target is the
  window); (2) the backdrop threading this slice was scoped for, which on
  top of (1) is small: the sub-pass source becomes the container texture
  and the layer transform's origin is taken relative to the container's.
  Options:
  - **Promote:** a plan of its own — "filters inside cached scroll
    containers" — with (1) as its substance and this slice's (2) as its
    last step. The right fix; not a slice of this plan.
  - **Log and close:** merge slices 1–4 now, record the dropped filter as
    an open gap (a `tracing::warn` at the plain-arm fallback would make it
    visible), and leave (2) attached to whichever plan does (1).
  Recommendation: log and close this plan; open the follow-up. The
  capability this plan set out to build is complete and pinned in every
  phase that has a filter arm.

## Hard constraints (from the pipeline survey — violate none)

- `prepare_region_uniforms` **once per frame**; new uniforms join that call.
- No new raw writes to shared per-frame `InstanceBuffer`s — the filter RTT
  pass draws already-uploaded ranges; the sub-pass uses its own buffers.
- **Fresh bind groups** for any pooled/recycled texture view the new path
  samples — the blit bind-group cache keys on view stack addresses and
  serves stale groups on pool reuse (known Phase-C hazard; cache cleared at
  `:6218–6228`).
- Per-RTT uniform slices so multiple filtered groups coexist under deferred
  writes (`:7326–7334` pattern).
- Premultiplied-alpha discipline through blur and composite (§5.5/§5.8 —
  non-negotiable).
- Pool budgets hold: 12 filtered groups/frame, 8 region-blur slots; a
  filtered glass card consumes one of each, no new pools.

## Out of scope (tracked, not silently dropped)

- **Filter nesting composition** — §7.3 item 5. Nested filters split into
  independent sibling layers (`view_tree_scene.rs:700–713`, pinned by
  `nested_filter_splits_into_independent_sibling_layers`). It shares a
  missing primitive with this plan — *compositing an already-resolved layer
  into a filter RTT before the chain runs* — and the `FilterRtt` composite
  built here is deliberately the first half of that primitive. Closing
  nesting additionally needs the §5.4 depth-stack walk; it stays its own
  future plan, now cheaper.
- **Vibrant text inside filters** — §7.3 item 3; samples the live backdrop,
  stays unfiltered and logged.
- **Adaptive vibrancy in the clipped sub-pass** — pre-existing sub-gap
  (`backdrop_subpass.rs:30–35`), orthogonal to this plan.
- **Backdrop-dependent filter caching** — decision 4's follow-up; needs a
  scene-region fingerprint or damage signal. Named here so it survives as
  more than a session memory.
- **A backdrop inside an offscreen layer does not see its own layer's
  lower strata.** The sub-pass source is `clipped_scene_target` for the
  filter arm — and already for the alpha-mask pool and scroll-RTT arms — so
  a glass card over a sibling in the same layer covers the sibling at the
  frost's opacity instead of blurring it, while the same pair in a plain
  scene-target group blurs correctly (the sibling is in the scene by then).
  The missing primitive is a sub-pass source of *scene ⊕ layer-so-far*: blit
  the scene sub-rect into the blur slot, premult-composite the layer RTT's
  matching sub-rect over it, then blur — one extra pass per region, shared
  by all three RTT arms. Pinned as-is by `layer_strata_interleave`.
- **Gaussian backdrops degrade to Kawase until a blur pipeline exists.**
  Both the auto executor and `run_backdrop_sub_pass` fall back to Kawase
  when `resources.blur_pipeline` is `None`, without logging. The default
  `Renderer` set and the harness's `PipelineSet::rich()` do not create it;
  the layer-filter arm does, lazily, on first use. A frame that renders a
  Gaussian backdrop before its first filtered group gets Kawase, the next
  frame gets Gaussian, and the two differ visibly at small radii (two
  Kawase iterations barely soften an edge where σ = 12 px would flatten a
  20 px checkerboard). Proper fix: derive the frame's required pipelines
  from its regions (`BackdropConfig::required_pipelines`) and ensure them
  before the first sub-pass, or log the degrade. Surfaced while building
  slice 3's light-frost golden; that golden uses Kawase so it cannot
  depend on warm-up order.
