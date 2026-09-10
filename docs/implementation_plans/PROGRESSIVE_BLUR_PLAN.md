# Progressive Blur — Implementation Plan

**Status:** IMPLEMENTED, all phases (branch `progressive-blur`, 2026-09-10).
**Date:** 2026-09-10.

> **As-built deltas from the plan below:**
> - **σ ↔ level model.** The plan's `σ_k ≈ SIGMA_PER_LEVEL · (2^k − 1)` did not survive
>   measurement. The shipped model is in *variance*: level `l ≥ 1` blurs with
>   `PYRAMID_VARIANCE_SCALE · (7·4^l / 12 − 1/4)` px², derived from the 5-tap kernel's
>   bilinear half-texel straddling (`0.75` texel² per axis per step, summing to
>   `(4^l − 1)/4`) plus the cubic B-spline reconstruction's `4^l / 3`. Between integer
>   levels the resolve mixes two images, and a mix of normalised kernels has the mix of
>   their variances, so σ → LOD is piecewise linear in σ². Measured per-level scales
>   were 0.958, 0.985, 0.998, 0.986, 1.004, 0.974 (levels 1–6); the constant is pinned at
>   their mean, **0.984**, by `pyramid_levels_match_the_variance_model_within_the_pinned_scale`.
> - **Level 0 is read exactly**, not bicubically: a B-spline through level 0 would soften
>   by ~0.58 px and break acceptance criterion 2. The floor sample switches to a plain
>   texel-centre fetch when the level is 0.
> - **Pool budget** is expressed as `MAX_FILTERED_GROUPS × TARGETS_PER_GROUP` and the
>   exhaustion warning names the group budget; the plan's "fix the comment" became a
>   named constant.
> - **Fitted σ at ramp value 1** (criterion 1): 1.98 / 4.01 / 7.93 / 15.9 / 31.7 for
>   σ = 2 / 4 / 8 / 16 / 32, within 2% everywhere; the separable Gaussian reference
>   itself fits 1.98 / 3.94 / 7.90 / 15.8 / 31.4 on the same bar. Test tolerance is 5%.
> - The resolve uniform block carries `variance_scale` so the calibration test can drive
>   the model at `1.0` and measure; the compositor always passes the constant.
> - **Phase 4 as built.** The ramp lives on `BackdropConfig` (not `BackdropRegion`), because
>   a style's backdrop reaches the region through the synthesised `QuadMaterial` and
>   `BackdropConfig::from_material`; `QuadMaterial` grew a `backdrop_ramp: vec4` (528 → 544
>   bytes, WGSL mirror included) with two flag bits for "ramp set" / "radial". The region
>   pool's array A gains a mip chain on the first ramped region (`ensure_mip_levels`, a
>   pool-key swap like a resize; B stays single-level) and the arrays are never shrunk
>   back. Both dispatch sites — the clipped sub-pass and the render-plan executor — share
>   one `pyramid_blur` helper; the plan carries a `ProgressiveBackdrop` (ramp, region UV box
>   inside the target, σ in target pixels) so the executor needs no geometry of its own, and
>   the blur cache compares it. σ is converted to target pixels by the geometric mean of
>   the two axes' stretch, the same isotropic approximation the uniform passes make.
>   `Pipeline::MipPyramid` prewarms the backdrop pyramid; otherwise it is built on first use.
> - **Adjacent fix.** `Style::paints()` ignored `backdrop`, so a view carrying only a
>   backdrop filter emitted no quad and the example's transparent toolbar drew nothing. A
>   backdrop now counts as painting, matching CSS `backdrop-filter` on a transparent box.
**Consumer:** the fold-transition blur in the lumina-ui iPhone-Duo capability demo (a live UI
subtree whose blur ramps from sharp to soft across a moving line), and the iOS-style
progressive blur under toolbars and tab bars that sit over scrolling content.

> Reference being matched: Apple's iPhone Duo product viewer renders the phone's UI to a
> mipmapped offscreen texture and, per pixel, samples it at a level of detail proportional
> to the pixel's distance from the fold line, with bicubic reconstruction between the two
> nearest levels. The blur radius therefore varies continuously across the surface. CSS has
> no equivalent; web implementations stack several `backdrop-filter` layers under gradient
> masks. Core Animation exposes the effect only through a private variable-blur filter.

---

## 1. Summary

Every blur in the engine takes one scalar sigma per pass: the separable Gaussian
(`blur.wgsl:86`, `radius = ceil(sigma * 3)`), Kawase, DualFilter, backdrop, drop shadow.
No shader binds a mask or a radius map, and no render target in the engine carries more
than one mip level. A blur whose radius varies per pixel cannot be expressed.

This plan adds `Filter::ProgressiveBlur { sigma, ramp }` to the layer-filter chain. The
filtered subtree already renders to an offscreen target; the new segment builds a mip
pyramid on that target with a downsample pass per level, then a resolve pass computes a
ramp value per pixel, maps it to a fractional level of detail, and reconstructs bicubically
from the two nearest levels. Cost is one 1.33× downsample chain plus eight bilinear taps per
output pixel, independent of the blur radius. The same two passes later serve the backdrop
path (§8, Phase 4), which is where the toolbar use case lives.

The blur is defined in the same units as `Filter::Blur`: at ramp value 1 the output matches
`Filter::Blur(sigma)`; at ramp value 0 it is the unblurred source.

---

## 2. Verified inventory (2026-09-10)

All line numbers checked today against `main`.

**Filter model — `src/api/filter.rs`.**
`Filter` (`:46-81`) is `Copy`; a new variant must hold only fixed-size fields.
`as_color_matrix` (`:87-99`) returns `None` for the spatial arm; `is_spatial` (`:103`);
`sigma` (`:111-117`) has a wildcard `_ => None`; `hash_params` (`:126-161`) is exhaustive.
`FilterChain::segments` (`:272-305`) folds colour runs and emits one `FilterSegment` per
spatial op, with a wildcard `_ => {}` at `:284-298` that silently drops unknown spatial
variants. `spatial_padding` (`:318-341`) adds 3σ per side for `Blur`, also with a wildcard.
`FilterSegment` (`:358-373`) is `Copy`: `Color`, `Blur(f32)`, `DropShadow { .. }`.
A second exhaustive hash lives in `Style::visual_hash` → `hash_filter`
(`src/api/style/style.rs:3228-3261`). `lerp_filter_chain` (`style.rs:3221-3223`) swaps
chains discretely at `t < 0.5`; no filter op interpolates today.

**Style → region → scene.** `Style::filter` (`style.rs:216`, builder `:1562`) becomes a
`FilterRegion { chain, bounds }` (`src/layout/types.rs:67-73`, bounds in logical px) at
`src/layout/view_tree_scene.rs:863-881`. An element's own filter replaces an inherited one;
nested filters are independent siblings (pinned by
`nested_filter_splits_into_independent_sibling_layers`). The region rides on every quad
tuple and, for glyphs, as `filter_layer: Option<u64>` (`:1119`).

**Compositor.** The chain runs inline in `Compositor::render_clipped_quads`, arm starting at
`src/compositor/compositor.rs:7531`. `RttCoordinateTransform::filter_layer`
(`src/compositor/render/backdrop_subpass.rs:132-144`) turns bounds plus `spatial_padding`
into physical origin and target size. Three exact-size targets (`rtt`, `ping`, `pong`) come
from `ViewTreeTargetPool::acquire_exact` (`src/compositor/resources.rs:203-231`), which
matches on `(width, height)` only. `ViewTreeTarget::new` (`resources.rs:44-71`) hardcodes
`mip_level_count: 1`, usage `RENDER_ATTACHMENT | TEXTURE_BINDING`, and one default view.
Pass 2 ping-pongs over `[rtt, ping, pong]` with `(i + 1) % 3` rotation (`:7846-8006`); the
match on `FilterSegment` is exhaustive, so a new segment is a compile error there. Pass 3
composites through `PremultCompositePipeline` (`blit.wgsl` `fs_premult_composite`) with
premultiplied blending (`:8047-8100`). The result persists in `LayerFilterCache`
(`src/compositor/layer_filter_cache.rs:53-66`, `max_live 32`, aged 4 frames at
`compositor.rs:6114`) under `layer_filter_cache_key` (`clip_planning.rs:297-326`), which
hashes chain params, size, scale, and element-relative quad content.

`POOL_CAPACITY = 12` (`compositor.rs:7551`) is passed as `max_active`, which counts
*targets*. Each filtered group takes three, so the real budget is four filtered groups per
frame; the comment at `:7548-7550` says twelve.

**Blur passes — `src/backend/pipelines/blur.rs`.** `BlurUniforms { direction, texel_size,
sigma, gamma_space }` (`:16-27`), `BlurPassParams` (`:40-53`). Group 0 is one fragment
uniform buffer; group 1 is a filterable texture plus a filtering sampler. Uniform buffer
and both bind groups are created fresh per encode (`:270`) because wgpu's deferred writes
would clobber a shared buffer across passes in one encoder (`:57-67`). The sampler
(`:170-178`) uses `mipmap_filter: Nearest`; so does every other post-process sampler
(`color_matrix.rs:215`, `blit.rs:369`, `drop_shadow.rs:207`, `kawase.rs:222`,
`dual_filter.rs:323`). Gamma handling: `BlendSpace::effective_filter_space(...)` picks
gamma-encoded or linear averaging (`:263-269`), decoded per tap in the shader
(`blur.wgsl:60-83`).

**Pyramids.** `dual_filter.rs` builds a pyramid of *separate* single-mip textures
(`MipPyramid { levels: Vec<MipLevel>, base_size }`, `:79-82`, `MAX_MIP_LEVELS = 5`, `:38`)
with a 5-tap downsample (`dual_filter.wgsl:55-68`) and a 9-tap tent upsample. The only
mipmap generator, `textures.rs:1348-1387`, is CPU-side Lanczos over `&[u8]` and private;
it cannot serve a render target. Mip-chained textures exist only for uploaded images
(`textures.rs:507`, `:2529`) and are sampled through `mipmap_sampler` (`:245-257`,
`mipmap_filter: Linear`, anisotropy 16).

**WebGPU constraint.** `textureSample` needs uniform control flow; `textureSampleLevel`
does not, and the engine already relies on that (`sdf.wgsl:251`, `:2197`). A per-pixel
sigma cannot drive the Gaussian loop bound (`blur.wgsl:86`), which is the concrete reason
the mip-LOD formulation is the right shape, not a preference.

**Tests.** `tests/visual/layer_filter.rs` uses `CompositorTestHarness` (`W = H = 80`,
`SIGMA = 4.0`), builds `ClippedQuadGroup`s by hand, and goldens through
`render_clipped_groups_and_compare("layer_filter/<name>", ...)`. Pass-level proofs sit
beside it (`premultiplied_blur.rs`, `premult_composite.rs`, ...). The house pattern is one
pass-level proof plus one integration golden per segment type.

**Entry points.** `Style::filter` is honoured only by the View/Style scene walk
(`view_tree_scene.rs:864`). `Quad::to_instance` never reads it; hand-built groups passed to
`render_clipped_quads` are a test seam, not an API. The whole-frame output filter
(`Compositor::set_output_filter`, `:1815`) folds colour ops only and drops spatial ones.

---

## 3. Design decisions

**D1 — A filter segment, not a mask.** The masks plan's Phase 2 (`MASKS_IMPLEMENTATION_PLAN.md:302-458`)
describes a per-quad texture mask with a `blur_radius`, living on `QuadMaterial` inside the
SDF shader. A progressive blur is a per-layer post-process: the ramp selects a level of
detail, not a coverage. The two share an authoring gesture (a ramp across the element) and
should share the ramp *type* (§4, `BlurRamp`), not plumbing. Neither exists yet; this plan
lands the ramp type, and the masks plan adopts it when it starts.

**D2 — Mip pyramid plus fractional-LOD resolve, not banded Gaussians.** N banded
`Filter::Blur` layers cost N × (RTT + two separable passes) and each band is a hard edge
softened only by a feather. The pyramid costs one chain (Σ 1/4ᵏ ≈ 1.33× the base area) and
one resolve pass, is radius-independent, and is continuous by construction. The same shape
is what closes deferral 4 of the layer-filter ledger (DualFilter for large σ) for the
uniform case later.

**D3 — Bicubic reconstruction from the two nearest levels.** Hardware trilinear from a
box-downsampled chain shows the bilinear diamond pattern at high levels. Four bilinear taps
per level arranged as a cubic B-spline (Sigg & Hadwiger's trick) give a smooth
reconstruction for eight taps total. This matches the reference and is the difference
between "blurry" and "soft".

**D4 — The ramp is linear in sigma, and matches `Filter::Blur` at its top.** Designers say
"blur from 0 to 20 px". The level of detail is derived from sigma per pixel
(§4), so `ProgressiveBlur { sigma: 20.0, .. }` at ramp value 1 renders within tolerance of
`Blur(20.0)`. The reference ramps linearly in LOD instead; a `TimingFunction` on the ramp
(out of scope, §9) recovers that curve.

**D5 — The chain's targets become mip-capable when the chain needs it.** If any segment is
a `ProgressiveBlur`, all three ping-pong targets are allocated with the pyramid's level
count. Memory rises by a third for those groups and no extra blit is needed; the rotation
at `compositor.rs:7846` is untouched. The alternative, a dedicated mipped target with a copy
in, adds a pass and a fourth target.

**D6 — Premultiplied throughout.** The layer path is premultiplied end to end (§5.8 of the
layer-filter plan). Averaging premultiplied colour in the downsample is correct by
construction; there is no fringe to fix. Gamma discipline follows `blur.wgsl`: the chain's
`filter_space` decides whether taps are decoded to linear before averaging.

**D7 — Interpolable.** The fold demo animates the ramp position every frame. `Filter` is
`Copy`, so `lerp_filter_chain` gains a same-shape path: chains of equal length whose ops
pairwise share a variant lerp field-wise (`Blur`↔`Blur`, `ProgressiveBlur`↔`ProgressiveBlur`,
`DropShadow`↔`DropShadow`); everything else keeps the midpoint swap. An animating ramp is a
cache miss per frame, as it must be.

**D8 — View/Style only.** Same reach as every other layer filter (§2, entry points).

---

## 4. The math

### Ramp

```rust
/// Where across the element the blur ramps from sharp (0) to `sigma` (1).
/// Coordinates are fractions of the element's layout box; the padding halo
/// outside it extrapolates and clamps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BlurRamp {
    /// Ramp value = projection of the pixel onto the `from → to` segment, clamped to [0, 1].
    Linear { from: [f32; 2], to: [f32; 2] },
    /// Ramp value = (distance from `center` − `inner`) / (`outer` − `inner`), clamped.
    /// Radii are fractions of the element's larger side.
    Radial { center: [f32; 2], inner: f32, outer: f32 },
}
```

`Linear { from: [0.0, 1.0], to: [0.0, 0.0] }` is the toolbar case (sharp at the bottom,
soft at the top). The reference's symmetric wipe is two elements, or a later `Mirror`
flag; not v1.

Per fragment, in the resolve shader, with `p` the pixel centre in element-fraction space
(the CPU precomputes the padding offset and element size into the uniforms so the shader
does one affine step):

```
t_linear = clamp(dot(p − from, to − from) / dot(to − from, to − from), 0, 1)
t_radial = clamp((length((p − center) · aspect) − inner) / (outer − inner), 0, 1)
```

`aspect` scales the fraction space back to isotropic pixels so radial rings are circles.

### Sigma to level of detail

Level `k` of the pyramid is the base downsampled `k` times by the 5-tap kernel. Its
blur is close to a Gaussian of `σ_k ≈ SIGMA_PER_LEVEL · (2^k − 1)` physical pixels. The
constant is **measured in Phase 1**, not assumed: render a 1-px-wide bar through the pyramid
at each level, fit a Gaussian, and take the least-squares constant across levels 1..7
(expected between 0.45 and 0.65). It becomes `pub const SIGMA_PER_LEVEL: f32` next to
`MAX_PROGRESSIVE_LEVELS`.

```
σ(p)   = t(p) · sigma · scale                       // physical px
lod(p) = log2(σ(p) / SIGMA_PER_LEVEL + 1)            // inverse of σ_k above
lod(p) = min(lod(p), levels − 1)
```

`sigma` is clamped to `MAX_PROGRESSIVE_SIGMA = 64.0` logical px at the builder, matching
`MAX_MASK_BLUR_RADIUS`. `MAX_PROGRESSIVE_LEVELS = 8` (level 7 ≈ σ 60–80 physical px). The
actual level count is `min(MAX_PROGRESSIVE_LEVELS, floor(log2(max(w, h))) + 1)`.

### Reconstruction

```
l0 = floor(lod), l1 = l0 + 1, f = fract(lod)
c  = mix(bicubic(tex, uv, l0), bicubic(tex, uv, l1), f)
```

`bicubic(tex, uv, level)` uses `textureDimensions(tex, level)` for the level's texel size
and four `textureSampleLevel` taps at the B-spline offsets. All samples are unconditional;
the shader has no branches on per-fragment data. The sampler is a new one with
`mipmap_filter: Linear`, `ClampToEdge`; clamping is why the transparent padding halo is
sufficient and no 1.2× overdraw is needed.

### Padding

`spatial_padding` for `ProgressiveBlur { sigma, .. }` is `3 · sigma` on all four sides,
identical to `Blur(sigma)`. Tightening the side where the ramp is 0 is a later
optimisation and would couple padding to the ramp's orientation.

---

## 5. Implementation phases

### Phase 1 — Pyramid and resolve passes (GPU, no public API)

New module `src/backend/pipelines/mip_pyramid.rs`:

```rust
pub struct MipPyramidPipeline { /* downsample + resolve pipelines, layouts, samplers */ }

pub struct PyramidTarget<'a> {
    pub full_view: &'a wgpu::TextureView,      // all levels, for the resolve sampler
    pub level_views: &'a [wgpu::TextureView],  // one single-level view per mip, attachable
    pub width: u32, pub height: u32,
}

pub fn encode_downsample_chain(&self, encoder, target: &PyramidTarget, filter_space: BlendSpace);
pub fn encode_resolve(&self, encoder, source: &PyramidTarget, target: &wgpu::TextureView,
                      params: ResolveParams);

#[repr(C)] #[derive(Pod, Zeroable, Clone, Copy)]
pub struct ResolveUniforms {
    pub ramp_a: [f32; 4],     // Linear: from.xy, to.xy   | Radial: center.xy, inner, outer
    pub element: [f32; 4],    // origin.xy of the element inside the RTT (px), size.xy (px)
    pub sigma_px: f32,        // sigma · scale
    pub max_lod: f32,         // levels − 1
    pub ramp_kind: u32,       // 0 Linear, 1 Radial
    pub gamma_space: u32,
}
```

Shaders: `mip_pyramid.wgsl` with `fs_downsample` (the 5-tap kernel from
`dual_filter.wgsl:55-68`, lifted rather than referenced so the two pipelines can diverge)
and `fs_resolve` (ramp, LOD, bicubic). Both keep the blur pipelines' per-encode buffer and
bind-group discipline (`blur.rs:57-67`).

Targets: `ViewTreeTarget` gains `mip_levels: u32` and `level_views: Vec<TextureView>`;
`ViewTreeTarget::new` becomes `new(device, format, width, height, mip_levels)` with the
existing callers passing `1`. `ViewTreeTargetPool::acquire_exact` matches on
`(width, height, mip_levels)`. A single-level target's `level_views` holds one view equal
to today's default view, so nothing else changes.

Calibration: a `#[ignore]` GPU test renders a 1-px bar through the chain, fits σ per level,
and asserts the fitted constant is within 5% of `SIGMA_PER_LEVEL`. The constant is set from
this test's first run and the assertion pins it.

Proof tests (`tests/visual/mip_pyramid.rs`): level 0 of the resolve at `sigma_px = 0`
equals the source to 1 LSB; a full-ramp resolve at `sigma_px = 4 · scale` matches
`BlurPipeline` H+V at the same sigma to within 2% of pixels differing by more than 2 LSB
(the tolerance the calibration allows); a horizontal ramp shows strictly non-increasing
local variance from the sharp side to the soft side.

### Phase 2 — Public API and chain plumbing

- `Filter::ProgressiveBlur { sigma: f32, ramp: BlurRamp }` with builder
  `Filter::progressive_blur(sigma, ramp)` clamping `sigma` to `[0, MAX_PROGRESSIVE_SIGMA]`.
- `BlurRamp` in `src/api/filter.rs` with `BlurRamp::vertical()` (bottom sharp, top soft),
  `horizontal()`, `linear(from, to)`, `radial(center, inner, outer)`.
- Every match in §2's filter model: `as_color_matrix` spatial arm, `is_spatial`, `sigma`
  (returns `Some(sigma)`), `hash_params`, `segments` (emits
  `FilterSegment::ProgressiveBlur { sigma, ramp }`), `spatial_padding`, and
  `style.rs::hash_filter`. The two wildcards at `filter.rs:284-298` and `:320-338` are
  replaced by exhaustive matches so the next variant cannot vanish silently.
- `lerp_filter_chain` same-shape path (D7).
- Re-exports through `src/api/mod.rs` and `src/lib.rs` (types only; already exported).

### Phase 3 — Compositor integration

In the arm at `compositor.rs:7531`:

- `chain.needs_pyramid()` (any `ProgressiveBlur`) selects the level count and passes it to
  the three `acquire_exact` calls (D5). Level count is computed once from `(rtt_w, rtt_h)`.
- Pass 1 renders into `level_views[0]` of `rtt`; blur and colour passes bind
  `level_views[0]` of their source and target, so they are unchanged in behaviour.
- New `FilterSegment::ProgressiveBlur` arm: `encode_downsample_chain(cur)`, then
  `encode_resolve(cur → (cur + 1) % 3, level 0)` with `ResolveUniforms` built from
  `RttCoordinateTransform::filter_layer` (element origin = padding, size = bounds × scale).
- Cache persist and pass 3 read level 0; unchanged.
- Fix the `POOL_CAPACITY` comment to state the real budget (four groups) and add a
  `tracing::debug!` at the acquire-failure site naming the group count, so the budget is
  observable (see `feedback_tracing_instrumentation`).

Goldens in `tests/visual/layer_filter.rs`: `layer_filter/progressive_blur_vertical`
(gradient bar plus text, vertical ramp), `layer_filter/progressive_blur_radial`, and a
cache test asserting a static ramp hits on the second frame while a changed ramp misses.

### Phase 4 — Backdrop ramp (toolbar case)

`BackdropRegion` gains `ramp: Option<BlurRamp>` (builder `with_ramp`). In
`region_blur_pool.rs`, when a ramp is set the region's A/B textures are acquired with
pyramid levels and pass 2 runs `encode_downsample_chain` + `encode_resolve` in place of the
Kawase/Gaussian/DualFilter passes; pass 3 composites the result exactly as today. `Style`
exposes it as `backdrop_ramp(BlurRamp)` next to `backdrop(blur)`. Golden
`backdrop/progressive_toolbar`. This phase is gated on Phase 3 shipping and on re-verifying
the region pool's texture lifecycle (`region_blur_pool.rs:381, 559, 576, 756`) at the time,
since the pool has its own bucketed reuse.

### Phase 5 — Example and consumer

`examples/effects/progressive_blur.rs` in lumina: a photograph with a caption under a
vertical ramp, and a slider-driven `Linear` ramp sweeping across a text block. The Duo fold
demo lives in lumina-ui and depends additionally on `SCROLL_TIMELINE_PLAN.md` for its
scroll-driven variant.

---

## 6. Acceptance criteria

1. `ProgressiveBlur { sigma, ramp }` at ramp value 1 matches `Blur(sigma)` within the
   Phase 1 tolerance for `sigma ∈ {2, 4, 8, 16, 32}` at scale 1 and 2.
2. At ramp value 0 the output equals the source to 1 LSB.
3. Local variance is monotone along a linear ramp (no banding visible at 8-bit; the golden
   is inspected, per `feedback_verify_images_numerically`, with a per-row variance scan).
4. Text inside the filtered subtree is blurred by the ramp (golden with text).
5. A static ramp costs one layer render; the second frame is a cache hit.
6. Frame cost for a 1000×800 logical layer at scale 2 stays under 1.5 ms on the reference
   GPU, measured with `get_frame_stats`, and does not depend on `sigma`.
7. The WebGPU target compiles the shader: no `textureSample` under non-uniform control
   flow; verified by the wasm build of the example.
8. CI goldens reproduce under lavapipe (see `ci_golden_lavapipe_repro`); uniform structs are
   16-byte multiples with explicit padding.

---

## 7. Risks

- **Calibration drift across kernels.** `SIGMA_PER_LEVEL` is a property of the 5-tap
  downsample plus bicubic reconstruction. Changing either later silently breaks criterion 1;
  the calibration test exists to catch that.
- **Non-power-of-two dimensions.** Each level is `max(1, floor(d / 2))`; odd sizes drift by
  half a texel per level. At level 7 this is under 1% of the layer width and is invisible
  after the blur, but the bicubic offsets must use the *level's* dimensions, not the base
  size divided by `2^k`.
- **Target budget.** Pyramids do not change the target count, but a mipped 1000×800
  `Rgba16Float` target is 4.3 MB rather than 3.2 MB. Four groups per frame is the existing
  ceiling; the comment fix in Phase 3 makes it visible.
- **HDR path.** Under HDR the layer format is `Rgba16Float`; the downsample and resolve are
  format-agnostic, but the calibration test must run in both formats.
- **Fragment cache.** The layer's own cache key already includes the chain hash; nothing
  else in the scene cache keys on filter params because the filtered layer is opaque to it.
  Verified against `scene_cache.rs::hash_traversal_context`, which hashes `current_filter`.

---

## 8. Relationship to other plans

- `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md` §7.3, deferral 4 — the uniform-blur
  pyramid for large σ. Phase 1's passes are that pyramid; a later `Blur(σ > 16)` fast path
  is a resolve with a constant ramp.
- `MASKS_IMPLEMENTATION_PLAN.md` Phase 2 — adopts `BlurRamp` for luminance-gradient masks
  when it starts (D1).
- `FILTER_OVER_BACKDROP_PLAN.md` — unchanged; a progressive layer filter over a backdrop
  region hits the same deferral as any other layer filter.
- `SCROLL_TIMELINE_PLAN.md` — the Duo demo drives the ramp position from scroll progress
  through `StyleOverride::filter`, which is why D7 is in scope.

---

## 9. Out of scope (named, with the primitive they wait on)

- **`Mirror` ramps and easing on the ramp value** — add when a consumer needs the
  reference's symmetric wipe or its LOD-linear curve; both are one uniform field.
- **Multi-stop ramps** — a gradient-shaped ramp is the texture-mask primitive (masks plan
  Phase 2), not a filter field.
- **Progressive blur on the output filter** — the output filter folds colour ops only;
  spatial support there is a separate decision.
- **Direct `Quad` API reach** — no layer filter reaches it today.
- **Text under perspective inside a blurred layer** — unchanged from
  `PERSPECTIVE_TRANSFORM_PLAN.md` §8.

---

## 10. References

- `src/api/filter.rs` — filter model.
- `src/compositor/compositor.rs:7531-8100` — the layer-filter arm being extended.
- `src/compositor/resources.rs:18-107, 203-231` — targets and pool.
- `src/backend/pipelines/blur.rs`, `dual_filter.rs` — pass conventions and the 5-tap kernel.
- `src/backend/shaders/blur.wgsl`, `dual_filter.wgsl`.
- `tests/visual/layer_filter.rs` — golden harness pattern.
- Sigg & Hadwiger, "Fast Third-Order Texture Filtering", GPU Gems 2, ch. 20 — the four-tap
  bicubic.
