# Cover Flow 3D Gallery — Implementation Plan

**Status:** PROPOSED (2026-09-15). Nothing started.
**Probe:** a Cover Flow 3D photo/album browser — a row of image cards in 3D:
the centre card faces the viewer, the cards on each side are rotated about Y
and pushed back in depth, every card has a reflection fading into a dark
floor, and a flick slides the row with the cards re-tilting as they pass
through the centre. The Time Machine "receding stack" is the same
primitive set minus rotation.

Per [[user_philosophy]]: demo recreations are capability probes. This one
probes the 3D transform model end to end. It closes every boundary the
perspective plan (`docs/completed/PERSPECTIVE_TRANSFORM_PLAN.md` §8) left
named, and generalises the mask primitive that `MASKS_IMPLEMENTATION_PLAN.md`
Phase 2 designed for textures only.

---

## 1. Verified inventory (2026-09-15)

What the probe needs, and what the code does today. Line refs verified.

| Need | State | Where |
|---|---|---|
| Camera on a container, 3D rotation on children | ✅ | `Style::perspective` / `rotation_3d` (`src/api/style/style.rs:1947,2023`); projective `w` in `sdf.wgsl:505` |
| Images on projected quads, both faces drawn | ✅ | textures ride the SDF quad; `cull_mode: None` on all three SDF pipelines (`pipelines/sdf.rs:616,1169,1230`) |
| Per-quad opacity incl. images | ✅ | `InstanceStyle::opacity` (f68ec7a5) |
| Depth-of-field on far cards | ✅ with caveat | `Filter::Blur`; filters are dropped inside scroll containers ([[project_filter_over_backdrop_status]]) — the gallery must not live in a scroll viewport |
| Painter's ordering by distance | ✅ manual | no depth buffer (`pipelines/sdf.rs:621`); the app sets `z_index` per card |
| Flick / snap motion | ✅ | pan gesture + springs; `StyleOverride::rotation_3d` animates via slerp |
| **Push a card back in depth (`translateZ`)** | ❌ | `transform_origin_z` is a pivot sandwich: `z_view = rotated.z + origin_z` (`sdf.wgsl:481–489`) is 0 for an unrotated quad. No z translation exists anywhere |
| **Reflection fading into the floor (gradient alpha mask)** | ❌ | `alpha_mask` is a *shape* mask (`style.rs:554`). Texture masks are designed, not built (Masks plan Phase 2). Gradient masks are designed nowhere. The parity audit's `mask-image ✅` row (`CSS_VISUAL_PARITY_AUDIT.md:114`) overstates this |
| **Clicking a tilted card** | ❌ | hit-testing falls back to the flat layout rect (`view_tree_hit_test.rs:31–32`) |
| **Damage of a projected quad** | ❓ | damage is fed axis-aligned rects from flat bounds (`Quad::bounds`, `quad.rs:509`); a card tilted toward the viewer projects *larger* than its layout rect — unverified whether stale pixels result |
| Card = container with image + frame + caption children, rotated as one | ❌ | no parent→child transform propagation (`preserve-3d`), audit row `:121` |
| Hide a card's back when it flips past 90° | ❌ | no `backface-visibility` (audit row `:122`) |

Two things are *not* gaps and stay as they are:

- **`scale_3d.z` stays dead.** With translateZ present, CSS `scale3d(…, z)`
  scales *subsequent* z translations. Nothing in this probe needs it; revisit
  only with preserve-3d, where a scaled parent's children translate in z.
- **Text under perspective** stays unprojected. Cover Flow's caption sits flat
  under the row, which is what we have. A caption *inside* a rotated card
  waits on preserve-3d (Phase 5) and the text-transform items in the filter
  pipeline plan.

---

## 2. Why translateZ cannot be faked

For an *unrotated* quad, `translateZ(−d)` under a camera at distance `D` is
exactly a uniform scale of `D/(D+d)` about the vanishing point. The
receding-stack look is therefore reachable today with `scale` + a 2D offset
toward the vanishing point, and Phase 6's Time Machine variant proves that
equivalence in a test.

For a *rotated* quad it is not. Projection is `V + (P − V)/w` with
`w = 1 − z/D` per vertex. Rotation makes `z` vary across the card; a z
translation adds a constant `t/D` to every vertex's `w`. That shifts the
*denominator*, so `(P − V)/(w + c)` is not a scale of `(P − V)/w`. A faked
card has the wrong foreshortening gradient across its face — the near edge
is too small relative to the far edge. The eye reads the row as "slightly
off" without knowing why, which is exactly the failure a capability probe
exists to catch. So: a real primitive, not a workaround.

---

## 3. Design decisions

**D1 — translateZ is a `Style` field and an `InstanceStyle` field, applied
after rotation.** CSS order for `transform: translateZ(t) rotateY(a)` is
translate-then-rotate in the matrix but *right-to-left* in application:
the element rotates about its origin, then the whole thing moves in z.
Cover Flow does exactly that (tilt, then push back). In the shader that is
`z_view = rotated_3d.z + origin_z + style.translate_z`, one add after the
existing origin sandwich. `world_pos.xy` is untouched: the move is purely in
depth and only the divide sees it. Without a camera the field is dropped
along with `z_view`, matching CSS (translateZ is invisible without
perspective).

**D2 — one mask primitive, two sources.** The texture-mask design in
`MASKS_IMPLEMENTATION_PLAN.md` §2B puts `mask_texture_id` in
`QuadMaterial`. The reflection needs a *gradient* mask; uploading a
gradient as a texture would be the "it has room" smell. The material row
already has `gradient_id` into the `GradientBuffer` for fills
(`materials.rs:299`), so a mask is a `MaskSource` enum resolved at quad
conversion into either a texture id or a gradient id, sampled in the
fragment shader for alpha (or luminance), multiplied into the final alpha
beside `opacity`. One field block, one shader path, both CSS `mask-image`
forms. The shape mask (`alpha_mask`) stays what it is — RTT-based and
inherited by children — because it masks a *subtree*; this one masks a
quad's own paint. Naming: `Style::mask(MaskSource)`; the existing
`alpha_mask(Shape)` is unchanged.

**D3 — projected hit-testing is a homography inverse, and it yields local
coordinates.** Under a camera the four corners of a quad project to four
screen points. The map from the quad's local unit square to those points is
a 2D homography (3×3), invertible while the quad isn't edge-on. Hit-testing
then is: invert, test `0..1`. This is better than point-in-quadrilateral
because the inverse gives *local* coordinates, which the pan/drag paths
need for gestures on a tilted card (and which a card-flip front/back
toggle needs to know which face was hit). The helper is pure math
(`math/projection.rs`): `project_corners(rect, rotation, origin, translate_z,
camera) -> [[f32;2];4]` and `Homography::from_unit_square(corners)` /
`.invert()`. Both the render path (damage) and the hit path consume it.

**D4 — damage is the AABB of the projected corners.** Same helper; the
damage region for a quad with a camera or 3D rotation is
`aabb(project_corners(..))`, expanded by the existing shadow/blur margins.
Phase 4 first writes the test that shows whether stale pixels appear today.
If they don't (because something upstream already over-damages), the AABB
still replaces the flat rect, since "correct by accident" doesn't survive
the next change.

**D5 — backface-visibility is one shader flag.** After projection the
screen-space winding of the quad tells which face is showing: sign of the
cross product of two projected edges. `FLAG_BACKFACE_HIDDEN` on
`InstanceStyle` sets the fragment alpha to 0 when the winding is flipped.
Computed once per vertex shader invocation from the same four corners is
wasteful; instead the vertex shader emits `@interpolate(flat) facing: f32`
from the sign of the rotated normal's z (`rot_matrix * (0,0,1)`), which the
fragment multiplies in. Under a camera the true criterion is the projected
winding, and for a flat quad the two agree except within the `MIN_PERSPECTIVE_W`
clamp region, where nothing is worth drawing anyway. Branchless, so no
uniformity hazard.

**D6 — preserve-3d is the accumulated-3D-transform primitive, and it is
last.** Today's cascade carries a *camera*, not a transform; a rotated
container's children paint unrotated. The general fix is a per-quad
accumulated 3D affine transform (3×4, 48 bytes) in `InstanceStyle` composed
top-down in `TraversalPosition`, with the shader applying it before the
camera divide. This replaces the current scale/rotation/origin trio for
the accumulated part while keeping the per-quad fields for the leaf's own
transform, since the leaf still needs its own origin sandwich. Costs:
48 bytes per style row, a new field in `hash_traversal_context`, three quad
walks to thread (simple/animated/scene), a matching cascade in the hit-test
walk, and interaction with `is_opaque_for_occlusion` (a transformed parent
disqualifies the subtree). It is the only phase the probe does not strictly
need: each Cover Flow card can be a single image quad with its reflection
and frame as siblings sharing the same rotation and translateZ. It is in
the plan because the user story "a card with content, rotated as one" is
the difference between a demo and a primitive, and because it is what the
parity audit names as the missing architectural piece. It ships after the
gallery proves Phases 1–4 on real pixels.

---

## 4. Phases

Each phase lands green on its own with unit tests, WGSL browser validation
where a shader changed, and goldens where pixels changed.

### Phase 1 — translateZ

- `Style::translate_z: f32` (logical px, default 0), builder
  `translate_z(f32)`, `StyleOverride::translate_z` (animatable — the row's
  cards animate depth continuously, so unlike `perspective` this has a
  consumer on day one).
- `QuadInstance::translate_z`, packed into `InstanceStyle` beside
  `transform_origin_z` (same semantic block: 3D placement), scaled by the
  paint scale like every other length in `scaled()` (`buffers.rs:1418`).
- `sdf.wgsl`: `z_view += style.translate_z`. No other shader change.
- `is_opaque_for_occlusion`: a non-zero `translate_z` with a camera moves
  the quad on screen — add it to the identity check beside rotation and
  perspective (`buffers.rs:1367`).
- Scene cache: per-quad, so it is baked into the emitted quad and needs no
  new context hash entry. Add a test that asserts the emitted quad carries it.
- Tests: closed-form foreshortening for a translated unrotated quad equals
  scale about the vanishing point (`tests/visual/perspective.rs` pattern,
  extend `perspective_foreshortening_matches_closed_form`); translated +
  rotated quad matches a CPU projection of its corners; no camera ⇒
  translateZ is a no-op (golden identical to baseline).
- Example: `perspective_fold` gains nothing; the gallery (Phase 6) is the
  consumer.

### Phase 2 — mask primitive (gradient or texture source)

Supersedes `MASKS_IMPLEMENTATION_PLAN.md` Phase 2's API surface; its
shader discipline (unconditional `textureSample`, luminance formula, fit
modes) carries over verbatim. Update that plan's status line to point here.

- `src/api/mask.rs`: `MaskSource::{Texture(TextureId), Gradient(GradientDefinition)}`,
  `MaskMode::{Alpha, Luminance}`, `MaskFit` (texture only), `Mask { source,
  mode, fit, invert }`. `Style::mask: Option<Box<Mask>>` — boxed because
  `GradientDefinition` is large and most styles carry none.
- `QuadMaterial` grows one 32-byte block: `mask_texture_id`, `mask_gradient_id`,
  `mask_mode`, `mask_fit`, `mask_invert`, three pad. Exactly one of the two
  ids is non-zero. Bump `QUAD_MATERIAL_WGSL_SIZE` and its size test.
- Quad conversion registers a gradient mask into the `GradientBuffer` the
  same way `border_gradient` does (`style.rs:198–209`).
- Fragment: sample the mask texture unconditionally; evaluate the mask
  gradient through the existing gradient evaluator at the fragment's local
  uv; `select` between them by id; apply mode/invert; multiply into final
  alpha after `opacity`. Under a camera the uv is perspective-correct
  already, so the mask sticks to the tilted card for free.
- Shadow follows the masked alpha? No: the Masks plan's D5 says shadows
  follow the masked shape, but a shadow is an SDF of the *geometry*, and a
  gradient mask has no shape. Shadows ignore this mask; the shape mask
  keeps its own rule. State this in the doc comment.
- Goldens: gradient-masked image over a checkerboard (mask correctness is
  falsified with checkerboards, not theories — [[project_refractive_glass_status]]),
  luminance texture mask, inverted, and one masked quad under perspective.
- Also closes: `mask-mode: luminance` (audit `:115`), gradient text
  groundwork (audit `:132` — a masked quad *is* render-then-mask).

### Phase 3 — projected geometry helper + hit-testing

- `math/projection.rs`: `project_corners`, `Homography`, `aabb`. Pure,
  proptest that `Homography::from_unit_square(c).invert()` maps each corner
  back to its unit-square vertex, and that a point projected forward and
  inverted round-trips, for random rotations, translateZ, and camera
  distances that keep every `w > MIN_PERSPECTIVE_W`.
- `view_tree_hit_test.rs`: extend the per-view test. Today
  `planar_rotation` handles 2D rotation by inverse-rotating the point. The
  3D case replaces `bounds.contains` with the homography inverse when the
  view has a non-identity `rotation_3d` or non-zero `translate_z` *and* an
  inherited camera; the hit-test walk therefore has to carry the camera the
  way the render walks do (`TraversalPosition::child_camera`). Without a
  camera, 3D rotation projects orthographically, which is the same
  homography with `w ≡ 1`, so one code path covers both.
- The inverse's local coordinates feed `PointerEvent` local position, so
  drag/pan on a tilted card report where on the card the pointer is.
- An edge-on quad (`|det| < ε`) is unhittable — that is the truth, not a
  fallback.
- Tests at runtime shape ([[feedback_test_fidelity_over_feel]]): dispatch
  real pointer events through a tree with a camera and assert which card
  receives them, at points inside the projected outline but outside the
  layout rect and vice versa.

**What this enables beyond the gallery:** clicking the folded launcher
icons at their *drawn* position (today the Unity fold POC hit-tests wrong
by the foreshortening); hover on 3D carousels; card-flip UIs knowing which
face is under the pointer; correct local coordinates for gestures on any
transformed surface. It is also the missing half of `damage` (next phase).

### Phase 4 — projected damage

- Write the failing test first: a card tilted toward the viewer moves by
  one step; assert the damage region covers the *projected* union of old
  and new positions; render both frames through the damage path and diff
  against a full-redraw render.
- Emit-site damage bounds for a quad with camera or 3D rotation or
  translateZ become `aabb(project_corners(..))`, expanded by the existing
  margins. Flat quads keep the flat path (identical output, no cost).
- The scene cache's fragment bounds are the same numbers — verify with a
  test that a cached fragment under a camera reports projected bounds.

### Phase 5 — backface-visibility

- `Style::backface_visibility: BackfaceVisibility::{Visible, Hidden}`,
  default `Visible` (CSS default). `FLAG_BACKFACE_HIDDEN` on `InstanceStyle`.
- Vertex: `facing = sign((rot_matrix * vec3(0,0,1)).z)` as a flat
  interpolant. Fragment: `alpha *= select(1.0, step(0.0, facing), hidden)`.
- Goldens: a card at 80° and at 100° with hidden backface — the second is
  empty; the card-flip pair (front hidden past 90°, back the mirror) shows
  the intended use.
- Enables: card flips without the two faces bleeding through each other,
  which is the other CSS 3D idiom besides Cover Flow.

### Phase 6 — the gallery example + goldens

`examples/effects/cover_flow.rs`, `AppLoop` app per the runner rule.

- A row of N image cards under one camera (`perspective(1200)` or so,
  origin at the row's centre). Card `i` at signed distance `k` from the
  focus: `rotation_3d = rotate_y(±65°)` for `|k| ≥ 1`, `translate_z = −depth(|k|)`,
  x offset packed so side cards overlap, `z_index = −|k|`, `opacity`
  and `Filter::Blur` ramped for `|k| ≥ 3`. Each card: image quad + a
  sibling reflection quad (`rotate_x(180)` about the card's bottom edge via
  `transform_origin`, same `rotation_3d` composed, same `translate_z`,
  `Style::mask(Gradient(top opaque → transparent at ~40%))`, opacity 0.4).
  Composing "flip about X then tilt about Y" is one quaternion multiply;
  `Rotation3D::euler` covers it, and the reflection needs no preserve-3d
  because both quads are leaves.
- Focus is a `Signal<f32>` driven by a horizontal pan with a spring snap;
  card properties are `Computed` from it, so every card re-tilts as it
  passes through the centre. Caption below the row is flat text bound to
  the focused index.
- Keyboard left/right, and click-to-focus on a *tilted* card, which is the
  Phase 3 acceptance test in user form.
- Goldens in `tests/visual/cover_flow.rs`: focus at 0, mid-flick (focus
  2.5), and a Time Machine variant (rotation identity, translateZ only)
  asserted equal within 1 level to the scale-about-vanishing-point
  construction from §2.
- Verify with the MCP server: `list_elements`, one screenshot at rest, one
  after a click on a side card.

### Phase 7 — preserve-3d (accumulated transform cascade)

Scoped in D6. Own plan file when it starts; this plan records only the
contract it must meet:

- `View` rotated as a group ⇒ every descendant quad projects through the
  composed transform; text and foreign textures inside are documented as
  still flat until their pipelines carry the 3×4.
- `hash_traversal_context` gains the accumulated transform.
- The hit-test walk composes the same transform before the Phase 3
  homography.
- The gallery gains a variant where each card is a container (image +
  frame + label) rotated once, and its golden must match the single-quad
  variant to within AA.

---

## 5. Sequencing and dependencies

```
1 translateZ ──┐
2 mask ────────┼──► 6 gallery ──► 7 preserve-3d
3 hit-test ────┤        ▲
4 damage ──────┘        │
5 backface ─────────────┘  (5 is independent; gallery doesn't need it)
```

Phases 1, 2, 3, 5 are independent and can run on separate worktrees
(siblings in `<workspace>/`, per the worktree rule). 4 depends on 3's
helper. 6 needs 1–4. 7 is after 6 by decision, not dependency.

Rough sizes (lines touched, excluding tests): 1 ≈ 60 · 2 ≈ 250 · 3 ≈ 220 ·
4 ≈ 80 · 5 ≈ 50 · 6 ≈ 400 · 7 ≈ 600+.

---

## 6. Acceptance

- Cover Flow example matches the reference look: tilted side cards with
  correct across-face foreshortening (falsified by the §2 test, not by eye),
  reflections that fade on a dark floor **and** over a checkerboard, and a
  click on a side card's visible area focuses that card.
- `perspective_fold` hit-tests its folded icons at their drawn position.
- `CSS_VISUAL_PARITY_AUDIT.md` rows 114/115/121(part)/122 updated with
  honest states; row 114 corrected to say shape mask ✅, image/gradient
  mask ✅ only once Phase 2 ships.
- `cargo test --test wgsl_web_validation -- --ignored` green after every
  shader phase.
- Nothing in this plan adds a bind group, a vertex location, or a CPU-side
  perspective divide.

---

## 7. Open questions for the project lead

1. **Reflection as a primitive?** CSS has none (`-webkit-box-reflect` is
   non-standard); Core Animation has none. This plan builds it from two
   quads and a mask, which is the honest general answer. If reflections
   become common in lumina-ui, a `reflect(offset, gradient)` style sugar
   that emits the sibling is a lumina-ui concern, not a compositor one.
2. **Phase 7 timing.** Ship the gallery on 1–4 and let it argue for
   preserve-3d, or hold the gallery until cards can be containers? This
   plan says ship first; the single-quad card is a real construction, not a
   stub.
