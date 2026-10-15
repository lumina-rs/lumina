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
//! The vibrant pipeline is not prewarmed here: it is created on first use,
//! and these renders are also the check that first use works.

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::compositor::{Compositor, RenderRequest};
use lumina::{Quad, VibrantTextConfig};

use lumina::testing::GoldenTest;

use crate::common::{pixel_at, pixel_luminance};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;
const GOLDEN_SUBDIR: &str = "vibrant_text";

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

    let mut compositor = Compositor::builder()
        .size(TEST_WIDTH, TEST_HEIGHT)
        .scale(1.0)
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
            RenderRequest::new(&mut encoder, &view, &background, wgpu::Color::BLACK, 0.0),
        )
        .expect("render failed");

    // Copy texture to readback buffer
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

    // Read back pixels
    let pixels = readback
        .read_pixels_blocking(ctx.device())
        .expect("readback failed");

    compare_golden(
        &ctx,
        "adapts_to_background",
        &pixels,
        TEST_WIDTH,
        TEST_HEIGHT,
    );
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
            RenderRequest::new(&mut encoder, &view, &background, wgpu::Color::BLACK, 0.0),
        )
        .expect("render failed");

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

    compare_golden(&ctx, "vibrant_vs_normal", &pixels, TEST_WIDTH, TEST_HEIGHT);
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
            RenderRequest::new(&mut encoder, &view, &background, wgpu::Color::BLACK, 0.0),
        )
        .expect("render failed");

    let readback = lumina::backend::readback::TextureReadback::new(ctx.device(), width, height)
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

    compare_golden(&ctx, "alignment", &pixels, width, height);
}

/// The View-level API end to end: a label straddling a dark/light boundary
/// must come out light over the dark half and dark over the light half.
/// This is the feature's whole value, pinned through `text_vibrant_auto`
/// rather than a hand-built `PositionedText`.
#[test]
#[ignore = "requires GPU backend"]
fn golden_view_api_text_straddles_boundary() {
    use lumina::Space;
    use lumina::api::{Style, View};
    use lumina::layout::{InteractionContext, ViewTree};
    use lumina::testing::CompositorTestHarness;

    const W: u32 = 240;
    const H: u32 = 80;
    let root = View::new()
        .style(
            Style::new()
                .width(W as f32)
                .height(H as f32)
                .row()
                .gap(Space::Px(0.0)),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(120.0)
                    .height(H as f32)
                    .background(Color::srgb(0.08, 0.08, 0.12)),
            ),
        )
        .child(
            View::new().style(
                Style::new()
                    .width(120.0)
                    .height(H as f32)
                    .background(Color::srgb(0.92, 0.92, 0.88)),
            ),
        )
        .child(
            View::new()
                .style(
                    Style::new()
                        .absolute()
                        .left(40.0)
                        .top(24.0)
                        .width(160.0)
                        .height(32.0),
                )
                .text("ADAPTIVE")
                .font_size(26.0)
                .text_vibrant_auto(),
        );
    let mut tree = ViewTree::new(root).expect("tree");
    tree.compute_layout(W as f32, H as f32).expect("layout");
    let state = InteractionContext::new();
    let scene = tree.generate_clipped_scene(&state, 0.0);

    let mut harness =
        pollster::block_on(CompositorTestHarness::new_with_text(W, H)).expect("harness");
    harness
        .compositor_mut()
        .queue_positioned_text(scene.text.to_vec());
    let pixels = harness
        .render_clipped_groups(&scene.quad_groups, wgpu::Color::BLACK)
        .expect("render");

    // Behavioral check before the pixel comparison: glyph pixels on the dark
    // half are light, glyph pixels on the light half are dark (the default
    // secondary color, 0.1 linear, encodes to 89 in sRGB).
    let luma = |x: usize, y: usize| -> u32 {
        let o = (y * W as usize + x) * 4;
        (pixels[o] as u32 + pixels[o + 1] as u32 + pixels[o + 2] as u32) / 3
    };
    let (mut light_on_dark, mut dark_on_light) = (0, 0);
    for y in 24..56 {
        for x in 40..200 {
            let l = luma(x, y);
            if x < 120 && l > 180 {
                light_on_dark += 1;
            }
            if x >= 120 && l < 128 {
                dark_on_light += 1;
            }
        }
    }
    assert!(
        light_on_dark > 40 && dark_on_light > 40,
        "vibrant text must adapt across the boundary: {light_on_dark} light pixels over the \
         dark half, {dark_on_light} dark pixels over the light half"
    );

    let result = harness
        .compare_golden("vibrant_text/view_api_straddles_boundary", &pixels)
        .expect("compare");
    assert!(result.matches, "golden mismatch: {result:?}");
}
