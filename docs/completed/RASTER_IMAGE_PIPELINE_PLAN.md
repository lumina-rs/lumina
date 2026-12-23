# Raster Image Pipeline Plan

> **Status:** COMPLETE (sized decode, EXIF orientation, pure-Rust `downsample_rgba8_half` mip generation, and off-thread decode with redraw waker landed on `main`).
>
> **Problem:** `View::raster_image` decodes every bitmap at its native resolution, builds its mip chain with CPU Lanczos3, and uploads the result — all synchronously inside the frame that first sees it. One 12 MP photo costs 65 MB of VRAM and 150 ms of main-thread work; a 50 MP export costs 268 MB and 670 ms. Applications that show many photos at once — a gallery grid, a contact sheet, a media browser — cannot be built on this path, and camera photos render sideways.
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

**3. Decode and mip generation run inside the frame.** Both happen in the resolve pass between layout and submit, and the mip chain is the larger half by a factor of four:

| | decode → RGBA | mip chain | total, in frame | resident |
|---|---|---|---|---|
| 1 MP JPEG | 2.3 ms | 9.2 ms | 11.5 ms | 5.5 MB |
| 12 MP JPEG | 29.6 ms | 120.3 ms | 149.8 ms | 65.0 MB |
| 12 MP PNG | 62.4 ms | 119.7 ms | 182.1 ms | 65.0 MB |
| 50 MP JPEG | 123.6 ms | 545.2 ms | 668.9 ms | 268.4 MB |

Scrolling a gallery makes every newly-visible thumbnail a dropped frame, and at 12 MP it drops eighteen of them at 120 Hz.

**4. The mip filter is the wrong one.** `generate_mipmaps` resamples each level with Lanczos3, but every level of a mip chain is exactly a halving, where a box average is a 2×2 mean — the textbook mip filter, and what a GPU generates for itself. Lanczos3 at a ratio of exactly 2 buys ringing, not detail, and costs 3.1× as much: 39.5 ms against 120.3 ms for a 12 MP base, 162 ms against 545 ms at 50 MP.

**5. EXIF orientation is ignored.** `image::load_from_memory` does not apply it, so any photo shot in portrait on a phone displays rotated. Reading and applying it costs nothing measurable — the difference sits inside run-to-run noise at every fixture size.

Costs 1–4 compound in exactly the case a gallery creates: many images, each small on screen, each arriving during a scroll.

All figures come from `benches/raster_image.rs`, median of 3–7 runs on deterministic photo-like fixtures.

---

## Design

The SVG path already solves the shape of this problem. `collect_svg_image_requests` measures each view's laid-out box in physical pixels and `load_svg_cached` keys on `(content hash, width, height)`, so an icon rasterizes at the size it is drawn. Raster images should work the same way; the only reason they do not is the assumption recorded at `layout/view_tree_render.rs:304` — *"Carries no size: a bitmap decodes once regardless of layout."* That assumption holds for a 48×48 avatar and fails for a photograph.

### 1. Size the decode to the layout box

`RasterImageRequest` gains a target size, collected the same way `SvgImageRequest` collects its own: laid-out size × accumulated `subtree_scale` × DPI scale, in physical pixels.

`load_raster_cached` then:

1. Derives the scale factor the fit mode implies: `max(box_w/src_w, box_h/src_h)` for `Cover`, `min(..)` for `Contain`/`ScaleDown`, clamped to ≤ 1.0.
2. Rounds up to the next step on a fixed ladder — **256, 512, 1024, 2048, native** — where a step names the longest edge of the resulting texture.
3. Decodes, then downscales to that step with a box average (`imageops::thumbnail`), or with `resize(Lanczos3)` when the ratio is under 1.5, where dropping to a one-or-two-pixel box would alias.

The intrinsic dimensions the first two steps need come free from the first decode and are memoized by content hash, so every later frame picks the step before it touches the cache. Reading them from the header first would let the very first decode pick its own step, which would matter if the decoder could decode to a size — zune-jpeg cannot, so the first decode is full-size either way and the header read would buy nothing.

The 1.5 threshold is where the alternative stops being affordable rather than where it stops being better. Lanczos3 costs 4–28× a box average for the ratios this ladder produces — 1484 ms against 53 ms downscaling 50 MP to 256 px — and its advantage shrinks as the ratio grows, because a box average at a high ratio is already averaging most of the source. Near 1.0 the reverse holds, so that is where it earns its cost.

The ladder is what keeps the cache stable. Keying on the exact laid-out size the way SVG does is affordable when rasterization is cheap; here a one-pixel window resize would re-decode a photograph. Five steps mean a resize drag re-decodes at most four times, whatever distance it covers.

A step spans less box than its own width suggests when the fit and the aspect disagree: `Cover` on a 4:3 photo in a square box asks for a texture 4/3 as wide as the box, so the 256 step covers square thumbnails up to about 192 px. That is a narrower band than the 2× spacing implies, and it is the reason the spacing should not get finer.

The cache key becomes `(content hash, ladder step)`. Zooming past a step requests the next one up and the coarser texture stays resident until evicted, which gives progressive refinement for free: the viewer shows the 1024 px version immediately and sharpens when the 2048 px decode lands.

Mipmaps stay on. A 256 px texture drawn into a 180 px box still needs them, and generating a chain from a 256 px base costs 0.5 ms.

Downscaling operates on sRGB-encoded channel values, which is the same space `generate_mipmaps` already resamples in. Linearizing both is a real improvement and a separate change; doing it on one and not the other would be worse than doing neither.

### 2. Build mip chains with a box average

`generate_mipmaps` halves with Lanczos3. Every level is exactly a 2× reduction, so a box average is a 2×2 mean — what the hardware would generate, without the ringing a windowed-sinc kernel introduces at that ratio. It is also 3.1× cheaper.

This is one line and it stands on its own: every mipmapped texture the engine uploads gets cheaper, whether or not the rest of this plan lands.

### 3. EXIF orientation

Decoding through a decoder rather than `load_from_memory` makes the orientation available:

```rust
let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
let orientation = decoder.orientation()?;          // io/decoder.rs:53
let mut img = DynamicImage::from_decoder(decoder)?;
img.apply_orientation(orientation);                // images/dynimage.rs:1161
```

Orientation applies before the downscale, and the transposing orientations swap the intrinsic dimensions used to pick the ladder step — a portrait photo must be measured portrait.

### 4. Decode off the main thread

Sizing the decode removes the VRAM problem and nearly all of the mip cost — a 12 MP JPEG in a thumbnail grid falls from 150 ms to 39 ms — but the decode itself survives, because no decoder in the tree can decode to a size. 29.6 ms of the remaining 39 ms is the full-resolution decode, which is three dropped frames at 120 Hz for every thumbnail that scrolls into view.

So the resolve pass is asynchronous for sources it has not seen:

- A request whose `(hash, step)` is cached resolves in-pass, as it always did.
- A request that misses goes to a worker pool (`std::thread`, `available_parallelism` less one, capped at 4) which decodes, orients, and downscales. The pass marks `(hash, step)` in flight, so two views of one photograph decode it once and a repeat frame queues nothing. The step is `None` until an image's dimensions are known — the one request that cannot name its own step, because only the decode reveals it.
- The view renders without a texture until the pixels land, which is what a view whose source fails to decode has always done: the placeholder is the view's own background.
- Finished RGBA arrives over a channel. The next pass drains it at the top, uploads and mips on the main thread, and only then looks for this frame's textures. Uploading an already-sized buffer is cheap; the decode was the expensive part.
- A source that fails is recorded as failed and never queued again. Retrying it every frame would pin a worker for as long as the view exists.

**The waker is what makes deferral legal.** A decode that finishes while the host sleeps is invisible until something asks for a frame, so `TextureManager::set_redraw_waker` takes the hook that asks — and its absence is what selects the inline path. `Renderer::set_window` installs one that requests a window redraw, which every winit host gets without wiring anything. A host driving something else installs its own.

That single gate settles the rest by itself. `HeadlessContext` installs no waker, so headless decodes inline in one pass and goldens stay deterministic. Web installs none either — there are no worker threads to decode on and no `Send` window to wake from one. And a platform where the pool cannot spawn drops the waker and falls back permanently, rather than deferring work that will never complete.

Ordering: requests queue in the order collected, which is tree order, so visible-first falls out of the layout without a priority queue.

---

## API surface

Public API does not change. `View::raster_image(bytes)` gains the behaviour; no caller edits.

One public addition, for hosts that are not driving a winit window: `TextureManager::set_redraw_waker`, taking a `RedrawWaker`. Every winit host gets one installed by `Renderer::set_window`.

Internally:

- `RasterImageRequest` gains `width`/`height` in physical pixels and the fit mode, matching `SvgImageRequest`.
- `TextureManager` gains an intrinsic-dimension memo keyed by content hash, and owns the decode pool once one is needed.

One ergonomic gap worth closing in the same pass, since it is three lines and the alternative is every caller reaching past the widget: `lumina-ui`'s `image()` widget only accepts a `TextureId` and never got a bytes constructor, so a `raster_image` caller drops to bare `View` and loses the `Role::Image` and `alt` plumbing. Add `image_bytes(Arc<[u8]>)` alongside `image(TextureId)`.

One caveat this plan does not fix: `View::raster_image` hashes the full byte slice on every call (`api/view.rs:622`), and views are rebuilt. Measured, it is not worth an API change — 0.15 ms for a 1.2 MB JPEG, and 2.9 ms only for a 24.8 MB PNG, a size at which the decode it guards costs twenty times as much. Letting `RasterImageSource` be built once and cloned into the view remains the fix if a caller ever holds bitmaps large enough to feel it.

---

## Phases

### Phase 0 — Measure

`benches/raster_image.rs` times each stage separately at 1 MP / 12 MP / 50 MP on JPEG and PNG, against deterministic photo-like fixtures it generates once. Every figure in this document comes from it, and it is where a change to the ladder, the downscale filter, or the mip filter gets checked.

### Phase 1 — Sized decode, box-average mips, orientation

Target size on `RasterImageRequest`, ladder step selection, intrinsic-dimension memo, `(hash, step)` cache key, box-average mip generation, EXIF orientation. Still synchronous.

**Exit criteria:** a 12 MP photo in a 180 px box uploads a 256 px texture in 39 ms rather than a 4032 px one in 150 ms; a grid of 40 such photos holds ~10 MB rather than ~2.6 GB; a portrait phone photo renders upright; the existing image goldens are unchanged where the box was already near native size.

### Phase 2 — Off-thread decode

`backend/raster_decode.rs` holds the pool, the in-flight and failed sets, and the sizing vocabulary the workers share with the manager. `TextureManager::request_raster` defers or decodes inline depending on the waker; `apply_finished_decodes` drains and uploads.

**Exit criteria:** scrolling a 200-thumbnail grid holds frame time under budget on a 120 Hz display, with newly-visible cells filling in within a frame or two rather than stalling the scroll. The 29.6 ms that Phase 1 leaves in the frame for a 12 MP thumbnail leaves it entirely.

### Phase 3 — Widget surface

`lumina_ui::widgets::image_bytes` shares the `Image` builder with `image()`, so a byte-backed picture gets `alt` and `Role::Image` on the same footing as a texture-backed one. `Image::from_bytes` is gone with it: it needed a `&mut Renderer`, decoded at native size, and never evicted.

**Exit criteria:** a gallery card is one widget call, accessible by default.

---

## Testing

- **Goldens, both harnesses.** A photo at native size, at half size, and at thumbnail size; each of the eight EXIF orientations; `Cover` and `Contain` at a non-matching aspect. The headless and windowed hosts run the same resolve pass, so both see the same textures.
- **Expect the mip filter to move pixels.** Every existing golden that minifies a mipmapped texture shifts slightly when levels stop being Lanczos3. The diffs are the point of the change and should be inspected rather than blanket-regenerated: a level built by 2×2 mean is softer than one built by a windowed sinc, and anywhere that reads as a *loss* of detail rather than a loss of ringing is worth stopping on.
- **Unit.** Ladder step selection across fit modes, aspect ratios, and DPI scales, including the transposing-orientation dimension swap. Cache identity: same bytes at two sizes are two entries; same bytes at two sizes inside one step are one.
- **Eviction.** Resident bytes fall when a large image's view leaves the tree; a visible set inside the budget never evicts.
- **Concurrency.** A decode landing after its view is gone applies to nothing and does not leak; the same source requested twice in one pass queues one decode.

---

## What stays with the application

This plan deliberately stops at the engine boundary. An image viewer with a gallery view needs nothing further from Lumina:

- **The card itself** — `lumina_ui::widgets::image_bytes`, which carries `alt` and `Role::Image`.
- **Gallery grid** — `Style::grid_columns([repeat(AutoFit, minmax(180.0, Fr(1.0)))])`. Already supported.
- **Virtualization** — `lumina_ui::widgets::virtual_list` is one-dimensional; a gallery is a virtual list of row-hstacks with the column count recomputed on resize. A 2D `virtual_grid` only earns its place if variable-height masonry is wanted.
- **Zoom and pan** — `Overflow::Hidden` on the viewport with an absolutely-positioned oversized image inside it, driven by `on_magnify` for pinch, `on_scroll` for modifier+wheel, and pointer down/move for drag.
- **Getting files in** — `FileDialog` (`platform/desktop/dialogs.rs`) and `FileDropHandler` with extension filters, plus `AppBuilder::on_file_drop`.

---

## Open questions

1. **Ladder shape.** Decode dominates and does not vary with the step chosen — 29.6 ms of a 12 MP thumbnail's 38.9 ms, identical at every step — so spacing barely moves the cost of a decode that happens, and moves the number of decodes that happen a great deal. That argues for coarser spacing than 2×, not finer. Left at 2× until a zoom-heavy viewer says otherwise, since the top of the ladder is where a wrong guess is expensive: 2048 costs 66 ms of resampling on top of the decode, against 9 ms at 256.
2. **Explicit size override.** Some cases know better than the layout — a viewer that wants the native decode preloaded so a zoom does not pop. Leaving it out for now; the progressive-refinement behaviour may make it unnecessary, and an unused knob is worse than a missing one.
3. **Animated sources.** GIF and animated WebP currently decode to their first frame and this plan does not change that. Deciding whether Lumina animates them is a separate question from how it sizes them.
4. **Budget default.** 64 MB was chosen against native-resolution photos. Once decodes are sized to their boxes the number probably wants to come down, and it becomes meaningful rather than routinely exceeded.
