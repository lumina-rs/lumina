//! Tests for Frame API ergonomic methods.
//!
//! Tests `positioned_text()` and `add_render_data()` methods that allow
//! low-level users to submit quads and text together without ViewTree.

use lumina::TextOverflow;
use lumina::api::{Color, View};
use lumina::backend::buffers::QuadInstance;
use lumina::backend::headless::{HeadlessConfig, HeadlessContext};
use lumina::layout::PositionedText;
use lumina::testing::GoldenTest;
use lumina::{TextOutline, TextShadow};

const TEST_WIDTH: u32 = 400;
const TEST_HEIGHT: u32 = 200;
const GOLDEN_SUBDIR: &str = "frame_api";

fn create_golden_test(ctx: &HeadlessContext) -> GoldenTest {
    GoldenTest::from_env("tests/golden")
        .with_subdir(GOLDEN_SUBDIR)
        .with_tolerance(2)
        .with_adapter(ctx.adapter_info())
}

/// Helper to create a dummy ViewId for testing.
/// In real usage, ViewId comes from View::new().id() or a ViewTree.
fn dummy_view_id() -> lumina::ViewId {
    View::new().id()
}

// =============================================================================
// Unit Tests (no GPU required)
// =============================================================================

/// Test that PositionedText can be created with all required fields.
#[test]
fn positioned_text_construction() {
    let text = PositionedText {
        view_id: dummy_view_id(),
        text: "Hello".to_string(),
        x: 10.0,
        y: 20.0,
        z_index: 0.0,
        width: 100.0,
        height: 30.0,
        font_size: 16.0,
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
    };

    assert_eq!(text.text, "Hello");
    assert_eq!(text.x, 10.0);
    assert_eq!(text.y, 20.0);
    assert_eq!(text.font_size, 16.0);
}

/// Test that PositionedText with_offset creates correct offsets.
#[test]
fn positioned_text_with_offset() {
    let text = PositionedText {
        view_id: dummy_view_id(),
        text: "Test".to_string(),
        x: 100.0,
        y: 50.0,
        z_index: 0.0,
        width: 200.0,
        height: 30.0,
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
    };

    let offset_text = text.with_offset(25.0, 15.0);
    assert_eq!(offset_text.x, 125.0);
    assert_eq!(offset_text.y, 65.0);
    // Other fields unchanged
    assert_eq!(offset_text.text, "Test");
    assert_eq!(offset_text.font_size, 24.0);
}

// =============================================================================
// Golden Tests (require GPU)
// =============================================================================

/// Test rendering positioned text via compositor queue (simulates Frame.positioned_text).
///
/// This verifies the compositor correctly renders text queued directly,
/// which is what Frame.positioned_text() does internally.
#[test]
#[ignore = "requires GPU backend"]
fn golden_positioned_text_only() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Create positioned text (simulates what a user would pass to Frame.positioned_text)
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "Floating Label".to_string(),
        x: 50.0,
        y: 80.0,
        z_index: 0.0,
        width: 300.0,
        height: 50.0,
        font_size: 32.0,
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

    // Queue text (this is what Frame.positioned_text does)
    ctx.compositor_mut().queue_positioned_text(text);

    // Render with no quads (text-only frame)
    ctx.render(
        &[],
        wgpu::Color {
            r: 0.1,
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
        .compare("positioned_text_only", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test rendering quads + positioned text together (simulates Frame.add_render_data).
///
/// This is the primary use case: window decorations with title text,
/// game HUD elements with labels, etc.
#[test]
#[ignore = "requires GPU backend"]
fn golden_quads_with_positioned_text() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Create quads (e.g., window decoration) using QuadInstance directly
    let quads = vec![
        // Titlebar background
        QuadInstance::new()
            .at(20.0, 20.0)
            .size(360.0, 40.0)
            .color(Color::srgb(0.2, 0.3, 0.5))
            .corner_radius(8.0),
        // Window body
        QuadInstance::new()
            .at(20.0, 60.0)
            .size(360.0, 120.0)
            .color(Color::srgb(0.15, 0.15, 0.2)),
    ];

    // Create positioned text (window title)
    let text = vec![PositionedText {
        view_id: dummy_view_id(),
        text: "Window Title".to_string(),
        x: 32.0,
        y: 28.0,
        z_index: 1.0, // Above the quads
        width: 340.0,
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

    // Queue text first (this is what Frame.add_render_data does)
    ctx.compositor_mut().queue_positioned_text(text);

    ctx.render(
        &quads,
        wgpu::Color {
            r: 0.08,
            g: 0.08,
            b: 0.1,
            a: 1.0,
        },
    )
    .expect("frame renders");

    let pixels = ctx.read_pixels().unwrap();
    let (width, height) = ctx.dimensions();

    let golden = create_golden_test(&ctx);
    let result = golden
        .compare("quads_with_positioned_text", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test multiple positioned text items with different z-indices.
///
/// Verifies that z-index ordering works correctly for text-only rendering.
#[test]
#[ignore = "requires GPU backend"]
fn golden_positioned_text_z_ordering() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    // Create multiple text items at different z-indices
    let text = vec![
        // Background label (should be behind)
        PositionedText {
            view_id: dummy_view_id(),
            text: "Background".to_string(),
            x: 80.0,
            y: 90.0,
            z_index: 0.0,
            width: 300.0,
            height: 60.0,
            font_size: 48.0,
            line_height: 1.2,
            color: [0.5, 0.5, 0.5, 0.5],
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
        // Foreground label (should be on top)
        PositionedText {
            view_id: dummy_view_id(),
            text: "Foreground".to_string(),
            x: 100.0,
            y: 100.0,
            z_index: 100.0,
            width: 250.0,
            height: 50.0,
            font_size: 32.0,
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
    ];

    ctx.compositor_mut().queue_positioned_text(text);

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
        .compare("positioned_text_z_ordering", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}

/// Test styled positioned text (shadow, outline).
///
/// Verifies that text styling works correctly with positioned text.
#[test]
#[ignore = "requires GPU backend"]
fn golden_positioned_text_styled() {
    let config = HeadlessConfig::new(TEST_WIDTH, TEST_HEIGHT).with_text();
    let mut ctx =
        pollster::block_on(HeadlessContext::new(config)).expect("Failed to create HeadlessContext");

    let text = vec![
        // Text with drop shadow
        PositionedText {
            view_id: dummy_view_id(),
            text: "Shadowed".to_string(),
            x: 50.0,
            y: 60.0,
            z_index: 0.0,
            width: 300.0,
            height: 50.0,
            font_size: 36.0,
            line_height: 1.2,
            color: [1.0, 1.0, 1.0, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: Some(TextShadow::new(
                Color::srgba(0.0, 0.0, 0.0, 0.7),
                [3.0, 3.0],
            )),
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
        // Text with outline
        PositionedText {
            view_id: dummy_view_id(),
            text: "Outlined".to_string(),
            x: 50.0,
            y: 130.0,
            z_index: 0.0,
            width: 300.0,
            height: 50.0,
            font_size: 36.0,
            line_height: 1.2,
            color: [1.0, 0.9, 0.2, 1.0],
            overflow: TextOverflow::Clip,
            clip_bounds: None,
            shadow: None,
            outline: Some(TextOutline::new(Color::srgba(0.0, 0.0, 0.0, 1.0), 2.0)),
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
        .compare("positioned_text_styled", &pixels, width, height)
        .expect("Golden comparison failed");

    assert!(
        result.matches,
        "Golden image mismatch: {} differing pixels ({:.2}%)",
        result.differing_pixels,
        result.diff_percentage()
    );
}
