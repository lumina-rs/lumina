# Backdrop Blur Investigation Handover

**Date:** 2026-03-02
**Branch:** `unified-render-pipeline-invariant-fixes`
**Status:** IN PROGRESS - Two issues identified, one partially fixed, one unresolved

## Summary

Investigation into backdrop blur not working correctly in `liquid_glass_demo`. Two distinct issues were discovered:

1. **Sharp circles appearing through blur** - FIXED (but fix caused issue #2)
2. **Glass panel not transparent** - UNRESOLVED

## Issue 1: Sharp Circles Through Blur

### Symptom
When using `Material::liquid_glass()` with displacement enabled, sharp unblurred circles appeared in the center of what should be fully blurred content.

### Root Cause
The brightness adjustment was being applied in **linear color space**. In linear space, subtracting a constant value (e.g., -0.25) disproportionately affects values based on their magnitude:

```
sRGB 0.5 → linear 0.218 → subtract 0.25 → -0.032 → clamp to 0 → BLACK
sRGB 0.8 → linear 0.604 → subtract 0.25 → 0.354 → sRGB 0.62 → VISIBLE
```

This crushed the blurred (averaged/darker) values to black while preserving the brighter sharp pixels, causing sharp circles to "show through" the blur.

### Fix Applied
Moved brightness adjustment from linear space to sRGB space by reordering operations in `src/backend/shaders/material.wgsl`:

**Before:**
```wgsl
color = srgb_to_linear(sampled);
color = color + brightness;  // LINEAR SPACE - causes bug
color = apply_vibrancy(color);
color = linear_to_srgb(color);
```

**After:**
```wgsl
color = srgb_to_linear(sampled);
color = apply_vibrancy(color);
color = linear_to_srgb(color);
color = color + brightness;  // sRGB SPACE - fixes sharp circles
```

### Verification
- `debug_liquid_glass_preset` test shows proper blur without sharp circles
- `debug_liquid_glass_no_displacement` test continues to work correctly

## Issue 2: Glass Panel Not Transparent (UNRESOLVED)

### Symptom
After fixing issue #1, the `text_with_backdrop` test shows a nearly opaque glass panel instead of transparent glass with blurred text visible through it.

**Old behavior (correct):** Dark transparent glass with blurred text clearly visible
**New behavior (broken):** Light opaque-looking panel, blurred text barely/not visible

### What We Know

1. **The blur texture contains correct content.** Debug output showing raw sampled color from the blur texture displays the blurred text correctly.

2. **The issue is in material effect application.** When we skip all material effects and output raw blur sample, text is visible. When effects are applied, it becomes opaque.

3. **The glass panel quad has:**
   - `Color::WHITE.with_alpha(0.1)` background
   - `Material::liquid_glass()` which includes backdrop blur config with:
     - `blur_radius: 40.0`
     - `brightness: -0.25`
     - `vibrancy: 1.0`
     - `tint: Color::new(1.0, 1.0, 1.0, 0.78)` (white at 78% opacity)
     - `displacement_shape: ConvexLens`

4. **Attempted fixes that didn't work:**
   - Multiplicative brightness `color * (1.0 + brightness)` - made text visible but glass too light
   - Gamma-based brightness `pow(color, gamma)` - same issue, wrong approach entirely

### Key Insight (Unaddressed)
The problem is **not about brightness adjustment**. The problem is that the glass panel should be **transparent**, showing the blurred backdrop through it. Instead, something is making it appear opaque.

The old golden image shows:
- Dark glass panel
- Blurred text clearly visible THROUGH the glass ("fox jumps over the lazy dog", etc.)

The current rendering shows:
- Light/opaque panel
- No text visible through glass

### Likely Causes to Investigate

1. **Alpha/blending issue:** The material composite might be outputting with wrong alpha, or the blend state might be incorrect.

2. **Quad rendering order:** The glass panel quad itself (with `Color::WHITE.with_alpha(0.1)`) might be rendering on top of the blur composite and covering it.

3. **tint.a not being used correctly:** The `tint.a = 0.78` might have been used differently in the old code path.

4. **mask_alpha output:** The shader outputs `mask_alpha` for the alpha channel. This was a fix for a previous issue but might be causing the opacity problem.

## Current Code State

The shader currently has brightness applied as additive in sRGB space:
```wgsl
// in fs_material, after linear-to-sRGB conversion:
if abs(brightness) > 0.001 {
    color = vec4(color.rgb + vec3<f32>(brightness), color.a);
}
```

**Tests pass** but `text_with_backdrop.png` is visually incorrect (opaque instead of transparent).

## Files Modified

### `src/backend/shaders/material.wgsl`
- Reordered brightness adjustment to occur in sRGB space instead of linear space
- Current state: brightness applied as additive in sRGB space

### `src/backend/pipelines/material.rs`
- Removed debug `eprintln!` statements

### `src/compositor/render/executor.rs`
- Removed debug `eprintln!` statements

### Golden Images Updated
All backdrop golden images were regenerated with the brightness fix applied.

## Test Commands

```bash
# Run specific backdrop tests
cargo test --features testing --test visual -- backdrop --ignored

# Update golden images
UPDATE_GOLDEN=1 cargo test --features testing --test visual -- backdrop --ignored

# Run the specific problematic test
cargo test --features testing --test visual -- golden_text_with_backdrop --ignored
```

## Key Files to Examine

1. **`src/backend/shaders/material.wgsl`** (lines 1050-1095)
   - `fs_material` fragment shader
   - Handles blur sampling, displacement, brightness, vibrancy, tint

2. **`src/compositor/render/composite.rs`**
   - `composite_region_standard` function
   - Decides between material pipeline and blit pipeline based on `has_material_effects`

3. **`src/backend/pipelines/material.rs`**
   - Material pipeline setup
   - Blend state configuration (currently uses `ALPHA_BLENDING`)

4. **`tests/visual/backdrop_text.rs`** (lines 158-315)
   - `golden_text_with_backdrop` test
   - Sets up glass panel with `Material::liquid_glass()`

## Comparison Images

Old (correct) golden saved to: `/tmp/old_text_with_backdrop.png`
Current (broken) golden: `tests/golden/backdrop_text/text_with_backdrop.png`

## Next Steps

1. Investigate why the blur composite appears opaque instead of transparent
2. Check if the glass panel quad is rendering on top of the blur and covering it
3. Examine the alpha handling in the material shader output
4. Compare the full render pass sequence between working (no_displacement) and broken (with_displacement) paths
5. Consider if `tint.a` should be factored into the output differently
