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

use lumina::testing::GoldenTest;

use crate::common::{pixel_at, pixel_luminance};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;
const GOLDEN_DIR: &str = "tests/golden/vibrant_text";

/// Asserts the render matches the committed `<name>.png` within per-channel
/// tolerance. Set `UPDATE_GOLDEN=1` to (re)write baselines; on a mismatch,
/// `<name>_actual.png` and `<name>_diff.png` are written for inspection.
fn compare_golden(name: &str, pixels: &[u8], width: u32, height: u32) {
    let result = GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(2)
        .with_create_if_missing(std::env::var("UPDATE_GOLDEN").is_ok())
        .compare(name, pixels, width, height)
        .expect("golden comparison failed");
    assert!(
        result.matches,
        "{name}: visual regression — {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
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
    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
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

    compare_golden("adapts_to_background", &pixels, TEST_WIDTH, TEST_HEIGHT);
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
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

    let readback =
        lumina::backend::readback::TextureReadback::new(ctx.device(), TEST_WIDTH, TEST_HEIGHT);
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

    // =========================================================================
    // Pixel assertions: vibrant text should be visible on BOTH stripe types,
    // while normal white text vanishes on light stripes and normal black text
    // vanishes on dark stripes.
    //
    // Stripe width = 400/8 = 50px. Even stripes (0,2,4,6) are light (0.9),
    // odd stripes (1,3,5,7) are dark (0.15).
    // =========================================================================

    // Count text pixels (non-background) in the vibrant row (y=75..95)
    // across one light stripe and one dark stripe.
    let vibrant_y = 75..95;
    let light_stripe_x = 10..40; // stripe 0 (light, lum ~0.9)
    let dark_stripe_x = 60..90; // stripe 1 (dark, lum ~0.15)

    let count_text_pixels = |y_range: std::ops::Range<u32>,
                             x_range: std::ops::Range<u32>,
                             bg_is_light: bool|
     -> usize {
        let mut count = 0;
        for y in y_range {
            for x in x_range.clone() {
                if let Some(px) = pixel_at(&pixels, x, y, TEST_WIDTH) {
                    let lum = pixel_luminance(px);
                    if bg_is_light && lum < 0.7 {
                        count += 1; // dark text on light bg
                    } else if !bg_is_light && lum > 0.3 {
                        count += 1; // light text on dark bg
                    }
                }
            }
        }
        count
    };

    let vibrant_on_light = count_text_pixels(vibrant_y.clone(), light_stripe_x.clone(), true);
    let vibrant_on_dark = count_text_pixels(vibrant_y, dark_stripe_x.clone(), false);

    assert!(
        vibrant_on_light > 10,
        "Vibrant text should be visible on light stripes, found {} text pixels",
        vibrant_on_light
    );
    assert!(
        vibrant_on_dark > 10,
        "Vibrant text should be visible on dark stripes, found {} text pixels",
        vibrant_on_dark
    );

    compare_golden("vibrant_vs_normal", &pixels, TEST_WIDTH, TEST_HEIGHT);
}

// =============================================================================
// Test: Single stripe boundary alignment
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_alignment() {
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

    let texture = ctx.device().create_texture(&wgpu::TextureDescriptor {
        label: Some("Alignment Test"),
        size: wgpu::Extent3d {
            width,
            height,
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
            label: Some("Alignment Encoder"),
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

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), width, height);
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

    // =========================================================================
    // Pixel assertions: verify vibrant text color matches the backdrop side.
    //
    // Background: light (lum ~0.9) for x < 200, dark (lum ~0.1) for x >= 200.
    // Vibrant text: secondary (dark) on light bg, primary (light) on dark bg.
    //
    // We scan a horizontal band through the text row (y=45..55) and check that
    // non-background pixels on each side have the expected luminance. This
    // catches horizontal shifts in backdrop sampling — the exact bug that
    // backdrop_scale double-compensation caused.
    // =========================================================================

    // Collect text-pixel luminances on each side of the boundary.
    // "Text pixel" = any pixel that differs from its background stripe.
    let text_y_range = 45..55;
    let left_x_range = 40..160; // well inside the light half
    let right_x_range = 240..360; // well inside the dark half

    let mut left_text_lums = Vec::new();
    let mut right_text_lums = Vec::new();

    for y in text_y_range {
        for x in left_x_range.clone() {
            if let Some(px) = pixel_at(&pixels, x, y, width) {
                let lum = pixel_luminance(px);
                // Light background is ~0.9; anything notably darker is text
                if lum < 0.7 {
                    left_text_lums.push(lum);
                }
            }
        }
        for x in right_x_range.clone() {
            if let Some(px) = pixel_at(&pixels, x, y, width) {
                let lum = pixel_luminance(px);
                // Dark background is ~0.1; anything notably brighter is text
                if lum > 0.3 {
                    right_text_lums.push(lum);
                }
            }
        }
    }

    // We expect to find text pixels on both sides (the "A"s span the full width)
    assert!(
        left_text_lums.len() > 20,
        "Expected text pixels on the light side, found {}",
        left_text_lums.len()
    );
    assert!(
        right_text_lums.len() > 20,
        "Expected text pixels on the dark side, found {}",
        right_text_lums.len()
    );

    // On the light background, text should be dark (secondary). Alpha blending
    // with the light bg means edge pixels are brighter, so avg won't be pure black.
    let left_avg: f32 = left_text_lums.iter().sum::<f32>() / left_text_lums.len() as f32;
    assert!(
        left_avg < 0.5,
        "Text on light bg should be dark (secondary), avg luminance = {left_avg:.3}"
    );

    // On the dark background, text should be light (primary). Alpha blending
    // with the dark bg means edge pixels are dimmer.
    let right_avg: f32 = right_text_lums.iter().sum::<f32>() / right_text_lums.len() as f32;
    assert!(
        right_avg > 0.5,
        "Text on dark bg should be light (primary), avg luminance = {right_avg:.3}"
    );

    // The two sides should have clearly different luminance — a shifted backdrop
    // would make both sides similar or inverted.
    let contrast = right_avg - left_avg;
    assert!(
        contrast > 0.15,
        "Vibrant text should show clear contrast between sides, got {contrast:.3} \
         (left={left_avg:.3}, right={right_avg:.3})"
    );

    println!(
        "Alignment verified: left={left_avg:.3}, right={right_avg:.3}, contrast={contrast:.3}"
    );

    compare_golden("alignment", &pixels, width, height);
}
