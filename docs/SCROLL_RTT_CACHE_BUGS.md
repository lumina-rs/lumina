# Scroll Container RTT Cache Bugs

## Overview

The content layer cache (`src/compositor/content_layer.rs`) renders `Overflow::Scroll` containers to offscreen textures (RTTs) and blits them to the screen. The cache is keyed by the scroll container's stable string key and validated by `rebuild_counter`.

Three bugs exist in this system. Bug 1 has been fixed. Bugs 2 and 3 remain.

## Bug 1: Cache eviction uses wrong counter (FIXED)

**Commit:** `dc6d132`

`evict_stale()` was called with `self.frame_number` (increments every frame at ~60/sec) but compared against `entry.rendered_at_rebuild` (increments only on Signal-driven rebuilds, single digits). After ~60 frames the difference exceeded the staleness threshold (60), causing the cache entry to be evicted. Every subsequent frame allocated a new `ViewTreeTarget` GPU texture, rendered to it, then evicted it next frame.

**Symptoms:** Frame stalls, memory growth, broken interactivity after ~1 second.

**Fix:** Pass `rebuild_counter` to `evict_stale()` instead of `frame_number`.

## Bug 2: Click state toggling (OPEN)

**Location:** Phase 0a-0c in `compositor.rs` (~lines 3273-3440)

After a click that changes a Signal value (e.g., increment 72.0 -> 72.5), subsequent clicks cause the displayed value to toggle between two states instead of progressing. The toggle is between arbitrary state pairs, not always the same two values.

**Reproduction:**
```bash
cd <workspace>/lumina-ui
cargo run --example number_input_demo
# Click the up arrow on temperature multiple times
# Expected: 72.0 -> 72.5 -> 73.0 -> 73.5
# Actual: 72.0 -> 72.5 -> 72.0 -> 72.5 (or similar toggling)
```

**Does not occur** when `scrollable: false` in `lumina-ui/src/app.rs` (disables the scroll RTT path entirely). Also does not occur in lumina-builder (no scroll container).

**Analysis:** Hit testing is layout-based and correct -- on_click handlers fire and Signal values change. The toggle is visual: the compositor appears to alternate between blitting two different RTT textures. Likely cause is that Phase 0a allocates a new `Arc<ViewTreeTarget>` on cache miss, but a reference to the previous target survives in the blit pipeline's command buffer or bind group, causing alternating frames to source from different textures.

**Key code path:**
1. Click -> Signal::set -> Effect -> pending_view -> needs_rebuild
2. RedrawRequested -> set_root -> rebuild_counter++
3. Phase 0a: cache invalid (rebuild_counter changed) -> new ViewTreeTarget allocated -> rendered -> mark_rendered
4. Phase 0c: blit from cache entry's target
5. Next frame: cache valid -> blit (should show same content, but toggles)

## Bug 3: Interaction state not reflected in cached RTT (OPEN)

**Location:** Scene generation skip in `view_tree_scene.rs` line 419, cache validity in `content_layer.rs`

When the content layer cache is valid (no rebuild), the scene generation skips the scroll container subtree entirely. This means `compute_effective_style` (which applies hover/pressed/focused overrides from `InteractionContext`) never runs for cached content. Hover highlights, pressed states, and focus rings inside scroll containers do not update visually until something triggers a Signal-driven rebuild.

**Symptoms:** Moving the mouse over interactive elements inside a scroll container shows no hover effect. Cursor style changes (handled by the window system via hit testing) but the visual hover highlight doesn't appear.

**Root cause:** Cache validity only checks `rebuild_counter`. Interaction state changes (hover, pressed, focus) live in `InteractionContext` and do not increment `rebuild_counter` (only `set_root()` does that). The cache remains valid, the subtree is skipped, and the RTT shows stale interaction state.

**Note:** A previous attempt to fix this by adding `interaction_version` to `InteractionContext` and including it in cache validity caused Bug 2 to worsen, because `valid_content_layer_keys` (scene generation skip) and Phase 0a (RTT rendering decision) used different validity criteria, creating a mismatch where fresh groups were generated but the old RTT was blitted.

## Architectural Root Cause

All three bugs stem from the same design problem: `Overflow::Scroll` is implicitly coupled to RTT caching. Every `Overflow::Scroll` container with a `key` triggers the full RTT cache path (offscreen render, cache management, blit compositing). This is appropriate for scroll containers with heavy off-screen content (lists, tables) but harmful when applied to the top-level app wrapper, which contains all interactive content.

See `<workspace>/lumina-ui/docs/SCROLL_RTT_DECOUPLING.md` for the design to fix this.
