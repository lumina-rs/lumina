# Backdrop Config Semantics — Implementation Plan

**Status:** ✅ IMPLEMENTED, all phases (merged to `main` 2026-09-10; lumina-ui consumers updated the same day).
**Date:** 2026-09-10.

> **As-built deltas from the plan below:**
> - **DualFilter variance model.** The plan's `0.75·o²(4ⁿ−1) + 1.25·o²(4ⁿ−1)/3 + 1.25·o²`
>   was 3× too large and the wrong shape: the pipeline's level 0 is the *source* size and
>   only deeper levels halve. The shipped model sums, per pass, the tap variance
>   (`0.5·o²` downsample, `1.25·o²` upsample) plus each tap's bilinear straddle at the
>   phase it lands on (`dual_filter_model_variance`). Measured per-level scales at unit
>   offset: 1.004, 1.000, 0.980, 0.960, 0.960, 0.96 (levels 1–6; deep levels lose tail
>   mass to 8-bit storage). `DUAL_FILTER_VARIANCE_SCALE = 0.98`. Kawase measured 1.000,
>   0.997, 1.001, 0.997, 0.999, 1.002, 0.993, 0.999 — the closed form is exact, so
>   `KAWASE_VARIANCE_SCALE = 1.0`.
> - **Bar variance.** The calibration fits subtract the *discrete* bar variance
>   `(N² − 1)/12`, not `N²/12`; the 0.083 texel² difference made one-pass Kawase read 21% low.
> - **No offset stretch.** The plan let DualFilter's offset run to 2.0 past its deepest
>   chain. Any offset past unit skips source texels in the 5-tap downsample and the blur
>   turns blocky (visible as 30-px bands on `blur_radii`'s largest panel), so offsets stay
>   in `(0, 1]` and the pyramid deepens instead: `MAX_MIP_LEVELS` 5 → 6, reaching
>   σ ≈ 38 slot texels (76 logical at the default capture). Past that the plan clamps at
>   six levels, unit offset, with a once-per-process warning. `DUAL_FILTER_MAX_OFFSET` does
>   not exist.
> - **Edge duplication (not in the plan).** A padded box clamped by the viewport left
>   transparent black beyond its copy in the slot. Large blurs on regions flush with an
>   edge pulled it in: darkening, and at deep pyramid levels a copy only a few texels tall
>   lost most of its taps to it, hollowing the kernel into a sharp core — `blur(50)` on a
>   full-height region fitted σ 33 with the scene showing through. `ExpandedRect::copy_rect`
>   extends the blit past a clamped right or bottom edge by the lost padding; the blit's
>   clamp-to-edge sampler duplicates the scene's edge into that strip and the slot's own
>   edge clamp carries it further (CSS `edgeMode: duplicate`). Left and top edges already
>   start at the slot's edge. Test: `a_region_flush_with_the_viewport_edge_keeps_its_sigma`.
> - **Gaussian goldens were Kawase renders.** `PipelineSet::rich()` has no Gaussian
>   pipeline, so `BlurAlgorithm::Gaussian` in the test harness fell back to Kawase. The
>   harness prewarms `rich().with(Pipeline::Blur)`; apps on `standard()`/`rich()` still fall
>   back, which under C is the same σ. `dual_filter_diverges_from_kawase` (premise: the
>   algorithms look different) became `every_algorithm_lands_on_the_same_sigma_and_kawase_
>   escalates_past_its_reach`: within 8/255 on > 99% of pixels, never byte-identical,
>   and `blur(25)` at capture 0.5 escalates (identical bytes).
> - **Measured, end to end** (`render_with_backdrop`, decoded to linear): `blur(8)` fits
>   7.96–8.12 for all three algorithms at capture 0.5 and 1.0; `blur(6)` fits 6.04 on a
>   120-px and a 1000-px region alike; `blur(50)` at the viewport edge fits 49.2 (DualFilter)
>   and 49.5 (Gaussian). Planner fits at the pipeline level: Kawase σ 1.5–11 within 1%,
>   DualFilter σ 3–30 within 3.5%.
> - **Goldens, per family.** *A (rename):* `vibrant_dark`, `refractive_glass`,
>   `refractive_glass_static` — multiply → overlay remap, mean luminance kept.
>   *B (placement):* every backdrop golden — blur strength no longer depends on region
>   size; 1-LSB frame-wide diffs from the 0.78 → 1.0 strength mix rounding. *C (sigma):*
>   every Kawase/DualFilter golden gets the blur its radius names — old Kawase at radius 15
>   was σ ≈ 6, now 15; `blur_kawase`, `blur_gaussian` and `blur_dual_filter` are visually
>   alike; `blur_radii` is monotone (its second panel used to be sharper than its first);
>   `zero_blur_radius` loses the single-pass haze it had at radius 0. *C (edge):*
>   `backdrop_at_edge`, `blur_radii`, `multiple_regions`, `glass_regular*`,
>   `refractive_glass_*`, `filtered_*`, `progressive_toolbar` (right edge only) — no darkening
>   toward the viewport edge.
**Consumer:** every `Style::backdrop` and `BackdropConfig` user. Triggered by the progressive
blur work (`docs/completed/PROGRESSIVE_BLUR_PLAN.md`): its sharp end exposed the capture
resolution, its calibration exposed that `blur_radius` means a different size per algorithm,
and its tests were written against a `tint` field whose name does not describe what it does.

> Model being matched: CSS `backdrop-filter: blur(<σ>)` names one radius that means the same
> thing everywhere, and the element's own background supplies any colour. system compositor materials
> add a per-material tint and fill on top of the blur. Both agree that "tint" is a colour laid
> over the blur, never an effect-strength scalar.

---

## 1. Summary

Three changes, one branch, in this order:

- **A. Name the knobs by what they do.** `BackdropConfig.tint` becomes `effect_strength: f32`
  (its alpha was the mix between raw and processed blur) and its rgb multiply is removed; the
  existing `glass_tint_color` overlay becomes `tint`. The adaptive composite path, which gave
  the old field a third meaning (output alpha), is brought onto the same semantics. The fast
  composite path learns to honour `tint` and `glass_fill_color`.
- **B. Capture regions at 1:1 with a per-region scale.** A region's padded box lands in its
  blur slot at `scale_factor × capture_scale` texels per logical pixel, top-left, instead of
  being stretched over the whole slot. `downsample_factor` becomes `capture_scale`, honoured
  per region; a ramped region defaults to `1.0`. Sigma converts to slot texels exactly.
- **C. Make `blur_radius` mean sigma for every algorithm.** Kawase and DualFilter plan their
  iteration or level count *and* a continuous offset scale from the requested sigma through a
  measured variance model, the way the pyramid resolve does. `algorithm` becomes a performance
  preference that escalates when the requested sigma is out of its reach.

B before C because C's calibration must be measured on the geometry B settles.

---

## 2. Verified inventory (2026-09-10)

Line numbers checked against `main` at `df9a573`.

### 2.1 The `tint` field and its three meanings

`BackdropConfig.tint: Color` (`src/compositor/config.rs:322-324`, default
`Color::linear(1.0, 1.0, 1.0, 0.78)` at `:487`, builder `:817-827`). It rides
`QuadMaterial.backdrop_tint` (`src/backend/materials.rs:348`, offset 192, hashed `:873`,
set `:1255`) into `MaterialUniforms.tint` (`src/backend/pipelines/material.rs:45`) at six
sites: `render/composite.rs:68, 95, 154, 257`, `render/mod.rs:2097`,
`render/backdrop_subpass.rs:241`.

In the shaders:

| Path | Site | What `tint` does |
|---|---|---|
| Main composite `fs_composite` | `material.wgsl:1605-1617` | `color.rgb *= tint.rgb`, then `final = mix(raw_blur, color, tint.a)` — rgb is a multiply, alpha is effect strength |
| Copy composite `fs_copy` | `material.wgsl:1641-1644` | same |
| Adaptive / temporal composite | `material.wgsl:1714` | `color * tint` — alpha scales **output alpha** |
| Blit `fs_copy` family | `blit.wgsl:176-214, 285-287` | rgb multiply + mix by alpha, fed neutral `[1,1,1,1]` by every backdrop caller except `composite.rs:95` |
| Blit `fs_premult_composite` | `blit.wgsl:236` | alpha is **layer opacity** (documented at `blit.rs:33-34`, unrelated to backdrop) |

`tint.a == 0.0` is also the "unset" sentinel in `BackdropConfig::with_material_overrides`
(`config.rs:1053`) because `QuadMaterial` zero-initialises the field (`materials.rs:749`).
Two tests and one example rely on `tint.a == 0` meaning "pass the blur through untouched":
`tests/visual/backdrop_progressive.rs:30`, `tests/visual/filter_space.rs:67`,
`examples/materials/material_gallery.rs:476` ("Force Field").

Presets and their values (`config.rs:545-597`, `materials.rs:1786-1851`):

| Preset | `tint` | Effect of rgb |
|---|---|---|
| `default()` | white, a 0.78 | none |
| `frosted_glass()` | white, a 0.72 | none |
| `vibrant_dark()` | (0.15, 0.15, 0.15), a 0.85 | darkens the processed blur to ~28% |
| `ultra_thin()` | white, a 0.4 | none |
| `thick()` | (0.9, 0.9, 0.92), a 0.9 | darkens ~9%, faint blue |
| `Material::glass_regular()` / `_dark()` | white, a 0.85 | none |
| `Material::glass_clear()` | white, a 0.25 | none |

Non-white rgb also appears in `examples/materials/material_gallery.rs:260, 277, 290, 493, 578`.
`describe()` (`config.rs:988-1004`) fingerprints presets by `tint.a`. `required_pipelines()`
adds `Pipeline::Material` when `tint.a < 1.0` (`config.rs:954`).

`glass_tint_color` (`config.rs:469-475`, default transparent) is a plain alpha-weighted
overlay applied after the effect mix (`material.wgsl:1622-1624`); `glass_fill_color`
(`config.rs:459-467`) is an alpha-weighted fill applied before the raw-blur capture
(`material.wgsl:1576-1578`). Only `Material::glass_tint(color)` (`materials.rs:1875`) builds
the former; the latter has no builder and is set by struct literal in three presets and in
lumina-ui `theme/vista.rs:410` and `glass_workshop/inspector.rs:461`.

**Latent bug.** `has_material_effects()` (`config.rs:915-920`) checks vibrancy, brightness,
noise and displacement only. `composite.rs:51-55` routes a config without those through a
plain blit (`:88-104`) that applies `tint` and nothing else, so a config whose only material
effect is `glass_fill_color` or `glass_tint_color` renders without them. The shipped presets
all set brightness or displacement, which is why it has not shown; the lumina-ui glass
workshop can produce the state.

`Material::backdrop_blur_simple` (`materials.rs:1336-1343`) has no callers.

Downstream: lumina-ui `theme/vista.rs:399-414` sets `tint: Color::WHITE.with_alpha(0.85)`
with a comment describing it as modulating what comes through the blur; the glass workshop
inspector (`example_scenes/glass_workshop/inspector.rs`, `state.rs:432-435, 544-546`) exposes
`tint`, `glass_tint_color`, `glass_fill_color` and `downsample_factor` as editable fields.
`ThumbVisuals::glass(.., tint)` and `ModalBackdrop::Blur { tint }` are unrelated fill colours
and keep their names. There is no serde on `BackdropConfig`; `THEME_SERIALIZATION_PLAN.md` is
a proposal.

Goldens that carry a non-default `tint`: `backdrop/vibrant_dark`, `blur_stripes` (a 1.0),
`progressive_toolbar` (a 0), `glass_regular*`, `glass_clear*`, `refractive_glass*`, every
`clipped_backdrop*/` directory and `filter_over_backdrop/` (via `glass_clear` /
`glass_regular_dark`); lumina-ui `glass_workshop_*` and `vista_*`.

### 2.2 Capture geometry

`downsample_factor` is read at four places, all `RenderTargetManager::new`
(`compositor.rs:333, 754, 1067, 1641`), always from `state.backdrop_config`. The per-region
value on every `BackdropRegion` is never read (already noted in
`docs/completed/PER_OPERATION_COLOR_SPACE_PLAN.md:31-32`). `set_backdrop_config`
(`compositor.rs:1971`) does not rebuild targets, so changing it after init is a no-op until a
resize. `RenderTargetManager` allocates its own `blur_a`/`blur_b` textures whose only use is
`blur_size()` (`render_targets.rs:786-790`), which sizes the region pool at
`compositor.rs:402, 910, 1085, 1668, 1794, 2031`.

A region enters its slot by `encode_copy_isolated` with `source_rect` and no `dest_rect`
(`backdrop_subpass.rs:484-499`; `executor.rs:1061-1109` via `Effect::Blit`), so the padded
AABB is stretched over the whole `blur_w × blur_h` slot. Kawase and DualFilter offsets are in
slot texels (`kawase.rs:260-266`, `dual_filter.rs:431`) and the Gaussian takes
`sigma: config.blur_radius` in logical pixels against slot texels (`backdrop_subpass.rs:511`,
`executor.rs:1170`), so blur strength depends on region size and on the capture factor.
`ExpandedRect` (`region_blur_pool.rs:921-1050`) holds `original`, `expanded`, `uv_offset`,
`uv_scale` and derives `source_uv_rect`, `composite_uv_rect`,
`adjusted_source_rect_for_scissor`; `prepare_region_uniforms` (`render/mod.rs:1998-2212`) and
`compute_composite_geometry` (`backdrop_subpass.rs`) consume it. The pyramid resolve already
converts sigma by the geometric mean of the two stretch factors
(`backdrop.rs::ProgressiveBackdrop::for_region`). `BlitPositionedParams` /
`encode_positioned` (`blit.rs:91-114, 826`) place a source into a destination rect, with an
alpha-blending pipeline; `encode_copy_opaque_isolated` (`blit.rs:704`) replaces but has no
destination rect.

### 2.3 Algorithm radius mappings

`KawasePipeline::radius_to_iterations` = `round(radius / 5).clamp(1, 8)` (`kawase.rs:363`);
each iteration samples a centre tap and four diagonal taps at `(i + 0.5)` slot texels, weight
1/5 each (`kawase.wgsl:55-63`, offsets hard-coded at `kawase.rs:265-271` and in the stencil
variant `:731`). `DualFilterPipeline::radius_to_levels` = `ceil(radius / 10).clamp(1, 5)`
(`dual_filter.rs:579`); the downsample offset is a local `1.0` (`dual_filter.rs:431`) in
destination texels, so taps sit at two source texels; the upsample is a 9-tap tent at one and
two destination texels. Both mappings are labelled empirical. `ExpandedRect` pads by
`ceil(3σ) + 2` on a Gaussian assumption for every algorithm (`region_blur_pool.rs:951`).

Analytic per-axis variances, in slot texels, with bilinear half-texel straddling included:

- Kawase, `n` iterations at unit offset scale: `0.8 · Σ_{i=1..n} [(i − ½)² + ¼]`, so σ ≈
  0.63, 1.55, 2.76, 4.2, 5.8, 7.6, 9.6, 11.8 for `n = 1..8`. Today's `blur(10)` under the
  Kawase default is two iterations, σ ≈ 1.6 slot texels — about 3 logical px at the default
  capture, against the Gaussian's 10.
- DualFilter, `n` levels: downsample chain `0.75 · (4^n − 1)`, upsample chain
  `1.25 · (4^n − 1) / 3 + 1.25`, total ≈ `1.17 · 4^n`, so σ ≈ 2.2, 4.3, 8.6, 17, 35 for
  `n = 1..5`. Today's `blur(10)` is one level, σ ≈ 2.2.

The pyramid's calibration (`tests/visual/mip_pyramid.rs`) measured its analytic model within
4% per level; the same method applies here.

---

## 3. Design decisions

**D1 — `effect_strength` is a scalar, `tint` is a colour.** The alpha of the old field was
never a colour's alpha; it is the mix between the raw blur and the processed blur. It becomes
`effect_strength: f32` in `[0, 1]`. The rgb multiply is removed rather than renamed: a
multiply darkens texture, an overlay flattens it, and the two presets that used a non-white
multiply (`vibrant_dark`, `thick`) are rewritten as overlays (§4.1) and their goldens
inspected. The overlay `glass_tint_color` takes the name `tint`, which is what platform
`.tint(.blue)` and every designer mean by the word. `glass_fill_color` keeps its name and gains
a builder.

**D2 — Default strength is 1.0.** A default of 78% for "how much of the effect you asked for"
is an accident of history. With neutral effects the strength is invisible, so
`BackdropConfig::default()` and every `Style::backdrop` user render identically; only a config
that sets vibrancy, brightness or noise on top of `default()` sees its effect at full rather
than 78%. The presets keep their measured strengths.

**D3 — One meaning in every shader.** The adaptive composite (`material.wgsl:1714`) applies
the effect mix and the overlay the way the main path does and leaves output alpha alone. The
blit `fs_copy` family keeps its own `tint` (a blit-level rgb tint used by unrelated copies);
the backdrop fallback at `composite.rs:95` passes neutral. The premult composite's opacity
is untouched.

**D4 — "Set" is a flag, not a magic zero.** `QuadMaterial` gains `EFFECT_STRENGTH_SET` in
`backdrop_flags` (bit 6) so a strength of 0 is expressible through material overrides. The
zero-init material decodes to the library default (1.0) exactly as `downsample_factor`'s
sentinel does today.

**D5 — The fast composite path is for pure blurs only.** `has_material_effects()` also
returns true when `tint.a > 0`, `glass_fill_color.a > 0`, or `effect_strength < 1` with any
effect set. Closing the latent fill/tint drop is part of A because the rename moves the
overlay into the field people will reach for first.

**D6 — Place, don't stretch.** A region lands in its slot at `texel_scale = scale_factor ×
capture_scale` slot texels per logical pixel, anchored top-left. Sigma in slot texels is then
`σ_logical × texel_scale`, exact and isotropic. The slot is sized to the whole viewport at the
frame's largest requested `capture_scale`, so every padded box fits; a region whose placed box
still would not fit has its scale reduced and the reduction logged at debug level. Blur passes
keep running over the whole slot (the cost they have today); scissoring them to the placed box
is a later optimisation and is named in §9.

**D7 — `capture_scale` is per region and live.** `downsample_factor` is renamed, honoured per
region, and read every frame: both render paths compute the frame's maximum and resize the
pool through its bucketed LRU pool before capturing, so toggling costs a texture swap, not a
stutter. `state.backdrop_config.capture_scale` remains the default for regions that do not
set one. `BackdropConfig::ramp()` sets `capture_scale = 1.0` because the ramp's sharp end is
only as sharp as the capture; callers may lower it again after. `RenderTargetManager` drops
its `blur_a`/`blur_b` textures; the pool is sized from `physical_size` directly.

**D8 — `blur_radius` is sigma, `algorithm` is a preference.** For every algorithm the radius
is the Gaussian-equivalent sigma in logical pixels, padded at `3σ + 2` as today. Kawase and
DualFilter each get a planner that returns a discrete count plus a continuous offset scale in
`(0, 1]`, chosen as the smallest count whose unit-scale variance reaches σ² and then the scale
that lands on it; keeping the scale at or below 1 keeps the kernel dense (no Kawase gaps).
Each planner's model carries one measured constant pinned by a calibration test, exactly like
`PYRAMID_VARIANCE_SCALE`. When σ exceeds an algorithm's reach at scale 1 (Kawase past eight
iterations, about 12 slot texels), the region escalates to the next algorithm and logs at
debug level; DualFilter past five levels clamps and warns once.

**D9 — One dispatch.** The sub-pass and the executor each hold a copy of the algorithm match.
They collapse into one `blur_region` helper in `backdrop_subpass.rs` taking the slot views,
slot size, σ in slot texels, the algorithm preference, the optional ramp geometry, and the
filter space. `Effect::Blur` carries `sigma_slot` computed at plan time; the blur cache
compares it.

**D10 — Cross-repo order.** lumina first: rename, geometry, planners, goldens regenerated and
inspected on this branch, merged. lumina-ui second: `vista.rs`, the glass workshop inspector
and state, its goldens; the window between the two merges is a known local break.

---

## 4. The changes in detail

### 4.1 A — Rename and semantics

`BackdropConfig`:

```rust
pub effect_strength: f32,        // was tint.a; default 1.0
pub tint: Color,                 // was glass_tint_color; default TRANSPARENT
pub glass_fill_color: Color,     // unchanged, gains .glass_fill(color)
// removed: the old `tint: Color` (rgb multiply + alpha strength)
```

Builders: `effect_strength(f32)` (clamped to `[0, 1]`), `tint(Color)`, `glass_fill(Color)`.
`Material::glass_tint` stays as sugar for `tint`. `Material::backdrop_blur_simple` is deleted.

Preset rewrites, preserving the look by matching `final ≈ raw · (1 − a(1 − m))` with an
overlay `black @ a(1 − m)`:

| Preset | before | after |
|---|---|---|
| `default()` | white 0.78 | `effect_strength 1.0`, `tint` transparent |
| `frosted_glass()` | white 0.72 | `effect_strength 0.72` |
| `vibrant_dark()` | (0.15,0.15,0.15) 0.85 | `effect_strength 0.85`, `tint black @ 0.72` |
| `ultra_thin()` | white 0.4 | `effect_strength 0.4` |
| `thick()` | (0.9,0.9,0.92) 0.9 | `effect_strength 0.9`, `tint (0, 0, 0.2) @ 0.09` |
| `glass_regular()`, `_dark()` | white 0.85 | `effect_strength 0.85` |
| `glass_clear()` | white 0.25 | `effect_strength 0.25` |

`material_gallery.rs` presets with chromatic multiplies become overlays of the same hue at
`a · (1 − luma(m))`; "Force Field" becomes `effect_strength 0.0`.

`QuadMaterial`: `backdrop_tint` (offset 192) keeps its slot and now holds the overlay tint;
`backdrop_glass_tint_color` (offset 336) is renamed `backdrop_effect` with `x =
effect_strength` and the rest zero; flags gain `EFFECT_STRENGTH_SET`. The WGSL mirror in
`sdf.wgsl` renames the two fields; sizes and offsets do not move. `MaterialUniforms.tint`
becomes `effect: [f32; 4]` (`x` used) and `glass_tint_color` becomes `tint`; `material.wgsl`
`fs_composite`, `fs_copy` and the adaptive composite apply `mix(raw, processed, effect.x)`
then `mix(final, tint.rgb, tint.a)`. `describe()` fingerprints by `effect_strength`.
`required_pipelines()` and `has_material_effects()` per D5.

Tests: `backdrop.rs:1197` `.tint(WHITE)` → `.effect_strength(1.0)`;
`backdrop_progressive.rs:25-31` and `filter_space.rs:60-68` drop their tint lines (the
default is now the pure blur they wanted); new unit tests for the material round trip of
`effect_strength`, `tint`, `glass_fill_color` and the set flag; a GPU test that a config with
only `tint` set renders the overlay (the D5 bug). Goldens listed in §2.1 regenerate; the
inspection criterion is in §6.

### 4.2 B — Placement and capture scale

`ExpandedRect::place(&self, scale_factor: f32, capture_scale: f32, slot: (u32, u32)) ->
PlacedRegion`:

```rust
pub struct PlacedRegion {
    pub dest_rect: [f32; 4],     // slot px: [0, 0, w, h], w/h = expanded × texel_scale, ceil
    pub texel_scale: f32,        // slot texels per logical px (after any fit reduction)
    pub source_uv: [f32; 4],     // scene UV of the expanded box (unchanged)
    pub composite_uv: [f32; 4],  // element box inside the slot, in slot UV
}
```

`adjusted_source_rect_for_scissor` moves onto `PlacedRegion`. `BlitCopyParams` gains
`dest_rect: Option<[f32; 4]>` plumbed to the uniform the blit shader already reads (fullscreen
when `None`); both capture sites pass the placed rect with the replace pipeline and clear.
`MaterialUniforms::composite_uv_rect` and `source_rect` come from the placement in
`prepare_region_uniforms`, `compute_composite_geometry`, and the history copy in
`composite.rs`. `ProgressiveBackdrop::for_region` takes the placement and uses
`texel_scale` for sigma and `composite_uv` for the element box.

Pool sizing: `Compositor::backdrop_slot_size(regions) -> (u32, u32)` =
`physical_size × max(capture_scale)` over the frame's regions and the default config;
`prepare_progressive_backdrops` generalises to `prepare_backdrop_pool(regions)` and calls
`pool.resize` (which already buckets and recycles) before planning; the sub-pass does the
same at its top. `RenderTargetManager::{blur_a, blur_b, blur_size, downsample_factor}` are
removed; the six `blur_size()` callers use `backdrop_slot_size`. `BlurCacheEntry` gains
`sigma_slot` and `capture_scale`. `set_backdrop_config` becomes live by construction.

`BackdropConfig.capture_scale` (was `downsample_factor`, range `0.125..=1.0`, default 0.5)
with builder `capture_scale(f32)`; `ramp()` sets it to 1.0; `QuadMaterial` field and flag
sentinel renamed accordingly; the glass workshop slider becomes live.

Tests: unit tests for `place` (fit, reduction, UV maths); a GPU test that the same
`blur(8.0)` on a 100 px and a 1000 px region fits the same σ (the region-size dependence
closed); a GPU test that a ramped region at `capture_scale 1.0` keeps stripe contrast at its
sharp end within 2% of the untouched scene at 4-px period (today's test passes at 8-px only
because the half-resolution slot happens to sample stripe centres).

### 4.3 C — Sigma planners

New `src/backend/pipelines/blur_plan.rs`, pure:

```rust
pub struct KawasePlan { pub iterations: u32, pub offset_scale: f32 }
pub struct DualFilterPlan { pub levels: u32, pub offset: f32 }
pub enum BlurPlan { Gaussian { sigma: f32 }, Kawase(KawasePlan), DualFilter(DualFilterPlan) }

pub const KAWASE_VARIANCE_SCALE: f32;       // measured
pub const DUAL_FILTER_VARIANCE_SCALE: f32;  // measured

pub fn plan(preference: BlurAlgorithm, sigma_slot: f32) -> BlurPlan;
```

Kawase variance at count `n` and scale `s`: `K · 0.8 · Σ_{i=1..n} [(s(i − ½))² + b(s(i − ½))]`
with `b(o) = f(1 − f)`, `f = fract(o)` (the bilinear straddle). DualFilter variance at `n`
levels and offset `o`: `K · [0.75 · o² · (4^n − 1) + 1.25 · o² · (4^n − 1) / 3 + 1.25 · o²]`.
Both are monotone in the continuous parameter, so the planner picks the smallest count whose
unit-scale variance reaches σ² and bisects the scale (16 steps). Below Kawase's one-iteration
minimum the planner still returns one iteration with a small scale; that is a legitimate
sub-texel blur. `plan` escalates Kawase → DualFilter past eight iterations and clamps
DualFilter at five levels with a once-per-frame warning.

`KawasePipeline::encode_blur_isolated` and the stencil variant take a `KawasePlan` (offset per
iteration `offset_scale · (i + 0.5)`); `DualFilterPipeline::encode_blur_isolated` takes a
`DualFilterPlan` (its `offset` parameter replaces the local `1.0`). `radius_to_iterations`
and `radius_to_levels` are deleted. `blur_region` (D9) calls `plan` with the slot sigma.

Calibration tests (`tests/visual/blur_plan.rs`): for Kawase `n = 1..8` and DualFilter
`n = 1..5` at unit scale, render the 16-px bar (the pyramid test's method), fit variance,
print the per-count scale, assert each within 8% of the pinned constant and the mean within
3%. Sigma tests: for σ ∈ {1.5, 3, 6, 12, 24} slot texels, `plan` then render; fitted σ within
5% for every algorithm that does not escalate or clamp. End to end: `render_with_backdrop`
with each algorithm at `blur(8.0)` logical, capture 0.5 and 1.0, fits 8 within 8%.

---

## 5. Implementation phases

1. **A.1 engine rename** — config, material, uniforms, shaders, `describe`,
   `required_pipelines`, `has_material_effects`, presets, tests, examples. `cargo check` and
   unit tests green; goldens regenerated and inspected; commit.
2. **B.1 placement** — `PlacedRegion`, `BlitCopyParams.dest_rect`, both capture sites,
   composite geometry, history copy, progressive geometry. Goldens regenerated (every
   backdrop golden moves: blur strength no longer depends on region size); inspected; commit.
3. **B.2 capture scale** — rename, per-frame pool sizing, `RenderTargetManager` cleanup,
   `ramp()` default, cache key. Tests; commit.
4. **C.1 planners + calibration** — `blur_plan.rs`, pipeline signatures, `blur_region`,
   calibration tests run and constants pinned; sigma tests; goldens regenerated (Kawase and
   DualFilter goldens get visibly stronger blur at the same radius); inspected; commit.
5. **Docs** — this plan's as-built section; `CSS_VISUAL_PARITY_AUDIT.md` backdrop row;
   `docs/completed/PER_OPERATION_COLOR_SPACE_PLAN.md:31-32` note resolved; a new
   `docs/reference/BACKDROP.md` stating the semantics: radius is sigma, capture scale, the
   three colours and the strength, escalation.
6. **Merge lumina**, then **lumina-ui**: `vista.rs`, glass workshop inspector and state,
   `panel.rs`/`menu.rs` docs, THEME_SPECIFICATION glass line, goldens regenerated and
   inspected; merge.

---

## 6. Acceptance criteria

1. `Style::backdrop(σ)` with the default config renders byte-identically before and after A
   (the pure-blur default is unchanged), verified on `backdrop/single_region`.
2. A config with only `tint` set renders the overlay through both composite paths.
3. The adaptive composite's output alpha is 1 inside the region regardless of strength.
4. The same `blur(8.0)` on regions of 100 px and 1000 px fits the same σ within 5%.
5. A ramped region at capture 1.0 keeps ≥ 98% of the scene's stripe contrast at its sharp end
   with a 4-px stripe period.
6. Fitted σ is within 5% of the request for Gaussian, Kawase and DualFilter over their
   ranges, and within 8% end to end through `render_with_backdrop` at both capture scales.
7. Every regenerated golden is inspected numerically and by eye; the plan's as-built section
   records, per golden family, what moved and why (rename remap, placement, or sigma).
8. lumina-ui builds against the merged engine with no `tint`/`downsample_factor` references
   left, and its glass workshop and vista goldens are regenerated and inspected.
9. wasm32 check and clippy over all targets are clean; the whole GPU suite passes.

---

## 7. Risks

- **Preset looks shift.** An overlay is not a multiply; `vibrant_dark` and `thick` will not
  be pixel-identical. The remap targets the mean luminance; the goldens decide whether the
  hue is right, and the plan records the delta.
- **Every backdrop golden moves under B and C.** That is the point, but it is a large
  curation pass; the per-family rationale in the as-built section is what makes it
  reviewable. Run the suite once per phase, not once at the end.
- **Kawase reach.** At the default capture the Kawase default saturates near σ ≈ 12 slot
  texels; presets at 20–40 logical px escalate to DualFilter. The escalation is logged and
  documented; a caller who wants Kawase's look at large radii can raise `capture_scale`.
- **Pool resizes.** A frame whose largest `capture_scale` differs from the last swaps the
  pool's arrays. The bucketed LRU pool keeps both sizes warm, so a UI that toggles a ramped
  toolbar on and off does not reallocate, but the first frame after each change re-renders
  every region's blur (the cache is cleared with the swap, as today on resize).
- **Adaptive composite alpha.** Bringing it onto D3 changes the temporal path's output where
  `tint.a < 1` used to thin the composite. The adaptive goldens will move; inspect them.

---

## 8. Relationship to other plans

- `docs/completed/PROGRESSIVE_BLUR_PLAN.md` — the ramp's sharp end is the first consumer of
  per-region capture scale; `ProgressiveBackdrop` adopts `PlacedRegion`.
- `docs/completed/PER_OPERATION_COLOR_SPACE_PLAN.md` — its note on dead per-region
  downsample is resolved by B.2.
- `docs/implementation_plans/THEME_SERIALIZATION_PLAN.md` — its proposed `[materials.glass]`
  keys should adopt these names when it starts.
- lumina-ui `docs/implementation_plans/MATERIAL_PRESETS.md` — wraps the presets whose fields
  change here.

---

## 9. Out of scope (named, with the primitive they wait on)

- **Scissoring blur passes to the placed box** — a pure performance change once placement is
  1:1; needs the pass helpers to take a scissor rect.
- **Per-region slot sizes** — texture arrays fix one size per pool; smaller slots for small
  regions would need a second pool or an atlas. Placement already removes the correctness
  cost of the shared size.
- **Chromatic multiply as a first-class knob** — if a preset wants "multiply, not overlay"
  back, it is a new field with its own name, not a hidden meaning of `tint`.
- **Gaussian escalation to the pyramid for large σ** — the pyramid resolve with a degenerate
  ramp is a radius-independent large blur; wiring it as the Gaussian's escalation is a follow-
  up once C's planners exist.

---

## 10. References

- `src/compositor/config.rs` — `BackdropConfig`, presets, `from_material`, `describe`.
- `src/backend/materials.rs:328-352, 444-452, 484-516` — `QuadMaterial` backdrop fields.
- `src/backend/shaders/material.wgsl:1560-1720` — the three composites.
- `src/compositor/render/{composite.rs, mod.rs:1998-2212, backdrop_subpass.rs, executor.rs,
  plans.rs}` — geometry and dispatch.
- `src/compositor/region_blur_pool.rs:921-1050` — `ExpandedRect`.
- `src/backend/pipelines/{kawase.rs, dual_filter.rs, blit.rs}` — passes and the positioned
  blit.
- `tests/visual/mip_pyramid.rs` — the calibration method to reuse.
