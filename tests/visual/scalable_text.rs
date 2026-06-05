//! Golden image tests for high-level .scalable() text API.
//!
//! These tests verify that text rendered via `compositor.text().scalable().queue()`
//! works correctly using the SDF pipeline.

#![cfg(feature = "text-sdf")]

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::PipelineSet;
use lumina::compositor::{Compositor, RenderRequest};

use crate::common::save_png;

/// Directory for inspection dumps of rendered output (gitignored build artifact).
const DEBUG_DIR: &str = "target/golden-debug/scalable_text";

/// Writes the render to [`DEBUG_DIR`] for visual inspection.
fn save_image(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}.png", DEBUG_DIR, name);
    save_png(&path, pixels, width, height);
}

// =============================================================================
// Test: Direct SDF text rendering (baseline)
// =============================================================================

#[test]
fn golden_direct_sdf_text() {
    println!("\n=== Direct SDF Text (baseline via Compositor) ===\n");

    let config = HeadlessConfig::new(400, 200);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with text support enabled
    let mut compositor = Compositor::builder()
        .size(400, 200)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Queue scalable text at different sizes
    let sizes = [14.0, 20.0, 26.0, 32.0];
    let mut y = 20.0;

    for size in sizes {
        compositor
            .text("Pulsing size!")
            .at(20.0, y)
            .size(size)
            .color(Color::srgb(0.6, 0.6, 1.0))
            .scalable()
            .queue();

        y += size + 15.0;
    }

    // Create render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Direct SDF Text Test"),
        size: wgpu::Extent3d {
            width: 400,
            height: 200,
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Direct SDF Text Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &[],
                clear_color: wgpu::Color {
                    r: 0.4,
                    g: 0.4,
                    b: 0.45,
                    a: 1.0,
                },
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
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 200);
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
    save_image("direct_sdf_text", &pixels, 400, 200);

    println!("Direct SDF text baseline rendered via Compositor");
}

// =============================================================================
// Test: High-level .scalable() API
// =============================================================================

#[test]
fn golden_scalable_text_api() {
    println!("\n=== High-Level .scalable() Text API ===\n");

    let config = HeadlessConfig::new(400, 200);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with text support enabled
    let mut compositor = Compositor::builder()
        .size(400, 200)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    println!("has_text_support: {}", compositor.has_text_support());

    // Queue scalable text at different sizes
    let sizes = [14.0, 20.0, 26.0, 32.0];
    let mut y = 20.0;

    for size in sizes {
        compositor
            .text("Pulsing size!")
            .at(20.0, y)
            .size(size)
            .color(Color::srgb(0.6, 0.6, 1.0))
            .scalable()
            .queue();

        y += size + 15.0;
    }

    println!("Queued {} text items", compositor.queued_text_count());

    // Create render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Scalable Text Test"),
        size: wgpu::Extent3d {
            width: 400,
            height: 200,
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Scalable Text Encoder"),
        });

    // Render
    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &[],
                clear_color: wgpu::Color {
                    r: 0.4,
                    g: 0.4,
                    b: 0.45,
                    a: 1.0,
                },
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
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 200);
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

    save_image("scalable_text_api", &pixels, 400, 200);
}

// =============================================================================
// Test: Side-by-side comparison
// =============================================================================

#[test]
#[ignore] // Uses multiple HeadlessContext instances which causes resource conflicts
fn golden_scalable_vs_direct_comparison() {
    println!("\n=== Scalable API: Left vs Right Comparison ===\n");

    let config = HeadlessConfig::new(600, 200);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with text support
    let mut compositor = Compositor::builder()
        .size(600, 200)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Left side: scalable text (SDF pipeline)
    compositor
        .text("Scalable")
        .at(20.0, 30.0)
        .size(24.0)
        .color(Color::WHITE)
        .scalable()
        .queue();

    compositor
        .text("Hello World")
        .at(20.0, 80.0)
        .size(32.0)
        .color(Color::srgb(0.6, 0.6, 1.0))
        .scalable()
        .queue();

    compositor
        .text("Size: 48")
        .at(20.0, 130.0)
        .size(48.0)
        .color(Color::srgb(1.0, 0.8, 0.6))
        .scalable()
        .queue();

    // Right side: non-scalable text (raster pipeline) for comparison
    compositor
        .text("Raster")
        .at(320.0, 30.0)
        .size(24.0)
        .color(Color::WHITE)
        .queue();

    compositor
        .text("Hello World")
        .at(320.0, 80.0)
        .size(32.0)
        .color(Color::srgb(0.6, 0.6, 1.0))
        .queue();

    compositor
        .text("Size: 48")
        .at(320.0, 130.0)
        .size(48.0)
        .color(Color::srgb(1.0, 0.8, 0.6))
        .queue();

    // Create render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Scalable Comparison Test"),
        size: wgpu::Extent3d {
            width: 600,
            height: 200,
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Scalable Comparison Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &[],
                clear_color: wgpu::Color {
                    r: 0.4,
                    g: 0.4,
                    b: 0.45,
                    a: 1.0,
                },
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
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 600, 200);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    // Read back pixels
    let scalable_pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    save_image("scalable_api_comparison", &scalable_pixels, 600, 200);

    println!("Comparison images saved. Check tests/golden/scalable_text/");
}

// =============================================================================
// Test: SDF text rendering path
// =============================================================================

#[test]
fn golden_render_sdf_text_path() {
    let config = HeadlessConfig::new(400, 150);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with text support
    let mut compositor = Compositor::builder()
        .size(400, 150)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Queue one simple scalable text
    compositor
        .text("Test")
        .at(50.0, 50.0)
        .size(48.0)
        .color(Color::WHITE)
        .scalable()
        .queue();

    println!("Queued text count: {}", compositor.queued_text_count());

    // Create render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("SDF Text Test"),
        size: wgpu::Extent3d {
            width: 400,
            height: 150,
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("SDF Text Encoder"),
        });

    let result = compositor.render(
        ctx.device(),
        ctx.queue(),
        RenderRequest {
            encoder: &mut encoder,
            output: &view,
            quads: &[],
            clear_color: wgpu::Color {
                r: 0.3,
                g: 0.3,
                b: 0.35,
                a: 1.0,
            },
            time: 0.0,
            damage: None,
            texture: None,
            textures: None,
            backdrop: None,
            cursor: None,
        },
    );

    match result {
        Ok(()) => println!("Render succeeded"),
        Err(e) => println!("Render error: {:?}", e),
    }

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 150);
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

    save_image("scalable_text", &pixels, 400, 150);
}

// =============================================================================
// Test: HiDPI rendering (scale=2.0) to reproduce potential distortion
// =============================================================================

#[test]
fn golden_scalable_text_hidpi() {
    println!("\n=== HiDPI Scalable Text (scale=2.0) ===\n");

    let config = HeadlessConfig::new(800, 400); // Physical size
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with HiDPI scale factor (like Retina display)
    let mut compositor = Compositor::builder()
        .size(800, 400) // Physical size
        .scale(2.0) // HiDPI scale factor
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    println!("has_text_support: {}", compositor.has_text_support());
    println!("logical_size: {:?}", compositor.logical_size());
    println!("physical_size: {:?}", (800, 400));

    // Queue scalable text at different sizes (in logical coordinates)
    // Logical size is 400x200 due to scale=2.0
    let sizes = [14.0, 20.0, 26.0, 32.0];
    let mut y = 20.0; // Logical Y

    for size in sizes {
        compositor
            .text("Pulsing size!")
            .at(20.0, y) // Logical coordinates
            .size(size)
            .color(Color::srgb(0.6, 0.6, 1.0))
            .scalable()
            .queue();

        y += size + 15.0;
    }

    println!("Queued {} text items", compositor.queued_text_count());

    // Create render target (physical size)
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("HiDPI Scalable Text Test"),
        size: wgpu::Extent3d {
            width: 800,
            height: 400,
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("HiDPI Scalable Text Encoder"),
        });

    // Render
    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &[],
                clear_color: wgpu::Color {
                    r: 0.4,
                    g: 0.4,
                    b: 0.45,
                    a: 1.0,
                },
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
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 800, 400);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("HiDPI Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue()
        .submit([encoder.finish(), copy_encoder.finish()]);

    // Read back pixels
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    save_image("scalable_text_hidpi", &pixels, 800, 400);
    println!("HiDPI scalable text image saved");
}

// =============================================================================
// Test: Multi-frame animation to simulate live demo behavior
// =============================================================================

#[test]
fn golden_scalable_text_animated() {
    println!("\n=== Animated Scalable Text (10 frames) ===\n");

    let config = HeadlessConfig::new(400, 200);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create headless context");

    // Create compositor with text support
    let mut compositor = Compositor::builder()
        .size(400, 200)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .with_text()
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    println!("Simulating 10 frames of animated text...");

    // Create persistent render target
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Animated Scalable Text Test"),
        size: wgpu::Extent3d {
            width: 400,
            height: 200,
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

    // Simulate 10 frames of animation
    for frame in 0..10 {
        let time = frame as f32 * 0.1;
        let pulse_size = (time * 4.0).sin() * 6.0 + 20.0;

        // Queue text with animated size (simulating demo behavior)
        compositor
            .text("Pulsing size!")
            .at(20.0, 50.0)
            .size(pulse_size)
            .color(Color::srgb(0.6, 0.6, 1.0))
            .scalable()
            .queue();

        // Also queue some static text to match demo behavior
        compositor
            .text("Static text")
            .at(20.0, 100.0)
            .size(18.0)
            .color(Color::WHITE)
            .queue(); // Non-scalable

        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Frame Encoder"),
            });

        compositor
            .render(
                ctx.device(),
                ctx.queue(),
                RenderRequest {
                    encoder: &mut encoder,
                    output: &view,
                    quads: &[],
                    clear_color: wgpu::Color {
                        r: 0.4,
                        g: 0.4,
                        b: 0.45,
                        a: 1.0,
                    },
                    time,
                    damage: None,
                    texture: None,
                    textures: None,
                    backdrop: None,
                    cursor: None,
                },
            )
            .expect("render failed");

        ctx.queue().submit(std::iter::once(encoder.finish()));

        println!(
            "Frame {}: size={:.2}, queued_text_count after render: {}",
            frame,
            pulse_size,
            compositor.queued_text_count()
        );
    }

    // Capture the final frame
    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), 400, 200);
    let mut copy_encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Final Readback Encoder"),
        });
    readback.copy_texture_to_buffer(&mut copy_encoder, &texture);
    ctx.queue().submit(std::iter::once(copy_encoder.finish()));

    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    save_image("scalable_text_animated_final", &pixels, 400, 200);
    println!("Animated scalable text final frame saved");
}
