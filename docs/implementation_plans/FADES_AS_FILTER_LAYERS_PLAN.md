# Fades as Filter Layers Plan

> **Status:** IN PROGRESS (2026-09-26). The text clip is fixed (`5636d43b`);
> the design below is next.
>
> **Problem:** a fading subtree flattens and fades as one surface only when no
> ancestor clips it. Every lumina-ui app root sits inside a window-sized scroll
> viewport, so in a real app no fade ever flattens: every presence enter and
> exit takes the per-quad premultiply fallback. And the flattened path itself
> composites every fade after all of its tree's content, renders at 1× on a
> HiDPI display, and has no backdrop pass — so simply letting it accept a clip
> would paint fading views over content drawn after them and strip the frost
> from fading glass.
>
> **Solution:** a fade is a layer-filter group whose composite carries an
> opacity. The layer-filter arm already renders a subtree into a physical-size
> layer in paint order, resolves backdrops inside it, carves its text into it,
> applies the inherited ancestor clip — sharp or rounded — at the composite,
> and caches the finished layer. `FadeLayer`, `FadeComposite` and the
> end-of-phase fade blit are removed.

---

## The decision this restores

`docs/completed/PER_VIEW_PRESENCE_AND_LAYOUT_ANIMATION_PLAN.md` resolved the
fade semantic as **group opacity via RTT by default**, with per-quad
premultiply only past the target budget (Open decision 6). Its as-built note
narrows that: "Clipped contexts and clip/mask/scroll-carrying content always
premultiply — a clip can't ride a blit." A clip can ride a composite; the
layer-filter arm has done so since `7494760d` (2026-06-05), a month before
`FadeLayer` (`a67d7c82`, 2026-07-02). `FadeLayer` was built on
`render_quads_and_text_to_texture`, the whole-tree render-transform path, and
inherited its limits.

## Current state

### Why every app fade premultiplies

- lumina-ui's `AppBuilder` defaults to `scrollable: true`, and
  `wrap_in_scroll_container` (`lumina-ui/src/app.rs`) puts the app root inside
  `app-scroll-viewport`, an `Overflow::Scroll` view filling the window. Every
  view in the app inherits its clip. The viewport does not set
  `cache_scroll_content`, so app content carries the viewport's clip but no
  scroll key.
- `capture_fade_subtree` (`src/layout/view_tree_scene.rs`) flattens only if
  the incoming context has no clip, stencil shapes or alpha mask **and** no
  captured quad or text run carries a clip. Under the viewport every one does.
- Exit ghosts apply the same rule to their frozen primitives, so exits
  premultiply too.
- Overlay trees (toasts, menus, popovers) are not under the viewport and do
  flatten, unless their text carries its own clip.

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

### Why `FadeLayer` cannot simply take a clip

- **Paint order.** `draw_fade_composites` runs after the main text phase (and
  after each overlay's phase), so a flattened fade lands on top of everything
  in its tree. Scene z is `parent_z + z_index` (`view_tree_scene.rs`), so most
  of an app shares z = 0 and paints in tree order: a fading view overlapped by
  a later sibling, or scrolling content under a glass toolbar, would jump
  above what covers it. Band cuts cannot fix this — they order by z, and the
  overlap is between equal z values.
- **Backdrop.** `render_quads_and_text_to_texture` has no backdrop pass, so a
  fading glass surface renders without its frost.
- **Resolution.** It renders at logical size and the blit scales by the
  display scale, so fading text is upsampled on HiDPI.
- **Per-frame cost.** It re-renders the subtree every frame of the fade.

The layer-filter arm has none of these limits: it runs inside
`render_clipped_quad_groups` at its group's position in paint order, walks
backdrop strata inside the layer (`FILTER_OVER_BACKDROP_PLAN.md`, merged
`3491c09a`), sizes its targets in physical pixels, and caches the finished
layer under a content key that a change of composite opacity leaves intact.

### Two clip roundings that disagree

The quad shader keeps a fragment when its pixel centre lies inside the
physical clip rect (`sdf.wgsl`: `frag.x < cr.x || frag.x >= cr.x + cr.z`
discards). The filter arm's scissor truncates the origin and ceils the size
(pass 3: `(x * scale) as u32`, `(w * scale).ceil() as u32`). At a fractional
clip edge the two differ by a pixel: a clip at x = 0.7 keeps pixel 0 under the
scissor and drops it in the shader. The pixel-centre rule is
`first = ceil(edge − 0.5)`, `end = ceil(edge + extent − 0.5)` per axis.

## Design

### 1. `FilterRegion` carries a composite opacity

`FilterRegion` gains `opacity: f32`: the scalar pass 3 multiplies into the
premultiplied composite (`PremultCompositeParams::opacity`, today a literal
`1.0`). A CSS filter leaves it at `1.0`. Opacity applies after the chain, as
CSS applies `opacity` after `filter` — so a filtered element that also fades
is one region, one layer.

- `identity()` folds the opacity, so a ghost and a re-entered live view at the
  same bounds route their text to their own layers.
- `layer_filter_cache_key` does not: the cached layer is the content before
  the composite, so a fade whose content is still reuses its layer every frame
  and pays one composite draw.
- A region with an empty chain is a **fade region**. Pass 2 is a no-op for it,
  so it acquires one target, not the three a chain needs.

### 2. The walk tags a fading subtree with a fade region

`capture_fade_subtree` keeps its shape — re-enter the walk for the fading view
with `FadeCapture::LiftRoot`, capture into fresh buffers — but its output is
content tagged with a region instead of a `FadeLayer`:

- The re-entry runs with `ctx.filter` set to the view's own filter region if
  it has one, else a fade region. Its opacity is the view's `NodeTransform`
  opacity.
- A fade region's `bounds` are the captured content's extents — every quad
  grown by its outer shadow reach, every text run — intersected with
  `ctx.clip`. (The extent code moves from `FadeLayer::from_content`.) The
  element box is not enough: a subtree's ink leaves its box, and the layer is
  the whole target. Intersected with the clip, a layer is never larger than
  the window, so a page taller than the window fading in cannot request a
  target past `max_texture_dimension_2d`. Content that lies entirely outside
  the clip emits nothing.
- The extents are only known after the walk, so the capture rewrites the
  provisional region's `bounds` on every captured quad and re-derives the
  `filter_layer` identity on every captured text run.

The subtree takes the fallback (per-quad premultiply, as today) when:

- `ctx.clip_shapes` is non-empty — stencil clips have no composite form;
- an ancestor is filtered (`ctx.filter` is set) — a region inside a region
  renders as an independent sibling layer and would escape the ancestor's
  chain (see "Nested regions");
- a captured quad carries a clip other than `ctx.clip`, a mask other than
  `ctx.alpha_mask`, or a scroll key — a clip that changes inside the subtree
  splits it into several groups, and each would become its own layer.

Rounded ancestor clips (`ctx.alpha_mask`) flatten: pass 3 already applies them
as its SDF clip.

Text runs keep their own `clip_bounds` (`5636d43b`): a run's clip lies within
the ancestor's and adds only its own box, which the layer's text pass applies
per glyph (§4).

### 3. Nested regions

A filtered descendant inside a fading view keeps its own region and renders as
a sibling layer, as filters nest today. The capture multiplies the fade into
that region's opacity, so the child fades with its parent — per layer rather
than as one group, the same approximation premultiply makes, confined to the
nested case. A fading descendant inside a fade region premultiplies inside it
(`FadeCapture::Inside`, unchanged).

### 4. The layer's text honours its clip

Pass 1.5 draws a layer's carved text full-bleed: `filter_text_*` records a
`clip_bounds` per run and the layer path ignores it
(`clip_planning.rs`, "unused by the layer path"). It sets each glyph
instance's `clip_rect` from the run's clip, shifted into the layer's physical
space. This is what keeps a truncated label inside its box once it fades, and
it corrects filtered labels today.

### 5. Exit ghosts

The ghost pass tags a fading ghost's frozen primitives with a fade region over
their extents, under the same refusal rules as §2 applied to the frozen clips.
A frozen primitive that already carries a region has the ghost's fade
multiplied into it.

### 6. Budget and fallback

The filter pool holds twelve targets. A fade region needs one; a chain needs
three. Planning (`render_clipped_quads`, where groups become ranges) walks
regions in paint order and counts targets, skipping regions whose cache key
will hit. A fade region that does not fit is untagged and premultiplied
inline — its quads' opacity and its text's colour scaled, its text returned to
the normal phases. A filter region that does not fit is skipped with a warning,
as today.

### 7. Composite clip rounding

A helper beside `clamp_scissor_rect` converts a logical clip rect to a
physical scissor with the pixel-centre rule. Pass 3 uses it, so a clip cuts
the same pixels whether its content was drawn directly or through a layer.

### 8. Overlays

An overlay's `LayerTransform` already moves filter bounds with its clip
(`LayerTransform::apply_clip`). Its opacity folds into a tagged group's region
opacity instead of into that group's quads, so a fading toast inside a fading
overlay composites once with the product.

### 9. Removed

`FadeLayer`, `SceneOutput::fade_layers`, `FadeComposite`,
`Compositor::prepare_fade_composites` and `draw_fade_composites`, and the
fade-layer plumbing in `Renderer` and `HeadlessContext`.
`render_quads_and_text_to_texture` stays: the whole-tree render-transform path
uses it.

### 10. Documentation

The presence plan's as-built note in `docs/completed/` states the rule:
rectangle and rounded ancestor clips ride the composite; stencil clips, clips
inside the subtree and filtered ancestors premultiply. The layer-filter notes
gain the opacity field and the fade region.

## Tests

GPU tests (`tests/features/presence.rs`, `#[ignore = "requires GPU backend"]`):

- **Group semantics under a clipping root** — `overlap_scene` inside an
  `Overflow::Hidden` root: the overlap pixel matches the group blend, not the
  premultiply prediction. Fails today.
- **Paint order** — a fading card under a clipping root, overlapped by a later
  opaque sibling at the same z: the sibling stays on top. Fails if the fade
  composites after its tree.
- **Fading glass keeps its frost** — a backdrop card fading over a striped
  background: mid-fade, the card region still shows the blurred stripes
  weighted by the fade.
- **A layer crossing its clip** — a fading card partly outside the clip:
  pixels outside are exactly the background; inside match the group blend.
- **Fractional clip edge** — a clip edge at x.3 and x.7 physical pixels: the
  layer composite keeps exactly the columns the quad shader keeps for the same
  clip on unflattened content.
- **Exit under a clip** — a ghost under a clipping root flattens and fades with
  the group blend.
- **A layer taller than the device limit** — content taller than
  `max_texture_dimension_2d` under a window-sized clip flattens into a
  window-sized layer.
- **Truncated text stays in its box** — a fading `Ellipsis` label starting with
  `j` under a clipping root, raster and SDF: no coverage outside its box.
- **Fallback past the budget** — more fading regions than the pool holds: the
  surplus premultiplies, nothing disappears.
- **Nested filter** — a blurred child of a fading card fades with it.

Unit tests (`view_tree_tests.rs`): a fading view under an `Overflow::Hidden`
ancestor tags its quads and text with a fade region whose bounds are the
content extents within the clip; a truncated label inside it keeps the region;
an `Overflow::Hidden` container inside it, a stencil ancestor, or a filtered
ancestor sends it to the fallback; content wholly outside the clip emits
nothing; a fade region's cache key is stable across opacity changes.

lumina-ui: a scene-level test that a presence child under the app's scroll
viewport emits a fade region, so the runner shape stays covered.

## Out of scope

- **Stencil ancestor clips** (`clip_shapes`) — no composite form.
- **Quad clips inside the subtree** — an `Overflow::Hidden` child. The arm
  renders one group per layer; a subtree whose clip changes inside it is
  several groups. Carrying per-group clips into one layer is a change to the
  filter arm, which filters want too.
- **A fade inside a cached scroll container.** Quads there carry a scroll key,
  and filters inside scroll containers are dropped
  (`FILTER_OVER_BACKDROP_PLAN.md`, slice 5's gate).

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

## Cost

Touches `types.rs` (`FilterRegion::opacity`, `FadeLayer` removed),
`view_tree_scene.rs` (capture and ghost tagging), `clip_planning.rs` and
`compositor.rs` (budget and fallback, one-target fade regions, pass 1.5 text
clips, pass 3 opacity and scissor, fade composites removed),
`layer_transform.rs`, `renderer.rs` and `headless.rs` (overlay opacity, fade
plumbing removed). Runtime: a fade in an app spends one pooled target while
its content changes and a single composite draw while only its opacity does.
