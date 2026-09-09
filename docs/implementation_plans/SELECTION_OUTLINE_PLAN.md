# Selection Outline — Outline Follows the Element's Shape

**Status:** Proposed 2026-09-08. Engine (sequencing 1–3) landed 2026-09-09 on lumina branch `selection-outline`; lumina-ui consumers (step 4) on lumina-ui branch `selection-outline`. Item 2.5 of lumina-ui's `docs/implementation_plans/ERGONOMICS_BURNDOWN_PLAN.md`.
**Repos touched:** `lumina` (the primitive), `lumina-ui` (three consumers become readers).
**Size:** M. One shader band, one new instance flag, one emission helper replacing three; a handful of tests.

## Summary

`Style::outline(width, color)` and `outline_offset` exist, on `Style` and on
`StyleOverride`, and every lumina-ui focus ring except one already uses them. The
engine paints the outline as a second quad: an axis-aligned rounded rectangle, the
element's bounds grown by `offset + width / 2`, with the outline colour as a border
(`src/layout/view_tree_scene.rs:887`, and twice more in
`src/layout/view_tree_render.rs:631` and `:676`).

That quad knows nothing about the element except its corner radii. It drops:

| Element property | Outline quad | Result |
|---|---|---|
| `Style::shape` (ellipse, polygon, line) | always `RoundedRect` | a rounded box around a circle |
| `rotation`, `rotation_3d`, `transform_origin`, `scale_3d`, `skew` | identity | an upright box around a rotated element |
| `Material::corner_smoothing` (squircle) | none | ring curvature disagrees with the face |
| `Material::distortion`, `skew` | none | ring is a clean rect around a wobbly edge |
| an element's own `Overflow` | n/a | fine: an outline is clipped only by ancestors, as in CSS |

The one consumer that needs all of those at once is the glass workshop's canvas
(lumina-ui `src/example_scenes/glass_workshop/canvas.rs:276`): a rotated, possibly
elliptical, squircle-smoothed lens carrying an inline `Material`. It cannot use the
outline, so it writes the focus ring into `Material::border`, which is the lens's own
border channel. The user's border disappears while the lens is selected, and the
inspector carries a helper line explaining that.

This plan makes the outline a band on the element's **own SDF**, so it follows every
shape and transform the element has, for free and forever. The API does not change.

## Why not fix the quad's geometry instead

The alternative is to keep the separate quad and copy the element's geometry onto it
(shape, rotation, pivot, corner smoothing, skew) with the bounds grown as today.

```text
outline_quad = Quad {
    position: [x - k, y - k], size: [w + 2k, h + 2k],      // k = offset + width/2
    style: Style::new()
        .shape(element.shape)
        .rotate(element.rotation) .rotation_3d(..) .scale_3d(..) .skew(..)
        .transform_origin(rescaled so the world pivot is unchanged)   // origin is normalized over size
        .corner_radii(element.radii + k)
        .with_material(Material::new().corner_smoothing(element.material.corner_smoothing)
                                      .skew(..).distortion(..))
        .border(width, color)
}
```

It fails on the geometry it is trying to preserve. Growing a shape's bounding box is
not growing the shape: the parallel curve of an ellipse is not an ellipse, a star
polygon scaled up has thinner points than sides, a `Line` grown by its box is
nonsense. The pivot needs re-normalising every time. The material fields that shape
the SDF must be enumerated by hand and will drift as materials gain fields. And the
element's material may be a pre-registered `material_id` the tree cannot read at scene
time, so corner smoothing is unavailable exactly when a glass lens needs it. This is
the "work around every callsite" shape the burndown plan rules out; the SDF already
has the correct answer to "the set of points at distance `d` outside this shape".

## Design

### The band

The fragment shader already computes a `ShapeProbe` whose `dist` is the signed
distance to the element's shape, in the element's local, skewed, rotated space, with
corner smoothing, polygon data and distortion applied
(`src/backend/shaders/sdf.wgsl:1964`). `shape_coverage(probe, inset)` returns the
pixel coverage of the shape shrunk by `inset`; the border annulus is
`shape_coverage(probe, 0) - shape_coverage(probe, border_width)`.

The outline is the same subtraction with negative insets:

```wgsl
// Outline band: the shape grown by `offset + width`, minus the shape grown by
// `offset`. Negative insets grow; the SDF makes the offset curve exact for
// every shape type, transform and corner smoothing the element has.
let outer = shape_coverage(probe, -(style.outline_offset + ow));
let inner = shape_coverage(probe, -style.outline_offset);
let band  = max(outer - inner, 0.0);
```

`ow` is the outline width quantised to whole device pixels the way `bw` is for the
border (`sdf.wgsl:2016`), so a 2 px ring is 2 device pixels everywhere and never a
washed-out 1.5.

### Where the band lives: a second instance of the same quad

The outline must paint **above later siblings**. CSS paints outlines after all the
content of the stacking context; lumina approximates that today with `z + 0.001`, and
consumers depend on it (a focused list row's ring crosses into the next row and must
show). So the band cannot be painted inside the element's own draw at the element's
z.

The outline is therefore emitted as a **clone of the element's quad** at `z + 0.001`
with one flag set: `FLAG_OUTLINE_ONLY`. Same position, same size, same `Style`, same
material (inline or by id), same shape, same transform, same clip, alpha mask,
filter and scroll key. The fragment shader, seeing the flag, paints the band and
nothing else. The vertex shader grows the clone's geometry by `offset + width` the
way it already grows every quad by its farthest shadow (`sdf.wgsl:412`).

Because the clone *is* the element's quad, shape parity is by construction: there is
no list of fields to copy and nothing to drift. A pre-registered `material_id` needs
no cloning through the cache. The material cache sees the same material and returns
the same id, so no material is added.

```text
fn outline_clone(element: &Quad, style: &Style, opacity_mult) -> Option<Quad> {
    if style.outline_width <= 0 || style.outline_color.a <= 0 { return None }
    let mut q = element.clone();
    q.position[2] += 0.001;                       // above later siblings, as today
    q.style.outline_color.a *= opacity_mult;      // the element's own fold applies to its colours
    q.style.outline_only = true;                  // → FLAG_OUTLINE_ONLY in to_instance()
    Some(q)
}
```

The three generators (`view_tree_scene.rs:887`, `view_tree_render.rs:631`, `:676`)
become calls to this one helper, next to where the main quad is pushed. The scene path
currently pushes the outline *before* the main quad and the main quad only when it has
something to paint; the helper runs after the main quad is built and is independent of
whether the main quad was pushed (an outline on an invisible element is legal in CSS
and useful for hit-area debugging).

### Instance plumbing

The outline fields ride the per-style storage entry, not the material. `InstanceStyle`
(`src/backend/buffers.rs:1362`, mirrored at `sdf.wgsl:146`) is 80 bytes of 16-byte
rows; the outline adds two rows:

```text
// === Outline (32 bytes) ===
outline_color:  [f32; 4],
outline_width:  f32,
outline_offset: f32,
_pad_outline:   [f32; 2],
```

`Quad::to_instance` copies `style.outline_*` across (`src/api/quad.rs:640` region) and
sets the flag. Bits 0–7, 8, 9–10 and 16–23 of `flags` are taken
(`buffers.rs:733`–`752`); `FLAG_OUTLINE_ONLY = 1 << 11`.

The fragment stage has no style binding: the vertex stage reads `styles[style_id]`
(`sdf.wgsl:404`) and forwards what the fragment needs as varyings. The outline adds two
flat locations to `VertexOutput`, `@location(12) outline_color: vec4` and
`@location(13) outline_params: vec4` (width, offset, flag, unused); locations 0–11 are
in use and the limit is 16.

The marker that turns a clone into an outline is a `Style` field, `outline_only`,
false by default and set only by the emission helper. `Quad` is built by struct
literal in about forty-five places across the tree and compositor and gains no field.

The material is the element's material, so its `has_displacement()` and the style's
`backdrop` would mark the clone `FLAG_NEEDS_BACKDROP` and `regions_from_quads`
(`src/compositor/backdrop.rs:392`) would register a **second blur region** for every
selected glass lens. `to_instance` must not set `FLAG_NEEDS_BACKDROP` on an
outline-only instance, and the clone stays in the background layer regardless of the
element's layer; the band is opaque paint over whatever is beneath and needs no
backdrop of its own. A unit test pins that a selected glass quad produces exactly one
region.

### Fragment shader

Early in `fs_main`'s shading path, after the probe is built and before shadows:

```wgsl
if (in.outline_params.z != 0.0) {
    let ow = quantise(in.outline_params.x);
    let offset = in.outline_params.y;
    let band = max(shape_coverage(probe, -(offset + ow))
                 - shape_coverage(probe, -offset), 0.0);
    var c = in.outline_color;
    c.a *= band;
    return c;                    // no shadow, fill, bevel, border, specular, displacement
}
```

The material's `stroke_pattern` (dash/gap) applies to the border today; the outline
band can take the same `apply_dash_pattern` for a marching-ants selection later. Not
in this plan: nothing in lumina-ui asks for it yet.

### Vertex shader

`shadow_expand` becomes `max(shadow_expand, outline_expand)` where `outline_expand =
outline_offset + outline_width` when the flag is set, else 0. `local_pos` is already
computed over the expanded size with `size` kept at the quad size, so the SDF is
evaluated on the true shape and the band falls outside it, exactly as shadows do.

### Clip

The clone inherits the element's ancestor clip (`current_clip`, the clip shapes, the
alpha mask), so an outline is clipped by an `Overflow::Hidden` ancestor and never by
the element itself: CSS behaviour, and unchanged from today.

## Consequences

**Behaviour that changes.** The ring now hugs the element's real silhouette. On an
upright rounded rectangle with no material the band is the same set of pixels the
grown quad produced (a rounded rect offset by `k` is a rounded rect with radii `+k`);
anti-aliased edges may differ by a pixel where the old quad's border was quantised
independently of the shape. Every lumina-ui focus-ring golden is expected to show
sub-pixel edge diffs at most; a scene that changes by more is a bug in the new path.

**Behaviour that goes away.** Nothing consumer-visible. Internally, the four unit
tests that assert the outline quad is *larger* than the element and *has a border*
(`view_tree_tests.rs:963`, `:1053`; `view_tree_render.rs:2119`, `:2202`) are
rewritten to assert the clone is the element's size with the flag set.

**Doc fix in passing.** `Style::outline_offset`'s rustdoc says the default is 2.0;
the struct default is 0.0 (`style.rs:659`). The doc is wrong.

## lumina-ui

Three call sites stop working around the engine:

1. **Glass workshop canvas.** `lens_view` sets `Style::outline(2.0, ring)` on the
   lens's own style and passes the lens material through untouched; `shape_style`
   loses its `selected` parameter and the `.border(2.0, ..)` branch; `solid()` stays
   (the ring should be opaque). The inspector's `border_note` label and the doc
   comment above `shape_styling_group` go. A lens keeps its own thin glass border while
   selected, and the ring follows the rotated ellipse.
2. **`Button::build_focus_ring`** (`src/widgets/button.rs:769`). The programmatic
   `.focused(true)` path builds an absolutely positioned child view with a border to
   draw a ring. The `Ring` arm becomes `style.outline(width, color).outline_offset(o)`
   on the button's own style; the `Underline` arm keeps its child (an underline is not
   an outline). One fewer view in every focused button.
3. **Goldens.** `glass_workshop_default` gains a selected-lens sibling scene so the
   ring-over-glass case is pinned in the consumer harness.

## Tests

**lumina, unit.**
- `outline_clone` carries shape, rotation, transform origin, material id / inline
  material and clip of the element; size equals the element's; z is `+0.001`.
- An outline-only instance never carries `FLAG_NEEDS_BACKDROP`; a selected glass quad
  yields one region from `regions_from_quads`.
- Zero width or transparent colour emits no clone (existing tests, kept).

**lumina, visual** (`tests/visual/interactive_states.rs` gains cases).
- Upright rounded rect with outline: within AA of the current baseline.
- Rotated ellipse with a 3 px outline at 2 px offset: the band is a uniform-width
  ring, measured by sampling the four semi-axes' band widths.
- Squircle material with outline: band curvature matches the face (sample the
  diagonal).
- Glass lens (`glass_regular` preset) with outline: the lens border pixels equal the
  unselected render; only the band differs.
- Outline crossing into a later sibling: the band pixels win.

**lumina-ui.** Golden sweep; the workshop selected-lens scene; button focus goldens
unchanged within AA.

## Sequencing

1. `InstanceStyle` fields, flag, `to_instance` copy and backdrop exclusion, with the
   unit tests. No shader change yet; the flag is inert.
2. Shader: vertex expansion and the fragment band. Visual tests.
3. Emission helper replaces the three generators; rewrite the four unit tests. Golden
   sweep in lumina, then lumina-ui.
4. lumina-ui consumers (canvas, inspector note, button ring), the new workshop golden,
   and the burndown plan's 2.5 marked done. The gotcha line "Focus ring rides
   `Material::border`" leaves the memory in the same session.

## Not in this plan

- **Dashed outlines** (marching ants): the band composes with `apply_dash_pattern`
  when a consumer needs it.
- **Outlines on text runs**: `TextOutline` is a glyph stroke, a different thing.
- **A CSS-exact paint order** (all outlines of a stacking context after all its
  content): `z + 0.001` is the existing approximation and no consumer has hit its
  limit.
