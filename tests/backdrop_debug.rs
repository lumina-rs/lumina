//! Debug test for backdrop rendering issues.
//!
//! This test renders a simple scene with backdrop blur regions and saves
//! the output as images for visual inspection. Run with:
//!
//!   cargo test --features testing backdrop_debug -- --nocapture
//!
//! To update golden images:
//!   UPDATE_GOLDEN=1 cargo test --features testing backdrop_debug -- --nocapture

use lumina::backend::buffers::QuadInstance;
use lumina::compositor::{BackdropConfig, BackdropRegion};
use lumina::testing::CompositorTestHarness;
use lumina::Color;

/// Helper to create a simple test background with colored rectangles.
fn create_test_background(width: f32, height: f32) -> Vec<QuadInstance> {
    let mut quads = Vec::new();

    // Full-screen gradient background (red on left, blue on right)
    let strip_width = width / 10.0;
    for i in 0..10 {
        let t = i as f32 / 9.0;
        let r = 1.0 - t;
        let b = t;
        quads.push(
            QuadInstance::new()
                .at(i as f32 * strip_width, 0.0)
                .size(strip_width + 1.0, height)
                .color(Color::from_rgba(r, 0.2, b, 1.0)),
        );
    }

    // Bright yellow rectangle in center (to see blur clearly)
    quads.push(
        QuadInstance::new()
            .at(width * 0.3, height * 0.3)
            .size(width * 0.4, height * 0.4)
            .color(Color::from_rgba(1.0, 1.0, 0.0, 1.0))
            .corner_radii([20.0, 20.0, 20.0, 20.0]),
    );

    // Green circle in top-left
    quads.push(
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(100.0, 100.0)
            .color(Color::from_rgba(0.0, 1.0, 0.0, 1.0))
            .corner_radii([50.0, 50.0, 50.0, 50.0]),
    );

    // Magenta circle in bottom-right
    quads.push(
        QuadInstance::new()
            .at(width - 150.0, height - 150.0)
            .size(100.0, 100.0)
            .color(Color::from_rgba(1.0, 0.0, 1.0, 1.0))
            .corner_radii([50.0, 50.0, 50.0, 50.0]),
    );

    quads
}

/// Creates a simple semi-transparent foreground panel.
fn create_foreground_panel(x: f32, y: f32, w: f32, h: f32) -> Vec<QuadInstance> {
    vec![
        QuadInstance::new()
            .at(x, y)
            .size(w, h)
            .color(Color::from_rgba(1.0, 1.0, 1.0, 0.2))
            .corner_radii([16.0, 16.0, 16.0, 16.0])
            .border(1.0, Color::from_rgba(1.0, 1.0, 1.0, 0.5)),
    ]
}

#[test]
#[ignore] // Run with --ignored flag
fn backdrop_single_region() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    let background = create_test_background(800.0, 600.0);

    // Single backdrop region in the center
    let regions = vec![
        BackdropRegion::new(200.0, 150.0, 400.0, 300.0, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
    ];

    let foreground = create_foreground_panel(200.0, 150.0, 400.0, 300.0);

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    // Save output for inspection
    harness
        .save_png("tests/golden/backdrop_debug/single_region.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved single_region.png - inspect for visual bugs");
}

#[test]
#[ignore]
fn backdrop_four_regions() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    let background = create_test_background(800.0, 600.0);

    // Four backdrop regions in quadrants (like materials_comparison)
    let margin = 10.0;
    let half_w = (800.0 - margin * 3.0) / 2.0;
    let half_h = (600.0 - margin * 3.0) / 2.0;

    let regions = vec![
        // Top-left
        BackdropRegion::new(margin, margin, half_w, half_h, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
        // Top-right
        BackdropRegion::new(margin * 2.0 + half_w, margin, half_w, half_h, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
        // Bottom-left
        BackdropRegion::new(margin, margin * 2.0 + half_h, half_w, half_h, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
        // Bottom-right
        BackdropRegion::new(margin * 2.0 + half_w, margin * 2.0 + half_h, half_w, half_h, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
    ];

    let mut foreground = Vec::new();
    foreground.extend(create_foreground_panel(margin, margin, half_w, half_h));
    foreground.extend(create_foreground_panel(margin * 2.0 + half_w, margin, half_w, half_h));
    foreground.extend(create_foreground_panel(margin, margin * 2.0 + half_h, half_w, half_h));
    foreground.extend(create_foreground_panel(margin * 2.0 + half_w, margin * 2.0 + half_h, half_w, half_h));

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    // Save output for inspection
    harness
        .save_png("tests/golden/backdrop_debug/four_regions.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved four_regions.png - inspect for visual bugs");
}

#[test]
#[ignore]
fn backdrop_no_foreground() {
    // Test with NO foreground panels - just the blur
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    let background = create_test_background(800.0, 600.0);

    let regions = vec![
        BackdropRegion::new(200.0, 150.0, 400.0, 300.0, BackdropConfig::frosted_glass())
            .with_corner_radius(16.0),
    ];

    // NO foreground - just render blur directly to output
    let foreground: Vec<QuadInstance> = vec![];

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/no_foreground.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved no_foreground.png - shows blur without foreground overlay");
}

#[test]
#[ignore]
fn backdrop_no_blur() {
    // Test with blur_radius = 0 to see if positioning is correct without blur
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    let background = create_test_background(800.0, 600.0);

    // Region with NO blur - should just show background pass-through
    let regions = vec![
        BackdropRegion::new(
            200.0, 150.0, 400.0, 300.0,
            BackdropConfig {
                blur_radius: 0.0,
                vibrancy: 0.0,
                ..BackdropConfig::default()
            }
        ).with_corner_radius(16.0),
    ];

    let foreground = create_foreground_panel(200.0, 150.0, 400.0, 300.0);

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/no_blur.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved no_blur.png - region without blur (should show sharp background)");
}

#[test]
#[ignore]
fn backdrop_dump_uniforms() {
    // Test that dumps uniform values for inspection
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    let background = create_test_background(800.0, 600.0);

    // Single region to inspect uniform values
    let region = BackdropRegion::new(100.0, 100.0, 200.0, 150.0, BackdropConfig::frosted_glass())
        .with_corner_radius(12.0);

    println!("\n=== BACKDROP REGION DEBUG ===");
    println!("Region bounds: {:?}", region.bounds());
    println!("Region corner_radii: {:?}", region.corner_radii);
    println!("Region config: blur_radius={}, vibrancy={}",
             region.config.blur_radius, region.config.vibrancy);

    let regions = vec![region];
    let foreground = create_foreground_panel(100.0, 100.0, 200.0, 150.0);

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/uniform_test.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved uniform_test.png");
    println!("=============================\n");
}

/// Test that ALL four corners are rounded correctly.
/// This is the specific bug: some corners appear square when they should be rounded.
#[test]
#[ignore]
fn backdrop_corner_radii_all_rounded() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 400))
        .expect("Failed to create test harness");

    // High-contrast background: bright magenta so we can clearly see corner rounding
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 400.0)
            .color(Color::from_rgba(1.0, 0.0, 1.0, 1.0)),
    ];

    // Single centered region with ALL corners rounded at 24px
    let regions = vec![
        BackdropRegion::new(50.0, 50.0, 300.0, 300.0, BackdropConfig::frosted_glass())
            .with_corner_radius(24.0),
    ];

    // No foreground - just the blur so we can see corners clearly
    let foreground: Vec<QuadInstance> = vec![];

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/corner_radii_all.png", &pixels)
        .expect("Failed to save test image");

    // Check corner pixels - they should NOT be magenta (should be blurred/tinted)
    // If a corner is square, the pixel at the corner will be the clear color (black)
    // instead of part of the blurred region

    // Corner positions (inside the region bounds, at the corner radius distance)
    // For a 300x300 region at (50,50) with 24px radius:
    // - Top-left corner check: around (50+12, 50+12) = (62, 62)
    // - Top-right corner check: around (350-12, 50+12) = (338, 62)
    // - Bottom-left corner check: around (50+12, 350-12) = (62, 338)
    // - Bottom-right corner check: around (350-12, 350-12) = (338, 338)

    // Just outside the rounded corner (should be black/clear color):
    // - Top-left outside: (52, 52)
    // - Top-right outside: (346, 52)
    // - Bottom-left outside: (52, 346)
    // - Bottom-right outside: (346, 346)

    let get_pixel = |x: u32, y: u32| -> (u8, u8, u8, u8) {
        let idx = ((y * 400 + x) * 4) as usize;
        (pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3])
    };

    println!("\n=== CORNER RADII DEBUG ===");

    // Check just outside each corner (should be black/clear)
    let corners_outside = [
        ("Top-left outside", 52, 52),
        ("Top-right outside", 346, 52),
        ("Bottom-left outside", 52, 346),
        ("Bottom-right outside", 346, 346),
    ];

    for (name, x, y) in corners_outside {
        let pixel = get_pixel(x, y);
        let is_dark = pixel.0 < 30 && pixel.1 < 30 && pixel.2 < 30;
        println!("{}: {:?} - {}", name, pixel, if is_dark { "OK (dark)" } else { "FAIL (not dark)" });
    }

    // Check inside each corner (should NOT be black - should be blurred content)
    let corners_inside = [
        ("Top-left inside", 74, 74),
        ("Top-right inside", 324, 74),
        ("Bottom-left inside", 74, 324),
        ("Bottom-right inside", 324, 324),
    ];

    for (name, x, y) in corners_inside {
        let pixel = get_pixel(x, y);
        let is_dark = pixel.0 < 30 && pixel.1 < 30 && pixel.2 < 30;
        println!("{}: {:?} - {}", name, pixel, if is_dark { "FAIL (dark - corner not rounded?)" } else { "OK (has content)" });
    }

    println!("===========================\n");
    println!("Saved corner_radii_all.png - inspect visually for corner rounding");
}

/// Test with multiple regions to reproduce the material_gallery bug
#[test]
#[ignore]
fn backdrop_nine_regions_like_gallery() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(800, 600))
        .expect("Failed to create test harness");

    // High-contrast checkerboard background so ALL regions are clearly visible
    let mut background = Vec::new();
    let checker_size = 40.0;
    for row in 0..15 {
        for col in 0..20 {
            let is_light = (row + col) % 2 == 0;
            let color = if is_light {
                Color::from_rgba(1.0, 0.8, 0.0, 1.0) // Bright yellow
            } else {
                Color::from_rgba(0.0, 0.2, 0.6, 1.0) // Deep blue
            };
            background.push(
                QuadInstance::new()
                    .at(col as f32 * checker_size, row as f32 * checker_size)
                    .size(checker_size, checker_size)
                    .color(color),
            );
        }
    }

    // 9 regions in a 3x3 grid (like material_gallery's first 9 blur materials)
    let card_w = 200.0;
    let card_h = 140.0;
    let spacing = 24.0;
    let margin_x = 60.0;
    let margin_y = 60.0;

    let mut regions = Vec::new();
    for row in 0..3 {
        for col in 0..3 {
            let x = margin_x + col as f32 * (card_w + spacing);
            let y = margin_y + row as f32 * (card_h + spacing);

            regions.push(
                BackdropRegion::new(x, y, card_w, card_h, BackdropConfig::frosted_glass())
                    .with_corner_radius(16.0),
            );
        }
    }

    // No foreground overlays - just the blur regions
    let foreground: Vec<QuadInstance> = vec![];

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/nine_regions.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved nine_regions.png - inspect all 9 cards for corner rounding");
    println!("Each card should have ALL 4 corners rounded at 16px");
}

/// Exact replica of material_gallery's Neon Cyan card (row 2, column 1).
/// This is a blur material with gradient overlay.
#[test]
#[ignore]
fn material_gallery_neon_cyan_replica() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create test harness");

    // Animated background similar to material_gallery
    let mut background = Vec::new();

    // Gradient strips (simplified version of material_gallery's background)
    for i in 0..8 {
        let t = i as f32 / 7.0;
        let (r, g, b) = hsl_to_rgb(200.0 + t * 60.0, 0.6, 0.3 + t * 0.2);
        background.push(
            QuadInstance::new()
                .at(0.0, i as f32 * 37.5)
                .size(400.0, 38.0)
                .color(Color::from_rgba(r, g, b, 1.0)),
        );
    }

    // Card dimensions from material_gallery
    const CARD_WIDTH: f32 = 200.0;
    const CARD_HEIGHT: f32 = 140.0;
    let card_x = 100.0; // Centered
    let card_y = 80.0;
    let corner = 16.0;

    // Neon Cyan backdrop config (exact replica from material_gallery)
    let config = BackdropConfig {
        blur_radius: 16.0,
        vibrancy: 1.0,
        brightness: -0.3,
        tint: Color::new(0.02, 0.08, 0.12, 0.9),
        ..Default::default()
    };

    let regions = vec![
        BackdropRegion::new(card_x, card_y, CARD_WIDTH, CARD_HEIGHT, config)
            .with_corner_radius(corner),
    ];

    // Foreground overlays (exact replica from create_blur_card_overlays)
    let mut foreground = Vec::new();

    // Shadow
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(Color::new(0.0, 0.0, 0.0, 0.0))
            .corner_radii([corner; 4])
            .shadow(20.0, Color::new(0.0, 0.9, 1.0, 0.4), [0.0, 0.0]),
    );

    // Gradient overlay - TOP half (rounded top corners, square bottom)
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
            .color(Color::new(0.0, 0.9, 1.0, 0.2))
            .corner_radii([corner, corner, 0.0, 0.0]),
    );

    // Gradient overlay - BOTTOM half (square top corners, rounded bottom)
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y + CARD_HEIGHT * 0.5)
            .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
            .color(Color::new(0.0, 0.4, 0.6, 0.05))
            .corner_radii([0.0, 0.0, corner, corner]),
    );

    // Border
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(Color::new(0.0, 0.0, 0.0, 0.0))
            .corner_radii([corner; 4])
            .border(1.0, Color::new(0.0, 0.9, 1.0, 0.8)),
    );

    // Label background
    foreground.push(
        QuadInstance::new()
            .at(card_x + 8.0, card_y + CARD_HEIGHT - 36.0)
            .size(CARD_WIDTH - 16.0, 28.0)
            .color(Color::new(0.0, 0.0, 0.0, 0.5))
            .corner_radii([6.0; 4]),
    );

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/neon_cyan_replica.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved neon_cyan_replica.png - exact replica of material_gallery Neon Cyan");
    println!("Check: ALL 4 corners of the card should be rounded at 16px");
}

/// Exact replica of material_gallery's Rose Gold card (row 2, column 4).
/// This is a SOLID material (no blur) with gradient overlay.
#[test]
#[ignore]
fn material_gallery_rose_gold_replica() {
    let mut harness = pollster::block_on(CompositorTestHarness::new(400, 300))
        .expect("Failed to create test harness");

    // Background
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::from_rgba(0.1, 0.1, 0.15, 1.0)),
    ];

    const CARD_WIDTH: f32 = 200.0;
    const CARD_HEIGHT: f32 = 140.0;
    let card_x = 100.0;
    let card_y = 80.0;
    let corner = 16.0;

    // Rose Gold is a SOLID material - no backdrop blur
    // Just render the foreground directly
    let regions: Vec<BackdropRegion> = vec![];

    let mut foreground = Vec::new();

    // Shadow
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(Color::new(0.0, 0.0, 0.0, 0.0))
            .corner_radii([corner; 4])
            .shadow(10.0, Color::new(0.4, 0.2, 0.15, 0.3), [0.0, 4.0]),
    );

    // Base fill
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(Color::new(0.88, 0.72, 0.68, 1.0))
            .corner_radii([corner; 4]),
    );

    // Gradient overlay - TOP half
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
            .color(Color::new(0.95, 0.82, 0.78, 1.0))
            .corner_radii([corner, corner, 0.0, 0.0]),
    );

    // Gradient overlay - BOTTOM half
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y + CARD_HEIGHT * 0.5)
            .size(CARD_WIDTH, CARD_HEIGHT * 0.5)
            .color(Color::new(0.78, 0.62, 0.58, 1.0))
            .corner_radii([0.0, 0.0, corner, corner]),
    );

    // Border
    foreground.push(
        QuadInstance::new()
            .at(card_x, card_y)
            .size(CARD_WIDTH, CARD_HEIGHT)
            .color(Color::new(0.0, 0.0, 0.0, 0.0))
            .corner_radii([corner; 4])
            .border(1.0, Color::new(0.6, 0.45, 0.4, 0.4)),
    );

    // Label background
    foreground.push(
        QuadInstance::new()
            .at(card_x + 8.0, card_y + CARD_HEIGHT - 36.0)
            .size(CARD_WIDTH - 16.0, 28.0)
            .color(Color::new(0.0, 0.0, 0.0, 0.5))
            .corner_radii([6.0; 4]),
    );

    let pixels = harness
        .render_with_backdrop(&background, &regions, &foreground, wgpu::Color::BLACK)
        .expect("render failed");

    harness
        .save_png("tests/golden/backdrop_debug/rose_gold_replica.png", &pixels)
        .expect("Failed to save test image");

    println!("Saved rose_gold_replica.png - exact replica of material_gallery Rose Gold");
    println!("This is a SOLID material (no blur) - check corner rendering");
}

/// Helper: Convert HSL to RGB (same as material_gallery)
fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;

    let (r, g, b) = match (h / 60.0) as u32 % 6 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    (r + m, g + m, b + m)
}
