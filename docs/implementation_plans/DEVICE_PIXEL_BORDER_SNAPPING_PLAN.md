# Device-Pixel Border Snapping Plan

> **Status:** PROPOSED
>
> **Problem:** A thin border's rendered coverage depends on where its edge falls
> relative to the device-pixel grid. The conserved-partition coverage fix
> (`c616529`, `sdf.wgsl` border branch) made a *grid-aligned* hairline reach full
> opacity, but a border that *straddles* a pixel boundary still splits across two
> pixels at ~half coverage each. On a 1×-density display a 1px border therefore
> saturates on the sides that happen to align and washes out on the sides that
> straddle — the residual of the "washed-out edges, saturated corners" fringe
> first reported on lumina-builder's outlined buttons. Browsers avoid this by
> snapping border-box geometry to the device-pixel grid so every straight edge
> lands on a whole pixel. Lumina does no such snapping: quad geometry is emitted
> in logical pixels and rasterized wherever the projection places it.
>
> **Scope of impact — read before prioritising:** this only bites at
> `border_width × scale ≲ 1.5` **device** pixels. On the 2× displays that are
> Lumina's primary targets (Retina, most Steam Deck-class panels) a 1px CSS
> border is already 2 device px, where the coverage fix alone is perfectly
> uniform. This plan matters for 1× external monitors and for sub-pixel
> (`0.5px`) hairlines. It is a polish primitive, not a correctness gap.

---

## Design Principles

1. **Snap in device space, store in logical space.** The grid a border must land
   on is the *device*-pixel grid. Snapping is `round(logical × scale) / scale`.
   The scale factor is the only new input.
2. **Keep scene generation scale-agnostic.** `generate_clipped_scene_*`
   (`view_tree.rs:3025`) currently emits pure logical geometry and is
   DPI-independent — the scene fragment cache is keyed on that logical geometry
   and stays valid across a `ScaleFactorChanged` event. Snapping must not make a
   cached quad's *stored* position depend on DPI, or every monitor move
   invalidates every cache. This is the single biggest constraint.
3. **Consistency over local crispness.** A crisp border that sits half a pixel
   off from the fill it wraps or the box beside it trades a fringe for a seam.
   Whatever snaps the border must keep the border, its own fill, its children,
   and its neighbours on the same grid. This is *why* browsers snap at layout
   time rather than per-primitive.
4. **No new per-instance buffer data if avoidable.** `frame.scale` is already a
   fragment/vertex uniform (`sdf.wgsl:222`); the border width lives on the shared
   `QuadMaterial` (`materials.rs:233`). Prefer deriving snapped values from what
   the shader already has.

---

## Current State (verified)

- `QuadInstance.position` / `size` / `radii` are **logical pixels**
  (`buffers.rs:640`). Logical→physical happens in the vertex shader:
  `ndc = ((world_pos − viewport_offset) / viewport_size)` (`sdf.wgsl:454`), with
  `local_pos = (vertex.position − origin) × expanded_size` also logical
  (`sdf.wgsl:476`). So the SDF `dist` is in **logical** units and
  `fwidth(dist) ≈ 1/scale`; `aa_width = max(fwidth, 0.5)` (`sdf.wgsl:1904`) is
  therefore `0.5` logical px = 1 device px at 2×.
- The vertex shader already receives `frame.scale` — "Display scale factor
  (logical px → physical px)" (`sdf.wgsl:222`).
- The border is composited in the fragment branch at `sdf.wgsl:2101` as the
  conserved partition `outer_cov − inner_cov`, `px = max(fwidth(dist), 0.5)`.
- Scene generation does **not** take a scale factor; `scale_factor` lives on
  `ViewTree` (`view_tree.rs:268`) and is consumed downstream. There is **no
  existing quad pixel-snapping** anywhere (text glyph snapping is separate and
  lives in the atlas path).

---

## Approaches Considered

### A. Fragment-only border-width quantisation *(rejected as a standalone fix)*

Snap only the width in the fragment:
`bw = max(round(mat.border_width × frame.scale), 1.0) / frame.scale`. Zero buffer
changes, purely local. **But** the swing is driven by the *edge position*
straddling the grid, not the width — quantising the width alone leaves a
straddling 1px border split across two pixels. It does not fix the residual.
Keep the idea only as a companion (guarantee ≥1 device px) to position snapping.

### B. Vertex-shader outer-edge snapping *(viable, seam risk)*

In `vs_main`, for a bordered instance, snap the quad's outer rect to the device
grid using `frame.scale` before computing `world_pos`: snap the two opposite
corners `p → round(p × scale) / scale`, derive the snapped `expanded_size`, and
let `local_pos`/`half_size` follow. Companion width quantisation in the fragment.

- **Pros:** scene generation stays scale-agnostic (principle 2 fully satisfied —
  snapping reads the live `frame.scale` uniform, nothing cached depends on DPI);
  no new per-instance data; naturally per-frame-correct across DPI changes.
- **Cons:** snapping *only bordered* quads shifts a bordered box's outer edge by
  up to ½ device px relative to its non-bordered fill siblings, its children, and
  adjacent boxes → potential ½px seams (principle 3). Rounded-corner radii must
  be re-derived from the snapped size or the arc detaches from the snapped edge.
  Rotated/scaled instances (`instance.scale`, quaternion rotation) have no
  axis-aligned grid to snap to — snapping must be gated to the unrotated,
  unscaled, axis-aligned case and skipped otherwise.

### C. Layout-time device-pixel snapping of all box geometry *(browser parity)*

Snap **every** box's outer rect (not just bordered ones) to the device grid at
the point geometry is finalised, so borders, fills, children, and neighbours all
share one grid — exactly what CSS "device pixel snapping" does.

- **Pros:** correct by construction, no seams, benefits crisp fills/1px
  separators/hairline dividers too, not just `border`.
- **Cons:** the largest change. Requires the scale factor at snap time, which
  fights principle 2 unless snapping is applied *after* the cache read (snap the
  final composited quad list, not the cached fragments). Must preserve layout
  invariants (a snapped child must stay within its snapped parent; cumulative
  rounding down a deep tree must not drift). Sub-pixel layout tests and ~all
  goldens shift.

---

## Recommendation

Two-phase, stop after Phase 1 unless 1× crispness becomes a stated priority:

- **Phase 1 — Vertex outer-edge snapping + width quantisation (Approach B),
  gated to axis-aligned unrotated bordered quads.** This is the smallest change
  that removes the *reported* residual (thin-border swing) and, because it reads
  `frame.scale` live, needs no scene-gen or cache changes. Accept the ½px
  seam risk as bounded: it only appears where a snapped bordered box abuts an
  unsnapped sibling at a sub-device-pixel offset, and only at 1×. Measure it
  (Phase 1c) before deciding whether Phase 2 is warranted.
- **Phase 2 — Layout-time snapping of all axis-aligned box geometry (Approach C),
  applied post-cache in the compositor** — only if Phase 1's seams prove
  visible or a broader "crisp 1× UI" goal appears. Larger, goldens-wide, so it
  gets its own go/no-go.

---

## Phase 1 — Vertex-Side Border Snapping

**1a. Snap helper in the vertex shader.** In `vs_main` (`sdf.wgsl:399`), after
computing the instance's logical outer rect but before `world_pos`, add a
branch taken only when the instance is a bordered, axis-aligned, unrotated,
unit-scaled RoundedRect (guard on `mat.border_width > 0`, identity
`instance.rotation`, `instance.scale.xy == 1`, shape_type 0). Snap the outer
min/max corners to the device grid:
`snapped = round(corner × frame.scale) / frame.scale`. Recompute
`expanded_size` from the snapped corners so `local_pos`/`half_size`
(`sdf.wgsl:476`) inherit the snap. Re-derive corner radii against the snapped
half-size (they are already clamped by the overlap rule downstream; feed the
snapped size in).

**1b. Companion width quantisation in the fragment.** In the border branch
(`sdf.wgsl:2101`), replace the raw `mat.border_width` with
`bw = max(round(mat.border_width × frame.scale), 1.0) / frame.scale` so a snapped
edge carries a whole-device-pixel band (never sub-pixel, never zero). Feed `bw`
into `inner_dist = dist + bw`. Leave the conserved-partition coverage math as-is.

**1c. Behavioural test — the straddle case the coverage fix can't reach.** Extend
`tests/visual/border_coverage.rs`: render a 1px border at a **deliberately
half-pixel** logical offset (e.g. `left: 20.5`) at `scale = 1.0`, and assert the
straight-edge peak reaches full opacity (byte ≥ 250) — this *fails today* (the
straddling edge sits near byte 180) and passes once snapping lands. Render the
harness at `scale = 1.0` via `HeadlessConfig` so 1 logical px = 1 device px and
the straddle is real. Pair with a `scale = 2.0` variant asserting the snap is a
no-op where the coverage fix already suffices (guards against over-snapping).

**1d. Seam probe.** Render a snapped bordered box flush against an unsnapped
filled sibling sharing an edge at a half-pixel offset; assert the seam gap at the
shared edge is ≤ 1 device px of ≤ ~50% coverage (quantify the accepted artifact
rather than pretend it's zero — principle 3, honest completion criteria).

**1e. Golden + WASM.** Regenerate the `border_coverage` golden at 1×; confirm the
snap is WebGPU-safe (only `round`/arithmetic on an existing uniform, no new
`textureSample` control flow, no new bindings).

### Phase 1 completion criteria

- The `left: 20.5` straddle test reaches full-opacity uniform edges at 1×.
- The `scale = 2.0` no-op test confirms no regression where the fix already won.
- The seam probe quantifies the residual ½px artifact; it is documented, not
  hidden.
- Rotated/scaled/non-rect instances demonstrably bypass snapping (a rotated
  bordered card golden is unchanged).
- Full visual suite green; WASM build clean.

---

## Phase 2 — Layout-Time Snapping (deferred; go/no-go after Phase 1c–1d)

Only if seams from Phase 1 are visible or a "crisp 1× UI" goal is set. Snap the
**final** composited axis-aligned quad list to the device grid in the compositor,
*after* the scene-fragment cache is read (so cached logical fragments stay
DPI-independent — principle 2). Snap outer rects consistently for bordered and
unbordered boxes alike so borders, fills, and neighbours share one grid.
Constraints to design against: snapped children must not escape snapped parents;
guard cumulative rounding drift in deep trees; gate to axis-aligned instances as
in Phase 1. Expect broad golden churn — its own plan, its own baseline review.

---

## Non-Goals

- Rotated, scaled, or perspective-transformed borders — no axis-aligned grid to
  snap to; they keep the conserved-partition coverage as-is.
- Text/glyph snapping — a separate concern in the atlas path, out of scope.
- Changing the conserved-partition coverage math (`c616529`) — this plan is
  strictly additive: it improves *where the edge lands*, not *how coverage is
  computed once it lands*.

## References

- Coverage fix that this builds on: `c616529`
  (`fix(sdf): conserved-partition border coverage so hairline strokes saturate`).
- Border compositing: `src/backend/shaders/sdf.wgsl:2101`.
- Vertex geometry / `frame.scale`: `src/backend/shaders/sdf.wgsl:222`, `:399`,
  `:476`.
- Scale-agnostic scene generation: `src/layout/view_tree.rs:3025`,
  `scale_factor` at `:268`.
- Border tests + goldens: `tests/visual/border_coverage.rs`,
  `tests/golden/border_coverage/`.
