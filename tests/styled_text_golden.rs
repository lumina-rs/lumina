//! Golden image tests for styled text rendering.
//!
//! These tests verify that text rendering with drop shadows, outlines,
//! and transforms produces consistent visual output.
//!
//! Run with:
//! ```
//! cargo test --test styled_text_golden --ignored
//! ```
//!
//! To update golden images after intentional changes:
//! ```
//! UPDATE_GOLDEN=1 cargo test --test styled_text_golden --ignored
//! ```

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
        // If golden doesn't exist and we're not updating, provide helpful message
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

    // Always save actual for debugging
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
            "Colored shadow mismatch: {:.2}% pixels differ",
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

    renderer.clear([0.95, 0.95, 0.95, 1.0]);

    // Thin outline
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0]) // White fill
        .outline([0.0, 0.0, 0.0, 1.0], 1.0); // Black 1px outline

    renderer.render_styled_text("Thin Outline", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_thin", &pixels, width, height);

    let result = compare_or_update("outline_thin", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Thin outline mismatch: {:.2}% pixels differ",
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

    renderer.clear([0.95, 0.95, 0.95, 1.0]);

    // Thick outline (stroke effect)
    let style = TextStyle::new()
        .fill([0.2, 0.2, 0.3, 1.0]) // Dark fill
        .outline([1.0, 0.8, 0.2, 1.0], 3.0); // Gold 3px outline

    renderer.render_styled_text("BOLD", 48.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_thick", &pixels, width, height);

    let result = compare_or_update("outline_thick", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Thick outline mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: outline_thick.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_outline_only() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([1.0, 1.0, 1.0, 1.0]); // White background

    // Outline only (transparent fill)
    let style = TextStyle::new()
        .fill([0.0, 0.0, 0.0, 0.0]) // Transparent fill
        .outline([0.2, 0.4, 0.8, 1.0], 2.0); // Blue outline only

    renderer.render_styled_text("Hollow Text", 36.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_only", &pixels, width, height);

    let result = compare_or_update("outline_only", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Outline only mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: outline_only.png"),
        Err(e) => panic!("{e}"),
    }
}

// =============================================================================
// Transform Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_italic() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.95, 0.95, 0.95, 1.0]);

    // Italic transform
    let style = TextStyle::new()
        .fill([0.2, 0.2, 0.3, 1.0])
        .italic(-0.2); // Standard italic skew

    renderer.render_styled_text("Italic Style", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("italic", &pixels, width, height);

    let result = compare_or_update("italic", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Italic mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: italic.png"),
        Err(e) => panic!("{e}"),
    }
}

// =============================================================================
// Combined Effects Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_outline_and_shadow() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.85, 0.85, 0.9, 1.0]);

    // Combined outline and shadow
    let style = TextStyle::new()
        .fill([1.0, 1.0, 1.0, 1.0]) // White fill
        .outline([0.1, 0.1, 0.3, 1.0], 2.0) // Dark blue outline
        .shadow([0.0, 0.0, 0.0, 0.5], [3.0, 3.0]); // Drop shadow

    renderer.render_styled_text("Combined", 36.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("outline_and_shadow", &pixels, width, height);

    let result = compare_or_update("outline_and_shadow", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Outline + shadow mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: outline_and_shadow.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_italic_with_outline() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.1, 0.1, 0.15, 1.0]); // Dark background

    // Italic with outline
    let style = TextStyle::new()
        .fill([0.9, 0.9, 1.0, 1.0]) // Light text
        .outline([0.3, 0.5, 0.8, 1.0], 1.5) // Blue outline
        .italic(-0.15);

    renderer.render_styled_text("Styled Italic", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("italic_with_outline", &pixels, width, height);

    let result = compare_or_update("italic_with_outline", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Italic + outline mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: italic_with_outline.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_full_styled() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.2, 0.15, 0.25, 1.0]); // Purple-ish dark background

    // Full styled text: outline + shadow + italic
    let style = TextStyle::new()
        .fill([1.0, 0.9, 0.7, 1.0]) // Warm white
        .outline([0.8, 0.4, 0.2, 1.0], 2.0) // Orange outline
        .shadow_blur([0.0, 0.0, 0.0, 0.6], [4.0, 4.0], 3.0) // Soft shadow
        .italic(-0.1);

    renderer.render_styled_text("Full Style", 40.0, [50.0, 55.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("full_styled", &pixels, width, height);

    let result = compare_or_update("full_styled", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Full styled text mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: full_styled.png"),
        Err(e) => panic!("{e}"),
    }
}

// =============================================================================
// Regression Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_plain_baseline() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, TEST_HEIGHT))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([1.0, 1.0, 1.0, 1.0]); // White background

    // Plain text (no effects) - baseline for comparison
    let style = TextStyle::new().fill([0.0, 0.0, 0.0, 1.0]); // Black text

    renderer.render_styled_text("Plain Text", 32.0, [50.0, 60.0], style);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("plain_baseline", &pixels, width, height);

    let result = compare_or_update("plain_baseline", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Plain text mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: plain_baseline.png"),
        Err(e) => panic!("{e}"),
    }
}

#[test]
#[ignore = "requires GPU backend - run with --ignored"]
fn golden_text_multiline() {
    let mut renderer = pollster::block_on(HeadlessTextRenderer::new(TEST_WIDTH, 200))
        .expect("Failed to create HeadlessTextRenderer");

    renderer.clear([0.95, 0.95, 0.95, 1.0]);

    // Multiple lines with different styles
    let style1 = TextStyle::new()
        .fill([0.2, 0.4, 0.8, 1.0])
        .outline([1.0, 1.0, 1.0, 1.0], 1.0);

    let style2 = TextStyle::new()
        .fill([0.8, 0.2, 0.3, 1.0])
        .shadow([0.0, 0.0, 0.0, 0.4], [2.0, 2.0]);

    renderer.render_styled_text("Line One", 24.0, [50.0, 40.0], style1);
    renderer.render_styled_text("Line Two", 24.0, [50.0, 80.0], style2);

    let pixels = renderer.read_pixels();
    let (width, height) = renderer.dimensions();

    save_actual("multiline", &pixels, width, height);

    let result = compare_or_update("multiline", &pixels, width, height);
    match result {
        Ok(r) => assert!(
            r.matches,
            "Multiline text mismatch: {:.2}% pixels differ",
            r.diff_percentage()
        ),
        Err(_) if should_update_golden() => println!("Created golden: multiline.png"),
        Err(e) => panic!("{e}"),
    }
}
