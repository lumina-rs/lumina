# Unified Pipeline Text Invisibility Bug - RESOLVED

## Problem Statement

After implementing the unified render pipeline on the `unified-render-pipeline-invariant-fixes` branch, ViewTree content (specifically text) was invisible in the `liquid_glass_demo` when backdrop effects were enabled.

## Root Cause

The `render_content` function in `executor.rs` always set `is_first = true` at the start of each call, regardless of the step's `load_op`. This caused the first batch in each render step to clear the target texture.

The problem manifested in the Foreground step (step 6 of backdrop rendering):
1. Step 1: Background rendered to Output (text visible after this step)
2. Steps 2-5: Blur processing
3. Step 6: Foreground rendered to Output with `LoadOp::Load` (should preserve content)

But in Step 6, `is_first=true` meant the first quad batch cleared the output, erasing all text that was rendered in Step 1.

## The Fix

In `src/compositor/render/executor.rs`, change:

```rust
// Before (always clears on first batch):
let mut is_first = true;

// After (respects step's load_op):
let mut is_first = matches!(load_op, LoadOp::Clear(_));
```

This ensures that:
- Steps with `LoadOp::Clear` clear on the first batch (correct behavior for Step 1)
- Steps with `LoadOp::Load` preserve existing content (correct behavior for Step 6)

## Why Previous Fixes Didn't Work

Earlier attempts tried to fix this by:
1. Changing text's default `RenderLayer` to `Foreground`
2. Offsetting text z_index above the threshold

These approaches caused text to render ON TOP of the glass effect instead of BEHIND it (visible through the blur). The correct behavior is:
- Text at z < glass should be visible through the glass (blurred)
- Text at z > glass should render sharp on top

The actual bug was in the executor, not in z-index handling or layer assignment.

## Files Changed

1. **`src/compositor/render/executor.rs`**
   - Fixed `render_content` to respect step's `load_op` when determining whether to clear

## Test Coverage

New tests in `tests/visual/backdrop_text.rs`:
- `golden_text_without_backdrop` - Baseline, text renders normally
- `golden_text_with_backdrop` - Text visible with auto-detected backdrop
- `golden_text_with_explicit_backdrop` - Text visible with explicit backdrop regions

## Debugging Lessons

1. **Experiment before analyzing**: A simple z-index experiment confirmed the hypothesis quickly
2. **Trace complete data transformation chains**: The symptom (invisible text) was far from the cause (is_first logic)
3. **Look for hardcoded values**: `is_first = true` ignored the step's `load_op` entirely
4. **Capture baselines**: Debug output is only useful if you capture the broken state first
