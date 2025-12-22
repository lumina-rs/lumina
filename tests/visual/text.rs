//! Golden image tests for text rendering.
//!
//! These tests verify text rendering including:
//! - Drop shadows (hard and blurred)
//! - Outlines
//! - Transforms
//! - Scalable SDF text
//!
//! Note: Some tests require the `text-sdf` feature.

use lumina::backend::headless::HeadlessTextRenderer;
use lumina::testing::{ComparisonResult, GoldenTest};
use lumina::text::TextStyle;

/// Test configuration
const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 150;
const GOLDEN_DIR: &str = "tests/golden/styled_text";

/// Check if we should update golden images
fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

/// Save a golden image or compare against existing one
fn compare_or_update(
    name: &str,
    pixels: &[u8],
    width: u32,
    height: u32,
) -> Result<ComparisonResult, String> {
    let golden = if should_update_golden() {
        GoldenTest::new(GOLDEN_DIR)
            .with_tolerance(2)
            .with_create_if_missing(true)
    } else {
        GoldenTest::new(GOLDEN_DIR).with_tolerance(2)
    };

    golden.compare(name, pixels, width, height).map_err(|e| {
        format!(
            "{}\nHint: Run with UPDATE_GOLDEN=1 to create initial golden images",
            e
        )
    })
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

// =============================================================================
// Drop Shadow Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_drop_shadow_hard() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    // Clear to light gray background
    renderer.clear([0.9, 0.9, 0.9, 1.0]);

    // Render text with hard drop shadow
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0]) // White text
        .shadow([0.0, 0.0, 0.0, 0.7], [4.0, 4.0]); // Black shadow, offset right/down

    renderer.render_styled_text("Drop Shadow", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("drop_shadow_hard", &pixels, width, height);

    let result = compare_or_update("drop_shadow_hard", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Drop shadow (hard) mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: drop_shadow_hard.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_drop_shadow_blur() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.9, 0.9, 0.9, 1.0]);

    // Render text with blurred drop shadow
    let style = TextStyle::new()
        .fill([0.2, 0.2, 0.3, 1.0]) // Dark text
        .shadow_blur([0.0, 0.0, 0.0, 0.5], [3.0, 3.0], 4.0); // Soft shadow

    renderer.render_styled_text("Soft Shadow", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("drop_shadow_blur", &pixels, width, height);

    let result = compare_or_update("drop_shadow_blur", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Drop shadow (blur) mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: drop_shadow_blur.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_drop_shadow_colored() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.1, 0.1, 0.15, 1.0]); // Dark background

    // Render text with colored shadow (glow effect)
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0]) // White text
        .shadow_blur([0.4, 0.6, 1.0, 0.8], [2.0, 2.0], 6.0); // Blue glow

    renderer.render_styled_text("Neon Glow", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("drop_shadow_colored", &pixels, width, height);

    let result = compare_or_update("drop_shadow_colored", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Drop shadow (colored) mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: drop_shadow_colored.png"),
        Err(e) => panic!("{e}"),
    }
}

// =============================================================================
// Outline Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_outline_thin() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.3, 0.3, 0.35, 1.0]); // Medium gray background

    // Render text with thin outline
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0]) // White fill
        .outline([0.0, 0.0, 0.0, 1.0], 1.0); // Black outline, 1px

    renderer.render_styled_text("Thin Outline", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_thin", &pixels, width, height);

    let result = compare_or_update("outline_thin", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Outline (thin) mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: outline_thin.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_outline_thick() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.95, 0.95, 0.95, 1.0]); // Light background

    // Render text with thick outline
    let style = TextStyle::new()
        .fill([0.2, 0.4, 0.8, 1.0]) // Blue fill
        .outline([0.1, 0.1, 0.15, 1.0], 3.0); // Dark outline, 3px

    renderer.render_styled_text("Thick Outline", 36.0, [40.0, 70.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_thick", &pixels, width, height);

    let result = compare_or_update("outline_thick", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Outline (thick) mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: outline_thick.png"),
        Err(e) => panic!("{e}"),
    }
}

// =============================================================================
// Combined Effect Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_shadow_and_outline() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.5, 0.5, 0.55, 1.0]); // Medium gray

    // Render text with both shadow and outline
    let style = TextStyle::new()
        .fill([1.0, 0.9, 0.3, 1.0]) // Yellow fill
        .outline([0.1, 0.1, 0.1, 1.0], 2.0) // Dark outline
        .shadow_blur([0.0, 0.0, 0.0, 0.6], [4.0, 4.0], 4.0); // Soft shadow

    renderer.render_styled_text("Both Effects", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("shadow_and_outline", &pixels, width, height);

    let result = compare_or_update("shadow_and_outline", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Shadow + Outline mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: shadow_and_outline.png"),
        Err(e) => panic!("{e}"),
    }
}
