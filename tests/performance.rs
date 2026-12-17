//! Performance pooling tests.
//!
//! These tests verify that bind group caching and buffer pooling work correctly,
//! eliminating per-frame GPU allocations.

mod common;

use lumina::backend::headless::{HeadlessConfig, HeadlessContext};

// Note: BlurPipeline intentionally does NOT cache texture bind groups. Its
// blur-pass callers pass stack-local clones of pool texture views, whose
// addresses get reused across regions, so a pointer-keyed cache would hand
// back a bind group pointing at the wrong texture (see the rationale in
// `BlurPipeline::encode_horizontal_pass`). Each pass builds a fresh bind group
// instead, so there is no cache to count or clear — hence no caching test here.

/// Test that BlitPipeline caches bind groups correctly
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blit_pipeline_bind_group_caching() {
    use lumina::backend::pipelines::BlitPipeline;

    let config = HeadlessConfig::new(200, 200).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let pipeline = BlitPipeline::new(ctx.device(), wgpu::TextureFormat::Rgba8Unorm);

    // Initially, cache should be empty
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    // Clear should work on empty cache
    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// TextPipeline caches the atlas bind group for the view it binds, and builds
/// a new one for a new view — the atlas growing into a new texture.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn text_pipeline_bind_group_caching() {
    use lumina::TextPipeline;

    let config = HeadlessConfig::new(200, 200).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let pipeline = TextPipeline::new(ctx.device(), ctx.queue(), wgpu::TextureFormat::Rgba8Unorm);
    assert_eq!(pipeline.cached_bind_group_count(), 0);

    let atlas_view = |side: u32| {
        ctx.device()
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Test Atlas"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };

    let small = atlas_view(512);
    let first = pipeline.atlas_bind_group(ctx.device(), &small);
    assert_eq!(pipeline.cached_bind_group_count(), 1);
    assert_eq!(pipeline.atlas_bind_group(ctx.device(), &small), first);

    let grown = atlas_view(1024);
    let second = pipeline.atlas_bind_group(ctx.device(), &grown);
    assert_ne!(second, first, "a new view gets a bind group of its own");
    assert_eq!(pipeline.cached_bind_group_count(), 1);

    pipeline.clear_bind_group_cache();
    assert_eq!(pipeline.cached_bind_group_count(), 0);
}

/// Test that Compositor properly clears pipeline caches
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn compositor_clears_pipeline_caches() {
    use lumina::compositor::Compositor;

    let config = HeadlessConfig::new(400, 300).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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

    let config = HeadlessConfig::new(400, 300).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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

    let config = HeadlessConfig::new(400, 300).software();
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
            camera: None,
        }];

        let mut encoder = ctx
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });

        let _ = compositor.render(
            ctx.device(),
            ctx.queue(),
            RenderRequest::new(&mut encoder, &view, &quads, wgpu::Color::BLACK, 0.0),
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
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
        ctx.render(&quads, wgpu::Color::WHITE)
            .expect("frame renders");
    }

    // Timed run
    let iterations = 100;
    let start = Instant::now();
    for _ in 0..iterations {
        ctx.render(&quads, wgpu::Color::WHITE)
            .expect("frame renders");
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

/// Benchmark: render 10k / 50k / 75k / 100k animated `QuadInstance`s via
/// `Compositor::render_instances` (same pattern as `examples/performance/benchmark.rs`
/// `instances` path) to measure CPU record time and total frame time across the
/// high-instance scaling curve.
///
/// Run with: `cargo test --features testing --release --test performance bench_high_instance_throughput -- --ignored --nocapture`
#[test]
#[ignore = "requires GPU backend - run with --ignored --nocapture for timing output"]
fn bench_high_instance_throughput() {
    use lumina::api::Color;
    use lumina::backend::buffers::QuadInstance;
    use lumina::compositor::{Compositor, InstanceRenderRequest};
    use web_time::Instant;

    let (width, height) = (1280u32, 720u32);
    let config = HeadlessConfig::new(width, height);
    let ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let target = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Bench Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ctx.format(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let mut compositor = Compositor::builder()
        .size(width, height)
        .scale(1.0)
        .buffer_capacity(100_000)
        .build(ctx.device_arc(), ctx.queue_arc(), ctx.format())
        .expect("Failed to create compositor");

    let make_instances = |count: usize, t: f32, unique_colors: bool| -> Vec<QuadInstance> {
        let mut out = Vec::with_capacity(count);
        let cols = (count as f32).sqrt().ceil() as usize;
        let rows = count.div_ceil(cols);
        let padding = 4.0f32;
        let qw = (width as f32 - padding * 2.0) / cols as f32 - padding;
        let qh = (height as f32 - padding * 2.0) / rows as f32 - padding;
        let size = qw.min(qh).max(4.0);
        for i in 0..count {
            let col = i % cols;
            let row = i / cols;
            let base_x = padding + col as f32 * (size + padding);
            let base_y = padding + row as f32 * (size + padding);
            let phase = (col as f32 * 0.3 + row as f32 * 0.2 + t * 2.0).sin();
            let offset_x = phase * 3.0;
            let offset_y = (phase * 1.5 + t).cos() * 2.0;
            let color = if unique_colors {
                let hue = ((i as f32 / count as f32) + t * 0.1) % 1.0;
                Color::srgba(hue, 1.0 - hue * 0.5, (hue * 0.7) % 1.0, 1.0)
            } else {
                let palette = [Color::RED, Color::GREEN, Color::BLUE, Color::WHITE];
                palette[i % palette.len()]
            };
            let radius = (size * 0.3) * ((i % 5) as f32 / 4.0);
            out.push(
                QuadInstance::new()
                    .at(base_x + offset_x, base_y + offset_y)
                    .size(size, size)
                    .color(color)
                    .corner_radius(radius),
            );
        }
        out
    };

    eprintln!(
        "Sizes: QuadInstance={}B, CompactInstance={}B, InstanceStyle={}B",
        std::mem::size_of::<QuadInstance>(),
        std::mem::size_of::<lumina::backend::buffers::CompactInstance>(),
        std::mem::size_of::<lumina::backend::buffers::InstanceStyle>(),
    );

    for &(label, unique_colors) in &[("unique-colors", true), ("4-palette", false)] {
        eprintln!("\n=== High-Instance Throughput ({label}) ===");
        for &count in &[10_000usize, 50_000, 75_000, 100_000] {
            // Warmup (grows StyleBuffer / scratch buffers)
            for w in 0..5u32 {
                let instances = make_instances(count, w as f32 * 0.016, unique_colors);
                let mut encoder = ctx
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                compositor
                    .render_instances(
                        ctx.device(),
                        ctx.queue(),
                        InstanceRenderRequest {
                            encoder: &mut encoder,
                            output: &view,
                            instances: &instances,
                            clear_color: wgpu::Color::BLACK,
                            time: w as f64 * 0.016,
                            damage: None,
                            texture: None,
                            textures: None,
                            backdrop: None,
                        },
                    )
                    .expect("warmup render");
                ctx.queue().submit(std::iter::once(encoder.finish()));
                let _ = ctx.device().poll(wgpu::PollType::wait_indefinitely());
            }

            let iters = 20u32;
            let mut cpu_ms = Vec::with_capacity(iters as usize);
            let mut total_ms = Vec::with_capacity(iters as usize);
            for k in 0..iters {
                let t = (k + 10) as f32 * 0.016;
                let instances = make_instances(count, t, unique_colors);
                let frame_start = Instant::now();
                let mut encoder = ctx
                    .device()
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
                compositor
                    .render_instances(
                        ctx.device(),
                        ctx.queue(),
                        InstanceRenderRequest {
                            encoder: &mut encoder,
                            output: &view,
                            instances: &instances,
                            clear_color: wgpu::Color::BLACK,
                            time: f64::from(t),
                            damage: None,
                            texture: None,
                            textures: None,
                            backdrop: None,
                        },
                    )
                    .expect("bench render");
                let record_elapsed = frame_start.elapsed();
                ctx.queue().submit(std::iter::once(encoder.finish()));
                let _ = ctx.device().poll(wgpu::PollType::wait_indefinitely());
                let total_elapsed = frame_start.elapsed();
                cpu_ms.push(record_elapsed.as_secs_f64() * 1000.0);
                total_ms.push(total_elapsed.as_secs_f64() * 1000.0);
            }
            cpu_ms.sort_by(|a, b| a.total_cmp(b));
            total_ms.sort_by(|a, b| a.total_cmp(b));
            let mid = cpu_ms.len() / 2;
            eprintln!(
                "  {:>7} quads | CPU record p50={:>6.2} ms (min={:>5.2}) | CPU+GPU p50={:>6.2} ms (min={:>5.2})",
                count, cpu_ms[mid], cpu_ms[0], total_ms[mid], total_ms[0]
            );
        }
    }
}
