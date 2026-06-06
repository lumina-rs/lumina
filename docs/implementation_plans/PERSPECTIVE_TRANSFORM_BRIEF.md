# Perspective Transform — Design Handover Brief

**Status:** Brief / request-for-design. Not yet a plan of record.
**Author:** lumina-ui side (driving consumer).
**Audience:** a lumina engine agent who will turn this into a full `*_PLAN.md` in this directory, then implement.
**Date:** 2026-06-06.

> This is a *brief*, not a design. It states the consumer need, inventories the
> current state precisely so you don't rediscover it, names the gap, and lists
> the design questions you must resolve. You own the API shape and the
> implementation strategy. Per project convention (large/cross-cutting renderer
> change), write the design doc of record here first and get sign-off before
> executing.

---

## 1. Why this exists — the consumer need

lumina-ui wants to build a proof-of-concept of the **Ubuntu Unity launcher** (the
vertical dock on the left edge). Its signature animation is the **fold**: when more
icons exist than fit vertically, the icons at the top and bottom don't scroll — they
**fold back into the screen in 3D**, foreshortened toward a vanishing point, like the
far end of a conveyor belt. Moving the pointer along the strip "rolls" the belt:
folded icons at one end unfold flat while flat icons at the other end roll away.

Every *other* launcher animation (launch pulse, urgent wiggle, reveal slide, pips,
focus arrow, badges, progress overlays, spring pin-in, hover desaturation) is already
buildable on today's lumina primitives. **The fold is the one blocker, and it is
blocked on a single missing capability: perspective.**

### What "the fold" actually requires, visually

- Each edge icon is rotated about a **horizontal axis** (`rotate_x`) by an increasing
  angle the closer it is to the strip's end.
- The rotation must be rendered **with perspective foreshortening**: the edge of the
  icon nearer the viewer stays large, the edge rotating away shrinks toward a
  vanishing point. The whole column shares **one vanishing point** (one camera),
  established by the launcher container, not per-icon.
- Without perspective, a `rotate_x` is **orthographic** — it just squashes the icon
  vertically. That reads as a flat scale-Y, not as "folding away into the screen."
  This is the difference between the real Unity fold and a cheap fake.

The CSS analogy is exact:

```css
.launcher        { perspective: 800px; }          /* camera distance on the parent */
.launcher .icon  { transform: rotateX(60deg); }   /* children share that camera     */
/* (CSS preserve-3d controls whether nested transforms share the 3D space) */
```

lumina has `rotateX` (via `Rotation3D`) but **no `perspective`**, and crucially no
notion of a parent establishing a shared camera for its children.

---

## 2. Current state — verified inventory (so you can start from facts)

I surveyed the repo on 2026-06-06. Line numbers are approximate; verify before editing.

### 2.1 The 3D rotation primitive exists and is reasonable

- `src/api/rotation3d.rs` — `Rotation3D` enum: `None | AxisAngle | Euler | Quaternion`,
  with `rotate_x/y/z`, `euler`, `axis_angle`, `to_quaternion()`, `slerp()`. Good as-is.
- `src/api/style/style.rs` — `Style` carries `rotation: f32` (2D radians),
  `rotation_3d: Rotation3D`, `skew_x`, `scale` (2D), `transform_origin: [f32; 2]`,
  and **`transform_origin_z: f32`** (a z anchor already exists). `translation: [f32;2]`.
- `src/api/style/style_override.rs` — animatable overrides include `scale_3d([f32;3])`,
  `brightness`, `saturation`, `opacity`, shadows. (These are the knobs the launcher
  will animate for the *non-fold* effects.)

### 2.2 How a 3D rotation currently reaches the GPU

- `src/api/quad.rs` (~640–690): when building a quad, `rotation_3d.to_quaternion()` is
  packed alongside `scale: style.scale_3d` and
  `transform_origin: [origin_x, origin_y, transform_origin_z]`.
- `src/backend/buffers.rs` / `src/backend/style_buffer.rs`: consume the quaternion and
  generate vertex geometry. **This is where the 3D rotation is applied to vertices —
  and where it is currently projected orthographically (the rotated z is effectively
  dropped). This is the insertion point for perspective division.**
- `src/backend/shaders/material.wgsl`: its `rotation: f32` uniform is the **2D**
  fragment-space rotation used to counter-rotate SDF/gradient/lens math — see the
  "Coordinate spaces" comment block at the top (~lines 12–53). This is *not* the 3D
  geometric path; don't confuse the two. The quad arrives at the shader already as a
  rotated AABB.

### 2.3 Perspective math already exists — it's just not wired into quads

- `src/math/mod.rs` — exposes `Mat4`, including **`Mat4::perspective_rh(fovy, aspect, near, far)`**.
- `src/math/projection.rs` — `world_to_screen(...)` and **`distance_scale(...)`** plus
  tests that already build perspective matrices. So the projective math is present and
  tested; nothing here needs perspective division wired into the **per-quad vertex
  transform** or exposed as a style/layout concept.
- `src/math/quaternion.rs` — quaternion helpers used by `Rotation3D`.

### 2.4 Parent→child transform composition today

- `subtree_scale` (a parent multiplies descendant dimensions at **paint** time, not
  layout) is the existing precedent for a transform that cascades through the tree.
  Perspective will need an analogous "established by an ancestor, consumed by
  descendants" mechanism — `subtree_scale` is the closest existing pattern to study.
- 3D rotation today is **local to a single view**; there is no shared 3D space across a
  subtree. Establishing one is the genuinely new architectural piece.

**Net:** the rotation API, the z origin, and the perspective matrix math all already
exist. The missing work is (a) a way to *declare* a camera/perspective and (b) wiring
the projective divide into the quad vertex transform so 3D rotations foreshorten.

---

## 3. The gap to close

1. **A perspective parameter.** Some way to declare a camera distance (CSS
   `perspective: <px>`), almost certainly on a *parent/container*, with a vanishing
   point (CSS `perspective-origin`, default center).
2. **Shared 3D space across a subtree.** The launcher column needs all icons to share
   one camera so the fold has a single coherent vanishing point. Decide the lumina
   equivalent of `transform-style: preserve-3d` vs. flattening. Even a first cut that
   only supports "parent establishes perspective; direct children are projected into
   it" would unblock the POC.
3. **Projective division in the vertex transform.** Replace the orthographic drop-z in
   the rotated-quad path with a perspective divide using the declared camera distance
   and the existing `transform_origin_z`.

---

## 4. Design questions you must resolve (not exhaustive)

- **API surface & ownership.** Is `perspective` a `Style` field on the container
  (CSS model), or a property of a 3D-scene wrapper view? Where does
  `perspective_origin` live? Does it animate (i.e. belong in `StyleOverride` too)?
- **Cascade semantics.** How does a child opt into / inherit the ancestor's camera?
  Mirror `subtree_scale`'s paint-time cascade, or something explicit? What's the
  `preserve-3d` vs `flat` story, and what's the minimum viable subset for the fold?
- **Where the divide happens.** CPU-side in `buffers.rs` per-vertex (consistent with
  today's orthographic transform), or push z/w to the shader and divide there? What
  does each cost, and which composes correctly with `subtree_scale`, clipping, the
  rotated-AABB the material shader expects, and backdrop/blur regions?
- **Interaction with clipping & hit-testing.** A folded icon occupies a different
  screen AABB. Does layout / `clip_rect` / pointer hit-testing need the projected
  bounds, or is fold treated as paint-only (like `subtree_scale`)? For the POC,
  paint-only with hit-testing against the flat (un-folded) rect is acceptable if you
  say so explicitly.
- **Backwards compatibility.** Default must be "no perspective" → byte-identical to
  today's orthographic output, so existing `rotation_3d` users and golden tests don't
  shift. Confirm and add a golden that proves it.
- **Degenerate/near-plane safety.** Behavior as a rotated vertex approaches/crosses the
  camera plane (z→perspective distance). Clamp, near-plane cull, or guarantee the API
  can't get there? No panics on caller input (project rule).

---

## 5. Acceptance criteria (what the launcher POC needs back)

The POC is satisfied by a minimum viable version — you don't have to ship full
`preserve-3d`:

1. A container can declare a perspective/camera distance with a vanishing point.
2. Child views with `Rotation3D::rotate_x(θ)` under that container render with visible
   **foreshortening** toward the shared vanishing point — not orthographic squash.
3. The effect is **animatable** (the angle is driven by a `Signal`/spring as the
   pointer rolls the strip), at 60fps for ~10–20 icons.
4. `perspective` unset ⇒ identical output to today (golden-verified).
5. No `unsafe`. No panics on caller input. Documented public API
   (`#![warn(missing_docs)]`).

A short example (`examples/perspective_fold.rs` or similar) showing a vertical strip
folding at both ends would let lumina-ui lift the pattern directly.

---

## 6. References

- This brief's consumer context: the Ubuntu launcher POC discussion in lumina-ui.
- Related existing plans worth reading for house patterns:
  - `NODE_TRANSFORM_PLAN.md` — transform handling design.
  - `SCREEN_TRANSITION_PLAN.md` — animated 3D-ish transitions already shipped.
  - `CSS_VISUAL_PARITY_AUDIT.md` — where CSS-model gaps are tracked; add `perspective`
    there.
- Key files: `src/api/rotation3d.rs`, `src/api/style/style.rs` (`transform_origin_z`),
  `src/api/quad.rs` (~640), `src/backend/buffers.rs` (vertex transform — insertion
  point), `src/math/projection.rs` & `src/math/mod.rs` (`Mat4::perspective_rh` — math
  already present), `src/backend/shaders/material.wgsl` (2D fragment rotation — *not*
  the 3D path).

---

## 7. Out of scope (lumina-ui will handle)

Everything that already works on current primitives — launch pulse
(`ContinuousAnimation::Pulse`), wiggle (`Spring2D` on translation), reveal slide,
pips/focus arrow, count `badge()`, `progress_bar()` overlay, spring pin-in
(`Animated<T>` + `Transition::BOUNCY`), hover desaturation
(`StyleOverride::saturation`). These need nothing from you. **Perspective is the only
ask.**
