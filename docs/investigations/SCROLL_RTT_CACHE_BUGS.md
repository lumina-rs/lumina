# Scroll Container RTT Cache Bugs

## Overview

The content layer cache (`src/compositor/content_layer.rs`) renders `Overflow::Scroll` containers to offscreen textures (RTTs) and blits them to the screen. The cache is keyed by the scroll container's stable string key and validated by `rebuild_counter`.

All three bugs are fixed. The scroll-cache overhaul
(`../completed/SCROLL_CONTENT_LAYER_CACHE_PLAN.md`, merged f69950b) supersedes
this document — it found and fixed a larger set of six bugs in the same
system; this earlier write-up is kept for the diagnosis narrative.

## Bug 1: Cache eviction uses wrong counter (FIXED)

**Commit:** `dc6d132`

`evict_stale()` was called with `self.frame_number` (increments every frame at ~60/sec) but compared against `entry.rendered_at_rebuild` (increments only on Signal-driven rebuilds, single digits). After ~60 frames the difference exceeded the staleness threshold (60), causing the cache entry to be evicted. Every subsequent frame allocated a new `ViewTreeTarget` GPU texture, rendered to it, then evicted it next frame.

**Symptoms:** Frame stalls, memory growth, broken interactivity after ~1 second.

**Fix:** Pass `rebuild_counter` to `evict_stale()` instead of `frame_number`.

## Bug 2: Click state toggling (FIXED)

**Commit:** (see git log for fix commit)

**Root cause:** The blit pipeline's bind group cache (`blit.rs:312`) keys entries by the raw memory address of `wgpu::TextureView` values (`*const _ as usize`). Each cache miss in Phase 0a allocates a new `Arc<ViewTreeTarget>`, renders to it, and replaces the old target in the content layer cache (dropping it). On the next cache miss, the Rust allocator reuses the freed heap address for the new target. The bind group cache then returns a stale entry pointing to the old GPU texture (kept alive by wgpu's internal reference counting), causing the blit to show content from a previous frame.

**Why it toggles between exactly two states:** The allocation pattern alternates between two heap addresses. Target N is freed when Target N+2 is created, and Target N+2 reuses Target N's address. So even-numbered targets share one address and odd-numbered targets share another, creating a two-state toggle.

**Fix:** Clear the blit pipeline's bind group cache after Phase 0a creates new scroll container RTTs. This forces Phase 0c to create fresh bind groups pointing to the correct GPU textures.

## Bug 3: Interaction state not reflected in cached RTT (FIXED)

**Commit:** (see git log for fix commit)

**Root cause:** Cache validity only checked `rebuild_counter`. Interaction state changes (hover, pressed, focus) live in `InteractionContext` and do not increment `rebuild_counter` (only `set_root()` does that). The cache remained valid, the subtree was skipped, and the RTT showed stale interaction state.

**Fix (two parts):**

1. **Scene generation** (`renderer.rs`): When `InteractionContext::is_animating()` returns true, pass empty `cached_keys` to scene generation so the scroll container subtree is fully traversed with current hover/pressed styles.

2. **Phase 0a** (`compositor.rs`): Replace the `rebuild_counter`-based cache validity check with a check for fresh quad groups. If the scene generated fresh data for a scroll container (key appears in `group_ranges`), always re-render to the RTT. Reuse the existing `Arc<ViewTreeTarget>` texture to avoid GPU allocation churn during animations. When all springs settle, the subtree is skipped again and the cache kicks in.

A previous attempt to fix this via `interaction_version` failed because the scene generation skip and Phase 0a rendering decision used different validity criteria. The new approach uses a single criterion (do fresh groups exist?) that is always consistent with the scene generation decision.

## Architectural Root Cause

All three bugs stem from the same design problem: `Overflow::Scroll` is implicitly coupled to RTT caching. Every `Overflow::Scroll` container with a `key` triggers the full RTT cache path (offscreen render, cache management, blit compositing). This is appropriate for scroll containers with heavy off-screen content (lists, tables) but harmful when applied to the top-level app wrapper, which contains all interactive content.

See `<workspace>/lumina-ui/docs/SCROLL_RTT_DECOUPLING.md` for the design to fix this.
