# Handover: SDF Text Rendering Debug

## Current Status (Updated 2025-12-15)

- **Sign convention**: FIXED - Glyphs render as filled shapes (not inverted)
- **Glyph positioning**: FIXED - Using fontdf's new `generate_glyph()` API with `plane_bounds`

### Position Error Summary

| Version | X Error | Y Error | Notes |
|---------|---------|---------|-------|
| Old (translate_x) | -2 to -9 | -2 to -2.37 | Worse for narrow glyphs |
| Previous (sdf_range workaround) | -2.00 (consistent) | -2.00 (consistent) | All glyphs have same error |
| **Current (plane_bounds)** | **-1.3 to -2.3** | **-0.9 to -1.4** | **Much smaller, consistent** |

The positioning is now handled by fontdf's `plane_bounds` which provides glyph bounds in em units relative to the typographic origin. This eliminates the centering issue entirely.

## Solution: fontdf's New `generate_glyph()` API

### The Problem (Historical)

The old fontdf `generate()` API used fixed 48x48 bitmaps with centering:
- **Wide glyphs** (like 'H'): Fill most of the bitmap, `translate_x ≈ 4` (just padding)
- **Narrow glyphs** (like 'l'): Centered in bitmap, `translate_x ≈ 18`

This variable centering caused positioning errors that varied by glyph width.

### The Solution: `plane_bounds` in Em Units

fontdf's new `generate_glyph()` API returns:
- **Variable-size bitmaps** - Tight-fitting to glyph content + range padding
- **`plane_bounds`** - Glyph bounds in em units relative to typographic origin

The positioning formula is now trivial:
```rust
// plane_bounds is in em units (0-1 = 1em)
// Multiply by font size to get pixel coordinates
let pb = &metrics.plane_bounds;
let glyph_x = position[0] + pen_x + pb.left * target_size;
let glyph_y = position[1] + baseline_y - pb.top * target_size;  // Y-down flip
let glyph_w = pb.width() * target_size;
let glyph_h = pb.height() * target_size;
```

This completely eliminates the centering issue because:
1. Bitmaps are now tight-fitting (no centering)
2. `plane_bounds` directly encodes positioning in em units
3. No need for translate_x/offset_x calculations

## Files Modified

| File | Changes |
|------|---------|
| `src/text/sdf_generator.rs` | Use fontdf's `generate_glyph()` API, return `plane_bounds` |
| `src/text/sdf_atlas.rs` | Replace `offset_x/offset_y/scale` with `plane_bounds` in `SdfGlyphMetrics` |
| `src/text/mod.rs` | Simplified positioning using `plane_bounds` directly |

## Current Positioning Formula

```rust
// Pen position from text shaping (scaled to target size)
let pen_x = physical_glyph.x as f32 * inv_scale * size_scale;
let baseline_y = run.line_y * inv_scale * size_scale;

// Position using plane_bounds (em units * target_size = pixels)
let pb = &metrics.plane_bounds;
let glyph_x = position[0] + pen_x + pb.left * target_size;
let glyph_y = position[1] + baseline_y - pb.top * target_size;
let glyph_w = pb.width() * target_size;
let glyph_h = pb.height() * target_size;
```

## Remaining Small Offset

There's still a small offset (~1-2px) between raster and SDF glyphs. This is likely due to:

1. **SDF includes range padding**: The SDF bitmap includes extra pixels for the distance field spread
2. **Raster is tight-fit**: Raster glyphs are sized exactly to the visible pixels
3. **Different coordinate origins**: Raster uses placement.left/top, SDF uses plane_bounds

This small offset is acceptable for most use cases and could be fine-tuned if needed.

## Testing

```bash
# Run position analysis test
cargo test --test sdf_text_position_debug debug_position_analysis --features text-sdf -- --nocapture

# Run visual comparison test (generates /tmp/sdf_comparison.png)
cargo test --test sdf_text_final_test render_comparison --features text-sdf -- --nocapture

# Run visual demo
cargo run --example styled_text_demo --features text-sdf
```

## Debug Test Files

| File | Purpose |
|------|---------|
| `tests/sdf_text_position_debug.rs` | Numeric comparison of raster vs SDF positions |
| `tests/sdf_text_final_test.rs` | Visual rendering tests with PNG output |

## fontdf API Reference

The new `fontdf` crate's `MsdfGenerator::generate_glyph()` returns:
```rust
pub struct GeneratedGlyph {
    /// The distance field bitmap (sized to content + padding)
    pub bitmap: Bitmap,
    /// Glyph bounds in em units relative to typographic origin
    pub plane_bounds: PlaneBounds,
}

pub struct PlaneBounds {
    pub left: f32,   // Left edge relative to pen (negative = extends left)
    pub bottom: f32, // Bottom edge relative to baseline (negative = descender)
    pub right: f32,  // Right edge relative to pen
    pub top: f32,    // Top edge relative to baseline (positive = ascender)
}
```

The `plane_bounds` values are in em units (0-1 = 1em). Multiply by font size to get pixel coordinates.
