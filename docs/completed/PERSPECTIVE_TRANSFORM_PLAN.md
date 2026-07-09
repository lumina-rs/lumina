# Perspective Transform — Implementation Plan

**Status:** ✅ Implemented as designed (branch `perspective-transform`, 2026-07-05).
**Date:** 2026-07-05. Supersedes the 2026-06-06 handover brief (this file's former content).

> **As-built deltas from the plan below** (all small):
> - The scene fragment cache needed the inherited camera in
>   `hash_traversal_context` (scene_cache.rs) — cached quads bake the camera
>   they were emitted under, so ancestor camera changes must invalidate.
>   Found during Phase 3; the plan's §5 didn't call this site out.
> - `QuadInstance` is 140 bytes as-built (the plan's "108" figure from
>   CLAUDE.md was already stale — clip_rect had grown it to 128 before this
>   work; the camera adds 12).
> - The three quad-emitting walks are simple/animated/scene (the plan named
>   two); all three cascade the camera, text/foreign walks documented as
>   non-projecting.
> - Example is `examples/effects/perspective_fold.rs` using the direct-Quad
>   path with the Unity fit-constraint solved by bisection; the ViewTree
>   `Style::perspective` path is goldened in `tests/visual/perspective.rs`
>   (`viewtree_fold`) instead.
**Consumer:** lumina-ui Ubuntu Unity launcher POC — the "fold" animation (edge icons
rotate about X with perspective foreshortening toward one shared vanishing point).

> CSS model being matched: `perspective: <px>` + `perspective-origin` declared on a
> container; children with 3D rotations are projected through that shared camera.
> v1 ships the flat-children subset (no nested 3D composition), which is exactly
> what the fold needs.

---

## 1. Summary

Lumina has `Rotation3D` end-to-end, but the vertex shader drops the rotated z
(`sdf.wgsl:393` — `rotated_3d.xy`), so all 3D rotation renders orthographically.
This plan adds a **perspective camera** that a container declares in `Style`,
cascades to descendant quads at paint time (the `subtree_scale` pattern), rides to
the GPU in `InstanceStyle`, and is applied in the vertex shader as a **projective
w** on `clip_position`. Hardware perspective-correct interpolation then makes every
downstream fragment feature (SDF shape, borders, gradients, textures, shadows)
exact under projection — **zero fragment-shader changes**.

The CSS mapping:

```css
.launcher       { perspective: 800px; }         /* Style::perspective(800.0)        */
.launcher       { perspective-origin: 50% 50%; }/* Style::perspective_origin(.5,.5) */
.launcher .icon { transform: rotateX(60deg); }  /* Rotation3D::rotate_x — exists    */
```

---

## 2. Verified inventory (2026-07-05) — corrections to the brief

The brief's survey was mostly right; three load-bearing facts were wrong or missing.
Line numbers verified today.

1. **The 3D transform is applied in the vertex shader, not CPU-side.** The brief
   named `backend/buffers.rs` as "where rotation is applied to vertices … the
   insertion point for perspective division." In fact `buffers.rs` only defines the
   instance structs. The transform lives in `src/backend/shaders/sdf.wgsl`
   `vs_main` (lines 353–428): quaternion → mat3 (`quat_to_mat3`, line 340), rotate
   at line 391, **z dropped at line 393**, orthographic NDC at 402–403. This is
   good news: doing the divide in clip space gets perspective-correct attribute
   interpolation from the hardware for free (see §4).

2. **The active pipeline path is `CompactInstance` + `InstanceStyle`, not
   `QuadInstance::LAYOUT`.** All three SDF pipelines bind
   `CompactInstance::LAYOUT` (`pipelines/sdf.rs:494,981,1042`); nothing binds
   `QuadInstance::LAYOUT`. New per-quad camera data therefore goes through the
   **style storage buffer** — no vertex attributes are consumed (locations stay
   2–7).

3. **`transform_origin_z` and `scale.z` are dead on the GPU.** `transform_origin_z`
   is packed all the way into the WGSL `InstanceStyle` (`sdf.wgsl:149`) but never
   read (`style.transform_origin_z`: zero uses). `instance.scale` is applied as
   `.xy` only (`sdf.wgsl:387`). The brief's "a z anchor already exists" is
   API-only. This plan makes `transform_origin_z` live (§5 Phase 1) and leaves
   `scale.z` dead with a documented rationale (§8).

4. **Occlusion culling has a latent geometry hazard this feature must not widen.**
   `QuadInstance::is_opaque_for_occlusion` (`buffers.rs:1211`) checks shape, alpha,
   material, backdrop — **not rotation**. A rotated opaque quad is already
   registered as occluding its unrotated rect
   (`occlusion.rs:380 populate_from_instances`). Perspective adds a second way for
   painted geometry ≠ flat rect. Phase 1 fixes both with one guard (§5).

Unchanged from the brief and confirmed: `Rotation3D` + `slerp` (`rotation3d.rs:161`),
`Mat4::perspective_rh` / `projection.rs` (game-UI helpers; not reused here — our
projection is a one-line rational map, not a matrix stack), the `subtree_scale`
paint-time cascade (`view_tree_render.rs:248,426,715`; hit-test mirror at
`view_tree_hit_test.rs:92`), quad building in `generate_quads_recursive`
(`view_tree_render.rs:309`), instance packing in `Quad::to_instance`
(`quad.rs:589`).

---

## 3. Design decisions (answers to the brief's §4)

**D1 — API surface: `Style` fields on the container, CSS names.**
`Style::perspective: Option<f32>` (camera distance, logical px; `None` = today's
orthographic output) and `Style::perspective_origin: [f32; 2]` (normalized 0–1,
default `[0.5, 0.5]`). Builders `perspective(f32)` and `perspective_origin(f32, f32)`.
No wrapper view: the launcher container is an ordinary view, and CSS parity is the
project's north star. Both fields join `visual_hash` (`style.rs:2364`), not
`layout_hash` — perspective is paint-only.

**D2 — Cascade: nearest ancestor wins, whole subtree, container excluded.**
`TraversalPosition` gains `camera: Option<PerspectiveCamera>`. A view with
`perspective: Some(d)` computes the camera once from its own painted rect and
passes it to children; descendants inherit until a nearer ancestor re-declares.
The container's own quad is *not* projected (CSS behavior). This equals CSS
`perspective` + `preserve-3d` for untransformed intermediates — the fold's exact
case — and is documented as deviating from strict CSS default-flatten only when an
intermediate is itself 3D-rotated (nested 3D composition is out of scope, §8).

**D3 — Where the divide happens: GPU, in clip space, via `clip_position.w`.**
Not a CPU per-vertex divide. Setting the true projective `w` per vertex makes the
rasterizer interpolate `local_pos`/`uv` perspective-correctly, so the fragment
shader receives the exact pre-image point on the quad plane — SDF, borders,
gradients, and textures stay mathematically exact with **no fragment changes**.
A CPU divide would produce affine (screen-linear) interpolation and visibly wrong
texture/SDF skew across the fold. Cost: ~6 ALU ops in the vertex shader, branch on
a per-style flag. Composition is automatic: the map world→NDC is affine per render
target, and the projective divide commutes with affine maps, so RTT layers
(`frame.viewport_offset`), layer filters, and `subtree_scale` all compose without
special cases (§4, "Affine invariance").

**D4 — Clipping & hit-testing: paint-only, like `subtree_scale` and like
`rotation_3d` today.** `clip_rect` remains a screen-space rect applied to the
projected fragments (semantically fine — clips are screen-space). Hit-testing
stays against the flat rect; the brief explicitly accepts this for the POC. A
projected-bounds hit-test is a named follow-up (§8).

**D5 — Backwards compatibility: byte-identical no-op path, proven by the existing
golden suite.** The shader takes the perspective branch only when
`perspective_distance > 0.0`; the untaken branch is the current code, untouched.
`perspective: None` packs `0.0`. The entire existing golden suite (including all
`rotation_3d` animation baselines) must pass **without regeneration** — that is
the proof, plus one new golden pinning orthographic `rotate_x` output.

**D6 — Degenerate safety: clamp w, never invert, never NaN.** `w = 1 − z/d`
clamped to `MIN_PERSPECTIVE_W = 0.05` (≤20× magnification; reached only when
geometry is at ≥95% of the camera distance). Vertices at or behind the camera
plane saturate instead of inverting. `d ≤ 0` is rejected at the API (`perspective()`
clamps to a small positive minimum and documents it). No panics anywhere.

**D7 — Animation: `StyleOverride` gains `rotation_3d`, interpolated by slerp.**
The fold animates per-icon `rotate_x` every frame. `StyleOverride` already carries
`rotation`, `scale_3d`, `translation`; `rotation_3d: Option<Rotation3D>` joins
them, applied in `Style::apply_override` (`style.rs:2225` region) via
`Rotation3D::slerp`. `perspective` itself is **not** animatable in v1 — the fold
never animates the camera; add it when a consumer needs it.

---

## 4. The math

All quantities in the same space the shader already uses (world px for positions,
per-target NDC after the existing affine map).

**Camera.** A container with painted rect `(x, y, w, h)`, `perspective: d`, and
`perspective_origin: (ox, oy)` establishes:

```
vanishing_point V = (x + ox·w,  y + oy·h)      // world px
distance        d′ = d · combined_scale         // scales with subtree_scale &
                                                // render transform, like radii
```

**Per-vertex projective w.** In `vs_main`, after the existing rotation
(`rotated_3d = quat_to_mat3(q) * vec3(scaled_vertex, −origin_z) `; the
`+ vec3(0,0,origin_z)` restore makes `transform_origin_z` live, §5 Phase 1):

```
z_view = rotated_3d.z + origin_z
w      = max(1 − z_view / d′,  MIN_PERSPECTIVE_W)
```

Sign convention (verified against `quat_to_mat3` as written): with x right, y
down, `Rotation3D::rotate_x(+θ)` maps the top edge (local −y) to `z = −(h/2)·sinθ`,
giving `w > 1` → top edge shrinks → **top recedes**, which is exactly CSS
`rotateX(+θ)`. No sign flip needed; a unit test pins this (§6).

**Clip position.** Let `p` be the vertex's current NDC (y already flipped,
`sdf.wgsl:402–403`) and `v` the vanishing point pushed through the *same* affine
world→NDC map. We want the screen position `v + (p − v)/w`. The rasterizer divides
by `w`, so emit:

```
clip_position = vec4( p + v·(w − 1),  quad_z · w,  w )
```

- `x_c/w = (p + v(w−1))/w = v + (p−v)/w` ✓
- `z_c/w = quad_z` — the per-quad flat depth is preserved exactly ✓
- `w = 1` (no perspective or `z_view = 0`) reduces to the current
  `vec4(p, quad_z, 1)` bit-for-bit ✓

**Exactness.** A projective image of a planar quad, rasterized as two triangles
whose vertices carry the true `w`, reproduces the exact projective map on the whole
quad (both triangles lie in one 3D plane, so the shared diagonal is seamless and
perspective-correct interpolation of `local_pos` is the true plane pre-image).
No tessellation, no approximation. This is the exact closed form, per house rule.

**Affine invariance (why RTT/layers need no special case).** For any affine
`A(x) = Mx + b` (each render target's world→NDC map, including
`viewport_offset`): `A(V + (P−V)/w) = A(V) + (A(P) − A(V))/w`. Projecting in the
target's own NDC with the target's own `v` is therefore identical to projecting in
world space first. The shader computes `v` from `style.vanishing_point` with the
same `viewport_offset`/`viewport_size` transform it applies to vertices, so layer
rendering, backdrop capture rectangles aside (§8), and blit-composited caches all
stay consistent.

**Shadow expansion** (`sdf.wgsl:364–377`) happens before the transform; the
expanded quad is projected as a whole, so box-shadows foreshorten with their quad —
matching CSS shadows on transformed elements.

---

## 5. Implementation phases

### Phase 1 — GPU format + shader (the foundation, testable without any Style API)

Files: `src/backend/buffers.rs`, `src/backend/style_buffer.rs`,
`src/backend/shaders/sdf.wgsl`, `src/api/quad.rs` (packing only).

1. **`QuadInstance`** (`buffers.rs:637`): append a perspective block after
   `clip_rect` (appending avoids touching the legacy `QuadInstance::LAYOUT` offset
   table, which no pipeline binds):

   ```rust
   // === Perspective camera (12 bytes) ===
   /// Camera distance in the same px space as `position`. 0.0 = no
   /// perspective (orthographic — today's behavior, the default).
   pub perspective_distance: f32,
   /// Vanishing point [x, y] in the same px space as `position`.
   pub vanishing_point: [f32; 2],
   ```

   Builder `perspective(distance, vanishing_point)`. Update `scaled()`
   (`buffers.rs:1236`) to scale both new fields (they are px), and — once origin-z
   is px, see step 4 — `transform_origin[2]`.

2. **`InstanceStyle`** (`buffers.rs:1295`): append the same three fields plus
   `_pad_perspective: f32` to keep 16-byte blocks (64 → **80 bytes**). Update the
   size assertion (`style_buffer.rs:382`) and `from_quad`. `dedup_hash` is
   byte-based — no change needed.

3. **`sdf.wgsl`**: mirror the fields on the WGSL `InstanceStyle` (individual
   `f32`s — the storage-buffer `vec2` alignment rule) and rewrite the tail of
   `vs_main`:

   ```wgsl
   const MIN_PERSPECTIVE_W: f32 = 0.05;  // ≤20× magnification; prevents
                                         // inversion as geometry nears the camera

   // rotation, with transform_origin_z (px) lifting the pivot off the quad plane
   let origin_z = style.transform_origin_z;
   let rotated_3d = rot_matrix * vec3<f32>(scaled_vertex, -origin_z);
   let z_view = rotated_3d.z + origin_z;
   let world_pos = origin_world + rotated_3d.xy;

   let ndc = ((world_pos - frame.viewport_offset) / frame.viewport_size) * 2.0 - 1.0;
   var clip = vec4<f32>(ndc.x, -ndc.y, instance.quad_pos.z, 1.0);
   if (style.perspective_distance > 0.0) {
       let w = max(1.0 - z_view / style.perspective_distance, MIN_PERSPECTIVE_W);
       let vp = (vec2<f32>(style.vanishing_x, style.vanishing_y)
                 - frame.viewport_offset) / frame.viewport_size * 2.0 - 1.0;
       let v = vec2<f32>(vp.x, -vp.y);
       clip = vec4<f32>(clip.xy + v * (w - 1.0), clip.z * w, w);
   }
   out.clip_position = clip;
   ```

   WASM/WebGPU compliance: vertex stage, no `textureSample`, no early return, no
   template-ambiguous comparisons — all shader rules satisfied. When
   `perspective_distance == 0.0` and `origin_z == 0.0` every emitted value is
   bit-identical to today (the branch is untaken and
   `rot * vec3(v, -0.0)` ≡ `rot * vec3(v, 0.0)`).

4. **Make `transform_origin_z` live and honest.** Redefine it as **logical px**
   (CSS `transform-origin`'s z component is a length, never a percentage) with
   default **0.0**, replacing the current dead normalized-0.5 default
   (`style.rs:507`, docs on `Style`, `QuadInstance`, `InstanceStyle`). Pre-1.0
   breaking change; the field currently does nothing on screen, so only the
   declared default moves. Packing (`quad.rs:690,811`) is unchanged.

5. **Occlusion guard** (adjacent, load-bearing): extend
   `is_opaque_for_occlusion` (`buffers.rs:1211`) to require identity rotation
   (`rotation == [0,0,0,1]` — also covers packed 2D rotation) and
   `perspective_distance == 0.0`, with the doc explaining that transformed
   geometry no longer covers its flat rect. This closes the pre-existing
   rotated-occluder hole and keeps folded icons from occluding what shows behind
   their receding edge. Disclosed here; can be a separate commit for review
   hygiene.

**Tests (Phase 1):** `InstanceStyle` size = 80; `from_quad`/builder field mapping;
`scaled()` scales camera fields; occlusion excludes rotated/perspective quads
(unit, `occlusion.rs`); compositor-level golden with hand-built `QuadInstance`s —
`rotate_x(60°)` at `d = 800`: one golden orthographic (no camera) and one with
camera; **pixel-sampling intent test** asserting the projected top-edge width
matches the closed form `w_top = 1 + (h/2)·sin θ / d` within 1px, and the bottom
edge widens by the mirror factor. Full existing golden suite passes unregenerated.

### Phase 2 — Public API

Files: `src/api/style/style.rs`, `src/api/style/style_override.rs`,
`src/api/perspective.rs` (new), `src/api/quad.rs`, `src/api/mod.rs`.

1. **`Style`**: `perspective: Option<f32>` + `perspective_origin: [f32; 2]`
   (default `[0.5, 0.5]`), builders (builder clamps `d` to `≥ 1.0` px and
   documents why), both into `visual_hash` (Option-tagged, `to_bits`, beside the
   existing transform fields at `style.rs:2433`). Not in `layout_hash`.
2. **`PerspectiveCamera`** (new `api/perspective.rs`): the resolved paint-time
   camera —

   ```rust
   pub struct PerspectiveCamera {
       pub distance: f32,          // px, pre-scaled by the cascade
       pub vanishing_point: [f32; 2], // world px
   }
   impl PerspectiveCamera {
       pub fn for_rect(distance: f32, origin: [f32; 2], x: f32, y: f32,
                       width: f32, height: f32) -> Self { … }
   }
   ```

   Pure, unit-tested (origin center/corners, degenerate zero-size rect).
3. **`Quad`**: `pub camera: Option<PerspectiveCamera>` + builder. Update every
   `Quad { … }` literal (grep shows `view_tree_render.rs` and helpers; use
   `..Default::default()` where the struct allows). `to_instance` /
   `to_instance_for_test` pack `distance`/`vanishing_point` (or zeros).
4. **`StyleOverride::rotation_3d`** + slerp application in `apply_override`
   (beside `scale_3d` at `style.rs:2225`): `result.rotation_3d =
   result.rotation_3d.slerp(&target, t)`.

**Tests:** hash sensitivity (perspective/origin change ⇒ `visual_hash` changes,
`layout_hash` doesn't); override slerp at t = 0, ½, 1; packing round-trip via
`to_instance_for_test`.

### Phase 3 — Tree cascade

Files: `src/layout/view_tree_render.rs`, `src/layout/types.rs` (if
`TraversalPosition` lives there), `src/layout/view_tree_hit_test.rs` (doc only).

1. `TraversalPosition` gains `camera: Option<PerspectiveCamera>` (root: `None`).
2. In `generate_quads_recursive` (`view_tree_render.rs:309`): after computing the
   view's painted `(x, y, width, height)` and `combined_scale`, if
   `style.perspective` is set, build
   `PerspectiveCamera::for_rect(d * combined_scale, style.perspective_origin, …)`
   for the **children's** traversal position; the view's own quads take the
   *inherited* camera (`pos.camera`). All descendant quads (fill, per-edge
   borders, outline) carry `quad.camera = pos.camera` — a camera on an unrotated
   quad is a mathematical no-op (`z_view = 0 ⇒ w = 1`), so no conditional
   attachment logic.
3. Mirror the field through the other two traversals that share
   `TraversalPosition` (`collect_foreign_viewports_recursive`, and the walk at
   `view_tree_render.rs:715`) — foreign viewports and hit-testing ignore it in v1;
   the hit-test mirror (`view_tree_hit_test.rs:92`) gets a comment stating
   perspective is paint-only, matching `rotation_3d`.

**Tests (unit, on `generate_quads`):** child quad carries the camera; container's
own quad doesn't; nearest ancestor wins over an outer camera; distance scales with
`subtree_scale`; vanishing point respects `perspective_origin`; no camera ⇒
`None` everywhere (byte-identical `QuadInstance`s).

### Phase 4 — Example, goldens, docs

1. **`examples/perspective_fold.rs`** — a vertical strip of ~14 rounded, textured
   quads; icons near the ends fold by an angle ramp; pointer y "rolls" the belt
   via a spring driving each icon's `StyleOverride::rotation_3d`. This is the
   lift-ready pattern for lumina-ui. Verify with the lumina-devtools MCP server
   (launch, `list_elements`, ≤2 screenshots).
2. **Goldens** (`tests/visual/`, mandatory): `perspective_fold_static` (ViewTree
   path: container + folded children, shared vanishing point visible),
   `perspective_origin_top` (vp offset), `perspective_near_plane_clamp` (extreme
   angle/distance: saturates, no inversion), plus one animation frame-dump of the
   roll (`save_view_tree_animation`, 3 frames). Visually inspect the PNGs.
3. **Docs:** `CSS_VISUAL_PARITY_AUDIT.md:118` — flip `perspective` to ✅ with the
   v1 caveat (line 156's preserve-3d/nesting item stays open); CLAUDE.md's
   "QuadInstance is 108 bytes" figure and the shader-architecture note; crate docs
   for the new items (`#![warn(missing_docs)]` enforces).

---

## 6. Acceptance criteria (brief §5 → verification)

| # | Criterion | Verified by |
|---|-----------|-------------|
| 1 | Container declares camera + vanishing point | Phase 2 API + Phase 3 cascade tests |
| 2 | `rotate_x` children foreshorten toward one shared vanishing point | `perspective_fold_static` golden + Phase 1 pixel-sampling intent test |
| 3 | Animatable at 60fps for 10–20 icons | `perspective_fold` example (MCP-verified); `StyleOverride::rotation_3d` slerp; no per-frame allocations beyond the existing style rebuild path |
| 4 | `perspective` unset ⇒ identical output | untaken shader branch + full existing golden suite passing **unregenerated** + orthographic-rotation golden |
| 5 | No unsafe, no panics, documented | crate lints; `d ≤ 0` clamped at builder; `MIN_PERSPECTIVE_W` clamp; missing_docs |

Sign convention pinned by a CPU unit test replicating `quat_to_mat3` on
`rotate_x(+θ)` asserting top-edge `z < 0` ⇒ recedes (CSS `rotateX` parity).

---

## 7. Risks

- **Quad-literal fan-out (Phase 2.3).** Adding a `Quad` field touches every
  literal construction. Mechanical; compiler-enforced; audit for sites that should
  forward an inherited camera (only the view-tree path does in v1).
- **Style dedup pressure.** Cameras embed a world-space vanishing point, so
  visually identical styles under different containers stop deduplicating. Bounded:
  only quads under a perspective container are affected, and launcher icons carry
  distinct `texture_layer` anyway. Revisit only if a real scene shows style-buffer
  growth.
- **Damage tracking** already ignores rotation entirely (`mark_quad_damaged` has
  no non-test callers; damage is not per-quad-transform aware today), so
  perspective introduces no *new* class of under-damage. The fold's near-edge
  magnification at launcher scale is ≈3% (`d=800, h=48, θ=60°` ⇒ w ≈ 0.974–1.027).
  Folded-quad exact projected AABBs become relevant when the scroll-cache/damage
  plan lands; noted there, not built here (no unused code).
- **`_pad_perspective` discipline.** The pad exists solely to keep `InstanceStyle`
  in 16-byte blocks; it is reserved for perspective's own extension (e.g. a future
  per-camera flag), per the semantic-placement rule.

---

## 8. Out of scope (named, with the primitive they wait on)

- **Nested 3D composition / true `preserve-3d`** — needs parent→child *transform*
  propagation (rotating a container does not rotate its children today). Tracked
  in `CSS_VISUAL_PARITY_AUDIT.md:156`; this plan's cascade deliberately only
  propagates the *camera*.
- **Text under perspective** — text renders through separate pipelines
  (`SdfTextInstance` carries only 2D transform). Folded icons must be textured
  quads; a label inside a folded child stays flat. Follow-up alongside the
  existing per-quad text-transform items in the filter-pipeline plan.
- **Backdrop blur on folded quads** — the backdrop capture region is computed from
  the flat rect (`compositor/backdrop.rs`); combining `backdrop` with a camera
  renders projected geometry over an unprojected capture. Documented limitation.
- **Projected-bounds hit-testing and damage AABBs** — paint-only v1 (D4);
  `math`-side 4-corner projection helper lands with whichever consumer needs it
  first.
- **`scale.z`** stays dead: a flat quad has no intrinsic depth to scale, and
  scaling the origin-z offset would wrongly scale a translation (CSS doesn't).
  Becomes meaningful only with translateZ/preserve-3d.
- **`StyleOverride::perspective`** (animatable camera distance) — add on first
  consumer demand (D7).
- **`QuadInstance::LAYOUT` retirement** — no pipeline binds it; deleting the
  legacy vertex layout is a separate cleanup, not entangled here.

---

## 9. References

- `src/backend/shaders/sdf.wgsl:339–428` — the transform being extended.
- `src/backend/buffers.rs:637` (`QuadInstance`), `:1295` (`InstanceStyle`), `:1369`
  (`CompactInstance`), `:1211` (occlusion predicate).
- `src/layout/view_tree_render.rs:309` (`generate_quads_recursive`),
  `view_tree_hit_test.rs:92` (paint-only mirror).
- `src/api/quad.rs:589` (`to_instance`), `src/api/style/style.rs:2364`
  (`visual_hash`), `:2225` (`apply_override`), `src/api/rotation3d.rs:161` (`slerp`).
- House patterns: `NODE_TRANSFORM_PLAN.md`, `LAYER_FILTER_BLUR_AND_STACKED_SHADOWS_PLAN.md`
  (exact-closed-form precedent), `CSS_VISUAL_PARITY_AUDIT.md:114–119`.
