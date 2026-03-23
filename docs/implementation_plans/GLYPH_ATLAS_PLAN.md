# Glyph Atlas: Auto-Growth & Shelf-Level LRU Eviction

> **Status:** AUTO-GROWTH COMPLETE — Steps 1–8 implemented. Both atlases auto-grow up to configurable max. Shelf-level LRU eviction (steps 9–10) remains for future work.
>
> **Scope:** Both `GlyphAtlas` (raster, R8) and `SdfAtlas` (MTSDF, RGBA8). Same design applied to both in one pass.
>
> **Motivation:** The builder (lumina-builder) exhausts the raster glyph atlas when rendering repeater previews — text disappears from the inspector, status bar, and canvas. This is the first real-world atlas exhaustion case, triggered by a modest UI (builder chrome + ~3 repeated task list instances). The v1 "fixed size, no eviction" design is no longer sufficient. The SDF atlas has the same structural limitation and will hit it as apps grow more complex.
>
> **Decision:** Implement both auto-growth (up to a configurable cap) and shelf-level LRU eviction for both atlases. Auto-growth alone fails for long-running apps that cycle through text content (unbounded VRAM growth). LRU alone causes periodic re-rasterization stutters when the atlas is too small. Both together: grow to handle legitimate glyph diversity, evict to handle churn, cap to prevent runaway GPU memory. Evict by shelf (not individual glyph) to avoid fragmentation — following Apple's CoreText approach.

---

## Current State

Both glyph atlases share the same structural limitation: fixed-size texture, no eviction, silent glyph dropping when full.

### Raster Atlas (`src/text/atlas.rs`)

- **Format:** R8Unorm (1 byte/pixel)
- **Default size:** 1024×1024 (auto-doubled to 2048 on HiDPI via `CompositorBuilder`)
- **Cache key:** `cosmic_text::CacheKey` = `(font_id, glyph_id, font_size_bits, x_bin, y_bin)` — each unique font size × subpixel position is a separate entry
- **No eviction:** once a glyph is cached, it stays forever until manual `clear()`
- **Silent failure:** when full, `insert()` returns `Err(AtlasError::Full)` and the glyph is skipped — characters silently disappear
- **Monitoring:** `fill_percentage()`, `is_nearly_full()` (80% threshold), one-time warning to stderr

### SDF Atlas (`src/text/sdf_atlas.rs`)

- **Format:** RGBA8Unorm (4 bytes/pixel — RGB = multi-channel SDF for sharp corners, A = true SDF for effects)
- **Default size:** 2048×2048 (16MB)
- **Cache key:** `SdfCacheKey` = `(font_id, glyph_id)` — size-independent, no subpixel binning. Far fewer unique entries than the raster atlas for the same text content.
- **Same limitations:** no eviction, silent failure, same shelf-based bin packer
- **Lower pressure today:** size-independent keys mean ~80 glyphs per font vs ~5,120 for raster. But CJK, emoji, or multi-font apps will hit it.

### Shared Structure

Both atlases use identical shelf-based bin packing (`Shelf { y, height, x_cursor }`), `HashMap` caches, and `fill_percentage()` / `is_nearly_full()` monitoring. The growth and eviction design applies to both with minimal adaptation.

### Why the raster atlas fills up

With 4 builder chrome font sizes × ~80 ASCII glyphs × 16 subpixel bins = ~5,120 entries just for the builder UI. Add canvas content at the app theme's sizes and the atlas is already strained at 2048×2048. A repeater duplicating content doesn't add many new unique glyphs (same characters, same sizes), but pushes existing usage past the limit — particularly if the repeated content introduces new subpixel alignments due to different layout positions.

---

## Design

### 1. Auto-Growth

When the atlas is full and a new glyph needs insertion, allocate a larger texture and migrate existing glyphs.

**Growth strategy (applies to both raster and SDF atlases):**
- Double the atlas size on each growth event: 1024 → 2048 → 4096 (raster), 2048 → 4096 (SDF)
- Cap at a configurable maximum. Defaults: 4096×4096 for raster (16MB at R8), 4096×4096 for SDF (64MB at RGBA8). Beyond this, eviction takes over.
- Growth is a one-time cost per event: allocate new texture, copy old texture via GPU blit (`CommandEncoder::copy_texture_to_texture`), update `texture_view`, rehome all `GlyphLocation` / `SdfGlyphLocation` entries (coordinates unchanged — old content occupies the top-left of the larger texture)
- Shelf state carries over: existing shelves keep their positions, new shelves extend into the newly available space below
- The `COPY_DST` usage flag is already set on both atlas textures; `COPY_SRC` must be added to enable the blit from old to new

**GPU copy approach:**
```
Old atlas (1024×1024)          New atlas (2048×2048)
┌──────────────┐               ┌──────────────┬──────────────┐
│ existing     │    copy_tex   │ existing     │              │
│ glyphs       │  ──────────>  │ glyphs       │  new space   │
│              │               │              │              │
└──────────────┘               ├──────────────┤              │
                               │              │              │
                               │  new space   │              │
                               │              │              │
                               └──────────────┴──────────────┘
```

Coordinates and UV math: `GlyphLocation` stores pixel coordinates, and `to_uv()` divides by `self.size`. After growth, `self.size` changes, so all cached `GlyphUv` values are invalidated. Two options:

- **Option A (simpler):** Store pixel coordinates only, recompute UVs on access. This means `get()` returns `GlyphLocation` and the caller calls `to_uv(atlas.size())`. This is already the pattern — `insert()` returns `GlyphUv` but the cache stores `GlyphLocation`.
- **Option B:** Recompute and return updated UVs after growth. The text renderer calls `insert()` per glyph per frame, so it always gets fresh UVs.

Option A is already how the code works. The text renderer in `prepare_buffer_spaced()` calls `atlas.insert()` which returns `GlyphUv` computed from the current size. After growth, subsequent `insert()` and `get()` calls return UVs computed against the new size. The only issue is glyphs that were looked up *before* the growth event in the same frame — their UVs are stale. Fix: if growth occurs during a frame, mark the atlas as "grown this frame" and have the text renderer re-query all glyph UVs for that frame. Alternatively, defer growth to between frames.

**Recommended:** Defer growth to between frames. When `insert()` fails due to space exhaustion, mark the atlas as needing growth. At the start of the next frame (before text preparation), perform the growth. The one-frame delay is imperceptible — the glyph was already going to be missing for that frame anyway.

### 2. Shelf-Level LRU Eviction

When the atlas is at its maximum size and still full, evict entire shelves (not individual glyphs) based on least-recently-used tracking. This follows Apple's CoreText approach — evicting by shelf avoids fragmentation and maps directly to the existing shelf packer.

**Why shelf-level, not glyph-level:**
- Individual glyph eviction creates Swiss-cheese fragmentation — shelves have holes that are too small to reuse, requiring an expensive full re-pack (new texture, re-upload all surviving glyphs)
- Shelf eviction clears a contiguous horizontal band that the packer can immediately reuse as a fresh shelf — no re-pack, no re-upload, no CPU-side pixel retention
- The cost is slightly coarser granularity (a few still-needed glyphs may be evicted alongside stale ones), but they'll be re-rasterized on next use — cosmic-text's SwashCache handles this cheaply

**Tracking access:**
- Add a `last_used: u64` field to each `Shelf` (frame counter, not wall-clock — monotonic, cheap)
- On cache hit in `get()` or `insert()`, update the shelf's `last_used` to the current frame. The glyph's shelf index is stored in `GlyphLocation` to make this O(1).
- The atlas receives the current frame number via a `begin_frame(frame: u64)` call at the start of each frame

**Eviction trigger:**
- When `insert()` fails to allocate space (atlas at max size), trigger shelf eviction
- Find the shelf with the oldest `last_used` value
- Evict it: remove all its glyphs from the `cache` HashMap, mark the shelf as empty (reset `x_cursor`, keep `y` and `height`)
- The cleared shelf is immediately available for new glyph insertions
- If the new glyph still doesn't fit (shelf height too short), evict the next-oldest shelf and try to merge adjacent empty shelves into a taller band

**Eviction budget:**
- Only evict shelves not used in the last N frames (e.g., 300 frames ≈ 5 seconds at 60fps)
- If no shelves are old enough, all glyphs are actively in use — the atlas is genuinely too small. Log a warning and return `AtlasError::Full` (auto-growth should have prevented this; if we're at the cap, the app truly needs a larger cap)
- Never evict shelves containing glyphs used in the current or previous frame

**No CPU-side pixel retention needed:** Since eviction clears entire shelves and the packer reuses them directly, surviving glyphs are untouched in their original positions. No re-upload, no re-pack. Evicted glyphs that are needed again will be re-rasterized by cosmic-text's SwashCache on next `insert()` — this is the same path as a cold start.

### 3. API Surface

#### GlyphAtlas (lumina)

```rust
impl GlyphAtlas {
    /// Maximum atlas size for auto-growth (default 4096).
    pub const DEFAULT_MAX_SIZE: u32 = 4096;

    /// Creates a new glyph atlas with initial size and growth cap.
    pub fn new(device: &wgpu::Device, initial_size: u32, max_size: u32) -> Self;

    /// Creates with default initial (1024) and max (4096) sizes.
    pub fn with_default_size(device: &wgpu::Device) -> Self;

    /// Call at the start of each frame to advance the LRU clock.
    pub fn begin_frame(&mut self, frame: u64);

    /// Existing insert — now triggers auto-growth or eviction internally.
    pub fn insert(
        &mut self,
        device: &wgpu::Device,  // NEW: needed for growth
        queue: &wgpu::Queue,
        key: CacheKey,
        width: u32,
        height: u32,
        data: &[u8],
    ) -> Result<GlyphUv, AtlasError>;

    /// Returns growth/eviction statistics for monitoring.
    pub fn stats(&self) -> AtlasStats;
}

pub struct AtlasStats {
    pub current_size: u32,
    pub max_size: u32,
    pub glyph_count: usize,
    pub shelf_count: usize,
    pub fill_percentage: f32,
    pub growth_events: u32,
    pub eviction_events: u32,
    pub shelves_evicted_total: u64,
    pub glyphs_evicted_total: u64,
}
```

**Breaking change:** `insert()` gains a `device` parameter (needed to allocate new textures on growth). This is a breaking change to both `GlyphAtlas` and `SdfAtlas` APIs. The text renderer and compositor already have access to `Arc<wgpu::Device>`, so threading it through is straightforward.

**`new()` signature change:** gains `max_size` parameter. The existing `with_default_size()` provides backward-compatible defaults.

#### SdfAtlas (lumina)

The same API shape applies. `SdfAtlas` gains identical `begin_frame()`, `stats()`, auto-growth, and shelf eviction:

```rust
impl SdfAtlas {
    pub const DEFAULT_MAX_SIZE: u32 = 4096;

    pub fn new(device: &wgpu::Device, initial_size: u32, max_size: u32) -> Self;
    pub fn with_default_size(device: &wgpu::Device) -> Self;
    pub fn begin_frame(&mut self, frame: u64);

    pub fn insert(
        &mut self,
        device: &wgpu::Device,  // NEW: needed for growth
        queue: &wgpu::Queue,
        key: SdfCacheKey,
        width: u32,
        height: u32,
        data: &[u8],
        metrics: SdfGlyphMetrics,
    ) -> Result<SdfGlyphUv, SdfAtlasError>;

    pub fn stats(&self) -> AtlasStats;
}
```

`AtlasStats` is shared between both atlas types.

#### CompositorBuilder (lumina)

```rust
impl CompositorBuilder {
    /// Sets the maximum glyph atlas size for auto-growth.
    /// The atlas starts at the initial size and grows up to this cap.
    /// Default: 4096.
    pub fn glyph_atlas_max_size(mut self, max_size: u32) -> Self;
}
```

The existing `glyph_atlas_size()` sets the *initial* size. The new method sets the *cap*. Both are independently configurable.

#### Renderer (lumina)

No new API needed. The renderer already exposes `compositor_mut()` for advanced access. The `begin_frame()` call is wired internally — the renderer's frame method calls it before text preparation.

#### AppBuilder (lumina-ui)

```rust
impl AppBuilder {
    /// Sets the initial glyph atlas size in pixels (width = height).
    ///
    /// Default: 1024 (auto-doubled to 2048 on HiDPI displays).
    /// The atlas auto-grows up to the max size when more space is needed.
    ///
    /// Only set this if you know your app has unusual text demands.
    /// Most apps should use the default.
    pub fn glyph_atlas_size(mut self, size: u32) -> Self;

    /// Sets the maximum glyph atlas size for auto-growth.
    ///
    /// Default: 4096. The atlas grows from the initial size up to this cap,
    /// then evicts least-recently-used glyphs to make room.
    ///
    /// Increase for apps with many simultaneous font sizes or large character
    /// sets (CJK, emoji). Decrease to limit GPU memory on constrained devices.
    pub fn glyph_atlas_max_size(mut self, max_size: u32) -> Self;
}
```

This requires threading the values from `AppBuilder` → `Renderer` → `CompositorBuilder`. Currently `Renderer::create_window()` and `Renderer::new()` don't accept atlas configuration. Options:

- **Option A:** Add `RendererOptions` struct passed to `Renderer::new()`. Clean but larger API change.
- **Option B:** Add `Renderer::set_glyph_atlas_size()` called after construction but before first frame. The renderer reconfigures the compositor's atlas. Simpler but order-dependent.
- **Option C:** `AppBuilder` stores the values, and the app runner (which has access to both `AppBuilder` and `Renderer`) configures the compositor directly via `renderer.compositor_mut()` before the first frame.

**Recommended:** Option C for now — minimal API surface change. The `AppBuilder` stores `glyph_atlas_size: Option<u32>` and `glyph_atlas_max_size: Option<u32>`, and the app runner in `lumina-ui/src/app.rs` applies them via the compositor after renderer creation. If `Renderer` later gains a proper options struct, these can migrate.

---

## Implementation Order

| Step | Scope | Description | Effort |
|------|-------|-------------|--------|
| 1 | lumina `atlas.rs` | Raster atlas auto-growth: detect full, allocate larger texture, GPU blit copy, update size/shelves, add `COPY_SRC` usage flag | 4-6h |
| 2 | lumina `atlas.rs` | Raster atlas shelf-level LRU: `last_used` on `Shelf`, shelf index in `GlyphLocation`, `begin_frame()` | 1-2h |
| 3 | lumina `atlas.rs` | Raster atlas shelf eviction: find oldest shelf, clear its glyphs, mark shelf reusable, merge adjacent empties | 3-4h |
| 4 | lumina `sdf_atlas.rs` | SDF atlas auto-growth + shelf LRU + eviction (same pattern as raster, adapted for RGBA8 format and `SdfCacheKey`) | 3-4h |
| 5 | lumina `atlas.rs`, `sdf_atlas.rs` | Shared `AtlasStats`, configurable `max_size`, updated `new()` signatures for both | 1h |
| 6 | lumina `compositor/builder.rs` | `glyph_atlas_max_size()` and `sdf_atlas_max_size()` on `CompositorBuilder` | 0.5h |
| 7 | lumina `backend/renderer.rs` | Thread `device` into `insert()` calls for both atlases, wire `begin_frame()` | 1-2h |
| 8 | lumina-ui `app.rs` | `glyph_atlas_size()` and `glyph_atlas_max_size()` on `AppBuilder` | 1-2h |
| 9 | lumina `atlas.rs`, `sdf_atlas.rs` | Update doc comments, remove "deliberate v1 simplification" language in both | 0.5h |
| 10 | tests | Growth under pressure, eviction correctness, stats accuracy for both atlases, AppBuilder threading | 3-4h |
| **Total** | | | **18-27h** |

Steps 1-3 (raster) and step 4 (SDF) can be parallelized if two agents work concurrently, since the atlases are independent modules. The shared infrastructure (steps 5-8) depends on both being complete.

---

## Design Precedent

Apple's CoreText / UIKit uses a multi-atlas strategy (multiple 1024–2048 textures, new atlas when one fills, LRU eviction when total atlas count exceeds a budget). Key design choices worth adopting:

- **Evict by shelf/row, not individual glyphs** — avoids fragmentation, lets the shelf packer immediately reuse cleared rows. Adopted directly.
- **Frame-based LRU, not wall-clock** — `last_used` is a frame counter. Adopted directly.
- **Multi-atlas vs. single-grow:** Apple adds more textures to avoid re-upload cost, at the expense of extra draw calls when text spans multiple atlases. We choose single-texture auto-grow instead — simpler implementation, and lumina's UI workloads don't have the draw-call pressure of a system compositor rendering hundreds of app windows.

Apple has also been moving toward SDF-based text rendering (iOS 17+, Maps, some system UI). Lumina already has an SDF atlas (`sdf_atlas.rs`) with size-independent cache keys — this plan applies the same growth/eviction pattern to both atlases.

---

## Interactions

- **SDF Atlas (`sdf_atlas.rs`):** Covered by this plan. Same growth/eviction pattern applied to both atlases in one pass.
- **Texture Atlas (`TEXTURE_LOADING_PLAN.md` §3):** Separate system for image/icon textures. Same conceptual problem but different data structures. The designs are independent.
- **Text scaling (`subtree_scale`):** The zoom system deliberately avoids re-shaping text at new sizes to keep the atlas stable. This remains correct — growth/eviction is a safety net, not a license to churn the atlas with animated font sizes.
- **lumina-builder:** Immediate beneficiary. After this work, the builder doesn't need to manually configure atlas size — the defaults handle it. The `AppBuilder` API is there for apps with genuinely unusual text demands.

---

## References

- `src/text/atlas.rs` — current implementation (shelf packing, monitoring, `clear()`)
- `src/text/sdf_atlas.rs` — SDF variant (same limitation, lower pressure)
- `src/compositor/builder.rs` — `CompositorBuilder::glyph_atlas_size()` (initial size config)
- `src/backend/renderer.rs` — `Renderer` creates compositor, owns frame lifecycle
- `lumina-ui/src/app.rs` — `AppBuilder` (needs new methods)
- `docs/implementation_plans/TEXTURE_LOADING_PLAN.md` §3 — image atlas (separate system, similar concepts)
