# A `NodeTransform`'s opacity does not fade a raster image

**Status:** Fixed 2026-09-15 on the `quad-opacity` branch, as the
recommendation at the end of this document lays out: opacity is a per-instance
field (`QuadInstance::opacity` → `InstanceStyle` → `@location(14)`) that the
SDF shader multiplies into the final alpha at each exit of `shade_quad`, and
every fold on the CPU side lands on `Style::opacity` instead of a colour alpha.
The four per-component dimming helpers are gone. The flattened arm had a
second defect the goldens exposed: the fade-layer and transformed-tree texture
pass bound the dummy texture for every quad, so a raster image inside it
rendered as its bare fill; that pass now takes the `TextureManager` and draws
texture batches like the main pass. `Style::opacity`, `subtree_opacity` and
`NodeTransform` opacity now fade an image the same on both scene arms;
`tests/visual/raster_image.rs` holds the goldens.

The image viewer still showed the full-size photograph under the flying hero
after that fix, for a third reason this write-up never reached: the morph's
suppression *was* an opacity-0 `NodeTransform` on the destination's key, and
the viewer's pan driver rewrites that key's transform on every frame it
disagrees with — so the second frame of every flight un-hid the destination.
A morph now hides a key through `ViewTree::morph_hidden`, which the walks
compose over the app's transform via `render_node_transform`; the app's slot
is never touched, and `image_viewer_hero.rs` in lumina-ui holds the frame
that used to reveal it.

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

---

## Recommendation (2026-09-15, taken)

**Take Option 2, alone. No stopgap.** With three corrections to the text
above, verified against the code at `aec25b38`.

### What the code says that the write-up does not

1. **The unclipped arm fades, but loses the image.** A keyed subtree with no
   clip anywhere in it takes `FadeLayer` — rendered to a texture at full
   alpha, blitted at the fade — and the blit's opacity is right. But the
   layer pass (`render_quads_and_text_to_texture`) bound the dummy texture
   for every quad, so a raster image flattened to its bare fill: a white box
   at half opacity reads exactly like a faded white disc at the disc's pixel,
   which is how a single-pixel probe first called this arm correct. The
   channels golden shows the difference. That is what "the two arms fail
   differently" meant: one arm fades nothing, the other fades a blank.

2. **`Style::opacity` and `subtree_opacity` are broken the same way, on
   both arms.** `Quad::to_instance` folds `style.opacity` into `color.a`
   (`quad.rs:760`, `:921`), and the scene walks fold `subtree_opacity`
   into the same `opacity_mult` cascade (`view_tree_scene.rs:789`). Measured
   byte-identical at 0.5, clipped and unclipped. So `.opacity(0.5)`, a
   `disabled_style(StyleOverride::new().opacity(0.5))`, and a
   `.subtree_opacity()` cross-fade all leave a photograph solid. The doc for
   `Style::opacity` even says so: "applied to the background color's alpha
   channel". The `NodeTransform` case is the loudest caller of a defect that
   sits under every opacity API the engine has.

3. **The uniform-stride risk does not apply.** `InstanceStyle` and
   `QuadMaterial` are both `var<storage, read>` with `repr(C)` layouts and
   size pins (`style_buffer.rs:401`, `QUAD_MATERIAL_WGSL_SIZE`). The
   lavapipe-vs-NVIDIA divergence is a uniform-buffer stride issue.

### Why Option 2

Option 1 restores an invariant that is not the invariant. "Full invisibility
is path-independent" is the flat path's comment; the real invariant is that
opacity is opacity whatever paints the pixel, and Option 1 fixes one value on
one channel on one path while `Style::opacity` stays documented-broken. It
is five lines that would make this report close and the next three open.

The whole engine already agrees on the scalar: every path folds ancestors,
transitions, node transforms and style overrides into one `opacity_mult` per
quad and then spends it in the wrong place — on the background alpha, which
the texture mix discards. Option 2 changes only where the scalar lands. It
is not new machinery; it is the field the fold was written as though it had.

### The shape of the fix

- **Where it lives: per instance, not in the material.** The write-up says
  "material"; that is the wrong container. `QuadMaterial` is content-hashed
  and shared (`texture_blend` is in the hash at `materials.rs:866`), and the
  `MaterialCache` never clears on the plain path — an animated opacity there
  mints a new material every frame. Opacity varies per quad per frame like
  `color` and `exposure`, and `exposure` is the exact precedent: a
  per-instance scalar in `InstanceStyle`, passed through `VertexOutput`, and
  applied at the fragment's exits. `opacity` goes beside it: a new 16-byte
  row in `InstanceStyle` (112 → 128 bytes, storage buffer only; the 52-byte
  vertex instance is untouched), `QuadInstance::opacity`, and
  `@location(14)` — 0–13 are in use, the inter-stage limit is 16. Not the
  spare lane in the perspective or outline rows.

- **Shader:** `result.a *= in.opacity` at the three exits of `fs_main` —
  outline band (`:2085`), elided interior (`:2176`), full path (`:2465`) —
  next to the exposure multiply already there. Output is straight alpha
  (`ALPHA_BLENDING`; `blend_over` returns non-premultiplied), so scaling
  alpha is the group operation for the quad. `fs_stencil_write` and
  `fs_mask_write` are untouched: an element at opacity 0 still clips its
  children, as in CSS.

- **CPU side collapses rather than grows.** `to_instance` emits
  `style.opacity` instead of folding it into `color.a`; the fold sites
  (`view_tree_scene.rs:839–843`, `view_tree_render.rs:660–664`,
  `LayerTransform::apply_quad`'s alpha half, `shared_element::container_quad`)
  become `style.opacity *= opacity_mult`; `apply_opacity_to_borders`,
  `apply_opacity_to_shadows`, `apply_opacity_to_gradients` and the alpha half
  of `apply_transform_to_outline` are deleted. Per-edge border quads carry
  the opacity like the fill does. Text stays `color[3] *= opacity` — a
  single colour, already right. The template branch is untouched; it
  multiplies the texture's alpha into the fill, and the new multiply applies
  after it, once. Net lines: negative.

- **The flat path's cull at zero stays**, reclassified: it is a
  skip-the-subtree optimisation, not the thing that makes zero correct, and
  its comment should say so. Nothing is added on the clipped path.

### What it costs

- **Goldens may move, deliberately.** Today's fade premultiplies each
  in-shader layer separately; the fix multiplies the composite. Wherever a
  faded quad composites more than one thing in-shader — a gradient over its
  background, an inset shadow, a bevel or specular — the pixels can shift by a
  few levels toward CSS group-opacity semantics. As built: none of lumina's
  345 visual goldens moved, so the existing fades composite nothing that the
  order distinguishes; lumina-ui's `shared_transition_*` goldens are checked
  against the branch before merge.
- One inter-stage location (14 of 16), 16 bytes per instance in the style
  buffer, and the `InstanceStyle` / `QuadInstance` size pins and
  `from_quad` updated together.
- `cargo test --test wgsl_web_validation -- --ignored` before it merges; the
  shader changes at three exit points.
- The `Style::opacity` and `StyleOverride::opacity` docs stop saying
  "background alpha" and say what the field now is.
- Golden coverage that does not exist today: an image under each opacity
  channel (`Style::opacity`, `subtree_opacity`, `NodeTransform` clipped and
  unclipped), plus a template icon, so the four channels cannot diverge
  again silently.

### The three questions, settled

1. Option 2, with no Option 1 first. The stopgap fixes the caller that filed
   the bug and leaves the documented API broken; it is the near-miss the
   Against list warned about.
2. A new row in `InstanceStyle` and a new `VertexOutput` location; no stride
   concern, no spare-lane reuse, and not the material.
3. The flat cull stays as an optimisation with an honest comment.
