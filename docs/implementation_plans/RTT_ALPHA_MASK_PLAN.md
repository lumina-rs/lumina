# RTT Alpha Mask Support Plan

**Status:** NOT STARTED
**Prerequisite:** Current workaround renders alpha-mask groups in scroll container RTT with scissor-only clipping (no SDF masking). This plan adds full alpha mask support.

## Problem

`render_clipped_quad_groups_to_target` (the RTT rendering path for scroll containers) originally skipped alpha-mask groups entirely, making content inside views with rounded corners + `overflow:hidden` invisible. The current workaround renders these groups with scissor-rect clipping but without the SDF alpha mask, losing antialiased rounded-corner clipping inside scroll containers.

## Architecture

The main renderer's alpha mask pipeline (`render_clipped_quad_groups` in compositor.rs ~line 3580) works in three phases per coalesced mask group:

1. **Content pass:** Render masked quads to a temporary RTT (cleared to transparent)
2. **Mask pass:** Render SDF shape (rounded rect, ellipse, etc.) to an R8 mask texture via `sdf_mask_write` pipeline
3. **Composite pass:** Blit content RTT to screen, multiplied by mask texture, via `masked_blit` pipeline

For scroll container RTT targets, this pipeline needs to composite into the scroll container's RTT instead of the screen.

## Implementation

### Phase 1: Refactor mask pipeline into reusable function

Extract the alpha mask rendering loop from `render_clipped_quad_groups` into a standalone function:

```rust
fn render_alpha_mask_groups(
    resources: &mut CompositorResources,
    encoder: &mut wgpu::CommandEncoder,
    target: &wgpu::TextureView,        // screen OR scroll RTT
    group_ranges: &[ClippedGroupRange],
    scaled_quad_buffer: &[QuadInstance],
    frame_uniforms_offset: u32,
    width: u32,
    height: u32,
    scale: f32,
    textures: Option<&TextureManager>,
    filter: impl Fn(&ClippedGroupRange) -> bool,
) -> Result<(), CompositorError>
```

This function:
- Coalesces consecutive alpha-mask groups sharing the same mask
- Allocates temporary content RTT + R8 mask texture from `AlphaMaskTargetPool`
- Renders content to temporary RTT with per-group scissor rects
- Renders SDF mask shape to R8 texture
- Composites (content * mask) onto `target` via `masked_blit`

The `target` parameter is the key change: currently it's always the screen surface; this makes it accept the scroll container's RTT.

### Phase 2: Call from RTT path

In `render_clipped_quad_groups_to_target`, after the existing scissor-only render pass:

```rust
// After the main scissor-clipped pass, handle alpha-mask groups
// with the full mask pipeline (content RTT + SDF mask + masked blit).
render_alpha_mask_groups(
    resources, encoder, target, // scroll container's RTT
    group_ranges, scaled_quad_buffer,
    frame_uniforms_offset, width, height, scale, textures,
    |gr| filter(gr),  // same scroll-container filter
)?;
```

Remove the current workaround that renders alpha-mask groups without masking.

### Phase 3: Target pool management

The `AlphaMaskTargetPool` allocates temporary RTTs for the content pass. When rendering alpha masks into a scroll container's RTT (which is itself a temporary target), the pool needs to handle nested allocation correctly:

- The scroll container RTT is owned by `ContentLayerCache`
- The alpha mask temporary RTTs are owned by `AlphaMaskTargetPool`
- These are independent pools; no nesting conflict

The mask pool's `reset()` is called at frame end. Verify it's called after both the main render and any scroll container RTT renders.

### Phase 4: Stencil groups (future)

Stencil-clipped groups (`has_stencil`) are also skipped in the RTT path. The same pattern applies: extract the stencil pipeline into a reusable function parameterized by target. Lower priority since stencil clips are less common than alpha masks.

## Validation

- Rounded-corner cards inside scroll containers should have antialiased edges
- Nested alpha masks (mask inside mask inside scroll) should compose correctly
- Golden tests: add scroll container variants of existing alpha mask tests
- Performance: verify no extra allocations per frame (pool reuse)

## Files

| File | Change |
|------|--------|
| `src/compositor/compositor.rs` | Extract `render_alpha_mask_groups`, call from RTT path |
| `src/compositor/resources.rs` | Ensure `AlphaMaskTargetPool` supports concurrent scroll + mask targets |
| `tests/visual/alpha_masks.rs` | Add scroll container alpha mask golden tests |

## Complexity

Medium. The alpha mask pipeline already works for the main screen pass. The main work is extracting it into a target-parameterized function and verifying pool management. No new shaders or GPU concepts needed.
