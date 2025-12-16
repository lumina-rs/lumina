//! Final verification test for SDF text positioning.
//!
//! Run with:
//! ```
//! cargo test --test sdf_text_final_test --features text-sdf -- --nocapture
//! ```

#![cfg(feature = "text-sdf")]

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::text::{GlyphAtlas, SdfAtlas, SdfGenerator, TextRenderer};

/// Test rendering SDF text in isolation
#[test]
fn render_sdf_text_sample() {
    println!("\n=== SDF Text Final Test ===\n");

    let config = HeadlessConfig::new(600, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    // Render SDF text at various sizes
    let texts = [
        ("SDF Text Rendering", 32.0, [50.0, 60.0]),
        ("Sharp at any scale!", 24.0, [50.0, 110.0]),
        ("Hello World - ABCDEFG", 20.0, [50.0, 150.0]),
        ("Testing: ijklmno", 28.0, [50.0, 200.0]),
    ];

    ctx.clear(wgpu::Color { r: 0.12, g: 0.12, b: 0.18, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    for (text, font_size, position) in texts {
        let line_height = font_size * 1.2;
        let buffer = text_renderer.create_buffer(text, font_size, line_height);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            position,
            [1.0, 1.0, 1.0, 1.0],
            font_size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    image::save_buffer("/tmp/sdf_text_final.png", &pixels, w, h, image::ColorType::Rgba8)
        .expect("Failed to save PNG");

    println!("Saved SDF-only text to /tmp/sdf_text_final.png");
    println!("This shows the SDF text rendering quality without comparison.");
}

/// Side-by-side comparison
#[test]
fn render_comparison() {
    println!("\n=== Side-by-side Comparison ===\n");

    let config = HeadlessConfig::new(800, 400);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut glyph_atlas = GlyphAtlas::with_default_size(ctx.device());
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.12, g: 0.12, b: 0.18, a: 1.0 });

    let raster_bind = ctx.create_text_atlas_bind_group(glyph_atlas.texture_view());
    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    let text = "Hello World - Testing";
    let font_size = 28.0;
    let line_height = font_size * 1.2;

    // Left side: Raster
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let raster_instances = text_renderer.prepare_buffer(
        &buffer,
        &mut glyph_atlas,
        ctx.queue(),
        [50.0, 50.0],
        [1.0, 1.0, 1.0, 1.0],
    );
    ctx.render_text(&raster_instances, &raster_bind, None);

    // Label
    let buffer = text_renderer.create_buffer("RASTER", 14.0, 16.8);
    let label = text_renderer.prepare_buffer(
        &buffer,
        &mut glyph_atlas,
        ctx.queue(),
        [50.0, 20.0],
        [0.6, 0.6, 0.6, 1.0],
    );
    ctx.render_text(&label, &raster_bind, None);

    // Right side: SDF
    let buffer = text_renderer.create_buffer(text, font_size, line_height);
    let sdf_instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 150.0],
        [1.0, 1.0, 1.0, 1.0],
        font_size,
    );
    ctx.render_sdf_text(&sdf_instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    // SDF Label
    let buffer = text_renderer.create_buffer("SDF", 14.0, 16.8);
    let sdf_label = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 120.0],
        [0.6, 0.6, 0.6, 1.0],
        14.0,
    );
    ctx.render_sdf_text(&sdf_label, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    // Different size SDF (to show resolution independence)
    let buffer = text_renderer.create_buffer(text, 20.0, 24.0);
    let sdf_small = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 250.0],
        [1.0, 1.0, 1.0, 1.0],
        40.0,  // Render at 2x size
    );
    ctx.render_sdf_text(&sdf_small, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    let buffer = text_renderer.create_buffer("SDF at 2x scale", 14.0, 16.8);
    let scale_label = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 220.0],
        [0.6, 0.6, 0.6, 1.0],
        14.0,
    );
    ctx.render_sdf_text(&scale_label, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    image::save_buffer("/tmp/sdf_comparison.png", &pixels, w, h, image::ColorType::Rgba8)
        .expect("Failed to save PNG");

    println!("Saved comparison to /tmp/sdf_comparison.png");
}
