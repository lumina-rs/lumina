//! Tests for text-quad z-index interleaving.
//!
//! These tests verify that text and quads respect z-index ordering relative
//! to each other. Text should be able to render below quads (occluded) or
//! above quads based on their respective z-index values.
//!
//! Bug context: Previously, text was always rendered in a separate pass after
//! all quads, ignoring z-index values. This caused issues like modal scrims
//! (high z-index quads) occluding ALL text regardless of z-index.

use lumina::TextOverflow;
use lumina::api::{Color, View};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::GoldenTest;

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 300;
const GOLDEN_SUBDIR: &str = "text_quad_z";

fn create_golden_test(ctx: &HeadlessContext) -> GoldenTest {
    GoldenTest::from_env("tests/golden")
        .with_subdir(GOLDEN_SUBDIR)
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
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
const SCRIM_COLOR: Color = Color::rgba(0, 0, 0, 179);
const CARD_COLOR: Color = Color::rgb(51, 51, 64);

// =============================================================================
// Golden Tests - Text-Quad Z-Index Interleaving
// =============================================================================

/// ISOLATION TEST: Just 3 text items, no quads - do all render?
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_only_no_quads() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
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
            color: [1.0, 1.0, 1.0, 1.0], // white
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&[], BG_COLOR).expect("frame renders"); // NO QUADS

    let pixels = ctx.read_pixels().unwrap();

    // Count pixels of each color
    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1): {} pixels", white);
    eprintln!("Yellow (Layer 2): {} pixels", yellow);
    eprintln!("Cyan (Layer 3): {} pixels", cyan);

    assert!(white > 50, "Layer 1 (white) not visible: {} pixels", white);
    assert!(
        yellow > 50,
        "Layer 2 (yellow) not visible: {} pixels",
        yellow
    );
    assert!(cyan > 50, "Layer 3 (cyan) not visible: {} pixels", cyan);
}

/// ISOLATION TEST: 3 text items + 1 quad - do all texts still render?
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_with_one_quad() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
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
            color: [1.0, 1.0, 1.0, 1.0], // white
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    // ONE quad at z=50 (between Layer 1 z=10 and Layer 2 z=100)
    let quads = vec![
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(100.0, 80.0)
            .color(Color::srgba(0.0, 0.6, 0.0, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();

    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1): {} pixels", white);
    eprintln!("Yellow (Layer 2): {} pixels", yellow);
    eprintln!("Cyan (Layer 3): {} pixels", cyan);

    // Layer 1 covered by quad (z=50 > z=10) - expected
    // Layer 2 and 3 should be fully visible
    assert!(
        yellow > 50,
        "Layer 2 (yellow) not visible: {} pixels",
        yellow
    );
    assert!(cyan > 50, "Layer 3 (cyan) not visible: {} pixels", cyan);
}

/// ISOLATION TEST: 3 text items + 3 quads (full scenario)
#[test]
#[ignore = "requires GPU backend"]
fn isolation_text_with_three_quads() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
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
            color: [1.0, 1.0, 1.0, 1.0], // white
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [1.0, 1.0, 0.0, 1.0], // yellow
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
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
            color: [0.0, 1.0, 1.0, 1.0], // cyan
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None,
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    // 3 quads at z=50, z=200, z=250
    let quads = vec![
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.6, 0.0, 0.9)),
        QuadInstance::new()
            .at(100.0, 80.0)
            .z(200.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.6, 0.0, 0.0, 0.9)),
        QuadInstance::new()
            .at(180.0, 150.0)
            .z(250.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.0, 0.6, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();

    let white = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        .count();
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    eprintln!("White (Layer 1 z=10): {} pixels", white);
    eprintln!("Yellow (Layer 2 z=100): {} pixels", yellow);
    eprintln!("Cyan (Layer 3 z=300): {} pixels", cyan);

    // Layer 1 (z=10): covered by green (z=50)
    // Layer 2 (z=100): above green (z=50), covered by red (z=200)
    // Layer 3 (z=300): above all quads, should be visible!
    assert!(
        cyan > 50,
        "Layer 3 (cyan, z=300) should be visible above all quads! Got {} pixels",
        cyan
    );
}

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
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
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

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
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
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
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
            .color(Color::srgba(0.25, 0.25, 0.3, 1.0))
            .corner_radius(12.0),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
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
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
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
            .color(Color::srgba(0.22, 0.22, 0.28, 1.0))
            .corner_radius(16.0),
        // Modal button at z=1001
        QuadInstance::new()
            .at(140.0, 180.0)
            .z(1001.0)
            .size(120.0, 36.0)
            .color(Color::srgba(0.8, 0.2, 0.2, 1.0))
            .corner_radius(6.0),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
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
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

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
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }];

    // Button quad at z=100
    let quads = vec![
        QuadInstance::new()
            .at(120.0, 120.0)
            .z(100.0)
            .size(160.0, 60.0)
            .color(Color::srgba(0.2, 0.5, 0.8, 1.0))
            .corner_radius(8.0),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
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
/// This test positions text items OUTSIDE the bounds of occluding quads to
/// verify z-ordering without spatial overlap interference:
/// - Layer 1 (z=10): Inside green quad bounds → should be occluded by green (z=50)
/// - Layer 2 (z=100): OUTSIDE red quad bounds → should be visible (above green z=50)
/// - Layer 3 (z=300): Above all quads → should be visible
#[test]
#[ignore = "requires GPU backend"]
fn golden_complex_z_interleaving() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Text at various z-levels
    // Positions are carefully chosen to test z-ordering without spatial overlap issues
    let text = vec![
        // z=10 - inside green quad (30,30)-(230,130), should be occluded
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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        // z=100 - positioned at (20, 200) which is OUTSIDE all quads
        // Should be visible since no quad covers this position
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 2".to_string(),
            x: 20.0,
            y: 200.0,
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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        // z=300 - above everything, positioned in blue quad area to test z
        PositionedText {
            view_id: dummy_view_id(),
            text: "Layer 3".to_string(),
            x: 250.0,
            y: 180.0,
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
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    // Quads at various z-levels
    let quads = vec![
        // Green quad at z=50, bounds (30,30)-(230,130)
        QuadInstance::new()
            .at(30.0, 30.0)
            .z(50.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.6, 0.0, 0.9)),
        // Red quad at z=200, bounds (100,80)-(300,180)
        QuadInstance::new()
            .at(100.0, 80.0)
            .z(200.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.6, 0.0, 0.0, 0.9)),
        // Blue quad at z=250, bounds (180,150)-(380,250)
        QuadInstance::new()
            .at(180.0, 150.0)
            .z(250.0)
            .size(200.0, 100.0)
            .color(Color::srgba(0.0, 0.0, 0.6, 0.9)),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    // Verify Layer 2 and Layer 3 are visible
    let yellow = pixels
        .chunks(4)
        .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 100)
        .count();
    let cyan = pixels
        .chunks(4)
        .filter(|p| p[0] < 100 && p[1] > 200 && p[2] > 200)
        .count();

    // Both should be visible
    assert!(
        yellow > 50,
        "Layer 2 (yellow) at (20,200) should be visible! Got {} pixels",
        yellow
    );
    assert!(
        cyan > 50,
        "Layer 3 (cyan) at (250,180) should be visible! Got {} pixels",
        cyan
    );

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("complex_z_interleaving", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected proper z-ordering:\n\
         - 'Layer 1' (z=10) at (50,50): occluded by green quad (z=50)\n\
         - 'Layer 2' (z=100) at (20,200): visible (not under any quad)\n\
         - 'Layer 3' (z=300) at (250,180): visible above blue quad (z=250)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

// =============================================================================
// Vibrant Text Z-Interleaving Tests
// =============================================================================

/// Test that vibrant text respects z-index ordering with quads.
///
/// Scenario: Vibrant text at z=50 should render between quads at z=10 and z=100.
/// The vibrant text samples backdrop from content at z < 50 only.
///
/// This verifies the fix for vibrant text always rendering last.
#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_text_interleaved_with_quads() {
    use lumina::VibrantTextConfig;

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_vibrant_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Vibrant text at z=50 - should render between the two quads
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "Vibrant Menu".to_string(),
        x: 100.0,
        y: 120.0,
        z_index: 50.0, // Between z=10 and z=100
        width: 200.0,
        height: 40.0,
        font_size: 24.0,
        line_height: 1.2,
        color: [1.0, 1.0, 1.0, 1.0], // Base color (vibrant overrides)
        overflow: TextOverflow::Clip,
        clip_bounds: None,
        shadow: None,
        outline: None,
        vibrant: Some(VibrantTextConfig::default()),
        font_family: None,
        font_weight: None,
        font_style: None,
        font_features: None,
        letter_spacing: 0.0,
        render_layer: Default::default(),
        text_scale: 1.0,
        scroll_container_key: None,
        filter_layer: None,
        isolated_layer: None,
        screen_layer: None,
        view_key: None,
        edit_info: None,
        scalable: false,
    }];

    let quads = vec![
        // Background quad at z=10 - vibrant text should sample this
        QuadInstance::new()
            .at(50.0, 50.0)
            .z(10.0)
            .size(300.0, 200.0)
            .color(Color::srgba(0.8, 0.2, 0.2, 1.0)), // Red background
        // Overlay quad at z=100 - should render on top of vibrant text
        QuadInstance::new()
            .at(150.0, 100.0)
            .z(100.0)
            .size(100.0, 100.0)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.5)), // Semi-transparent scrim
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("vibrant_text_interleaved", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: Vibrant text rendered at z=50, between red bg (z=10) and scrim (z=100)\n\
         Part of text should be occluded by the scrim overlay.",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test vibrant text behind a modal scrim (previously broken case).
///
/// Scenario:
/// - Vibrant menu text at z=10 (should be dimmed by scrim)
/// - Scrim quad at z=500
/// - Modal at z=900, modal title at z=1000 (should be bright)
///
/// This tests the real-world case where vibrant text in the main UI
/// should be occluded by a modal scrim.
#[test]
#[ignore = "requires GPU backend"]
fn golden_vibrant_text_modal_layering() {
    use lumina::VibrantTextConfig;

    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_vibrant_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
        // Main UI vibrant text at z=10 - should be occluded by scrim
        PositionedText {
            view_id: dummy_view_id(),
            text: "Main Menu".to_string(),
            x: 20.0,
            y: 50.0,
            z_index: 10.0,
            width: 150.0,
            height: 40.0,
            font_size: 20.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: Some(VibrantTextConfig::default()),
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
        // Modal title at z=1000 - should be fully visible
        PositionedText {
            view_id: dummy_view_id(),
            text: "Confirm Action".to_string(),
            x: 120.0,
            y: 110.0,
            z_index: 1000.0,
            width: 180.0,
            height: 40.0,
            font_size: 22.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: None,
            vibrant: None, // Regular text for modal title
            font_family: None,
            font_weight: None,
            font_style: None,
            font_features: None,
            letter_spacing: 0.0,
            render_layer: Default::default(),
            text_scale: 1.0,
            scroll_container_key: None,
            filter_layer: None,
            isolated_layer: None,
            screen_layer: None,
            view_key: None,
            edit_info: None,
            scalable: false,
        },
    ];

    let quads = vec![
        // Background gradient for vibrant text sampling
        QuadInstance::new()
            .at(0.0, 0.0)
            .z(0.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::srgba(0.1, 0.2, 0.4, 1.0)),
        // Scrim at z=500
        QuadInstance::new()
            .at(0.0, 0.0)
            .z(500.0)
            .size(TEST_WIDTH as f32, TEST_HEIGHT as f32)
            .color(Color::srgba(0.0, 0.0, 0.0, 0.7)),
        // Modal card at z=900
        QuadInstance::new()
            .at(100.0, 80.0)
            .z(900.0)
            .size(200.0, 140.0)
            .color(Color::srgba(0.2, 0.2, 0.25, 1.0))
            .corner_radius(16.0),
    ];

    ctx.compositor_mut().queue_positioned_text(text);
    ctx.render(&quads, BG_COLOR).expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("vibrant_text_modal_layering", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)\n\
         Expected: 'Main Menu' (z=10) dimmed by scrim, 'Confirm Action' (z=1000) fully visible.\n\
         If 'Main Menu' is bright or on top of scrim, vibrant text z-ordering is broken.",
        result.differing_pixels,
        result.diff_percentage()
    );
}
