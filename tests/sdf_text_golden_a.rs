//! Golden image tests for SDF text rendering - focused on letter "A" and "X" corner quality.
//!
//! These tests specifically target the MSDF corner artifacts that appear at the
//! interior corners of letters with counters (holes), such as "A", "B", "D", "O", etc.
//!
//! The "A" is particularly good for testing because its triangular counter has
//! 3 sharp corners where MSDF edge coloring issues manifest as wedge-shaped
//! inverted regions extending outward from the corners.
//!
//! Run with:
//! ```
//! cargo test --test sdf_text_golden_a --features text-sdf -- --nocapture
//! ```
//!
//! To update golden images after intentional changes:
//! ```
//! UPDATE_GOLDEN=1 cargo test --test sdf_text_golden_a --features text-sdf -- --nocapture
//! ```

#![cfg(feature = "text-sdf")]

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::text::{SdfAtlas, SdfGenerator, TextRenderer, TextStyle};

/// Output directory for test images
const OUTPUT_DIR: &str = "tests/golden/sdf_text_a";

/// Check if we should update golden images
fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

/// Save image to the output directory
fn save_image(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}.png", OUTPUT_DIR, name);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(parent).ok();
    }
    if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
        img.save(&path).expect("Failed to save image");
        println!("Saved: {}", path);
    }
}

// =============================================================================
// Letter "A" at Various Sizes - Plain
// =============================================================================

#[test]
fn golden_sdf_letter_a_sizes() {
    println!("\n=== SDF Letter A - Multiple Sizes ===\n");

    let config = HeadlessConfig::new(600, 400);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    // Clear to neutral gray background (makes artifacts more visible)
    ctx.clear(wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Render "A" at progressively larger sizes
    let sizes = [16.0, 24.0, 32.0, 48.0, 64.0, 96.0];
    let mut x_offset = 20.0;

    for size in sizes {
        let buffer = text_renderer.create_buffer("A", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x_offset, 50.0],
            [1.0, 1.0, 1.0, 1.0],
            size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );

        x_offset += size + 20.0;
    }

    // Add size labels
    let label_buffer = text_renderer.create_buffer("16  24  32  48  64  96", 12.0, 14.0);
    let label_instances = text_renderer.prepare_buffer_sdf(
        &label_buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [20.0, 160.0],
        [0.7, 0.7, 0.7, 1.0],
        12.0,
    );
    ctx.render_sdf_text(&label_instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    // Second row: same sizes with different colors (cyan) to distinguish
    x_offset = 20.0;
    for size in sizes {
        let buffer = text_renderer.create_buffer("A", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x_offset, 200.0],
            [0.4, 0.9, 1.0, 1.0], // Cyan color
            size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );

        x_offset += size + 20.0;
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_a_sizes", &pixels, w, h);
}

// =============================================================================
// Letter "A" with Outline - Makes Artifacts More Visible
// =============================================================================

#[test]
fn golden_sdf_letter_a_outlined() {
    println!("\n=== SDF Letter A - With Outline ===\n");

    let config = HeadlessConfig::new(600, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.2, g: 0.2, b: 0.25, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Large "A" with outline to make counter corners very visible
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0])
        .outline([1.0, 0.5, 0.0, 1.0], 0.08); // Orange outline

    let buffer = text_renderer.create_buffer("A", 48.0, 60.0);
    let instances = text_renderer.prepare_buffer_sdf_styled(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 50.0],
        style.clone(),
        120.0, // Large size
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    // Medium "A" with different outline color
    let style2 = TextStyle::new()
        .fill([0.2, 0.2, 0.3, 1.0])
        .outline([0.0, 1.0, 0.5, 1.0], 0.1); // Cyan outline

    let buffer = text_renderer.create_buffer("A", 32.0, 40.0);
    let instances = text_renderer.prepare_buffer_sdf_styled(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [250.0, 80.0],
        style2,
        80.0,
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    // Small "A"s in a row
    let mut x = 400.0;
    for size in [24.0, 32.0, 48.0] {
        let buffer = text_renderer.create_buffer("A", 16.0, 20.0);
        let instances = text_renderer.prepare_buffer_sdf_styled(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x, 120.0],
            style.clone(),
            size,
        );
        ctx.render_sdf_text(&instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);
        x += size + 10.0;
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_a_outlined", &pixels, w, h);
}

// =============================================================================
// Multiple Letters with Counters - A, B, D, O, P, Q, R
// =============================================================================

#[test]
fn golden_sdf_letters_with_counters() {
    println!("\n=== SDF Letters with Counters ===\n");

    let config = HeadlessConfig::new(700, 250);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.15, g: 0.15, b: 0.2, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Letters with interior counters (holes) that might show MSDF artifacts
    let text = "ABDOPQR";

    let buffer = text_renderer.create_buffer(text, 48.0, 60.0);
    let instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [30.0, 40.0],
        [1.0, 1.0, 1.0, 1.0],
        72.0,
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    // Same letters smaller
    let buffer = text_renderer.create_buffer(text, 24.0, 30.0);
    let instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [30.0, 140.0],
        [0.8, 0.9, 1.0, 1.0],
        36.0,
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letters_with_counters", &pixels, w, h);
}

// =============================================================================
// Extreme Zoom - Large "A" to Examine Counter Details
// =============================================================================

#[test]
fn golden_sdf_letter_a_extreme_zoom() {
    println!("\n=== SDF Letter A - Extreme Zoom ===\n");

    let config = HeadlessConfig::new(400, 400);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.3, g: 0.3, b: 0.35, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Very large "A" to show counter corner quality in detail
    let buffer = text_renderer.create_buffer("A", 64.0, 80.0);
    let instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 20.0],
        [1.0, 1.0, 1.0, 1.0],
        300.0, // Extreme size
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_a_extreme_zoom", &pixels, w, h);
}

// =============================================================================
// "AAA" Repeated - Shows Consistency
// =============================================================================

#[test]
fn golden_sdf_letter_a_repeated() {
    println!("\n=== SDF Letter A - Repeated ===\n");

    let config = HeadlessConfig::new(500, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.12, g: 0.12, b: 0.18, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Row of "AAA" at different sizes
    let sizes_and_positions = [
        (24.0, [20.0, 30.0]),
        (36.0, [20.0, 80.0]),
        (48.0, [20.0, 140.0]),
        (64.0, [20.0, 210.0]),
    ];

    for (size, pos) in sizes_and_positions {
        let buffer = text_renderer.create_buffer("AAA", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            pos,
            [1.0, 1.0, 1.0, 1.0],
            size,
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
    save_image("letter_a_repeated", &pixels, w, h);
}

// =============================================================================
// Comparison: SDF vs Raster for Letter "A"
// =============================================================================

#[test]
fn golden_sdf_vs_raster_letter_a() {
    println!("\n=== SDF vs Raster Letter A Comparison ===\n");

    let config = HeadlessConfig::new(600, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut glyph_atlas = lumina::text::GlyphAtlas::with_default_size(ctx.device());
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.2, g: 0.2, b: 0.25, a: 1.0 });

    let raster_bind = ctx.create_text_atlas_bind_group(glyph_atlas.texture_view());
    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Labels
    let label_buffer = text_renderer.create_buffer("RASTER", 14.0, 16.0);
    let label = text_renderer.prepare_buffer(
        &label_buffer,
        &mut glyph_atlas,
        ctx.queue(),
        [50.0, 20.0],
        [0.6, 0.6, 0.6, 1.0],
    );
    ctx.render_text(&label, &raster_bind, None);

    let label_buffer = text_renderer.create_buffer("SDF", 14.0, 16.0);
    let label = text_renderer.prepare_buffer(
        &label_buffer,
        &mut glyph_atlas,
        ctx.queue(),
        [350.0, 20.0],
        [0.6, 0.6, 0.6, 1.0],
    );
    ctx.render_text(&label, &raster_bind, None);

    // Raster "A" at various sizes
    let sizes = [24.0, 36.0, 48.0];
    let mut y = 50.0;
    for size in sizes {
        let buffer = text_renderer.create_buffer("A", size, size * 1.2);
        let instances = text_renderer.prepare_buffer(
            &buffer,
            &mut glyph_atlas,
            ctx.queue(),
            [100.0, y],
            [1.0, 1.0, 1.0, 1.0],
        );
        ctx.render_text(&instances, &raster_bind, None);
        y += size + 20.0;
    }

    // SDF "A" at same sizes
    y = 50.0;
    for size in sizes {
        let buffer = text_renderer.create_buffer("A", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [400.0, y],
            [1.0, 1.0, 1.0, 1.0],
            size,
        );
        ctx.render_sdf_text(&instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);
        y += size + 20.0;
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("sdf_vs_raster_letter_a", &pixels, w, h);
}

// =============================================================================
// Letter "X" Tests - Cross Intersection Artifacts
// =============================================================================
// The "X" is particularly challenging because 4 edges meet at the center cross.
// This creates a vertex with valence 4, which MSDF edge coloring struggles with.

#[test]
fn golden_sdf_letter_x_sizes() {
    println!("\n=== SDF Letter X - Multiple Sizes ===\n");

    let config = HeadlessConfig::new(600, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.5, g: 0.5, b: 0.5, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Render "X" at progressively larger sizes
    let sizes = [16.0, 24.0, 32.0, 48.0, 64.0, 96.0];
    let mut x_offset = 20.0;

    for size in sizes {
        let buffer = text_renderer.create_buffer("X", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x_offset, 50.0],
            [1.0, 1.0, 1.0, 1.0],
            size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );

        x_offset += size + 20.0;
    }

    // Second row in cyan
    x_offset = 20.0;
    for size in sizes {
        let buffer = text_renderer.create_buffer("X", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x_offset, 160.0],
            [0.4, 0.9, 1.0, 1.0],
            size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );

        x_offset += size + 20.0;
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_x_sizes", &pixels, w, h);
}

#[test]
fn golden_sdf_letter_x_extreme_zoom() {
    println!("\n=== SDF Letter X - Extreme Zoom ===\n");

    let config = HeadlessConfig::new(400, 400);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.3, g: 0.3, b: 0.35, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Very large "X" to show cross intersection quality in detail
    let buffer = text_renderer.create_buffer("X", 64.0, 80.0);
    let instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 20.0],
        [1.0, 1.0, 1.0, 1.0],
        300.0, // Extreme size
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_x_extreme_zoom", &pixels, w, h);
}

#[test]
fn golden_sdf_letter_x_with_outline() {
    println!("\n=== SDF Letter X - With Outline ===\n");

    let config = HeadlessConfig::new(500, 300);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.15, g: 0.15, b: 0.2, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // Large "X" with outline - makes cross artifacts very visible
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0])
        .outline([1.0, 0.3, 0.3, 1.0], 0.08); // Red outline

    let buffer = text_renderer.create_buffer("X", 48.0, 60.0);
    let instances = text_renderer.prepare_buffer_sdf_styled(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [50.0, 30.0],
        style.clone(),
        150.0,
    );

    ctx.render_sdf_text(
        &instances,
        &sdf_bind,
        sdf_atlas.size(),
        sdf_generator.range(),
        None,
    );

    // Smaller versions
    let sizes = [48.0, 64.0, 80.0];
    let mut x = 280.0;
    for size in sizes {
        let buffer = text_renderer.create_buffer("X", 32.0, 40.0);
        let instances = text_renderer.prepare_buffer_sdf_styled(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [x, 100.0],
            style.clone(),
            size,
        );
        ctx.render_sdf_text(&instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);
        x += size + 15.0;
    }

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("letter_x_with_outline", &pixels, w, h);
}

// =============================================================================
// Combined A and X - For Side-by-Side Comparison
// =============================================================================

#[test]
fn golden_sdf_a_and_x_comparison() {
    println!("\n=== SDF A and X Side-by-Side ===\n");

    let config = HeadlessConfig::new(600, 400);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut text_renderer = TextRenderer::new();
    let mut sdf_atlas = SdfAtlas::with_default_size(ctx.device());
    let sdf_generator = SdfGenerator::new();

    ctx.clear(wgpu::Color { r: 0.2, g: 0.2, b: 0.25, a: 1.0 });

    let sdf_bind = ctx.create_sdf_atlas_bind_group(sdf_atlas.texture_view());

    // "AX" at multiple sizes
    let sizes = [32.0, 48.0, 72.0, 96.0];
    let mut y = 30.0;

    for size in sizes {
        let buffer = text_renderer.create_buffer("AX", size, size * 1.2);
        let instances = text_renderer.prepare_buffer_sdf(
            &buffer,
            &mut sdf_atlas,
            &sdf_generator,
            ctx.queue(),
            [50.0, y],
            [1.0, 1.0, 1.0, 1.0],
            size,
        );

        ctx.render_sdf_text(
            &instances,
            &sdf_bind,
            sdf_atlas.size(),
            sdf_generator.range(),
            None,
        );

        y += size + 20.0;
    }

    // Also show "AXAX" at medium size
    let buffer = text_renderer.create_buffer("AXAX", 48.0, 60.0);
    let instances = text_renderer.prepare_buffer_sdf(
        &buffer,
        &mut sdf_atlas,
        &sdf_generator,
        ctx.queue(),
        [350.0, 150.0],
        [0.9, 0.8, 0.6, 1.0],
        64.0,
    );
    ctx.render_sdf_text(&instances, &sdf_bind, sdf_atlas.size(), sdf_generator.range(), None);

    let pixels = ctx.read_pixels();
    let (w, h) = ctx.dimensions();
    save_image("a_and_x_comparison", &pixels, w, h);
}
