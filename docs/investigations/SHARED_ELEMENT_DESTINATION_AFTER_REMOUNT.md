# A hero's destination inside a remounted scroll container: not a defect

**Scope:** `src/layout/shared_element.rs`, `src/layout/view_tree.rs` (`set_root`),
and the frame order lumina-ui's runner drives them with.

**Status:** no engine change wanted. The case works, and this records why, so
the next measurement that says otherwise is read correctly.

**Related:** `NODE_TRANSFORM_OPACITY_DOES_NOT_FADE_IMAGES.md` — a real defect in
the same flight.

---

## The case

lumina-ui's image viewer opens a photograph out of a scrolled grid and closes
it back in, both directions armed with `begin_shared_transition`. Opening
replaces the library pane with the detail pane, so the grid's scroll container
is **absent from the outgoing tree** when the photograph closes. `set_root`
saves scroll offsets by key from the outgoing tree (`view_tree.rs:757`) and
restores them after `build_layout_tree` (`:816`), so a container that was not
there has nothing to restore: the rebuilt grid starts at offset zero.

What makes it come out right is the order of the frame. The offsets live in
lumina-ui's scroll registry, and its runner writes them into the tree *before*
layout:

```
apply_pending_view   set_root, no layout        app.rs:1764
tick_scroll_offsets  frame-start snapshot              :1827
drive_offsets        offsets from the registry         :1873
layout_view_tree     compute_layout_with_text          :1938
```

A shared element's destination resolves at the tail of `compute_layout` and
`compute_layout_with_text` (`view_tree.rs:1368`, `:1601`) from
`get_bounds(view_id)`, which folds in each ancestor's current scroll offset
(`view_tree_hit_test.rs:222`). By then `drive_offsets` has run, so the
destination lands on the tile's on-screen rect.

## The trap

A harness that lays out immediately after `set_root` and drives the offsets
afterwards reverses those two steps and manufactures a failure that the runner
does not have. It is convincing: the destination comes back at the tile's
content-space position, off by exactly the scroll offset, on a grid that is
visibly scrolled.

lumina-ui's `tests/image_viewer_hero.rs` holds both directions against the
runner's order and is sensitive to it — reversing the two lines fails the
closing test with the content-space rect, and only that test.

## The invariant to keep

**Scroll offsets must reach the tree before the layout pass that resolves a
shared-element destination.** Nothing in the engine enforces it, and a
consumer that lays out first sees heroes fly to the wrong place with no
diagnostic. lumina-ui's `docs/reference/APP_RUNNER.md` carries it on the
consumer side.
