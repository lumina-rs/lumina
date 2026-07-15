# Engine-Level Scroll-Into-View Plan

> **Status:** PROPOSED — deferred in favor of the lumina-ui scroll-registry
> approach (implemented 2026-07-15; see `keyboard_avoidance` in lumina-ui's
> `app.rs`). This plan records the full engine primitive so that when a second
> consumer appears, the design is settled instead of re-derived.
>
> **Problem:** "Make this view visible" is a platform behavior, not a widget
> behavior — browsers have `scrollIntoView`, UIKit has
> `scrollRectToVisible`, Android has `requestRectangleOnScreen`. Lumina has
> layout, scroll containers, and per-container offsets, but no way for the
> engine (or an embedder that isn't lumina-ui) to command "adjust ancestor
> scroll offsets so view X is on screen." Today that behavior lives in
> lumina-ui's runner, reaching scroll state through a widget-registered
> signal registry. That works, but only for lumina-ui, and only for scroll
> containers that registered.

---

## Why this is blocked today: scroll-state ownership

Lumina's scroll offsets have two authorities that are *manually* synchronized:

1. **The widget layer's `Signal<ScrollState>`** (lumina-ui) — owns physics,
   bounds, momentum, rubber-banding. Authoritative.
2. **`ViewTree` scroll offsets** (`set_scroll_offset_by_key`) — a follower;
   runners copy the signal's offset into the tree every frame so quads and
   hit tests reflect it.

An engine-initiated offset write is overwritten by the next signal→tree sync.
So the engine cannot scroll anything without a **feedback channel** that
carries engine-initiated adjustments *back* into whatever owns the scroll
state. That channel is the missing primitive; everything else is geometry the
engine already has (`get_bounds` is absolute and scroll-aware, `view_paths`
gives ancestor chains, `Overflow::Scroll` marks containers).

## Design

### Phase 1: Reveal requests as engine state

- `InteractionContext::request_reveal(key: impl Into<Cow>)` — a one-shot
  "make this view visible" request, cleared after service. Producers: focus
  navigation (Tab onto an offscreen view), IME focus + keyboard insets, and
  applications directly.
- `ViewTree::pending_reveals(&InteractionContext, visible_region: Rect)
  -> Vec<ScrollAdjustment>` — pure resolution, no mutation:

  ```rust
  pub struct ScrollAdjustment {
      /// Key of the scroll container (the `Overflow::Scroll` view).
      pub container_key: String,
      /// Offset delta to apply (positive = scroll down/right).
      pub delta: (f32, f32),
  }
  ```

  Resolution walks the target's scroll ancestors nearest-first, computing the
  clamped delta that brings the target rect inside each container's viewport
  (intersected with `visible_region`), predicting the rect shift, and
  bubbling outward while the target is still obscured — the browser model,
  not UIKit's single-level model, because nested scroll views are common in
  inspector-style UIs.

### Phase 2: The feedback channel

The runner (any runner) drains adjustments and routes them to whatever owns
scroll state:

```rust
for adj in tree.pending_reveals(&state, visible) {
    scroll_owner.apply_delta(&adj.container_key, adj.delta); // runner-defined
}
```

For lumina-ui this replaces the registry *lookup* side but keeps the signal
as the single authority — `apply_delta` becomes
`signal.update(|s| s.scroll_to(s.offset() + dy, true))`. For an embedder with
engine-owned offsets (no widget layer), the runner applies deltas straight to
`set_scroll_offset_by_key` and the resolution is fully engine-contained.

This keeps the invariant that the engine never writes scroll offsets on its
own authority; it *computes*, owners *apply*. The alternative — engine-owned
offsets with widget-layer read-back — inverts today's ownership and would
require rebasing all of ScrollState's physics (momentum, rubber-band,
interpolation ticks) onto engine state. That is a much larger migration with
no additional capability; reject unless scroll physics moves into the engine
for other reasons.

### Phase 3: Producers

- **Focus navigation:** `handle_key_event`'s Tab handling calls
  `request_reveal(new_focus_key)` — keyboard users never focus an invisible
  control.
- **IME/keyboard insets:** the runner requests reveal of the focused view on
  `SafeAreaInsets` change edges (the keyboard-avoidance behavior).
- **Public API:** `View::reveal_on_focus(bool)`? Not needed — reveal-on-focus
  should be the default; an opt-out style flag can come later if a real case
  appears.

## Relationship to the implemented registry approach

The lumina-ui registry (viewport-key → `Signal<ScrollState>`) is Phase 2's
`scroll_owner` in widget-layer clothing. Migrating means: move the
ancestor-walk + delta math from lumina-ui's runner into
`ViewTree::pending_reveals` (the math is already engine-side in
`layout::scroll::reveal_delta`), convert the runner hook into a drain loop,
and add the focus-navigation producer. Nothing implemented for the registry
is throwaway.

## Trigger criteria for picking this up

Any of:
- A second runner (Bevy integration, lumina-orbital shell) needs reveal
  behavior.
- Focus navigation lands scroll-into-view as a default (Phase 3 producer is
  cleaner engine-side than duplicating the runner hook).
- The Android driver's keyboard-inset work starts consuming
  `SafeAreaInsets` — same reveal path, second platform.
