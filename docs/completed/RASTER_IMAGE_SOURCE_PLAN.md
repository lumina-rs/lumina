# Raster Image Source Plan

**Status:** Complete (2026-09-09). Landed as written, with three findings from implementation:

- `apply_image_textures` keeps a `ViewId → TextureId` map. Instead of moving the template flag into the map value, `raster_image` and `svg_image` replace each other on a view, so the one applier reads the flag from whichever source is set.
- `image_fit` was never consumed anywhere in the render path, so the fit golden this plan calls for would have shown four identical stretches. The fit now runs in the shader from `textureDimensions` (commit "honor ImageFit in the texture path"), and the golden is `raster_image/fit_modes`.
- The quad-emission predicate ignored textures, so an image view without a background emitted no quad at all; `Style::paints` is now the one predicate every emission site uses.

**Motivating consumer:** the Glass Workshop in lumina-ui wants any image file as its canvas backdrop (see `lumina-ui/docs/implementation_plans/WORKSHOP_IMAGE_BACKDROP_PLAN.md`). The workshop scene is a plain function shared by the interactive example and the golden tests, so it cannot hold a renderer. Today an image can only reach a `View` as a `TextureId` minted through `Renderer::load_image`, which application code sees exactly once, inside the app runner's setup hook. Nothing built after that point (a file dropped on the window, a path from a file dialog, bytes from the network) can become a texture without threading `&mut Renderer` into scene code, and the headless context has no image loader at all.

The same shape recurs beyond the workshop: avatars fetched after first paint, album art, a document viewer, thumbnails in a file browser. Every one of them wants to say "this view shows these bytes" and let the engine own the texture.

---

## Design

Mirror the SVG path. `View::svg_image` already solves this problem for vector sources: the view carries the bytes and a content hash, the tree collects requests after layout, the texture manager caches by key with LRU eviction, and both the windowed renderer and the headless context run the same resolve pass before quads are generated. A raster source is the same pipeline with a simpler cache key, because a decoded bitmap is size-independent.

### API

```rust
/// Encoded raster bytes (PNG, JPEG, WebP, GIF, BMP, TIFF, ...) decoded and
/// uploaded by the image resolve pass, cached by content hash.
#[derive(Debug, Clone)]
pub struct RasterImageSource {
    pub data: Arc<[u8]>,
    /// Hash of `data`, computed once at construction; the texture cache key.
    pub hash: u64,
}

impl View {
    /// Displays an encoded raster image. The engine decodes and uploads it
    /// during the post-layout image resolve pass and caches the texture by
    /// content, so rebuilding a view with the same bytes never re-decodes.
    /// Honors `image_fit` like `image(TextureId)`.
    pub fn raster_image(self, data: impl Into<Arc<[u8]>>) -> Self;
}
```

`raster_image` and `image` are mutually exclusive on one view; the resolve pass overwrites `style.texture`, so the last writer wins and the doc comment says so. No `template` flag: tinted stencils are an icon concern and stay with SVG.

### Tree

`RasterImageRequest { view_id, source }`, collected by `ViewTree::collect_raster_image_requests` over the main tree, every overlay tree, and both screens of an in-flight screen transition, exactly the walk `collect_svg_image_requests` does. No size on the request: decode happens once regardless of layout, and the `ImageFit` UV math handles display size.

`apply_svg_textures_recursive` becomes the shared applier for both passes. It already takes a `ViewId → TextureId` map and sets `texture` + `texture_mix`; the SVG template flag moves into the map value (`(TextureId, template: bool)`) so one walk serves both sources. The shared-element freeze path in `layout/shared_element.rs` (which handles a view frozen before the SVG resolve ran) gets the same treatment for raster sources; that is the one place outside the resolve pass that knows about `svg_image` today.

### Texture manager

```rust
raster_cache: HashMap<u64, RasterCacheEntry>,   // keyed by content hash
raster_cache_bytes: u64,
raster_cache_budget: u64,                         // default 64 MiB
```

`load_raster_cached(device, queue, layout, bytes, hash) -> Result<TextureId, TextureError>` decodes through the existing `load_image_with_options` with `TextureOptions { mipmaps: true }`. Photos land far larger than their display box (a 12 MP photo shown in a 400×300 frame is a 10× downsample) and the mipmap sampler already exists; without mipmaps the result shimmers under the workshop's zoom-to-fit. The `bytes` accounting includes the mipmap chain (×4/3).

Eviction uses the same pass counter and stale-only LRU rule as the SVG cache: entries requested during the current pass are never evicted, so a live working set larger than the budget stays resident and the budget only bounds no-longer-displayed data. The budget is larger than the SVG default because one photo is tens of megabytes where an icon is tens of kilobytes; `set_raster_cache_budget` exposes it like `set_svg_cache_budget`.

### Resolve pass

One entry point replaces the SVG-specific one:

```rust
impl Renderer        { pub fn resolve_images(&mut self, tree: &mut ViewTree) }
impl HeadlessContext { pub fn resolve_images(&mut self, tree: &mut ViewTree, scale: f32) }
```

`resolve_images` runs the raster pass unconditionally and the SVG pass under `#[cfg(feature = "svg")]`, then advances both caches' pass counters. The three callers of `resolve_svg_images` (`lumina-ui/src/app.rs`, `lumina-ui/tests/golden/mod.rs`, and lumina's own headless tests) switch to `resolve_images`; pre-1.0, the old name goes away rather than staying as a shim. Ordering stays as documented: after `layout_view_tree`, before quads are generated.

A decode failure is logged with `tracing::warn!` naming the view and the error, and the view renders with no texture, matching the SVG contract. The application decides what to show underneath (the workshop paints a neutral background on the image view for exactly this case).

### Formats

`Cargo.toml` enables only `png` and `jpeg` on the `image` crate. lumina-ui's examples and tests decode WebP, GIF, BMP, and TIFF today only because lumina-ui carries an unused `image = "0.25"` dev-dependency whose default features unify into its test and example builds; a downstream crate building the same scene gets PNG and JPEG only, and nothing in either repo says so. This plan makes the format set explicit in lumina and lumina-ui deletes the dead dev-dependency.

Enable, all pure Rust:

```toml
image = { version = "0.25", default-features = false, features = [
  "png", "jpeg", "webp", "gif", "bmp", "tiff", "ico", "tga", "qoi", "pnm", "dds", "ff",
] }
```

Left out: `avif` (encode-only, pulls `ravif`), `avif-native` (links dav1d, a C dependency), and `hdr`/`exr`, which stay behind the existing `hdr` feature because they also gate the f16 upload path. The list is the same one the workshop's file-dialog filter advertises, so the dialog never offers a file the engine cannot decode.

---

## Rollout

Two commits on lumina `main`:

1. **Formats.** The `image` feature list above. No code change; `cargo build` for the crate alone confirms the decoders link without lumina-ui's dev-dependency.
2. **Raster source.** `RasterImageSource` + `View::raster_image` (`api/view.rs`, re-exported from `api/mod.rs` and `lib.rs`); `RasterImageRequest`, `collect_raster_image_requests`, and the shared applier (`layout/view_tree_render.rs`); the freeze-path update (`layout/shared_element.rs`); `raster_cache` + `load_raster_cached` + budget setter (`backend/textures.rs`); `resolve_images` on `Renderer` and `HeadlessContext` replacing `resolve_svg_images`; lumina-ui's two callers updated in the same change so both repos build together.

Roughly 200 lines of engine code plus tests. Every piece is a sibling of something that already exists in the file it lands in.

---

## Tests

- **Cache unit tests** in `backend/textures.rs`: same bytes twice yields one texture; two byte strings with equal content but different allocations share a hash and a texture; a stale entry over budget is evicted after `resolve_images` runs a pass that does not request it, and a live one is not.
- **Golden** `raster_image_fit_modes` under `tests/visual/`: one fixture image at four `ImageFit` values in a row. The fixture is a small synthetic PNG (gradient plus a few shapes, non-square so `Cover` and `Contain` visibly differ) checked into `tests/fixtures/images/`, no photograph. The same golden proves the headless resolve pass.
- **Decode failure** headless test: a view with garbage bytes lays out, warns, and renders its background only.
- **lumina-ui** carries the consumer golden (workshop backdrop) in its own plan.
