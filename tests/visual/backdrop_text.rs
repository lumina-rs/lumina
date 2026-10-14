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
use lumina::{ColorScheme, GlassVariant, Radius};
use lumina::{Material, Quad};

use lumina::testing::GoldenTest;

use crate::common::{pixel_at, pixel_luminance};

const TEST_WIDTH: u32 = 500;
const TEST_HEIGHT: u32 = 400;
const GOLDEN_SUBDIR: &str = "backdrop_text";

/// Asserts the render matches the committed `<name>.png` within per-channel
/// tolerance. Set `UPDATE_GOLDEN=1` to (re)write baselines; on a mismatch,
/// `<name>_actual.png` and `<name>_diff.png` are written for inspection.
fn golden(ctx: &HeadlessContext) -> GoldenTest {
    GoldenTest::from_env("tests/golden")
        .with_subdir(GOLDEN_SUBDIR)
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
}

fn compare_golden(ctx: &HeadlessContext, name: &str, pixels: &[u8], width: u32, height: u32) {
    let result = golden(ctx)
        .compare(name, pixels, width, height)
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "{name}: visual regression — {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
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
        .color(Color::srgb(0.95, 0.90, 0.80))
        .queue();

    compositor
        .text("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::srgb(0.8, 0.9, 1.0))
        .queue();

    compositor
        .text("0123456789")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::srgb(0.9, 0.8, 0.7))
        .queue();

    // Background quads (no backdrop material)
    let background = vec![
        Quad::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::srgb(0.1, 0.12, 0.18)),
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Text Without Backdrop Encoder"),
        });

    compositor
        .render(
            ctx.device(),
            ctx.queue(),
            RenderRequest::new(
                &mut encoder,
                &view,
                &background,
                wgpu::Color {
                    r: 0.1,
                    g: 0.12,
                    b: 0.18,
                    a: 1.0,
                },
                0.0,
            ),
        )
        .expect("Render failed");

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT)
            .expect("readback");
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
        .expect("Readback failed");

    // =========================================================================
    // Pixel assertions: verify text is visible at each expected row.
    // Background is dark (lum ~0.12), so any pixel brighter than 0.2 is text.
    // =========================================================================

    let count_text_in_row = |y_range: std::ops::Range<u32>| -> usize {
        let mut count = 0;
        for y in y_range {
            for x in 20..400 {
                if let Some(px) = pixel_at(&pixels, x, y, TEST_WIDTH)
                    && pixel_luminance(px) > 0.25
                {
                    count += 1;
                }
            }
        }
        count
    };

    // "Text Without Backdrop" at y=40, size 24
    let row1 = count_text_in_row(35..65);
    assert!(row1 > 50, "Row 1 text not visible: {row1} text pixels");

    // "The quick brown fox..." at y=100, size 20
    let row2 = count_text_in_row(95..120);
    assert!(row2 > 50, "Row 2 text not visible: {row2} text pixels");

    // "ABCDEFGHIJKLMNOPQRSTUVWXYZ" at y=150, size 20
    let row3 = count_text_in_row(145..170);
    assert!(row3 > 50, "Row 3 text not visible: {row3} text pixels");

    // "0123456789" at y=200, size 20
    let row4 = count_text_in_row(195..220);
    assert!(row4 > 50, "Row 4 text not visible: {row4} text pixels");

    compare_golden(
        &ctx,
        "text_without_backdrop",
        &pixels,
        TEST_WIDTH,
        TEST_HEIGHT,
    );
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
    let liquid_glass = Material::glass(GlassVariant::Regular, ColorScheme::Light);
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
        .color(Color::srgb(0.95, 0.90, 0.80))
        .z(0.0)
        .queue();

    compositor
        .text("Pack my box with five dozen liquor jugs.")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::srgb(0.80, 0.90, 0.95))
        .z(0.0)
        .queue();

    compositor
        .text("How vexingly quick daft zebras jump!")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::srgb(0.95, 0.85, 0.90))
        .z(0.0)
        .queue();

    compositor
        .text("ABCDEFGHIJKLMNOPQRSTUVWXYZ")
        .at(20.0, 280.0)
        .size(20.0)
        .color(Color::srgb(0.9, 0.7, 0.5))
        .z(0.0)
        .queue();

    compositor
        .text("0123456789 !@#$%^&*()")
        .at(20.0, 320.0)
        .size(20.0)
        .color(Color::srgb(0.5, 0.7, 0.9))
        .z(0.0)
        .queue();

    // Queue FOREGROUND text (z=10, should render SHARP on top of everything)
    compositor
        .text("Text In Front (z=10)")
        .at(300.0, 350.0)
        .size(16.0)
        .color(Color::srgb(1.0, 1.0, 0.5))
        .z(10.0)
        .queue();

    // Create quads
    let mut quads = vec![
        // Background
        Quad::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::srgb(0.1, 0.12, 0.18)),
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
                    .corner_radius(Radius::Px(24.0))
                    .with_material(Material::glass(GlassVariant::Regular, ColorScheme::Light)),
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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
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
                textures: None,
                cursor: None,
            },
        )
        .expect("Render failed");

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT)
            .expect("readback");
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
        .expect("Readback failed");

    // =========================================================================
    // Pixel assertions: text should be visible both outside and through the
    // glass panel, and the foreground text should be clearly visible.
    //
    // Glass panel: (150, 60) size 300x250 → covers x=150..450, y=60..310
    // Background is dark (lum ~0.12).
    // =========================================================================

    let count_bright_pixels =
        |x_range: std::ops::Range<u32>, y_range: std::ops::Range<u32>| -> usize {
            let mut count = 0;
            for y in y_range {
                for x in x_range.clone() {
                    if let Some(px) = pixel_at(&pixels, x, y, TEST_WIDTH)
                        && pixel_luminance(px) > 0.25
                    {
                        count += 1;
                    }
                }
            }
            count
        };

    // Text outside glass (left side, x < 150): "Text Behind Glass" at y=40
    let outside_text = count_bright_pixels(20..140, 35..65);
    assert!(
        outside_text > 30,
        "Text should be visible outside glass panel: {outside_text} bright pixels"
    );

    // Foreground text "Text In Front (z=10)" at (300, 350) — below the glass panel
    let foreground_text = count_bright_pixels(300..470, 345..370);
    assert!(
        foreground_text > 20,
        "Foreground text (z=10) should be visible: {foreground_text} bright pixels"
    );

    compare_golden(&ctx, "text_with_backdrop", &pixels, TEST_WIDTH, TEST_HEIGHT);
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
        .color(Color::srgb(0.95, 0.90, 0.80))
        .z(0.0)
        .queue();

    compositor
        .text("Pack my box with five dozen liquor jugs.")
        .at(20.0, 150.0)
        .size(20.0)
        .color(Color::srgb(0.80, 0.90, 0.95))
        .z(0.0)
        .queue();

    compositor
        .text("How vexingly quick daft zebras jump!")
        .at(20.0, 200.0)
        .size(20.0)
        .color(Color::srgb(0.95, 0.85, 0.90))
        .z(0.0)
        .queue();

    // Background quads
    let background = [Quad::new()
        .at(0.0, 0.0)
        .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
        .color(Color::srgb(0.1, 0.12, 0.18))];

    // Explicit backdrop region
    let regions =
        [BackdropRegion::frosted_glass(150.0, 60.0, 300.0, 250.0).with_corner_radius(24.0)];

    // Foreground quads (the glass panel visual)
    let foreground = [Quad::new()
        .at(150.0, 60.0)
        .size(300.0, 250.0)
        .z(1.0)
        .with_style(
            lumina::Style::new()
                .background(Color::srgba(1.0, 1.0, 1.0, 0.1))
                .corner_radius(Radius::Px(24.0)),
        )];

    // Convert to instances for the render call
    let bg_instances: Vec<_> = background
        .iter()
        .map(|q| q.to_instance(&mut compositor))
        .collect();
    let fg_instances: Vec<_> = foreground
        .iter()
        .map(|q| q.to_instance(&mut compositor))
        .collect();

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

    let mut encoder = ctx
        .device()
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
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
                textures: None,
                backdrop: Some(lumina::compositor::InstanceBackdropRequest {
                    regions: &regions,
                    foreground: &fg_instances,
                }),
            },
        )
        .expect("Render failed");

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT)
            .expect("readback");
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
        .expect("Readback failed");

    // =========================================================================
    // Pixel assertions: text should be visible outside the glass panel.
    //
    // Glass panel: (150, 60) size 300x250 → covers x=150..450, y=60..310
    // Background is dark (lum ~0.12).
    // =========================================================================

    let count_bright_pixels =
        |x_range: std::ops::Range<u32>, y_range: std::ops::Range<u32>| -> usize {
            let mut count = 0;
            for y in y_range {
                for x in x_range.clone() {
                    if let Some(px) = pixel_at(&pixels, x, y, TEST_WIDTH)
                        && pixel_luminance(px) > 0.25
                    {
                        count += 1;
                    }
                }
            }
            count
        };

    // Text outside glass (left side): "Text Behind Glass" at y=40
    let outside_text = count_bright_pixels(20..140, 35..65);
    assert!(
        outside_text > 30,
        "Text should be visible outside glass panel: {outside_text} bright pixels"
    );

    // Text visible through glass (blurred but present):
    // "The quick brown fox..." starts at (20, 100), continues through glass at x=150+
    // Even blurred, some pixels should be brighter than the dark background
    let through_glass = count_bright_pixels(160..400, 90..130);
    assert!(
        through_glass > 10,
        "Text should be at least partially visible through glass: {through_glass} bright pixels"
    );

    // Blurred glass under text: blur-dominated, so cross-rasterizer runs
    // judge it by mean error.
    let result = golden(&ctx)
        .with_mean_error_budget(GoldenTest::BLUR_MEAN_ERROR)
        .compare(
            "text_with_explicit_backdrop",
            &pixels,
            TEST_WIDTH,
            TEST_HEIGHT,
        )
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "text_with_explicit_backdrop: visual regression — {} differing pixels ({:.2}%), mean error {:.2}",
        result.differing_pixels,
        result.diff_percentage(),
        result.mean_error
    );
}
