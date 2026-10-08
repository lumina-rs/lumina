# Layer memory budget: texels scaled to the screen, not layer counts

**Status:** COMPLETE on `layer-memory-budget` (2026-10-08). Built as
designed below, with one refinement; see *Outcome*.

## Outcome

- **The cache** holds `CACHED_LAYER_SCREENS` (4) screens of texels, pins what
  the last two frames drew, recycles a same-size unpinned texture in place,
  and refuses a layer the pinned entries leave no room for; the arm then
  composites it from scratch. `max_live`, `max_free` and the free list are
  gone. Eighty static layers are now eighty hits a frame (main: 14 hits, 66
  misses). Thirty-six layers over a 600×450 window's budget keep the 22 that
  fit cached on every frame and render the other 14.
- **The idle scratch** is `IdleLimit::Texels`, one screen, set each frame so
  it follows the window; the set just released is always kept.
  `LAYER_POOL_IDLE_TARGETS` is gone.
- **The cut**, refined: the budget is held against the layer as the device
  limit leaves it, not its uncut extent. A layer the texture limit cut on its
  long side, and within the budget so cut, keeps its short side whole.
- **Verification on this Mac** (golden baselines are the workstation's, so
  compared with `GOLDEN_MAX_DIFF_PERCENT=1`): every lumina test binary
  fails nothing main does not (both: ignored doctests run by
  `--include-ignored`, `glass_fit` without its reference set, and two
  backdrop goldens across GPUs). lumina-ui against the branch: 1561 passed,
  the same three `menu_*` goldens failing as on main; the Aqua goldens pass.
  Exact comparison on the recorded GPU was not run.

Follows `docs/completed/LAYER_POOL_OVERFLOW_PLAN.md`, which removed the
per-frame cap of four filter layers. That cap was never chosen for filter
layers: `ViewTreeTargetPool` was written for transformed trees, with
`DEFAULT_MAX_ACTIVE_TARGETS = 4` ("4 targets × ~2MB each = ~8MB max for
typical modals"), and its targets were held to frame end because a
transformed tree's texture is sampled by the scene drawn after it. The filter
arm adopted the pool, its hold-to-frame-end lifetime and a capacity of twelve
(four layers of three targets) in `7494760d`, though a filter layer
composites inside its own arm. A memory bound on textures alive at once
became a count of layers per frame.

The same shape survives one level up. Every remaining bound on layer memory is
a count with no stated reason, and the cache's is now the effective limit.

## The symptom (verified)

A static scene of more than 32 distinct filter layers re-renders most of them
every frame. Headless, this Mac's GPU, 900×400, blurred 60×30 boxes:

```text
 20 layers, (hits, misses) per frame: [(0, 20), (20, 0), (20, 0), …]
 32 layers, (hits, misses) per frame: [(0, 32), (32, 0), (32, 0), …]
 33 layers, (hits, misses) per frame: [(0, 33), (30, 3), (30, 3), …]
 40 layers, (hits, misses) per frame: [(0, 40), (15, 25), (15, 25), …]
 64 layers, (hits, misses) per frame: [(0, 64), (14, 50), (14, 50), …]
 80 layers, (hits, misses) per frame: [(0, 80), (14, 66), (14, 66), …]
```

Eighty button highlights that never change re-render and re-blur 66 of
themselves every frame. Nothing is wrong on screen; the cost is the frame
budget. The eighty layers together cover a quarter of the window.

## How it happens (read in code)

- `LayerFilterCache::new` (`src/compositor/layer_filter_cache.rs`) sets
  `max_live: 32` and `max_free: 8`, "default budgets", counts with no reason
  given.
- `allocate` inserts the new layer, then `enforce_live_cap` evicts the entry
  with the lowest `last_used` until 32 remain. On a frame drawing more than 32
  layers, the entries not yet drawn this frame have the lowest `last_used`:
  each miss evicts a layer the same frame is about to draw, which then misses
  and evicts another. That is LRU on a cyclic working set larger than the
  cache, the textbook case where LRU keeps nothing useful.
- Counts also leave memory unbounded below the cap: 32 entries of any size,
  up to the device's texture limit each. A cached layer is held at the render
  format, 8 bytes a texel under `hdr`. At a 4K window that is 66 MB for one
  screen-sized layer.
- The scratch pool's idle list is `LAYER_POOL_IDLE_TARGETS = 12`, documented
  as "four filter layers' scratch": the old four again.
- The cache's free list (`max_free: 8`) never ages out: after a busy screen,
  up to eight textures of any size stay held until the next resize.

## From first principles

### What real screens ask for

| Use | Layers | Size |
|---|---|---|
| Gel/Aqua buttons: one blurred highlight each (lumina-ui `widgets/button.rs`) | one per button; `aqua_buttons` has 18 | small |
| Fades: every presence enter/exit, staggered list entries | 10–30 at once | row-sized |
| Card or photo grids with a drop shadow or grayscale filter | 30–100 | small |
| Progressive-blur header; blur on the root behind a modal | 1–2 | a screen |

Counts run from zero to past a hundred. Area does not: layers are mostly what
is on screen, so together they rarely exceed one or two screens. Eighty
highlights are a third of a 1080p screen, and the ratio holds at any scale
factor, since layers and screen scale together.

### What actually bounds a layer

- **Scratch in flight** is bounded by construction since `c2c58eb6`: one
  layer's three targets (one for a fade), each at most the screen plus the
  chain's reach, within the device's texture limit. Filter layers do not
  nest (a filtered element inside a filtered ancestor renders as its own
  layer), so no depth multiplies it. No knob.
- **Cached layers** are the memory that grows with the scene. Their bound is
  bytes, and on one format bytes are texels. The one quantity every platform
  knows that tracks both the device class and how much filtered content can
  show is the screen: WebGPU exposes no memory budget, and wgpu has no
  portable query for one. So the budget is a number of screens of texels.
- **Idle scratch** saves only allocations, for layers that render every
  frame. It is transient (dropped after `MAX_IDLE_FRAMES`), so it needs a cap
  in texels rather than a count of sizes.
- **Frame time** is not capped. A miss costs roughly the layer's area times
  its chain's taps, not one unit per layer: eighty highlights cost less than
  one blurred screen. Capping work per frame means skipping layers or
  showing stale ones, the bug the overflow plan removed. Once a screen
  settles, every layer is one composite, so the lever is the hit rate, which
  is the budget's job.

## Design

### Units

A **texel budget**, counted in screens: `physical_size` width × height. Every
texture a layer store holds is at the render format, so texels × bytes per
texel is its memory. A target with a mip chain counts every level.

### The cache: `CACHED_LAYER_SCREENS = 4`

Four screens: the realistic peak (a screen of visible layers plus their reach,
and a screen-sized layer on each side of a transition) with headroom for
layers that extend past the window, which are kept whole while they fit.

| Window | Format | Budget |
|---|---|---|
| Steam Deck 1280×800 | RGBA8 | 16 MB |
| 1080p | RGBA8 | 33 MB |
| 4K | Rgba16Float (`hdr`) | 265 MB |

**Residency.** An entry drawn this frame or the last is *pinned*: it is the
working set, and evicting it guarantees a miss. Any other entry is
*recyclable*. `allocate` takes the budget and returns an `Option`:

1. A layer larger than the whole budget is refused.
2. The least recently used recyclable entry of the same size gives up its
   texture to the new key: no allocation, no net texels. This is what the free
   list did, without a list: an animating layer settles on two textures.
3. Otherwise recyclable entries are evicted, least recently used first, until
   the new layer fits; then a texture is allocated.
4. If pinned entries alone leave no room, the layer is refused.

A refused layer composites from its scratch, as an unkeyed layer already does,
and still draws. When the working set exceeds the budget, the layers drawn
first stay cached and the rest render every frame; no layer evicts another the
frame still draws. After a change of screen, the new layers wait one frame for
the old ones to unpin.

Correctness never depends on pinning: passes run in recording order, so
reusing a texture a pass earlier in the frame sampled would still draw right.
Pinning is purely for the hit rate.

`end_frame` drops entries unused for four frames and frees their textures.
The free list and `max_live`/`max_free` are deleted.

### A layer larger than the budget is cut to what shows

A layer that cannot be cached would otherwise render whole every frame: a
blurred panel several screens tall, partly offscreen, fits the texture limit
and so is never cut. `RttCoordinateTransform::filter_layer` already cuts a layer
past the texture limit to what shows, grown by the chain's reach. A layer
whose whole extent exceeds the cache budget takes the same cut on both axes;
cut, it fits and caches while static. Layers within the budget stay whole, so
their keys hold while they scroll. `FilterLayer::plan` gains the texel budget
beside `max_dim`.

### Idle scratch: one screen, never the latest release

`ViewTreeTargetPool`'s layer pool bounds its idle list in texels: one screen.
Trimming drops the oldest first but never the batch just released, so a
screen-sized animating layer, whose set alone exceeds a screen, still reuses
its targets. The other pools keep their count (`max_active`); they are not
filter layers and are out of scope.

### Diagnostics

`Compositor::layer_filter_cache_texels()` reports what the cache holds, for
the tests below.

## Not in scope (read in code)

- **Transformed trees** keep `DEFAULT_MAX_ACTIVE_TARGETS = 4`: their targets
  really are alive together (sampled by the scene drawn after), so a cap on
  targets at once is the right shape, but in bytes. The fifth transformed
  tree in a frame is not drawn: `FrameScene` logs `transformed view tree not
  drawn` and leaves it out — the skip the overflow plan removed for filter
  layers. Not probed.
- **The alpha-mask pool** (64) fails the frame when exhausted; already in the
  open-gaps ledger.
- **An animating layer is copied into the cache every frame** for no hits;
  the chain's last pass could write the cache texture directly.
- **Scratch is sized exactly**, so layers of different sizes never share it.

## Tests to write first

Unit (`layer_filter_cache.rs`, `resources.rs`, `backdrop_subpass.rs`):

1. A cyclic working set larger than the budget keeps a stable cached subset:
   every frame after the first hits the same number of layers.
2. A pinned entry is never evicted or recycled; a recyclable one is, least
   recently used first; a same-size one is recycled before anything is evicted.
3. A layer larger than the budget is refused; held texels never exceed the
   budget and are exact across insert, replace, recycle, eviction, `end_frame`
   and `clear`.
4. The idle list holds at most a screen of texels, oldest dropped first, and
   always keeps the latest release.
5. `filter_layer` cuts a layer whose extent exceeds the texel budget to what
   shows plus reach, and keeps one within it whole.

GPU (`tests/features/layer_pool.rs`):

6. Eighty static filter layers: every frame after the first is all hits
   (fails on main: 14 hits, 66 misses).
7. Layers past the budget: every layer draws on every frame, the cache holds no
   more than the budget, and hits are steady and nonzero.
8. A blurred view taller than the budget allows, within the texture limit: it
   draws blurred, is cut, and is served from the cache on the next frame.

Then every lumina golden binary and lumina-ui's suite against the branch. The
baselines were recorded on the workstation's GPU, so on this Mac compare with
`GOLDEN_MAX_DIFF_PERCENT=1`.
