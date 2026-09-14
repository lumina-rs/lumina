# A hero's destination inside a remounted scroll container

**Scope:** `src/layout/shared_element.rs`, `src/layout/view_tree.rs` (`set_root`),
and the frame order lumina-ui's runner drives them with.

**Decision wanted:** which of the two fixes below to take. Both are engine-side.

**Related:** `NODE_TRANSFORM_OPACITY_DOES_NOT_FADE_IMAGES.md` — a separate
defect in the same flight, for the same reviewer.
The consumer that hits this is lumina-ui's image viewer, on branch
`image-viewer` in the worktree `<workspace>/lumina-ui-image-viewer`; its
`tests/image_viewer_hero.rs` covers the direction that works.

---

## What happens

A photograph opens out of a grid and closes back into it, both directions armed
with `begin_shared_transition`. The grid is a `virtual_list` inside a scroll
container; opening a photograph replaces the whole library pane with the detail
pane, so the scroll container leaves the tree while a photograph is open.

**Opening is correct.** With the grid scrolled two rows down, the morph starts
at the tile's on-screen rect and ends on the open photograph:

```
from Rect { x: 16, y:  40, w: 166, h: 166 }   the tile, where it is on screen
to   Rect { x:  0, y: 115, w: 800, h: 450 }   the open photograph
```

**Closing lands in the wrong place.** The destination resolves to the tile's
position in an *unscrolled* grid, while the tile is somewhere else entirely:

```
scroll offset                                728
to        Rect { x: 16, y:  578, w: 166, h: 166 }   where the morph aims
tile      Rect { x: 16, y: -150, w: 166, h: 166 }   where the tile is
```

The gap is exactly the scroll offset. The photograph shrinks toward a point off
the edge of the window.

## Why

The two endpoints are taken at different moments, and only one of them sees the
frame's scroll offsets.

- **The origin** is frozen in `capture_shared_elements`
  (`shared_element.rs:1239`), before `build_layout_tree`, from the outgoing
  tree's scene-cache fragment — which was generated for a frame that had its
  offsets applied. It reflects where the element was drawn.
- **The destination** resolves in `resolve_shared_pending`
  (`shared_element.rs:1307`) at the tail of `compute_layout`
  (`view_tree.rs:1368`) and `compute_layout_with_text` (`view_tree.rs:1601`),
  from `get_bounds(view_id)`. `get_bounds` (`view_tree_hit_test.rs:222`) *does*
  fold in each ancestor's `get_scroll_offset_current` — so it is right whenever
  the tree carries the offset, and wrong when it does not.

`set_root` (`view_tree.rs:741`) saves each scroll offset against its view's
stable key before the rebuild (`:757`) and restores it after
`build_layout_tree` (`:816`), so a scroll container that is in both trees keeps
its position and the destination resolves correctly — `scroll_offsets_survive_set_root`
(`view_tree_tests.rs:2233`) holds that, and the app-level measurement agrees: a
library→library rebuild reports the tile at its on-screen `y` before anything
else touches the tree.

The failing case is a container that is **absent from the outgoing tree**.
There is no offset to save, so the new tree's container starts at zero, and the
destination resolves against a grid scrolled to the top. lumina-ui's
`scroll_registry::drive_offsets` (`lumina-ui/src/scroll_registry.rs:176`) puts
the real offset back from the signal that owns it — but later in the frame
(`lumina-ui/src/app.rs:1873`), long after `apply_pending_view` (`:1764`) ran
`set_root` and the morph resolved. Nothing re-reads the destination afterwards.

So: **the engine remembers where a scroll container is looking across a
rebuild, but not across an absence**, and the shared-element destination is the
one consumer that reads geometry inside the rebuild, before the frame's offsets
land.

## Reproducing it in the engine

No app needed:

1. Build a tree whose root holds a scroll container with a child tagged
   `transition_id("hero")`. Render it through
   `generate_clipped_scene_with_cache` so the fragment cache is warm.
2. `set_scroll_offset_current_by_key(content_key, 0.0, -offset)` and render
   again. `get_bounds` for the hero now reports the scrolled position.
3. `set_root` to a tree **without** the scroll container (the detail route),
   lay out, render, warm the cache.
4. `begin_shared_transition(..)`, `set_root` back to the scrolling tree, lay
   out.
5. `shared_transition().morphs[0].to.bounds` is the hero's unscrolled position.
   Apply the offset again and `get_bounds` disagrees with it by exactly the
   offset.

A related second-order case worth keeping in mind either way: the origin freeze
needs a cached fragment, so an element that has scrolled out of view flies from
its last drawn position. The app avoids it by revealing the destination row
before it closes.

---

## Option A — retain scroll offsets by key across absence

Keep the offsets in a map that outlives the key's absence from the tree, rather
than saving and restoring them from the outgoing tree inside `set_root`.

**For**

- Fixes the class, not the instance. Every consumer that reads geometry between
  `set_root` and the next `drive_offsets` — the morph destination, a hit test,
  a focus reveal, a measured-size pass — sees the tree where it actually is.
- It is the honest model. A scroll position belongs to the container's
  identity, the way a `NodeTransform` keyed by the same stable key already does;
  one tree generation is not what owns it.
- No new API, no new ordering constraint, and nothing for consumers to call.
  lumina-ui's per-frame `drive_offsets` becomes a re-write of what the tree
  already knows instead of the thing that makes the tree true.
- Visually inert on its own: the offset is restored within the same frame
  today, so nothing that renders changes. Only the intra-rebuild window does.

**Against**

- Needs a retention policy. A key that never returns keeps its entry; a key
  reused for a different list inherits a stale position. Both want an answer
  (eviction after N rebuilds absent? never, and accept the growth? clear on
  explicit request?), and the answer is a judgement call, not a detail.
- The engine gains a notion of per-key state that outlives the tree. Presence
  ghosts are the closest existing thing and they are deliberately short-lived,
  so this is a new kind of memory rather than an extension of one.
- It makes a remounted container restore its position from the engine's own
  memory, which is a behavior change for any consumer that is currently relying
  on a remount starting at the top.

## Option B — re-resolve destinations after the frame's offsets land

Add an entry point (`ViewTree::refresh_shared_destinations()` or similar) that
re-reads `get_bounds` for each running morph's `to_key` and updates
`to.bounds`. lumina-ui's runner calls it after `drive_offsets` and before
`update_shared_transition` — which also means reordering those two, since the
tick currently runs first (`app.rs:1836` before `:1873`).

**For**

- Narrow, and no retention policy to design.
- Covers every way a destination moves after the rebuild, not just scroll
  offsets: a node transform, a pan the app drives per frame, a scroll animation
  still settling under the flight.
- It mirrors machinery that already exists on the origin side.
  `refresh_screen_morph_fragments` and `rebind_screen_morph_fragments`
  (`shared_element.rs:1144`, `:1162`) are per-tick refreshes for the same class
  of staleness, so the shape is familiar rather than novel.

**Against**

- It treats the symptom. The tree is still momentarily wrong between `set_root`
  and `drive_offsets`, so the next consumer that reads geometry in that window
  meets the same bug and needs its own refresh.
- It adds an ordering constraint to the runner's frame, which is documented in
  lumina-ui's `docs/reference/APP_RUNNER.md` and would have to be updated with
  it — and the constraint is invisible from inside the engine, so a future
  reordering breaks the morph silently.
- A destination that re-resolves every tick moves the spring's target
  mid-flight. That is right for a genuinely moving target and needs care not to
  read as a wobble; resolving once, on the first tick after the rebuild, avoids
  it but then misses the moving case the option is partly justified by.

---

## What a recommendation should settle

1. Which option, and why the other one's strongest argument does not win.
2. For A: the retention policy, in one sentence.
3. For B: once after the rebuild, or every tick.
4. Whether the origin and destination should end up reading from the same
   source, given that one is a scene fragment and the other is `get_bounds`.
