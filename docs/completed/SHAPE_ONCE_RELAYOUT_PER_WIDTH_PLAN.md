# Shape Once, Relayout Per Width — the text buffer cache during resize

> **Status:** SHIPPED — `3047857` on main, 2026-09-08 (see *Outcome*)
> **Created:** 2026-09-08
> **Repos touched:** `lumina` only (`src/text/renderer.rs` and its tests)
> **Deliverable:** `TextRenderer`'s shaped-buffer cache keyed without width;
> one shaped `Buffer` per run, re-laid-out at whatever width is asked for
> **Depends on:** nothing outstanding. The taffy 0.14 upgrade (merged
> `8864b0b`) and the relayout-only layout gate (`ViewTree::layout_synced_at`,
> merged `f52ae17`) are both on main; the baseline below was re-measured
> on 0.14 (see *taffy 0.14*)
> **Related:** lumina-ui `docs/analyses/FLOEM_FOLLOWUPS.md` item 2 (the
> measurement this plan answers)

## Purpose

During a drag-resize every wrapped text run is shaped from scratch every
frame, on the layout side and again on the draw side, because the buffer
cache's key includes the width. Shaping does not depend on width; only line
breaking does. cosmic-text already separates the two inside a `Buffer`. This
plan makes the cache exploit that: key on the run, hold one shaped buffer,
and re-lay it out at the requested width.

## Measured baseline

Headless, release, real `TextRenderer`, 40 cards each with a 16 px title and a
~200-character 14 px wrapped body, laid out at 800 px and then dragged
800→1390 in 10 px steps (fixture described under *Acceptance*).

| Frame | Layout | Of which shaping | Buffer-cache misses |
|---|---|---|---|
| Steady, same width | 0.10 ms | 0.09 ms | 0 |
| Drag, new width each frame | 3.4 ms mean | 98 % | 40 — one per wrapped run |
| Rebuild storm at fixed width (`set_root` per frame) | 0.6 ms | 0.5 ms | 0 |

A width change costs six times a full rebuild. Every miss is a fresh
`Buffer::new` + `set_text` (shaping) + layout, ~80 µs per paragraph. The
one-off width entries also churn the 512-entry LRU — a 25 % eviction every
couple of frames — so returning to an earlier width still misses. Taffy asks
each wrapped run for its size about five times per layout and the wrapped
refresh once more; those repeats hit, but every hit deep-clones the buffer
(~2 µs per run, ~14 % of a drag frame).

The draw side pays the same bill: the text instance cache
(`instance_cache.rs`, `ContentHashParams::max_width`) misses on a new width,
`create_text_buffer` goes to the same buffer cache with the same width key,
and the run is shaped a second time before glyph instances are generated.

## What cosmic-text already provides

`Buffer::set_size` with a different width sets `DirtyFlags::RELAYOUT` and the
next `shape_until_scroll` calls `BufferLine::reset_layout`, which clears
`layout_opt` only. `shape_opt` — the shaped glyph runs — survives, and
`BufferLine::layout` rebuilds line breaks from it. Ellipsize is likewise a
layout-time property (the same dirty flag). A shaped buffer is therefore a
width-independent asset that can be laid out at any width for the cost of
line breaking.

## Design

### Key and entry

`BufferCacheKey` loses `max_width_bits`. Everything else in the key stays:
content hash, font size, line height, scale, family, weight, style,
ellipsize mode, font features. Ellipsize stays in the key because it is
buffer state set through `set_ellipsize`, not a per-lookup parameter; a
buffer configured for end-ellipsis must not serve a plain wrap request.

```rust
struct BufferCacheEntry {
    buffer: Buffer,
    /// Physical width the buffer is laid out at right now (`None` =
    /// unbounded). Bits, for exact comparison.
    laid_out_width: Option<u32>,
    /// Sizes already measured at given widths. Serves size-only queries
    /// (taffy's min-content / max-content / definite probes) without a
    /// relayout. Small and FIFO-replaced; never invalidated because the
    /// shaped content of an entry never changes.
    measured: SmallVec<[(Option<u32>, (f32, f32)); 4]>,
    last_access_frame: u64,
}
```

### Lookup

`get_or_create_buffer_with_family(…, max_width, …)` becomes: find the entry
by run key; if the requested width (in physical bits) differs from
`laid_out_width`, `set_size(Some(w × scale), None)` then
`shape_until_scroll(fs, false)` and record the new width. On a miss, build
the buffer as today (shape once) and insert it laid out at the requested
width. `min-content` (`Some(0.0)`) and `max-content` (`None`) are just two
more widths.

Two consumers, two return shapes:

- **Measurement** (`TextMeasurer::measure_text`) measures the cached entry in
  place and consults / fills `measured` first. No clone. This is the
  layout-side hot path; a size query at a width the entry has already been
  laid out at is a hash lookup and a memo hit.
- **Drawing** (`create_buffer*`, `create_text_buffer`) keeps returning an
  owned `Buffer` — a clone of the entry after relayout — because
  `prepare_buffer` needs `&mut TextRenderer` for the atlas while holding the
  buffer, and the borrow cannot come from the renderer's own cache. The
  clone is the cost that exists today; what disappears is the shaping
  before it.

### What this buys

- Drag frame: one relayout per wrapped run instead of one shape. Expected
  to land near the rebuild-storm figure (~0.5 ms for the fixture) rather
  than 3.4 ms.
- Cold frame: one shape per run instead of ~3 (unbounded pre-pass, taffy's
  definite width, wrapped refresh all shared one entry). The fixture's cold
  frame drops from 120 misses to 40.
- LRU: the entry count becomes the number of distinct runs on screen, not
  runs × widths visited. No eviction churn during a drag, and the steady
  keys that a drag used to evict stay resident.
- Draw side: the same relayout serves glyph-instance generation, so the
  instance-cache miss on a new width no longer re-shapes.

### Invariants that do not change

- `set_scale_factor` clears the cache (metrics are baked in physical
  pixels).
- `load_font_data` clears the cache and bumps `font_generation`, as today;
  a new fallback font can change shaping, so shaped entries must not
  outlive it.
- `advance_frame` / `trim_buffer_cache` / `BUFFER_CACHE_MAX_ENTRIES` keep
  their semantics; eviction just has far less to evict.
- Callers that mutate a buffer (`set_buffer_text` on a text field's own
  buffer) operate on their clone, never on the cache's entry.
- A run laid out at width *w* yields exactly the layout a fresh buffer at
  *w* would: `BufferLine::layout` from cached shaping is the same code path
  cosmic-text takes when it shapes and lays out in one go. Rendering must be
  pixel-identical; the lumina-ui golden suite is the check.

### Instrumentation

`BufferCacheStats` gains `relayouts` (hits that needed a `set_size`) so the
bench can distinguish "hit, memo" from "hit, relaid" from "miss, shaped".
The existing `cache_stats.hits/misses` keep their meaning.

## taffy 0.14

lumina moved from taffy 0.12.2 to 0.14.0 (`8864b0b`, 2026-09-08). The
design above is independent of taffy, but the release changed the probe
machinery around it, so the baseline was re-measured after the upgrade.

**The probe pattern did not move.** 0.14 skips the automatic min-content
probe when a flex item's minimum main size is already resolved (#1119),
measures flex children only in `ContentSize` mode and skips the probe when
the preferred main size is definite (#1155), and replaces the per-node
measure cache's fixed slots with an axis-aware clock cache (#1010). Lumina's
wrapping runs carry no explicit `min-width` (`apply_text_min_size` skips
them), so none of that applies to them: the fixture still issues 240
bounded measure calls per layout for 40 runs (six per run), the cold frame
still misses 120 times, and a drag frame still misses 40. Drag mean is
3.0 ms on 0.14 versus 3.4 ms on 0.12; the table above stands as the
baseline the acceptance targets are measured against.

**Key the memo on the request, not just the width.** In 0.14 the measure
closure receives the full `LayoutInput` — `run_mode`, `sizing_mode`,
`axis`, `known_dimensions`, `available_space` — and returns a
`LayoutOutput`; lumina wraps its existing logic in an explicit
`compute_leaf_layout` (#1091). `RunMode::ComputeSize` requests are the
memo's customers; `PerformLayout` is the one call per run per frame that
needs the buffer laid out. A `RequestedAxis::Horizontal` request for
min-content or max-content width needs no line layout at all — the
longest unbreakable segment and the sum of advances are both readable from
the shaped runs — so those two memo entries can be filled from shaping
alone. Refinement, not a requirement: the memo as designed already serves
them after the first relayout.

**What the upgrade touched**, for the record (all in `55526cd`):

- `Style::min_size` / `max_size` become `LengthPercentageAuto`
  (`apply_text_min_size` in `tree_helpers.rs`, ~10 sites in
  `style_convert.rs`).
- `Layout::content_size` becomes `scrollable_overflow_rect`; `right` /
  `bottom` feed `ViewTree::content_size`. 0.13's grid fix (#1051) made the
  ViewTree-side implicit-track correction redundant, so it is gone.
- The measure closure signature (`taffy_layout.rs`, one site).
- `length()` and friends take `Into<f64>` (#974), which retires the
  `float_literal_f32_fallback` warning at `style_convert.rs:392`.
- `TaffyTree::remove` marks the former parent dirty (#1085) — harmless
  for the orphan sweeps, which run before relayout.
- The flexbox and grid correctness fixes throughout 0.13/0.14 moved
  nothing lumina-ui renders: all 1265 golden scenes were unchanged.
- New, not breaking: `min-content` / `max-content` / `fit-content` sizing
  keywords on width, height, and flex-basis, and `flex-wrap: balance`.
  Worth exposing through `Style` later; unrelated to this plan.

## Outcome

Landed as designed, in one commit to `src/text/renderer.rs`
(+320 / −125 lines). The width left the key; `BufferCacheEntry` gained
`laid_out_width` and a four-slot `MeasureMemo`; `lay_out_at` does the
relayout; `RunSpec` bundles the run inputs so the shape path, the drawing
constructors, and `measure_text` share one lookup; `BufferCacheStats`
reports `relayouts`. The drawing constructors still return an owned clone.

Same fixture as the baseline, release, taffy 0.14:

| Frame | Baseline | Shipped | Relayouts |
|---|---|---|---|
| Cold | 8.5 ms, 120 misses | 6.3 ms, 80 misses (one per run) | 40 |
| Steady, same width | 0.09 ms | 0.01 ms | 0 |
| Drag, new width (60-frame mean) | 3.0 ms | 0.17 ms | 40 per frame |
| Return through earlier widths | 2.8 ms, misses | 0.17 ms, 0 misses | 40 per frame |
| Rebuild storm, fixed width | 0.56 ms | 0.14 ms | 0 |
| Evictions across the run | 128 every other frame | 0 | — |

Every acceptance target was met: drag mean under 1 ms (0.17), cold misses
equal to the run count (80 — the fixture's 40 titles count too), zero
evictions, lumina suite green, and all 1265 lumina-ui golden scenes
unchanged. Layout equivalence is pinned by
`relayout_from_cached_shaping_matches_a_fresh_buffer`, which compares
measurement and per-line layout against a freshly shaped buffer across
unbounded, zero, and definite widths, including a return to an earlier
width.

The remaining per-frame text cost on a drag is line breaking plus the
draw-side buffer clone; the `&Buffer`-for-drawing refactor under
*Alternatives considered* is the next lever if it ever matters.

## Alternatives considered

- **Keep the width in the key, add a time-based TTL** (the approach the
  prior-art survey found elsewhere). Reduces churn only; a genuinely new
  width still shapes from scratch every frame, which is the whole cost.
  Rejected.
- **Cache shaped buffers at the `ViewTree` level** next to
  `CachedTextMeasurement`. Duplicates the renderer's cache, and does nothing
  for the draw path, which shapes independently. Rejected.
- **Hand out `&Buffer` for drawing too** to remove the clone. Requires
  splitting the atlas out of `TextRenderer` so `prepare_buffer` can borrow
  both. Real, but a separate refactor; the clone is ~2 µs per run and not
  what the measurement is about.

## Steps

1. Reshape `BufferCacheKey` / `BufferCacheEntry` as above; move width from
   key to entry; add `measured` and `relayouts`.
2. Route the three lookup paths through one `entry_for(key, width)` that
   relayouts on width mismatch. `measure_text` measures in place via the
   memo; `create_buffer*` clone after relayout.
3. Adapt the existing buffer-cache tests (`buffer_cache_with_width` flips
   from "different widths, different entries" to "different widths, one
   entry, one relayout"). Add: relayout equivalence — for a set of widths
   including `0.0`, `None`, and a few definite values, the cached path's
   `measure` and `layout_runs` match a fresh buffer built at that width;
   ellipsize modes do not share an entry; the memo returns the relayout's
   numbers; cold-frame miss count equals run count.
4. Run the lumina-ui golden suite against the branch (the symlink-farm
   technique from the layout-gate work) — must be unchanged.
5. Re-run the bench and record the new table in `FLOEM_FOLLOWUPS.md` item 2.

## Acceptance

Bench fixture: a `View` column of `card-{i}` panels, each a 16 px / 22 px
title and a 14 px / 20 px `.text_wrap(None)` body of ~200 characters, 40
cards; `TextRenderer::new()` wrapped in a counting `TextMeasurer`;
`buffer_cache_stats()` read around each `compute_layout_with_text`; frames at
800 px (cold, two steady), a 60-frame drag 800→1390 in 10 px steps, the same
widths in reverse, one settled frame, then three `set_root` rebuilds at
800 px.

- Drag mean frame under 1 ms for the fixture (from 3.4 ms).
- Cold frame misses = 40 (one per run), and zero misses on every drag and
  return frame.
- Zero evictions across the whole run.
- lumina-ui golden tests unchanged; lumina test suite green.
