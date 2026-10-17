# Layer Filter Pipeline & Stacked Box-Shadows

**Status:** Phase A (stacked box-shadows) **merged to `lumina` main** (2026-06-03).
**Phase B in progress** on branch `filter-pipeline` (worktree `../lumina-filter-pipeline`):
committed so far — the CPU foundation (B0), the blur-correctness proof, the **premult composite
primitive**, the **CPU isolation tag**, the **GPU dispatch arm** — `filter: blur()` renders
end to end (subtree → isolated RTT → blur → premult composite, with the ancestor clip applied at the
composite), proven by an integration golden of the gel gloss — **cross-frame caching** (a static
filtered element renders + blurs once, then composites from a cached texture), and **text-in-filter**
(a filtered subtree's text renders into the layer RTT and blurs *with* it, cache-folded), and the
**colour `filter()` family** (grayscale/saturate/invert/sepia/hue-rotate/brightness/contrast as
premult-aware chain stages, alone or interleaved with blur), and **Phase C — `drop-shadow`**
(blurred-coverage shadow, offset, tinted, composited under the content). **§5 is feature-complete**;
everything still open — deferrals, unvalidated design claims, capstone, merge — is consolidated
in **§7.3, the single outstanding ledger**.
**Date:** 2026-06-01 (design); 2026-06-03 (Phase A landed); 2026-06-04 (Phase B started);
2026-06-05 (premult composite + CPU isolation tag; clipped-traversal consolidation landed on `main`;
GPU dispatch arm — `filter: blur()` renders); 2026-06-06 (text-in-filter); 2026-07-02 (Phase C —
drop-shadow segments)
**Repos touched:** `lumina` (engine — both primitives), `lumina-ui` (consumer — gains `box_shadow` + `filter` on its widgets)

> Two missing visual primitives, surfaced by reverse-engineering a Mac OS X "Aqua"
> gel button as a **capabilities probe**. The bar is not "render this one button" —
> it is *CSS visual-feature parity*, so framework and app authors building on Lumina
> never hit a wall that forces a hack. The gel exercises two gaps:
>
> 1. **`filter: blur()` on a layer's own painted content** — a true content blur of
>    arbitrary rendered output (gradients, text, images, nested subtrees), not the
>    backdrop blur we already have.
> 2. **`box-shadow` comma-lists** — multiple stacked shadows (outer + inset, with
>    spread), where the material today carries exactly one.
>
> Neither is solved by an approximation. `box-shadow` is a **geometric** effect with
> an exact closed form; `filter: blur()` is a **content** effect that genuinely needs
> render-to-texture. This doc designs both as general primitives and validates them
> against the gel.

---

## 1. Why this, and why now

The gel button (CSS reference in the appendix) is a single widget that, decomposed,
demands: a multi-stop body gradient, per-corner radii, a glossy top shine and a soft
bottom glow (both *blurred* gradient lozenges clipped to the pill), deep inset
shading under the top edge, and two stacked outer shadows lifting it off the surface —
plus a focus-ring shadow on `:focus`.

Everything except **content blur** and **stacked shadows** is already expressible
(verified in §3). Those two are the parity gaps. If a web developer can write
`filter: blur(3px)` on any element and `box-shadow: a, b, inset c, d`, Lumina must do
the same, properly, on anything — or those developers build elsewhere.

This plan deliberately separates the two CSS shadow concepts that are easy to conflate:

| CSS feature | What it shadows | Cost model | This doc |
|---|---|---|---|
| `box-shadow` | the **border box** geometry (rounded rect) | cheap, **closed-form exact**, in-shader | Primitive 1 (§4) |
| `filter: drop-shadow()` | the **rendered content's alpha** (follows text/transparency) | render-to-texture | Primitive 2 op (§5) |

The gel uses `box-shadow`. `drop-shadow()` rides the same pipeline as `filter: blur()`.

## 2. Relationship to existing plans (read these first)

This work composes with — and corrects — material already in `docs/implementation_plans/`:

- **`POST_PROCESSING_FILTERS_PLAN.md`** (NOT STARTED) defines the public `Filter`
  enum, `FilterChain`, `ColorMatrix`, and a `FilterPipeline` for the **color-matrix**
  family (`brightness/contrast/saturate/grayscale/sepia/hue-rotate/invert`). **We
  extend that enum** with `Blur` and `DropShadow` rather than inventing a parallel
  type. Two claims in that plan are **wrong for our parity bar and are corrected
  here**: it lists `blur()` as "Already implemented" (it means *backdrop* blur, which
  blurs what is *behind* an element — not the element's own content) and
  `drop-shadow()` as "Already implemented (SDF)" (that is the single, geometric SDF
  shadow — `box-shadow`-like, not a content drop-shadow). Its Phase 2 "per-element
  filters" (~340 lines, a thin `filter_cache.rs`) is **superseded** by the real
  render-layer pipeline in §5. Its color-matrix ops become cheap *stages inside* that
  pipeline (§5.2).
- **`AUTOMATIC_SCENE_CACHING_AND_GRANULAR_REBUILD_PLAN.md`** (Phases 1–3 complete)
  gives every view a **stable path-based auto-key** and visual-hash dirty tracking
  with ancestor propagation. The filter-layer RTT cache (§5.4) keys on that identity
  and invalidates on that dirty signal — we do **not** build damage tracking anew.
- **`cache_scroll_content`** (`Style`, `style.rs:1284`) already caches a scroll
  container's children to an offscreen texture via `ViewTreeTargetPool`. That is the
  direct precedent and lifecycle model for filter-layer RTTs.
- **Backdrop blur infra** (`backdrop_subpass.rs`, `region_blur_pool.rs`,
  `pipelines/{blur,kawase,dual_filter}.rs`, `math/blur.rs`) already implements
  separable Gaussian, Kawase, and a DualFilter pyramid, plus blit→blur→composite with
  `ExpandedRect` bounds math. The filter pipeline points this machinery at a layer's
  *own* RTT instead of the scene behind it.

## 3. Verified current state (source of truth)

| Capability | Status | Evidence |
|---|---|---|
| Multi-stop linear gradient + per-corner radii on one quad | ✅ works | `inline_gradient: Option<Box<GradientDefinition>>` (`style.rs:290`), `corner_radii: [f32;4]` (`style.rs:137`); `gradient_evaluate` (`sdf.wgsl:1218`) |
| Rounded-rect clipping of children (`overflow: hidden` + radius) | ✅ works | auto-promotes to antialiased `AlphaMaskRegion` (`view_tree_render.rs:625`) |
| Storage-buffer-indexed per-element data pattern | ✅ established | `materials`/`gradients`/`polygons`/`styles` at `@group(1) @binding(0..3)` (`sdf.wgsl:221–288`); **binding 4 free** |
| Subtree → offscreen texture | ✅ exists | `render_quads_and_text_to_texture` (`compositor.rs:7725`), `ViewTreeTargetPool` |
| Stable per-view identity + dirty tracking | ✅ exists | scene cache auto-keys; `DamageTracker` (`engine/damage.rs:226`) |
| **Drop/box shadow** | ⚠️ **one, baked, approximate** | single `shadow_softness/color/offset` on `QuadMaterial` (`materials.rs:230–240`); quad **expanded** in VS by `softness+|offset|` (`sdf.wgsl:349`); painted as `1 - smoothstep(-softness, softness*0.5, d)` (`sdf.wgsl:1692`) — a linear ramp, **not** a Gaussian; no spread; no stacking |
| `inset` material effect | ⚠️ **wrong tool** | `calculate_inset` (`sdf.wgsl:1337`) is a **directional light bevel** (depends on light dir) for Liquid Glass — *not* a CSS offset+blur+spread inset shadow |
| **Content blur** (`filter: blur`) | ❌ **missing** | only *backdrop* blur exists; all three blur pipelines read the accumulated scene behind an element, never a layer's own output |
| **Stacked / inset / spread shadows** | ❌ **missing** | material carries one shadow, outer-only, no spread |

## 4. Primitive 1 — Stacked box-shadows (geometric, exact)

### 4.1 The unifying observation

A `box-shadow` is the Gaussian blur of the border-box silhouette. For a (rounded)
rectangle that blur has a **closed form** — it is not approximated, it is *evaluated*.
And the same machine generalizes to a fact the renderer already half-uses:
**antialiasing is a Gaussian edge at σ ≈ ½ px.** The single primitive:

```wgsl
// Coverage in [0,1] of a Gaussian-blurred half-plane at signed distance `d`.
// Exact for a straight edge; excellent wherever curvature radius >> sigma.
// erfc has no WGSL builtin — use the A&S 7.1.26 polynomial (≤1.5e-7 error).
fn gaussian_coverage(d: f32, sigma: f32) -> f32 {
    return 0.5 * erfc(d / (sigma * 1.4142136));
}
```

`gaussian_coverage(d, 0.5·aa)` reproduces today's AA; raise σ and the *same function*
is a soft shadow or a soft fill edge. For a rounded rect where σ approaches the corner
radius (tight corners + large blur), the half-plane assumption errs at the corner, so
the **RoundedRect path uses the exact closed form** (Evan Wallace's "Fast Rounded
Rectangle Shadows": exact `erf` in x, 4-sample Simpson integration in y across the
corner band). `gaussian_coverage(sdf, σ)` is the **general fallback** for
ellipse/polygon/arbitrary shapes, where no closed form exists and the only exact
alternative is RTT (i.e. a content `drop-shadow`, §5).

Both `erf`/`erfc` and the closed form are **pure math, mirrored in `math/sdf.rs`** with
unit tests (the "testable math in `math/`" rule).

### 4.2 Public API

```rust
/// One CSS-style box shadow. `blur` is the CSS blur radius (σ = blur/2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub offset: [f32; 2],
    pub blur: f32,     // CSS blur radius, px (>= 0)
    pub spread: f32,   // grows (outer) / shrinks (inset) the box before blur, px
    pub color: Color,
    pub inset: bool,
}

impl Style {
    /// CSS `box-shadow` comma-list. Unbounded; outer + inset stack in order.
    pub fn box_shadow(self, shadows: impl Into<Vec<Shadow>>) -> Self { /* ... */ }
}
```

- **Unbounded count** matches CSS — no cap to log or apologize for (§4.3 explains how).
- **Pre-1.0 break:** the flat `shadow_softness/shadow_color/shadow_offset` on `Style`
  and `QuadMaterial`, and `Material::shadow(softness, color, offset)`, are **removed**.
  `Material::shadow(...)` becomes sugar that pushes a one-element list. No compat shim
  (per project policy). The light-bevel `inset_*` effect stays — but is **renamed
  `bevel`** so it is never mistaken for an inset shadow (§8).
- **σ mapping** (documented on the type): CSS `box-shadow` blur `B` → σ = B/2 (browser
  convention); CSS `filter: blur(r)` → σ = r (§5). Stated once, applied everywhere.

### 4.3 GPU representation — `ShadowBuffer` (follows the house pattern)

Variable-length per-element data already has one idiom here: index into a storage
buffer (`material_id → materials`, `gradient_id → gradients`, `polygon_id → polygons`).
Shadows take the next free slot:

```wgsl
// @group(1) @binding(4) — new, beside materials/gradients/polygons/styles.
struct ShadowInstance {          // 48 bytes; individual f32 only (WGSL-align rule)
    offset_x: f32, offset_y: f32,
    sigma: f32,                  // = blur/2, precomputed on CPU
    spread: f32,
    color: vec4<f32>,
    inset: u32,
    _pad0: u32, _pad1: u32, _pad2: u32,
}
@group(1) @binding(4) var<storage, read> shadows: array<ShadowInstance>;
```

Each element carries a `(shadow_offset: u32, shadow_count: u32)` **range** alongside
its existing appearance index. Two buttons with identical styles share one range (the
material/appearance is deduplicated as today). The only "cap" is the buffer's total
size across the frame — large, and it grows like the others. **No per-element cap.**

> *Placement (resolved):* the range lives on **`QuadMaterial`**, mirroring `gradient_id`.
> The live SDF path is `CompactInstance.style_id → InstanceStyle.material_id →
> QuadMaterial` (`sdf.wgsl:343–347`); shadow appearance is read from `QuadMaterial` in
> both the vertex (expansion) and fragment stages, and `InstanceStyle` carries only
> `material_id`. So `shadow_offset`/`shadow_count` replace the flat `shadow_*` fields on
> `QuadMaterial`.

### 4.4 Shader changes (`sdf.wgsl`, mirrored in `math/sdf.rs`)

- **Vertex** — replace the single `softness+|offset|` expansion with a loop over the
  element's shadow range computing the max **outer** extent
  `max_i(|offset_i| + 3·σ_i + max(spread_i, 0))`; inset shadows do not expand the quad.
  (The VS already reads `@group(1)` for shadow expansion, so `shadows` is in reach;
  the bind-group layout must grant binding 4 `VERTEX | FRAGMENT` visibility.)
- **Fragment** — loop the range. For each shadow, evaluate coverage of the box
  displaced by `offset` and resized by `±spread` (radii adjusted with spread), using
  the exact rounded-rect form or `gaussian_coverage(sdf, σ)` fallback:
  - **outer** (`inset == 0`): accumulate **behind** the fill, masked to the outside
    (`× (1 - inside)`), composited in list order;
  - **inset** (`inset == 1`): composite **over** the fill, masked to the **inside**
    (`× inside`) — automatically clipped to the exact SDF shape, antialiased, free.
- **Interior-fill elision** (`sdf.wgsl:1649`) — its guard `shadow_softness <= 0`
  becomes `shadow_count == 0u`.
- **WebGPU** — the loop contains no `textureSample`, so it stays in uniform control
  flow (no non-uniform-flow trap); mind the `<`/`>` template-parse rule in any new
  comparisons. Pure-math `erf`/`erfc` compile unchanged on `wasm32`.

### 4.5 Tests

- **Unit (`math/sdf.rs`):** `erf`/`erfc` vs a high-precision reference table;
  `gaussian_coverage(d, ½)` matches the existing AA ramp within tolerance; closed-form
  rounded-rect vs brute-force numerical 2-D Gaussian convolution within ε across σ and
  radius sweeps; spread geometry (outer grows, inset shrinks, radius clamps).
- **Behavioral:** stacked-shadow alpha equals sequential `source-over` of the list;
  inset shadow is zero outside the shape; VS expansion bounds cover the largest outer
  shadow (no clipped halo).
- **Golden (`tests/golden/`):** the gel's 4-shadow stack (2 outer + 2 inset); a
  focus-ring add; inset-with-spread; multi-shadow on a non-rect (ellipse) to exercise
  the fallback. Visually inspected.

## 5. Primitive 2 — Layer filter pipeline (content, true blur)

The proper answer to `filter: blur()` is not a shape trick: render an element's
subtree to its own offscreen texture, run an ordered post-process chain over that
texture, composite the result back. That gives true blur on **any** content and is the
substrate for the whole CSS `filter` family.

### 5.1 Public API — extend the existing `Filter` enum

```rust
// In src/api/filter.rs (from POST_PROCESSING_FILTERS_PLAN) — ADD two variants:
pub enum Filter {
    // ... existing color-matrix ops: Brightness/Contrast/Saturate/Grayscale/
    //     Sepia/HueRotate/Invert/ColorMatrix ...
    Blur(f32),                                   // σ in px (CSS blur radius)
    DropShadow { offset: [f32; 2], blur: f32, color: Color },
}

impl Style {
    /// CSS `filter`: an ordered, per-element post-process chain.
    pub fn filter(self, chain: impl Into<Vec<Filter>>) -> Self { /* ... */ }
}
```

**Parity-complete on paper; `Blur` + `DropShadow` implemented first.** The color-matrix
ops are specified by `POST_PROCESSING_FILTERS_PLAN` and land as chain stages here (§5.2);
`backdrop-filter`, `mix-blend-mode`, and convolution remain that plan's Phase 3 and the
parity audit's domain.

### 5.2 Chain semantics — color runs collapse, spatial ops are passes

A chain mixes two kinds of op: **color-matrix** ops are per-pixel and *fold together*
(N consecutive ones → one 5×4 matrix → one pass, exactly as the existing plan does);
**spatial** ops (`Blur`, `DropShadow`) sample neighbours and must be their own pass.
The executor walks the ordered list, collapsing maximal runs of color ops into a single
matrix pass and emitting one pass per spatial op:

```
filter: brightness(1.1) contrast(1.2) blur(3px) grayscale(1)
   →  [matrix(bright·contrast)]  →  [blur σ=3]  →  [matrix(grayscale)]
```

Order is preserved (CSS is left-to-right); bounds expand at each spatial op (§5.3).

### 5.3 Pipeline stages

1. **Layer detection.** A non-empty `filter` marks the element a render layer
   (establishes a stacking context; its subtree is the filter input).
2. **Bounds expansion.** Walk the chain to compute padded bounds: `Blur` grows every
   side by ~3σ; `DropShadow` grows by `offset` + 3·(blur/2). The RTT is allocated at
   these bounds so nothing is clipped by its own edge.
3. **Render subtree → RTT.** Clear to transparent; render in RTT-local coords
   (extend `render_quads_and_text_to_texture`); **premultiplied alpha, linear light**,
   sampler clamped to transparent border.
4. **Run the chain**, ping-ponging two RTTs: `Blur` = separable Gaussian
   (`blur.wgsl`, weights from `math/blur.rs`), or the DualFilter pyramid for large σ;
   `DropShadow` = blur the **alpha** → offset → tint with `color` → composite the
   original *over* it; color runs = one matrix pass (§5.2). All in premultiplied linear.
5. **Composite** the final RTT into the parent at the padded position, honouring the
   parent's clip — so `overflow: hidden` on the pill clips the *already-blurred* gloss
   (correct CSS order: filter first, ancestor clip second).

### 5.4 Caching — required for v1

A pipeline that re-renders and re-blurs every filtered element every frame is not
parity; browsers cache filter results. v1 ships caching by **reusing existing infra**:

- **Key** each layer RTT by the element's stable scene-cache auto-key / `ViewId`.
- **Invalidate** on the scene cache's existing dirty signal for that subtree (visual /
  interaction hash change), plus size, DPI, transform-that-changes-raster, or filter-
  param change. No new damage system — hook `DamageTracker` + the auto-key dirty map.
- **Pool**: a `LayerFilterPool` modelled on `ViewTreeTargetPool` + `cache_scroll_content`
  (size-bucketed, LRU eviction under a memory budget); nested filter layers use a depth
  stack and cache independently of their parent.

A static filtered card costs one render + blur once, then a textured-quad composite per
frame until it changes — the same shape as `cache_scroll_content` today.

A `filter` on the root view is just an element-sized layer where the element is the
window: it uses the same pool path with a full-screen RTT. v1 validates per-element;
the pool must budget for one window-sized target when a root/full-screen filter is set.

### 5.5 Correctness details that are the actual feature

- **Blur in premultiplied alpha**, or transparent edges bleed dark/light halos. Non-negotiable.
- **Blur in linear light** (Lumina already renders linear/HDR; `tonemap`, `hdr.rs`) —
  consistent and more correct than legacy gamma-space browser blur.
- **Color ops in linearRGB** — the CSS Filter Effects default
  (`color-interpolation-filters: linearRGB`) and consistent with the linear pipeline.
  Expose a per-op `color-interpolation-filters`-style override (`linearRGB | sRGB`) so
  authors who need to match a specific legacy-browser look can opt into gamma-space ops.
- **Clamp-to-transparent** at the padded RTT edge so the Gaussian fades to nothing.
- **Physical-pixel RTT** (HiDPI), with premultiply/unpremultiply discipline at boundaries.
- **Nesting** composes via the bounds walk + depth stack. *(As-designed; the as-built
  arm renders nested filters as independent sibling layers instead — verified, warned,
  and pinned; see §7.3 item 5.)*
- **Interaction with backdrop blur:** an element's backdrop effect resolves into its
  backdrop first; the element + content (including that result) is the `filter` input.
  Define and test this ordering explicitly.

### 5.6 Reuse map

| Need | Reuse | New |
|---|---|---|
| Subtree → texture | `render_quads_and_text_to_texture`, `ViewTreeTargetPool` | extend for padded bounds + transparent/premult clear |
| Gaussian / large-σ blur | `pipelines/{blur,kawase,dual_filter}.rs`, `math/blur.rs` | point at the layer RTT, not the scene |
| Blit / composite / bounds | `backdrop_subpass.rs`, `ExpandedRect` | composite-with-parent-clip path |
| Color-matrix passes | `POST_PROCESSING_FILTERS_PLAN` `FilterPipeline` | invoke as chain stages |
| Stable id + dirty | scene-cache auto-keys, `DamageTracker` | `LayerFilterPool` keyed by id |
| Public API | existing `Filter`/`FilterChain` | `Blur`, `DropShadow`, `Style::filter` |

### 5.7 Tests

- **Unit:** bounds-expansion per op; σ mapping; chain segmentation (color runs collapse,
  spatial ops split); premultiplied invariants (blur of a uniform opaque field is
  unchanged; blur across an alpha edge yields no dark halo).
- **Behavioral:** cache hit when subtree unchanged, miss on visual-hash change / resize /
  param change; nested filter layers; `overflow:hidden` clips a blurred child (gel).
- **Golden:** `filter: blur` over text, over an image, over a gradient (gel gloss/glow);
  `drop-shadow` following glyph alpha; the full gel. WASM: RTT formats, async init,
  no `event_loop.exit`, `--release` size.

### 5.8 Premultiplied-alpha blur — the as-designed mechanism (resolves §5.3 step 3 / §5.5)

§5.5 calls premultiplied blur "non-negotiable" and §5.3 step 3 prescribes an explicit
premultiply pass. Tracing the live code — and verifying the blend constants against the
`wgpu-types` source — shows the mechanism is *simpler* than an added pass, and that the
§5.6 reuse map is optimistic: the existing blur pipelines are **not** reusable as-is.

**The layer RTT is already premultiplied, for free.** Every subtree pipeline (SDF
`sdf.rs:502/989`, material `material.rs:647…`, text) renders with
`wgpu::BlendState::ALPHA_BLENDING`, whose components are (`wgpu-types` `render.rs:181`,
`OVER` at `:131`):

```
color: SrcAlpha / OneMinusSrcAlpha     →  src.rgb·src.a + dst.rgb·(1-src.a)
alpha: OVER = One / OneMinusSrcAlpha    →  src.a       + dst.a  ·(1-src.a)
```

Render that into a transparent-black-cleared RTT and the colour channel accumulates
`Σ cᵢ·aᵢ·∏(1-aⱼ)` — exactly the **premultiplied** "over" of the stack — while the alpha
channel accumulates correct Porter–Duff coverage. So a normal straight render onto a
transparent target *is* the premultiply: premultiplied-linear colour + coverage α, no
extra pass. (Corollary — a latent inaccuracy worth a separate fix: the existing scroll /
alpha-mask RTTs composite back with *straight* `ALPHA_BLENDING`, double-applying α on
non-opaque pixels; masked today only because cached content is opaque.)

**The existing blur is unusable on content with transparent edges.** The Kawase /
DualFilter `_linear` variants `return vec4(rgb, 1.0)` (`kawase.wgsl:82`,
`dual_filter.wgsl:106/128`) — they force alpha opaque. The separable Gaussian
(`blur.wgsl:74-91`) keeps alpha but blurs **straight**, so transparent texels' arbitrary
RGB bleed into the halo. Neither premultiplies. Content blur needs a new premult blur.

**The pipeline — formats, spaces, blend at each boundary:**

```
subtree quads/text ──render, EXISTING pipelines (ALPHA_BLENDING)──▶  LAYER RTT
              clear (0,0,0,0)                                  Rgba16Float, LINEAR, padded ≥3σ
                      │   premultiplied-linear colour + coverage α, full float precision
                      ▼
                Gaussian H  ─────▶  ping  (Rgba16Float, premult-linear)
                      ▼
                Gaussian V  ─────▶  pong  (Rgba16Float, premult-linear)
                      │   plain 4-channel weighted average — (0,0,0,0) texels add nothing → no halo
                      ▼
   composite (PREMULTIPLIED_ALPHA_BLENDING, × opacity × parentClipMask) ──▶  parent scene_view
```

**`Rgba16Float` linear** (not the 8-bit sRGB pool): premultiplied low-α values are tiny;
8-bit sRGB quantises them to mush and mis-encodes premultiplied data. Linear float stores
them exactly and is HDR-correct — it matches the `hdr`-feature compositor format, so the
subtree pipelines already compile for it. The layer RTT format follows the compositor
format, as Phase 1 followed `surface_format`.

**The blur reuses `BlurPipeline` as-is — no new shader.** *(B1 finding, verified by
`tests/visual/premultiplied_blur.rs`.)* The premult-by-construction insight means the data,
not the shader, was the problem: `blur.wgsl`'s default `fs_main` (NOT the `_linear`
variants) is already a pure 4-channel weighted average — no sRGB round-trip, integer
texel-centre sampling — i.e. a premult-safe blur. Feed it premultiplied `Rgba16Float` and it
produces a correct premult blur. `BlurPipeline::new(device, format)` is format-parameterised
with a `ClampToEdge`/Filtering sampler and `blend:None`, so the only change is constructing
it for the float layer target. (The `_linear` variants in `kawase.wgsl`/`dual_filter.wgsl`
stay unusable — they force α=1.)

**Composite** with a new `PREMULTIPLIED_ALPHA_BLENDING` variant (color = `OVER`); layer
opacity and the inherited rounded-clip AA mask are scalar multiplies across all four
channels (valid on premultiplied data). This is where "filter first, ancestor clip second"
falls out — the clip is the composite mask, applied after the blur.

**Sampler:** with ≥3σ transparent padding, taps never escape the margin and the clamped
edge texels are transparent, so `ClampToEdge` (the tree's only sampler mode) is already
correct. `ClampToBorder`/`TransparentBlack` is optional hardening for when `ExpandedRect`
clamps the pad against the viewport.

| Decision | Resolution | Why |
|---|---|---|
| Intermediate format | **`Rgba16Float` linear**, RTT + ping-pongs | premult low-α precision; linear; HDR-correct; reuses HDR-format pipelines |
| Where premultiply happens | **Nowhere explicit** — straight-render-over-transparent *is* premultiply | no pass, no pipeline duplication, no SDF/text/material shader edits |
| Composite blend | **new `PREMULTIPLIED_ALPHA_BLENDING` variant** | premult "over"; also fixes the latent double-α |
| Blur algorithm | **separable Gaussian, σ-direct** for v1 | exact; DualFilter pyramid deferred (its `_linear` path zeroes α → needs a 4-channel-premult rewrite) |
| Source sampler | **`ClampToEdge` suffices** with ≥3σ pad | taps never escape the transparent margin |

**Colour-matrix stages mid-chain** (when colour ops interleave a blur): the working buffer
is premultiplied, but a CSS matrix acts on straight colour, so an interior matrix stage
unpremultiplies (`rgb / max(a, ε)`) → applies the matrix → re-premultiplies by output α
(the seven named ops keep the α row identity, so this is exact). The whole-frame Phase-1
colour pass stays straight and is untouched.

**New artifacts (smaller than first scoped — the blur is reuse):** a premult composite
variant (`PREMULTIPLIED_ALPHA_BLENDING` + a 4-channel mask multiply, ~60 lines) and the
`Rgba16Float` premult RTT / ping-pong targets. **Reused unchanged:** the blur itself
(`BlurPipeline` constructed for the float target — H/V passes), subtree render (extend
`render_clipped_quad_groups_to_target` / `render_text_groups_to_target` for padding/origin
only), rounded-clip mask (`blit.wgsl`), Gaussian weights (`math/blur.rs`), `ExpandedRect`
3σ math.

**Build-time checkpoints:** (1) the subtree pass clears `(0,0,0,0)` and writes the alpha
attachment (both existing RTT paths do); (2) `Rgba16Float` is renderable + filterable on
the test adapter; (3) a golden of blur over a hard alpha edge shows a symmetric fade with
no dark fringe — the one test that proves premult correctness.

## 6. The gel, reassembled (end-to-end parity proof) — ✅ BUILT (2026-07-03)

The reassembled gel exists: `tests/visual/gel.rs` builds the whole button from the public
`View`/`Style` API (no hand-built quads) at the reference's own scale (1em = 48px), walks it
through the real scene generation (`compute_layout_with_text` for shaped-width label
centring), and renders it through the compositor — pinstripe body, four stacked shadows,
blurred shine/glow bands clipped by the pill, black tracked label with the blue text-shadow.
Its tests hold what can be stated: the gloss stays inside the pill, `:focus` (the same stack
plus the fifth shadow) changes nothing inside it and turns the background beside it blue, and
gamma compositing keeps the body saturated. The resting and focus renders, visually inspected
against the reference screenshot, go to review rather than to stored images.

**Named deviations from the browser render** (mechanisms identified, ledgered — not
mysteries): the gel reads lighter/less saturated because Lumina composites and interpolates
in linear light while browsers do both in gamma sRGB (§7.3 item 11 — e.g.
`rgba(0,65,184,.625)` over white is `(96,136,211)` in a browser, `(168,174,215)` linear).
*(Two earlier deviations have since closed: the shine's over-half corner arcs (§7.3 item 12
— the goldens use the raw CSS radii `2em 2em .5em .5em`, normalized by the engine's
border-radius overlap rule), and the `.025em` text stroke (§7.3 item 13 — in the goldens as
a 0.6px outside-only same-color outline, the centered→outside width mapping, now that the
partitioned-coverage fix renders sub-pixel strokes as a crisp fattening, not a halo).)*

| CSS | Lumina primitive | Status |
|---|---|---|
| body `linear-gradient` 3-stop | `inline_gradient` | ✅ in the golden |
| `border-radius: 1000px` (pill) | `corner_radii` | ✅ in the golden |
| `box-shadow:` 2 outer + 2 inset (+ spread) | `Style::box_shadow(vec![…])` | ✅ §4, in the golden |
| `:focus` adds a 5th shadow | push one more `Shadow` | ✅ §4, `gel_button_focus` |
| `overflow: hidden` clips pseudo-elements | `overflow(Hidden)` + radius → alpha mask | ✅ clips the *blurred* shine — filter first, clip second |
| `:before` top shine: gradient + `filter: blur(1px)` | child view, `inline_gradient` + `.filter(Blur(1.0))` | ✅ §5, in the golden |
| `:after` bottom glow: gradient + `filter: blur(3px)` | child view, `inline_gradient` + `.filter(Blur(3.0))` | ✅ §5, in the golden |
| `2em 2em .5em .5em` asymmetric radii on shine | `corner_radii` per-corner | ✅ in the golden |
| `text-shadow` on the label | `View::text_blur_shadow` → `TextShadow` | ✅ audit resolved: exists, in the golden |
| `-webkit-text-stroke: .025em #000` | `View::text_outline` at half the CSS width | ✅ §7.3 item 13, in the golden |

Every layer is an instanced quad or one cached filter RTT; nothing required a hack.

## 7. Phasing

| Phase | Status | Scope | Depends on | Unblocks |
|---|---|---|---|---|
| **A** | ✅ **done** | `box_shadow`: `ShadowBuffer` + VS expansion loop + FS shadow loop + `erf`/closed-form in `sdf.wgsl`/`math/sdf.rs`; remove flat shadow fields | — | the gel's shadows; better single shadows everywhere |
| **B** | ✅ **done** | **B0 + blur + premult composite + isolation tag + GPU dispatch arm + caching + text-in-filter + colour-matrix segments** — `filter: blur()` and the colour `filter()` family (grayscale/saturate/invert/sepia/hue-rotate/brightness/contrast) render end to end on quads, gradients, and text, cached across frames (§7.2). `DropShadow` landed as Phase C (below) | scene cache, blur pipelines | the colour `filter()` family + blur on anything; the gel's gloss/glow |
| **C** | ✅ **done** | `DropShadow` op (alpha blur → offset → tint → under; §7.2) | B | content drop-shadow parity |
| — | ✅ **done** | color-matrix ops as chain stages (premult-aware pass; §7.2) | B (the colour pass itself is done — POST Phase 1, `57c2b25`) | full `filter` color family |

A is independent of B/C and shipped first. Caching is **inside B's definition of done**,
though the executor may be built blur-first-then-cache to derisk.

### 7.0 Phase A as-built (2026-06-03)

What shipped, including a few things the original §4 design didn't anticipate:

- **Stacked outer + inset shadows, spread, σ = blur/2.** Rounded rects use the exact
  Wallace closed form; other shapes use the `gaussian_coverage(sdf)` fallback. Math in
  `math/sdf.rs` (unit-tested vs brute-force 2-D convolution), mirrored in `sdf.wgsl`.
- **`ShadowInstance` buffer at `@group(1) @binding(4)`.** `QuadMaterial` shrank 496→464 B
  (flat `shadow_*` → a `(shadow_offset, shadow_count)` u32 range). The shadow buffer +
  range-dedup fold into `MaterialCache::get_or_insert(impl Into<Material>)`: identical
  shadow lists share a range, so identical materials still dedup. `Material::build()`
  `debug_assert!`s shadows are empty (it can't intern — that's the cache's job; this is
  a low-level escape hatch, not on the `Style`/`Quad`/`View` path a normal dev uses).
- **`Style.box_shadows: Vec<Shadow>`**, `StyleOverride` lerps element-wise.
- **CSS-correct clip (deviation from old behavior):** outer shadows are clipped strictly
  *outside* the border box and no longer bleed through semi-transparent fills. The
  interior-elision guard became `shadow_count == 0u`.
- **Bevel rename:** the directional light effect `inset_*` → `bevel_*` (`Material::bevel`,
  `calculate_bevel`). "inset" now means only the CSS inset *shadow*. (§8, §9)
- **Shareable themes:** the TOML theme format (`src/tools/style_format.rs`) gained a
  CSS-style `box_shadow` string in both directions (`StyleDef::to_style` /
  `with_box_shadows`), so stacked shadows survive plaintext theme round-trips.
- **Tests:** lib green (3249 default / 3467 `devtools`); GPU visual suite 179/180 (the
  one failure, `sdf_vs_alpha_mask_aa::corner_pixels_match`, pre-exists on the base
  commit). 4 box-shadow goldens + a dedup test.
- **`lumina-ui` impact:** breaking — removed flat `Style`/`StyleOverride` shadow fields
  and the `Material::inset` builder. Consumers updated to `.shadow(...)`/`.bevel(...)`.

Commits: `lumina` `0ab8816` (merge of `031b3bb` engine + `372683c` TOML themes);
plan/doc `d9baee6`.

### 7.1 Cross-plan landing order (this plan + `POST_PROCESSING_FILTERS_PLAN`)

The two docs are not peers: this one is the design of record and amends the other (§2).
The full sequence across both:

1. **Phase A — stacked box-shadows (§4).** Lands first. Self-contained; depends on
   neither filter track. Carries the pre-1.0 breaks (remove flat `shadow_*`; rename
   `inset_*` → `bevel`) — cheapest to land *before* more code binds the old shadow API.
2. ✅ **`POST_PROCESSING_FILTERS_PLAN` Phase 1 — `Filter` enum + `ColorMatrix` +
   color-matrix pass.** *Done (2026-06-03, `lumina` `57c2b25`).* The shared type the §5.1
   extension builds on. As-built (full notes in that plan's "Phase 1 — As-Built"): the pass
   is `ColorMatrixPipeline`, **not** `FilterPipeline` — that name is reserved for the §5
   layer pipeline; composition is `ColorMatrix::then` (the draft's `multiply`/`fold` order
   was wrong for CSS left-to-right); luminance unified to Rec.601. Phase 2 skipped
   (superseded by §5); the "blur/drop-shadow already implemented" rows struck (§2).
3. **Phase B — filter-layer pipeline core + `Blur` + caching (§5).** Depends on the
   scene-cache auto-keys + blur pipelines (both done) and the enum from step 2.
4. **Color-matrix ops as chain stages** — fold step 2's pass into B's executor (§5.2).
5. **Phase C — `DropShadow` op (§5).** Depends on B. **Done** (§7.2).
6. **`POST_PROCESSING_FILTERS_PLAN` Phase 3 — blend modes + convolution.** Independent,
   lowest priority.

**Fork at step 2 — resolved (a), with a correction.** The whole-output integration was
built to exercise the color pass end-to-end before B consumes it. But the design's
`RenderRequest.filter` doesn't fit the live compositor — there is no single `RenderRequest`
entry; apps render via `render_instances` / `render_with_auto_backdrop` /
`render_clipped_quads`, each writing straight to the output. So the whole-frame filter
shipped as persistent compositor state — `Compositor::set_output_filter(impl Into<FilterChain>)`
/ `clear_output_filter` — applied at the real choke points (a thin wrapper over
`render_with_instances`, which both `render_instances` and auto-backdrop funnel through,
plus the `render_clipped_quads` finalize). It renders the scene to an offscreen target,
then one colour-matrix pass writes the graded result to the output; format-safe
(`surface_format`, correct under HDR), zero-cost when unset. Verified with pixel-sampling
GPU tests, not a stored golden (those are GPU-env sensitive here). The estimate was ~50
lines; the live render flow made it larger. **Not covered:** the low-level `render_to_view`
entry (used by `OverlayCompositor`); HDR is correct by construction but untested.

### 7.2 Phases B & C — as-built (2026-06-05 → 2026-07-02, branch `filter-pipeline`)

On `filter-pipeline` (worktree `../lumina-filter-pipeline`); **not pushed**. `main` — including the
clipped-traversal consolidation (below) — is merged in (`4fb22c6`).

**B0 — CPU foundation (`bcd60c9`).** Pure/unit-tested, no GPU:
- `Filter` gains spatial markers `Blur(σ)` and `DropShadow{offset,blur,color}`;
  `Filter::as_color_matrix() -> Option` (`None` for spatial), `is_spatial()`, `sigma()` (the σ
  convention pinned once: `blur(r)`→σ=r, `drop-shadow` blur→σ=blur/2). `api/filter.rs`.
- `FilterChain::segments() -> Vec<FilterSegment>` (the executor's input — colour runs fold,
  spatial ops split, order preserved), `has_spatial()`, `spatial_padding()` (3σ / offset+3σ).
  `to_color_matrix()` kept but now skips spatial ops, so the whole-frame path is unchanged.
- `Style::filter: FilterChain` + `StyleOverride::filter`, mirroring `box_shadows` (builder,
  `apply_override` swap-at-midpoint, fed into `visual_hash` ⇒ a filter change invalidates the
  layer cache in B2). `api/style/`.

**Blur correctness banked (`70f2ae9`, `71ea6a2`).** The load-bearing unknown, resolved and
proven before integration:
- **The blur reuses `BlurPipeline` as-is** — `blur.wgsl` `fs_main` is already a premult-safe
  4-channel average; only the *data* (premultiplied, by construction) and the composite are
  new (§5.8, corrected). No new shader / `LayerBlurPipeline`.
- `tests/visual/premultiplied_blur.rs`: pixel-sampling proofs (no fringe across a transparent
  edge, symmetric/monotonic Gaussian ramp, uniform-field unchanged) + a viewable 3-panel PNG,
  `tests/golden/premultiplied_blur/premult_vs_straight.png` (source | premult glow | straight
  fringe). Run: `cargo test --features testing --test visual -- --ignored premult`.

**Premult composite primitive (`8f1ab33`).** The one genuinely new shader-side piece — done and
proven in isolation. `fs_premult_composite` (`blit.wgsl`) scales all four premultiplied channels
by opacity × the inherited ancestor clip (scaling α alone would unpremultiply → fringe);
`PremultCompositePipeline` + `create_premult_composite_variant` composite with
`PREMULTIPLIED_ALPHA_BLENDING` (colour = `OVER`). The clip is decoupled from `dest_rect` (scissor
for a sharp rect, SDF for rounded) so it masks the *filtered* result — "filter first, ancestor
clip second". 3 pixel tests (`tests/visual/premult_composite.rs`): exact premult over, opacity
scales all channels, rounded clip masks corners.

**Clipped-traversal consolidation — prerequisite, landed on `main` (`851cf22`, merged `4fb22c6`).**
The live code had *three* overlapping quad-generation walks (the cached scene walk; screen
transitions' animated-clipped walk; a test-only walk), each re-deriving clip state by hand —
exactly how a feature gets threaded into one path and silently dropped on another (a filtered
element would have lost its blur mid-screen-transition). Consolidated as its own branch off `main`
(disjoint from the filter work, so it merged back clean): `generate_clipped_scene` is now the one
producer; screen transitions call `generate_clipped_scene_uncached`; the test walk is a thin
wrapper. One walk to tag.

**CPU isolation tag — done (this commit).** `FilterRegion {chain, bounds}` on `ClippedQuadGroup` +
`TraversalContext`, threaded through the one `generate_clipped_scene_recursive`: a filter tags the
element's own quads *and* every descendant (subtree isolation — unlike `alpha_mask`'s
child-clipping), forming one non-mergeable layer group (exact-equality match: a subtree shares one
byte-identical region; distinct filters differ). Cache-correct — `CachedRawQuad.filter` + the
inherited filter folded into `hash_traversal_context` via new `Filter`/`FilterChain::hash_params`
(`f32` blocks deriving `Hash`), so a keyed subtree under an *animating* filter ancestor re-renders
instead of replaying a stale tag. `LayerTransform::apply_clip` transforms `filter.bounds` like the
mask bounds. Pixel-neutral until the arm consumes the tag. 5 unit tests (leaf isolation, subtree,
non-mergeability, cache-hash distinction, `hash_params`); lib green (3286).

**GPU dispatch arm — DONE (`27e5861`).** `filter: blur()` now renders end to end. Steps 1–4
of the original list, as built:
1. **Bridge** — `ClippedGroupRange.filter` carries the `FilterRegion` from the tagged group;
   filtered groups get the no-op per-instance clip sentinel (the subtree renders full-bleed,
   the ancestor clip applies at the composite).
2. **Targets** — `layer_filter_pool: ViewTreeTargetPool` at the **compositor render format**
   (`sdf_pipeline.surface_format()` — `Rgba16Float` under `hdr`, surface format otherwise, the
   format the SDF pipeline already targets so the subtree pass validates). `acquire_exact`
   hands out the subtree RTT + two blur ping-pongs at exact size (RTT viewport = texture, so
   the composite samples the whole texture); reset per frame beside `alpha_mask_pool`.
3. **Padded subtree render** — the content range renders into the RTT via
   `SdfFrameUniforms.viewport_offset` (the alpha-mask arm's mechanism) with the ≥3σ margin from
   `spatial_padding()`. Quads/gradients only at this commit — **text-in-filter landed next**
   (see "Text-in-filter — DONE" below); the alpha-mask arm is still quads-only into its RTT.
4. **Dispatch arm** — first branch in `render_clipped_quad_groups`, so it owns a filtered group
   even when it also carries an inherited clip/mask; the stencil/alpha-mask/batched-plain arms
   are guarded so a filtered group is never coalesced or batched away. Walks
   `FilterChain::segments()` ping-ponging RTT→ping→pong (Blur → H/V at σ×scale via the shared
   `BlurPipeline`), then composites back with `PremultCompositePipeline`, applying the inherited
   `clip_rect` scissor + `alpha_mask` SDF clip **at the composite**. **Single stratum** (filter ×
   backdrop §5.5 is logged, not mis-rendered); Blur segments only *at this commit* — the premult-aware
   colour pass landed next ("Colour-matrix segments — DONE" below); drop-shadow stays logged + skipped
   (Phase C).

Adjacent load-bearing fix (`b76c1c7` + regression test `3609655`): `BlurPipeline`'s H/V passes
now build **isolated uniform buffers per encode** instead of two shared ones — required because
the arm encodes multiple blurs per frame (the gel's gloss `blur(1px)` and glow `blur(3px)`), and
shared buffers would lose all but the last σ to the deferred-write clobber. Also fixed a latent
multi-region backdrop-blur bug.

Integration proof (`tests/visual/layer_filter.rs`, through the real compositor): a behavioral test
(filtered measurably blurred vs unfiltered baseline), a premult test (white halo only brightens its
background, radial fade monotonic — no dark fringe), and a **stored golden** of the gel gloss
(`tests/golden/layer_filter/gel_gloss_blur.png` — a blurred translucent vertical-gradient lozenge),
graduating the synthetic-disc proof to actual UI. (The "stored goldens are GPU-env sensitive here"
caveat was debunked on `main` — `compare()` is reliable; goldens are the primary regression gate.)

**Caching — DONE (`f46646f`).** A static filtered element is now rendered + blurred once, then
composited from a cached texture until its content changes.
5. **`LayerFilterCache`** (`compositor/layer_filter_cache.rs`) — finished blurred layers in
   persistent `Arc<ViewTreeTarget>`, modelled on `content_layer.rs`; retires unused entries into a
   same-size reuse pool so an *animating* filter recycles a texture rather than churning
   allocations (never worse than the uncached pool). Cleared on resize, retired each frame.
   **Resolved deviation from §5.4 (simpler, equivalent):** the isolation tag already puts the whole
   subtree in one group, so the cache keys on a **self-contained content fingerprint** of that
   group (`layer_filter_cache_key`: `Style::visual_hash` + size per quad, positions taken *relative
   to the element origin* so a pure translation reuses the blur; + chain params + layer size/scale)
   rather than bridging the scene-cache `dirty_keys` into the compositor. The fingerprint changes
   exactly when the blurred result would, covers descendant changes for free (they are in the
   group's quads), works for unkeyed elements, and needs no `SceneCache::is_dirty` exposure. The arm
   composites on a hit and skips the render + blur; on a miss it runs the chain then copies the
   result into the cache. Behavioral tests: miss-once-then-hit (byte-identical), content-change
   miss, translation-invariant hit; hit/miss via `take_layer_filter_cache_stats`.

**Text-in-filter — DONE (`b353f49` CPU half + `581a55b` GPU half).** A filtered subtree's text now
renders into the layer RTT and blurs *with* it, instead of drawing sharp on top — closing the v1
boundary above. Two halves:

- **CPU — tag the glyphs.** A filtered subtree's quads form one isolation group, but its text travels
  separately through `queued_text`, so each glyph needs a handle back to *its* layer. New
  `FilterRegion::identity()` (chain params + element bounds) is that handle; `PositionedText`/
  `QueuedText` gain `filter_layer: Option<u64>`, set at the `generate_clipped_scene` emit point from
  the effective filter and carried through `queue_positioned_text`. It survives the scene-fragment
  cache for free — text replays wholesale and `hash_traversal_context` already folds the inherited
  filter, so a stale tag can't replay under a changed ancestor filter. The other text walks
  (web bridge, inspector) tag `None`; the live arm is fed by `generate_clipped_scene`.
- **GPU — render into the RTT.** A new filtered-text phase in `render_clipped_quads` carves the
  tagged glyphs out of the normal phases, groups them by layer identity, matches the group, shifts
  positions into the layer's padded RTT-local space (so the existing accumulation scales them to
  physical RTT pixels), clips none (full-bleed — the ancestor clip applies at the composite), and
  accumulates them into the shared text buffers as per-group ranges hung on the `ClippedGroupRange` —
  the same shape as the scroll phase. The arm draws those ranges via `render_text_ranges_to_rtt`
  between Pass 1 (quads) and Pass 2 (blur), so the text blurs with the layer. That helper is the
  general "draw these glyph ranges into this RTT at this viewport" primitive: it builds a *fresh
  uniform per layer* (the RTT viewport differs from the main pass; a shared one would clobber under
  deferred writes), kept alive by the encoder — the blur pattern. It is arm-agnostic, so the
  alpha-mask arm's RTT text (the analogous follow-up, with its own CPU association + mask-clip
  semantics) can adopt it unchanged.
- **Cache.** The subtree's text (string / metrics / colour / font / style, position relative to the
  origin so a translation still hits) folds into `layer_filter_cache_key`, so a relabel re-blurs
  instead of compositing stale glyphs.
- **Adjacent load-bearing fix:** a filtered group with no quads of its own is no longer dropped as
  "empty" — a standalone blurred label is text-only and still needs the arm to run.
- **Scope (honest):** plain + styled (shadow/outline) text. Vibrant text in a filter stays unfiltered
  (it samples the live backdrop) — deferred and logged, not dropped. The styled text pipeline gained
  the matching `create_rtt_uniform_resources`; `CompositorTestHarness::new_with_text` is the test
  affordance.
- **Tests** (`tests/visual/layer_filter.rs`, real compositor → readback): blurred glyph edges
  measurably softer than a sharp baseline; a text edit misses the cache while an unchanged label hits
  byte-identically; a viewable golden (`tests/golden/layer_filter/blur_text.png` — a soft "Frost").
  Plus three lib unit tests for the identity + tag (matching, cache-replay, distinctness).

**Surfaced follow-up (tracked, deferred): alpha-mask-arm text.** This work exposed a *parallel*
gap in the sibling arm: text inside an `overflow:hidden` + `border-radius` container (or any
`alpha_mask`) is clipped to the bounding **rect** only — `text.wgsl` does a rectangular `discard`,
and the rounded R8 mask is applied solely to the quads in the alpha-mask RTT. So a glyph that reaches
a rounded corner shows beyond the arc. It is real but **narrow** (only visible when text reaches the
corner/edge; padding hides it in most UIs) and has **no current consumer**, so it is deferred rather
than fixed under text-in-filter's momentum. Two ways to close it, to be chosen deliberately when a UI
needs it:
- **(A) RTT route** — route masked text into the alpha-mask RTT via the now-general
  `render_text_ranges_to_rtt`, so the existing R8 mask composite clips it. Needs a *new* CPU
  association (text → mask by identity, plus the arm's group **coalescing**) and the same
  "don't-skip-empty-filtered/masked-group" handling. ≈ this task's size; isolated to the alpha-mask
  arm (low blast radius); handles arbitrary mask shapes + feather for free.
- **(B) fragment shape-clip** — extend the text shader's rect clip to a rounded-rect SDF coverage
  test (carry `corner_radii`, multiply glyph alpha). Smaller, no RTT, faster; but touches the
  *universal* text path (every glyph — needs care + goldens) and cleanly covers only the rounded-rect
  case (ellipse/feather still want (A)). **Likely the better fix for the common case.**

**Colour-matrix segments — DONE (`6e98e69` primitive, `ab9f5a1` arm).** The arm now runs a chain's
colour run as a real premult-aware pass, so the colour `filter()` family works on a layer (alone, or
interleaved with blur — `blur(3px) grayscale(1)`). The colour pass itself is just the §5.8 mechanism,
no new maths.
- **Premult-aware variant (`6e98e69`).** `color_matrix.wgsl` gains `fs_premult` beside the untouched
  straight `fs_main`: unpremultiply (`rgb / max(a, ε)`) → apply the matrix on straight colour → clamp →
  re-premultiply by the *output* alpha. Exact for the alpha-identity named ops; a coverage-0 texel
  re-premultiplies its matrixed offset back to `(0,0,0,0)`, so no colour leaks across the alpha edge.
  `ColorMatrixPipeline::new_premultiplied` selects it via a shared `with_entry_point`; same
  params/uniform/`encode` as the straight `new`, built at the layer render format beside
  `layer_filter_composite`. Pass-level pixel proofs in `tests/visual/premult_color_matrix.rs` (offset
  scaled by coverage; no fringe across an opaque→transparent edge — only offset ops like `invert` expose
  the discipline, since a linear matrix commutes with the scalar premultiply). The whole-frame straight
  output filter is untouched.
- **Ping-pong generalised (`ab9f5a1`).** The chain loop tracked blur's hardcoded `rtt→ping→pong`; now it
  tracks the buffer holding the latest result and rotates each pass to a free target (`(i+1)%3`, source ≠
  target — you can't sample and render one texture), valid for any Blur/Color interleaving. A single Blur
  still walks `rtt→ping→pong`, so its goldens are byte-unchanged. A `Color` segment is one premult pass;
  an exact-identity fold (`brightness(1.0)`, …) skips its no-op pass.
- **Adjacent load-bearing fix (`a998045`).** `encode_copy_opaque_isolated` built its source bind group
  via the address-keyed `get_or_create_bind_group` cache; its callers pass stack-local views (the persist
  copy's `&current`), whose address repeats frame to frame, so two consecutive cache misses persisted the
  first miss's content for the second. Latent for blur (the cache test is miss→hit→miss, never two misses
  in a row); surfaced once colour exercised back-to-back distinct-filter misses. Now builds the source
  bind group fresh, matching the method's name + `encode_copy_isolated`.
- **Tests** (`tests/visual/layer_filter.rs`, real compositor → readback): grayscale desaturates a
  saturated layer (R≈G≈B); invert swaps red→cyan; a `blur(σ) grayscale(1)` chain is both softened and
  neutral (both segments ran); blur and a colour op commute in premultiplied-linear space (a premult
  round-trip bug would diverge the orders); a colour-param change misses the cache while an unchanged
  chain hits (also regression-guards the bind-group fix); a viewable golden of a grayscale lozenge scoped
  over an untouched blue surface (`tests/golden/layer_filter/grayscale_layer.png`). CSS order is honoured
  structurally — `segments()` unit tests fix the order; the named colour ops genuinely commute with blur,
  so no pixel-distinguishable order-swap exists for that pair.

**Drop-shadow segments — Phase C, DONE (2026-07-02: `e842eb9` pass primitive, `7e9c15a` padding
fix, `c193487` arm + tests + golden).** `filter: drop-shadow(x y blur color)` now runs on a layer:
blur the content's alpha, offset it, tint it, composite the content **over** it — all
premultiplied-linear.
- **One genuinely new pass, half reuse.** The blur half is the shared Gaussian unchanged: the
  premultiplied working buffer's alpha channel *is* coverage, so `BlurPipeline` H/V over the whole
  buffer yields the blurred coverage `a_blur` for free (σ = blur/2, the box-shadow convention —
  `Filter::sigma()` pins it). The new piece is `DropShadowPipeline` (`drop_shadow.wgsl`): one
  fullscreen pass sampling the blurred buffer at `uv − offset` and the untouched content at `uv`,
  emitting `content + tint·(1 − content.a)` with REPLACE, where
  `tint = (color.rgb·color.a, color.a)·a_blur` — premultiplied by construction. Both samples
  unconditional (WebGPU uniform control flow); out-of-range offset taps zeroed by a branchless
  `step()` mask, so the pass never depends on how generously its source was padded. Isolated
  uniform + fresh bind groups per encode (the `ColorMatrixPipeline` discipline). A zero-blur
  (hard) shadow skips the Gaussian and cuts the shadow from the content's own alpha.
- **Three scratch buffers still suffice — no pool growth.** The H/V blur writes the two
  non-content targets (content at `cur` survives), and by composite time the H intermediate is
  dead (the V pass consumed it), so it becomes the composite target — distinct from both sources.
  Either way the segment lands on `(cur + 1) % 3`, so the generalized rotation holds for any
  Blur/Color/DropShadow interleaving.
- **Adjacent load-bearing fix (`7e9c15a`):** `spatial_padding()` gave the shadow's *away* side only
  `max(0, 3σ − offset)`, but the blurred coverage is computed in the same RTT, so that side needs
  the full 3σ of blur working room — the old padding truncated the shadow's near-edge soft ramp
  into a hard cut (visible under translucent content). Every side now keeps 3σ; the offset adds
  only to the side the shadow moves toward.
- **Cache: no changes needed** — `chain.hash_params` already folds offset/blur/colour, so a shadow
  param change misses correctly (verified behaviorally).
- **Tests.** Pass-level pixel proofs in `tests/visual/premult_drop_shadow.rs` (banked before
  integration, house pattern): shadow lands at `+offset` only, tint is the premultiplied product,
  opaque content hides the shadow, translucent content blends OVER it, out-of-range band is exactly
  zero (not a ClampToEdge smear). Integration in `tests/visual/layer_filter.rs` through the real
  compositor: offset one-sided shadow with the core untouched (under, not over); `drop-shadow(…)
  blur(σ)` runs both segments; **drop-shadow does NOT commute with colour ops** (a red shadow
  before `grayscale(1)` grades neutral, after it stays red) — the meaningful ordering probe, since
  blur/colour genuinely commute; two *consecutive misses* with different params each render their
  own shadow (regression guard for the stale bind-group aliasing class) then an unchanged chain
  hits byte-identically; and a stored golden of a coral card with a soft down-right shadow
  (`tests/golden/layer_filter/drop_shadow_layer.png`), visually inspected.

**Remaining under §5:** none — the chain executor runs Blur, Color, and DropShadow segments.
Everything still open lives in §7.3, the single ledger.

### 7.3 Outstanding ledger (post-C — the one place to look)

Everything not finished by this plan's work, consolidated so nothing survives only as design
prose or a session memory. Two kinds of item: **deferrals** (deliberate scope cuts, logged at
the render site, not mis-rendered) and **unvalidated design claims** (§5 states them in design
voice; no as-built code or test backs them — treat each as unknown until verified).

**Deferrals (deliberate, logged):**
1. **Filter over a backdrop region (§5.5).** A filtered group that also carries a backdrop
   effect renders without its backdrop (`tracing::warn!` in the dispatch arm). The design
   ordering — backdrop resolves first, then the element + that result is the filter input — is
   specified in §5.5 but unbuilt. The largest capability gap left: frosted glass *plus* a
   content filter. → **Promoted to `FILTER_OVER_BACKDROP_PLAN.md` (2026-07-21).**
2. **Alpha-mask-arm text.** Text in an `overflow:hidden` + rounded container clips to the
   bounding rect only; glyphs reaching a corner overflow the arc. Two sized options above
   (text-in-filter block); (B) fragment shape-clip likely right for the common case. No current
   consumer.
3. **Vibrant text inside filters.** Stays unfiltered (it samples the live backdrop); logged in
   the text-in-filter block.
4. **DualFilter pyramid for large σ (§5.8 decision table).** The separable Gaussian is exact
   but O(σ) taps per pixel. The premultiplied pyramid now exists — `Filter::ProgressiveBlur`
   builds a mip chain on the layer target and resolves it per pixel
   (`pipelines/mip_pyramid.rs`, `docs/completed/PROGRESSIVE_BLUR_PLAN.md`); a uniform-σ fast path is that
   resolve with a degenerate ramp, not yet wired to `Blur`. Performance, not correctness.

**Unvalidated design claims (verify before relying on them):**
5. **Nested filter layers — VERIFIED (2026-07-03): independent sibling layers, not composed.**
   A filtered descendant *replaces* the inherited tag (`view_tree_scene.rs`), so its subtree is
   its own isolation layer beside the ancestor's: each chain runs over exactly its own subtree
   (isolation correct), but the ancestor's chain never processes the inner element's filtered
   result — a blurred parent leaves a filtered child sharp (composition incomplete). The scene
   walk warns at the tagging site; `nested_filter_splits_into_independent_sibling_layers`
   (`view_tree_tests.rs`) pins the split as the contract. Closing it needs a **layer-in-layer
   composition primitive** — render the inner layer first, feed its composite into the outer
   chain's RTT (the §5.4 "depth stack", never built). Now a tracked deferral, not an unknown.
6. **Root/window-level filter (§5.4, §8 item 4).** Allowed by construction (the root is an
   element) but never exercised; the pool has no budget test for one window-sized target.
7. **Per-op `color-interpolation-filters` override (§5.5, §9) — ✅ DONE (2026-07-13,
   `color-space` branch).** `FilterChain::filter_space(BlendSpace)` per element and
   `BackdropConfig::filter_space`; `Srgb` runs blur/colour-matrix/drop-shadow on
   gamma-encoded values. Building it exposed that the old `linear_space` shader variants
   double-decoded sRGB-format samples (default backdrop blur ran in ~γ4.8 space) — fixed,
   all backdrop goldens regenerated. See `PER_OPERATION_COLOR_SPACE_PLAN.md`.

**Capstone + consumers (the point of the plan):**
8. **Reassemble the gel (§6) — ✅ DONE (2026-07-03).** `tests/visual/gel.rs` + two goldens
   (resting and `:focus`), built entirely from the public `View`/`Style` API. The
   `text-shadow` audit row resolved: the path exists (`View::text_blur_shadow`) and the
   golden exercises it.
9. **`lumina-ui` consumer work.** Widgets gaining `box_shadow` + `filter` (header "Repos
   touched") — not started; nothing outside the engine's tests exercises the primitives yet.
10. **Merge — ✅ DONE.** The `filter-pipeline` branch merged to `main` at `8f9577a`.

**Browser-parity gaps surfaced by the gel reassembly (engine-wide, beyond this plan's §5):**
11. **Gamma-sRGB compositing/interpolation option — ✅ DONE (2026-07-13, `color-space`
    branch).** As built: `RendererConfig::css_compat_colors()` /
    `with_blend_space(BlendSpace::Srgb)` renders through a raw UNORM view so hardware
    blends encoded bytes; fragments gamma-encode output; the blend space is *derived*
    from the render format (`BlendSpace::of_format`), never stored. Gradient
    `ColorSpace::Srgb` (`in_srgb()`) covers interpolation; simple-gradient defaults
    follow the blend space. Acceptance: `rgba(0,65,184,.625)` over white reads the
    browser `(96,136,211)` under gamma vs. linear's `(168,174,215)` —
    `tests/visual/blend_space.rs` computes both from the transfer functions;
    the gamma-space gel button is the browser-parity capstone, in review. See
    `PER_OPERATION_COLOR_SPACE_PLAN.md` for the full as-built (including the blur
    inversion fix this uncovered).
12. **Corner arcs taller than half the box — ✅ DONE (2026-07-05, `corner-radius` branch).**
    As built: `math::normalize_corner_radii` implements the CSS overlap rule (all four radii
    scale by the one factor `min(edge / adjacent-radii sum)`), applied at `Quad::to_instance`
    (the union point for all quad geometry), at `ClipRegion`/`AlphaMaskRegion` construction
    (which also now derive from the *scaled* effective radii, fixing a latent unscaled-radii/
    scaled-bounds mismatch), and mirrored in WGSL replacing the fragment shaders' per-corner
    half-size clamp (the backstop for direct `QuadInstance` builders). `sd_rounded_box` gained
    a general path for over-half radii: the plan's tangent-point *selection* idea has a real
    hole — two over-half arcs on opposite corners (`[28,0,28,0]` on 40×30, valid CSS) have
    overlapping governing regions, so no single-corner pick is exact — so the shape is instead
    evaluated as the intersection of four unbounded rounded-corner region SDFs (fold by the
    corner's signs, max the four); exact interior + near-boundary, far exterior underestimates,
    and radii ≤ half-size keep the old quadrant formula bit-for-bit (pinned by a unit test;
    golden corpus byte-identical except the two fixtures that always carried over-half radii,
    `accessibility/fallback_corner_radii` and `layer_filter/gel_gloss_blur`, which now render
    the true arcs). Gel goldens regenerated at the raw CSS radii — workaround gone. Boundary
    exactness is proven against a brute-force CSS boundary polyline; `corner_radius/` goldens
    pin over-half fills and an over-half `overflow:hidden` clip end-to-end.
13. **Sub-pixel text outlines render as a soft halo — ✅ DONE (2026-07-12,
    `text-stroke-compositing` branch).**
    As built: the bug was compositing, not sampling. The ring (`dilated − fill`) and the
    fill are nested coverages of one shape — their union IS the dilated glyph — but both
    outline shaders stacked them as independent alpha layers (`alpha_over` in
    `styled_text.wgsl`, `outline_visible·(1−fill_alpha)` in `sdf_text.wgsl`),
    under-covering wherever both are fractional: dilated 1.0 + fill 0.5 + same-color
    opaque stroke composited to 0.75 instead of 1.0. At ≥3px widths only a ~1px sliver of
    the ring sits in that regime; at sub-pixel widths the entire stroke does — the halo.
    Fixed by partitioning the pixel instead: with `D = max(outline, fill)`, `F = fill`,
    straight paints `(c_f, a_f)`/`(c_s, a_s)`, the glyph+stroke layer accumulates
    premultiplied as `rgb = c_s·a_s·(D−F) + (c_f·a_f + c_s·a_s·(1−a_f))·F`,
    `a = a_s·(D−F) + (a_f + a_s·(1−a_f))·F` — a same-color opaque stroke becomes pure edge
    displacement. The 16-tap dilation is untouched (near-exact at sub-pixel widths); the
    shadow stays an independent layer; the `width == 0` branch is the old fill-only path
    bit-for-bit (plain-text golden corpus byte-identical). Semantics documented on
    `TextStyle::outline`/`TextOutline`/`View::text_outline`: outside-only under the fill,
    so centered CSS `-webkit-text-stroke` maps as `width ≈ css_width / 2`. `outline_width`
    is logical px, scaled to physical on upload (`scale_styled_glyph`). Pixel proofs in
    `tests/visual/text_outline.rs`: `subpixel_same_color_stroke_is_crisp_fattening` (alpha
    profile tracks the dilated baseline within ±30 counts and the 0.5-crossing shifts
    outward ≈ the width — fails on the pre-fix shader with a 60-count mid-ramp deficit),
    `wide_stroke_still_renders_correctly`,
    `contrasting_stroke_ring_is_stroke_color_fill_untouched`,
    `zero_width_outline_is_byte_identical`, and
    `sdf_subpixel_same_color_stroke_is_crisp_fattening` (the old SDF formula's milder
    artifact was *over*-coverage `F·(1−D)`; the partition is exact). Outlined-text goldens
    regenerated (`styled_text/{thin,thick,shadow_and}_outline`,
    `frame_api/positioned_text_styled`); the gel goldens now carry the CSS `.025em #000`
    stroke as `View::text_outline(BLACK, 0.6)` — the capstone's last omitted feature.
14. **Per-corner shadow radii — ✅ DONE (2026-07-05, `shadow-radii` branch).**
    As built: `rounded_box_shadow` (WGSL + `math::sdf` mirror) generalized to per-corner
    radii `[tl, tr, br, bl]` — still the exact Wallace closed form, not the
    `gaussian_coverage` fallback. The geometric key: every horizontal row of the convex,
    CSS-normalized shape is an interval whose two ends are each governed by one feature
    selected by y alone (top arc above its side-edge tangent `C_top.y = r_top − hy`, the
    straight edge between the tangents, bottom arc below) — a per-side 1-D selection with
    no analogue of item 12's overlapping-wedge hole, exact even for `[28,0,28,0]`-style
    opposite over-half arcs. `rounded_box_row_extent` computes each side's extent from its
    own two corners; the erf slice integrates the asymmetric interval `[−left, right]`;
    the 4-sample y-band integration is unchanged. Uniform radii reproduce the old closed
    form **bit-for-bit** (every branch evaluates the identical float expressions; pinned by
    a `to_bits` unit test, and the golden corpus — gel pair included — regenerates
    byte-identically). Per-corner/over-half/diagonal geometries are pinned against the
    brute-force 2-D convolution using item 12's exact `sd_rounded_box` as membership.
    Spread applies per corner via `spread_corner_radius`, **including the css-backgrounds-3
    nonlinear rule** (radius smaller than a growing spread grows by
    `spread·(1 + (r/spread − 1)³)`, so nearly-sharp corners stay nearly sharp — Blink
    implements the same cubic in `FloatRoundedRect::ApplyCornerCorrection`; shrinking
    collapses algebraically to the plain zero clamp, so no pre-existing fixture moved).
    Both `fs_main` arms (outer ~1846, inset ~1945) now feed the full normalized radii
    through `spread_corner_radii`. GPU conformance: `sdf_compute.rs` evaluates the real
    WGSL `rounded_box_shadow` and `spread_corner_radius` against the Rust references.
    New goldens: `box_shadow/per_corner` (mixed-radii card with a sharp corner + over-half
    gel-shine-proportioned bar, each with outer + inset) and `box_shadow/spread_easing`
    (spread 16 over radii [2, 24, 2, 24]). Squircle corner-smoothing shadows still route
    through this arm with circular corners (unchanged behavior, still open); the
    non-rect `gaussian_coverage(calculate_shape_sdf(...))` arm is untouched.

**Branch state:** `git -C ../lumina-filter-pipeline log --oneline main..filter-pipeline` →
`c193487` (drop-shadow arm + tests + golden), `7e9c15a` (padding fix), `e842eb9` (drop-shadow
composite pass), `ab9f5a1` (colour-matrix arm + tests + golden), `a998045` (bind-group isolation
fix), `6e98e69` (premult-aware colour pass), `581a55b`/`b353f49` (text-in-filter GPU + CPU),
`f46646f` (caching), `27e5861`/`71661f1` (GPU arm + fixtures), `3609655`/`b76c1c7` (blur isolation),
`c0f9476` (visual fixtures), `32481da` (merge of `main`, incl. RTT alpha-readback + text-wrap fixes),
the isolation tag, `8f1ab33` (premult composite), `71ea6a2`/`70f2ae9` (blur goldens), `bcd60c9` (B0),
`57c2b25` (whole-frame Phase 1). Lib green (3297 = 3294 + 3 shadow-uniform); visual green
(219 = 209 + 5 pass-level + 5 integration); features green (59 + 69); fmt clean.

## 8. Breaking changes (pre-1.0, no shims)

- Remove `shadow_softness/shadow_color/shadow_offset` from `Style` and `QuadMaterial`;
  remove/replace `Material::shadow(softness, color, offset)` with the list form.
- Rename the directional `inset_*` bevel (`materials.rs`, `sdf.wgsl:1337`) to **`bevel`**
  so "inset" unambiguously means the CSS inset *shadow*.
- Add `Blur`/`DropShadow` to `Filter`; add `Style::box_shadow` and `Style::filter`.

## 9. Resolved decisions

1. **Shadow range placement** → on **`QuadMaterial`**, mirroring `gradient_id`. The live
   SDF path reads shadow appearance from `QuadMaterial` in both stages
   (`sdf.wgsl:343–347`); `InstanceStyle` carries only `material_id`. `shadow_offset`/
   `shadow_count` replace the flat `shadow_*` fields there. (§4.3)
2. **Bevel rename** → the directional `inset_*` light effect becomes **`bevel`**; `inset`
   is reserved for the CSS inset *shadow*. (§4.2, §8) The word is split-brained — in
   3D/CAD it means a chamfered *edge geometry*, in raster tools (Photoshop "Bevel &
   Emboss") it means *exactly this* light-driven fake-3D edge shading with no geometry
   change. `calculate_inset` is the latter (it reads `light_dir`, lights facing walls,
   shadows away walls). The geometric reading was weighed; `bevel` kept for designer
   recognizability. The literal alternative `edge_light` was the runner-up.
3. **Color-op color space** → **linearRGB** default (Filter Effects spec default + the
   engine's linear pipeline), with a `color-interpolation-filters`-style per-op override
   (`linearRGB | sRGB`) for exact legacy-browser matching. (§5.5)
4. **`filter` on root/window** → allowed by construction (the root is an element); v1
   validates per-element, window-sized targets reuse the `LayerFilterPool` with a
   full-screen-RTT memory-budget note. (§5.4)
5. **Public naming** → `Style::box_shadow(impl Into<Vec<Shadow>>)` (CSS name);
   `Shadow.blur` stores the CSS blur radius — devs write what they'd write in CSS — and
   the engine converts to σ = blur/2 at upload. (§4.2)

## Appendix — gel CSS reference

```css
button.primary {
  background: linear-gradient(rgba(0,65,184,.625), rgba(45,115,199,.625), rgba(33,160,196,.625));
  box-shadow: 0 .375em .5em rgba(0,0,0,.3),
              0 .125em .125em rgba(0,78,187,.5),
              inset 0 .25em .5em rgba(0,17,49,.8),
              inset 0 .375em .5em .25em rgba(0,78,187,.75);
}
button.primary:focus { box-shadow: /* …above… */, 0 0 .5em rgba(52,106,227,.5); }
button:before { /* top shine */  background: linear-gradient(rgba(255,255,255,.9), rgba(255,255,255,.3));
                border-radius: 2em 2em .5em .5em; filter: blur(1px); }
button:after  { /* bottom glow */ background: linear-gradient(rgba(255,255,255,.2), rgba(255,255,255,.5));
                border-radius: .75em; filter: blur(3px); }
```
