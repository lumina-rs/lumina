# Raster Image Pipeline Plan

> **Status:** PROPOSED
>
> **Problem:** `View::raster_image` decodes every bitmap at its native resolution, builds its mip chain with CPU Lanczos3, and uploads the result — all synchronously inside the frame that first sees it. One 12 MP photo costs ~65 MB of VRAM and several hundred milliseconds of main-thread work. Applications that show many photos at once — a gallery grid, a contact sheet, a media browser — cannot be built on this path, and camera photos render sideways.
>
> **Solution:** Size the decode to the box the image is laid out in, honour EXIF orientation, and move decode and mip generation off the main thread. The public API does not change: `View::raster_image(bytes)` keeps its signature and becomes smaller, faster, and correct on photographs.

---

## The path today

A view carries encoded bytes (`api/view.rs:987`). After layout, `backend/image_resolve.rs` collects one request per image-bearing view, hands each to `TextureManager::load_raster_cached` (`backend/textures.rs:777`), and writes the resulting textures back into the views' styles. `load_image_with_options` then does:

```rust
let img = image::load_from_memory(bytes)?;   // full native resolution
let rgba = img.to_rgba8();                   // 4 bytes/px, no downscale
load_rgba_with_options(.., TextureOptions { mipmaps: true })
```

and `generate_mipmaps` (`backend/textures.rs:1349`) halves that buffer with `imageops::resize(.., Lanczos3)` once per level, uploading each.

The cache keys on a content hash of the bytes alone, with an LRU budget of 64 MB (`RASTER_CACHE_DEFAULT_BUDGET`, `textures.rs:213`).

### Where it breaks

**1. Decode is always native resolution.** A 4032×3024 photo becomes 48.7 MB of RGBA, 65 MB with its mip chain, whether it is displayed at 4032 px or as a 180 px thumbnail. `ImageFit` places the texture at draw time; nothing upstream knows the box is small.

**2. The eviction budget cannot protect against the visible set.** `evict_stale_images` only considers entries with `last_used < pass` — anything drawn this frame is pinned, correctly, because evicting it would re-decode it next frame. So the budget is soft by design, and a grid of 40 native-resolution photos holds ~2.6 GB resident with nothing eligible to evict. The budget does not fail loudly; it stops applying.

**3. Decode and mip generation run inside the frame.** Both happen in the resolve pass between layout and submit. The mip chain is the larger half: level 1 alone is a Lanczos3 resample of a 12 MP image on the CPU. Scrolling a gallery makes every newly-visible thumbnail a dropped frame.

**4. EXIF orientation is ignored.** `image::load_from_memory` does not apply it, so any photo shot in portrait on a phone displays rotated.

Costs 1–3 compound in exactly the case a gallery creates: many images, each small on screen, each arriving during a scroll.

---

## Design

The SVG path already solves the shape of this problem. `collect_svg_image_requests` measures each view's laid-out box in physical pixels and `load_svg_cached` keys on `(content hash, width, height)`, so an icon rasterizes at the size it is drawn. Raster images should work the same way; the only reason they do not is the assumption recorded at `layout/view_tree_render.rs:304` — *"Carries no size: a bitmap decodes once regardless of layout."* That assumption holds for a 48×48 avatar and fails for a photograph.

### 1. Size the decode to the layout box

`RasterImageRequest` gains a target size, collected the same way `SvgImageRequest` collects its own: laid-out size × accumulated `subtree_scale` × DPI scale, in physical pixels.

`load_raster_cached` then:

1. Reads the source's intrinsic dimensions from the header via `ImageReader::into_dimensions` — cheap, no pixel decode — and memoizes them by content hash.
2. Derives the scale factor the fit mode implies: `max(box_w/src_w, box_h/src_h)` for `Cover`, `min(..)` for `Contain`/`ScaleDown`, clamped to ≤ 1.0. `Fill` uses the per-axis factors independently.
3. Rounds up to the next step on a fixed ladder — **256, 512, 1024, 2048, native** — and decodes at that step.
4. Downscales with `DynamicImage::thumbnail` when the ratio is ≥ 2× (a box average: cheap, and every source pixel contributes), and `resize(Lanczos3)` when it is closer than that, where a box filter would alias.

The ladder is what keeps the cache stable. Keying on the exact laid-out size the way SVG does is affordable when rasterization is cheap; here a one-pixel window resize would re-decode a photograph. Five steps mean a resize drag re-decodes at most a few times, and a gallery whose thumbnails grow from 180 px to 240 px re-decodes not at all.

The cache key becomes `(content hash, ladder step)`. Zooming past a step requests the next one up and the coarser texture stays resident until evicted, which gives progressive refinement for free: the viewer shows the 1024 px version immediately and sharpens when the 2048 px decode lands.

Mipmaps stay on. A 256 px texture drawn into a 180 px box still needs them, and generating four levels from a 256 px base is not a cost worth reasoning about.

Downscaling operates on sRGB-encoded channel values, which is the same space `generate_mipmaps` already resamples in. Linearizing both is a real improvement and a separate change; doing it on one and not the other would be worse than doing neither.

### 2. EXIF orientation

Decoding through a decoder rather than `load_from_memory` makes the orientation available:

```rust
let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
let orientation = decoder.orientation()?;          // io/decoder.rs:53
let mut img = DynamicImage::from_decoder(decoder)?;
img.apply_orientation(orientation);                // images/dynimage.rs:1161
```

Orientation applies before the downscale, and the transposing orientations swap the intrinsic dimensions used to pick the ladder step — a portrait photo must be measured portrait.

### 3. Decode off the main thread

Sizing the decode removes the VRAM problem and most of the mip cost, but a 12 MP JPEG still has to be decoded once before it can be downscaled, and that stays in the hundreds of milliseconds. In a gallery that cost arrives during a scroll, which is the worst possible moment.

The resolve pass becomes asynchronous for sources it has not seen:

- A request whose `(hash, step)` is cached resolves as it does now, in-pass.
- A request that misses is handed to a small worker pool (`std::thread`, sized to `available_parallelism` capped at 4) which decodes, orients, and downscales to RGBA. The pass marks the key in-flight so repeat frames do not queue it twice.
- The view renders without a texture until the result lands — which is the existing behaviour for a source that fails to decode, so the placeholder path already exists and already looks like the view's own background.
- Finished RGBA arrives over a channel. The next resolve pass drains it, uploads and mips on the main thread, and applies the textures. Upload of an already-sized buffer is cheap; only the decode was expensive.
- A landed decode has to wake a sleeping event loop. `lumina-ui`'s runner already has the mechanism (`AppContext::main_thread_sender`, `app.rs:203`); the engine needs the same wake exposed to the renderer so a non-`lumina-ui` host gets one too.

`HeadlessContext::resolve_images` blocks on the pool instead of deferring, so goldens stay deterministic and single-pass.

Ordering: decode requests are queued in the order collected, which is tree order, so visible-first falls out of the layout without a priority queue.

---

## API surface

Public API does not change. `View::raster_image(bytes)` gains the behaviour; no caller edits.

Two internal additions:

- `RasterImageRequest` gains `width`/`height` in physical pixels, matching `SvgImageRequest`.
- `TextureManager` gains an intrinsic-dimension memo and the in-flight set, both keyed by content hash.

One ergonomic gap worth closing in the same pass, since it is three lines and the alternative is every caller reaching past the widget: `lumina-ui`'s `image()` widget only accepts a `TextureId` and never got a bytes constructor, so a `raster_image` caller drops to bare `View` and loses the `Role::Image` and `alt` plumbing. Add `image_bytes(Arc<[u8]>)` alongside `image(TextureId)`.

One caveat this plan does not fix: `View::raster_image` hashes the full byte slice on every call (`api/view.rs:622`), and views are rebuilt. A 5 MB JPEG costs a few milliseconds per rebuild that no cache can avoid, because the hash *is* the cache key. Letting `RasterImageSource` be constructed once and cloned into the view would fix it, and is worth doing if the benchmark in Phase 0 says it matters.

---

## Phases

### Phase 0 — Measure

Bench decode, orientation, downscale, and mip generation separately, at 1 MP / 12 MP / 50 MP, on JPEG and PNG. Bench `View::raster_image`'s content hash at the same sizes.

**Exit criteria:** real numbers for every estimate in this document, committed as a bench under `benches/`. If mip generation is not the larger half of the in-frame cost, Phase 2's design changes.

### Phase 1 — Sized decode and orientation

Target size on `RasterImageRequest`, ladder step selection, header-dimension memo, `(hash, step)` cache key, EXIF orientation. Still synchronous.

**Exit criteria:** a 12 MP photo in a 180 px box uploads a 256 px texture; a grid of 40 such photos holds ~10 MB rather than ~2.6 GB; a portrait phone photo renders upright; the existing image goldens are unchanged where the box was already near native size.

### Phase 2 — Off-thread decode

Worker pool, in-flight tracking, main-thread upload drain, redraw wake. Headless blocks.

**Exit criteria:** scrolling a 200-thumbnail grid holds frame time under budget on a 120 Hz display, with newly-visible cells filling in within a frame or two rather than stalling the scroll.

### Phase 3 — Widget surface

`lumina_ui::widgets::image_bytes`, with `alt`/`Role::Image` on the same footing as the `TextureId` path.

**Exit criteria:** a gallery card is one widget call, accessible by default.

---

## Testing

- **Goldens, both harnesses.** A photo at native size, at half size, and at thumbnail size; each of the eight EXIF orientations; `Cover` and `Contain` at a non-matching aspect. The headless and windowed hosts run the same resolve pass, so both see the same textures.
- **Unit.** Ladder step selection across fit modes, aspect ratios, and DPI scales, including the transposing-orientation dimension swap. Cache identity: same bytes at two sizes are two entries; same bytes at two sizes inside one step are one.
- **Eviction.** Resident bytes fall when a large image's view leaves the tree; a visible set inside the budget never evicts.
- **Concurrency.** A decode landing after its view is gone applies to nothing and does not leak; the same source requested twice in one pass queues one decode.

---

## What stays with the application

This plan deliberately stops at the engine boundary. An image viewer with a gallery view needs nothing further from Lumina:

- **Gallery grid** — `Style::grid_columns([repeat(AutoFit, minmax(180.0, Fr(1.0)))])`. Already supported.
- **Virtualization** — `lumina_ui::widgets::virtual_list` is one-dimensional; a gallery is a virtual list of row-hstacks with the column count recomputed on resize. A 2D `virtual_grid` only earns its place if variable-height masonry is wanted.
- **Zoom and pan** — `Overflow::Hidden` on the viewport with an absolutely-positioned oversized image inside it, driven by `on_magnify` for pinch, `on_scroll` for modifier+wheel, and pointer down/move for drag.
- **Getting files in** — `FileDialog` (`platform/desktop/dialogs.rs`) and `FileDropHandler` with extension filters, plus `AppBuilder::on_file_drop`.

---

## Open questions

1. **Ladder shape.** Five steps at 2× spacing is a guess informed by nothing yet. If Phase 0 shows decode dominating, wider spacing decodes less often at the cost of more VRAM; if upload dominates, the reverse. Revisit with numbers.
2. **Explicit size override.** Some cases know better than the layout — a viewer that wants the native decode preloaded so a zoom does not pop. Leaving it out for now; the progressive-refinement behaviour may make it unnecessary, and an unused knob is worse than a missing one.
3. **Animated sources.** GIF and animated WebP currently decode to their first frame and this plan does not change that. Deciding whether Lumina animates them is a separate question from how it sizes them.
4. **Budget default.** 64 MB was chosen against native-resolution photos. Once decodes are sized to their boxes the number probably wants to come down, and it becomes meaningful rather than routinely exceeded.
