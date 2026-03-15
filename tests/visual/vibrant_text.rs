//! Golden image tests for vibrant (backdrop-adaptive) text rendering.
//!
//! Vibrant text automatically adapts its color based on the luminance of the
//! backdrop behind it, similar to Apple's vibrancy effects.
//!
//! These tests verify:
//! - Text on dark backgrounds renders light (primary color)
//! - Text on light backgrounds renders dark (secondary color)
//! - Smooth transitions at luminance boundaries
//!
//! NOTE: VibrantText pipeline is NOT included in PipelineSet::standard().
//! Users must explicitly enable it via:
//!   .prewarm(PipelineSet::standard().with(Pipeline::VibrantText))

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::{Pipeline, PipelineSet};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::{Quad, VibrantTextConfig};

use crate::common::save_png;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;
const OUTPUT_DIR: &str = "tests/golden/vibrant_text";

fn save_image(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}.png", OUTPUT_DIR, name);
    save_png(&path, pixels, width, height);
}

/// Create alternating light/dark stripes as background
fn create_stripe_background(width: f32, height: f32, num_stripes: usize) -> Vec<Quad> {
    let stripe_width = width / num_stripes as f32;
    (0..num_stripes)
        .map(|i| {
            let x = i as f32 * stripe_width;
            // Alternate between very light (0.9) and very dark (0.15)
            let luminance = if i % 2 == 0 { 0.9 } else { 0.15 };
            Quad::new()
                .at(x, 0.0)
                .size(stripe_width + 1.0, height) // +1 to avoid gaps
                .color(Color::srgb(luminance, luminance, luminance))
        })
        .collect()
}

// =============================================================================
// Test: Vibrant text adapts to background luminance
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_text_adapts_to_background() {
    println!("\n=== Vibrant Text Adapts to Background ===\n");

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with VibrantText pipeline explicitly enabled
    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard().with(Pipeline::VibrantText))
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    println!("Text support enabled: {}", compositor.has_text_support());

    // Create striped background
    let background = create_stripe_background(TEST_WIDTH as f32, TEST_HEIGHT as f32, 8);

    // Queue vibrant text across the stripes
    // Text should be dark on light stripes, light on dark stripes
    compositor
        .text("Vibrant Text Row 1")
        .at(20.0, 40.0)
        .size(24.0)
        .vibrant_auto()
        .queue();

    compositor
        .text("Vibrant Text Row 2")
        .at(20.0, 80.0)
        .size(24.0)
        .vibrant_auto()
        .queue();

    // Custom config with blue tint
    compositor
        .text("Blue Tint Vibrant")
        .at(20.0, 120.0)
        .size(20.0)
        .vibrant(VibrantTextConfig {
            primary_color: [0.8, 0.9, 1.0, 1.0],   // Light blue for dark bgs
            secondary_color: [0.0, 0.1, 0.3, 1.0], // Dark blue for light bgs
            lum_min: 0.3,
            lum_max: 0.7,
            contrast_boost: 0.2,
        })
        .queue();

    println!("Queued {} text items", compositor.queued_text_count());

    // Create render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Vibrant Text Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Vibrant Text Encoder"),
        });

    // Render with background quads
    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &background,
                clear_color: wgpu::Color::BLACK,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
                cursor: None,
            },
        )
        .expect("render failed");

    // Copy texture to readback buffer
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    // Read back pixels
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    save_image("adapts_to_background", &pixels, TEST_WIDTH, TEST_HEIGHT);

    println!("Saved to {}/adapts_to_background.png", OUTPUT_DIR);
    println!("Inspect the image manually to verify vibrant text behavior.");
}

// =============================================================================
// Test: Vibrant text vs normal text comparison
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_vs_normal_comparison() {
    println!("\n=== Vibrant vs Normal Text Comparison ===\n");

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard().with(Pipeline::VibrantText))
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Create striped background
    let background = create_stripe_background(TEST_WIDTH as f32, TEST_HEIGHT as f32, 8);

    // Normal white text (top) - will be invisible on light stripes
    compositor
        .text("Normal White Text")
        .at(20.0, 40.0)
        .size(24.0)
        .color(Color::WHITE)
        .queue();

    // Vibrant text (middle) - should adapt and always be readable
    compositor
        .text("Vibrant Auto Text")
        .at(20.0, 80.0)
        .size(24.0)
        .vibrant_auto()
        .queue();

    // Normal black text (bottom) - will be invisible on dark stripes
    compositor
        .text("Normal Black Text")
        .at(20.0, 120.0)
        .size(24.0)
        .color(Color::BLACK)
        .queue();

    println!("Queued {} text items", compositor.queued_text_count());

    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Comparison Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Comparison Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &background,
                clear_color: wgpu::Color::BLACK,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
                cursor: None,
            },
        )
        .expect("render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    save_image("vibrant_vs_normal", &pixels, TEST_WIDTH, TEST_HEIGHT);

    println!("Saved to {}/vibrant_vs_normal.png", OUTPUT_DIR);
    println!("Expected: Top row barely visible on light, bottom row barely visible on dark,");
    println!("          middle (vibrant) row should be visible everywhere.");
}

// =============================================================================
// Test: Debug - single stripe boundary alignment
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_alignment_debug() {
    println!("\n=== Vibrant Text Alignment Debug ===\n");

    // Use simple dimensions to make math easier
    let width: u32 = 400;
    let height: u32 = 100;

    let config = HeadlessConfig::new(width, height);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .prewarm(PipelineSet::standard().with(Pipeline::VibrantText))
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Simple: left half light, right half dark
    let background = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(200.0, 100.0)
            .color(Color::srgb(0.9, 0.9, 0.9)), // Light left
        Quad::new()
            .at(200.0, 0.0)
            .size(200.0, 100.0)
            .color(Color::srgb(0.1, 0.1, 0.1)), // Dark right
    ];

    // Text spanning the boundary - should transition at x=200
    compositor
        .text("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
        .at(0.0, 40.0)
        .size(20.0)
        .vibrant_auto()
        .queue();

    println!("Boundary at x=200. Watch where text color transitions.");

    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Alignment Debug"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Debug Encoder"),
    });

    compositor.render(
        ctx.device(),
        ctx.queue(),
        RenderRequest {
            encoder: &mut encoder,
            output: &view,
            quads: &background,
            clear_color: wgpu::Color::BLACK,
            time: 0.0,
            damage: None,
            texture: None,
            textures: None,
            backdrop: None,
            cursor: None,
        },
    ).expect("render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), width, height);
    let mut copy_encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Readback Encoder"),
    });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue().submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback.read_pixels_blocking(ctx.device()).expect("readback failed");
    save_image("alignment_debug", &pixels, width, height);

    println!("Saved to {}/alignment_debug.png", OUTPUT_DIR);
}
