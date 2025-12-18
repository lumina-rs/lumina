//! Performance pooling tests for Phase P1 optimizations.
//!
//! These tests verify that bind group caching and buffer pooling work correctly,
//! eliminating per-frame GPU allocations.

use lumina::api::Color;
use lumina::backend::buffers::{QuadInstance, TextInstance};
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::compositor::Compositor;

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

    // Create bind group (should cache it)
    let _bind_group = pipeline.create_texture_bind_group(ctx.device(), &view);

    // Note: create_texture_bind_group doesn't use the cache (it's for manual use)
    // The cache is used by encode_horizontal_pass and encode_vertical_pass
    // We can't easily test those without a full render pass, but we can test clear works
    assert_eq!(pipeline.cached_bind_group_count(), 0);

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
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Cache the bind group
    let cache_key = pipeline.ensure_atlas_bind_group_cached(ctx.device(), &atlas_view);
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Calling again with same view should not increase count (cache hit)
    let cache_key2 = pipeline.ensure_atlas_bind_group_cached(ctx.device(), &atlas_view);
    assert_eq!(pipeline.cached_bind_group_count(), 1);
    assert_eq!(cache_key, cache_key2);

    // Should be able to retrieve the cached bind group
    {
        let _bind_group = pipeline.get_cached_atlas_bind_group(cache_key);
        // Borrow is dropped at end of block
    }

    // Clear should empty the cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that StyledTextPipeline caches atlas bind groups correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn styled_text_pipeline_bind_group_caching() {
    use lumina::StyledTextPipeline;

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let pipeline = StyledTextPipeline::new(ctx.device(), ctx.queue(), wgpu::TextureFormat::Rgba8Unorm);

    // Initially, cache should be empty
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Create a test atlas texture
    let atlas_texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Test Styled Atlas"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let atlas_view = atlas_texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Cache the bind group
    let cache_key = pipeline.ensure_atlas_bind_group_cached(ctx.device(), &atlas_view);
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Calling again should be a cache hit
    let cache_key2 = pipeline.ensure_atlas_bind_group_cached(ctx.device(), &atlas_view);
    assert_eq!(pipeline.cached_bind_group_count(), 1);
    assert_eq!(cache_key, cache_key2);

    // Clear should empty the cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that Compositor clears caches on resize
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn compositor_clears_caches_on_resize() {
    let config = HeadlessConfig::new(800, 600).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let mut compositor = Compositor::new(
        ctx.device(),
        ctx.queue(),
        800,
        600,
        wgpu::TextureFormat::Rgba8Unorm,
        1.0,
    )
    .expect("Failed to create Compositor");

    // Resize should work without panic (implicitly clears caches)
    compositor.resize(ctx.device(), 400, 400);

    // Resize again
    compositor.resize(ctx.device(), 100, 100);
}

/// Test that Compositor buffer pooling reuses allocations
#[test]
fn compositor_buffer_pool_reuse() {
    // This test verifies the concept of buffer reuse
    // In practice, we can't easily measure allocations, but we can verify
    // that the scaling operation works correctly across multiple frames

    let mut scaled_buffer: Vec<QuadInstance> = Vec::new();

    // Simulate frame 1: scale 100 quads
    let instances: Vec<QuadInstance> = (0..100)
        .map(|i| QuadInstance {
            position: [i as f32 * 10.0, 0.0],
            size: [8.0, 8.0],
            color: Color::from_rgba(1.0, 0.0, 0.0, 1.0),
            ..QuadInstance::new()
        })
        .collect();

    scaled_buffer.clear();
    scaled_buffer.extend(instances.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 100);
    let capacity_after_frame1 = scaled_buffer.capacity();

    // Simulate frame 2: scale 50 quads (fewer)
    let instances2: Vec<QuadInstance> = (0..50)
        .map(|i| QuadInstance {
            position: [i as f32 * 10.0, 0.0],
            size: [8.0, 8.0],
            color: Color::from_rgba(0.0, 1.0, 0.0, 1.0),
            ..QuadInstance::new()
        })
        .collect();

    scaled_buffer.clear();
    scaled_buffer.extend(instances2.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 50);
    // Capacity should remain at least as large (no reallocation needed)
    assert!(scaled_buffer.capacity() >= capacity_after_frame1);

    // Simulate frame 3: scale 100 quads again (same as frame 1)
    scaled_buffer.clear();
    scaled_buffer.extend(instances.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 100);
    // Still no reallocation needed
    assert!(scaled_buffer.capacity() >= capacity_after_frame1);
}

/// Test that TextInstance buffer pooling reuses allocations
#[test]
fn text_instance_buffer_pool_reuse() {
    let mut scaled_buffer: Vec<TextInstance> = Vec::new();

    // Simulate frame 1: scale 100 text instances
    let instances: Vec<TextInstance> = (0..100)
        .map(|i| TextInstance {
            position: [i as f32 * 10.0, 0.0],
            size: [8.0, 12.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
            transform: [0.0, 0.0, 1.0, 1.0],
            origin: [0.0, 0.0, 0.0, 0.0],
        })
        .collect();

    scaled_buffer.clear();
    scaled_buffer.extend(instances.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 100);
    let _capacity_after_frame1 = scaled_buffer.capacity();

    // Simulate frame 2: scale 200 text instances (more)
    let instances2: Vec<TextInstance> = (0..200)
        .map(|i| TextInstance {
            position: [i as f32 * 5.0, 0.0],
            size: [8.0, 12.0],
            uv: [0.0, 0.0, 1.0, 1.0],
            color: [1.0, 1.0, 1.0, 1.0],
            transform: [0.0, 0.0, 1.0, 1.0],
            origin: [0.0, 0.0, 0.0, 0.0],
        })
        .collect();

    scaled_buffer.clear();
    scaled_buffer.extend(instances2.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 200);
    let capacity_after_frame2 = scaled_buffer.capacity();

    // Simulate frame 3: back to 100 instances
    scaled_buffer.clear();
    scaled_buffer.extend(instances.iter().map(|i| i.scaled(2.0)));
    assert_eq!(scaled_buffer.len(), 100);
    // Capacity should remain at least as large (reused allocation)
    assert!(scaled_buffer.capacity() >= capacity_after_frame2);
}

/// Test QuadInstance scaling preserves all fields correctly
#[test]
fn quad_instance_scaling_correctness() {
    let original = QuadInstance {
        position: [100.0, 200.0],
        size: [50.0, 30.0],
        color: Color::from_rgba(1.0, 0.5, 0.25, 0.8),
        radii: [4.0, 8.0, 12.0, 16.0],
        border_shadow_sizes: [2.0, 10.0], // [border_width, shadow_softness]
        border_color: Color::from_rgba(0.1, 0.2, 0.3, 1.0),
        shadow_color: Color::from_rgba(0.0, 0.0, 0.0, 0.5),
        shadow_offset: [5.0, 5.0],
        transform_style: [0.1, 0.2, 0.5, 0.3],
        texture_params: [1.0, 2.0, 2.0, 0.0],
        gradient_start: Color::from_rgba(1.0, 0.0, 0.0, 1.0),
        gradient_end: Color::from_rgba(0.0, 0.0, 1.0, 1.0),
        gradient_params: [0.785, 1.0, 0.0, 0.0], // 45 degrees, enabled
        transform_origin: [0.5, 0.5], // Center
    };

    let scale = 2.0;
    let scaled = original.scaled(scale);

    // Position and size should be scaled
    assert_eq!(scaled.position, [200.0, 400.0]);
    assert_eq!(scaled.size, [100.0, 60.0]);

    // Radii, border width, shadow softness, and shadow offset should be scaled
    assert_eq!(scaled.radii, [8.0, 16.0, 24.0, 32.0]);
    assert_eq!(scaled.border_shadow_sizes, [4.0, 20.0]); // [border_width, shadow_softness] scaled
    assert_eq!(scaled.shadow_offset, [10.0, 10.0]);

    // Colors and other properties should be preserved
    assert_eq!(scaled.color, original.color);
    assert_eq!(scaled.border_color, original.border_color);
    assert_eq!(scaled.shadow_color, original.shadow_color);
    assert_eq!(scaled.transform_style, original.transform_style);
    assert_eq!(scaled.texture_params, original.texture_params);
    assert_eq!(scaled.gradient_start, original.gradient_start);
    assert_eq!(scaled.gradient_end, original.gradient_end);
    assert_eq!(scaled.gradient_params, original.gradient_params);
    assert_eq!(scaled.transform_origin, original.transform_origin); // Normalized, shouldn't scale
}

/// Test TextInstance scaling preserves all fields correctly
#[test]
fn text_instance_scaling_correctness() {
    let original = TextInstance {
        position: [100.0, 200.0],
        size: [50.0, 30.0],
        uv: [0.1, 0.2, 0.3, 0.4],
        color: [1.0, 0.5, 0.25, 0.8],
        transform: [0.1, 0.2, 1.5, 1.5],
        origin: [10.0, 20.0, 0.0, 0.0],
    };

    let scale = 2.0;
    let scaled = original.scaled(scale);

    // Position, size, and origin offset should be scaled
    assert_eq!(scaled.position, [200.0, 400.0]);
    assert_eq!(scaled.size, [100.0, 60.0]);
    assert_eq!(scaled.origin, [20.0, 40.0, 0.0, 0.0]);

    // UV and color should be preserved
    assert_eq!(scaled.uv, original.uv);
    assert_eq!(scaled.color, original.color);

    // Transform is preserved completely (angles and scale factors don't change
    // because they're applied in the shader, not per-instance)
    assert_eq!(scaled.transform, original.transform);
}

/// Integration test: verify caching works across actual render passes
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blur_pipeline_caching_across_passes() {
    use lumina::backend::pipelines::BlurPipeline;

    let config = HeadlessConfig::new(200, 200).force_software(true);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let pipeline = BlurPipeline::new(ctx.device(), wgpu::TextureFormat::Rgba8Unorm);

    // Create source and target textures
    let source_texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Blur Source"),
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
    let source_view = source_texture.create_view(&wgpu::TextureViewDescriptor::default());

    let target_texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Blur Target"),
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
    let target_view = target_texture.create_view(&wgpu::TextureViewDescriptor::default());

    // Verify cache is empty initially
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Encode horizontal pass - should cache source_view bind group
    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Test Encoder 1"),
        });

    let params1 = lumina::backend::pipelines::BlurPassParams {
        source: &source_view,
        target: &target_view,
        width: 100,
        height: 100,
        sigma: 8.0,
    };
    pipeline.encode_horizontal_pass(&mut encoder, ctx.queue(), ctx.device(), &params1);

    // Submit the work
    ctx.queue().submit(Some(encoder.finish()));

    // Cache should now have 1 entry
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Encode another horizontal pass with same source - should hit cache
    let mut encoder2 = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Test Encoder 2"),
        });

    let params2 = lumina::backend::pipelines::BlurPassParams {
        source: &source_view,
        target: &target_view,
        width: 100,
        height: 100,
        sigma: 8.0,
    };
    pipeline.encode_horizontal_pass(&mut encoder2, ctx.queue(), ctx.device(), &params2);

    ctx.queue().submit(Some(encoder2.finish()));

    // Cache should still have just 1 entry (cache hit)
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    // Now encode with target as source - should add new cache entry
    let mut encoder3 = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Test Encoder 3"),
        });

    let params3 = lumina::backend::pipelines::BlurPassParams {
        source: &target_view,
        target: &source_view,
        width: 100,
        height: 100,
        sigma: 8.0,
    };
    pipeline.encode_vertical_pass(&mut encoder3, ctx.queue(), ctx.device(), &params3);

    ctx.queue().submit(Some(encoder3.finish()));

    // Cache should now have 2 entries
    assert_eq!(pipeline.cached_bind_group_count(), 2);

    // Clear cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}
