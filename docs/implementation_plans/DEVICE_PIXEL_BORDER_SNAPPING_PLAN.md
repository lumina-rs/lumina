# Device-Pixel Snapping Plan (Crisp 1× UI)

> **Status:** PROPOSED
>
> **Goal:** Crisp UI at 1× density is a first-class Lumina target, not polish.
> Cheap embedded and low-end devices — the $8-SoC class — routinely ship 1×
> panels, and there is no fallback: Lumina is GPU-only and consumer-quality by
> decision. A 1px border, a 1px divider, a hairline separator must render as a
> crisp, fully-opaque, one-device-pixel line, the way it does in a browser.
>
> **Problem:** Lumina emits box geometry in logical pixels and rasterizes it
> wherever the projection lands it — no device-pixel snapping. So a 1px edge at a
> fractional device position splits across two pixels at partial coverage: washed
> out, and non-uniform around a perimeter (the "grey edges, saturated corners"
> fringe reported on lumina-builder's outlined buttons). The conserved-partition
> coverage fix (`c616529`) made a *grid-aligned* hairline saturate; this plan
> makes edges *land* on the grid so they always do. At 1× the artifact is a full
> visible pixel, so this is a correctness gap for the 1× target, not a nicety.
>
> **The hard constraint:** 240 Hz sub-pixel-smooth animation is equally
> non-negotiable, and it collides head-on with snapping. Naive snapping quantises
> a sliding element's position to whole device pixels → 1px judder, worst exactly
> at 1×. The plan's spine is resolving that collision: **snap settled layout,
> leave animation sub-pixel.**

---

## The Collision, Concretely (verified)

Scene generation bakes animated offsets *into* the quad position. In
`view_tree_render.rs`:

- Line 216–219: the **settled layout rect** — `x = parent_x + layout.location.x
  * accumulated_scale`, etc. This is what should snap.
- Line 224–238: the **render transform** (FLIP/presence/zoom offset+scale) is
  applied on top, producing the final `tx, ty, tw, th` stored in
  `QuadInstance.position`/`size`.
- Line 251–258: **scroll offset** is likewise added for children.

So by the time geometry reaches `QuadInstance` (`buffers.rs:640`, logical px) —
and certainly by the time it reaches the vertex shader — the animated offset is
summed into one position. **A snap applied there cannot distinguish "this box is
laid out at x=100.4" from "this box is at x=100 and sliding through +0.4 this
frame."** Snapping the sum quantises the slide.

**Therefore the snap must happen at line ~216, on the settled layout rect,
before the transform/scroll offsets of 224/251 are applied.** The vertex shader —
where `frame.scale` is conveniently already a uniform (`sdf.wgsl:222`) — is the
wrong place: it is downstream of the bake. This is the central design finding and
it dictates the whole approach.

### What this buys

- A scrolling list: each row's layout rect snaps crisp; the scroll offset slides
  all rows smoothly and unsnapped → rows stay pixel-crisp *and* scroll is smooth.
- A FLIP / slide-in: driven by the render-transform offset (unsnapped) over a
  snapped base → smooth.
- A static bordered button: identity transform → snapped → crisp at 1×.
- The only casualty is an animation that drives `layout.location` itself (rare;
  most motion is offset/transform-based). Those quantise — acceptable, and
  documented, not hidden.

---

## Design Principles

1. **Snap settled layout, not animated offsets.** The one rule everything else
   serves. Snap at `view_tree_render.rs:216`; apply 224/251 offsets on top.
2. **Snap edges, not boxes, so shared edges stay shared.** Round each edge
   *coordinate* in device space — `x_dev = round(x_logical × scale)` — and derive
   size from snapped edges (`w = x_right_snapped − x_left_snapped`). Two boxes
   sharing a logical edge then snap to the *same* device edge: no seams. This is
   the property a border-only snap can't provide, and at 1× a seam is a whole
   visible pixel — which is why the snap must be **consistent across all
   axis-aligned boxes**, not scoped to bordered ones.
3. **Snap in device space, store logical.** `x_snapped_logical = round(x_logical
   × scale) / scale`. `scale` = `tree.scale_factor()` (`view_tree_winit.rs:185`),
   reachable inside `view_tree_render` with **no signature change** (the render
   fns already hold `tree`).
4. **Integer scales are exact; fractional scales are honest.** At scale ∈ {1,2,3}
   snapping is exact and seam-free. Fractional UI scale (e.g. 1.5) snaps to the
   real device grid — still crisp per-edge, and the shared-edge rule still holds.
5. **Gate to the snappable case.** Axis-aligned, no active rotation, no
   perspective, no non-integer-animated zoom. Rotated/perspective borders keep
   the conserved-partition coverage and do not snap (no axis-aligned grid).

---

## Cache Interaction

The scene-fragment cache keys on logical geometry (`view_tree.rs:3025`,
scale-agnostic today). Snapping at scene-gen makes a cached fragment's snapped
positions **device-specific**: correct for the current scale, stale if scale
changes. Resolution: treat `scale_factor` as a cache-epoch input — a
`ScaleFactorChanged` (`view_tree_winit.rs:419`) invalidates the scene cache, one
full rebuild. Scale changes are rare (monitor move, settings toggle), so a
one-frame rebuild is an acceptable price for correctness. Do **not** try to keep
snapped positions in the cache across scale changes.

---

## Phased Implementation

### Phase 1 — Snap the settled layout rect

**1a.** In `view_tree_render.rs`, immediately after computing `x, y, width,
height` (line 216–219) and **before** the render-transform block (224), snap in
device space using `tree.scale_factor()`:
- Compute device edges `left = round(x·s)`, `top = round(y·s)`,
  `right = round((x+width)·s)`, `bottom = round((y+height)·s)`.
- Store back logical: `x = left/s`, `y = top/s`, `width = (right−left)/s`,
  `height = (bottom−top)/s`.
- Guard `right>left`, `bottom>top` (never collapse a box to zero).
- Gate on `s > 0`, axis-aligned, identity rotation, no perspective. Skip when a
  render transform with non-identity scale is active *and animating* (zoom) —
  snap the pre-zoom rect, let the zoom scale ride on top like the offset.

**1b.** Re-derive corner radii against the snapped size (they flow through the
existing overlap-normalisation downstream; feed snapped `width/height`).

**1c.** Companion **border-width quantisation** in the fragment border branch
(`sdf.wgsl:2101`): `bw = max(round(mat.border_width × frame.scale), 1.0) /
frame.scale`, feed `bw` into `inner_dist`. Guarantees a snapped edge carries a
whole-device-pixel band (never sub-pixel, never zero) without touching the
conserved-partition coverage math. WebGPU-safe (arithmetic on an existing
uniform; no new `textureSample` flow, no bindings).

### Phase 2 — Cache epoch on scale change

Add `scale_factor` to the scene-cache invalidation trigger; on
`ScaleFactorChanged`, drop the scene cache. Verify a scale change followed by a
rebuild produces crisp geometry at the new scale (no stale snapped positions).

### Phase 3 — Tests

Render the harness at explicit scales via `HeadlessConfig` (1.0 for the real 1×
straddle; 2.0/3.0 for integer-scale correctness).

- **Crispness (the residual the coverage fix can't reach):** a 1px border at a
  half-pixel logical offset (`left: 20.5`) at scale 1.0 — straight-edge peak must
  reach full opacity (byte ≥ 250). Fails today (straddling edge ~byte 180),
  passes once snapped.
- **No seam:** two boxes sharing a logical edge at a fractional offset — assert
  zero gap and zero double-coverage at the shared device edge (the property
  border-only snapping fails).
- **Animation stays sub-pixel smooth:** a box translated by a render-transform
  offset stepped in 0.1px increments across a device pixel — assert its rendered
  centroid moves monotonically and sub-pixel between frames (i.e. the snap did
  **not** quantise the slide). This is the regression guard for the hard
  constraint; it must fail a naive "snap final position" implementation.
- **Scroll stays smooth:** rows crisp, scroll offset sub-pixel — combined check.
- **Rotated bypass:** a rotated bordered card golden is unchanged (snap skipped).
- **Integer-scale correctness:** the `border_coverage` scenarios at 2.0/3.0 stay
  uniform and crisp.

### Phase 4 — Goldens

Regenerate affected goldens at 1× (expect broad but improving churn — crisper
edges everywhere). Review before/after per the golden discipline; each must be
crisper with no seams or corner artifacts. WASM build clean.

---

## Completion Criteria

1. A 1px border/divider at any fractional logical position renders as a crisp,
   full-opacity, one-device-pixel line at scale 1.0.
2. Adjacent and nested boxes share device edges — no seams — at 1× and at
   fractional scale.
3. Transform- and scroll-driven animation remains sub-pixel smooth at 1×
   (the animation test is green); only `layout.location`-driven motion quantises,
   and that is documented.
4. Rotated/perspective borders are unaffected (still conserved-partition).
5. Scale change invalidates and rebuilds crisply; no stale snapped positions.
6. Full visual suite green at 1× and 2×; WASM clean.

---

## Non-Goals

- Rotated/scaled/perspective geometry snapping — no axis-aligned grid.
- Text/glyph snapping — separate atlas-path concern.
- Changing the conserved-partition coverage math (`c616529`) — additive: this
  fixes *where the edge lands*, that fixed *coverage once it lands*.

## References

- Coverage fix this builds on: `c616529`.
- Settled-rect vs baked offset: `src/layout/view_tree_render.rs:216` (layout),
  `:224` (render transform), `:251` (scroll).
- `QuadInstance` logical geometry: `src/backend/buffers.rs:640`.
- `frame.scale` uniform / vertex space: `src/backend/shaders/sdf.wgsl:222`, `:476`.
- Border compositing: `src/backend/shaders/sdf.wgsl:2101`.
- Scale factor: `src/layout/view_tree_winit.rs:185`, `:419` (ScaleFactorChanged).
- Scale-agnostic scene cache: `src/layout/view_tree.rs:3025`, `:268`.
- Border tests/goldens: `tests/visual/border_coverage.rs`,
  `tests/golden/border_coverage/`.
