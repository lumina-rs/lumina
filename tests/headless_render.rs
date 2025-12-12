//! Headless rendering tests for CI/CD golden image comparison.
//!
//! These tests require a GPU backend (hardware or software).
//! Run with `cargo test --ignored` to execute GPU tests.

use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::math::calculate_gaussian_weights;

/// Helper to save pixels as PNG for visual inspection
fn save_png(path: &str, pixels: &[u8], width: u32, height: u32) {
    if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
        let _ = img.save(path);
    }
}

/// Test that blur weights are computed correctly
#[test]
fn blur_weights_conservation_of_energy() {
    // Conservation of energy: weights should sum to 1.0
    for sigma in [0.5, 1.0, 2.0, 5.0, 10.0, 20.0] {
        let weights = calculate_gaussian_weights(sigma);
        let sum: f32 = weights.iter().sum();

        assert!(
            (sum - 1.0).abs() < 0.001,
            "Blur weights for sigma={} sum to {}, expected ~1.0",
            sigma,
            sum
        );
    }
}

/// Test that HeadlessContext can be created with software backend
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn headless_context_creation() {
    let config = HeadlessConfig::new(100, 100).force_software(true);

    let ctx = pollster::block_on(HeadlessContext::new(config));
    assert!(ctx.is_ok(), "Failed to create HeadlessContext: {:?}", ctx.err());

    let ctx = ctx.unwrap();
    assert_eq!(ctx.dimensions(), (100, 100));
}

/// Test rendering a simple colored quad
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn render_simple_quad() {
    let config = HeadlessConfig::new(200, 200).force_software(true);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Create a simple red quad
    let instances = vec![QuadInstance {
        position: [50.0, 50.0],
        size: [100.0, 100.0],
        color: [1.0, 0.0, 0.0, 1.0], // Red
        radii: [0.0; 4],
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0, 1.0, 1.0, 0.0],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels();

    // Check that we got the expected number of pixels
    assert_eq!(pixels.len(), 200 * 200 * 4);

    // Check center pixel is red (approximately)
    let center_x = 100;
    let center_y = 100;
    let idx = (center_y * 200 + center_x) * 4;
    assert!(pixels[idx] > 200, "Red channel should be high");
    assert!(pixels[idx + 1] < 50, "Green channel should be low");
    assert!(pixels[idx + 2] < 50, "Blue channel should be low");
}

/// Test rendering a rounded rectangle
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_image_rounded_rect() {
    let config = HeadlessConfig::new(400, 300).force_software(true);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Blue rounded rectangle
    let instances = vec![QuadInstance {
        position: [50.0, 50.0],
        size: [300.0, 200.0],
        color: [0.2, 0.4, 0.8, 1.0], // Blue
        radii: [16.0, 16.0, 16.0, 16.0],
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0, 1.0, 1.0, 0.0],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels();

    // Basic sanity check - center should be blue
    let center_x = 200;
    let center_y = 150;
    let idx = (center_y * 400 + center_x) * 4;

    // Check blue channel is dominant
    assert!(
        pixels[idx + 2] > pixels[idx] && pixels[idx + 2] > pixels[idx + 1],
        "Center should be blue-ish"
    );

    // Save for visual inspection (optional)
    save_png("tests/golden/rounded_rect_actual.png", &pixels, 400, 300);
}

/// Test rendering a quad with shadow
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_image_shadow() {
    let config = HeadlessConfig::new(400, 300).force_software(true);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // White card with shadow
    let instances = vec![QuadInstance {
        position: [80.0, 60.0],
        size: [240.0, 180.0],
        color: [1.0, 1.0, 1.0, 1.0], // White
        radii: [8.0, 8.0, 8.0, 8.0],
        border_width: 0.0,
        border_color: [0.0; 4],
        shadow_softness: 20.0,
        shadow_color: [0.0, 0.0, 0.0, 0.5],
        shadow_offset: [8.0, 8.0],
        transform_style: [0.0; 4],
        texture_params: [0.0, 1.0, 1.0, 0.0],
    }];

    ctx.render(&instances, wgpu::Color { r: 0.95, g: 0.95, b: 0.95, a: 1.0 });
    let pixels = ctx.read_pixels();

    // Check that we got pixels
    assert_eq!(pixels.len(), 400 * 300 * 4);

    // Save for visual inspection
    save_png("tests/golden/shadow_actual.png", &pixels, 400, 300);
}

/// Test rendering a quad with border
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_image_border() {
    let config = HeadlessConfig::new(400, 300).force_software(true);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Light box with dark border
    let instances = vec![QuadInstance {
        position: [50.0, 50.0],
        size: [300.0, 200.0],
        color: [0.9, 0.9, 0.9, 1.0], // Light gray
        radii: [12.0, 12.0, 12.0, 12.0],
        border_width: 3.0,
        border_color: [0.2, 0.2, 0.2, 1.0], // Dark gray
        shadow_softness: 0.0,
        shadow_color: [0.0; 4],
        shadow_offset: [0.0; 2],
        transform_style: [0.0; 4],
        texture_params: [0.0, 1.0, 1.0, 0.0],
    }];

    ctx.render(&instances, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels();

    assert_eq!(pixels.len(), 400 * 300 * 4);

    // Save for visual inspection
    save_png("tests/golden/border_actual.png", &pixels, 400, 300);
}

/// Test rendering multiple overlapping quads
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn render_multiple_quads() {
    let config = HeadlessConfig::new(400, 300).force_software(true);
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Three overlapping colored rectangles
    let instances = vec![
        QuadInstance {
            position: [50.0, 50.0],
            size: [150.0, 150.0],
            color: [1.0, 0.0, 0.0, 0.8], // Red, semi-transparent
            radii: [0.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0, 1.0, 1.0, 0.0],
        },
        QuadInstance {
            position: [100.0, 75.0],
            size: [150.0, 150.0],
            color: [0.0, 1.0, 0.0, 0.8], // Green, semi-transparent
            radii: [0.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0, 1.0, 1.0, 0.0],
        },
        QuadInstance {
            position: [150.0, 100.0],
            size: [150.0, 150.0],
            color: [0.0, 0.0, 1.0, 0.8], // Blue, semi-transparent
            radii: [0.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0, 1.0, 1.0, 0.0],
        },
    ];

    ctx.render(&instances, wgpu::Color::WHITE);
    let pixels = ctx.read_pixels();

    assert_eq!(pixels.len(), 400 * 300 * 4);

    // Save for visual inspection
    save_png("tests/golden/multiple_quads_actual.png", &pixels, 400, 300);
}

/// Placeholder for glass effect test (requires compositor)
#[test]
#[ignore = "requires compositor integration - Phase 5.1"]
fn golden_image_glass_effect() {
    // TODO: Implement when compositor is integrated with headless context
    // This will test the blur and glass compositing pipeline
}
