# Device-Pixel Snapping (Crisp Fractional-DPR Edges)

> **Status:** IMPLEMENTED — merged to main (`aa70da9`, merge `1200037`). Phase 1
> shipped. One deeper option deliberately deferred (see *Deferred*).
>
> **What it does:** Snaps a static, axis-aligned node's rect to the device-pixel
> grid at scene generation, so 1px borders / dividers / edges render crisp.
> Animated, scrolled, rotated, or transformed geometry is left sub-pixel so
> 240 Hz motion stays smooth.
>
> **Where it earns its place — the corrected framing:** this began as a hunt for
> a "crisp 1× correctness gap." It is not one. **Taffy rounds layout to integer
> *logical* pixels by default** (`TaffyTree::new()`, no `disable_rounding()` —
> even `left(20.4)` arrives as `20`). So:
>
> - **Integer DPR (1×, 2×, 3×):** integer-logical × integer-scale = integer
>   device px → static edges are already on the device grid, already crisp.
>   Snapping is a **no-op**. The reported 2× button fringe was fixed by the
>   coverage change alone (`c616529`), and the $8-SoC 1× panels are already crisp
>   via Taffy.
> - **Fractional DPR (1.5×, 1.25×, 1.75× — scaled Retina, Windows/Linux 150%, the
>   *common* desktop case):** integer-logical × 1.5 lands on a **half device
>   pixel** for odd extents. A box's top-left can be on-grid while its
>   bottom-right straddles — the observed "bottom/right border edges wash out,
>   top/left stay crisp" on lumina-builder's outlined button (integrated edge
>   intensity: top 157 vs bottom 69). Taffy's *logical* rounding cannot fix a
>   *device*-space straddle. **This is the whole value domain.**

---

## The Hard Constraint: Snap Settled Layout, Not Animation

240 Hz sub-pixel-smooth motion is non-negotiable and collides head-on with
snapping: quantising a sliding element's position to whole device pixels would
judder it. And there is no clean seam between "layout" and "animation" to exploit
— in `view_tree_scene.rs` the final box origin `(x, y)` already has every
animated source folded in (`NodeTransform` offset, render transform,
`style.translation`, scroll via `parent_x`). Snapping that sum would quantise the
slide. (The vertex shader, where `frame.scale` is conveniently a uniform, is
*even later* — downstream of the bake — so it is the wrong place too.)

Resolution: **snap the final rect only for static, axis-aligned subtrees.** There,
by definition, every offset is zero/identity, so the final rect *is* the settled
layout rect and nothing in that subtree can judder. Everything animated/scrolled/
transformed is gated out and stays sub-pixel. A scrolling list still gets crisp
rows (the container's chrome is static) sliding under a smooth, unsnapped scroll
offset — both properties at once.

---

## Design Principles

1. **Snap settled layout, not animated offsets.** The gate is per-subtree, not
   frame-global — a frame-global gate would pop unrelated static content whenever
   any animation starts or stops.
2. **Snap edges, not position+size, so shared edges stay shared.** Round each edge
   *coordinate* in device space and derive size from snapped edges. Two boxes
   sharing a logical edge snap to the *same* device edge → seam-free. Applied to
   *all* static axis-aligned boxes, not just bordered ones.
3. **Snap in device space, store logical.** `round(x_logical × scale) / scale` —
   the pure `math::snap_rect_to_device`. `scale = tree.scale_factor()`, reachable
   in the scene traversal with no signature change.
4. **Integer scales are exact; fractional scales are honest.** At integer scale
   snapping is a no-op (Taffy already did it). At 1.5× it moves straddling edges
   onto the real device grid.
5. **Gate to the snappable case.** Static + axis-aligned (no active rotation,
   perspective camera, translation, non-unit scale). Rotated/perspective geometry
   keeps the conserved-partition coverage and does not snap.

---

## As Built

### Snap primitive — `src/math/pixel_snap.rs`

`snap_rect_to_device(x, y, w, h, scale)` rounds each edge independently in device
space so shared edges stay seam-free; floors a *positive* extent at one device
pixel (a hairline never vanishes) while leaving a zero extent zero; passes
non-finite / non-positive-scale inputs through. 6 unit tests.

### Gate + snap — `src/layout/view_tree_scene.rs`

- `TraversalContext` gains `dynamic: bool` (`types.rs`), set once a node
  contributes animation/transform — a *moving* `NodeTransform` (offset ≠ 0 or
  scale ≠ 1; a pure fade stays static), an *animating* whole-tree render
  transform, a `translation`, a scroll offset for its children, a perspective
  camera, or a non-unit accumulated scale — and inherited by all descendants.
  The text walk (`view_tree_text.rs`) sets it `true` (inert: text is never
  grid-snapped).
- A whole-tree render transform that is a **pure translation** (unit scale,
  full opacity, no RTT lock) does *not* mark the tree dynamic: it is resting
  positioning — an overlay centered by the resolver at `(vw − w) / 2` — and
  `ViewTree::effective_render_transform` snaps its offset to the device grid,
  so the subtree stays snappable. Without this, everything inside an overlay
  was permanently un-snappable and a fractional centering offset washed its
  1px borders into an uneven fringe (the lumina-builder preferences-modal
  bug). Animating transforms (non-unit scale, partial opacity, `force_rtt`)
  stay dynamic and sub-pixel; overlay enter/exit springs ride the downstream
  per-quad `LayerTransform` and never see the snap. Overlay trees inherit the
  parent tree's scale factor (`set_overlay`, `set_scale_factor`) since they
  share its framebuffer grid.
- `geometry_is_static(dynamic, node_transform_moves, accumulated_scale,
  camera_present, style)` is the gate, evaluated identically in the emit path
  (with the effective style) and the cache-check path (with the base style).
- **Emit:** at the finalised `(x, y, width, height)`, if static and
  `scale_factor > 0`, replace the rect with `snap_rect_to_device`. All downstream
  emit sites (outline, fill, per-edge borders, clip rect, filter bounds) inherit
  it; children position off the *unsnapped* base so each box snaps its own edges.
- **Cache-check:** `compute_absolute_position` takes a `snap: Option<f32>` and
  applies the identical snap, so a cached fragment's stored position matches on
  replay. On a DPR change the recomputed snapped position differs from the cached
  one → `context_matches` is false → the fragment regenerates: **the scene cache
  self-invalidates on DPR change through the position check** — no separate epoch
  bump needed. (This obsoleted the originally-planned "Phase 2 cache epoch.")

### Border-width quantisation — `src/backend/shaders/sdf.wgsl` (border branch)

`dev_bw = border_width × frame.scale; bw = select(dev_bw, round(dev_bw), dev_bw ≥
1.0) / frame.scale`, fed into `inner_dist`. Quantises a border to whole device
pixels **only when it is already ≥ 1 device px**, so a genuinely sub-pixel rim
(e.g. a 0.5px glass highlight) is left exact and never thickened — it is
uniformly faint, which is not the snapper bug. WebGPU-safe (arithmetic on an
existing uniform; no new `textureSample` flow, no bindings).

---

## Avoiding the Border-Snapper Invasion

Ref: Patrick Brosset, *Invasion of the Border Snappers* (2024). The classic
browser bug: the border **box** is snapped but the border **width** is left to
fall out as "whatever device pixels remain between two independently-rounded
edges," so identical 1px borders render 1px here / 2px there. The width is the
victim because it is *derived*.

Two choices keep Lumina out of it:

1. **Quantise the width directly, never derive it** (the `≥ 1 device px` rule
   above) — every border that is at least a pixel renders the same device
   thickness wherever its box sits.
2. **Snap edges, not position+size** (Principle 2) — a shared logical edge maps
   to one shared device edge, no doubled hairline where boxes abut.

**Residual, stated honestly:** at *fractional* scale two equal-width boxes can
differ by ±1 device px in **box size** (not border width) — inherent to snapping
at fractional scale, and exactly what browsers do; it vanishes at integer scale.
The border *thickness*, which is what the eye reads as "uneven borders," stays
uniform via choice 1.

---

## Tests

Scene-level, no GPU, always-run — `view_tree_tests.rs::device_pixel_snapping`.
These test in the regime that matters (fractional DPR); the original idea of a
GPU straddle test "at scale 1.0" was wrong, because Taffy already rounds there so
snapping is a no-op.

- **`static_edges_snap_to_device_grid_at_fractional_scale`** — a static box with
  odd extents at 1.5×: every edge × 1.5 lands on an integer (on the device grid),
  and a straddling edge was moved *off* the integer-logical grid to get there
  (proof it was not a no-op).
- **`static_edges_already_on_grid_at_integer_scale`** — the same box at 2× is
  already on-grid; snapping is a no-op (extents stay integral). Documents the
  Taffy interaction.
- **`rotated_box_bypasses_snapping`** — a rotated box keeps its unsnapped
  sub-pixel position (its bottom edge stays on the half device pixel at 1.5×).

3730 lib tests pass, including the scene-cache reuse proptests (the signal that
the cache-path mirror is consistent). **Zero golden churn:** the feature is a
no-op at the harness's scale 1.0, so no baseline moved.

---

## Deferred: Device-Space Layout Rounding

Because Taffy rounds *logical* pixels first, this snap never sees sub-logical
precision — so at 2× it cannot place an edge on an *odd* device pixel even though
the screen has one. True full-resolution device snapping would mean **disabling
Taffy's logical rounding and rounding in device space** instead. Bigger: it must
replace what Taffy rounding guarantees (no cumulative sub-pixel drift down deep
trees, no 1px flex gaps). Deferred unless integer-DPR sub-logical precision is
wanted; the current work is strictly additive and can coexist with it.

---

## Non-Goals

- Rotated/scaled/perspective geometry snapping — no axis-aligned grid.
- Text/glyph snapping — separate atlas-path concern.
- Changing the conserved-partition coverage math (`c616529`) — additive: this
  fixes *where the edge lands*, that fixed *coverage once it lands*.

## References

- Coverage fix this builds on: `c616529`.
- Snap primitive: `src/math/pixel_snap.rs`.
- Gate + emit + cache mirror: `src/layout/view_tree_scene.rs`
  (`geometry_is_static`, `compute_absolute_position`); `dynamic` flag in
  `src/layout/types.rs`.
- Border-width quantisation: `src/backend/shaders/sdf.wgsl` (border branch).
- Taffy rounding: `src/layout/taffy_layout.rs` (`TaffyTree::new()`).
- Scale factor: `src/layout/view_tree_winit.rs` (`set_scale_factor`,
  `ScaleFactorChanged`).
- Tests: `src/layout/view_tree_tests.rs::device_pixel_snapping`.
