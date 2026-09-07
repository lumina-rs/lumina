# Scroll Cache Follow-ups: Masked Backdrop Composition + Vibrant Text API

**Status:** COMPLETE on `scroll-cache-followups` (2026-09-07) — all slices landed
**Worktree:** create as `<workspace>/lumina-scroll-cache-followups` (sibling of `lumina` — relative
`path = "../lumina"` deps require it)
**Prerequisite state:** the scroll content-layer cache plan is complete and merged
(`docs/completed/SCROLL_CONTENT_LAYER_CACHE_PLAN.md`, merged at `f69950b`). This plan closes
the two gaps that work named and deliberately deferred.

## Problem

Two follow-ups, one shared theme: finish what the cache plan made *visible but not yet whole*.

1. **Backdrop blur inside an alpha-masked group inside a `cache_scroll_content` container
   renders unblurred.** `render_scroll_container_content`'s alpha-mask arm emits a
   `tracing::warn` (compositor.rs, "backdrop blur inside an alpha-masked group…") and renders
   the backdrop quads as plain translucent quads. This is the one remaining violation of the
   cache's master invariant ("a frame rendered through the cache must be indistinguishable from
   the same frame rendered fresh") — a frosted chip inside a rounded card inside a cached list
   loses its blur exactly when the list opts into caching. Every warn of this shape also erodes
   the compositor's core promise that primitives compose arbitrarily.

2. **No view-tree API produces vibrant text.** The compositor-side plumbing is complete and
   tested end-to-end — `PositionedText.vibrant` routes through the main pass, the feedback
   pass, and (since cache-plan slice 4.3) scroll-container RTTs — but every layout-side
   constructor hardcodes `vibrant: None` (`view_tree_text.rs:302,659`,
   `view_tree_scene.rs:952`, `layer_transform.rs:322`, `types.rs:1122`). The feature is
   reachable only by hand-building `PositionedText` and queueing it directly. There is also a
   path asymmetry lying in wait: when the vibrant pipeline isn't initialized, the simple path
   warns and falls back to plain text (`render/text.rs` "Vibrant text requested but…"), while
   the clipped path hard-errors (`VibrantTextPipelineNotInitialized` from
   `render_vibrant_text_instance_range`).

## Constraint

Same master invariant as the parent plan: `cache_scroll_content` must be visually invisible.
Part A removes the last named exception. Part B's new API must hold that invariant too
(cached-vs-uncached equivalence for vibrant text in scroll containers). Web
(`wasm32-unknown-unknown`) stays first-class; no WGSL changes are expected in either part.

## Part A — Backdrop blur through alpha masks in cached containers

### Why the transforms compose (the insight that unblocks this)

The blocker during the cache plan was "a third coordinate-transform combination": blur
*sources* need scroll-RTT space, blur *composites* need mask-pool space. But the machinery
already splits exactly along that line, and the existing pieces slot together:

- **Source side.** Backdrop regions belonging to scroll-keyed groups are already pre-translated
  into scroll-RTT space (the region-translation loop beside `scroll_rtt_geometry` in
  `render_clipped_quads`), and `build_material_uniforms` already takes per-group source
  dimensions (`group_source_dims` = the container texture size). Sampling the scroll RTT with
  these regions is therefore *already correct* — it's what the plain backdrop-in-scroll arm
  does today.
- **Composite side.** `BackdropCompositeTarget::Rtt { transform }` (an `RttCoordinateTransform`)
  translates composite geometry from "region space" into pool-texture space by subtracting an
  origin and scaling by the pool ratio. Normally region space is window space and the
  transform's `origin` is the window-space mask origin. With regions in scroll space, the *same mechanism* works
  with `rtt_origin = mask_origin_px − scroll_texture_origin_px` — the mask origin expressed in
  scroll-RTT space. No new composite-target variant, no new shader work.

One semantic to state up front because it shapes the tests: **blur inside a cached container is
container-local.** The blur source is the scroll RTT (content rendered so far, in document
order), not the window scene — established and goldened by the existing backdrop-in-scroll path
(`clipped_backdrop_scroll`), and forced by correctness: the scene behind the container moves
independently of scrolled content, so baking it into the cached texture would smear on blits.
For a container with an opaque background fill (the typical case) this is pixel-identical to
the uncached render. For a *translucent* container over page content, the blur inputs genuinely
differ — a pre-existing, documented divergence of the whole backdrop-in-scroll family, not
something this plan introduces or can fix from inside the RTT.

### Changes

1. **Uniform prep** (`render_clipped_quads`, the upfront `build_material_uniforms` loop): a
   group with *both* a scroll key in `scroll_rtt_geometry` *and* an alpha mask currently gets
   the window-space mask transform (`rtt_transform` built from `mask.bounds × scale`) while its
   regions were pre-translated to scroll space — inconsistent, but currently harmless because
   the warn branch never runs the sub-pass. Fix: for that combination build
   `RttCoordinateTransform` with
   `origin = (mask.bounds[0..2] × scale) − scroll_texture_origin` (both f32, may be
   fractional; the scroll origin is the floored value from `scroll_rtt_geometry`) and the usual
   `pool_scale = (tex_w/mask_w, tex_h/mask_h)`. `group_source_dims` stays the container
   texture size (already the case).

2. **Mask arm of `render_scroll_container_content`**: replace the `has_backdrop()` warn with
   per-stratum rendering, mirroring the main alpha-mask arm's structure:
   - content strata → pool-RTT passes with the existing mask-local uniforms slot and
     pool-scaled scissor logic (first pass `Clear(TRANSPARENT)`, then `Load`; keep the
     pre-backdrop explicit clear for a `count == 0` first stratum — the main arm's
     "Alpha Mask RTT Clear (pre-backdrop)" case);
   - between strata → `run_backdrop_sub_pass` with `source = target.view` (the scroll RTT,
     partially composed in document order — same "blur doesn't see this group's own earlier
     strata" approximation the main path has, since its source `clipped_scene_target` also
     lacks them), `source_dims = (target.width, target.height)`, and composite target
     `Rtt { view: pool rtt_view, transform }` with the transform's origin the mask origin in
     scroll space (saturating at 0 — a mask can start inside the overscan margin) and the
     usual pool scale / texture dims;
   - after strata → mask write + masked blit exactly as today.

3. **Delete the warn.** Nothing about this combination is a caveat anymore.

### Out of scope for Part A

- `has_stencil && has_alpha_mask` on one group: the dispatch treats stencil first; whether that
  combination can even be produced by scene generation is a separate question — don't touch.
- Blur-behind-translucent-containers sampling the page (the container-local semantic above):
  pre-existing family-wide behavior; changing it means re-rendering on outer-scene changes and
  belongs to a future "cache validity vs. backdrop provenance" discussion, not here.

### Slice A.1 (one commit) — DONE

Both changes plus the equivalence test; full suite + ignored goldens green. Landed as
`backdrop_blur_inside_alpha_mask_matches_uncached_render`: zero pixels beyond the ±1 fringe
band, falsified first (389 divergent pixels on pre-fix code). The transform is re-based through
`RttCoordinateTransform::in_layer_space`, applied identically by the uniform prep and the mask
arm; the origin is *not* saturated at zero — a mask starting above the coverage window yields a
negative origin, which the f32 composite math handles and which matches the masked blit's
negative `dest_rect`. The same re-basing covers transition-screen subtrees, whose uniform prep
previously used window dimensions as the blur source size.

**Test** (in `tests/features/content_layer_cache.rs`, following the slice 4.1/4.2 pattern): a
rounded (`overflow: hidden` + corner radius → auto-promoted alpha mask) box inside a cached
scroll container, containing a backdrop-blur quad, over *patterned* in-container content (blur
must visibly change pixels — a flat background blurs to itself and proves nothing). The
container has an opaque background fill so the container-local source matches the uncached
scene source. Render cached vs uncached; assert the slice 4.2 tolerance structure (exact except
±1/channel fringe quantization through the premultiply roundtrip, ≤ a handful of mask/SDF-edge
pixels). **Falsify first**: confirm the test fails against current `main` (unblurred content
diverges massively) before landing the fix. Also assert the warn no longer fires (the string is
gone from the source).

## Part B — Vibrant text as a real View API

### Design decisions

1. **The config type moves to the API layer.** `VibrantTextConfig` lives in
   `compositor::state` (`state.rs:834`) because only the compositor ever touched it. A public
   text-styling parameter belongs beside `TextShadow`/`TextOutline` in `api::text_content`
   (layout already reaches into `crate::compositor::VibrantTextConfig` from `types.rs` — a
   dependency direction worth removing while we're here). Move the struct (fields unchanged:
   `primary_color`, `secondary_color`, `lum_min`, `lum_max`, `contrast_boost`; keep the
   defaults), re-export from `compositor` for the internal call sites. Pre-1.0: no shim beyond
   the re-export, and consider whether the name should become `TextVibrancy` to match the
   `TextShadow`/`TextOutline` family — decide at implementation time, renames are free.

2. **API surface** mirrors shadow/outline on `TextContent` (`text_content.rs:820`):
   - field: `pub vibrant: Option<VibrantTextConfig>` beside `shadow`/`outline`;
   - builders: `TextContent::vibrant(config)` plus a zero-argument
     `TextContent::vibrant_auto()` (default config: white-on-dark / dark-on-light) — the
     ergonomic path apps will actually use;
   - `View` passthroughs matching however `shadow`/`outline` are exposed there today.

3. **Threading**: set `vibrant: content.vibrant` at the five `PositionedText` construction
   sites (`view_tree_text.rs:302,659`, `view_tree_scene.rs:952`, `layer_transform.rs:322`,
   `types.rs:1122` — audit each; some are ghost/frozen-copy paths that should carry it, and any
   that legitimately can't should say why in a comment). Scene-fragment caching needs no new
   inputs: vibrancy config changes arrive via rebuilds (visual-hash / epoch invalidation), and
   the *adaptation* is computed per frame on the GPU from the live backdrop.

4. **Pipeline initialization becomes lazy and uniform.** Auto-create the vibrant pipeline the
   first time vibrant text is queued (the same lazy pattern as `sdf_mask_write` /
   `masked_blit`), in both the simple and clipped paths. This fixes the simple-warns /
   clipped-errors asymmetry and deletes the boilerplate: remove
   `Renderer::enable_vibrant_text()` (renderer.rs:1848) and the fallback warn in
   `render/text.rs` — "if examples need boilerplate, the API is wrong," and an opt-in call for
   a style property is boilerplate. Keep `Pipeline::VibrantText` in `PipelineSet` for
   prewarming (avoiding first-use hitching is still a legitimate reason to opt in early).

5. **Scroll-cache interaction needs no new validity inputs.** Inside a cached container the
   vibrant pass samples a copy of the container's own content (slice 4.3), so the baked
   adaptation depends only on in-container content — which already invalidates via the rebuild
   epoch. Outside-the-container scene changes don't feed the adaptation, by the same
   container-local semantic as Part A. State this in the module docs rather than adding
   machinery.

### Slices

- [x] **Slice B.1** — Type move + API + threading. (Landed. Name kept as `VibrantTextConfig`:
  it is the crate-root export the `TextBuilder` API already teaches; `View::text_vibrant` /
  `text_vibrant_auto` follow the `text_shadow` / `text_outline` naming. Only three construction
  sites were real — the `layer_transform.rs` and `types.rs` ones are test fixtures — and exit
  ghosts clone `PositionedText`, so they carry the config without a site of their own. The
  simple-path "warn and fall back" the problem statement describes no longer exists: both paths
  hard-error, so B.2 is lazy init alone.) `VibrantTextConfig` to `api::text_content`
  (compositor re-export), `TextContent.vibrant` + builders + `View` passthrough, the five
  construction sites threaded. Unit tests: config survives `TextContent` → scene generation →
  `PositionedText` (including the scroll-keyed and ghost paths); no GPU needed.
- [x] **Slice B.2** — Lazy pipeline + path symmetry. (Landed. One choke point:
  `accumulate_vibrant_text_instances` is where every path's vibrant instances enter, so
  `CompositorResources::ensure_vibrant_text_pipeline` runs there and in prewarm.
  `enable_vibrant_text()` / `has_vibrant_text_support()` deleted; no sibling repo called them.
  `VibrantTextPipelineNotInitialized` stays as the render passes' invariant check.) Auto-init on first vibrant text in both
  paths; delete `enable_vibrant_text()` and the plain-text fallback; migrate the existing
  vibrant tests off the prewarm boilerplate (including
  `vibrant_text_renders_inside_cached_container`, which currently prewarms by hand).
- [x] **Slice B.3** — Goldens + equivalence + example. (Landed.
  `golden_view_api_text_straddles_boundary` pins a `text_vibrant_auto` label across a dark/light
  split through the View API; `vibrant_text_matches_uncached_render` holds cached-vs-uncached
  equivalence with one bounded divergence — the bilinear backdrop sample on the band-boundary
  row lands a few levels apart between the container copy and the scene copy. Both tests
  falsified first and turned up two real bugs the hand-built-`PositionedText` tests had hidden:
  the vibrant shader multiplied its adapted color by the instance color, so a View's default
  black text color blacked out every glyph (fixed — only instance alpha applies now), and the
  slotted uniform buffers of all four text pipelines used `max(alignment, size)` as their slot
  stride, which misaligns every slot after the first once the struct outgrows the alignment
  (fixed for text, styled text, SDF text, and vibrant text). `vibrant_view_demo` demonstrates the
  View API; verified from its own swapchain capture.) New golden: vibrant text straddling a
  dark/light backdrop boundary adapts across it (this is the feature's actual value — pin it
  visually). Cached-vs-uncached equivalence for vibrant text in a scroll container with an
  opaque fill (uncached samples the blitted scene, cached samples the container copy — equal
  for opaque fills). An example demonstrating the View-level API (per the planning rule: public
  API ⇒ example), verified via the MCP server.

## Testing strategy

- Part A and B.3 both live or die on cached-vs-uncached equivalence — the same enforcement that
  carried the parent plan. Reuse its tolerance vocabulary (±1 fringe quantization; bounded
  SDF-edge flips) and its falsify-first discipline (every equivalence test must be shown to
  fail against pre-fix code).
- B.1 is pure data-pipeline: assert at the `PositionedText` level, not with images
  (validate-assumptions rule).
- Full suite + ignored goldens after every slice, as always. Baseline note: the only known
  non-doctest flake is `test_clipboard_text_roundtrip` (environmental, macOS pasteboard).

## Risks / notes

- **Region uniform ordering (Part A).** `prepare_region_uniforms` runs exactly once per frame,
  upfront; the scroll+mask transform must be computed there, from the same
  `scroll_rtt_geometry` the region pre-translation used. Computing it later (at dispatch time)
  is not an option — the uniform buffer is already written and indices distributed.
- **Fractional mask origins (Part A).** The scroll texture origin is floored to whole physical
  pixels; the mask origin is not. The composite-side `rtt_origin` therefore may be fractional
  in scroll space; `RttCoordinateTransform.origin` is f32 and handles it — the composite
  target now carries that same transform, so there is no separate u32 origin to drift. Build it
  through a constructor beside `alpha_mask_pool_px` so the origin the content pass shifts by
  and the one the composite subtracts stay identical (window-space masks are fine
  because window-space mask origins were already `as u32`-truncated consistently on both
  sides). If it bites, widen the field to f32 — trivially safe, it feeds f32 math immediately.
- **`layer_transform.rs` / ghost paths (Part B).** Frozen exit-ghost text and layer-transform
  copies constructing `PositionedText` should carry vibrancy through, but a vibrant ghost
  samples a backdrop that's mid-animation — visually fine (it adapts live), just verify the
  vibrant instance range bookkeeping handles ghost-only frames.
- **Removing `enable_vibrant_text()` (Part B)** is a public API deletion — grep the sibling
  repos (`lumina-ui`, `lumina-devtools`, examples) for callers before deleting; pre-1.0
  breaking is free but silent compile breaks in siblings are not. Per the worktree rule, don't
  patch siblings from this worktree — note needed follow-ups for post-merge.
- When complete, move this file to `docs/completed/`.
