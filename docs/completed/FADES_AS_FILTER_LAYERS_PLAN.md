# Fades as Filter Layers Plan

> **Status:** COMPLETE — lumina `9f2ca870` and lumina-ui `355f640`
> (2026-09-26); the goldens below were regenerated on the RTX 5090 on
> 2026-10-03.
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

## Before this plan

### Why every app fade premultiplied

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

## Design (as built)

### 1. `FilterRegion` carries a composite opacity

`FilterRegion` (`src/layout/types.rs`) has `opacity: f32`, the scalar pass 3
multiplies into the premultiplied composite. A CSS filter composites at `1.0`
(`FilterRegion::new`); a **fade region** (`FilterRegion::fade`) has an empty
chain and the fade's opacity. Opacity applies after the chain, as CSS applies
`opacity` after `filter`.

- **Identity is fixed at construction.** `identity()` routes a glyph to its
  layer. It hashes the chain, bounds and opacity once, when the region is
  built, and a `LayerTransform` that later moves the bounds (an overlay
  sliding, a screen transition) leaves it alone: the glyphs it routes are
  moved without being re-tagged. Deriving it from the current bounds dropped
  every filtered glyph in a moved overlay.
- **The cache key leaves opacity out.** `layer_filter_cache_key` fingerprints
  the content before the composite, so a fade whose content is still reuses
  its layer every frame and pays one composite draw.
- **A fade region takes one target.** Pass 2 is a no-op without a chain; the
  arm acquires only the subtree RTT.
- **A layer at `FADE_OPACITY_MIN` (0.001) or below is skipped** — the scene
  emits nothing for such a fade, and the arm skips a region an overlay faded
  there.

### 2. The walk tags a fading subtree

`capture_fade_subtree` (`src/layout/view_tree_scene.rs`) re-enters the walk for
the fading view with `FadeCapture::LiftRoot` and captures its content at full
alpha, untagged. It then either tags every captured quad and text run with a
fade region, or premultiplies the fade into them (the per-primitive fallback).

The region's `bounds` are the content's extents — every quad grown by its
outer shadow's reach, every text run (`content_extents`) — cut to `ctx.clip`
and the incoming alpha mask's bounds. The element box would not do: a
subtree's ink leaves its box. Cut to the clip, a layer is never larger than
what can show, so a page taller than the window fading in asks for a
window-sized target, never one past `max_texture_dimension_2d`. Content
wholly outside the clip, or a fade at `FADE_OPACITY_MIN`, emits nothing.

The subtree takes the fallback when it can't be one layer:

- it has no quads — a layer is a quad group, and text alone has none to
  render into;
- `ctx.clip_shapes` is non-empty — stencil clips have no composite form;
- an ancestor is filtered — a region inside a region renders as a sibling
  layer and would escape the ancestor's chain;
- a captured quad carries a clip other than `ctx.clip`, a mask other than
  `ctx.alpha_mask`, a filter, or a scroll key — any of these splits the
  subtree into several groups, and the arm renders one group per layer.

Rounded ancestor clips (`ctx.alpha_mask`) flatten: pass 3 applies them as its
SDF clip. Text runs keep their own `clip_bounds` (see "A text run's own
clip").

**A region split by the z-sort premultiplies.** Content from outside a region
that sorts between two of its quads — a descendant raised by `z_index` above a
sibling of the fading view — splits it into two groups, and each would
composite as a layer of its own. `premultiply_split_fades` runs after grouping
and sends any region with more than one group to the fallback.

**Paint order is the group's.** The arm runs inside
`render_clipped_quad_groups` at its group's position, so a fading view stays
beneath whatever paints after it in the tree — the order its primitives would
have had.

### 3. Nested regions

A fading view with a filtered descendant takes the fallback: the descendant's
own layer gets the fade premultiplied into its quads, which is exact for that
one layer. A fading descendant inside a fade region premultiplies inside it
(`FadeCapture::Inside`).

### 4. A layer's text keeps its own clip

The filtered-text phase shifts each carved run into the layer's space. A run
whose clip equals its group's clip is clipped by the ancestor alone and
renders full-bleed — the ancestor clip applies at the composite. A run with a
smaller clip, a truncated label's box, keeps it, shifted with the run, and the
glyph instances carry it. `hash_filtered_text` folds the clip into the cache
key.

### 5. Exit ghosts

The ghost pass applies the same rule to a fading ghost's frozen primitives:
when every frozen quad shares one clip and mask and none carries a filter, the
ghost's content, transformed at full alpha, is tagged with a fade region at the
ghost's opacity.

### 6. Budget and fallback

The layer-filter pool holds `LAYER_POOL_TARGETS` (12) targets a frame; a
filter takes `TARGETS_PER_FILTER` (3), a fade region one.
`Compositor::fit_fade_regions` runs before `render_clipped_quads`: it counts
the frame's filters first — past the pool a filtered group is skipped, where a
fade has a fallback — then gives each fade region a target in paint order and
premultiplies the surplus (quads' opacity, queued text's colour, fill,
outline and shadow alpha). The count is conservative: a filter whose cached
layer hits takes no target but is counted.

### 7. A layer's texels sit on the screen's pixels

`RttCoordinateTransform::filter_layer` puts the layer's origin at the whole
physical pixel at or before its padded box and extends its size to the whole
pixel at or after the far edge. The composite then copies texels 1:1. With a
fractional origin — a view sliding in — every screen pixel fell between four
texels and each edge was resampled. `layer_filter_cache_key` hashes quad positions relative to that
snapped origin, so a whole-pixel move reuses the layer and a sub-pixel move,
which shifts content within the texels, does not.

### 8. A layer composites over what the pass drew

Pass 3 and the isolation arm composited with `clear: first_draw`, which
cleared the target to transparent when the layer was the pass's first draw:
the frame's clear colour was lost, and in a later z-band everything drawn
before. Both now apply the pass's load op first (`apply_load_op`, which the
stencil arm and the pass's closing clear use too) and composite with
`clear: false`. Fades made this common: a fading view is often a frame's first
group.

### 9. Composite clip rounding

`compositor::pixel_centre_scissor` converts a logical clip rect to the
physical scissor that keeps exactly the pixels whose centres lie inside it —
the quad shader's rule. Pass 3 uses it, so a clip cuts the same pixels
whether its content is drawn directly or through a layer.

### 10. Overlays and screen transitions

`LayerTransform::apply_group` moves a group's quads and clip. For a group
that renders as a layer it folds the transform's opacity into the region's
instead of each quad's, and `apply_text` leaves the opacity of layer-routed
text to the layer. Overlays (`Renderer`, `HeadlessContext`) and the baked
screen-transition path use it, so a fading toast inside a fading overlay
composites once at the product.

### 11. Removed

`FadeLayer`, `SceneOutput::fade_layers`, `FadeComposite`,
`Compositor::prepare_fade_composites` and `draw_fade_composites`, and the fade
plumbing in `Renderer` and `HeadlessContext`. `render_quads_and_text_to_texture`
stays: the whole-tree render-transform path uses it.

## Tests

GPU (`#[ignore = "requires GPU backend"]`):

- `tests/features/fade_layers.rs` — each scene asserts the faded frame is the
  group blend `p·with + (1−p)·without` of the frame with the view opaque and
  the frame with it removed, at every pixel, and which route the fade took:
  overlapping translucency under a clip; paint order under a later sibling;
  fading glass keeping its frost; a layer crossing its clip; a fractional clip
  edge; a layer taller than any texture; a truncated label (`Clip` and
  `Ellipsis`); a filtered child (fallback route); a toast in a sliding, fading
  overlay. Forcing every fade onto the fallback fails all of the layer scenes;
  reverting the scissor rounding fails the fractional clip; deriving the
  identity from current bounds, or premultiplying the overlay's opacity into
  the quads, fails the overlay scene.
- `tests/features/presence.rs` — the exit ghost's exact blend with and without
  a clipping container; a fade layer at a fractional position matching its
  inline render (fails without the origin snap and without the cache-key
  change); the overlap scene's group blend; the fallback past the pool,
  driven by the real budget (twelve fading views painted first); a per-edge
  border on both routes.
- `tests/features/text_clip.rs` — every single-line mode stays in its box.

Unit: fade regions in `view_tree_tests.rs` (bounds cut to the clip, nothing
wholly outside it, a truncated label's clip inside a region, stencil and
filtered ancestors fall back, a z-sort split falls back, and the ported
presence and node-transform tests); `layer_cache_key_tracks_the_texels`
(`clip_planning.rs`); `filter_layer_origin_snaps_to_whole_pixels`;
`pixel_centre_scissor_keeps_pixels_whose_centres_are_inside`;
`a_layer_group_takes_opacity_on_its_composite` (`layer_transform.rs`).

lumina-ui: `a_fade_under_the_scroll_viewport_renders_as_one_layer`
(`src/app.rs`, `root_fill_tests`) lays an app root out through the runner's
scroll wrapper and asserts a fading view renders in a fade region carrying
the viewport's clip.

## Goldens

Every baseline was rendered on the RTX 5090, so a Mac compares nothing.
Rendered on the Mac before and after, these change — regenerate them on the
5090 and inspect them, nothing else:

- lumina `animations/`: `presence_toast_enter_00`–`02` and
  `presence_middle_dismiss_flip_00`–`03`, at anti-aliased edges (up to 27
  levels), where the old path's resampled edges become the exact ones.
- lumina-ui `toast_host_enter_00`–`04` and `toast_host_middle_dismiss_00`:
  the toasts now fade as one surface, so text and accent bars no longer blend
  twice over their surface.
- lumina-ui `aqua_buttons`, `aqua_graphite_buttons`, `aqua_widgets`: the gel
  shine's blurred layer sits at a fractional position and now composites 1:1
  instead of being resampled (§7) — differences at the shine's edges, up to 31
  levels.

## Found along the way, not fixed here

- **The premultiply fallback does not fade glass.** A backdrop quad at quad
  opacity 0 still paints its full frost: the backdrop composite ignores the
  quad's opacity. Every fade that takes the fallback — past the pool, under a
  stencil clip, with a clip inside it — leaves its glass standing. Still open
  2026-10-03: neither `BackdropRegion` nor `MaterialUniforms` carries an
  opacity, and the material composite's alpha is its edge mask alone.
- **An explicit width loses to a single-line run's text.**
  `apply_text_min_size` (`tree_helpers.rs`) sets a non-wrapping text view's
  `min_width` to its text's width, so `.width(100)` on a truncating label still
  lays out at its natural width unless the caller also sets `.min_width(0.0)`.
  CSS resolves a specified width first. Fixed 2026-09-26: truncating text lays
  out as `overflow-x: hidden` (`docs/investigations/TRUNCATED_TEXT_MIN_WIDTH.md`).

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

A fade in an app spends one pooled target while its content changes and a
single composite draw while only its opacity does — cheaper than the path it
replaces, which re-rendered its subtree every frame.
