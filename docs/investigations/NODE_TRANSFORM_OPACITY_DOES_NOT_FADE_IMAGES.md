# A `NodeTransform`'s opacity does not fade a raster image

**Scope:** `src/layout/layer_transform.rs`, `src/layout/view_tree_scene.rs`,
`src/backend/shaders/sdf.wgsl`.

**Decision wanted:** which of the two fixes below to take.

**Related:** `SHARED_ELEMENT_DESTINATION_AFTER_REMOUNT.md` — the same flight's
other suspect, which turned out to be sound; it records the frame-order
invariant that keeps it so.

---

## What happens

Opening a photograph in lumina-ui's image viewer arms a shared-element morph
from the library tile to the detail image. `resolve_shared_pending` suppresses
the live destination by writing an opacity-0 `NodeTransform` on its key
(`shared_element.rs:1097`, applied at `:1391`), so only the flying hero should
be visible. The full-size photograph is painted anyway, at full strength,
underneath the hero for the whole flight.

The morph is not involved. Take the detail pane on its own, write the same
transform its suppression writes, and render:

| node transform on `detail-image` | rendered frame |
|---|---|
| `opacity: 1.0` | photograph |
| `opacity: 0.5` | **byte-identical** to 1.0 |
| `opacity: 0.0` | **byte-identical** to 1.0 |
| `offset: (-120, 0)`, `opacity: 1.0` | photograph, moved 120px |
| `offset: (-120, 0)`, `opacity: 0.0` | **byte-identical** to moved |

The offset arm of the substrate reaches the image (794k bytes of the frame
change). The opacity arm changes nothing at all, at any value.

## Why

A fade on the clipped path is a colour multiply. `capture_fade_subtree`
(`view_tree_scene.rs:377`, entered from `:548`) flattens the subtree into a
`FadeLayer` when it can; a subtree that carries a clip — the detail pane sets
`Overflow::Hidden`, so every child does — is not flattenable and takes the
per-quad fallback at `:450`, which calls `LayerTransform::apply_quad`. That
multiplies the quad's background alpha, its border colours, and its shadows
(`layer_transform.rs:113`).

A raster image's visibility is not in any of those. It is in the texture, and
the fragment shader replaces the fill colour with the texture sample
(`sdf.wgsl:2093`):

```wgsl
if mat.texture_id > 0u {
    if mat.texture_is_template != 0u {
        fill_color = vec4<f32>(fill_color.rgb, fill_color.a * tex_color.a * tex_inside);
    } else {
        fill_color = mix(fill_color, tex_color, mat.texture_blend * tex_inside);
    }
}
```

With `texture_blend` at 1.0 — every non-template image — the result is
`tex_color` exactly. The faded background alpha is mixed out. There is no
per-quad opacity in the material for the fade to land on instead.

Template textures are the exception: that branch multiplies `fill_color.a`, so
a tinted icon *does* fade. Only real images do not.

The flat quad path does not show the bug, because it culls an opacity-0 node
outright (`view_tree_render.rs:592`) rather than fading it — its comment claims
"full invisibility is path-independent", which is the invariant this breaks.

## Blast radius

Anything that fades a subtree containing an image renders the image at full
opacity: a presence exit ghost holding a photograph, a group fade over a card
with a thumbnail, a `subtree_opacity` cross-fade, and the shared-element
suppression above. The failure is silent — no warning, no visual clue that the
fade was requested.

No consumer-side fix exists. The app cannot drop the image from the tree for
the duration of the flight without the destination losing the content the morph
cross-fades into, and hiding it by any other means is the same request through
a different door.

## Reproducing it

`tests/golden` in lumina-ui reproduces it in ten lines, and so does a bare
engine tree: a view with `.raster_image(bytes)` inside an `Overflow::Hidden`
parent, `set_node_transform_by_key(key, NodeTransform { opacity: 0.0, .. })`,
render, and compare against the same tree at opacity 1.0. The frames are
byte-identical. Dropping the `Overflow::Hidden` takes the flattenable branch
instead — worth running both, since the two arms fail differently.

---

## Option 1 — cull invisible subtrees on the clipped path

Mirror the flat path: in the clipped scene walk, a node whose `NodeTransform`
opacity is 0 emits nothing.

**For**

- Small, local, and provable: one early return, the same shape as
  `view_tree_render.rs:592`.
- Restores the invariant that path already claims — full invisibility becomes
  path-independent in fact, not just in the comment.
- Fixes every "hide it completely" caller at once: shared-element suppression,
  presence at t=0, anything that parks a subtree at zero.
- No shader, no material layout, so no uniform-alignment exposure and no CI
  parity risk.

**Against**

- Leaves the general defect standing. A hero cross-fade, an exit ghost, a group
  fade at 0.3 — every partial fade over an image still renders it solid.
- Makes zero a special case, which is how a near-miss fix hides the real one:
  the next report will be "my photo doesn't fade out", and the diagnosis will
  start over.
- The suppression is only the loudest caller, not the only one; fixing the
  loudest caller leaves the quiet ones to be found by eye.

## Option 2 — give a quad a real opacity, applied after the texture mix

Add a per-quad opacity to the material, apply it to `fill_color.a` after the
texture and gradient composite, and have `LayerTransform::apply_quad` scale it
instead of relying on the background alpha alone.

**For**

- Fixes the class. Images fade like every other kind of content, so group
  opacity, presence ghosts, cross-fades, and the morph's own content blending
  are all correct together.
- Closes the divergence between the two scene paths at the source: one culls at
  zero and the other premultiplies colours, and neither is wrong once a quad
  can actually carry an alpha.
- It is the field the premultiply fallback was written as though it had —
  `apply_quad` already fades background, borders, and shadows, and stops at the
  one thing that needed it.

**Against**

- Touches the style/material buffer layout and the shader, which is where the
  lavapipe-vs-NVIDIA uniform stride divergence lives; it needs the golden CI
  parity run, not just local goldens.
- Wider than the reported bug, and every existing golden with a textured quad
  is a chance to get the default wrong (the neutral value must be exactly 1.0
  through the whole path).
- The template branch already multiplies `fill_color.a`, so it must not
  double-apply — the two branches need deciding together rather than one being
  patched.

---

## What a recommendation should settle

1. Which option, and whether Option 1 is worth taking *first* as a stopgap if
   Option 2 is the answer — or whether a stopgap is exactly what makes the
   real fix never happen.
2. For Option 2: where the opacity lives (material field, or folded into an
   existing vec4's spare lane) and what it does to the uniform stride.
3. Whether the flat path's cull should stay once quads can fade, or become
   redundant.
