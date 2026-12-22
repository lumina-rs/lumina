# SVG images rasterized at laid-out size

## Problem

An icon backed by a pre-rasterized texture blurs when displayed larger than the
size it was baked at. lumina-ui's `WidgetIcons` bake each SVG once at 16px (for
widget chrome), so a 48px content-pattern hero icon upscales a 16px texture 3×.
`load_svg_texture` can rasterize at any size, but nothing rasterizes an icon at
*the size it is actually shown at*, and there is no content+size cache — so the
only lever was "pick a bake size up front", which is not resolution independence.

## Primitive

A view carries an **SVG source** instead of a baked `TextureId`. After layout —
when the node's pixel size is known — a resolve pass rasterizes the SVG at that
size (× DPI), caches it by (content-hash, physical w, physical h), and writes the
resulting texture into the node's style for the normal template-image quad path.

The pass runs in both render paths (windowed `Renderer` and `HeadlessContext`),
so the live app and golden tests render identical, crisp icons — no reactive
one-frame settle, no ambient rasterizer, no build-time renderer access.

## Shape

- `SvgImageSource { data: Arc<[u8]>, hash: u64, template: bool }` and
  `View::svg_image(data, template)` (api/view.rs). `template` marks a monochrome,
  `currentColor`-tinted icon: the caller passes white-filled bytes and the tint
  comes from `style.background`, exactly as the existing template-texture path.
- `ViewTree::collect_svg_image_requests(scale) -> Vec<SvgImageRequest>` walks the
  laid-out tree (mirrors `collect_foreign_viewports`) and emits one request per
  `svg_image` view with a non-zero laid-out size, at physical pixels.
  `ViewTree::apply_image_textures(&map)` writes the resolved `TextureId` (plus
  `texture_mix = 1`, `texture_is_template`) back onto each view; the same
  applier serves `View::raster_image` sources.
- `TextureManager::load_svg_cached(..)` — the (hash, w, h) → `TextureId` cache
  over `rasterize_svg_to_straight_alpha`. Persists across frames, so a given icon
  at a given size rasterizes once.
- `Renderer::resolve_images(&mut tree)` / `HeadlessContext::resolve_images
  (&mut tree, scale)` — collect → cache-or-rasterize → apply, for raster and
  SVG sources alike (`backend/image_resolve.rs`). The SVG half is `svg`-gated;
  the entry point is not.

## Wiring

- Runner: after `renderer.layout_view_tree(tree, w, h, dt)`, before the frame's
  `view_tree` walk (app.rs).
- Golden harness: after `view_to_tree` (which lays out) at scale 1.0, before
  `frame(...).animated_view_tree(...)` / `render_view_tree`.

## Consumer (lumina-ui)

`icon(IconSource::Svg(bytes)).size(n)` — previously a placeholder stub — white-fills
`currentColor` and calls `View::svg_image(.., template = true)`, so it rasterizes
at `n × DPI` and is crisp at any `n`.

`WidgetIcons` is migrated from baked 16px `TextureId`s to SVG sources, so *every*
built-in icon resolves on demand at its display size — no fixed bake to blur.
This retires `WidgetIcons::load()`/`load_headless()` and the eager startup
rasterization: an icon is rasterized only when first shown, at its actual size.
The ~18 `IconSource::Texture(icons.X)` call sites become `icons.X` (now an
`IconSource::Svg`); their `Some(icons) => … / None => glyph` fallback is unchanged.

## Bounds

The cache is bounded by a byte budget (16MiB default,
`TextureManager::set_svg_cache_budget`). Each resolve pass ends with
`finish_svg_resolve`, which evicts least-recently-used entries that were *not*
requested during that pass until the resident bytes fit the budget. Entries in
the current working set are never evicted, so a live set larger than the budget
stays fully resident — the budget bounds only stale data (sizes minted during a
window resize over a percent-sized SVG, content hashes that stopped appearing,
old-DPI entries after a monitor change). An evicted size that reappears simply
re-rasterizes on its next resolve.
