# Lumina Test Coverage Audit

**Date:** 2026-03-06

## Summary

| Metric | Count |
|--------|-------|
| **Unit tests** | 1,916 (1,912 passing, 1 failing, 3 ignored) |
| **Integration test files** | 27 (all **broken** — won't compile) |
| **Tools module tests** | 167 (behind `dev-tools` feature) |
| **Platform tests (desktop)** | 86 |
| **Total source lines** | ~105k |
| **Total source files** | ~140 |

## Critical Issues

### 1. All integration tests are broken

All 29 `tests/` files fail to compile due to `missing field 'font_family' in initializer of 'PositionedText'` (29 errors). This was introduced in commit `598126d` (font_family support) but the integration tests weren't updated. **~250 integration tests are currently untestable.**

### 2. One failing unit test

`layout::view_tree_tests::view_tree_generate_quads_with_outline` — assertion failure: outline width expected 106.0, got 102.0. Likely a regression from a recent layout change.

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
| `compositor/render/text.rs` | 909 | **HIGH** — text rendering logic |
| `layout/view_tree_events.rs` | 872 | **HIGH** — event dispatch |
| `backend/headless.rs` | 736 | MEDIUM — test infrastructure itself |
| `layout/view_tree_render.rs` | 719 | **HIGH** — render data generation |
| `layout/view_tree_text.rs` | 452 | MEDIUM — text layout in view tree |
| `api/style/style_override.rs` | 404 | MEDIUM — style override application |
| `layout/view_tree_winit.rs` | 358 | LOW — winit event translation |
| `web/ime.rs` | 345 | LOW — wasm32-only |
| `compositor/render/feedback.rs` | 283 | MEDIUM — feedback blur rendering |
| `layout/view_tree_hit_test.rs` | 282 | MEDIUM — hit testing |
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

### P0 — Fix broken tests

1. **Fix integration tests** — Add `font_family: None` (or default) to all `PositionedText` initializers in `tests/`. This unblocks ~250 integration tests.

2. **Fix the failing unit test** — `view_tree_generate_quads_with_outline` in `src/layout/view_tree_tests.rs:593`.

### P1 — Cover high-risk untested code

3. **Add tests for `layout/view_tree_events.rs`** (872 lines) — Event dispatch is core functionality with no direct unit tests. Cover pointer routing, keyboard dispatch, and event bubbling.

4. **Add tests for `compositor/render/text.rs`** (909 lines) — Text rendering path is completely untested. Verify text quad generation, positioning, and z-ordering.

5. **Add tests for `layout/view_tree_render.rs`** (719 lines) — Render data generation for the view tree. Verify quad emission, transform application, and clipping.

6. **Add tests for `layout/view_tree_hit_test.rs`** (282 lines) — Hit testing affects all pointer interactions. Verify overlap detection, z-order respect, and clipping boundaries.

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
