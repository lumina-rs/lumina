# Group Opacity Under Clipped Ancestors Plan

> **Status:** PROPOSED (2026-09-26).
>
> **Problem:** a fading subtree flattens to a texture and fades as one surface
> only when no ancestor clips it. Every lumina-ui app root sits inside a
> window-sized scroll viewport, so in a real app no fade ever flattens: every
> presence enter and exit takes the per-quad premultiply fallback, the
> approximation the presence plan kept for when the target pool runs out.
>
> **Solution:** carry a subtree's ancestor rectangle clip onto its
> `FadeLayer` and apply it when the flattened texture is composited, the way
> the layer-filter arm already applies an inherited clip to its composite.

---

## The decision this restores

`docs/completed/PER_VIEW_PRESENCE_AND_LAYOUT_ANIMATION_PLAN.md` resolved the
fade semantic as **group opacity via RTT by default**, with per-quad
premultiply only past the `ViewTreeTargetPool` budget (Open decision 6). Its
as-built note narrows that: "Clipped contexts and clip/mask/scroll-carrying
content always premultiply — a clip can't ride a blit." For a sharp rectangle
the premise does not hold — a composite pass can clip to a rectangle, and the
filter arm does (below). The narrowing was harmless in lumina's own tests,
which have no clipping root, and total in applications.

## Current state

### Why every app fade premultiplies

- lumina-ui's `AppBuilder` defaults to `scrollable: true`, and
  `wrap_in_scroll_container` (`lumina-ui/src/app.rs`) puts the app root inside
  `app-scroll-viewport`, an `Overflow::Scroll` view filling the window. Every
  view in the app inherits its clip.
- `capture_fade_subtree` (`src/layout/view_tree_scene.rs:376`) flattens only if
  `ctx.clip`, `ctx.clip_shapes` and `ctx.alpha_mask` are empty **and** every
  captured quad carries no clip and every captured text run has no
  `clip_bounds` (`:417`). Under the viewport, each captured quad carries the
  viewport's rect, and so does each text run: a text run's `clip_bounds` is the
  ancestor clip whenever one exists (`:1016`).
- Exit ghosts apply the same rule to their frozen primitives
  (`view_tree_scene.rs:121–123`), so exits premultiply too.
- Overlay trees (toasts, menus, popovers) are not under the viewport and do
  flatten, unless their text carries a local truncation clip (the presence
  plan's named follow-up, still open).

Observed in the running `image_viewer` example (lumina-ui) with a probe in
`Renderer::animated_clipped_view_tree`: the info panel's enter produced **zero**
fade layers on every frame; its quads carried clip `[0, 0, 1100, 760]`, the
window.

### What it costs on screen

The info panel at opacity 0.5, rendered both ways (headless, same GPU), panel
region only:

| Panel content | Pixels differing by > 2 levels | Max | Mean |
|---|---|---|---|
| Caption only (library, nothing selected) | 1,139 | 8 | 7.0 |
| A photograph's details | 2,844 | 19 | 6.1 |

The panel's surface shows through under its text, so the text reads heavier
mid-fade. That is the mild case — opaque content on an opaque surface. The gap
widens wherever translucent children overlap (glass materials, hover and
selection fills, badges), which is the case group opacity was chosen for.

### The precedent: the layer-filter arm

A filtered subtree renders unclipped into a layer and gets its inherited
ancestor clip at the composite — "filter first, ancestor clip second"
(`src/compositor/compositor.rs:4351`, `:8100`). It composites through
`PremultCompositePipeline` (`src/backend/pipelines/blit.rs`,
`PremultCompositeParams` at `:159`): a premultiplied source blended with
`PREMULTIPLIED_ALPHA_BLENDING`, a sharp clip as `scissor_rect` (clamped by
`clamp_scissor_rect`), a rounded alpha-mask clip as `clip_rect` +
`clip_corner_radii`.

Fade composites instead go through `BlitPipeline::encode_positioned`
(`draw_fade_composites`, `compositor.rs:10563`) with `source_premultiplied:
true`, which un-premultiplies in `fs_copy` and re-blends straight — a divide by
alpha that loses precision at the faint AA edges a fade spends most of its time
on — and takes no clip at all.

### Two clip roundings that disagree

The quad shader keeps a fragment when its pixel centre lies inside the
physical clip rect (`sdf.wgsl:2021`: `frag.x < cr.x || frag.x >= cr.x + cr.z`
discards). The filter arm's scissor truncates the origin and ceils the size
(`compositor.rs` pass 3: `(x * scale) as u32`, `(w * scale).ceil() as u32`).
At a fractional clip edge the two differ by a pixel: a clip at x = 0.7 keeps
pixel 0 under the scissor and drops it in the shader. The pixel-centre rule is
`first = ceil(edge − 0.5)`, `end = ceil(edge + extent − 0.5)` per axis.

## Design

### 1. Flatten when the subtree's clip is uniform

A subtree can flatten when everything in it is clipped by exactly the
ancestor's clip and nothing else — then the clip is a property of the whole
layer, not of its content:

- every captured quad's `clip` equals `ctx.clip`, its `clip_shapes` and
  `alpha_mask` are empty, and it has no filter or scroll key;
- every captured text run's `clip_bounds` equals `ctx.clip` and it has no
  scroll key;
- `ctx.clip_shapes` and `ctx.alpha_mask` are empty (rounded and stencil clips
  stay on the fallback — see Out of scope).

`FadeLayer` gains `clip: Option<[f32; 4]>` (logical pixels, the same space as
`ClippedQuadGroup::clip_rect`), set to `ctx.clip`. The layer's quads and text
are stored unclipped: the texture holds the whole subtree and the clip applies
once, at the composite. `FadeLayer::from_content` takes the clip as a
parameter.

Exit ghosts take the same rule over their frozen primitives: flatten when every
frozen quad's clip and text clip agree and carry no shapes or mask; the shared
clip becomes the layer's.

### 2. Composite fade layers like filtered layers

`FadeComposite` carries the layer's clip. `draw_fade_composites` composites
through `PremultCompositePipeline` with `opacity` = the group fade and
`scissor_rect` = the clip in physical pixels, replacing `encode_positioned`.
The RTT is already premultiplied (it renders over a transparent clear), so the
premultiplied composite is the exact operator and the un-premultiply round
trip goes away.

Verify before switching: that `PremultCompositeParams::opacity` scales all four
channels (the premultiplied fade), and that the existing group-opacity pixel
tests in `tests/features/presence.rs` still hold within their 0.015 budget.

### 3. One pixel-centre scissor helper

A helper beside `clamp_scissor_rect` converts a logical clip rect to a
physical scissor with the pixel-centre rule above. The fade composite and the
filter arm's pass 3 both use it, so a clip cuts the same pixels whether its
content was drawn directly, filtered, or flattened for a fade.

### 4. Every path that handles a `FadeLayer` keeps the clip

- **Pool-exhausted fallback** (`prepare_fade_composites`, `compositor.rs:10476`):
  the premultiplied groups it pushes back carry `clip_rect: layer.clip`
  instead of `None`, and the text it re-queues gets `clip_bounds = layer.clip`.
  Without this, a layer that falls back would paint outside its clip.
- **Overlay layers** (`Renderer`, `renderer.rs:3740`; headless,
  `headless.rs:1484`): the overlay's `LayerTransform` moves the layer's content;
  it moves the clip with it, as `apply_text` already does for text
  `clip_bounds`.
- **Headless** composites through the same compositor calls, so it follows.

### 5. Documentation

Update the presence plan's as-built note in `docs/completed/` to state the
narrowed rule (rectangle clips ride the composite; rounded, stencil and inner
clips premultiply), and the plan's closing follow-up list.

## Tests

GPU tests (`tests/features/presence.rs`, `#[ignore = "requires GPU backend"]`):

- **Group semantics under a clipping root** — the overlapping-translucency
  scene (`overlap_scene`) inside an `Overflow::Hidden` root: the overlap pixel
  matches the group blend and not the premultiply prediction. Fails today.
- **A layer crossing its clip** — a fading card offset so part of it lies
  outside the clip (the info panel entering from past the window edge): pixels
  outside are exactly the background; inside match the group blend.
- **Fractional clip edge** — a clip whose edge falls at x.3 and x.7 in physical
  pixels: the fade composite keeps exactly the columns the quad shader keeps
  for the same clip on unflattened content.
- **Exit under a clip** — a ghost under a clipping root flattens and fades with
  the group blend.
- **Fallback keeps the clip** — pool cap 0, a layer crossing its clip: nothing
  outside the clip.
- **Overlay with transform and clip** — an overlay fading and sliding: its
  layer's clip travels with it.

Unit tests (`view_tree_tests.rs`): a fading view under an `Overflow::Hidden`
ancestor emits a `FadeLayer` with that clip and unclipped content; one whose
subtree adds its own clip emits none.

lumina-ui: a scene-level test that a presence child under the app's scroll
viewport emits a fade layer, so the runner shape stays covered.

## Out of scope

- **Rounded and shaped ancestor clips** (`alpha_mask`, `clip_shapes`). The
  premultiplied composite already takes one rounded rect, but alpha masks
  carry shape and feather; making the blit's clip as expressive as the
  material path's is `SHADER_PRELUDE_AND_BLIT_CLIP_PARITY_PLAN.md`. Until then
  these subtrees premultiply.
- **Clips inside the subtree** — an `Overflow::Hidden` child, a text run's own
  truncation clip. Flattening those needs per-instance clips inside the RTT
  pass (`render_quads_and_text_to_texture` drops them today); it is the
  presence plan's named follow-up.
- **Scroll-cached content** inside a fading subtree.

## Found alongside: a text run's own clip under an ancestor clip

`view_tree_scene.rs:1016` gives a text run the ancestor clip whenever one
exists and computes its own clip (`TextOverflow::Clip`, `Ellipsis`,
`MiddleEllipsis`) only when none does — the two are never intersected. Read
literally, `Clip` text inside any clipping container is clipped to the
container, not to its own box. Ellipsis text truncates at shaping, which would
hide it there. Unverified: write the failing test first (a `Clip` label
narrower than its text, inside an `Overflow::Hidden` parent).

If it is real, fixing it interacts with this plan: an intersected clip no
longer equals the ancestor's, so such text would keep its subtree on the
premultiply fallback until inner clips are supported.

## Cost

Touches `view_tree_scene.rs` (capture and ghost rules), `types.rs`
(`FadeLayer::clip`), `request.rs` (`FadeComposite`), `compositor.rs`
(`prepare_fade_composites`, `draw_fade_composites`, filter pass 3, the scissor
helper), `renderer.rs` and `headless.rs` (overlay clip transform). Runtime: a
fade in an app now spends a pooled target and one composite draw, the cost the
presence plan budgeted; fades past the pool's four concurrent targets fall back
as they always have.
