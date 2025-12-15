//! Debug test for SDF text positioning.
//!
//! This test compares raster and SDF glyph positions to identify the positioning bug.
//!
//! Run with:
//! ```
//! cargo test --test sdf_text_position_debug --features text-sdf -- --nocapture
//! ```

#![cfg(feature = "text-sdf")]

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::text::{GlyphAtlas, SdfAtlas, SdfGenerator, TextRenderer};

/// Debug test: Compare raster and SDF positions with analysis
#[test]
fn debug_position_analysis() {
    println!("\n=== SDF Text Position Debug ===\n");

    let config = HeadlessConfig::new(800, 400);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut glyph_atlas = GlyphAtlas::with_default_size(ctx.device());
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    let text = "Hello";
    let font_size = 24.0;
    let target_size = 24.0;
    let position = [100.0, 100.0];
    let line_height = font_size * 1.2;

    println!("Parameters:");
    println!("  text = \"{}\"", text);
    println!("  font_size = layout_size = {}", font_size);
    println!("  target_size = {} (size_scale = 1.0)", target_size);
    println!("  position = {:?}", position);
    println!("  scale_factor = {}", text_renderer.scale_factor());
    println!();

    // Prepare raster instances
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let raster = text_renderer.prepare_buffer(
        &buffer, &mut glyph_atlas, ctx.queue(), position, [1.0, 1.0, 1.0, 1.0]
    );

    // Prepare SDF instances
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let sdf = text_renderer.prepare_buffer_sdf(
        &buffer, &mut sdf_atlas, &sdf_generator, ctx.queue(), position, [1.0, 1.0, 1.0, 1.0], target_size
    );

    // Print comparison
    println!("Position Comparison (SDF - Raster):");
    println!("{:<8} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "Glyph", "Raster X", "SDF X", "Diff X", "Raster Y", "SDF Y", "Diff Y");
    println!("{}", "-".repeat(70));

    for (i, (r, s)) in raster.iter().zip(sdf.iter()).enumerate() {
        let dx = s.position[0] - r.position[0];
        let dy = s.position[1] - r.position[1];
        println!("{:<8} {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2} {:>10.2}",
            i, r.position[0], s.position[0], dx, r.position[1], s.position[1], dy);
    }

    println!("\nSize Comparison:");
    println!("{:<8} {:>12} {:>12} {:>12} {:>12}",
        "Glyph", "Raster W", "SDF W", "Raster H", "SDF H");
    println!("{}", "-".repeat(56));

    for (i, (r, s)) in raster.iter().zip(sdf.iter()).enumerate() {
        println!("{:<8} {:>12.2} {:>12.2} {:>12.2} {:>12.2}",
            i, r.size[0], s.size[0], r.size[1], s.size[1]);
    }

    // Key observation: SDF positions are shifted left (negative X diff) and up (negative Y diff)
    // The SDF quad is 24x24 (fixed size from 48px atlas scaled to target)
    // The raster quad is tight-fit around the glyph
    //
    // The issue: SDF uses offset_x = -translate_x to position the bitmap
    // This puts the glyph origin (in bitmap coords) at the pen position
    // But raster uses placement.left which is the bearing from pen to bitmap edge

    println!("\n=== Analysis ===");
    println!("SDF glyphs are shifted LEFT and UP compared to raster.");
    println!("This is because:");
    println!("  - Raster: bitmap_x = pen + placement.left (bearing shifts bitmap right)");
    println!("  - SDF:    bitmap_x = pen + offset_x (where offset_x = -translate_x is negative)");
    println!();
    println!("The fix should align the glyph's visual content, not its origin.");
}

/// Test that shows the SDF offset values
#[test]
fn debug_sdf_metrics() {
    println!("\n=== SDF Metrics Debug ===\n");

    let config = HeadlessConfig::new(100, 100);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    let text = "H";
    let font_size = 24.0;
    let line_height = font_size * 1.2;

    // First, prepare SDF to populate the atlas
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let _ = text_renderer.prepare_buffer_sdf(
        &buffer, &mut sdf_atlas, &sdf_generator, ctx.queue(),
        [0.0, 0.0], [1.0, 1.0, 1.0, 1.0], font_size
    );

    // Now check what's in the atlas
    println!("SDF Atlas contents after rendering \"{}\":", text);

    // Get the glyph info from cosmic-text
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    for run in buffer.layout_runs() {
        for glyph in run.glyphs.iter() {
            let physical = glyph.physical((0., 0.), 1.0);
            let sdf_key = lumina::text::SdfCacheKey::new(
                physical.cache_key.font_id,
                physical.cache_key.glyph_id
            );

            if let Some((uv, metrics)) = sdf_atlas.get_uv_and_metrics(&sdf_key) {
                let pb = &metrics.plane_bounds;
                println!("  Glyph ID {}: ", physical.cache_key.glyph_id);
                println!("    UV: ({:.4}, {:.4}) to ({:.4}, {:.4})", uv.u0, uv.v0, uv.u1, uv.v1);
                println!("    Size: {}x{} pixels", metrics.width, metrics.height);
                println!("    plane_bounds (em units):");
                println!("      left:   {:.4}", pb.left);
                println!("      right:  {:.4}", pb.right);
                println!("      bottom: {:.4}", pb.bottom);
                println!("      top:    {:.4}", pb.top);
                println!("      width:  {:.4}", pb.width());
                println!("      height: {:.4}", pb.height());
                println!();
                println!("  Interpretation:");
                println!("    To position at font_size={}:", font_size);
                println!("      x = pen_x + {:.4} * {} = pen_x + {:.2}", pb.left, font_size, pb.left * font_size);
                println!("      y = baseline_y - {:.4} * {} = baseline_y - {:.2}", pb.top, font_size, pb.top * font_size);
                println!("      w = {:.4} * {} = {:.2}", pb.width(), font_size, pb.width() * font_size);
                println!("      h = {:.4} * {} = {:.2}", pb.height(), font_size, pb.height() * font_size);
            }
        }
    }
}

/// Visual overlay test
#[test]
fn debug_visual_overlay() {
    println!("\n=== Visual Overlay Test ===\n");

    let config = HeadlessConfig::new(600, 200);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut glyph_atlas = GlyphAtlas::with_default_size(ctx.device());
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    let text = "Hello World";
    let font_size = 32.0;
    let line_height = font_size * 1.2;
    let position = [50.0, 80.0];

    // Raster in white
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let raster = text_renderer.prepare_buffer(
        &buffer, &mut glyph_atlas, ctx.queue(), position, [1.0, 1.0, 1.0, 1.0]
    );

    // SDF in red (semi-transparent)
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let sdf = text_renderer.prepare_buffer_sdf(
        &buffer, &mut sdf_atlas, &sdf_generator, ctx.queue(), position, [1.0, 0.2, 0.2, 0.7], font_size
    );

    // Render
    let raster_bind = ctx.create_text_atlas_bind_group(glyph_atlas.texture_view());
    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    ctx.clear(wgpu::Color { r: 0.1, g: 0.1, b: 0.15, a: 1.0 });
    ctx.render_text(&raster, &raster_bind, None);
    ctx.render_sdf_text(&sdf, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    image::save_buffer("/tmp/sdf_debug_overlay.png", &pixels, w, h, image::ColorType::Rgba8)
        .expect("Failed to save PNG");

    println!("Saved overlay to /tmp/sdf_debug_overlay.png");
    println!("White = Raster (reference), Red = SDF (broken)");
    println!("Red glyphs should overlap white but are shifted left/up.\n");

    // Calculate cumulative drift
    println!("Cumulative X drift:");
    let mut prev_diff = 0.0;
    for (i, (r, s)) in raster.iter().zip(sdf.iter()).enumerate() {
        let diff = s.position[0] - r.position[0];
        let drift = diff - prev_diff;
        println!("  Glyph {}: diff={:+.2}, drift from prev={:+.2}", i, diff, drift);
        prev_diff = diff;
    }
}
