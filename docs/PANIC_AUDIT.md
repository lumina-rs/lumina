# Panic Audit — Zero Panics Initiative

**Date:** 2025-03-16
**Goal:** Eliminate all panic-producing code from production paths. Panics are only acceptable in tests and examples.
**Rule:** Return `Result` or `Option`. Panics only in `#[test]`, `#[cfg(test)]`, `_tests.rs` files, `tests/`, `examples/`, and `src/testing/`.

## How to Use This File

Work through each item top-to-bottom (critical first). For each fix:
1. Read the file and understand the context around the listed line
2. Replace the panic-producing pattern with a fallible alternative (`Result`, `Option`, `if let`, etc.)
3. Propagate the change to callers as needed
4. Run `cargo test --features testing --lib` to verify nothing breaks
5. Mark the item `[x]` when done

Line numbers are approximate — search for the pattern if they've drifted.

---

## Caller Impact Summary

Most fixes are **self-contained** — just swap `.unwrap()` for `if let` or add a default. Only 3 items require signature changes that ripple to callers:

| Item | Signature Change | Callers to Update | Notes |
|------|-----------------|-------------------|-------|
| **C1** | `value() -> T` → `value() -> Option<T>` | **1 production** (`math/timing.rs:535` — `retarget()`), rest are tests/docs | `retarget` calls `self.value()` to get current position. Could use `.unwrap_or(self.start)` as fallback. |
| **H1** | `read_pixels() -> Vec<u8>` → `read_pixels() -> Result<Vec<u8>, HeadlessError>` | **4 internal** (`save_png`, `save_animation`, `save_view_tree_animation`, and one more in headless.rs) + 1 in `testing/compositor_harness.rs` | All callers are in the headless/testing subsystem. `save_png` already returns `Result` so propagation is natural. The compositor_harness caller is test-only (`.expect()` is fine there). |
| **H3** | `plan_feedback()` → returns `Option`/`Result` | **1 caller** (`compositor/render/mod.rs:925`) | `pub(crate)` method, single call site. Easy propagation. |

**Everything else (C2, C3, H2, H4–H11, all L*) is self-contained** — the fix is local (`if let`, `unwrap_or`, `continue`, guard clause) with zero caller changes.

**Total caller updates: ~6**, all within the same crate, mostly in the headless/testing subsystem.

---

## Critical — Explicit panics in production methods

### C1. `src/math/keyframe.rs:447` — `panic!()` in public method
- [ ] **Fix:** `pub fn value(&self) -> T` panics if `self.keyframes.is_empty()`
- **Pattern:** `panic!("KeyframeAnimation has no keyframes")`
- **Fix approach:** Return `Option<T>` instead. Callers should handle `None`.

### C2. `src/layout/view_tree_render.rs:950` — `unreachable!()`
- [ ] **Fix:** Match arm `_ => unreachable!()` on border iteration (fixed 4-element array, indices 0..4)
- **Pattern:** `_ => unreachable!()`
- **Fix approach:** This is truly unreachable since the iterator is `0..4`, but to satisfy the zero-panics rule, either remove the catch-all arm (if the match is exhaustive on a bounded type) or return a default/skip with `_ => continue`.

### C3. `src/api/quad.rs:717` — `unreachable!()`
- [ ] **Fix:** Same 4-element border iteration pattern as C2
- **Pattern:** `_ => unreachable!()`
- **Fix approach:** Same as C2.

---

## High — `.unwrap()`/`.expect()` on operations that can realistically fail

### H1. `src/backend/headless.rs:350` — `.expect()` on GPU pixel readback
- [ ] **Fix:** `read_pixels_blocking(&self.device).expect("Failed to read pixels from GPU")`
- **Why it can fail:** GPU device lost, out of memory, buffer mapping failure
- **Fix approach:** Change the containing method to return `Result`. Propagate to callers.

### H2. `src/backend/headless.rs:762` — `.expect()` on transform
- [ ] **Fix:** `tree.transform().expect("needs_rtt requires transform")`
- **Why it can fail:** Relies on implicit invariant between `needs_rtt()` and `transform()` — if they diverge, this panics
- **Fix approach:** Use `if let Some(transform) = tree.transform()` and skip/return early if `None`.

### H3. `src/compositor/render/plans.rs:87` — `.expect()` on feedback config
- [ ] **Fix:** `self.state.feedback_config.expect("plan_feedback called without feedback config")`
- **Why it can fail:** Caller precondition — internal API misuse
- **Fix approach:** Return `Result` or `Option` from the method. Let callers handle missing config.

### H4. `src/compositor/render/text.rs:366` — `.expect()` on text style
- [ ] **Fix:** `text.style.expect("styled text must have style")`
- **Why it can fail:** If a text item enters the styled text code path without a style set
- **Fix approach:** Use `if let Some(style) = text.style` or return a `Result`.

### H5. `src/compositor/render/text.rs:844` — `.expect()` on vibrant config
- [ ] **Fix:** `text_items[0].vibrant.as_ref().expect("vibrant text must have vibrant config")`
- **Why it can fail:** Same pattern as H4 — caller precondition
- **Fix approach:** Use `if let Some(config) = ...` and skip/return if missing.

### H6. `src/compositor/state.rs:547,550` — `.unwrap()` on dynamic threshold
- [ ] **Fix:** Two `.unwrap()` calls on `dynamic_threshold` inside `ContentSelector` match arms
- **Pattern:** `batch_min_z < dynamic_threshold.unwrap()` and `batch_min_z >= dynamic_threshold.unwrap()`
- **Why it can fail:** Relies on `is_dynamic()` correctly matching these selector variants. Adding a new dynamic variant without updating `is_dynamic()` causes a panic.
- **Fix approach:** Use `dynamic_threshold.unwrap_or(0.0)` or restructure so the threshold is computed/passed directly in the match arm.

### H7. `src/layout/view_tree_events.rs:391-393` — Triple-chained `.unwrap()` in drag handling
- [ ] **Fix:** Three consecutive `.unwrap()` calls:
  ```rust
  let view = self.find_view_recursive(&self.root, view_id).unwrap();
  let drag_config = view.drag_config().unwrap();
  let source = drag_config.source.as_ref().unwrap();
  ```
- **Why it can fail:** View tree mutation between check and lookup, stale `view_id`
- **Fix approach:** Use `if let` chain or early return. If any is `None`, log and return gracefully.

### H8. `src/layout/view_tree_events.rs:1109` — `.unwrap()` on drag interaction take
- [ ] **Fix:** `let mut drag = self.drag_interaction.take().unwrap()`
- **Why it can fail:** Protocol violation (e.g., duplicate pointer-up events)
- **Fix approach:** `if let Some(mut drag) = self.drag_interaction.take() { ... } else { return; }`

### H9. `src/layout/view_tree_events.rs:1125` — `.unwrap()` on drag interaction take
- [ ] **Fix:** `let drag = self.drag_interaction.take().unwrap()`
- **Why it can fail:** Same as H8
- **Fix approach:** Same as H8.

### H10. `src/layout/view_tree_events.rs:1145` — `.unwrap()` on drag interaction take
- [ ] **Fix:** `let drag = self.drag_interaction.take().unwrap()`
- **Why it can fail:** Same as H8
- **Fix approach:** Same as H8.

### H11. `src/compositor/compositor.rs:3052` — `.unwrap()` on alpha mask
- [ ] **Fix:** `let mask_region = gr.alpha_mask.as_ref().unwrap()`
- **Why it can fail:** Relies on `gr.has_alpha_mask` bool being in sync with `gr.alpha_mask: Option<...>`
- **Fix approach:** Use `if let Some(mask_region) = gr.alpha_mask.as_ref()`. Consider removing the `has_alpha_mask` bool entirely and just using the `Option`.

---

## Low — Logically infallible but technically panic paths

These are structurally guaranteed to never fail, but still contain `.unwrap()`/`.expect()`. Fix last, or leave with a justifying comment if the code is clearer with them.

### L1. Bind group cache `.expect("just inserted")` pattern (~10 sites)
- [ ] **Fix sites:**
  - `src/backend/pipelines/blit.rs:338`
  - `src/backend/pipelines/dual_filter.rs:446`
  - `src/backend/pipelines/kawase.rs:289`
  - `src/backend/pipelines/feedback.rs:354`
  - `src/backend/pipelines/blur.rs:297`
  - `src/backend/pipelines/material.rs:925,1003`
  - `src/backend/pipelines/text.rs:290,562`
  - `src/backend/pipelines/sdf_text.rs:280`
- **Pattern:** Insert into cache, then immediately `.get().expect("just inserted")`
- **Fix approach:** Use the `entry()` API to get a reference directly from insertion, or use `[]` indexing if the map type supports it. Alternatively, restructure to avoid the lookup-after-insert.

### L2. `src/backend/pipelines/vibrant_text.rs:394,404` — `.unwrap()` guarded by `contains_key()`
- [ ] **Fix:** `cache.get(&key).unwrap()` inside a `if cache.contains_key(&key)` block
- **Fix approach:** Use `if let Some(entry) = cache.get(&key)` instead of check-then-get.

### L3. `src/backend/render_targets.rs:719,827` — `.expect()` on depth/stencil mode
- [ ] **Fix:** Mode comes from an existing buffer that was created with a valid mode
- **Fix approach:** Use `unwrap_or` with the known valid mode, or restructure the match.

### L4. `src/backend/render_targets.rs:726` — `.unwrap()` on `Option::take()`
- [ ] **Fix:** `self.normal_target.take().unwrap()` inside `if let Some(ref normal) = self.normal_target`
- **Fix approach:** Restructure to use `if let Some(old_normal) = self.normal_target.take()`.

### L5. `src/layout/tree_helpers.rs:93` — `.unwrap()` on text content
- [ ] **Fix:** `view.text_content.as_ref().unwrap()` guarded by `needs_lazy_measure` which checks `is_some()`
- **Fix approach:** Use `if let Some(tc) = view.text_content.as_ref()`.

### L6. `src/tools/physics_recorder.rs:316` — `.expect()` on Vec-to-array conversion
- [ ] **Fix:** `frames.try_into().expect("invariant: Vec has exactly MAX_FRAMES elements")`
- **Fix approach:** Use `.unwrap_or_else(|v| ...)` that handles the impossible case, or accept this as a valid invariant assertion.

### L7. `src/compositor/compositor.rs:2713` — `.expect()` on stencil mode
- [ ] **Fix:** `DepthStencilMode::StencilOnly` is always valid — the `expect` is on a constructor that can't fail for this variant
- **Fix approach:** Use `unwrap_or` or restructure to avoid the fallible call.

---

## Verification

After all items are fixed, run a project-wide check to confirm zero panics remain in production code:

```bash
# Check for remaining panic patterns in src/, excluding test files
rg '\.unwrap\(\)|\.expect\(|panic!\(|unreachable!\(|todo!\(|unimplemented!\(' src/ \
  --glob '!*test*' --glob '!src/testing/*' \
  -n
```

Then manually verify any remaining hits are inside `#[cfg(test)]` blocks.

Long-term, consider adding a CI lint (e.g., `clippy::unwrap_used`, `clippy::expect_used`) to prevent regressions.
