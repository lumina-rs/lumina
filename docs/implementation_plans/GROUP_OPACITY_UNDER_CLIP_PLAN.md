# Group Opacity Under Clipped Ancestors Plan

> **Status:** IN PROGRESS (2026-09-26). The text clip (below) is fixed; the
> design is next.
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
>
> **Text keeps its own clip.** A text run's clip rides into the flattened
> texture per glyph ("A text run's own clip", at the end), so only quads must
> share the ancestor's clip for a subtree to flatten.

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
  view in the app inherits its clip. The viewport does not set
  `cache_scroll_content`: caching it would make the whole app one content
  layer, re-rendered on every change, where the cache is meant for the
  scroll regions that pay for it (virtualized lists, `scroll_view`). So app
  content carries the viewport's clip but no scroll key.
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

A subtree can flatten when every quad in it is clipped by exactly the
ancestor's clip and nothing else — then the clip is a property of the whole
layer, not of its content:

- every captured quad's `clip` equals `ctx.clip`, its `clip_shapes` and
  `alpha_mask` are empty, and it has no filter or scroll key;
- every captured text run has no scroll key (its `clip_bounds` is a rectangle
  the RTT pass applies per glyph, whatever its source);
- `ctx.clip_shapes` and `ctx.alpha_mask` are empty (rounded and stencil clips
  stay on the fallback — see Out of scope).

`FadeLayer` gains `clip: Option<[f32; 4]>` (logical pixels, the same space as
`ClippedQuadGroup::clip_rect`), set to `ctx.clip`. The layer's quads are
stored unclipped: the texture holds the subtree and the ancestor clip applies
once, at the composite. Text keeps its `clip_bounds`, which lie within the
ancestor clip and add only a run's own box. `FadeLayer::from_content` takes the
clip as a parameter.

The layer's `bounds` — which size the texture and position the composite —
are the content extents intersected with the clip; a layer whose content lies
entirely outside it is not emitted. Content extents alone are unbounded under
the viewport: `render_quads_and_text_to_texture` sizes the target from
`bounds`, `ViewTreeTargetPool::acquire` rounds each side up to a power of two,
and nothing checks `max_texture_dimension_2d`. A page taller than the window
fading in has a background quad spanning its full height — 9,000 px becomes a
16,384 px target, past the limit on many devices — and a panel entering from
past the window edge would render its off-screen part. Intersected, a layer is
never larger than the window. Quads outside the texture region are dropped by
the RTT pass's viewport; the scissor (§3) still cuts the edge, because the
region's edges round outward.

Exit ghosts take the same rule over their frozen primitives: flatten when every
frozen quad's clip agrees and carries no shapes or mask; the shared clip
becomes the layer's.

### 2. Composite fade layers like filtered layers

`FadeComposite` carries the layer's clip. `draw_fade_composites` composites
through `PremultCompositePipeline` with `opacity` = the group fade and
`scissor_rect` = the clip in physical pixels, replacing `encode_positioned`.
The RTT is already premultiplied (it renders over a transparent clear), so the
premultiplied composite is the exact operator and the un-premultiply round
trip goes away.

`fs_premult_composite` returns `src * coverage` with the opacity in
`coverage`, so it scales all four channels — the premultiplied fade. The
existing group-opacity pixel tests in `tests/features/presence.rs` must still
hold within their 0.015 budget after the switch.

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
- **Raster text in the RTT pass** (`render_rtt_raster_text_batch`): sets each
  glyph instance's `clip_rect` from the run's translated `clip_bounds`, as the
  SDF batch already does. Raster is lumina-ui's default text path, and today
  it drops the clip, so a truncated run would draw past its box once it
  flattens.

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
- **A layer taller than the device limit** — a fading view whose content is
  taller than `max_texture_dimension_2d`, under a window-sized clip: it
  flattens into a window-sized target and composites with the group blend.
- **Fallback keeps the clip** — pool cap 0, a layer crossing its clip: nothing
  outside the clip.
- **Overlay with transform and clip** — an overlay fading and sliding: its
  layer's clip travels with it.

- **Truncated text flattens and stays in its box** — a fading `Ellipsis` label
  starting with `j` under a clipping root, raster and SDF: it flattens, and no
  coverage lands outside the label's box.

Unit tests (`view_tree_tests.rs`): a fading view under an `Overflow::Hidden`
ancestor emits a `FadeLayer` with that clip, unclipped quads, and bounds no
larger than the clip; one holding a truncated label emits one too; one whose
subtree adds an `Overflow::Hidden` container emits none; one whose content
lies wholly outside the clip emits nothing.

lumina-ui: a scene-level test that a presence child under the app's scroll
viewport emits a fade layer, so the runner shape stays covered.

## Out of scope

- **Rounded and shaped ancestor clips** (`alpha_mask`, `clip_shapes`). The
  premultiplied composite already takes one rounded rect, but alpha masks
  carry shape and feather; making the blit's clip as expressive as the
  material path's is `SHADER_PRELUDE_AND_BLIT_CLIP_PARITY_PLAN.md`. Until then
  these subtrees premultiply.
- **Quad clips inside the subtree** — an `Overflow::Hidden` child. Quads carry
  their clip on the group, not the instance, so the RTT pass cannot apply it;
  per-instance quad clips are the presence plan's named follow-up.
- **Scroll-cached content** inside a fading subtree.
- **A fade inside a cached scroll container.** lumina-ui's `scroll_view`
  caches its content by default, so every quad under one carries a scroll key
  and the flatten rule refuses it: a list row entering or leaving, or anything
  fading in a scrolling sidebar, premultiplies. A fading child dirties the
  container's content layer every frame, so composing a fade layer into a
  cached content layer is its own design, not an extension of this one.

## A text run's own clip

A single-line run (`TextOverflow::Clip`, `Ellipsis`, `MiddleEllipsis`) is
clipped to its own content box, intersected with any ancestor clip
(`view_tree_scene.rs`, and `view_tree_text.rs` for
`generate_clipped_positioned_text`). `tests/features/text_clip.rs` holds
every mode to its box with and without a clipping ancestor. With the ancestor
clip replacing the run's own instead:

- a `Clip` label 100 px wide under an `Overflow::Hidden` root draws about
  2,000 glyph pixels past its box;
- `Ellipsis` and `MiddleEllipsis` truncate at shaping and never draw past the
  cut edge, but a leading `j` hangs its hook one pixel left of the box's start
  edge, so a truncated run needs its own clip too.

Every truncated run therefore carries a clip smaller than the ancestor's. That
does not keep it from flattening: `render_quads_and_text_to_texture` already
translates each run's `clip_bounds` into the texture, and the glyph pipelines
clip per instance (§4 closes the raster gap).

## Cost

Touches `view_tree_scene.rs` (capture and ghost rules),
`types.rs` (`FadeLayer::clip`, clipped bounds), `request.rs` (`FadeComposite`), `compositor.rs`
(`prepare_fade_composites`, `draw_fade_composites`, filter pass 3, the scissor
helper, the raster RTT text clip), `renderer.rs` and `headless.rs` (overlay
clip transform). Runtime: a
fade in an app now spends a pooled target and one composite draw, the cost the
presence plan budgeted; fades past the pool's four concurrent targets fall back
as they always have.
