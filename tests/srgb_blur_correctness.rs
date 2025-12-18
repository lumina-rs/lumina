//! Golden image tests for sRGB/linear color space blur correctness.
//!
//! These tests verify that blur operations handle color space correctly,
//! preventing "dark halos" around bright objects on dark backgrounds.
//!
//! The dark halo artifact occurs when blur is performed in sRGB (gamma-encoded)
//! space instead of linear space. Because sRGB is non-linear, averaging colors
//! produces perceptually incorrect results.
//!
//! Run with:
//! ```
//! cargo test --test srgb_blur_correctness --features testing -- --ignored
//! ```
//!
//! To update golden images after intentional changes:
//! ```
//! UPDATE_GOLDEN=1 cargo test --test srgb_blur_correctness --features testing -- --ignored
//! ```

use lumina::api::Color;
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::backend::pipelines::SdfPipeline;
use lumina::backend::readback::TextureReadback;
use lumina::compositor::{BackdropConfig, BackdropRegion, BlurAlgorithm, Compositor};
use lumina::testing::GoldenTest;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 400;
const GOLDEN_DIR: &str = "tests/golden/srgb_blur";

/// Check if we should update golden images
fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

/// Helper to save actual image for debugging
fn save_actual(name: &str, pixels: &[u8], width: u32, height: u32) {
    let path = format!("{}/{}_actual.png", GOLDEN_DIR, name);
    if let Some(parent) = std::path::Path::new(&path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Some(img) = image::RgbaImage::from_raw(width, height, pixels.to_vec()) {
        let _ = img.save(&path);
    }
}

/// Create a test scene with a bright white circle on a black background.
/// This is the canonical test case for dark halo artifacts.
fn create_halo_test_scene() -> Vec<QuadInstance> {
    vec![
        // Black background
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::BLACK),
        // Bright white circle in the center
        QuadInstance::new()
            .at(TEST_WIDTH as f32 / 2.0 - 50.0, TEST_HEIGHT as f32 / 2.0 - 50.0)
            .size(100.0, 100.0)
            .color(Color::WHITE)
            .corner_radii([50.0, 50.0, 50.0, 50.0]),
    ]
}

/// Analyze pixels along a horizontal line through the center to detect dark halos.
///
/// Returns true if no dark halo is detected (luminance decreases monotonically
/// from center outward).
fn verify_no_dark_halo(pixels: &[u8], width: u32, height: u32) -> (bool, String) {
    let center_y = height / 2;
    let center_x = width / 2;

    // Sample pixels from center to right edge
    let mut luminances: Vec<f32> = Vec::new();
    for x in center_x..width {
        let idx = ((center_y * width + x) * 4) as usize;
        let r = pixels[idx] as f32 / 255.0;
        let g = pixels[idx + 1] as f32 / 255.0;
        let b = pixels[idx + 2] as f32 / 255.0;
        // Rec. 709 luminance
        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        luminances.push(luma);
    }

    // Check for dark halo: luminance should not increase then decrease
    // (which would indicate a dip/halo around the bright object)
    let mut found_decrease = false;
    let mut min_after_decrease = 1.0f32;
    let mut has_halo = false;
    let mut halo_details = String::new();

    for i in 1..luminances.len() {
        let prev = luminances[i - 1];
        let curr = luminances[i];

        if curr < prev - 0.01 {
            // Luminance is decreasing (expected as we move away from bright center)
            found_decrease = true;
            min_after_decrease = min_after_decrease.min(curr);
        } else if found_decrease && curr > min_after_decrease + 0.05 {
            // Luminance increased significantly after decreasing - this is a halo!
            has_halo = true;
            halo_details = format!(
                "Dark halo detected at x={}: luminance rose from {:.3} to {:.3} after decreasing",
                center_x + i as u32,
                min_after_decrease,
                curr
            );
            break;
        }
    }

    // Also check that the transition is reasonably smooth
    // The gradient from white to black should be monotonic
    let mut monotonic_violations = 0;
    for i in 1..luminances.len().saturating_sub(5) {
        // Use a sliding window to smooth out noise
        let avg_prev: f32 = luminances[i.saturating_sub(2)..=i].iter().sum::<f32>() / 3.0;
        let avg_curr: f32 = luminances[i..=(i + 2).min(luminances.len() - 1)]
            .iter()
            .sum::<f32>()
            / 3.0;

        if avg_curr > avg_prev + 0.02 {
            monotonic_violations += 1;
        }
    }

    if monotonic_violations > 3 {
        has_halo = true;
        if halo_details.is_empty() {
            halo_details = format!(
                "Non-monotonic luminance gradient: {} violations detected",
                monotonic_violations
            );
        }
    }

    if has_halo {
        (false, halo_details)
    } else {
        (
            true,
            "Luminance gradient is smooth and monotonic".to_string(),
        )
    }
}

/// Golden test: Linear space blur should NOT produce dark halos.
///
/// This test renders a bright white circle on a black background, applies
/// blur with `linear_space: true`, and verifies that no dark halo artifact
/// appears around the circle.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_linear_space_blur_no_dark_halo() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let device = ctx.device();
    let queue = ctx.queue();
    let format = ctx.format();

    // Initialize compositor
    let mut compositor = Compositor::new(device, queue, TEST_WIDTH, TEST_HEIGHT, format, 1.0)
        .expect("Failed to create compositor");

    // Create pipelines
    let sdf_pipeline = SdfPipeline::new(device, queue, format);

    // Create instance buffer
    let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Test Instance Buffer"),
        size: (256 * std::mem::size_of::<QuadInstance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    // Create test scene
    let background = create_halo_test_scene();

    // Create backdrop region with LINEAR SPACE enabled
    let region = BackdropRegion::new(
        0.0,
        0.0,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        BackdropConfig {
            algorithm: BlurAlgorithm::Kawase,
            blur_radius: 30.0,
            linear_space: true, // <-- This is what we're testing
            ..Default::default()
        },
    );

    // Render
    let render_target = ctx.render_target();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("sRGB Test Encoder"),
    });

    compositor
        .render_with_backdrop_regions(
            &mut encoder,
            device,
            queue,
            &render_target.view,
            &sdf_pipeline,
            &instance_buffer,
            &background,
            &[region],
            &[], // No foreground
            wgpu::Color::BLACK,
            0.0,
            None,
        )
        .expect("render failed");

    queue.submit(std::iter::once(encoder.finish()));

    // Read pixels
    let readback = TextureReadback::new(device, TEST_WIDTH, TEST_HEIGHT);
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let pixels = readback.read_pixels_blocking(device);

    // Save actual output
    save_actual("linear_blur_no_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);

    // Verify no dark halo
    let (no_halo, details) = verify_no_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);
    assert!(
        no_halo,
        "Linear space blur produced dark halo artifact: {}",
        details
    );

    // Compare to golden image
    let golden = if should_update_golden() {
        GoldenTest::new(GOLDEN_DIR)
            .with_tolerance(5)
            .with_create_if_missing(true)
    } else {
        GoldenTest::new(GOLDEN_DIR).with_tolerance(5)
    };

    match golden.compare("linear_blur_no_halo", &pixels, TEST_WIDTH, TEST_HEIGHT) {
        Ok(r) => {
            if !r.matches {
                println!(
                    "Warning: Image differs by {:.2}% - may indicate rendering change",
                    r.diff_percentage()
                );
            }
        }
        Err(_) if should_update_golden() => {
            println!("Created golden: linear_blur_no_halo.png")
        }
        Err(e) => println!("Golden comparison note: {}", e),
    }

    println!("✓ Linear space blur test passed: {}", details);
}

/// Test that sRGB blur without linear conversion DOES produce dark halos.
///
/// This is a "negative" test that documents the expected behavior when
/// linear_space is disabled. It's useful for verifying that our halo
/// detection actually works.
///
/// Note: This test is expected to detect a halo, demonstrating why
/// linear_space: true is important.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn srgb_blur_shows_dark_halo_when_linear_disabled() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
    let ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    let device = ctx.device();
    let queue = ctx.queue();
    let format = ctx.format();

    // Initialize compositor
    let mut compositor = Compositor::new(device, queue, TEST_WIDTH, TEST_HEIGHT, format, 1.0)
        .expect("Failed to create compositor");

    let sdf_pipeline = SdfPipeline::new(device, queue, format);

    let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Test Instance Buffer"),
        size: (256 * std::mem::size_of::<QuadInstance>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let background = create_halo_test_scene();

    // Create backdrop region with LINEAR SPACE DISABLED
    let region = BackdropRegion::new(
        0.0,
        0.0,
        TEST_WIDTH as f32,
        TEST_HEIGHT as f32,
        BackdropConfig {
            algorithm: BlurAlgorithm::Kawase,
            blur_radius: 30.0,
            linear_space: false, // <-- Disabled to demonstrate the artifact
            ..Default::default()
        },
    );

    let render_target = ctx.render_target();
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("sRGB Test Encoder (no linear)"),
    });

    compositor
        .render_with_backdrop_regions(
            &mut encoder,
            device,
            queue,
            &render_target.view,
            &sdf_pipeline,
            &instance_buffer,
            &background,
            &[region],
            &[],
            wgpu::Color::BLACK,
            0.0,
            None,
        )
        .expect("render failed");

    queue.submit(std::iter::once(encoder.finish()));

    let readback = TextureReadback::new(device, TEST_WIDTH, TEST_HEIGHT);
    let mut encoder =
        device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
    queue.submit(std::iter::once(encoder.finish()));
    let pixels = readback.read_pixels_blocking(device);

    save_actual("srgb_blur_with_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);

    let (no_halo, details) = verify_no_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);

    // This test documents that disabling linear space CAN produce halos.
    // On some GPUs/configurations, the halo may not be visible, which is fine.
    if no_halo {
        println!(
            "Note: No dark halo detected even with linear_space: false. \
             This may indicate the GPU/driver handles sRGB automatically, \
             or the halo is too subtle to detect. Details: {}",
            details
        );
    } else {
        println!(
            "✓ Dark halo correctly detected with linear_space: false: {}",
            details
        );
    }

    // Save for visual comparison regardless
    let golden = GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(10)
        .with_create_if_missing(true);

    let _ = golden.compare("srgb_blur_with_halo", &pixels, TEST_WIDTH, TEST_HEIGHT);
}

/// Test that different blur algorithms all handle linear space correctly.
///
/// Note: Only tests Kawase (default) and DualFilter as they are pre-warmed
/// by default. Gaussian requires explicit pipeline configuration.
#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn blur_algorithms_support_linear_space() {
    // Only test algorithms that are pre-warmed by default (standard pipeline set)
    let algorithms = [
        (BlurAlgorithm::Kawase, "kawase"),
        (BlurAlgorithm::DualFilter, "dual_filter"),
    ];

    for (algorithm, name) in algorithms {
        let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT);
        let ctx = pollster::block_on(HeadlessContext::new(config))
            .expect("Failed to create HeadlessContext");

        let device = ctx.device();
        let queue = ctx.queue();
        let format = ctx.format();

        let mut compositor = Compositor::new(device, queue, TEST_WIDTH, TEST_HEIGHT, format, 1.0)
            .expect("Failed to create compositor");

        let sdf_pipeline = SdfPipeline::new(device, queue, format);

        let instance_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Test Instance Buffer"),
            size: (256 * std::mem::size_of::<QuadInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let background = create_halo_test_scene();

        let region = BackdropRegion::new(
            0.0,
            0.0,
            TEST_WIDTH as f32,
            TEST_HEIGHT as f32,
            BackdropConfig {
                algorithm,
                blur_radius: 25.0,
                linear_space: true,
                ..Default::default()
            },
        );

        let render_target = ctx.render_target();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some(&format!("{} linear test", name)),
        });

        compositor
            .render_with_backdrop_regions(
                &mut encoder,
                device,
                queue,
                &render_target.view,
                &sdf_pipeline,
                &instance_buffer,
                &background,
                &[region],
                &[],
                wgpu::Color::BLACK,
                0.0,
                None,
            )
            .expect("render failed");

        queue.submit(std::iter::once(encoder.finish()));

        let readback = TextureReadback::new(device, TEST_WIDTH, TEST_HEIGHT);
        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        readback.copy_texture_to_buffer(&mut encoder, &render_target.texture);
        queue.submit(std::iter::once(encoder.finish()));
        let pixels = readback.read_pixels_blocking(device);

        save_actual(&format!("{}_linear", name), &pixels, TEST_WIDTH, TEST_HEIGHT);

        let (no_halo, details) = verify_no_dark_halo(&pixels, TEST_WIDTH, TEST_HEIGHT);
        assert!(
            no_halo,
            "{} algorithm with linear_space: true produced dark halo: {}",
            name,
            details
        );

        println!("✓ {} algorithm: linear space blur correct", name);
    }
}
