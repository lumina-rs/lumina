//! Golden image tests for text rendering with backdrop blur.
//!
//! These tests verify that text renders correctly when combined with backdrop
//! blur effects, testing both:
//! - Text behind glass (should be visible through distortion/blur)
//! - Text in front of glass (should render sharp on top)
//!
//! This test exists to catch regressions in the unified render pipeline's
//! handling of text with backdrop blur.

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{Compositor, RenderRequest};
use lumina::{Material, Quad};

use crate::common::save_png;

const TEST_WIDTH: u32 = 500;
const TEST_HEIGHT: u32 = 400;
const OUTPUT_DIR: &str = "tests/golden/backdrop_text";

fn save_image(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}.png", OUTPUT_DIR, name);
    save_png(&path, pixels, width, height);
}

// =============================================================================
// Test: Text WITHOUT backdrop blur (baseline - should always work)
// =============================================================================

/// Baseline test: text renders normally without any backdrop effects.
/// If this fails, text rendering in general is broken.
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_without_backdrop() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Queue text at various positions
    compositor
        .text("Text Without Backdrop")
        .at(20.0, 40.0)
        .size(24.0)
        .color(Color::WHITE)
        .queue();

    compositor
        .text("The quick brown fox jumps over the lazy dog.")
        .at(20.0, 100.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.95, 0.90, 0.80))
        .queue();

    compositor
        .text("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.8, 0.9, 1.0))
        .queue();

    compositor
        .text("0123456789")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.9, 0.8, 0.7))
        .queue();

    // Background quads (no backdrop material)
    let background = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::from_linear_rgb(0.1, 0.12, 0.18)),
    ];

    // Render
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Text Without Backdrop Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Text Without Backdrop Encoder"),
    });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &background,
                clear_color: wgpu::Color {
                    r: 0.1,
                    g: 0.12,
                    b: 0.18,
                    a: 1.0,
                },
                time: 0.0,
                damage: None,
                texture: None,
                backdrop: None,
                cursor: None,
            },
        )
        .expect("Render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Readback Encoder"),
    });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue().submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback.read_pixels_blocking(ctx.device()).expect("Readback failed");
    save_image("text_without_backdrop", &pixels, TEST_WIDTH, TEST_HEIGHT);

    println!("Saved to {}/text_without_backdrop.png", OUTPUT_DIR);
    println!("This is the baseline - text should be clearly visible.");
}

// =============================================================================
// Test: Text WITH backdrop blur (the bug case)
// =============================================================================

/// This is the regression test for the bug where text disappears when
/// backdrop blur is enabled.
///
/// Expected behavior:
/// - Text BEHIND the glass should be visible through the blur/distortion
/// - Text IN FRONT of the glass (high z-index) should render sharp on top
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_with_backdrop() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .max_backdrop_regions(4)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Get liquid_glass material ID
    let liquid_glass = Material::liquid_glass().build();
    let _material_id = compositor
        .materials_mut()
        .expect("compositor initialized")
        .get_or_insert(liquid_glass);

    // Queue BACKGROUND text (z=0, should be visible THROUGH the glass with blur)
    compositor
        .text("Text Behind Glass (z=0)")
        .at(20.0, 40.0)
        .size(24.0)
        .color(Color::WHITE)
        .z(0.0)
        .queue();

    compositor
        .text("The quick brown fox jumps over the lazy dog.")
        .at(20.0, 100.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.95, 0.90, 0.80))
        .z(0.0)
        .queue();

    compositor
        .text("Pack my box with five dozen liquor jugs.")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.80, 0.90, 0.95))
        .z(0.0)
        .queue();

    compositor
        .text("How vexingly quick daft zebras jump!")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.95, 0.85, 0.90))
        .z(0.0)
        .queue();

    compositor
        .text("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        .at(20.0, 280.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.9, 0.7, 0.5))
        .z(0.0)
        .queue();

    compositor
        .text("0123456789 !@#$%^&*()")
        .at(20.0, 320.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.5, 0.7, 0.9))
        .z(0.0)
        .queue();

    // Queue FOREGROUND text (z=10, should render SHARP on top of everything)
    compositor
        .text("Text In Front (z=10)")
        .at(300.0, 350.0)
        .size(16.0)
        .color(Color::from_linear_rgb(1.0, 1.0, 0.5))
        .z(10.0)
        .queue();

    // Create quads
    let mut quads = vec![
        // Background
        Quad::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::from_linear_rgb(0.1, 0.12, 0.18)),
    ];

    // Glass panel with liquid_glass material (z=1, above background text)
    // This is positioned to cover some of the background text
    quads.push(
        Quad::new()
            .at(150.0, 60.0)
            .size(300.0, 250.0)
            .z(1.0)
            .with_style(
                lumina::Style::new()
                    .background(Color::WHITE.with_alpha(0.1))
                    .corner_radius(24.0)
                    .with_material(Material::liquid_glass()),
            ),
    );

    // Render using auto-backdrop (same path as Renderer uses)
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Text With Backdrop Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Text With Backdrop Encoder"),
    });

    // Use render_with_auto_backdrop which is what the Renderer uses internally
    compositor
        .render_with_auto_backdrop(
            ctx.device(),
            ctx.queue(),
            lumina::compositor::AutoBackdropRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &quads,
                clear_color: wgpu::Color {
                    r: 0.1,
                    g: 0.12,
                    b: 0.18,
                    a: 1.0,
                },
                time: 0.0,
                texture: None,
                cursor: None,
                rtt_composites: None,
            },
        )
        .expect("Render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Readback Encoder"),
    });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue().submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback.read_pixels_blocking(ctx.device()).expect("Readback failed");
    save_image("text_with_backdrop", &pixels, TEST_WIDTH, TEST_HEIGHT);

    println!("Saved to {}/text_with_backdrop.png", OUTPUT_DIR);
    println!();
    println!("Expected results:");
    println!("  - Background text visible THROUGH glass (possibly blurred/distorted)");
    println!("  - Background text visible OUTSIDE glass (sharp)");
    println!("  - Foreground text 'Text In Front' visible sharp at bottom right");
    println!();
    println!("BUG: If ALL text is invisible, the unified pipeline bug is present.");
}

// =============================================================================
// Test: Text with backdrop blur using explicit background/foreground
// =============================================================================

/// Alternative test using explicit backdrop regions instead of auto-detection.
/// This tests a different code path and may help isolate where the bug occurs.
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_with_explicit_backdrop() {
    use lumina::compositor::BackdropRegion;

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .max_backdrop_regions(4)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Queue text (all at z=0 - background)
    compositor
        .text("Text Behind Glass")
        .at(20.0, 40.0)
        .size(24.0)
        .color(Color::WHITE)
        .z(0.0)
        .queue();

    compositor
        .text("The quick brown fox jumps over the lazy dog.")
        .at(20.0, 100.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.95, 0.90, 0.80))
        .z(0.0)
        .queue();

    compositor
        .text("Pack my box with five dozen liquor jugs.")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.80, 0.90, 0.95))
        .z(0.0)
        .queue();

    compositor
        .text("How vexingly quick daft zebras jump!")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::from_linear_rgb(0.95, 0.85, 0.90))
        .z(0.0)
        .queue();

    // Background quads
    let background = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::from_linear_rgb(0.1, 0.12, 0.18)),
    ];

    // Explicit backdrop region
    let regions = [
        BackdropRegion::frosted_glass(150.0, 60.0, 300.0, 250.0).with_corner_radius(24.0)
    ];

    // Foreground quads (the glass panel visual)
    let foreground = vec![
        Quad::new()
            .at(150.0, 60.0)
            .size(300.0, 250.0)
            .z(1.0)
            .with_style(
                lumina::Style::new()
                    .background(Color::from_linear_rgba(1.0, 1.0, 1.0, 0.1))
                    .corner_radius(24.0),
            ),
    ];

    // Convert to instances for the render call
    let bg_instances: Vec<_> = background.iter().map(|q| q.to_instance(&mut compositor)).collect();
    let fg_instances: Vec<_> = foreground.iter().map(|q| q.to_instance(&mut compositor)).collect();

    // Render
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Text With Explicit Backdrop Test"),
        size: wgpu::Extent3d {
            width: TEST_WIDTH,
            height: TEST_HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Text With Explicit Backdrop Encoder"),
    });

    // Use the explicit backdrop render path
    compositor
        .render_instances(
            ctx.device(),
            ctx.queue(),
            lumina::compositor::InstanceRenderRequest {
                encoder: &mut encoder,
                output: &view,
                instances: &bg_instances,
                clear_color: wgpu::Color {
                    r: 0.1,
                    g: 0.12,
                    b: 0.18,
                    a: 1.0,
                },
                time: 0.0,
                damage: None,
                texture: None,
                backdrop: Some(lumina::compositor::InstanceBackdropRequest {
                    regions: &regions,
                    foreground: &fg_instances,
                }),
            },
        )
        .expect("Render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
    let mut copy_encoder = ctx.device().create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("Readback Encoder"),
    });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue().submit([encoder.finish(), copy_encoder.finish()]);

    let pixels = readback.read_pixels_blocking(ctx.device()).expect("Readback failed");
    save_image("text_with_explicit_backdrop", &pixels, TEST_WIDTH, TEST_HEIGHT);

    println!("Saved to {}/text_with_explicit_backdrop.png", OUTPUT_DIR);
    println!();
    println!("This uses explicit backdrop regions instead of auto-detection.");
    println!("If auto fails but this works, the bug is in auto-detection.");
    println!("If both fail, the bug is in the backdrop render path itself.");
}
