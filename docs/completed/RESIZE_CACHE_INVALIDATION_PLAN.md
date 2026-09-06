# Resize Cache Invalidation Plan

> **Status:** COMPLETE. `Compositor::resize` clears the content layer cache, and the
> scene cache invalidates itself from `compute_layout` when the viewport changes, so no
> caller has to clear it by hand. The unused `set_compositor_size` / `set_physical_size`
> helpers named below were deleted when this plan was closed.
>
> **Goal:** Fix window resize stretching caused by stale scroll container RTT textures and scene cache fragments.

---

## Root Cause

When `scroll(true)` wraps the app in a scroll container, the content layer cache renders scroll content to an offscreen RTT (render-to-texture). On window resize:

1. `compositor.resize()` updates `physical_size`, recreates render targets, and clears blur/bind group caches
2. **But `content_layer_cache` is NOT cleared** — old RTT textures persist at old dimensions
3. **And `scene_cache` fragments are NOT cleared** — baked clip rects reflect old viewport

In Phase 0a of `render_clipped_quads` (`compositor.rs:3829`), fresh scroll content **reuses** the old cached RTT texture:

```rust
let target = self.content_layer_cache.get(key)
    .and_then(|entry| entry.target.clone())  // OLD target at OLD size
    .unwrap_or_else(|| Arc::new(ViewTreeTarget::new(&device, format, width, height)));
```

The frame uniform sets `viewport_size` to the **new** window dimensions. The shader converts pixel coordinates to NDC using the new viewport, but renders into the old-sized texture. The blit then maps this mismatched content to the new window, causing uniform stretching.

**Proof:** Setting `scroll(false)` (no scroll container → no content layer cache → no RTT) eliminates the stretching entirely.

---

## Fix

### 1. Clear content layer cache on compositor resize

**File:** `src/compositor/compositor.rs`, in `fn resize()`

Add `self.content_layer_cache.clear()` alongside the existing blur cache and bind group cache clears. This drops all cached RTT textures, forcing fresh allocation at the new size on the next frame.

### 2. Clear scene cache on resize (via public API)

**File:** `src/layout/view_tree.rs`

`clear_scene_cache()` already exists (line 1042) with the correct docstring: *"Call after window resize."* It has zero callers from the resize path.

The scene cache lives on `ViewTree`, which the compositor doesn't own. The caller (lumina-ui's app runner or the Renderer's frame helper) must call it when handling a resize event. The lumina-ui uncommitted changes already do this — this plan formalizes it.

For the Renderer convenience API: add a method that clears both compositor caches AND signals that the ViewTree scene cache should be invalidated.

### 3. Remove dead code

- Remove `set_compositor_size()` / `set_physical_size()` — these were meant as a "sync actual texture dims" safety net but were never wired in. The real fix is proper cache invalidation, not syncing stale state.
- Remove debug `eprintln!` logging in `resize()` and `frame()`.

---

## Changes

### `src/compositor/compositor.rs`

In `fn resize()`, after the existing blur cache clear:

```rust
// Content layer RTT textures are allocated at the old viewport size.
// Rendering with new viewport_size uniform into old-sized textures
// causes stretching. Clear so fresh textures are allocated.
self.content_layer_cache.clear();
```

### `src/backend/renderer.rs`

1. Add a `clear_caches()` method that clears compositor-side caches (for callers that handle resize themselves).
2. Have `resize()` call it automatically.
3. Remove debug `eprintln!` in `resize()` and `frame()`.
4. Remove unused `set_compositor_size()`.

### Caller responsibility (lumina-ui)

The ViewTree's scene cache must be cleared by the resize handler:

```rust
// In Resized handler:
if let Some(tree) = &mut self.view_tree {
    tree.clear_scene_cache();
}
```

This is already present in the lumina-ui uncommitted changes.

---

## Verification

1. Run `widgets_demo` with `scroll(true)` (default)
2. Resize window in all directions
3. Content should not stretch — it should re-layout and re-render at the correct scale
4. Hit testing should continue to work at correct positions
5. Scroll functionality should work after resize
6. Run `cargo test --features testing --lib` to verify no regressions
