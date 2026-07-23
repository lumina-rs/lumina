# Stencil Blur Variants — Why They're Dead

**Status:** Investigation — recommends deletion; decision open
**Author:** fenwyk
**Last revised:** 2026-05-30

---

## What this is about

Three pipeline variants exist solely to apply a stencil mask *during* the blur:

| Variant                     | File                                   | Encode method(s)                          |
| --------------------------- | -------------------------------------- | ----------------------------------------- |
| `KawaseStencilPipeline`     | `backend/pipelines/kawase.rs:618`      | `encode_blur` (`kawase.rs:689`)           |
| `BlurStencilPipeline`       | `backend/pipelines/blur.rs:542`        | `encode_horizontal_pass` / `encode_vertical_pass` (`blur.rs:565`/`:643`) |
| `DualFilterStencilPipeline` | `backend/pipelines/dual_filter.rs:748` | `encode_final_upsample` (`dual_filter.rs:794`) |

Each is built by a `create_stencil_variant` method on its parent pipeline
(`kawase.rs:410`, `blur.rs:398`, `dual_filter.rs:560`). All three, their parent
builders, and their encode methods are **dead**: nothing in `src/` outside the
definition files references them. The only callers are three creation-only tests
in `tests/features/stencil.rs` (`kawase_stencil_pipeline_creation`,
`blur_stencil_pipeline_creation`, `dual_filter_stencil_pipeline_creation`), each
of which asserts the variant *can be constructed* and nothing more.

**Not in scope / still live.** `StencilCompare`, `StencilMode`,
`DepthStencilBuffer`, `SdfStencilPipeline` (shape clipping, `compositor.rs:4025`/
`:4032`), and the `MaterialPipeline` stencil composite variant
(`ensure_stencil_variants`, wired at `backdrop_subpass.rs:326`) are all live and
unaffected. This doc is *only* about the three blur-stage stencil pipelines.

---

## Why they were built (the intent)

Added in `e444a4d` (2025-12-21, "Add stencil-enabled blur pipeline variants —
P6 complete"). The intent was a **performance optimization for non-rectangular
glass shapes**. A blur normally runs over the region's full rectangular bounding
box. For a triangle, hexagon, or star, most of that box is outside the shape and
its blurred pixels are thrown away at composite. The commit's pitch:

> Stencil masking limits blur processing to exact shape pixels instead of full
> bounding box. Triangle: 50% fewer pixels. Star (5-pt): 62% fewer pixels.

The idea: write a stencil for the shape, then run the blur passes stencil-tested
so the GPU skips fragments outside the shape.

P6 delivered the *variants* — the pipelines and their encode methods — but never
wired them into a blur dispatch. They have been dead since the day they landed.

---

## Why they're dead (two reasons, the second is fatal)

### 1. A different approach was chosen — and shipped

Four months later, the clipped-backdrop work
(`CLIPPED_BACKDROP_BLUR_PLAN.md`, Slices 6–7) solved non-rectangular glass a
different way and actually wired it up. Its **Architecture decision #4**:

> A new stencil-test variant of the material **composite** pipeline.
> Stencil-clipped groups use the stencil buffer for shape clipping; the composite
> for backdrop quads inside such groups must be stencil-tested *in the same pass
> it draws*, otherwise the blurred region spills outside the stencil shape (e.g.
> a star-shaped clip with a glass quad inside would show a rectangular blur
> visible outside the star).

So the live pipeline blurs the **full bounding box** (rectangular, cheap, no
masking) and applies the shape only at the **composite** stage — either via the
material composite shader's own SDF/polygon mask (`BackdropRegion.shape_type` /
`polygon_id`, masked "in the material composite shader") or, inside stencil-
clipped groups, via the stencil-tested composite (`composite_region_standard_stencil`,
`MaterialPipeline::encode_composite_with_region_index_stencil`, added in
`e5c7834`, wired in `88d5ce2`). Masking moved downstream of the blur, and the
blur-stage variants were left with no caller.

### 2. Masking *during* a multi-pass blur is fundamentally wrong

This is the deeper reason the optimization was a dead end, not merely unwired.

A blur reads neighboring pixels. If you stencil-mask the blur **output** so only
shape pixels are written, the shape's edge pixels still need to *read* from
outside the shape — which is fine, because the input was blurred over the full
box. But masking only the final write saves nothing on the expensive part (the
passes that produced the blur); it's identical in effect to masking at composite,
just earlier and redundant.

To actually realize the "50–62% fewer pixels" win you'd have to mask the
**intermediate** passes too — and that breaks the blur. Each Kawase iteration and
each DualFilter downsample/upsample reads its neighbors; if intermediate passes
only write shape pixels, the next pass reads holes where the mask cut out
neighbors, producing dark halos and a blur that decays toward the shape's edge.

The codebase already discovered this. `DualFilterStencilPipeline`'s own doc
concedes it (`dual_filter.rs:745`):

> For DualFilter, only the final output pass uses stencil. The intermediate
> downsample/upsample passes operate on the full texture to ensure correct blur
> propagation across the entire image.

So even the variant that shipped only stencils the *final* pass — which is
exactly what composite-stage masking already does, with none of the extra
pipeline surface. The intended pixel-count saving is unreachable for any
multi-pass or pyramid blur without corrupting the result. The optimization
fights the algorithm.

---

## Recommendation

**Delete all three blur-stencil variants and their creation tests.** They are a
superseded optimization whose perf premise is incompatible with multi-pass blur,
and the correct, integrated solution (stencil-tested *composite*) is shipped and
covered by goldens (`clipped_backdrop_stencil.rs`).

Removal surface:

- `KawaseStencilPipeline` + `KawasePipeline::create_stencil_variant` + the
  `encode_blur` on the stencil struct (`kawase.rs`).
- `BlurStencilPipeline` + `BlurPipeline::create_stencil_variant` + its
  `encode_horizontal_pass`/`encode_vertical_pass` (`blur.rs`).
- `DualFilterStencilPipeline` + `DualFilterPipeline::create_stencil_variant` +
  `encode_final_upsample` (`dual_filter.rs`).
- The three `*StencilPipeline` re-exports in `backend/pipelines/mod.rs`.
- The three `*_stencil_pipeline_creation` tests in `tests/features/stencil.rs`
  (keep the `StencilCompare` / `DepthStencilMode` tests — those types stay).

`StencilCompare`, `StencilMode`, and `DepthStencilBuffer` remain (live for SDF
clip + material composite stencil).

**Counter-case (when to keep instead).** If a *single-pass* masked effect ever
wants per-shape stencil — e.g. a one-tap shape-clipped filter where the
intermediate-pass problem doesn't arise — `create_stencil_variant` is a
reasonable shape to keep as a primitive. But nothing needs it today, and a dead
primitive kept "just in case" is exactly the kind of unwired ambition that
accumulates. Prefer deletion; re-add a focused variant if and when a single-pass
masked filter actually lands.

---

## See Also

- `docs/implementation_plans/CLIPPED_BACKDROP_BLUR_PLAN.md` — Architecture
  decision #4 (the composite-stage stencil that superseded these), Slices 6–7.
- `../completed/GPU_BUFFER_OWNERSHIP.md` /
  `../implementation_plans/BIND_GROUP_CACHE_IDENTITY.md` — sibling
  "investigate why it's dead before deleting" write-ups for the blur pipelines'
  buffer and bind-group hazards.
- Commit `e444a4d` — the variants' introduction (P6).
- Commit `e5c7834` / `88d5ce2` — the composite-stencil approach that replaced
  them.
