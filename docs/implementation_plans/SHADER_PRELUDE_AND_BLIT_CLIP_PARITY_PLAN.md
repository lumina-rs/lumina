# Shader Prelude & Blit Clip Parity Plan

> **Status:** NOT STARTED — design decisions resolved 2026-07-21 (see
> "Decisions" below). Addresses Health Analysis (2026-07-20) **Finding 2**
> (blit/material clip-mask drift) and folds in **Finding 10** (dead
> `gradient_utils.wgsl`). Plan-worthy: prelude refactor + clip plumbing, not a
> safe-inline.

## Why

`blit.wgsl`'s `sdf_mask_alpha` (`:135`) has drifted from `material.wgsl`'s
(`:1209`). Material's counter-rotates the fragment into the clip's local space,
dispatches on `shape_type` (rect / ellipse / polygon), and applies corner
smoothing. Blit's evaluates only an axis-aligned `sd_rounded_box`. A
flattened/RTT layer composited via blit inside a rotated or non-rect ancestor
clip therefore clips as an axis-aligned rounded rect while the primary path
clips correctly.

Today this is **latent, not active**: the ancestor clip is flattened to a
rounded AABB (`alpha_mask.bounds` + `corner_radii`) before it reaches blit —
`BlitUniforms` / `PremultCompositeParams` carry no rotation or shape field, so
no rotated clip can currently *reach* the blit path to be mis-clipped. This
plan closes the capability gap so the bug can never become reachable, and — the
core structural fix — makes the drift itself impossible by single-sourcing the
shader math.

This matters because Lumina is shared infrastructure: a compositor primitive
that clips differently depending on whether a layer was flattened is exactly
the inconsistency that forces a downstream framework author into a workaround.
Blit's ancestor clip must have the same expressive power as material's.

## Current State

| Shader helper | Copies | Files |
|---|---|---|
| `sdf_mask_alpha` | 2 | `blit.wgsl` (stripped), `material.wgsl` (full) |
| `sd_rounded_box` | 3 | `sdf`, `material`, `blit` |
| `sd_rounded_corner` | 3 | `sdf`, `material`, `blit` |
| `sd_ellipse` | 2 | `sdf`, `material` |
| `sdf_for_shape` (shape dispatch) | 1 | `material` only |
| `srgb_to_linear` | 8 | `blur`, `dual_filter`, `color_matrix`, `material`, `kawase`, `sdf`, `drop_shadow`, `gradient_utils`†|
| `linear_to_srgb` | 10 | + `sdf_text`, `text`, `gradient_utils`† |

† `gradient_utils.wgsl` (334 lines) has **no** `include_str!` anywhere — it is
dead. The live gradient code is in `sdf.wgsl`, whose comment at `:1481` claims
to "keep in sync with" it while having moved ahead. (Finding 10.)

**No concatenation mechanism exists.** Every shader is a standalone
`include_str!("../shaders/NAME.wgsl")` at pipeline build (18 call sites in
`src/backend/pipelines/`). WGSL has no `#include`, so the prelude must be
introduced.

## The design wrinkle (read before scoping)

Material's `sdf_mask_alpha` is **not** a pure function — it reads the
`uniforms: MaterialUniforms` global (`clip_rect`, `rotation`, `shape_type`,
`corner_smoothing`, `corner_radii`) and, for `shape_type == 2u` (polygon), the
`polygons: array<PolygonData>` storage buffer. Blit binds neither.

Two consequences shape the plan:

1. **The shared version must take its inputs as parameters**, not read a
   uniform global — so each pipeline can feed the function from whatever
   struct/buffer it owns.
2. **Polygon clips need a per-shader seam.** The polygon SDF needs the polygon
   storage buffer. Rather than force the blit pipeline to bind that buffer for a
   rare case, the shared `sdf_mask_alpha` delegates polygon distance to a
   `polygon_clip_sdf(local_p, polygon_id) -> f32` that each shader provides:
   material forwards to the real buffer lookup; blit (Phase 2) ships a stub
   returning `+LARGE` (polygon ancestor clip falls back to its AABB — a
   *documented* limitation, still strictly better than today's rounded-rect-only
   and honest about scope). Binding the polygon buffer to blit for full polygon
   parity is a named Phase 4 follow-up.

This is the standard "shared logic + per-shader resource accessor" pattern; it
keeps the drift-prone geometry math (SDF primitives + rotation transform +
shape dispatch + smoothstep) single-sourced while respecting each pipeline's
bindings.

---

## Phase 1 — Prelude mechanism + shared SDF-clip fragment (behavior-preserving)

**Goal:** one definition of the clip math, included by `sdf` / `material` /
`blit`. Zero visual change. The golden suite is the gate.

### 1.1 Concatenation helper

**File:** `src/backend/pipelines/mod.rs` (or a new `shader_prelude.rs`).

Prefer runtime concatenation over a build script (pipelines build once;
simplicity wins):

```rust
/// SDF clip-shape math shared by the sdf / material / blit pipelines.
/// Concatenated ahead of a shader body at pipeline-build time so all three
/// evaluate identical geometry — no per-shader copy to drift.
pub(crate) const SDF_CLIP_PRELUDE: &str = include_str!("../shaders/_sdf_clip_prelude.wgsl");

pub(crate) fn with_sdf_clip_prelude(body: &str) -> String {
    format!("{SDF_CLIP_PRELUDE}\n{body}")
}
```

Call sites change from
`ShaderSource::Wgsl(include_str!("../shaders/blit.wgsl").into())`
to
`ShaderSource::Wgsl(with_sdf_clip_prelude(include_str!("../shaders/blit.wgsl")).into())`.

End the prelude constant with a seam marker
(`\n// ── prelude ends, shader body begins ──\n`) so shader-compile line numbers,
which naga reports against the concatenated string, are easy to offset during
shader development (Decision 1).

naga validates the concatenated module, so a duplicate or missing definition is
a hard build error — the mechanism *enforces* single-sourcing.

### 1.2 The prelude fragment

**New file:** `src/backend/shaders/_sdf_clip_prelude.wgsl` (leading underscore =
"fragment, not a standalone module"). Move here, verbatim from `sdf.wgsl` /
`material.wgsl` (they are byte-identical today — verify with a diff before
moving):

- `sd_rounded_box`, `sd_rounded_corner`, `sd_ellipse`
- the shape dispatch, refactored to the seam signature:

```wgsl
// Distance to the clip shape, in the clip's local (un-rotated) space.
// polygon_clip_sdf is provided by the including shader (resource seam).
fn sdf_clip_distance(
    p: vec2<f32>, half_size: vec2<f32>, corner_radii: vec4<f32>,
    smoothing: f32, shape_type: u32, polygon_id: u32,
) -> f32 {
    if shape_type == 1u { return sd_ellipse(p, half_size); }
    if shape_type == 2u { return polygon_clip_sdf(p, polygon_id); }
    return sd_rounded_box_smoothed(p, half_size, corner_radii, smoothing);
}

// Pure clip coverage. Inputs come from the including shader's own uniforms.
fn sdf_clip_alpha(
    frag_pos: vec2<f32>, clip_rect: vec4<f32>, corner_radii: vec4<f32>,
    rotation: f32, shape_type: u32, smoothing: f32, polygon_id: u32,
) -> f32 {
    let clip_size = clip_rect.zw;
    if clip_size.x <= 0.0 || clip_size.y <= 0.0 { return 1.0; }
    let has_rotation = abs(rotation) > 0.001;
    if shape_type != 1u && shape_type != 2u && !has_rotation {
        let max_r = max(max(corner_radii.x, corner_radii.y),
                        max(corner_radii.z, corner_radii.w));
        if max_r <= 0.0 { return 1.0; } // sharp AABB → scissor handles it
    }
    let center = clip_rect.xy + clip_size * 0.5;
    var p = frag_pos - center;
    if has_rotation {
        let c = cos(rotation); let s = sin(rotation);
        p = vec2<f32>(p.x * c + p.y * s, -p.x * s + p.y * c);
    }
    let dist = sdf_clip_distance(p, clip_size * 0.5, corner_radii, smoothing, shape_type, polygon_id);
    return 1.0 - smoothstep(-1.0, 1.0, dist);
}
```

### 1.3 Per-shader wrappers + seam

- **`material.wgsl`**: delete its `sd_*` copies and inline `sdf_mask_alpha`
  body; keep a one-line `polygon_clip_sdf` that forwards to the existing polygon
  buffer lookup; replace its `sdf_mask_alpha()` calls with
  `sdf_clip_alpha(in.position.xy, uniforms.clip_rect, uniforms.corner_radii, uniforms.rotation, u32(uniforms.shape_type), uniforms.corner_smoothing.x, <polygon_id>)`.
- **`sdf.wgsl`**: delete its `sd_*` copies (it uses these primitives for the
  primary quad path too — confirm every remaining caller resolves to the prelude
  definitions; this is the widest edit).
- **`blit.wgsl`**: delete its stripped `sd_rounded_box`/`sdf_mask_alpha`. In
  Phase 1 it still only has `clip_rect` + `corner_radii` in `BlitUniforms`, so
  its wrapper calls `sdf_clip_alpha(pos, clip_rect, corner_radii, 0.0, 0u, 0.0, 0u)`
  — **byte-for-byte the old behavior** (rotation 0, shape rect). Ship a
  `polygon_clip_sdf` stub returning a large constant. No visual change yet.

### 1.4 Delete the dead file (Finding 10)

`rm src/backend/shaders/gradient_utils.wgsl` and drop the stale "keep in sync"
comment at `sdf.wgsl:1481`. Verify no `include_str!` breaks (there are none).
Keep the `COLORSPACE_*` name-contract comment in `gradients.rs:1040` but
re-point it at the live definition.

### 1.5 Phase 1 gate

`cargo test --features testing -- --ignored` (goldens) must be **unchanged**.
Any diff means the extraction wasn't behavior-preserving — do not update
baselines to make it pass. All five feature configs compile.

---

## Phase 2 — Plumb rotation / shape / smoothing to blit (the capability)

**Goal:** a flattened/RTT layer inside a rotated or elliptical ancestor clip
clips identically to the same content rendered directly.

### 2.1 Carry the shape through the clip model

Trace: ancestor clip → `alpha_mask` (`compositor.rs:7641`) →
`PremultCompositeParams` / `CompositeParams` (`blit.rs:153`) → `BlitUniforms`.
Today each stage carries only `bounds` + `corner_radii`. Add — **as named
fields, never smuggled into `corner_radii.zw`** (semantic-naming hard rule) —
`rotation: f32`, `shape_type: u32`, `corner_smoothing: f32` to:

1. the alpha-mask / clip descriptor the compositor builds,
2. `PremultCompositeParams` and `CompositeParams`,
3. `BlitUniforms` (WGSL + Rust `#[repr(C)]` — mind std140-ish alignment: add as
   individual scalars or a padded `vec4`, per the "no `vec3` in buffers" rule).

Populate them at `compositor.rs:7641` from the real ancestor clip shape instead
of hardcoding rect. **This is the load-bearing part** — find where the ancestor
clip's rotation/shape currently gets dropped on the way to the composite and
stop dropping it.

### 2.2 Blit reads the real inputs

`blit.wgsl`'s wrapper now passes the real `uniforms.rotation`,
`uniforms.shape_type`, `uniforms.corner_smoothing` into `sdf_clip_alpha`. The
polygon seam stays a stub (Phase 4) — document that polygon ancestor clips fall
back to their AABB on the blit path.

### 2.3 Golden (the regression lock the parity claim needs)

**New:** `tests/visual/blit_clip_parity.rs`. For each of {rounded rect,
ellipse} × {0°, 30° rotation}: render a subtree (a) directly and (b) flattened
through an RTT/filter layer inside that ancestor clip, and assert the composited
result matches the direct result within tolerance. This is the test that would
have caught the original drift; without it, "parity" is a claim, not a fact.
Include one text-bearing fixture (per the render-fixture rule — quad-only
fixtures let builder regressions ship green).

---

## Phase 3 — (Optional) Color-helper prelude

Fold `srgb_to_linear` / `linear_to_srgb` (8 and 10 copies) into a
`COLOR_PRELUDE` fragment on the same mechanism, included by the ~10 shaders that
use them. Broader blast radius (touches blur/kawase/dual_filter/color_matrix/
drop_shadow/text/sdf_text/…), lower urgency — these copies are currently
byte-identical, so it's dedup, not a bug. Do **not** gate Phase 2 on this. Keep
it a clean separate commit; goldens are the gate (zero visual change).

## Phase 4 — (Optional) Polygon ancestor clips on blit

Bind the polygon storage buffer to the blit pipeline and replace the
`polygon_clip_sdf` stub with the real lookup, giving full shape parity. Only
worth doing once a real consumer needs polygon-clipped flattened layers.

---

## Decisions (resolved 2026-07-21)

1. **Prelude mechanism → runtime `format!` concatenation.** Pipelines build once
   at startup, so concatenation costs a single init-time allocation and nothing
   per-frame — a build script buys zero runtime gain while adding `build.rs` +
   `OUT_DIR` codegen + `rerun-if-changed` wiring and breaking the "read the
   `.wgsl`, know what compiles" property. The single-sourcing guarantee comes
   from naga *validation* (duplicate/missing definition = build error), which is
   independent of how the text is assembled — so the choice is on simplicity
   alone. One accepted cost: shader compile errors report line numbers against
   the concatenated string; mitigate with a `// ── prelude ends, NAME.wgsl begins ──`
   marker at the join. Revisit only if the prelude ever needs compile-time
   specialization (per-pipeline constants / `#define` permutations) — nowhere
   near that today, and migrating stays behind the `with_sdf_clip_prelude` seam.

2. **Polygon clips on blit → deferred to Phase 4.** The reachable asymmetry is
   rect + ellipse + rotation, all closed by Phase 2. Polygon is the unreachable
   tail: `Shape::Polygon` is type-accepted by `clip_shape` and the API doc
   advertises it, but **zero** tests/examples/docs exercise a polygon clip and
   the direct (material) path's polygon-clip behavior is itself unverified — so
   "parity" has no confirmed baseline to match, and building blit polygon
   support first is building on sand. It also costs a new polygon-storage-buffer
   binding on the blit pipeline (which also does plain copies / backdrop
   composite), against the group-count pressure noted in Finding 3. Phase 2 ships
   a documented AABB fallback; Phase 4 flips the seam once a real consumer exists
   and the direct path is verified. **New adjacent gap surfaced by this
   decision** (tracked, independent of blit): polygon `clip_shape` is advertised
   but unproven end-to-end on the direct path — worth its own tiny "does it
   actually work?" investigation so the API doc stops promising an unverified
   capability.

3. **srgb-helper dedup → separate Phase 3, sequenced as the immediate
   follow-up.** Not folded in, because Phase 2 is a *behavior* change (blit
   clips differently; goldens *should* move) while the srgb dedup is a
   byte-identical *refactor* (goldens *must not* move) — merging them makes a
   shifted golden ambiguous and un-bisectable, and widens a tight compositor+blit
   diff across ~10 shaders. But *not* indefinite: the srgb helpers are in the
   load-bearing gamma-correct-compositing invariant class (per 07d2421), the same
   class that justified fixing `sdf_mask_alpha` — they simply haven't drifted
   *yet*. The prelude mechanism built in Phase 1 makes Phase 3 a mechanical pass
   with no re-derivation, so deferral is cheap. Do it next, on this effort's
   seam.

## Completion criteria

- [ ] One definition of each clip-shape SDF and of `sdf_clip_alpha`; naga
      enforces it (duplicate = build error).
- [ ] `gradient_utils.wgsl` deleted; no stale "keep in sync" comment remains.
- [ ] Phase 1 goldens byte-identical (behavior-preserving proof).
- [ ] Rotation + ellipse ancestor clips clip a flattened layer identically to
      direct rendering, locked by `blit_clip_parity` goldens (incl. a
      text-bearing fixture).
- [ ] All five feature configs compile; `-D warnings` clean.
- [ ] Polygon-on-blit limitation either implemented (Phase 4) or documented at
      the blit seam and in the composite path.
