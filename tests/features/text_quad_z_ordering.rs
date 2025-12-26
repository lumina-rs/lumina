//! Tests for text-quad z-index interleaving.
//!
//! These tests verify that text and quads respect z-index ordering relative
//! to each other. Text should be able to render below quads (occluded) or
//! above quads based on their respective z-index values.
//!
//! Bug context: Previously, text was always rendered in a separate pass after
//! all quads, ignoring z-index values. This caused issues like modal scrims
//! (high z-index quads) occluding ALL text regardless of z-index.

use lumina::api::{Color, View};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::GoldenTest;
use lumina::TextOverflow;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;
const GOLDEN_DIR: &str = "tests/golden/text_quad_z";

fn should_update_golden() -> bool {
    std::env::var("UPDATE_GOLDEN").is_ok()
}

fn create_golden_test() -> GoldenTest {
    GoldenTest::new(GOLDEN_DIR)
        .with_tolerance(2)
        .with_create_if_missing(should_update_golden())
}

fn dummy_view_id() -> lumina::ViewId {
    View::new().id()
}

// Colors for testing
const BG_COLOR: wgpu::Color = wgpu::Color {
    r: 0.1,
    g: 0.1,
    b: 0.15,
    a: 1.0,
};
const SCRIM_COLOR: Color = Color::new(0.0, 0.0, 0.0, 0.7);
const CARD_COLOR: Color = Color::new(0.2, 0.2, 0.25, 1.0);

// =============================================================================
// Golden Tests - Text-Quad Z-Index Interleaving
// =============================================================================

/// Test that text with LOW z-index is OCCLUDED by a quad with HIGH z-index.
///
/// Scenario: Main UI text at z=0, scrim quad at z=500
/// Expected: Text should be hidden behind the semi-transparent scrim
///
/// This is the core bug case - previously all text rendered on top regardless
/// of z-index, so this test would show the text fully visible.
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_occluded_by_quad() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Text at z=0 (should be behind scrim)
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "This text should be dimmed".to_string(),
        x: 50.0,
        y: 130.0,
        z_index: 0.0, // LOW z-index
        width: 300.0,
        height: 40.0,
        font_size: 24.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
    }];

    // Scrim quad at z=500 (should occlude the text)
    let quads = vec![
        // Background card so we can see the text area
        QuadInstance::new()
            .at(30.0, 110.0)
            .size(340.0, 80.0)
            .color(CARD_COLOR),
        // Scrim overlay with HIGH z-index
        QuadInstance::new()
            .at(0.0, 0.0)
            .z(500.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(SCRIM_COLOR),
    ];

    ctx.compositor_mut().queue_positioned_text(&text);
    ctx.render(&quads, BG_COLOR);

    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("text_occluded_by_quad", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: Text dimmed/occluded by semi-transparent scrim\n\
         If text is fully bright, z-ordering is broken.",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test that text with HIGH z-index renders ABOVE a quad with LOW z-index.
///
/// Scenario: Scrim quad at z=0, modal text at z=1000
/// Expected: Text should be fully visible on top of the scrim
///
/// This verifies that high-z text can "punch through" to render on top.
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_above_quad() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Text at z=1000 (should be above scrim)
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "Modal Title".to_string(),
        x: 120.0,
        y: 130.0,
        z_index: 1000.0, // HIGH z-index
        width: 200.0,
        height: 40.0,
        font_size: 28.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
    }];

    // Scrim quad at z=0 (should be behind the text)
    let quads = vec![
        // Scrim with LOW z-index
        QuadInstance::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(SCRIM_COLOR),
        // Modal card background at z=999 (text at z=1000 should be on top)
        QuadInstance::new()
            .at(100.0, 100.0)
            .z(999.0)
            .size(200.0, 100.0)
            .color(Color::new(0.25, 0.25, 0.3, 1.0))
            .corner_radius(12.0),
    ];

    ctx.compositor_mut().queue_positioned_text(&text);
    ctx.render(&quads, BG_COLOR);

    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("text_above_quad", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: Text fully visible above the modal card",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test the full modal scenario with interleaved z-ordering.
///
/// Scenario:
/// - Main UI text at z=0 (should be dimmed by scrim)
/// - Scrim quad at z=500
/// - Modal card at z=999
/// - Modal text at z=1000 (should be fully visible)
///
/// This is the real-world modal dialog case that motivated this fix.
#[test]
#[ignore = "requires GPU backend"]
fn golden_modal_text_layering() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Two text items at different z-levels
    let text = vec![
        // Main UI text - should be dimmed by scrim
        PositionedText {
            view_id: dummy_view_id(),
            text: "Main UI (dimmed)".to_string(),
            x: 30.0,
            y: 40.0,
            z_index: 0.0,
            width: 200.0,
            height: 30.0,
            font_size: 20.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
        // Modal title - should be fully visible above scrim
        PositionedText {
            view_id: dummy_view_id(),
            text: "Delete Item?".to_string(),
            x: 130.0,
            y: 110.0,
            z_index: 1000.0,
            width: 160.0,
            height: 35.0,
            font_size: 24.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
        // Modal body text
        PositionedText {
            view_id: dummy_view_id(),
            text: "This cannot be undone.".to_string(),
            x: 115.0,
            y: 150.0,
            z_index: 1000.0,
            width: 180.0,
            height: 25.0,
            font_size: 16.0,
            line_height: 1.2,
            color: [0.8, 0.8, 0.8, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
    ];

    // Quads: main UI card, scrim, modal card
    let quads = vec![
        // Main UI card at z=0
        QuadInstance::new()
            .at(20.0, 30.0)
            .z(0.0)
            .size(150.0, 50.0)
            .color(CARD_COLOR)
            .corner_radius(8.0),
        // Scrim at z=500
        QuadInstance::new()
            .at(0.0, 0.0)
            .z(500.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(SCRIM_COLOR),
        // Modal card at z=999
        QuadInstance::new()
            .at(100.0, 90.0)
            .z(999.0)
            .size(200.0, 120.0)
            .color(Color::new(0.22, 0.22, 0.28, 1.0))
            .corner_radius(16.0),
        // Modal button at z=1001
        QuadInstance::new()
            .at(140.0, 180.0)
            .z(1001.0)
            .size(120.0, 36.0)
            .color(Color::new(0.8, 0.2, 0.2, 1.0))
            .corner_radius(6.0),
    ];

    ctx.compositor_mut().queue_positioned_text(&text);
    ctx.render(&quads, BG_COLOR);

    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("modal_text_layering", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: 'Main UI' dimmed, 'Delete Item?' and body text fully visible",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test text exactly at the same z-index as a quad.
///
/// When z-indices are equal, text should render on top of the quad
/// (text wins ties, since it's typically meant to label the quad).
#[test]
#[ignore = "requires GPU backend"]
fn golden_text_same_z_as_quad() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Text at z=100
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "Button Label".to_string(),
        x: 135.0,
        y: 135.0,
        z_index: 100.0, // Same as button quad
        width: 130.0,
        height: 30.0,
        font_size: 18.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0],
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: None,
    }];

    // Button quad at z=100
    let quads = vec![QuadInstance::new()
        .at(120.0, 120.0)
        .z(100.0)
        .size(160.0, 60.0)
        .color(Color::new(0.2, 0.5, 0.8, 1.0))
        .corner_radius(8.0)];

    ctx.compositor_mut().queue_positioned_text(&text);
    ctx.render(&quads, BG_COLOR);

    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("text_same_z_as_quad", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: Text visible on top of button (text wins z-index ties)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test multiple text items interleaved with multiple quads at various z-levels.
///
/// This is a stress test for the z-sorting algorithm with many elements.
#[test]
#[ignore = "requires GPU backend"]
fn golden_complex_z_interleaving() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx = pollster::block_on(HeadlessContext::new(config))
        .expect("Failed to create HeadlessContext");

    // Text at various z-levels
    let text = vec![
        // z=10 - should be behind green quad (z=50) and red quad (z=200)
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 1".to_string(),
            x: 50.0,
            y: 50.0,
            z_index: 10.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
        // z=100 - should be above green quad (z=50), below red quad (z=200)
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 2".to_string(),
            x: 150.0,
            y: 120.0,
            z_index: 100.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [1.0, 1.0, 0.0, 1.0], // Yellow
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
        // z=300 - should be above everything
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 3".to_string(),
            x: 250.0,
            y: 200.0,
            z_index: 300.0,
            width: 100.0,
            height: 30.0,
            font_size: 18.0,
            line_height: 1.2,
            color: [0.0, 1.0, 1.0, 1.0], // Cyan
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
        },
    ];

    // Quads at various z-levels
    let quads = vec![
        // Green quad at z=50
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(200.0, 100.0)
            .color(Color::new(0.0, 0.6, 0.0, 0.9)),
        // Red quad at z=200
        QuadInstance::new()
            .at(100.0, 80.0)
            .z(200.0)
            .size(200.0, 100.0)
            .color(Color::new(0.6, 0.0, 0.0, 0.9)),
        // Blue quad at z=250
        QuadInstance::new()
            .at(180.0, 150.0)
            .z(250.0)
            .size(200.0, 100.0)
            .color(Color::new(0.0, 0.0, 0.6, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(&text);
    ctx.render(&quads, BG_COLOR);

    let pixels = ctx.read_pixels();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test();
    let result = golden
        .compare("complex_z_interleaving", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected proper z-ordering:\n\
         - 'Layer 1' (z=10) behind green (z=50)\n\
         - 'Layer 2' (z=100) above green, below red (z=200)\n\
         - 'Layer 3' (z=300) above everything",
        result.differing_pixels,
        result.diff_percentage()
    );
}
