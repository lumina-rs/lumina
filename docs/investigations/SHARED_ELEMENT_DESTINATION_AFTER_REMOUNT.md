# A hero's destination inside a remounted scroll container

**Status:** Closed 2026-09-14 — **not an engine defect.** The symptom was real
and reproduces exactly, but it was manufactured by a test harness whose frame
order disagreed with the runner's. No engine change was made; the frame-order
invariant this turned on is recorded below, and a regression test now holds it.

**Scope:** `src/layout/shared_element.rs`, `src/layout/view_tree.rs`
(`set_root`), and the frame order lumina-ui's runner drives them with.

**Related:** `NODE_TRANSFORM_OPACITY_DOES_NOT_FADE_IMAGES.md` — a separate
defect in the same flight.

---

## What was reported

A photograph opens out of a grid and closes back into it, both directions armed
with `begin_shared_transition`. The grid is a `virtual_list` inside a scroll
container; opening a photograph replaces the whole library pane with the detail
pane, so the scroll container leaves the tree while a photograph is open.

Opening was correct. Closing aimed at the tile's position in an *unscrolled*
grid, while the tile was somewhere else entirely:

```
scroll offset                                728
to        Rect { x: 16, y:  578, w: 166, h: 166 }   where the morph aims
tile      Rect { x: 16, y: -150, w: 166, h: 166 }   where the tile is
```

The gap is exactly the scroll offset.

## What it actually was

The original diagnosis said the destination resolves inside `set_root`, before
lumina-ui's `scroll_registry::drive_offsets` puts the frame's real offset back.
It does not. `resolve_shared_pending` (`shared_element.rs:1307`) has exactly two
callers — `compute_layout` (`view_tree.rs:1368`) and `compute_layout_with_text`
(`view_tree.rs:1601`) — and the runner's only call into either is
`renderer.layout_view_tree`. The real frame is:

```
app.rs:1764   apply_pending_view   → set_root: the origin is captured here
app.rs:1827   tick_scroll_offsets  → current becomes prev, for interpolation
app.rs:1873   drive_offsets        → the Scroller's offset enters the new tree
app.rs:1938   layout_view_tree     → compute_layout → resolve_shared_pending
```

Offsets land **before** the destination resolves, so the runner never sees the
bug. The app-side state survives the absence too: `register_scroll_container`
never unregisters (`lumina-ui/src/scroll_registry.rs:21-24` — "a registration
outliving its view is inert"), and the image viewer's controller lives in
`ViewerState`, so the offset is intact at `app.rs:1873` on the closing frame.

The probes that measured it drove frames as `set_root → layout →
drive_offsets` — the reverse. Flipping only that order flips the result, by
exactly the offset, and reproduces the reported numbers to the pixel.

## The invariant

**A frame must drive its scroll offsets into the tree before it lays out.**

Layout is where geometry becomes true for the frame: `resolve_shared_pending`
runs at its tail, and it reads `get_bounds` (`view_tree_hit_test.rs:222`),
which folds in each ancestor's `get_scroll_offset_current`. A frame that
follows its scroll containers afterwards resolves every destination against a
tree scrolled to the top.

Anything standing in for the runner — a test helper, a probe, a headless
harness — owes the same order. This was cheap to get wrong because the helper
was four lines long and read plausibly either way.

## What guards it now

`lumina-ui/tests/image_viewer_hero.rs` (branch `image-viewer`), whose `frame()`
carries the runner's order and a comment saying why. Two tests: the photograph
flying out of its tile, and flying back into it. Only the closing one
discriminates — the opening direction passes under either order, which is why
the original test never caught the helper.

Inverting `frame()` fails the closing test with the numbers above.

## True, but inert

`set_root` (`view_tree.rs:741`) saves scroll offsets by stable key before the
rebuild (`:756`) and restores them after (`:815`), reading them from the
*outgoing tree*. A container absent from that tree has no offset to save, so it
comes back at zero: **the engine remembers where a container is looking across
a rebuild, but not across an absence.**

That is real and the original repro demonstrates it. It has no consumer today:
layout, presence reconcile and `drive_bounds` all run after this frame's
`drive_offsets`, and event hit-testing runs at the top of the frame against the
previous one's settled tree. The only app code inside the window is
`after_build_fns` (`app.rs:1241`), where bounds are not yet computed at all. So
it was left alone. It becomes a live bug the moment something reads geometry between
`set_root` and the frame's offset drive. Retaining offsets by key across
absence would fix it, and would need a retention policy: every other per-key
survivor in `InteractionContext` is pruned *against liveness*
(`prune_animations` → `presence_key_alive`), so retention across absence would
be a reversal of that model for one field, not an extension of it.

## Still open: the endpoints read different coordinate truths

Found while checking the above; not a reported symptom.

- `from.bounds` is the scene fragment's `position`/`size`
  (`capture_shared_elements`, `shared_element.rs:1239`) — where the element was
  *drawn*: includes its `NodeTransform`, and folds scroll at
  `get_scroll_offset_interpolated(alpha)`.
- `to.bounds` is `get_bounds` — where the element is *laid out*: excludes
  `NodeTransform` by deliberate design (see its doc comment), and folds scroll
  at `get_scroll_offset_current`.

Nothing records that these are meant to agree, and they diverge for a
destination carrying a transform, or under a scroll still settling mid-flight
(interpolated vs current, a sub-frame difference nobody has noticed).

If this is ever worth closing, the shape is already there: bind `to.bounds`
from the destination's fragment at the same moment `to.fragment` binds, inside
the generation-gated rebind in `update_shared_transition`
(`view_tree.rs:4143`). It needs no ordering constraint on any consumer — the
bind keys off "the destination has rendered" — and the space is safe by
construction, because a flying morph's destination carries
`suppression_transform()` (`shared_element.rs:1097`): offset `(0,0)`, scale 1,
opacity 0. The cost is that the bind lands one tick after the destination first
renders, so the first sampled frame uses the provisional `get_bounds` value.

## Also still true

The origin freeze needs a cached fragment, so an element that has scrolled out
of view flies from its last drawn position. The app avoids it by revealing the
destination row before it closes.
