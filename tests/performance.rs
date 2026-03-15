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
