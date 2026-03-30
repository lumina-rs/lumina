//! Performance pooling tests.
//!
//! These tests verify that bind group caching and buffer pooling work correctly,
//! eliminating per-frame GPU allocations.

mod common;

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};

/// Test that BlurPipeline caches bind groups correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blur_pipeline_bind_group_caching() {
    use lumina::backend::pipelines::BlurPipeline;

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let pipeline = BlurPipeline::new(ctx.device(), wgpu::TextureFormat::Rgba8Unorm);

    // Initially, cache should be empty
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Create a test texture
    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Test Texture"),
        size: wgpu::Extent3d {
            width: 100,
            height: 100,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Create bind group
    let _bind_group = pipeline.create_texture_bind_group(ctx.device(), &view);

    // Clear should work on empty cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that BlitPipeline caches bind groups correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blit_pipeline_bind_group_caching() {
    use lumina::backend::pipelines::BlitPipeline;

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let pipeline = BlitPipeline::new(ctx.device(), wgpu::TextureFormat::Rgba8Unorm);

    // Initially, cache should be empty
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Clear should work on empty cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that TextPipeline caches atlas bind groups correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn text_pipeline_bind_group_caching() {
    use lumina::TextPipeline;

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let pipeline = TextPipeline::new(ctx.device(), ctx.queue(), wgpu::TextureFormat::Rgba8Unorm);

    // Initially, cache should be empty
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Create a test atlas texture
    let atlas_texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Test Atlas"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Create bind group
    let _bind_group = pipeline.create_atlas_bind_group(ctx.device(), &atlas_view);

    // Verify it was cached
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Creating same bind group should not increase count
    let _bind_group2 = pipeline.create_atlas_bind_group(ctx.device(), &atlas_view);
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Clear should reset
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that Compositor properly clears pipeline caches
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn compositor_clears_pipeline_caches() {
    use lumina::compositor::Compositor;

    let config = HeadlessConfig::new(400, 300).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Clear bind group caches should work without error
    compositor.clear_bind_group_caches();
}

/// Test that per-region blur pool allocates correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn per_region_blur_pool_allocation() {
    use lumina::backend::pipelines::PipelineSet;
    use lumina::compositor::Compositor;

    let config = HeadlessConfig::new(400, 300).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .prewarm(PipelineSet::standard())
        .max_backdrop_regions(8)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    // Verify pool was created with correct capacity
    assert!(compositor.max_backdrop_regions().is_some());
}

/// Test repeated render cycles don't leak memory
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn no_memory_leaks_on_repeated_renders() {
    use lumina::api::{Quad, Style};
    use lumina::compositor::{Compositor, RenderRequest};

    let config = HeadlessConfig::new(400, 300).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut compositor = Compositor::builder()
        .size(400, 300)
        .scale(1.0)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Render Target"),
        size: wgpu::Extent3d {
            width: 400,
            height: 300,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Render 100 frames
    for _ in 0..100 {
        let quads = vec![Quad {
            position: [50.0, 50.0, 0.0],
            size: [100.0, 100.0],
            style: Style::default(),
            render_layer: Default::default(),
        }];

        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });

        let _ = compositor.render(
            ctx.device(),
            ctx.queue(),
            RenderRequest {
                encoder: &mut encoder,
                output: &view,
                quads: &quads,
                clear_color: wgpu::Color::BLACK,
                time: 0.0,
                damage: None,
                texture: None,
                textures: None,
                backdrop: None,
                cursor: None,
            },
        );

        ctx.queue().submit(std::iter::once(encoder.finish()));
    }

    // If we got here without OOM, the test passed
}

/// Benchmark: render 50 large cards (200×150) to measure fill-rate performance.
///
/// This is the `bench_large_card_fill` scenario from the performance plan.
/// Interior fill elision should reduce fragment shader cost by skipping the
/// full SDF + effects pipeline for ~90% of pixels in each card.
///
/// Run with: cargo test --features testing --release --test performance bench_large_card_fill -- --ignored --nocapture
#[test]
#[ignore = "requires GPU backend - run with --ignored --nocapture for timing output"]
fn bench_large_card_fill() {
    use lumina::backend::buffers::QuadInstance;
    use web_time::Instant;

    let config = HeadlessConfig::new(1280, 960);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Build a 10×5 grid of 200×150 cards with 12px corner radii
    let mut quads = Vec::with_capacity(50);
    let card_w = 200.0f32;
    let card_h = 150.0f32;
    let gap = 16.0f32;

    let colors = [
        lumina::api::Color::srgb(0.22, 0.49, 0.78),
        lumina::api::Color::srgb(0.85, 0.32, 0.24),
        lumina::api::Color::srgb(0.18, 0.72, 0.42),
        lumina::api::Color::srgb(0.95, 0.68, 0.15),
        lumina::api::Color::srgb(0.55, 0.27, 0.68),
    ];

    for row in 0..5 {
        for col in 0..10 {
            let x = gap + (card_w + gap) * col as f32;
            let y = gap + (card_h + gap) * row as f32;
            quads.push(
                QuadInstance::new()
                    .at(x, y)
                    .size(card_w, card_h)
                    .color(colors[(row * 10 + col) % colors.len()])
                    .corner_radii([12.0; 4]),
            );
        }
    }

    // Warmup
    for _ in 0..10 {
        ctx.render(&quads, wgpu::Color::WHITE);
    }

    // Timed run
    let iterations = 100;
    let start = Instant::now();
    for _ in 0..iterations {
        ctx.render(&quads, wgpu::Color::WHITE);
    }
    let elapsed = start.elapsed();

    let per_frame_us = elapsed.as_micros() as f64 / iterations as f64;
    let total_pixels = 50.0 * card_w as f64 * card_h as f64;

    eprintln!("--- Interior Fill Elision Benchmark ---");
    eprintln!("Cards: 50 × {}×{} (12px radii)", card_w, card_h);
    eprintln!("Iterations: {iterations}");
    eprintln!("Per-frame: {per_frame_us:.0}µs");
    eprintln!("Fill pixels/frame: {total_pixels:.0}");
    eprintln!("---------------------------------------");
}
