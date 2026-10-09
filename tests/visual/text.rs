//! Golden image tests for styled text rendering.
//!
//! These tests verify text styling effects:
//! - Drop shadows (hard and blurred)
//! - Outlines/strokes
//! - Italic skew
//! - Combined effects

use lumina::api::Color;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::testing::GoldenTest;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;
const GOLDEN_SUBDIR: &str = "styled_text";

fn create_golden_test(ctx: &HeadlessContext) -> GoldenTest {
    GoldenTest::from_env("tests/golden")
        .with_subdir(GOLDEN_SUBDIR)
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
}

// =============================================================================
// Drop Shadow Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_hard_shadow() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with hard drop shadow
    ctx.compositor_mut()
        .text("Hard Shadow")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .shadow([0.0, 0.0, 0.0, 0.8], [4.0, 4.0])
        .queue();

    // Render
    ctx.render(
        &[],
        wgpu::Color {
            r: 0.2,
            g: 0.3,
            b: 0.4,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("hard_shadow", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_blurred_shadow() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with blurred drop shadow
    ctx.compositor_mut()
        .text("Soft Shadow")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .shadow_blur([0.0, 0.0, 0.0, 0.6], [3.0, 3.0], 4.0)
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.2,
            g: 0.3,
            b: 0.4,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("blurred_shadow", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_colored_shadow() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with colored shadow
    ctx.compositor_mut()
        .text("Color Shadow")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .shadow([0.8, 0.2, 0.1, 0.7], [4.0, 4.0])
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.1,
            g: 0.1,
            b: 0.15,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("colored_shadow", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

// =============================================================================
// Outline Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_thin_outline() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with thin outline
    ctx.compositor_mut()
        .text("Thin Outline")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .outline([0.0, 0.0, 0.0, 1.0], 1.0)
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.6,
            g: 0.6,
            b: 0.7,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("thin_outline", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_thick_outline() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with thick outline
    ctx.compositor_mut()
        .text("Bold Outline")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::srgb(1.0, 0.9, 0.0))
        .outline([0.0, 0.0, 0.0, 1.0], 3.0)
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.2,
            g: 0.2,
            b: 0.25,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("thick_outline", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

// =============================================================================
// Combined Effects Tests
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_shadow_and_outline() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue text with both shadow and outline
    ctx.compositor_mut()
        .text("Combined")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .shadow([0.0, 0.0, 0.0, 0.6], [3.0, 3.0])
        .outline([0.2, 0.2, 0.3, 1.0], 2.0)
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.4,
            g: 0.5,
            b: 0.6,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("shadow_and_outline", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_italic() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue italic text
    ctx.compositor_mut()
        .text("Italic Style")
        .at(50.0, 80.0)
        .size(48.0)
        .color(Color::WHITE)
        .italic(-0.2)
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.15,
            g: 0.15,
            b: 0.2,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("italic", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

// =============================================================================
// Mixed Plain and Styled Text
// =============================================================================

#[test]
#[ignore = "requires GPU backend"]
fn golden_text_mixed_styles() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Queue plain text (no style)
    ctx.compositor_mut()
        .text("Plain")
        .at(20.0, 50.0)
        .size(32.0)
        .color(Color::WHITE)
        .queue();

    // Queue styled text (with shadow)
    ctx.compositor_mut()
        .text("Styled")
        .at(20.0, 100.0)
        .size(32.0)
        .color(Color::srgb(1.0, 0.8, 0.2))
        .shadow([0.0, 0.0, 0.0, 0.7], [2.0, 2.0])
        .queue();

    // Queue another plain text
    ctx.compositor_mut()
        .text("More Plain")
        .at(20.0, 150.0)
        .size(32.0)
        .color(Color::srgb(0.8, 0.9, 1.0))
        .queue();

    ctx.render(
        &[],
        wgpu::Color {
            r: 0.2,
            g: 0.25,
            b: 0.3,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("mixed_styles", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
