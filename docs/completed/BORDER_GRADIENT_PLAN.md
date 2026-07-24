# Border Gradient Plan

**Status:** COMPLETE — committed to main in `ebd77d0` (2026-07-24); §8 records
the as-built deviations from this design.
**Authored:** 2026-07-24
**Worktree:** none — built directly on `main`.
**Golden-suite baseline (main @ `ebd77d0`):** 303 visual goldens, 3862 unit
tests, and `wgsl_web_validation` all pass. One known environmental failure
under the full `-- --ignored` run: `test_clipboard_text_roundtrip` (macOS
pasteboard contention under parallel tests — passes in isolation).

Shipped as scoped, with three deviations recorded in §8 (§4 dedup placement,
§5.6 helper shape, §7 example choice). All 8 integration points done; nothing
deferred.

Paint the border annulus from a gradient instead of a flat colour, so an
animated rainbow outline (`border-image: conic-gradient(...)` in CSS terms)
is a first-class style rather than a two-view nesting trick.

---

## 1. Where we are today

`Style::border(width, color)` sets four `Option<(f32, Color)>` edges. When all
four match, `uniform_border()` reports the pair and `Quad::to_material()` folds
it into `QuadMaterial::border_width` / `border_color`. Non-uniform borders are
decomposed into four flat rect quads (`per_edge_border_quads`) and never reach
the material.

`sdf.wgsl` composites the annulus at one place:

```wgsl
let border_alpha = shape_alpha - fill_cov;
let stroked = blend_over(fill_color, mat.border_color);   // sdf.wgsl:2203
let covered = premul(stroked) * border_alpha + premul(fill_color) * fill_cov;
```

The annulus is already an isolated, conserved coverage partition — the shape
work landed in `35f1064a`/`c616529`. Nothing about painting it from a gradient
disturbs that arithmetic; only `mat.border_color` changes into a sampled value.

Gradients are already bound in the same shader at `@group(1)`
(`var<storage, read> gradients`, sdf.wgsl:278) and evaluated by
`gradient_evaluate(grad, in.local_pos, in.size)`. Both inputs are in scope at
the border block. **No new binding, no new bind group, no new gradient maths.**

`material.wgsl` never reads `border_color` — its `border_*` identifiers are
adaptive-vibrancy edge feathering. Borders have exactly one render path.

---

## 2. Semantics

Match CSS `border-image`: the gradient spans the border box in the shape's own
local space and is clipped to the annulus. Combined with the existing conic
type, that is precisely the "rainbow running around the outline" look — a
conic gradient clipped to a ring reads as perimeter-parameterised without any
arc-length maths. Explicitly **not** in scope: true arc-length parameterisation
along the perimeter.

Compositing mirrors the fill: the gradient composites *over* `border_color`
rather than replacing it, exactly as the fill gradient composites over
`in.color`. An opaque gradient therefore wins outright (CSS behaviour), and a
translucent one tints a solid border. One rule, both surfaces.

### Public API

```rust
Style::new()
    .border_gradient(2.0, Gradient::conic()
        .stop(Color::srgb(1.0, 0.0, 0.0), 0.0)
        // ... up to 8 stops
        .build())
```

`border_gradient(width, gradient)` mirrors `border(width, color)`: it sets all
four edges to `(width, Color::TRANSPARENT)` and stores the definition. Width
lives in the same place it always did, so `uniform_border()`, per-edge
decomposition, and device-pixel border snapping all keep working unchanged.

**Uniform borders only.** With mismatched per-edge widths the gradient is
ignored (the four-flat-quads path has no annulus to sample). Document it;
CSS `border-image` is likewise all-or-nothing.

---

## 3. GPU layout

`QuadMaterial` opens with the Border row:

```rust
pub border_width: f32,
pub _pad0: [f32; 3],      //  ← 12 bytes of the Border row's own padding
pub border_color: [f32; 4],
```

Take one word of it:

```rust
pub border_width: f32,
pub border_gradient_id: u32,   // 0 = flat border_color only
pub _pad0: [f32; 2],
pub border_color: [f32; 4],
```

This is the Border section's own padding being spent on Border data — the
container's name already covers it. Size stays **528 bytes**, every subsequent
offset is untouched, and `offset_of!(QuadMaterial, backdrop_solid_fallback) ==
480` still holds. Mirror the same two fields in the `sdf.wgsl` `QuadMaterial`
struct, replacing `_pad0a`.

Shader change is five lines at sdf.wgsl:2203:

```wgsl
var border_paint = mat.border_color;
if mat.border_gradient_id > 0u {
    let bgrad = gradients[mat.border_gradient_id];
    border_paint = blend_over(border_paint, gradient_evaluate(bgrad, in.local_pos, in.size));
}
let stroked = blend_over(fill_color, border_paint);
```

The `if` guards no `textureSample`, so WGSL uniformity is unaffected. Run
`cargo test --test wgsl_web_validation -- --ignored` regardless.

---

## 4. Prerequisite: `GradientBuffer::add` must dedup

**This blocks the feature and is not optional.**

`GradientBuffer::add` unconditionally pushes (gradients.rs:823). `clear()`
exists but **has zero callers** in `src/`, `tests/`, or `examples/`. So every
`Style::inline_gradient` quad appends a fresh 256-byte entry on every single
frame, and because the fresh id lands in the material hash, `MaterialCache`
grows in lockstep at 528 bytes.

Measured directly (five conversions of one identical gradient quad through
`Quad::to_instance`):

```
gradient counts per frame: [2, 3, 4, 5, 6], material count: 6
```

~784 B per gradient quad per frame — ≈47 KB/s at 60 Hz for a *single* quad,
plus a capacity-doubling realloc that invalidates
`materials_gradients_bind_group` each time it trips.

An animated rainbow border is the worst possible case for this, and it would
double the rate by adding a second gradient per quad. Fix first:

- `GradientBuffer::add` keys a `HashMap<u64, u32>` on a content hash of the
  256-byte `GradientDefinition` (it is `Pod` — hash `bytemuck::bytes_of`),
  returning the existing id on a hit. Same shape as `MaterialCache::lookup`.
- Stable ids make material hashes stable, so the material cache stops growing
  too. One fix, both leaks.
- Test: convert the same styled quad N times, assert `gradients.len()` and
  `materials.len()` stay flat.

---

## 5. Integration points (each one is a way to ship this half-done)

1. **Visibility gates.** A view with *only* a border gradient has a
   transparent background and a transparent border colour, so
   `has_visible_border()` is false and the quad is culled outright at
   `view_tree_render.rs:505` and `view_tree_scene.rs:814`. Both conditions
   need `|| style.border_gradient.is_some()`. Miss either and the feature
   renders nothing in the ViewTree path while looking fine in raw-`Quad`
   tests.
2. **`Quad::has_effects()`** (quad.rs:484) must report the border gradient, or
   no material is registered.
3. **`Quad::to_instance()`** (quad.rs:619) resolves *one* inline gradient
   today. It needs a second resolution for the border definition, feeding
   `Material::border_gradient(id)`. Both ids must be injected into the
   `inline_material` branch as well as the auto-generated branch.
4. **`Material::content_hash`** (materials.rs:810) must hash
   `border_gradient_id`, else two materials differing only in border gradient
   collide and the second silently renders the first's colours.
5. **`Style::content_hash`** (style.rs:2897) — same reasoning for scene
   diffing.
6. **Opacity dimming.** `apply_opacity_to_borders` multiplies `c.a`; a
   transparent border colour stays transparent, so a per-quad fade would leave
   the gradient at full strength. Note the fill gradient has this same gap
   today — neither `gradient_start/end` nor `inline_gradient` is dimmed in the
   per-quad fallback path (fades that route through a `FadeLayer` are
   unaffected). Add one `apply_opacity_to_gradients` helper covering fill and
   border and call it beside the existing two; it closes the pre-existing fill
   bug in the same stroke.
7. **`Style::apply_override` brightness.** style.rs:2652 already walks
   `inline_gradient.stop_colors` to adjust brightness. Extract that loop into
   a helper and call it for the border definition too.
8. **Inspector.** `inspector.rs` carries `borders` and `gradient_enabled` in
   its snapshot; add the border gradient so the devtools tree doesn't lie.

Deliberately **out of scope for v1**: `StyleOverride::border_gradient`
(overrides carry `border_width`/`border_color` scalars; a boxed gradient there
needs its own interpolation story), per-edge gradient borders, and arc-length
perimeter parameterisation.

---

## 6. Tests

- **Layout/behaviour first**, per the validate-assumptions rule: a border
  gradient survives `Style` → `Material` → `QuadInstance` with a non-zero
  `border_gradient_id`; a border-gradient-only view is *not* culled by either
  visibility gate; dedup keeps buffer counts flat across frames.
- **Golden** (`tests/visual/border_gradient.rs`, baselines under
  `tests/golden/border_gradient/`):
  - conic rainbow, 3px, 16px radius — the headline case
  - linear two-stop border on a rounded rect
  - border gradient over a *filled* background (annulus/fill partition still
    sums to 1.0 — this is what would regress the coverage work)
  - translucent gradient over a solid `border_color` (compositing rule)
  - 1px border at 1× scale (device-pixel snapping interaction)
  - polygon shape with a border gradient (non-rounded-rect annulus)
- **WGSL:** `cargo test --test wgsl_web_validation -- --ignored`.
- Full `cargo test --features testing` plus `-- --ignored` goldens.

---

## 7. Example

Extend an existing shapes/materials example rather than adding a new one — an
animated conic rainbow border driven by a signal-advanced start angle, which
also exercises the dedup fix under per-frame gradient churn.

---

## 8. What shipped

Deviations from the scope above:

- **§4** — `clear()` gained a `lookup.clear()` rather than being wired to a
  per-frame reset. Interning made a per-frame clear unnecessary: ids are
  stable, so nothing accumulates. The measured result is now pinned by
  `repeated_gradient_conversion_interns_instead_of_growing` in
  `tests/headless.rs` (8 conversions, gradient and material counts flat).
- **§5.6** — `apply_opacity_to_gradients` scales the whole premultiplied stop
  (rgb *and* a), not alpha alone. Scaling alpha only would leave stops brighter
  than their alpha allows and fringe a fading view.
- **§7** — the example went to `shapes_demo` (row 8) rather than a materials
  example: it already takes a visible-time clock and builds `Style` per frame,
  so the spinning conic borders exercise per-frame gradient churn against the
  new interning for free. `material_gallery` registers its materials once at
  init and could not show the animated case without restructuring.

Six goldens under `tests/golden/border_gradient/`, three behavioural pixel
tests (hue variation around the ring, no bleed into the fill, silhouette
identical to a flat border of the same width), three `Style`-level tests, three
opacity-helper tests, and one gradient-hash test. `wgsl_web_validation` passes.

`Style::is_empty`-style elision was deliberately left alone: `Material::is_empty`
already returns false whenever `border_width > 0`, which is the only case where
a border gradient can render.

## 9. Effort

| Piece | Size |
|---|---|
| GradientBuffer dedup (§4) | ~30 lines + test |
| QuadMaterial field + WGSL struct + shader block | ~15 lines |
| Style field, builder, hash, override plumbing | ~60 lines |
| Material builder + content hash | ~15 lines |
| Quad resolution + visibility gates | ~30 lines |
| Opacity/brightness helpers (§5.6–5.7) | ~40 lines |
| Inspector | ~10 lines |
| Tests + goldens | 6 goldens + ~6 unit tests |

No new bind group, no struct growth, no new gradient maths, single render
path. The genuine work is §4 and the eight integration points — the shader
change itself is the smallest part.
