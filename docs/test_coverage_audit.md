# Lumina Test Coverage Audit

**Date:** 2026-03-06
**Last Updated:** 2026-03-14

## Summary

| Metric | Count |
|--------|-------|
| **Unit tests** | 2,384 passing, 0 failing, 3 ignored |
| **Unit tests (with dev-tools)** | ~2,577 passing, 0 failing, 3 ignored |
| **Integration test files** | 27 (compile, 25 GPU tests ignored in CI) |
| **Total source lines** | ~105k |
| **Total source files** | ~140 |

## Critical Issues

All previously-critical issues have been resolved:

- ~~All integration tests broken~~ — **FIXED.** `font_family` field added to all `PositionedText` initializers. All integration tests compile.
- ~~Failing unit test (`view_tree_generate_quads_with_outline`)~~ — **FIXED.** Outline width assertion corrected.

## Coverage by Module

### Well-Tested (good coverage)

| Module | Lines | Tests | Notes |
|--------|-------|-------|-------|
| `api/` | 16,109 | 538 | Excellent. Style, View, Quad, events, IME, drag-drop all well covered |
| `compositor/` | 20,956 | 356 | Core compositor well tested |
| `layout/` | 10,776 | 239 | ViewTree has 140+ tests in dedicated file |
| `text/` | 9,406 | 219 | Field, selection, renderer, undo all covered |
| `backend/` | 23,177 | 272 | Buffers, materials, pipelines covered |
| `math/` | 3,264 | 83 | Spring, timing, keyframe, blur, quaternion all tested |
| `memory/` | 1,043 | 38 | Pool allocators well tested |
| `a11y/` | 2,760 | 40 | Announcer, node, tree covered |
| `platform/desktop/` | 3,027 | 85 | Clipboard, dialogs, menu, prefs, tray all tested |
| `engine/` | 1,360 | 29 | Damage tracking, interpolation covered |
| `tools/` | 4,936 | 167 | All 6 submodules tested (requires `dev-tools` feature) |

### Untested Files (>100 LOC, no `#[cfg(test)]`)

These are the **highest-priority gaps**, sorted by size:

| File | Lines | Risk |
|------|-------|------|
| ~~`compositor/render/text.rs`~~ | ~~909~~ | ~~**HIGH**~~ — **COVERED** (22 unit tests for extracted logic + 8 existing integration tests) |
| ~~`layout/view_tree_events.rs`~~ | ~~872~~ | ~~**HIGH**~~ — **COVERED** (60 tests) |
| `backend/headless.rs` | 736 | MEDIUM — test infrastructure itself |
| ~~`layout/view_tree_render.rs`~~ | ~~719~~ | ~~**HIGH**~~ — **COVERED** (30 tests) |
| `layout/view_tree_text.rs` | 452 | MEDIUM — text layout in view tree |
| `api/style/style_override.rs` | 404 | MEDIUM — style override application |
| `layout/view_tree_winit.rs` | 358 | LOW — winit event translation |
| `web/ime.rs` | 345 | LOW — wasm32-only |
| `compositor/render/feedback.rs` | 283 | MEDIUM — feedback blur rendering |
| ~~`layout/view_tree_hit_test.rs`~~ | ~~282~~ | ~~MEDIUM~~ — **COVERED** (26 tests) |
| `compositor/render/composite.rs` | 267 | MEDIUM — composite render pass |
| `api/style/enums.rs` | 223 | LOW — enum definitions |
| `compositor/overlay.rs` | 222 | MEDIUM — overlay rendering |
| `compositor/render/text_helpers.rs` | 193 | LOW — helper functions |
| `api/color.rs` | 145 | LOW — color utilities |
| `layout/tree_helpers.rs` | 137 | LOW — helper functions |
| `layout/style_convert.rs` | 112 | LOW — style conversion |

### Platform-Specific (untestable on macOS)

| Module | Lines | Notes |
|--------|-------|-------|
| `platform/drm/` | 1,717 | Has test modules but gated behind `target_os = "linux"` + `platform-drm` |
| `platform/input/` | 1,724 | Same — evdev, touch, mock all have tests but Linux-only |
| `web/` | 2,496 | wasm32-only; `web/ime.rs` (345 lines) and `web/bridge.rs` (1,616 lines) untested |

## Recommendations (Priority Order)

### ~~P0 — Fix broken tests~~ DONE

All integration tests compile and pass. Failing unit test fixed.

### ~~P1 — Cover high-risk untested code~~ DONE

3. ~~**Add tests for `layout/view_tree_events.rs`**~~ — **DONE.** 60 tests added covering: dispatch_click, compute_click_count, handle_result, pointer routing (down/up/move/capture), hover enter/leave, focus/blur callbacks, scroll event dispatch & bubbling, tab navigation, shift+tab, space/enter activation, arrow key focus groups, key_down/key_up dispatch, char events, is_view_focusable, cursor_for_view, pointer capture/release, double-click interval/distance, focus wrapping, local coordinates, ConsumeAndCapture/Release, context menu.

4. ~~**Add tests for `compositor/render/text.rs`**~~ — **DONE.** Pure logic extracted into 4 testable functions (partition_queued_text, group_by_clip_bounds, normalize_text_z_values, partition_plain_styled) with 22 unit tests. Remaining GPU render pass code (buffer writes, bind groups, draw calls) is covered by 8 existing integration tests in `tests/features/text_quad_z_ordering.rs` and golden tests in `tests/visual/text.rs`.

5. ~~**Add tests for `layout/view_tree_render.rs`**~~ — **DONE.** 23 new tests added (30 total with existing 7) covering: intersect_clip_rects, clip_shapes_match, alpha_masks_match, add_quad_to_group, merge_clip_groups, per_edge_border_quads, apply_opacity_to_borders, generate_outline_quad, generate_quads (z-inheritance, transparency, outline ordering), generate_clipped_quads (overflow:hidden).

6. ~~**Add tests for `layout/view_tree_hit_test.rs`**~~ — **DONE.** 26 tests added covering: node_at (root, outside, deepest child, pointer_events), get_bounds, find_interactive_ancestor (self, parent, none, unknown), find_scrollable_ancestor (self, parent, none), scrollable_view_at, interactive_view_at (direct, bubbling, outside), interactive_key_at, for_each_view (count, depth-first order), view_contains_recursive.

### P2 — Cover medium-risk untested code

7. **Add tests for `api/style/style_override.rs`** (404 lines) — Style override logic is tested indirectly via `style_tests.rs` but has no dedicated unit tests for edge cases (partial overrides, chaining, reset behavior).

8. **Add tests for `compositor/render/feedback.rs`** (283 lines) — Feedback blur rendering path.

9. **Add tests for `compositor/render/composite.rs`** (267 lines) — Composite render pass orchestration.

10. **Add tests for `compositor/overlay.rs`** (222 lines) — Overlay rendering logic.

11. **Add tests for `layout/view_tree_text.rs`** (452 lines) — Text measurement and layout within the view tree.

### P3 — CI and infrastructure

12. **Run `cargo test --features full` in CI** — Ensures `dev-tools` tests (167 tests) and all feature-gated tests are validated on every commit.

13. **Add cross-compilation CI for Linux** — The `platform/drm/` and `platform/input/` modules have tests but they can only run on Linux. At minimum, verify they compile.

14. **Add wasm32 compilation check** — The `web/` module (2,496 lines) has minimal test coverage. A `cargo check --target wasm32-unknown-unknown` step in CI would catch regressions.

## How to Run Tests

```bash
# Unit tests (default features)
cargo test --features testing --lib

# Unit tests including dev-tools
cargo test --features testing,dev-tools --lib

# Integration tests (currently broken)
cargo test --features testing

# Golden image tests
cargo test --features testing -- --ignored

# Update golden baselines
UPDATE_GOLDEN=1 cargo test --features testing -- --ignored
```
