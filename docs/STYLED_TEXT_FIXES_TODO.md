# Styled Text Outline Rendering - Remaining Fixes

## Context

The styled text rendering system has been implemented with outlines, shadows, and gradients. However, there are still visual artifacts in the outline rendering that need to be fixed.

## Current Implementation

### Files
- `src/backend/shaders/styled_text.wgsl` - Fragment shader with 8-tap outline kernel
- `src/backend/buffers.rs` - `StyledTextInstance` struct (160 bytes) with `glyph_uv_bounds` field
- `src/text/mod.rs` - `prepare_buffer_styled()` expands quads for outline/shadow padding
- `examples/styled_text_demo.rs` - Demo showing various styled text effects

### How It Works
1. Glyph quads are expanded by `outline_width` (and shadow extent) to make room for effects
2. UV coordinates are expanded proportionally, with original glyph bounds stored in `glyph_uv_bounds`
3. Shader samples at 8 directions (cardinal + diagonal) to create dilated glyph mask
4. Outline ring = `clamp(dilated_alpha - fill_alpha, 0, 1)`
5. Layers composited: shadow (back) -> outline ring (middle) -> fill (front)

### Known Issues
The outline still has visual artifacts. Possible causes to investigate:

1. **UV scale calculation** - The `uv_scale` is calculated from the expanded UV range divided by expanded size, but sampling offsets are in pixels. May need to use original glyph dimensions for correct pixel-to-UV conversion.

2. **Outline width in shader vs pixel space** - The outline_width is scaled by HiDPI factor in `scaled()`, but the UV-to-pixel relationship may not account for this correctly.

3. **8-tap kernel gaps** - Even with 8 taps, there may be gaps in the outline at certain angles. Consider:
   - 12-tap or 16-tap kernel for smoother coverage
   - Distance field approach instead of max-of-samples
   - Multiple passes at different radii

4. **Antialiasing at outline edges** - The current approach has hard edges where `outline_ring_alpha` transitions. Could add smoothstep or distance-based falloff.

5. **Transform interaction** - When rotation/skew is applied, the outline sampling directions don't rotate, potentially causing asymmetric outlines.

## To Reproduce

```bash
cargo run --example styled_text_demo
```

Look at:
- "BOLD OUTLINE" text - yellow outline around dark text
- "Slightly Rotated" - outline with rotation transform
- "Animated Style" - outline with animated skew

## Suggested Approach

1. Add debug visualization to see the raw `outline_alpha` and `fill_alpha` values
2. Check if the UV scale calculation is correct for the expanded quads
3. Consider switching to a distance-based outline approach:
   ```wgsl
   // Instead of max-of-samples, compute approximate distance to glyph edge
   let dist = compute_distance_to_edge(uv, glyph_uv_bounds);
   let outline_alpha = smoothstep(outline_width, outline_width - 1.0, dist);
   ```
4. Test with simpler cases (no transforms, single character) to isolate the issue

## Reference

The original implementation plan is in `docs/STYLIZED_MENU_PLAN.md` (Phase 1: Text Effects).
