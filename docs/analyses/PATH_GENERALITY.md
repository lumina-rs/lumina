# Path Generality

> **Status:** Near Tier shipped (`Shape::Path` / `VectorPath` analytical quadratic-Bézier lane in `0.3.5`); Far Tier remains an ecosystem boundary (`View::svg_image` for heavy static SVGs, `foreign_viewport` / `GpuCanvas` for heavy dynamic 2D engines).
> **Created:** 2026-07-20
> **Updated:** 2026-12-27

## Position

Lumina is GPU-only by decision (2026-07-20): the target is high-quality
visuals for consumer-facing applications, not render-anywhere universality.
Path generality is the one capability from that boundary-drawing exercise
that lands **inside** our demographic: SVG icons, logos, illustrations,
`clip-path: path(...)`, and vector animation are things consumers see.
This doc tracks the gap between our analytic-SDF substrate and full vector
path rendering, so demand signals accumulate in one place instead of as
one-liners scattered across plans.

Whatever ships, it ships as a **GPU-tier lane feeding the compositor** — the
polygon-buffer / color-glyph-lane pattern — never as a CPU fallback renderer
or a second rendering substrate.

## What the substrate already covers

More than "five shapes." Current lanes (`src/api/shape.rs`,
`src/backend/shaders/sdf.wgsl`, `src/math/sdf.rs`):

- **Rounded rects** with per-corner radii, including G2/G3 squircle corners
- **Ellipses**, **capsule lines** with caps
- **Arcs**: progress rings, pie slices, gauges, semicircles
- **Arbitrary simple polygons** — winding-number SDF, convex *or* concave
  (`Shape::polygon()`, up to `MAX_POLYGON_VERTICES`), plus
  `polygon_rounded()` (per-vertex corner rounding) and `polyline()`
  (stroked open path, straight segments, ~13 points)
- **Clipping by any of the above** via `clip_shape(Shape)` — covers CSS
  `clip-path` inset/circle/ellipse/polygon
- **Text** as its own lane (atlas + SDF text); COLRv1 color glyphs planned
  as CPU-rasterized sidecar atlas (`COLOR_EMOJI_PLAN.md`) — an existing
  precedent for "small vector content → rasterize once → composite as texture"

## The actual gap

Everything below reduces to one missing capability: **curved path segments
as first-class geometry.** Specifically:

1. **Bézier segments in fills** — quadratic/cubic curves in a closed contour
   (any real SVG icon or logo)
2. **Fill rules over multi-contour paths** — `nonzero` / `evenodd` for
   self-intersecting and holed paths (the winding-polygon SDF assumes one
   simple contour)
3. **Stroking of curved paths** — joins, caps, and dashes on Bézier
   segments; `polyline()` is straight-segment only and caps at ~13 points
4. **`clip-path: path()`** — SVG path data as a clip
   (CSS_VISUAL_PARITY_AUDIT §"Architectural", currently ❌)
5. **Vector documents & animation** — SVG rendering, Lottie-style animated
   vector content

## Demand signals

Accumulate future asks here — the density of this table is the promotion
criterion.

| Signal | Where | Date |
|---|---|---|
| `clip-path: path()` marked ❌, "SVG paths" classed genuinely-architectural | `CSS_VISUAL_PARITY_AUDIT.md` §1, §6, §10 item 5 | 2026-07 |
| "Future: arbitrary path clipping" | `MASKS_IMPLEMENTATION_PLAN.md` §Geometric Clipping | 2026-06 |
| Node-graph connectors need Bézier curves; punted to line/polyline | `USER_STORY_API_AUDIT.md` §3 | 2026-05 |
| Vector-path lane named as the composition point with sparse strips | `COMPOSITOR_FEATURE_MATRIX.md` §J | 2026-07-20 |
| COLRv1 emoji are vector paths; plan rasterizes CPU-side to atlas | `COLOR_EMOJI_PLAN.md` | 2026-07 |
| Tidepool ecosystem demo needs **animated curved fills** (morphing closed contours: fish silhouettes, kelp fronds) + stroked curves; forced into stylized-geometric art direction without them. Note: this is near-tier *animation* demand for *fill* capability — candidate 2 with winding-over-curves fits; the bake lane (candidate 1) does not, since the contours morph every frame | Tidepool demo design session | 2026-07-21 |

## Candidate architectures (GPU tier only)

Pseudocode-level sketches belong in the eventual plan; this is the option
space with honest costs. All candidates must satisfy the **decision
criteria**: AA quality indistinguishable from SDF edges; doesn't break
single-pass batching or the 140-byte instance budget; animation cost
proportional to what changed (a morphing path shouldn't re-upload the
world); works on WebGPU with default limits.

1. **Bake to SDF texture.** Rasterize the path's distance field once (CPU or
   compute), composite as a textured quad — the glyph-atlas pattern
   generalized. Cheap to integrate; resolution-dependent; path *morphing*
   re-bakes every frame. Right answer for static icons, wrong for animation.
2. **Analytic curve SDF in-shader.** Extend the polygon buffer with curve
   segments; exact distance to quadratics is closed-form, cubics need
   iteration. Preserves resolution independence and free morphing (update
   control points only). Cost scales per-fragment × per-segment — fine for
   connectors and simple logos, wrong for a 500-segment illustration. Does
   not solve fill rules alone (needs winding accumulation over curves —
   tractable, same crossing-count structure as today's polygon loop).
3. **Coverage/strip lane.** Flatten + generate antialiased coverage spans,
   composite them as instanced quads in the existing pipeline. This is the
   sparse-strips shape (vello#670): memory ∝ boundary length, quality equals
   the best CPU rasterizers, and the strip IR is explicitly backend-neutral
   prior art. CPU-side geometry per path *change* (not per frame); the most
   general option and the most new machinery.
4. **Tessellation lane (lyon).** Pure-Rust, mature, triangles fit any GPU.
   But AA is the hard part — MSAA conflicts with the render-pass
   architecture, and fringe/feather AA is visibly worse than SDF edges next
   to our shapes. Likely fails criterion 1; listed for completeness.

Likely landing zone: **2 for the near tier, 3 for the far tier** — they
share the "curves in a storage buffer" front end, so 2 is not throwaway.
But this is a sketch, not a decision; the plan decides.

## Tiers of need → triggers

| Tier | Capability | Trigger for promotion to plan |
|---|---|---|
| Near | Curved connectors/strokes (node graphs, charts) | A gallery demo or lumina-ui widget needs a curve and we catch ourselves faking it with polylines |
| Mid | `clip-path: path()` + static SVG icons | A CSS-parity demo recreation blocks on path data, per the north star (capability parity, not screenshot parity) |
| Far | Full SVG documents, Lottie | A consumer of lumina-ui asks; do not build speculatively |

## Non-goals

- CPU rendering tier, no-GPU fallback, server-side rasterization — out of
  demographic, permanently (see positioning decision above)
- Competing with Vello on generality — their bet, not ours
- A scene-graph/retained vector DOM — paths are shapes, not a document model

## Watch items

- Sparse strips GPU-compute strip generation landing (removes the CPU
  geometry cost from candidate 3's prior art) —
  [vello#670](https://github.com/linebender/vello/issues/670),
  [Linebender monthlies](https://linebender.org/blog/)
- `vello_common` stabilizing as a standalone flatten/strip geometry crate —
  would shrink candidate 3 from "build a rasterizer" to "build a lane"
- lyon AA developments (would revisit candidate 4's standing failure)
- COLOR_EMOJI_PLAN execution — its Painter→raster→atlas pipeline is a
  working miniature of candidate 1 and will teach us the bake-lane costs
