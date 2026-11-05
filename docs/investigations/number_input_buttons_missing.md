# Investigation: Number Input Buttons Missing in Clipped Path

## Symptom

The number input demo (lumina-ui) shows up/down stepper buttons in the **non-clipped path** (`render_with_auto_backdrop`) but they disappear in the **clipped path** (`render_clipped_quads`). The buttons use icon quads (not text).

## Cause

Commit `f857cb2` (interleave stencil and non-stencil groups) re-broke something that commit `82fec05` had previously fixed. The alpha mask auto-promotion (`ebb1fa0`) also interacts — the outer InputView container has `overflow:hidden + corner_radius`, which now routes children through alpha mask RTT compositing instead of stencil.

## What We Know

- **Headless tests pass**: `number_input_buttons_visible_headless` and `number_input_buttons_visible_at_scale_2` both pass with all commits applied. These tests use solid-color button backgrounds, not icons.
- **Live app fails**: The real number input uses icon quads for ^ v arrows. These icons disappear in the clipped rendering path.
- **Non-clipped path works**: `render_with_auto_backdrop` (no clip groups) renders the icons correctly.
- **f857cb2 alone doesn't break tests**: With only the interleaving commit (stencil path still active), the headless tests pass.

## View Tree Structure (lumina-ui NumberInput)

```
InputView (overflow:hidden + corner_radius → alpha mask)
├── value_view (overflow:hidden → clip_rect only)
│   └── text / cursor
└── stepper_column (overflow:hidden → clip_rect only)
    ├── up_btn (icon quad)
    └── down_btn (icon quad)
```

All children inherit the outer container's alpha mask. Each child's quads end up in alpha-mask groups with different `clip_rect` values (from their respective `overflow:hidden`).

## Investigation Areas

### 1. Alpha mask RTT rendering of icon quads

The button icons may use textures or specific material properties. Verify that the RTT pass in the interleaving code correctly passes `textures` and sets up bind groups. The RTT pass uses `viewport_offset` to translate screen coordinates into RTT space — verify icon quads at the right edge of the container don't fall outside the RTT viewport.

The RTT viewport is `(mask_w, mask_h)` = the outer container's physical pixel dimensions. The viewport offset is `(mask_x, mask_y)`. The vertex shader maps: `ndc = ((world_pos - viewport_offset) / viewport_size) * 2.0 - 1.0`. A button quad at `(mask_x + dx, mask_y + dy)` should map to `(dx/mask_w * 2 - 1, ...)` — within the RTT. Check whether the button quads' world positions are actually within the mask bounds.

### 2. Multiple alpha-mask groups sharing the same mask bounds

The InputView's children have different `clip_rect` values, so they end up in different `ClippedQuadGroup`s. But all share the same `alpha_mask` (inherited from the outer container). Each group gets its own RTT + mask + blit cycle. Multiple blits to the same `dest_rect` should composite correctly via `ALPHA_BLENDING`:

- Transparent source pixels (where RTT has no content): output alpha = 0 → destination preserved
- Opaque source pixels: blend on top of destination

Verify this works correctly by checking: (a) RTT clear color is TRANSPARENT, (b) mask shader outputs alpha = 0 for source_alpha = 0, (c) blend state is correct.

### 3. Group ordering and the interleaving loop

The unified loop in `render_clipped_quad_groups` processes groups in order. For alpha-mask groups, it looks up pre-computed `AlphaMaskWork` by group index. Verify:

- All alpha-mask groups get work items (none silently skipped due to `content_count == 0` or zero mask dimensions)
- The `mask_work_pos` advancement is correct and doesn't skip work items
- No non-stencil batch run accidentally consumes an alpha-mask group's index range

### 4. Content layer cache interaction

The live renderer uses content layer caching for scroll containers. If the number input is inside a scroll container, its quads might be routed through the content layer cache instead of direct rendering. Check whether the scroll container key affects alpha-mask group rendering.

### 5. Comparison test gap

The existing headless test (`number_input_buttons_visible_headless`) uses solid-color backgrounds, not icons. To reproduce the live bug:

- Add a test that uses the actual lumina-ui number input widget (requires lumina-ui dependency)
- OR add a test with textured/icon quads inside an overflow:hidden + corner_radius container
- OR use the MCP server to screenshot the live number input demo and compare clipped vs non-clipped rendering

## Reproduction

```bash
# In lumina-ui repo:
cargo run --example number_input_demo

# Compare with non-clipped path by temporarily switching
# the renderer from animated_clipped_view_tree() to add_view_tree()
```

## Files

- `src/compositor/compositor.rs` — `render_clipped_quad_groups` (interleaving loop, alpha mask RTT rendering)
- `src/layout/view_tree_render.rs` — alpha mask auto-promotion (3 copies)
- `src/layout/view_tree_scene.rs` — alpha mask auto-promotion (scene path)
- `src/backend/shaders/sdf.wgsl` — `fs_mask_write` (mask shape rendering)
- `src/backend/shaders/blit.wgsl` — `fs_masked_blit` (RTT compositing)
- `src/backend/pipelines/blit.rs` — `MaskedBlitPipeline::encode`
- `tests/visual/overflow_clip_corner_radius.rs` — existing button visibility tests
